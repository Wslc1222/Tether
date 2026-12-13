pub mod agy;
pub mod codex;

pub use agy::AgyRunner;
pub use codex::CodexRunner;

use crate::{ApprovalDecision, RunnerApprovalRequest, RunnerControl, RunnerError, RunnerEvent};
use std::{
    collections::{BTreeMap, VecDeque},
    env,
    path::{Path, PathBuf},
    sync::mpsc,
};

struct ApprovalReplies<T>(VecDeque<(String, mpsc::Receiver<ApprovalDecision>, T)>);

impl<T> Default for ApprovalReplies<T> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<T> ApprovalReplies<T> {
    fn push(
        &mut self,
        control: &RunnerControl,
        request: RunnerApprovalRequest,
        reply: T,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        let id = request.approval_id.clone();
        let receiver = control.register_approval(&id);
        self.0.push_back((id, receiver, reply));
        emit(RunnerEvent::ApprovalRequested(request))
    }

    fn pop_ready(&mut self, cancelled: bool) -> Option<(String, ApprovalDecision, T)> {
        let (_, receiver, _) = self.0.front()?;
        let decision = if cancelled {
            ApprovalDecision::Denied
        } else {
            match receiver.try_recv() {
                Ok(decision) => decision,
                Err(mpsc::TryRecvError::Disconnected) => ApprovalDecision::Denied,
                Err(mpsc::TryRecvError::Empty) => return None,
            }
        };
        let (id, _, reply) = self.0.pop_front().unwrap();
        Some((id, decision, reply))
    }

    fn remove(&mut self, matches: impl Fn(&T) -> bool) -> Option<String> {
        let index = self.0.iter().position(|(_, _, reply)| matches(reply))?;
        self.0.remove(index).map(|(id, _, _)| id)
    }

    fn clear(
        self,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        let mut result = Ok(());
        for (approval_id, _, _) in self.0.into_iter().rev() {
            control.clear_approval(&approval_id);
            result = result.and(emit(RunnerEvent::ApprovalResolved { approval_id }));
        }
        result
    }
}

#[derive(Clone, Default)]
struct ModelOptions {
    detected_models: Vec<String>,
    default_model: Option<String>,
    default_thinking_level: Option<String>,
    thinking_levels: Vec<String>,
    model_thinking_levels: BTreeMap<String, Vec<String>>,
}

fn find_binary(name: &str, fallback: Option<PathBuf>) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .map(|dir| dir.join(name))
        .chain(fallback)
        .find(|path| is_executable(path))
        .and_then(|path| std::path::absolute(path).ok())
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

pub(crate) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
fn request() -> crate::RunnerRequest {
    crate::RunnerRequest {
        request_id: "tether-request".into(),
        session_id: "tether-session".into(),
        external_session_id: None,
        workspace_path: "/work/测试目录".into(),
        access_mode: crate::AccessMode::ReadOnly,
        permission_mode: crate::PermissionMode::ReadOnly,
        prompt: "核对 README\n列出测试".into(),
        images: Vec::new(),
        model: Some("test-model".into()),
        thinking_level: Some("high".into()),
        service_tier: None,
        env: std::collections::BTreeMap::new(),
    }
}

#[cfg(test)]
struct RpcInput {
    sender: std::sync::mpsc::Sender<serde_json::Value>,
    buffer: Vec<u8>,
}

#[cfg(test)]
impl RpcInput {
    fn new(sender: std::sync::mpsc::Sender<serde_json::Value>) -> Self {
        Self {
            sender,
            buffer: Vec::new(),
        }
    }
}

#[cfg(test)]
impl std::io::Write for RpcInput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.buffer.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let message = serde_json::from_slice(&self.buffer).unwrap();
        self.buffer.clear();
        self.sender.send(message).map_err(std::io::Error::other)
    }
}

#[cfg(all(test, unix))]
fn executable(directory: &Path, name: &str, script: &str) -> PathBuf {
    use std::{fs, os::unix::fs::PermissionsExt};

    let path = directory.join(name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[cfg(all(test, unix))]
#[test]
fn binary_detection_accepts_only_executable_files() {
    let directory = tempfile::tempdir().unwrap();
    let name = "m1-test-absent-cli";
    let path = directory.path().join(name);
    std::fs::write(&path, "not executable").unwrap();
    assert!(find_binary(name, Some(path)).is_none());
    assert!(find_binary(name, Some(directory.path().to_owned())).is_none());
    let path = executable(directory.path(), name, "#!/bin/sh\nexit 0\n");
    assert_eq!(find_binary(name, Some(path.clone())), Some(path));
}

#[cfg(all(test, unix))]
fn completion_request(path: &Path) -> crate::TextCompletionRequest {
    crate::TextCompletionRequest {
        workspace_path: path.to_owned(),
        prompt: "第一行\n第二行".into(),
        model: Some("test-model".into()),
        thinking_level: Some("low".into()),
        service_tier: Some("fast".into()),
        env: BTreeMap::from([("TEST_MARK".into(), "ok".into())]),
        timeout: std::time::Duration::from_secs(5),
    }
}
