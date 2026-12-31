pub use crate::process::CancellationToken;
use crate::{AccessMode, ImageAttachment, SessionEventKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RunnerError {
    #[error("未找到本地 CLI 可执行文件: {0}")]
    BinaryNotFound(String),
    #[error("启动会话失败: {0}")]
    SpawnFailed(String),
    #[error("CLI 输入输出失败: {0}")]
    Io(#[from] std::io::Error),
    #[error("CLI JSON 协议解析失败: {0}")]
    Json(#[from] serde_json::Error),
    #[error("执行出错: {0}")]
    Runtime(String),
}

/// 本地执行器的品牌视觉描述符（24x24 线条化 SVG 与深浅主题重点色）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerBrand {
    pub icon_svg: String,
    pub accent_light: u32,
    pub accent_dark: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunnerSlashCommandKind {
    #[default]
    Command,
    Skill,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerSlashCommand {
    pub name: String,
    pub description: String,
    pub source: String,
    #[serde(default)]
    pub kind: RunnerSlashCommandKind,
}

impl RunnerSlashCommand {
    pub fn valid_name(name: &str) -> bool {
        !name.is_empty()
            && name
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':' | '@'))
    }
}

/// 返回光标所在指令词的 UTF-8 字节范围，供补全替换整个词。
pub fn slash_completion_range(text: &str, caret: usize) -> Option<Range<usize>> {
    let before = text.get(..caret)?;
    let start = before
        .char_indices()
        .rev()
        .find_map(|(i, ch)| ch.is_whitespace().then_some(i + ch.len_utf8()))?;
    let end = text[caret..]
        .find(char::is_whitespace)
        .map_or(text.len(), |i| caret + i);
    let name = text[start..end].strip_prefix('/')?;
    (caret > start && (name.is_empty() || RunnerSlashCommand::valid_name(name)))
        .then_some(start..end)
}

/// 只将当前执行器实际提供的命令识别为指令。其余内容继续按原样发送。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RunnerSlashInvocation<'a> {
    pub name: &'a str,
    pub arguments: &'a str,
    pub prefix: &'a str,
}

impl<'a> RunnerSlashInvocation<'a> {
    pub fn find(text: &'a str, mut known: impl FnMut(&str) -> bool) -> Option<Self> {
        text.match_indices('/').find_map(|(start, _)| {
            if !text[..start].ends_with(char::is_whitespace) {
                return None;
            }
            let rest = &text[start + 1..];
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let name = &rest[..end];
            (RunnerSlashCommand::valid_name(name) && known(name)).then(|| Self {
                name,
                arguments: rest[end..].trim_start(),
                prefix: text[..start].trim(),
            })
        })
    }

    pub(crate) fn context(self) -> String {
        [self.prefix, self.arguments]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceTierOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// 自动探测到的本地 CLI 运行时信息（用于极简零手填下拉菜单）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunnerInfo {
    pub id: String,
    pub display_name: String,
    pub binary_path: Option<PathBuf>,
    pub available: bool,
    pub detected_models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thinking_level: Option<String>,
    #[serde(default)]
    pub thinking_levels: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_thinking_levels: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_display_names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_tiers: Vec<ServiceTierOption>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_service_tiers: BTreeMap<String, Vec<ServiceTierOption>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_default_service_tiers: BTreeMap<String, String>,
    #[serde(default)]
    pub supports_images: bool,
    #[serde(default)]
    pub supports_steer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand: Option<RunnerBrand>,
}

impl RunnerInfo {
    pub fn thinking_levels_for(&self, model: Option<&str>) -> &[String] {
        model
            .or(self.default_model.as_deref())
            .and_then(|id| self.model_thinking_levels.get(id))
            .unwrap_or(&self.thinking_levels)
    }

    pub fn default_thinking_level_for(&self, model: Option<&str>) -> Option<&str> {
        self.default_thinking_level
            .as_ref()
            .filter(|level| self.thinking_levels_for(model).contains(level))
            .map(String::as_str)
    }

    pub fn service_tiers_for(&self, model: Option<&str>) -> &[ServiceTierOption] {
        model
            .or(self.default_model.as_deref())
            .and_then(|id| self.model_service_tiers.get(id))
            .unwrap_or(&self.service_tiers)
    }

    pub fn default_service_tier_for(&self, model: Option<&str>) -> Option<&str> {
        let options = self.service_tiers_for(model);
        model
            .or(self.default_model.as_deref())
            .and_then(|id| self.model_default_service_tiers.get(id))
            .into_iter()
            .chain(self.default_service_tier.iter())
            .find(|id| options.iter().any(|option| &option.id == *id))
            .map(String::as_str)
    }

    pub fn model_display_name<'a>(&'a self, model: &'a str) -> &'a str {
        self.model_display_names
            .get(model)
            .map_or(model, String::as_str)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    CliDefault,
    ReadOnly,
    AutoExecute,
    FullAccess,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CliDefault => "cli_default",
            Self::ReadOnly => "read_only",
            Self::AutoExecute => "auto_execute",
            Self::FullAccess => "full_access",
        }
    }
}

/// 不关联现有会话的单轮纯文本请求。
#[derive(Debug, Clone)]
pub struct TextCompletionRequest {
    pub workspace_path: PathBuf,
    pub prompt: String,
    pub model: Option<String>,
    pub thinking_level: Option<String>,
    pub service_tier: Option<String>,
    pub env: BTreeMap<String, String>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextCompletionResult {
    pub text: String,
    pub model: Option<String>,
}

/// 发起或续接一次本地 CLI 执行的统一请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerRequest {
    pub request_id: String,
    pub session_id: String,
    pub external_session_id: Option<String>,
    pub workspace_path: PathBuf,
    /// 工作区的旧权限字段，保留给使用既有请求结构的调用方。
    pub access_mode: AccessMode,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    pub prompt: String,
    #[serde(default)]
    pub images: Vec<ImageAttachment>,
    pub model: Option<String>,
    pub thinking_level: Option<String>,
    #[serde(default)]
    pub service_tier: Option<String>,
    /// 宿主为本次执行注入的运行期环境变量（例如 `TETHER_MCP_CONFIG`）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerSteer {
    pub sender: String,
    pub prompt: String,
    #[serde(default)]
    pub images: Vec<ImageAttachment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserQuestionOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserQuestion {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub options: Vec<UserQuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub allow_custom: bool,
    #[serde(default)]
    pub secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerQuestionRequest {
    pub question_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub questions: Vec<UserQuestion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUserQuestion {
    pub question_id: String,
    pub session_id: String,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub questions: Vec<UserQuestion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserQuestionAnswer {
    pub id: String,
    #[serde(default)]
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserQuestionResponse {
    Submitted(Vec<UserQuestionAnswer>),
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalOption {
    pub id: String,
    pub label: String,
    pub allow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerApprovalRequest {
    pub approval_id: String,
    pub title: String,
    pub detail: Option<String>,
    pub options: Vec<ApprovalOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingApproval {
    pub approval_id: String,
    pub session_id: String,
    pub request_id: String,
    pub title: String,
    pub detail: Option<String>,
    pub options: Vec<ApprovalOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalDecision {
    Selected(String),
    Denied,
}

// 每个轮次只有一个消费者。通知可合并，数据留在原队列里，先通知后等待也不会丢失。
#[derive(Default)]
pub(crate) struct RunnerWake {
    pending: Mutex<bool>,
    ready: Condvar,
}

impl RunnerWake {
    pub(crate) fn notify(&self) {
        *self.pending.lock().unwrap() = true;
        self.ready.notify_one();
    }

    pub(crate) fn wait(&self, deadline: Option<Instant>) {
        let pending = self.pending.lock().unwrap();
        let mut pending = match deadline {
            Some(deadline) => {
                self.ready
                    .wait_timeout_while(
                        pending,
                        deadline.saturating_duration_since(Instant::now()),
                        |ready| !*ready,
                    )
                    .unwrap()
                    .0
            }
            None => self.ready.wait_while(pending, |ready| !*ready).unwrap(),
        };
        *pending = false;
    }
}

#[doc(hidden)]
pub struct RunnerSender<T> {
    sender: Option<mpsc::Sender<T>>,
    wake: Arc<RunnerWake>,
}

impl<T> RunnerSender<T> {
    pub fn send(&self, value: T) -> Result<(), mpsc::SendError<T>> {
        self.sender.as_ref().unwrap().send(value)?;
        self.wake.notify();
        Ok(())
    }
}

impl<T> Drop for RunnerSender<T> {
    fn drop(&mut self) {
        drop(self.sender.take());
        self.wake.notify();
    }
}

#[derive(Default)]
pub struct RunnerControl {
    pub(crate) previous_usage: Option<crate::SessionUsage>,
    pub(crate) turn_ended_at: OnceLock<Instant>,
    cancellation: CancellationToken,
    steers: Mutex<VecDeque<RunnerSteer>>,
    question: Mutex<Option<(String, mpsc::Sender<UserQuestionResponse>)>>,
    approvals: Mutex<HashMap<String, mpsc::Sender<ApprovalDecision>>>,
}

impl RunnerControl {
    pub(crate) fn with_previous_usage(previous_usage: Option<crate::SessionUsage>) -> Self {
        Self {
            previous_usage,
            ..Self::default()
        }
    }

    pub fn new(cancellation: CancellationToken) -> Self {
        Self {
            cancellation,
            ..Self::default()
        }
    }

    pub fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    pub(crate) fn mark_turn_ended(&self) {
        self.turn_ended_at.get_or_init(Instant::now);
    }

    #[doc(hidden)]
    pub fn event_channel<T>(&self) -> (RunnerSender<T>, mpsc::Receiver<T>) {
        let (sender, receiver) = mpsc::channel();
        (
            RunnerSender {
                sender: Some(sender),
                wake: self.cancellation.wake.clone(),
            },
            receiver,
        )
    }

    #[doc(hidden)]
    pub fn wait_for_event(&self, deadline: Option<Instant>) {
        self.cancellation.wake.wait(deadline);
    }

    pub fn push_steer(&self, steer: RunnerSteer) {
        self.steers.lock().unwrap().push_back(steer);
        self.cancellation.wake.notify();
    }

    pub fn try_pop_steer(&self) -> Option<RunnerSteer> {
        self.steers.lock().unwrap().pop_front()
    }

    pub fn drain_remaining_steers(&self) -> Vec<RunnerSteer> {
        self.steers.lock().unwrap().drain(..).collect()
    }

    pub fn register_approval(&self, id: impl Into<String>) -> mpsc::Receiver<ApprovalDecision> {
        let (sender, receiver) = mpsc::channel();
        self.approvals.lock().unwrap().insert(id.into(), sender);
        receiver
    }

    pub fn resolve_approval(&self, id: &str, decision: ApprovalDecision) -> bool {
        let resolved = self
            .approvals
            .lock()
            .unwrap()
            .remove(id)
            .is_some_and(|sender| sender.send(decision).is_ok());
        self.cancellation.wake.notify();
        resolved
    }

    pub fn clear_approval(&self, id: &str) {
        if self.approvals.lock().unwrap().remove(id).is_some() {
            self.cancellation.wake.notify();
        }
    }

    pub fn register_question(
        &self,
        question_id: impl Into<String>,
    ) -> mpsc::Receiver<UserQuestionResponse> {
        let (sender, receiver) = mpsc::channel();
        *self.question.lock().unwrap() = Some((question_id.into(), sender));
        receiver
    }

    pub fn resolve_question(&self, question_id: &str, response: UserQuestionResponse) -> bool {
        let mut question = self.question.lock().unwrap();
        if question.as_ref().is_some_and(|(id, _)| id == question_id) {
            let (_, sender) = question.take().unwrap();
            let _ = sender.send(response);
            self.cancellation.wake.notify();
            true
        } else {
            false
        }
    }

    pub fn clear_question(&self, question_id: &str) {
        let mut question = self.question.lock().unwrap();
        if question.as_ref().is_some_and(|(id, _)| id == question_id) {
            *question = None;
            self.cancellation.wake.notify();
        }
    }
}

/// Runner 在一轮对话中的增量输出。
#[derive(Debug)]
pub enum RunnerEvent {
    /// 本轮收到真实协议进展，不携带正文，不计入首字时间或历史。
    Activity,
    /// 执行器已发送本轮请求。
    TurnDispatched,
    UsageUpdated(Box<crate::SessionUsage>),
    AccountUpdated(crate::RunnerAccountInfo),
    SteerAccepted(RunnerSteer),
    SteerRejected(RunnerSteer),
    QuestionRequested(RunnerQuestionRequest),
    QuestionResolved {
        question_id: String,
    },
    ApprovalRequested(RunnerApprovalRequest),
    ApprovalResolved {
        approval_id: String,
    },
    ExternalSessionId(String),
    ResolvedOptions {
        model: Option<String>,
        thinking_level: Option<String>,
        service_tier: Option<String>,
    },
    /// 支持思考摘要、回复正文与工具调用。
    Progress(SessionEventKind),
}

#[derive(Debug)]
pub enum RunnerOutcome {
    Completed {
        summary: String,
        changed_files: Vec<String>,
    },
    Cancelled,
}

/// 可插拔本地 CLI 执行器统一契约（M1 阶段实现 `agy` 与 `codex`）。
pub trait AgentRunner: Send + Sync {
    fn id(&self) -> &str;
    fn detect(&self) -> RunnerInfo;
    fn list_commands(
        &self,
        _workspace: &Path,
        _external_session_id: Option<&str>,
    ) -> Vec<RunnerSlashCommand> {
        Vec::new()
    }
    /// 单独执行只能在空闲时运行的原生指令。
    fn command_needs_new_turn(&self, _workspace: &Path, _prompt: &str) -> bool {
        false
    }
    fn probe_account(&self) -> Option<crate::RunnerAccountInfo> {
        None
    }
    fn brand(&self) -> Option<RunnerBrand> {
        None
    }
    fn supports_images(&self) -> bool {
        false
    }
    fn supports_steer(&self) -> bool {
        false
    }
    /// 在后台线程执行一轮对话。收到取消信号或 emit 返回错误时应尽快退出。
    fn run(
        &self,
        request: RunnerRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError>;
    fn run_with_control(
        &self,
        request: RunnerRequest,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        self.run(request, control.cancellation(), emit)
    }
    /// 默认沿用独立、只读、可取消的轮次。原生会话的持久化由具体执行器控制。
    fn complete_text(
        &self,
        request: TextCompletionRequest,
        cancellation: &CancellationToken,
    ) -> Result<TextCompletionResult, RunnerError> {
        cancellation.with_timeout(request.timeout, || {
            let mut model = request.model.clone();
            let mut text = String::new();
            let outcome = self.run(
                RunnerRequest {
                    request_id: uuid::Uuid::new_v4().to_string(),
                    session_id: uuid::Uuid::new_v4().to_string(),
                    external_session_id: None,
                    workspace_path: request.workspace_path,
                    access_mode: AccessMode::ReadOnly,
                    permission_mode: PermissionMode::ReadOnly,
                    prompt: request.prompt,
                    images: Vec::new(),
                    model: request.model,
                    thinking_level: request.thinking_level,
                    service_tier: request.service_tier,
                    env: request.env,
                },
                cancellation,
                &mut |event| {
                    match event {
                        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: delta }) => {
                            text.push_str(&delta)
                        }
                        RunnerEvent::ResolvedOptions {
                            model: Some(actual),
                            ..
                        } => model = Some(actual),
                        RunnerEvent::QuestionRequested(_) | RunnerEvent::ApprovalRequested(_) => {
                            return Err(RunnerError::Runtime("文本生成不支持交互请求".into()))
                        }
                        _ => {}
                    }
                    Ok(())
                },
            )?;
            let RunnerOutcome::Completed { summary, .. } = outcome else {
                return Err(RunnerError::Runtime("文本生成已取消".into()));
            };
            if text.trim().is_empty() {
                text = summary;
            }
            Ok(TextCompletionResult { text, model })
        })
    }

    /// 生成“一键在系统终端接管”命令，不强迫用户在 App 内完成所有重度终端操作。
    fn terminal_handoff_command(&self, external_session_id: &str) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_tokens_require_a_whitespace_prefix_and_do_not_match_paths() {
        for text in [
            "/plan",
            "/Users/example/file.txt",
            "src/main.rs",
            "读取 /tmp/file.txt",
            "a//plan",
        ] {
            assert_eq!(slash_completion_range(text, text.len()), None, "{text}");
            assert_eq!(RunnerSlashInvocation::find(text, |_| true), None, "{text}");
        }
        assert_eq!(slash_completion_range(" /", 2), Some(1..2));
        let text = "帮我\u{3000}/plug:skill 参数";
        let caret = "帮我\u{3000}/plug".len();
        let range = slash_completion_range(text, caret).unwrap();
        assert_eq!(&text[range], "/plug:skill");
        assert_eq!(
            RunnerSlashInvocation::find(text, |name| name == "plug:skill"),
            Some(RunnerSlashInvocation {
                name: "plug:skill",
                arguments: "参数",
                prefix: "帮我",
            }),
        );
    }

    #[test]
    fn thinking_levels_for_uses_model_options_and_falls_back_for_default_or_unknown_models() {
        let mut runner: RunnerInfo = serde_json::from_value(serde_json::json!({
            "id": "runner",
            "display_name": "Runner",
            "available": true,
            "detected_models": ["configurable", "fixed"],
            "thinking_levels": ["low", "high"]
        }))
        .unwrap();
        assert_eq!(runner.default_model, None);
        assert_eq!(runner.default_thinking_level, None);
        assert_eq!(runner.brand, None);
        assert!(runner.model_thinking_levels.is_empty());
        let info = serde_json::to_value(&runner).unwrap();
        for field in [
            "default_model",
            "default_thinking_level",
            "model_thinking_levels",
            "brand",
        ] {
            assert!(info.get(field).is_none());
        }

        runner.model_thinking_levels = BTreeMap::from([
            ("configurable".into(), vec!["high".into()]),
            ("fixed".into(), Vec::new()),
        ]);
        let runner: RunnerInfo =
            serde_json::from_value(serde_json::to_value(runner).unwrap()).unwrap();
        assert_eq!(runner.thinking_levels_for(Some("configurable")), ["high"]);
        assert!(runner.thinking_levels_for(Some("fixed")).is_empty());
        assert_eq!(runner.thinking_levels_for(Some("legacy")), ["low", "high"]);
        assert_eq!(runner.thinking_levels_for(None), ["low", "high"]);
    }
}
