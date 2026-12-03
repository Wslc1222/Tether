use super::{binary_path, initialize, send_rpc, RpcMessage};
use crate::{
    process::CliProcess, proxy::child_proxy_environment, CancellationToken, RunnerError,
    RunnerSlashCommand, RunnerSlashCommandKind, RunnerSlashInvocation,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NativeCommand {
    Compact,
    Review,
    Fork,
    Undo,
    New,
    Rename,
    Resume,
}

const COMMANDS: &[(NativeCommand, &str, &str)] = &[
    (NativeCommand::Compact, "compact", "压缩当前线程的上下文"),
    (
        NativeCommand::Review,
        "review",
        "审查未提交改动，或按附加说明审查",
    ),
    (
        NativeCommand::Fork,
        "fork",
        "复制当前线程，可指定最后保留的轮次 ID",
    ),
    (
        NativeCommand::Undo,
        "undo",
        "回退至最近一轮前，或指定要撤销的轮次 ID",
    ),
    (NativeCommand::New, "new", "开一个新的 Codex 线程"),
    (NativeCommand::Rename, "rename", "重命名当前 Codex 线程"),
    (NativeCommand::Resume, "resume", "按 ID 恢复现有 Codex 线程"),
];

impl NativeCommand {
    pub(super) fn find(prompt: &str) -> Option<(Self, RunnerSlashInvocation<'_>)> {
        let invocation = RunnerSlashInvocation::find(prompt, |name| {
            COMMANDS.iter().any(|(_, builtin, _)| *builtin == name)
        })?;
        let (command, _, _) = COMMANDS
            .iter()
            .find(|(_, name, _)| *name == invocation.name)?;
        Some((*command, invocation))
    }

    pub(super) fn builtin_catalog() -> Vec<RunnerSlashCommand> {
        COMMANDS
            .iter()
            .map(|(_, name, description)| RunnerSlashCommand {
                name: (*name).into(),
                description: (*description).into(),
                source: "内置".into(),
                kind: RunnerSlashCommandKind::Command,
            })
            .collect()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Skill {
    name: String,
    description: String,
    short_description: Option<String>,
    interface: Option<SkillInterface>,
    enabled: bool,
    path: PathBuf,
    scope: String,
    plugin_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillInterface {
    #[serde(alias = "short_description")]
    short_description: Option<String>,
}

impl Skill {
    pub(super) fn catalog_entry(self) -> RunnerSlashCommand {
        let source = self.plugin_id.unwrap_or_else(|| match self.scope.as_str() {
            "repo" => "工作区技能".into(),
            "system" => "内置技能".into(),
            "admin" => "管理员技能".into(),
            _ => "用户技能".into(),
        });
        RunnerSlashCommand {
            name: self.name,
            description: self
                .interface
                .and_then(|interface| interface.short_description)
                .or(self.short_description)
                .unwrap_or(self.description),
            source,
            kind: RunnerSlashCommandKind::Skill,
        }
    }
}

pub(super) fn skills_request(cwd: &str) -> Value {
    json!({"id": "skills", "method": "skills/list", "params": {"cwds": [cwd]}})
}

pub(super) fn parse_skills(result: Value) -> BTreeMap<String, Skill> {
    #[derive(Deserialize)]
    struct SkillsList {
        data: Vec<SkillGroup>,
    }
    #[derive(Deserialize)]
    struct SkillGroup {
        skills: Vec<Skill>,
    }
    let mut skills = BTreeMap::new();
    if let Ok(list) = serde_json::from_value::<SkillsList>(result) {
        for skill in list.data.into_iter().flat_map(|group| group.skills) {
            if skill.enabled && RunnerSlashCommand::valid_name(&skill.name) {
                skills.entry(skill.name.clone()).or_insert(skill);
            }
        }
    }
    skills
}

pub(super) fn skill_input(
    prompt: &str,
    skills: &BTreeMap<String, Skill>,
) -> Option<(String, Value)> {
    let invocation = RunnerSlashInvocation::find(prompt, |name| skills.contains_key(name))?;
    let skill = &skills[invocation.name];
    Some((
        invocation.context(),
        json!({"type": "skill", "name": skill.name, "path": skill.path}),
    ))
}

pub(super) fn discover_skills(workspace: &Path) -> BTreeMap<String, Skill> {
    (|| -> Result<_, RunnerError> {
        let cwd = workspace
            .to_str()
            .ok_or_else(|| RunnerError::Runtime("Codex 工作区路径必须是 UTF-8".into()))?;
        let binary = binary_path().ok_or_else(|| RunnerError::BinaryNotFound("codex".into()))?;
        let mut command = Command::new(binary);
        command
            .current_dir(workspace)
            .args(["app-server", "--listen", "stdio://"])
            .envs(child_proxy_environment())
            .stdin(Stdio::piped());
        let cancellation = CancellationToken::default();
        let Some(mut process) = CliProcess::spawn(command, &cancellation, Duration::ZERO)? else {
            return Ok(BTreeMap::new());
        };
        let stdout = process.stdout.take().expect("已配置 stdout 管道");
        let (send, output) = mpsc::sync_channel(16);
        thread::Builder::new().spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if send.send(line).is_err() {
                    break;
                }
            }
        })?;
        let input = process.stdin.as_mut().expect("已配置 stdin 管道");
        initialize(input)?;
        let deadline = Instant::now() + Duration::from_secs(4);
        while let Ok(line) = output.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            let message: RpcMessage = serde_json::from_str(&line?)?;
            if message.error.is_some() {
                return Ok(BTreeMap::new());
            }
            match message.id.as_ref().and_then(Value::as_str) {
                Some("initialize") => {
                    send_rpc(input, json!({"method": "initialized"}))?;
                    send_rpc(input, skills_request(cwd))?;
                }
                Some("skills") => return Ok(parse_skills(message.result)),
                _ => {}
            }
        }
        Ok(BTreeMap::new())
    })()
    .unwrap_or_default()
}
