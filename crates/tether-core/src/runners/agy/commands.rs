use super::{binary_path, probe_output};
use crate::{proxy::child_proxy_environment, RunnerSlashCommand, RunnerSlashCommandKind};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::Duration,
};

const BUILTINS: &[(&str, &str)] = &[
    ("add-dir", "将目录添加到当前工作区"),
    ("agents", "查看和切换代理"),
    ("btw", "向代理提出旁支问题"),
    ("compact", "压缩当前对话上下文"),
    ("config", "查看 CLI 设置"),
    ("context", "查看上下文用量"),
    ("diff", "查看工作区改动"),
    ("effort", "查看或选择思考程度"),
    ("fork", "从当前对话创建分支"),
    ("goal", "查看或设置当前目标"),
    ("help", "查看命令帮助"),
    ("hooks", "查看钩子"),
    ("mcp", "管理 MCP 服务"),
    ("model", "查看和切换模型"),
    ("permissions", "查看权限"),
    ("plan", "进入规划模式"),
    ("plugin", "查看和管理插件"),
    ("resume", "恢复对话"),
    ("rewind", "回退对话"),
    ("skills", "查看已发现的技能"),
    ("tasks", "查看后台任务"),
    ("thinking", "控制思考显示"),
    ("usage", "查看模型和账号用量"),
];

type Commands = BTreeMap<String, RunnerSlashCommand>;
type AcpScope = (PathBuf, Option<String>);

#[derive(Default)]
pub(super) struct AcpCatalog(Mutex<BTreeMap<AcpScope, Vec<RunnerSlashCommand>>>);

impl AcpCatalog {
    pub(super) fn update(&self, workspace: &Path, session_id: &str, update: &Value) {
        #[derive(Deserialize)]
        struct AvailableCommand {
            name: String,
            description: String,
        }
        let Some(items) = update.get("availableCommands").and_then(Value::as_array) else {
            return;
        };
        let commands: Vec<_> = items
            .iter()
            .filter_map(|item| AvailableCommand::deserialize(item).ok())
            .filter_map(|command| {
                let name = command.name.trim_start_matches('/');
                RunnerSlashCommand::valid_name(name).then(|| RunnerSlashCommand {
                    name: name.into(),
                    description: command.description,
                    source: "Antigravity ACP".into(),
                    kind: RunnerSlashCommandKind::Command,
                })
            })
            .collect();
        let mut catalog = self.0.lock().unwrap();
        catalog.insert((workspace.to_path_buf(), None), commands.clone());
        catalog.insert((workspace.to_path_buf(), Some(session_id.into())), commands);
    }

    pub(super) fn merge(
        &self,
        workspace: &Path,
        session_id: Option<&str>,
        commands: &mut Commands,
    ) {
        let catalog = self.0.lock().unwrap();
        if let Some(entries) = catalog
            .get(&(workspace.to_path_buf(), session_id.map(str::to_owned)))
            .or_else(|| catalog.get(&(workspace.to_path_buf(), None)))
        {
            for command in entries {
                commands
                    .entry(command.name.clone())
                    .and_modify(|entry| entry.description.clone_from(&command.description))
                    .or_insert_with(|| command.clone());
            }
        }
    }
}

pub(super) fn builtin_description(name: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .find_map(|(id, description)| (*id == name).then_some(*description))
}

pub(super) fn discover(workspace: &Path) -> Commands {
    let Some(binary) = binary_path() else {
        return BTreeMap::new();
    };
    let mut commands: Commands = BUILTINS
        .iter()
        .map(|(name, description)| {
            (
                (*name).into(),
                RunnerSlashCommand {
                    name: (*name).into(),
                    description: (*description).into(),
                    source: "内置".into(),
                    kind: RunnerSlashCommandKind::Command,
                },
            )
        })
        .collect();

    let project_root = workspace
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(workspace);
    for dir in workspace
        .ancestors()
        .take_while(|dir| dir.starts_with(project_root))
    {
        for relative in [".agents/skills", ".gemini/skills"] {
            insert_skill_directory(&dir.join(relative), "工作区技能", &mut commands);
        }
    }
    if let Some(home) = env::home_dir() {
        for relative in [".gemini/config/skills", ".gemini/skills", ".agents/skills"] {
            insert_skill_directory(&home.join(relative), "用户技能", &mut commands);
        }
    }

    #[derive(Deserialize)]
    struct Plugin {
        name: String,
        enabled: bool,
        path: PathBuf,
        #[serde(default)]
        skills: Vec<String>,
    }
    let mut command = Command::new(binary);
    command
        .current_dir(workspace)
        .envs(child_proxy_environment())
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .args(["plugin", "list", "--json"]);
    let plugins: Vec<Plugin> = probe_output(command, Duration::from_secs(2))
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    for plugin in plugins.into_iter().filter(|plugin| plugin.enabled) {
        let label = fs::read(plugin.path.join("plugin.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|manifest| manifest["displayName"].as_str().map(str::to_owned))
            .unwrap_or(plugin.name);
        for name in plugin
            .skills
            .into_iter()
            .filter(|name| RunnerSlashCommand::valid_name(name))
        {
            let path = plugin.path.join("skills").join(&name).join("SKILL.md");
            let description = read_skill(&path)
                .map(|(_, description)| description)
                .unwrap_or_default();
            insert_skill(name, description, &label, &mut commands);
        }
    }
    commands
}

fn insert_skill_directory(path: &Path, source: &str, commands: &mut Commands) {
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if let Some((name, description)) = read_skill(&entry.path().join("SKILL.md")) {
            insert_skill(name, description, source, commands);
        }
    }
}

fn insert_skill(name: String, description: String, source: &str, commands: &mut Commands) {
    if RunnerSlashCommand::valid_name(&name) {
        commands
            .entry(name.clone())
            .or_insert_with(|| RunnerSlashCommand {
                name,
                description,
                source: source.into(),
                kind: RunnerSlashCommandKind::Skill,
            });
    }
}

fn read_skill(path: &Path) -> Option<(String, String)> {
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    if lines.next()?.trim().trim_start_matches('\u{feff}') != "---" {
        return None;
    }
    let mut name = path.parent()?.file_name()?.to_str()?.to_owned();
    let mut description = String::new();
    let mut folded = false;
    for line in lines.take_while(|line| line.trim() != "---") {
        if folded && line.starts_with(char::is_whitespace) {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(line.trim());
            continue;
        }
        folded = false;
        if let Some((key, value)) = line.split_once(':') {
            let value = value.trim().trim_matches(['\'', '"']);
            match key {
                "name" => name = value.into(),
                "description" => {
                    folded = value.starts_with(['>', '|']);
                    if !folded {
                        description = value.into();
                    }
                }
                _ => {}
            }
        }
    }
    Some((name, description))
}
