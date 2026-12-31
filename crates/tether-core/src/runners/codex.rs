use super::{find_binary, shell_quote, ApprovalReplies};
use crate::{
    process::CliProcess, proxy::child_proxy_environment, storage::now_ms, AccountLimit,
    AccountPlan, AccountState, AgentRunner, ApprovalDecision, ApprovalOption, CancellationToken,
    ContextUsage, ImageAttachment, PermissionMode, RunnerAccountInfo, RunnerApprovalRequest,
    RunnerBrand, RunnerControl, RunnerError, RunnerEvent, RunnerInfo, RunnerOutcome,
    RunnerQuestionRequest, RunnerRequest, RunnerSlashCommand, RunnerSlashInvocation, RunnerSteer,
    ServiceTierOption, SessionEventKind, SessionUsage, TextCompletionRequest, TextCompletionResult,
    TokenBreakdown, UserQuestion, UserQuestionOption, UserQuestionResponse,
};
use crate::{ToolCallContent, ToolCallKind, ToolCallStatus, ToolLocation};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet, HashSet, VecDeque},
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{mpsc, Arc, LazyLock, Mutex},
    thread,
    time::{Duration, Instant, SystemTime},
};
use uuid::Uuid;

mod commands;
use commands::NativeCommand;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub struct CodexRunner;

const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

impl AgentRunner for CodexRunner {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn brand(&self) -> Option<RunnerBrand> {
        Some(RunnerBrand {
            icon_svg: r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
  <path d="M 16.06 4.97 A 4.45 4.45 0 0 1 20.11 12.00 A 4.45 4.45 0 0 1 16.06 19.03 A 4.45 4.45 0 0 1 7.94 19.03 A 4.45 4.45 0 0 1 3.89 12.00 A 4.45 4.45 0 0 1 7.94 4.97 A 4.45 4.45 0 0 1 16.06 4.97 Z"/>
  <path d="M8.4 9.2 11.1 12l-2.7 2.8"/>
  <path d="M12.9 14.8h3.1"/>
</svg>"#
                .into(),
            accent_light: 0x694BE0,
            accent_dark: 0xA48BFF,
        })
    }

    fn supports_images(&self) -> bool {
        true
    }

    fn supports_steer(&self) -> bool {
        true
    }

    fn list_commands(
        &self,
        workspace: &Path,
        _external_session_id: Option<&str>,
    ) -> Vec<RunnerSlashCommand> {
        if binary_path().is_none() {
            return Vec::new();
        }
        let mut commands = NativeCommand::builtin_catalog();
        let mut names: HashSet<_> = commands
            .iter()
            .map(|command| command.name.clone())
            .collect();
        commands.extend(
            commands::discover_skills(workspace)
                .into_values()
                .map(commands::Skill::catalog_entry)
                .filter(|skill| names.insert(skill.name.clone())),
        );
        commands
    }

    fn command_needs_new_turn(&self, _workspace: &Path, prompt: &str) -> bool {
        NativeCommand::find(prompt).is_some()
    }

    fn detect(&self) -> RunnerInfo {
        let binary_path = binary_path();
        let directory = codex_home(None);
        let models = binary_path.as_deref().and_then(read_models);
        RunnerInfo {
            id: self.id().into(),
            display_name: "Codex".into(),
            available: binary_path.is_some(),
            binary_path,
            supports_images: self.supports_images(),
            supports_steer: self.supports_steer(),
            brand: self.brand(),
            ..detect_options(directory.as_deref(), models)
        }
    }

    fn probe_account(&self) -> Option<RunnerAccountInfo> {
        let cancellation = CancellationToken::default();
        let worker_cancellation = cancellation.clone();
        let (send, result) = mpsc::channel();
        let worker = thread::Builder::new().spawn(move || {
            let _ = send.send(read_account_limits(&worker_cancellation));
        });
        let failure = |state, message: &str| RunnerAccountInfo {
            runner_id: self.id().into(),
            state,
            updated_at_ms: Some(now_ms()),
            message: Some(message.into()),
            ..RunnerAccountInfo::default()
        };
        let Ok(worker) = worker else {
            return Some(failure(AccountState::Error, "无法启动 Codex 额度探测"));
        };
        let info = match result.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(info)) => info,
            Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                failure(AccountState::Error, "Codex 额度读取失败")
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                cancellation.cancel();
                failure(AccountState::Unknown, "Codex 额度读取超时")
            }
        };
        let _ = worker.join();
        Some(info)
    }

    fn complete_text(
        &self,
        request: TextCompletionRequest,
        cancellation: &CancellationToken,
    ) -> Result<TextCompletionResult, RunnerError> {
        let binary = binary_path().ok_or_else(|| RunnerError::BinaryNotFound(self.id().into()))?;
        complete_text_with_binary(&binary, request, cancellation)
    }

    fn run(
        &self,
        request: RunnerRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        self.run_with_control(request, &RunnerControl::new(cancellation.clone()), emit)
    }

    fn run_with_control(
        &self,
        mut request: RunnerRequest,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        let binary = binary_path().ok_or_else(|| RunnerError::BinaryNotFound(self.id().into()))?;
        if request.external_session_id.is_some() && request.service_tier.is_none() {
            // Codex 续接时会继承上轮的档位。显式恢复默认值，避免单轮覆盖留在原生线程上。
            let directory = codex_home(request.env.get("CODEX_HOME"));
            let config = CodexConfig::read(directory.as_deref());
            request.service_tier = Some(
                config
                    .service_tier
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .unwrap_or("default")
                    .into(),
            );
        }
        run_with_binary(&binary, &request, control, emit)
    }

    fn terminal_handoff_command(&self, external_session_id: &str) -> Option<String> {
        Some(format!(
            "codex resume -- {}",
            shell_quote(external_session_id)
        ))
    }
}

fn complete_text_with_binary(
    binary: &Path,
    request: TextCompletionRequest,
    cancellation: &CancellationToken,
) -> Result<TextCompletionResult, RunnerError> {
    let mut command = Command::new(binary);
    let output = tempfile::NamedTempFile::new()?;
    command.args([
        "exec",
        "-c",
        "features.apps=false",
        "--ephemeral",
        "--sandbox",
        "read-only",
        "--skip-git-repo-check",
        "--color",
        "never",
    ]);
    if let Some(model) = &request.model {
        command.arg("--model").arg(model);
    }
    if let Some(level) = &request.thinking_level {
        command
            .arg("-c")
            .arg(format!("model_reasoning_effort={}", json!(level)));
    }
    if let Some(tier) = &request.service_tier {
        command
            .arg("-c")
            .arg(format!("service_tier={}", json!(codex_service_tier(tier))));
    }
    command.arg("-o").arg(output.path()).arg("-");
    CliProcess::complete_text(command, &request, cancellation)?;
    Ok(TextCompletionResult {
        text: fs::read_to_string(output.path())?,
        model: request.model,
    })
}

fn binary_path() -> Option<PathBuf> {
    find_binary("codex", Some(PathBuf::from("/opt/homebrew/bin/codex")))
}

fn codex_home(override_path: Option<&String>) -> Option<PathBuf> {
    override_path
        .map(PathBuf::from)
        .or_else(|| env::var_os("CODEX_HOME").map(PathBuf::from))
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| env::home_dir().map(|home| home.join(".codex")))
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(12);
const PROBE_TTL: Duration = Duration::from_secs(600);

const MCP_TOKEN_ENV: &str = "TETHER_MCP_BEARER_TOKEN";

struct RunnerMcp {
    url: String,
    token: String,
}

impl RunnerMcp {
    fn read(request: &RunnerRequest) -> Option<Self> {
        let bytes = fs::read(request.env.get("TETHER_MCP_CONFIG")?).ok()?;
        let config: Value = serde_json::from_slice(&bytes).ok()?;
        let server = &config["mcpServers"]["tether"];
        let url = server["url"].as_str()?;
        // 严格匹配整个 authority，拒绝用户信息、伪造的回环域名及缺失端口。
        let (authority, _) = url.strip_prefix("http://")?.split_once('/')?;
        let (host, port) = authority.rsplit_once(':')?;
        if !matches!(host, "127.0.0.1" | "localhost" | "[::1]")
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().ok()? == 0
            || url.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return None;
        }
        let token = server["headers"]["Authorization"]
            .as_str()?
            .strip_prefix("Bearer ")?;
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        Some(Self {
            url: url.into(),
            token: token.into(),
        })
    }
}

struct AppServer<'a> {
    process: CliProcess<'a>,
    output: mpsc::Receiver<io::Result<String>>,
    cancellation: &'a CancellationToken,
    deadline: Instant,
}

fn check_deadline(
    cancellation: &CancellationToken,
    deadline: Instant,
    method: &str,
) -> Result<(), RunnerError> {
    if cancellation.is_cancelled() {
        return Err(RunnerError::Runtime("Codex 启动已取消".into()));
    }
    if Instant::now() >= deadline {
        return Err(RunnerError::Runtime(format!("Codex {method} 超时")));
    }
    Ok(())
}

// 仅 -32601 表示方法不存在。收到通知时继续等待，不能把空结果或断流解释成未安装。
fn response(
    output: &mpsc::Receiver<io::Result<String>>,
    cancellation: &CancellationToken,
    deadline: Instant,
    method: &str,
) -> Result<Option<Value>, RunnerError> {
    loop {
        check_deadline(cancellation, deadline, method)?;
        let line = match output.try_recv() {
            Ok(line) => line?,
            Err(mpsc::TryRecvError::Empty) => {
                cancellation.wake.wait(Some(deadline));
                continue;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(RunnerError::Runtime(format!("Codex {method} 响应中断")))
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let message: RpcMessage = serde_json::from_str(&line)?;
        if message.method.is_some() || message.id.as_ref().and_then(Value::as_str) != Some(method) {
            continue;
        }
        if let Some(error) = message.error {
            if error.code == Some(-32601) {
                return Ok(None);
            }
            return Err(RunnerError::Runtime(format!(
                "Codex {method}: {}",
                error.message
            )));
        }
        return Ok(Some(message.result));
    }
}

fn handshake(
    input: &mut impl Write,
    output: &mpsc::Receiver<io::Result<String>>,
    cancellation: &CancellationToken,
    deadline: Instant,
) -> Result<(), RunnerError> {
    initialize(input)?;
    response(output, cancellation, deadline, "initialize")?
        .filter(Value::is_object)
        .ok_or_else(|| RunnerError::Runtime("Codex initialize 未成功".into()))?;
    send_rpc(input, json!({"method":"initialized"}))
}

impl<'a> AppServer<'a> {
    fn start(
        binary: &Path,
        request: &RunnerRequest,
        cancellation: &'a CancellationToken,
        deadline: Instant,
        disabled: &BTreeSet<String>,
        runner_mcp: Option<&RunnerMcp>,
    ) -> Result<Self, RunnerError> {
        check_deadline(cancellation, deadline, "app-server")?;
        let mut command = Command::new(binary);
        command
            .current_dir(&request.workspace_path)
            .args(["app-server", "--listen", "stdio://"])
            .envs(child_proxy_environment())
            .envs(&request.env)
            .env_remove(MCP_TOKEN_ENV)
            .stdin(Stdio::piped());
        if let Some(mcp) = runner_mcp {
            command
                .env(MCP_TOKEN_ENV, &mcp.token)
                .arg("-c")
                .arg(format!("mcp_servers.tether.url={}", json!(mcp.url)))
                .arg("-c")
                .arg(format!(
                    "mcp_servers.tether.bearer_token_env_var={}",
                    json!(MCP_TOKEN_ENV)
                ))
                .args(["-c", "mcp_servers.tether.enabled=true"]);
        }
        for id in disabled {
            command.arg("-c").arg(format!("apps.{id}.enabled=false"));
        }
        let mut process = CliProcess::spawn(command, cancellation, SHUTDOWN_GRACE)?
            .ok_or_else(|| RunnerError::Runtime("Codex 启动已取消".into()))?;
        let output = process.read_lines()?;
        handshake(
            process.stdin.as_mut().unwrap(),
            &output,
            cancellation,
            deadline,
        )?;
        Ok(Self {
            process,
            output,
            cancellation,
            deadline,
        })
    }

    fn query(&mut self, method: &str, params: Value) -> Result<Option<Value>, RunnerError> {
        check_deadline(self.cancellation, self.deadline, method)?;
        send_rpc(
            self.process.stdin.as_mut().unwrap(),
            json!({"id":method,"method":method,"params":params}),
        )?;
        response(&self.output, self.cancellation, self.deadline, method)
    }

    fn installed(&mut self) -> Result<Option<Vec<InstalledApp>>, RunnerError> {
        #[derive(Deserialize)]
        struct Installed {
            apps: Vec<InstalledApp>,
        }
        Ok(self
            .query("app/installed", json!({}))?
            .map(serde_json::from_value::<Installed>)
            .transpose()?
            .map(|result| result.apps))
    }

    fn scan(&mut self, apps: Option<&[InstalledApp]>) -> Result<Catalog, RunnerError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            data: Vec<Server>,
            next_cursor: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Server {
            name: String,
            tools: BTreeMap<String, Value>,
            #[serde(rename = "toolsError")]
            tools_error: Option<String>,
            #[serde(default)]
            tool_list_meta: Value,
        }
        let mut tools = BTreeMap::<String, BTreeSet<String>>::new();
        let mut named = BTreeSet::new();
        let mut cursors = HashSet::new();
        let mut params = json!({});
        loop {
            let Some(result) = self.query("mcpServerStatus/list", params)? else {
                if apps.is_none() && cursors.is_empty() {
                    // 两个方法都明确不支持的旧版 CLI。
                    return Ok(Catalog::default());
                }
                return Err(RunnerError::Runtime(
                    "Codex mcpServerStatus/list 不可用".into(),
                ));
            };
            let page: Page = serde_json::from_value(result)?;
            for server in page
                .data
                .into_iter()
                .filter(|server| server.name == "codex_apps")
            {
                if server.tools_error.is_some() {
                    return Err(RunnerError::Runtime(
                        "Codex codex_apps.toolsError：工具目录读取失败，无法确认连接器列表".into(),
                    ));
                }
                collect_connector_names(&server.tool_list_meta, None, &mut named);
                for (key, tool) in server.tools {
                    let meta = &tool["_meta"];
                    let Some(id) = meta["connector_id"]
                        .as_str()
                        .or_else(|| meta["connectorId"].as_str())
                    else {
                        continue;
                    };
                    let group = tools.entry(id.into()).or_default();
                    for name in [tool["title"].as_str(), tool["name"].as_str(), Some(&key)]
                        .into_iter()
                        .flatten()
                    {
                        group.insert(name.to_owned());
                        if let Some((_, suffix)) = name.rsplit_once('.') {
                            group.insert(suffix.to_owned());
                        }
                    }
                }
            }
            let Some(cursor) = page.next_cursor else {
                break;
            };
            if !cursors.insert(cursor.clone()) {
                return Err(RunnerError::Runtime(
                    "Codex mcpServerStatus/list 重复分页游标".into(),
                ));
            }
            params = json!({"cursor":cursor});
        }
        let apps = apps.ok_or_else(|| RunnerError::Runtime("Codex app/installed 不可用".into()))?;
        let mut catalog = Catalog::default();
        for app in apps {
            if app.callable {
                catalog.checked.insert(app.id.clone(), app.named_tether());
            }
            if app.named_tether() {
                named.insert(app.id.clone());
            }
        }
        for (id, group) in tools {
            // 前四个工具构成完整的会话控制组合，另两个只参与插件和名称的交叉确认。
            let core = [
                "start_session",
                "list_workspaces",
                "list_session_changes",
                "get_request_result",
                "list_sessions",
                "get_session_history",
            ];
            let count = core.iter().filter(|&&name| group.contains(name)).count();
            let plugin = group.iter().any(|name| {
                name.starts_with("agent-group.")
                    || name.starts_with("task-board.")
                    || name.contains(".agent-group.")
                    || name.contains(".task-board.")
            });
            if (plugin && count >= 2) || core[..4].iter().all(|&name| group.contains(name)) {
                named.insert(id);
            } else if count == 0 {
                named.remove(&id);
            }
        }
        // 仅完整目录中的合法 ID 能进入缓存和两种配置，保留键不能用于禁用单个应用。
        for id in named {
            if id.is_empty()
                || id == "_default"
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err(RunnerError::Runtime(
                    "Tether connector_id 不是合法的独立配置键".into(),
                ));
            }
            catalog.tether.insert(id);
        }
        Ok(catalog)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstalledApp {
    id: String,
    runtime_name: Option<String>,
    enabled: bool,
    callable: bool,
}

impl InstalledApp {
    fn named_tether(&self) -> bool {
        self.runtime_name.as_deref().is_some_and(is_tether_name)
    }
}

fn is_tether_name(name: &str) -> bool {
    name.split_whitespace()
        .collect::<String>()
        .eq_ignore_ascii_case("tether")
}

// toolListMeta 是不透明对象，兼容 connectorId 字段和以 ID 为键的目录。
fn collect_connector_names(meta: &Value, key: Option<&str>, named: &mut BTreeSet<String>) {
    match meta {
        Value::Array(items) => {
            for item in items {
                collect_connector_names(item, None, named);
            }
        }
        Value::Object(fields) => {
            if meta["connectorName"].as_str().is_some_and(is_tether_name) {
                if let Some(id) = meta["connectorId"]
                    .as_str()
                    .or_else(|| meta["connector_id"].as_str())
                    .or_else(|| meta["id"].as_str())
                    .or(key)
                {
                    named.insert(id.into());
                }
            }
            for (key, value) in fields {
                collect_connector_names(value, Some(key), named);
            }
        }
        _ => {}
    }
}

#[derive(Clone, Default)]
struct Catalog {
    tether: BTreeSet<String>,
    // 已完整扫描的可调用 ID 及名称是否匹配。新出现、从禁用变为可调用或名称匹配变化时重扫。
    checked: BTreeMap<String, bool>,
}

#[derive(Clone, PartialEq)]
struct Stamp {
    binary: PathBuf,
    modified: [Option<SystemTime>; 3],
}

#[derive(Default)]
struct ProbeState {
    confirmed: Option<(Stamp, Instant, Catalog)>,
    running: bool,
    waiters: Vec<Arc<crate::runner::RunnerWake>>,
    failure: Option<String>,
}

#[derive(Default)]
struct ProbeSlot {
    state: Mutex<ProbeState>,
}

static PROBES: LazyLock<Mutex<BTreeMap<PathBuf, Arc<ProbeSlot>>>> = LazyLock::new(Mutex::default);

impl ProbeSlot {
    fn catalog(
        &self,
        stamp: &Stamp,
        request: &RunnerRequest,
        cancellation: &CancellationToken,
    ) -> Result<Catalog, RunnerError> {
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let mut state = self.state.lock().unwrap();
        while state.running {
            check_deadline(cancellation, deadline, "等待连接器探测")?;
            state.waiters.push(cancellation.wake.clone());
            drop(state);
            cancellation.wake.wait(Some(deadline));
            state = self.state.lock().unwrap();
            state
                .waiters
                .retain(|wake| !Arc::ptr_eq(wake, &cancellation.wake));
            if let Some(error) = &state.failure {
                return Err(RunnerError::Runtime(error.clone()));
            }
        }
        if let Some((previous, at, catalog)) = &state.confirmed {
            if previous == stamp && at.elapsed() < PROBE_TTL {
                return Ok(catalog.clone());
            }
        }
        state.running = true;
        state.failure = None;
        drop(state);

        // 独立探测进程在通知等待方前完成回收。不得与正式进程同时占用同一个取消令牌。
        let result = (|| {
            let mut server = AppServer::start(
                &stamp.binary,
                request,
                cancellation,
                deadline,
                &BTreeSet::new(),
                None,
            )?;
            let apps = server.installed()?;
            server.scan(apps.as_deref())
        })();
        let mut state = self.state.lock().unwrap();
        state.running = false;
        match &result {
            Ok(catalog) => state.confirmed = Some((stamp.clone(), Instant::now(), catalog.clone())),
            Err(error) if !cancellation.is_cancelled() => state.failure = Some(error.to_string()),
            Err(_) => {}
        }
        for wake in state.waiters.drain(..) {
            wake.notify();
        }
        result
    }
}

enum Isolation<'a> {
    ConfirmedIsolated(AppServer<'a>, BTreeSet<String>),
    ConfirmedAbsent(AppServer<'a>),
    Unconfirmed(String),
}

fn prepare_server<'a>(
    binary: &Path,
    request: &RunnerRequest,
    cancellation: &'a CancellationToken,
) -> Result<Isolation<'a>, RunnerError> {
    let home = codex_home(request.env.get("CODEX_HOME"))
        .ok_or_else(|| RunnerError::Runtime("无法定位 CODEX_HOME".into()))?;
    let home = request.workspace_path.join(home);
    let home = home.canonicalize().unwrap_or(home);
    let stamp = Stamp {
        binary: binary.to_owned(),
        modified: [
            binary.to_owned(),
            home.join("config.toml"),
            home.join("auth.json"),
        ]
        .map(|path| path.metadata().and_then(|m| m.modified()).ok()),
    };
    let slot = PROBES.lock().unwrap().entry(home).or_default().clone();
    let mut catalog = slot.catalog(&stamp, request, cancellation)?;
    let runner_mcp = RunnerMcp::read(request);
    for attempt in 0..=1 {
        let mut server = AppServer::start(
            binary,
            request,
            cancellation,
            Instant::now() + Duration::from_secs(5),
            &catalog.tether,
            runner_mcp.as_ref(),
        )?;
        let apps = server.installed()?;
        let installed = apps.as_deref().unwrap_or_default();
        if apps.is_none()
            || installed.iter().any(|app| {
                app.callable
                    && !catalog.tether.contains(&app.id)
                    && catalog.checked.get(&app.id) != Some(&app.named_tether())
            })
        {
            let current = server.scan(apps.as_deref())?;
            let restart = installed.iter().any(|app| {
                app.enabled
                    && app.callable
                    && current.tether.contains(&app.id)
                    && !catalog.tether.contains(&app.id)
            });
            catalog.tether.extend(current.tether);
            catalog.checked.extend(current.checked);
            if let Some((previous, _, cached)) = &mut slot.state.lock().unwrap().confirmed {
                if previous == &stamp {
                    cached.tether.extend(catalog.tether.iter().cloned());
                    cached.checked.extend(catalog.checked.clone());
                }
            }
            if restart && attempt == 0 {
                drop(server);
                continue;
            }
        }
        if let Some(app) = installed
            .iter()
            .find(|app| app.callable && catalog.tether.contains(&app.id))
        {
            return Ok(Isolation::Unconfirmed(format!(
                "Tether 连接器 {} 仍可调用",
                app.id
            )));
        }
        return Ok(if catalog.tether.is_empty() {
            Isolation::ConfirmedAbsent(server)
        } else {
            Isolation::ConfirmedIsolated(server, catalog.tether)
        });
    }
    unreachable!()
}

fn run_with_binary(
    binary: &Path,
    request: &RunnerRequest,
    control: &RunnerControl,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    let cancellation = control.cancellation();
    let prepared = prepare_server(binary, request, cancellation)
        .unwrap_or_else(|error| Isolation::Unconfirmed(error.to_string()));
    if cancellation.is_cancelled() {
        return Ok(RunnerOutcome::Cancelled);
    }
    let (server, disabled) = match prepared {
        Isolation::ConfirmedAbsent(server) => (server, BTreeSet::new()),
        Isolation::ConfirmedIsolated(server, disabled) => (server, disabled),
        Isolation::Unconfirmed(reason) => {
            return Err(RunnerError::Runtime(format!(
                "无法确认 Codex Tether 连接器隔离，已停止本轮：{reason}"
            )))
        }
    };
    let AppServer {
        mut process,
        output,
        ..
    } = server;
    let result = run_rpc(
        request,
        &disabled,
        process.stdin.as_mut().unwrap(),
        output,
        control,
        emit,
    );
    process.wait_for_exit(SHUTDOWN_GRACE)?;
    if cancellation.is_cancelled() {
        return Ok(RunnerOutcome::Cancelled);
    }
    result
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelPage {
    data: Vec<CatalogModel>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct CatalogModel {
    #[serde(alias = "slug")]
    model: String,
    #[serde(alias = "displayName")]
    display_name: Option<String>,
    #[serde(default, alias = "isDefault")]
    is_default: bool,
    #[serde(alias = "defaultReasoningEffort")]
    default_reasoning_level: Option<String>,
    #[serde(alias = "supportedReasoningEfforts")]
    supported_reasoning_levels: Option<Vec<ReasoningLevel>>,
    #[serde(alias = "serviceTiers")]
    service_tiers: Option<Vec<CatalogServiceTier>>,
    #[serde(alias = "additionalSpeedTiers")]
    additional_speed_tiers: Option<Vec<String>>,
    #[serde(alias = "defaultServiceTier")]
    default_service_tier: Option<String>,
}

#[derive(Deserialize)]
struct ReasoningLevel {
    #[serde(alias = "reasoningEffort")]
    effort: String,
}

#[derive(Deserialize)]
struct CatalogServiceTier {
    id: String,
    name: String,
    description: Option<String>,
}

fn read_models(binary: &Path) -> Option<Vec<CatalogModel>> {
    let deadline = Instant::now() + Duration::from_secs(4);
    let cancellation = CancellationToken::default();
    let mut command = Command::new(binary);
    command
        .args(["app-server", "--listen", "stdio://"])
        .envs(child_proxy_environment())
        .stdin(Stdio::piped());
    let mut process = CliProcess::spawn(command, &cancellation, Duration::ZERO).ok()??;
    let stdout = process.stdout.take().expect("已配置 stdout 管道");
    let input = process.stdin.as_mut().expect("已配置 stdin 管道");
    let (send, output) = mpsc::sync_channel(16);
    thread::Builder::new()
        .spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if send.send(line).is_err() {
                    break;
                }
            }
        })
        .ok()?;
    initialize(input).ok()?;
    let mut models = Vec::new();
    loop {
        let line = output
            .recv_timeout(deadline.checked_duration_since(Instant::now())?)
            .ok()?
            .ok()?;
        let message: RpcMessage = serde_json::from_str(&line).ok()?;
        let cursor = match message.id.as_ref().and_then(Value::as_str) {
            Some("initialize") if message.error.is_none() => {
                send_rpc(input, json!({"method": "initialized"})).ok()?;
                None
            }
            Some("models") if message.error.is_none() => {
                let page: ModelPage = serde_json::from_value(message.result).ok()?;
                models.extend(page.data);
                let Some(cursor) = page.next_cursor else {
                    return Some(models);
                };
                Some(cursor)
            }
            Some("initialize" | "models") => return None,
            _ => continue,
        };
        send_rpc(
            input,
            json!({"id":"models","method":"model/list","params":{"includeHidden":false,"cursor":cursor}}),
        ).ok()?;
    }
}

fn codex_service_tier(id: &str) -> &str {
    match id {
        "fast" => "priority",
        id => id,
    }
}

#[derive(Default, Deserialize)]
struct CodexConfig {
    model: Option<String>,
    model_reasoning_effort: Option<String>,
    service_tier: Option<String>,
}

impl CodexConfig {
    fn read(directory: Option<&Path>) -> Self {
        directory
            .and_then(|dir| fs::read_to_string(dir.join("config.toml")).ok())
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }
}

fn detect_options(directory: Option<&Path>, models: Option<Vec<CatalogModel>>) -> RunnerInfo {
    #[derive(Deserialize)]
    struct Cache {
        models: Vec<CatalogModel>,
    }
    let config = CodexConfig::read(directory);
    let configured_model = config
        .model
        .as_deref()
        .filter(|model| !model.trim().is_empty());
    let read_cache = || {
        let bytes = fs::read(directory?.join("models_cache.json")).ok()?;
        Some(serde_json::from_slice::<Cache>(&bytes).ok()?.models)
    };
    let (models, uncatalogued_model) =
        match models.filter(|models| models.iter().any(|model| !model.model.trim().is_empty())) {
            Some(mut models) => {
                let missing = configured_model
                    .filter(|name| !models.iter().any(|model| model.model == *name));
                if let Some(cached) = missing
                    .and_then(|name| read_cache()?.into_iter().find(|model| model.model == name))
                {
                    models.push(cached);
                    (models, None)
                } else {
                    (models, missing)
                }
            }
            None => (read_cache().unwrap_or_default(), None),
        };
    let default_model = configured_model.map(str::to_owned).or_else(|| {
        let mut visible = models.iter().filter(|model| !model.model.trim().is_empty());
        visible
            .clone()
            .find(|model| model.is_default)
            .or_else(|| visible.next())
            .map(|model| model.model.clone())
    });
    let mut info = RunnerInfo {
        default_model,
        default_thinking_level: config
            .model_reasoning_effort
            .as_deref()
            .filter(|level| !level.trim().is_empty())
            .map(str::to_owned),
        ..RunnerInfo::default()
    };
    for model in models {
        let slug = model.model;
        if slug.trim().is_empty() {
            continue;
        }
        if info.default_model.as_deref() == Some(&slug) && info.default_thinking_level.is_none() {
            info.default_thinking_level = model
                .default_reasoning_level
                .filter(|level| !level.trim().is_empty());
        }
        if let Some(name) = model.display_name.filter(|name| !name.trim().is_empty()) {
            info.model_display_names.insert(slug.clone(), name);
        }
        let entry = info.model_thinking_levels.entry(slug.clone());
        if let Entry::Vacant(entry) = &entry {
            info.detected_models.push(entry.key().clone());
        }
        let levels = entry.or_default();
        for level in model.supported_reasoning_levels.into_iter().flatten() {
            if level.effort.trim().is_empty() || levels.contains(&level.effort) {
                continue;
            }
            if !info.thinking_levels.contains(&level.effort) {
                info.thinking_levels.push(level.effort.clone());
            }
            levels.push(level.effort);
        }
        let mut tiers = vec![ServiceTierOption {
            id: "default".into(),
            label: "标准".into(),
            description: Some("默认速度与用量".into()),
        }];
        for tier in model
            .service_tiers
            .into_iter()
            .flatten()
            .map(|tier| ServiceTierOption {
                id: tier.id,
                label: tier.name,
                description: tier.description,
            })
            .chain(
                model
                    .additional_speed_tiers
                    .into_iter()
                    .flatten()
                    .map(|id| ServiceTierOption {
                        label: if id == "fast" {
                            "Fast".into()
                        } else {
                            id.clone()
                        },
                        id: codex_service_tier(&id).into(),
                        description: None,
                    }),
            )
        {
            let id = tier.id.trim();
            if !id.is_empty()
                && !tiers
                    .iter()
                    .any(|tier| codex_service_tier(&tier.id) == codex_service_tier(id))
            {
                tiers.push(ServiceTierOption {
                    id: id.into(),
                    ..tier
                });
            }
        }
        if tiers.len() > 1 {
            let default = config
                .service_tier
                .as_deref()
                .into_iter()
                .chain(model.default_service_tier.as_deref())
                .map(|id| codex_service_tier(id.trim()))
                .find_map(|id| tiers.iter().find(|tier| codex_service_tier(&tier.id) == id))
                .unwrap_or(&tiers[0]);
            info.model_default_service_tiers
                .insert(slug.clone(), default.id.clone());
            info.model_service_tiers.insert(slug, tiers);
        }
    }
    let added_model = if info.detected_models.is_empty() {
        info.default_model.as_deref()
    } else {
        uncatalogued_model
    };
    info.detected_models.extend(added_model.map(str::to_owned));
    // 没有专属元数据时，沿用目录汇总的通用思考档位。
    if info.thinking_levels.is_empty()
        && (info.model_thinking_levels.is_empty() || uncatalogued_model.is_some())
    {
        info.thinking_levels = ["low", "medium", "high", "xhigh"].map(String::from).into();
    }
    info.default_service_tier = info
        .default_model
        .as_ref()
        .and_then(|id| info.model_default_service_tiers.get(id))
        .cloned();
    info
}

#[derive(Default)]
struct SteerRequests {
    pending: VecDeque<RunnerSteer>,
    in_flight: Option<(String, RunnerSteer)>,
    next_id: u64,
}

#[derive(Default)]
struct ServerRequests {
    question: Option<PendingCodexQuestion>,
    approvals: ApprovalReplies<CodexApproval>,
}

struct CodexApproval {
    rpc_id: Value,
    permissions: Option<Value>,
    decisions: BTreeMap<String, Value>,
    deny: Value,
}

impl CodexApproval {
    fn reply(self, input: &mut impl Write, decision: ApprovalDecision) -> Result<(), RunnerError> {
        let selected = match decision {
            ApprovalDecision::Selected(id) => self.decisions.get(&id),
            ApprovalDecision::Denied => None,
        };
        let result = if let Some(permissions) = self.permissions {
            match selected.and_then(Value::as_str) {
                Some(scope @ ("turn" | "session")) => {
                    json!({"permissions": permissions, "scope": scope})
                }
                _ => json!({"permissions": {}, "scope": "turn"}),
            }
        } else {
            json!({"decision": selected.unwrap_or(&self.deny)})
        };
        send_rpc(input, json!({"id": self.rpc_id, "result": result}))
    }
}

fn approval_request(
    method: &str,
    id: Value,
    params: &Value,
    file_paths: Option<&str>,
) -> (RunnerApprovalRequest, CodexApproval) {
    let (title, permissions, choices) = match method {
        "item/permissions/requestApproval" => (
            "需要额外权限",
            Some(
                params["permissions"]
                    .as_object()
                    .map_or_else(|| json!({}), |permissions| json!(permissions)),
            ),
            vec![json!("turn"), json!("session"), json!("decline")],
        ),
        "item/fileChange/requestApproval" => (
            "需要修改文件",
            None,
            vec![json!("accept"), json!("acceptForSession"), json!("decline")],
        ),
        _ => (
            match params["kind"].as_str() {
                Some("writeStdin") => "需要写入命令输入",
                _ if params["networkApprovalContext"].is_object() => "需要访问网络",
                _ => "需要执行命令",
            },
            None,
            params["availableDecisions"]
                .as_array()
                .cloned()
                .unwrap_or_else(|| {
                    vec![json!("accept"), json!("acceptForSession"), json!("decline")]
                }),
        ),
    };
    let deny = if !choices.contains(&json!("decline")) && choices.contains(&json!("cancel")) {
        json!("cancel")
    } else {
        json!("decline")
    };
    let mut decisions = BTreeMap::new();
    let mut options = Vec::new();
    for choice in choices {
        let (key, label, allow) = match choice.as_str() {
            Some("accept") => ("accept", "允许一次", true),
            Some("turn") => ("turn", "本轮允许", true),
            Some("acceptForSession") => ("acceptForSession", "本会话始终允许", true),
            Some("session") => ("session", "本会话始终允许", true),
            Some("decline") => ("decline", "拒绝", false),
            Some("cancel") => ("cancel", "拒绝并中断本轮", false),
            _ if choice.get("acceptWithExecpolicyAmendment").is_some() => {
                ("execpolicy", "允许并记住命令规则", true)
            }
            _ if let Some(amendment) =
                choice.pointer("/applyNetworkPolicyAmendment/network_policy_amendment") =>
            {
                match amendment["action"].as_str() {
                    Some("allow") => ("network-allow", "允许并记住网络规则", true),
                    Some("deny") => ("network-deny", "拒绝并记住网络规则", false),
                    _ => continue,
                }
            }
            _ => continue,
        };
        if decisions.insert(key.into(), choice).is_none() {
            options.push(ApprovalOption {
                id: key.into(),
                label: label.into(),
                allow,
            });
        }
    }
    if !options
        .iter()
        .any(|option| !option.allow && option.id != "network-deny")
    {
        options.push(ApprovalOption {
            id: "decline".into(),
            label: "拒绝".into(),
            allow: false,
        });
        decisions.insert("decline".into(), deny.clone());
    }
    let permission_summary = permissions
        .as_ref()
        .filter(|value| !value.is_null())
        .or_else(|| {
            params
                .get("additionalPermissions")
                .filter(|value| !value.is_null())
        })
        .map(|value| value.to_string());
    let policy_summary = params["proposedExecpolicyAmendment"]
        .as_array()
        .filter(|_| decisions.contains_key("execpolicy"))
        .map(|rule| format!("命令规则：{}", json!(rule)));
    let detail = [
        params["command"].as_str(),
        file_paths,
        params["grantRoot"].as_str(),
        params
            .pointer("/networkApprovalContext/host")
            .and_then(Value::as_str),
        params["cwd"].as_str(),
        params["reason"].as_str(),
        permission_summary.as_deref(),
        policy_summary.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|text| !text.trim().is_empty())
    .collect::<Vec<_>>()
    .join("\n");
    (
        RunnerApprovalRequest {
            approval_id: Uuid::new_v4().to_string(),
            title: title.into(),
            detail: (!detail.is_empty()).then_some(detail),
            options,
        },
        CodexApproval {
            rpc_id: id,
            permissions,
            decisions,
            deny,
        },
    )
}

struct PendingCodexQuestion {
    rpc_id: Value,
    question_id: String,
    question_ids: HashSet<String>,
    rx: mpsc::Receiver<UserQuestionResponse>,
}

impl PendingCodexQuestion {
    fn reply(
        self,
        input: &mut impl Write,
        response: UserQuestionResponse,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        let mut answers = Map::new();
        if let UserQuestionResponse::Submitted(submitted) = response {
            for answer in submitted {
                if !self.question_ids.contains(&answer.id) {
                    continue;
                }
                let mut values = Vec::new();
                for value in answer.selected.into_iter().chain(
                    answer
                        .custom_text
                        .as_deref()
                        .map(str::trim)
                        .map(str::to_owned),
                ) {
                    if !value.trim().is_empty() && !values.contains(&value) {
                        values.push(value);
                    }
                }
                answers.insert(answer.id, json!({"answers": values}));
            }
        }
        let sent = send_rpc(
            input,
            json!({"id": self.rpc_id, "result": {"answers": answers}}),
        );
        sent.and(self.resolve(control, emit))
    }

    fn resolve(
        self,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        control.clear_question(&self.question_id);
        emit(RunnerEvent::QuestionResolved {
            question_id: self.question_id,
        })
    }
}

fn parse_questions(params: &Value) -> Vec<UserQuestion> {
    let nonblank = |value: &Value| {
        value
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
    };
    params["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|question| {
            Some(UserQuestion {
                id: nonblank(&question["id"])?,
                header: nonblank(&question["header"]),
                prompt: nonblank(&question["question"])?,
                options: question["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|option| {
                        let label = nonblank(&option["label"])?;
                        Some(UserQuestionOption {
                            value: label.clone(),
                            label,
                            description: option["description"].as_str().map(str::to_owned),
                        })
                    })
                    .collect(),
                multi_select: false,
                allow_custom: true,
                secret: question["isSecret"].as_bool().unwrap_or_default(),
            })
        })
        .collect()
}

fn run_rpc(
    request: &RunnerRequest,
    disabled: &BTreeSet<String>,
    input: impl Write,
    output: mpsc::Receiver<io::Result<String>>,
    control: &RunnerControl,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    let mut steers = SteerRequests::default();
    let mut requests = ServerRequests::default();
    let mut result = drive_server(
        request,
        disabled,
        (input, output),
        control,
        &mut steers,
        &mut requests,
        emit,
    );
    control.mark_turn_ended();
    if let Some(pending) = requests.question {
        let resolved = pending.resolve(control, emit);
        result = result.and_then(|outcome| resolved.map(|()| outcome));
    }
    let cleared = requests.approvals.clear(control, emit);
    result = result.and_then(|outcome| cleared.map(|()| outcome));
    for steer in steers
        .in_flight
        .into_iter()
        .map(|(_, steer)| steer)
        .chain(steers.pending)
    {
        let rejected = emit(RunnerEvent::SteerRejected(steer));
        result = result.and_then(|outcome| rejected.map(|()| outcome));
    }
    result
}

fn drive_server(
    request: &RunnerRequest,
    disabled: &BTreeSet<String>,
    (mut input, output): (impl Write, mpsc::Receiver<io::Result<String>>),
    control: &RunnerControl,
    steers: &mut SteerRequests,
    requests: &mut ServerRequests,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    let cancellation = control.cancellation();
    let cwd = request
        .workspace_path
        .to_str()
        .ok_or_else(|| RunnerError::Runtime("Codex 工作区路径必须是 UTF-8".into()))?;
    let native = NativeCommand::find(&request.prompt);
    let mut thread_start = thread_request(request, cwd, disabled);
    if let Some((command, invocation)) = native {
        match command {
            NativeCommand::New if invocation.arguments.is_empty() => {
                thread_start["method"] = json!("thread/start");
                thread_start["params"]
                    .as_object_mut()
                    .unwrap()
                    .remove("threadId");
                thread_start["params"]
                    .as_object_mut()
                    .unwrap()
                    .remove("excludeTurns");
                thread_start["params"]["ephemeral"] = json!(false);
            }
            NativeCommand::Resume if !invocation.arguments.is_empty() => {
                thread_start["method"] = json!("thread/resume");
                thread_start["params"]["threadId"] = json!(invocation.arguments.trim_end());
                thread_start["params"]
                    .as_object_mut()
                    .unwrap()
                    .remove("ephemeral");
                thread_start["params"]["excludeTurns"] = json!(true);
            }
            NativeCommand::New | NativeCommand::Compact if !invocation.arguments.is_empty() => {
                return Err(RunnerError::Runtime(format!(
                    "/{} 不接受参数",
                    invocation.name
                )));
            }
            NativeCommand::Resume => {
                return Err(RunnerError::Runtime("/resume 需要线程 ID".into()))
            }
            NativeCommand::Compact
            | NativeCommand::Fork
            | NativeCommand::Undo
            | NativeCommand::Rename
                if request.external_session_id.is_none() =>
            {
                return Err(RunnerError::Runtime(format!(
                    "/{} 需要现有 Codex 线程",
                    invocation.name
                )));
            }
            NativeCommand::Fork => {
                thread_start["method"] = json!("thread/fork");
                if !invocation.arguments.is_empty() {
                    thread_start["params"]["lastTurnId"] = json!(invocation.arguments.trim_end());
                }
            }
            _ => {}
        }
    }
    send_rpc(&mut input, thread_start)?;
    let mut turn: Option<CodexTurn> = None;
    let mut skills = None;
    let mut wait_for_skills = false;
    let mut cancel_deadline = None;
    let mut interrupt_sent = false;
    let mut fork_attempted = false;
    loop {
        while let Some(steer) = control.try_pop_steer() {
            steers.pending.push_back(steer);
        }
        let cancelled = cancellation.is_cancelled();
        if let Some(pending) = requests.question.as_ref() {
            let response = if cancelled {
                Some(UserQuestionResponse::Dismissed)
            } else {
                match pending.rx.try_recv() {
                    Ok(response) => Some(response),
                    Err(mpsc::TryRecvError::Disconnected) => Some(UserQuestionResponse::Dismissed),
                    Err(mpsc::TryRecvError::Empty) => None,
                }
            };
            if let Some(response) = response {
                requests
                    .question
                    .take()
                    .unwrap()
                    .reply(&mut input, response, control, emit)?;
            }
        }
        while let Some((approval_id, decision, reply)) = requests.approvals.pop_ready(cancelled) {
            let sent = reply.reply(&mut input, decision);
            control.clear_approval(&approval_id);
            sent.and(emit(RunnerEvent::ApprovalResolved { approval_id }))?;
        }
        if cancelled {
            let Some(turn) = &turn else {
                return Ok(RunnerOutcome::Cancelled);
            };
            let deadline = cancel_deadline.get_or_insert_with(|| Instant::now() + SHUTDOWN_GRACE);
            if Instant::now() >= *deadline {
                return Ok(RunnerOutcome::Cancelled);
            }
            if let (false, Some(turn_id)) = (interrupt_sent, &turn.turn_id) {
                send_rpc(
                    &mut input,
                    json!({
                        "id": "interrupt",
                        "method": "turn/interrupt",
                        "params": {"threadId": turn.thread_id, "turnId": turn_id}
                    }),
                )?;
                interrupt_sent = true;
            }
        } else if steers.in_flight.is_none() && !wait_for_skills {
            if let Some((turn, turn_id)) = turn
                .as_ref()
                .filter(|turn| turn.started)
                .and_then(|turn| Some((turn, turn.turn_id.as_deref()?)))
            {
                if steers.pending.front().is_some_and(|steer| {
                    skills.is_none()
                        && RunnerSlashInvocation::find(&steer.prompt, |_| true).is_some()
                }) {
                    send_rpc(&mut input, commands::skills_request(cwd))?;
                    wait_for_skills = true;
                } else if let Some(steer) = steers.pending.pop_front() {
                    steers.next_id += 1;
                    let id = format!("steer-{}", steers.next_id);
                    let input_items = skills
                        .as_ref()
                        .and_then(|skills| commands::skill_input(&steer.prompt, skills))
                        .map_or_else(
                            || user_input(&steer.prompt, &steer.images),
                            |(text, skill)| {
                                let mut items = user_input(&text, &steer.images);
                                items.push(skill);
                                items
                            },
                        );
                    let message = json!({
                        "id": id,
                        "method": "turn/steer",
                        "params": {
                            "threadId": turn.thread_id,
                            "expectedTurnId": turn_id,
                            "input": input_items,
                        },
                    });
                    steers.in_flight = Some((id, steer));
                    send_rpc(&mut input, message)?;
                }
            }
        }
        let line = match output.try_recv() {
            Ok(line) => line?,
            Err(mpsc::TryRecvError::Empty) => {
                control.wait_for_event(cancel_deadline);
                continue;
            }
            Err(mpsc::TryRecvError::Disconnected) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let message: RpcMessage = serde_json::from_str(&line)?;
        match (message.method.as_deref(), message.id) {
            (Some("item/tool/requestUserInput"), Some(id)) => {
                let questions = parse_questions(&message.params);
                if questions.is_empty() || cancellation.is_cancelled() {
                    send_rpc(&mut input, json!({"id": id, "result": {"answers": {}}}))?;
                    continue;
                }
                if let Some(previous) = requests.question.take() {
                    previous.reply(&mut input, UserQuestionResponse::Dismissed, control, emit)?;
                }
                let question_id = Uuid::new_v4().to_string();
                let rx = control.register_question(&question_id);
                requests.question = Some(PendingCodexQuestion {
                    rpc_id: id,
                    question_id: question_id.clone(),
                    question_ids: questions
                        .iter()
                        .map(|question| question.id.clone())
                        .collect(),
                    rx,
                });
                emit(RunnerEvent::QuestionRequested(RunnerQuestionRequest {
                    question_id,
                    message: None,
                    questions,
                }))?;
            }
            (
                Some(
                    method @ ("item/commandExecution/requestApproval"
                    | "item/fileChange/requestApproval"
                    | "item/permissions/requestApproval"),
                ),
                Some(id),
            ) => {
                let paths = turn
                    .as_ref()
                    .and_then(|turn| turn.file_changes.get(message.params["itemId"].as_str()?))
                    .map(String::as_str);
                let paths = paths.or_else(|| {
                    (method == "item/fileChange/requestApproval"
                        && message.params["grantRoot"].is_null())
                    .then_some(cwd)
                });
                let (approval, reply) = approval_request(method, id, &message.params, paths);
                if request.permission_mode == PermissionMode::CliDefault
                    && !cancellation.is_cancelled()
                {
                    requests.approvals.push(control, approval, reply, emit)?;
                } else {
                    // 两种显式沙箱模式均不通过回调提升沙箱权限。
                    reply.reply(&mut input, ApprovalDecision::Denied)?;
                }
            }
            (Some(method), Some(id)) => {
                let response = match method {
                    "mcpServer/elicitation/request" => {
                        json!({"id": id, "result": {"action": "decline", "content": null, "_meta": null}})
                    }
                    _ => {
                        json!({"id": id, "error": {"code": -32601, "message": format!("不支持的 Codex 请求：{method}")}})
                    }
                };
                send_rpc(&mut input, response)?;
            }
            (Some("serverRequest/resolved"), None) => {
                if let Some(approval_id) = requests
                    .approvals
                    .remove(|reply| reply.rpc_id == message.params["requestId"])
                {
                    control.clear_approval(&approval_id);
                    emit(RunnerEvent::ApprovalResolved { approval_id })?;
                }
            }
            (Some("account/rateLimits/updated"), None) => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct RateLimitsUpdated {
                    rate_limits: RateLimitSnapshot,
                }
                if let Ok(update) = serde_json::from_value::<RateLimitsUpdated>(message.params) {
                    emit(RunnerEvent::AccountUpdated(account_info(
                        update.rate_limits,
                        None,
                    )))?;
                }
            }
            (Some(method), None) => {
                if let Some(turn) = &mut turn {
                    if let Some(outcome) = turn.on_notification(method, message.params, emit)? {
                        return Ok(outcome);
                    }
                }
            }
            (None, Some(id)) => {
                if id.as_str() == Some("skills") {
                    wait_for_skills = false;
                    skills = Some(commands::parse_skills(message.result));
                    if let Some(active_turn) = turn.as_ref().filter(|turn| !turn.sent) {
                        let mut message = turn_request(request, cwd, &active_turn.thread_id);
                        if let Some((text, skill)) = skills
                            .as_ref()
                            .and_then(|skills| commands::skill_input(&request.prompt, skills))
                        {
                            let mut items = user_input(&text, &request.images);
                            items.push(skill);
                            message["params"]["input"] = json!(items);
                        }
                        send_rpc(&mut input, message)?;
                        emit(RunnerEvent::TurnDispatched)?;
                        turn.as_mut().unwrap().sent = true;
                    }
                    continue;
                }
                if steers
                    .in_flight
                    .as_ref()
                    .is_some_and(|(expected, _)| id.as_str() == Some(expected))
                {
                    let (_, steer) = steers.in_flight.take().unwrap();
                    let event = if message.error.is_none() && message.result["turnId"].is_string() {
                        RunnerEvent::SteerAccepted(steer)
                    } else {
                        RunnerEvent::SteerRejected(steer)
                    };
                    emit(event)?;
                    continue;
                }
                if let Some(error) = message.error {
                    if id.as_str() == Some("thread") && native.is_none() {
                        if fork_attempted {
                            return Err(RunnerError::Runtime(format!(
                                "该 Codex 会话正在系统终端中使用，自动分叉失败。请先退出终端中的 Codex 会话后重试。Codex: {}",
                                error.message
                            )));
                        }
                        if request.external_session_id.is_some()
                            && error
                                .message
                                .to_ascii_lowercase()
                                .contains("already has an active writer")
                        {
                            let mut fork = thread_request(request, cwd, disabled);
                            fork["method"] = json!("thread/fork");
                            send_rpc(&mut input, fork)?;
                            fork_attempted = true;
                            continue;
                        }
                    }
                    return Err(RunnerError::Runtime(format!(
                        "Codex {id}: {}",
                        error.message
                    )));
                }
                match id.as_str() {
                    Some("thread") => {
                        let response: ThreadResponse = serde_json::from_value(message.result)?;
                        let thread_id = response.thread.id;
                        emit(RunnerEvent::ExternalSessionId(thread_id.clone()))?;
                        let model = response.model.filter(|value| !value.trim().is_empty());
                        let thinking_level = response
                            .reasoning_effort
                            .filter(|value| !value.trim().is_empty());
                        let service_tier = response
                            .service_tier
                            .filter(|value| !value.trim().is_empty())
                            .map(|id| codex_service_tier(id.trim()).to_owned());
                        if model.is_some() || thinking_level.is_some() || service_tier.is_some() {
                            emit(RunnerEvent::ResolvedOptions {
                                model: model.clone(),
                                thinking_level,
                                service_tier,
                            })?;
                        }
                        if cancellation.is_cancelled() {
                            return Ok(RunnerOutcome::Cancelled);
                        }
                        let mut sent = true;
                        if let Some((command, invocation)) = native {
                            let (id, method, params) = match command {
                                NativeCommand::Fork
                                | NativeCommand::New
                                | NativeCommand::Resume => {
                                    return Ok(command_outcome(invocation.name));
                                }
                                NativeCommand::Compact => (
                                    "compact",
                                    "thread/compact/start",
                                    json!({"threadId": thread_id}),
                                ),
                                NativeCommand::Review => {
                                    let instructions = invocation.context();
                                    let target = if instructions.is_empty() {
                                        json!({"type": "uncommittedChanges"})
                                    } else {
                                        json!({"type": "custom", "instructions": instructions})
                                    };
                                    (
                                        "turn",
                                        "review/start",
                                        json!({"threadId": thread_id, "delivery": "inline", "target": target}),
                                    )
                                }
                                NativeCommand::Undo if invocation.arguments.is_empty() => (
                                    "undo_turns",
                                    "thread/turns/list",
                                    json!({"threadId": thread_id, "limit": 1, "sortDirection": "desc", "itemsView": "notLoaded"}),
                                ),
                                NativeCommand::Undo => (
                                    "undo",
                                    "thread/revert",
                                    json!({"threadId": thread_id, "beforeTurnId": invocation.arguments.trim_end()}),
                                ),
                                NativeCommand::Rename => {
                                    let name = invocation.context();
                                    if name.is_empty() {
                                        return Err(RunnerError::Runtime(
                                            "/rename 需要新线程名称".into(),
                                        ));
                                    }
                                    (
                                        "rename",
                                        "thread/name/set",
                                        json!({"threadId": thread_id, "name": name}),
                                    )
                                }
                            };
                            send_rpc(
                                &mut input,
                                json!({"id": id, "method": method, "params": params}),
                            )?;
                        } else if RunnerSlashInvocation::find(&request.prompt, |_| true).is_some() {
                            sent = false;
                            wait_for_skills = true;
                            send_rpc(&mut input, commands::skills_request(cwd))?;
                        } else {
                            send_rpc(&mut input, turn_request(request, cwd, &thread_id))?;
                            emit(RunnerEvent::TurnDispatched)?;
                        }
                        turn = Some(CodexTurn {
                            thread_id,
                            model,
                            sent,
                            ..Default::default()
                        });
                    }
                    Some("undo_turns") => {
                        let before_turn =
                            message.result["data"][0]["id"].as_str().ok_or_else(|| {
                                RunnerError::Runtime("当前 Codex 线程没有可撤销的轮次".into())
                            })?;
                        let active_turn = turn.as_ref().expect("已建立 Codex 线程");
                        send_rpc(
                            &mut input,
                            json!({
                                "id": "undo", "method": "thread/revert",
                                "params": {"threadId": active_turn.thread_id, "beforeTurnId": before_turn},
                            }),
                        )?;
                    }
                    Some("undo") => {
                        let response: ThreadResponse = serde_json::from_value(message.result)?;
                        emit(RunnerEvent::ExternalSessionId(response.thread.id))?;
                        return Ok(command_outcome("undo"));
                    }
                    Some("rename") => return Ok(command_outcome("rename")),
                    Some("turn") => {
                        if let Some(turn) = &mut turn {
                            let response: TurnResponse = serde_json::from_value(message.result)?;
                            turn.turn_id = Some(response.turn.id);
                        }
                    }
                    _ => {}
                }
            }
            (None, None) => {}
        }
    }
    if cancellation.is_cancelled() {
        Ok(RunnerOutcome::Cancelled)
    } else {
        let error = turn.and_then(|turn| turn.error);
        Err(RunnerError::Runtime(error.unwrap_or_else(|| {
            "Codex app-server 在收到 turn/completed 前结束输出".into()
        })))
    }
}

fn command_outcome(name: &str) -> RunnerOutcome {
    RunnerOutcome::Completed {
        summary: format!("Codex 已执行 /{name}"),
        changed_files: Vec::new(),
    }
}

fn initialize(input: &mut impl Write) -> Result<(), RunnerError> {
    send_rpc(
        input,
        json!({
            "id": "initialize",
            "method": "initialize",
            "params": {
                "clientInfo": {"name": "tether", "title": "Tether", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": true}
            }
        }),
    )
}

fn read_account_limits(cancellation: &CancellationToken) -> Result<RunnerAccountInfo, RunnerError> {
    let binary = binary_path().ok_or_else(|| RunnerError::BinaryNotFound("codex".into()))?;
    let mut command = Command::new(binary);
    command
        .args(["app-server", "--listen", "stdio://"])
        .envs(child_proxy_environment())
        .stdin(Stdio::piped());
    let mut process = CliProcess::spawn(command, cancellation, Duration::ZERO)?
        .ok_or_else(|| RunnerError::Runtime("Codex 额度探测已取消".into()))?;
    let stdout = process.stdout.take().expect("已配置 stdout 管道");
    let input = process.stdin.as_mut().expect("已配置 stdin 管道");
    initialize(input)?;
    for line in BufReader::new(stdout).lines() {
        let msg: RpcMessage = serde_json::from_str(&line?)?;
        match msg.id.as_ref().and_then(Value::as_str) {
            Some("initialize") if msg.error.is_none() => {
                send_rpc(input, json!({"method": "initialized"}))?;
                send_rpc(
                    input,
                    json!({"id": "limits", "method": "account/rateLimits/read"}),
                )?;
            }
            Some("limits") if msg.error.is_none() => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct RateLimitsResponse {
                    rate_limits: RateLimitSnapshot,
                    rate_limits_by_limit_id: Option<BTreeMap<String, RateLimitSnapshot>>,
                }
                let response: RateLimitsResponse = serde_json::from_value(msg.result)?;
                return Ok(account_info(
                    response.rate_limits,
                    response.rate_limits_by_limit_id,
                ));
            }
            Some("limits" | "initialize") => break,
            _ => {}
        }
    }
    Err(RunnerError::Runtime("Codex 未返回额度数据".into()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimitSnapshot {
    limit_id: Option<String>,
    limit_name: Option<String>,
    plan_type: Option<String>,
    primary: Option<RateLimitWindow>,
    secondary: Option<RateLimitWindow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimitWindow {
    used_percent: f64,
    window_duration_mins: Option<u64>,
    resets_at: Option<i64>,
}

fn account_info(
    snapshot: RateLimitSnapshot,
    buckets: Option<BTreeMap<String, RateLimitSnapshot>>,
) -> RunnerAccountInfo {
    let id = snapshot.limit_id.as_deref().unwrap_or("codex").to_owned();
    let plan = snapshot.plan_type.as_ref().map(|id| AccountPlan {
        id: id.clone(),
        label: match id.as_str() {
            "free" => "Free",
            "go" => "Go",
            "plus" => "Plus",
            "pro" => "Pro",
            "team" => "Team",
            "business" => "Business",
            "enterprise" => "Enterprise",
            "edu" => "Edu",
            _ => id,
        }
        .into(),
    });
    let mut buckets = buckets.unwrap_or_default();
    buckets.entry(id).or_insert(snapshot);
    let mut limits = Vec::new();
    for (bucket, snapshot) in buckets {
        for (id, label, window) in [
            ("primary", "主要额度", snapshot.primary),
            ("secondary", "次要额度", snapshot.secondary),
        ] {
            if let Some(window) = window {
                limits.push(AccountLimit {
                    id: if bucket == "codex" {
                        id.into()
                    } else {
                        format!("{bucket}:{id}")
                    },
                    label: snapshot
                        .limit_name
                        .as_deref()
                        .filter(|_| bucket != "codex")
                        .map_or_else(|| label.into(), |name| format!("{name} · {label}")),
                    used_percent: Some(window.used_percent),
                    used: None,
                    limit: None,
                    unit: None,
                    window_minutes: window.window_duration_mins,
                    resets_at_ms: window
                        .resets_at
                        .and_then(|seconds| seconds.checked_mul(1000)),
                    reached: window.used_percent >= 100.0,
                });
            }
        }
    }
    RunnerAccountInfo {
        runner_id: "codex".into(),
        state: if plan.is_none() && limits.is_empty() {
            AccountState::Unknown
        } else {
            AccountState::Ok
        },
        plan,
        limits,
        updated_at_ms: Some(now_ms()),
        message: None,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodexTokenUsage {
    last: CodexTokenBreakdown,
    total: CodexTokenBreakdown,
    model_context_window: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodexTokenBreakdown {
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: Option<u64>,
    output_tokens: u64,
    reasoning_output_tokens: u64,
    total_tokens: u64,
}

impl From<CodexTokenBreakdown> for TokenBreakdown {
    fn from(value: CodexTokenBreakdown) -> Self {
        Self {
            input_tokens: Some(value.input_tokens),
            cached_input_tokens: Some(value.cached_input_tokens),
            cache_write_tokens: value.cache_write_input_tokens,
            output_tokens: Some(value.output_tokens),
            reasoning_tokens: Some(value.reasoning_output_tokens),
            total_tokens: Some(value.total_tokens),
        }
    }
}

fn send_rpc(input: &mut impl Write, message: Value) -> Result<(), RunnerError> {
    let mut line = serde_json::to_vec(&message)?;
    line.push(b'\n');
    input.write_all(&line)?;
    input.flush()?;
    Ok(())
}

fn thread_request(request: &RunnerRequest, cwd: &str, disabled: &BTreeSet<String>) -> Value {
    let sandbox = match request.permission_mode {
        PermissionMode::CliDefault => None,
        PermissionMode::ReadOnly => Some("read-only"),
        PermissionMode::AutoExecute => Some("workspace-write"),
        PermissionMode::FullAccess => Some("danger-full-access"),
    };
    let mut params = json!({
        "cwd": cwd,
        "model": request.model,
        "config": {"features": {"default_mode_request_user_input": true}},
    });
    for id in disabled {
        params["config"]["apps"][id] = json!({
            "enabled": false, "omit_tools_from": ["direct", "deferred", "code_mode"]
        });
    }
    if let Some(service_tier) = request.service_tier.as_deref() {
        params["serviceTier"] = json!(codex_service_tier(service_tier));
    }
    if let Some(sandbox) = sandbox {
        params["approvalPolicy"] = json!("never");
        params["sandbox"] = json!(sandbox);
    }
    let method = if let Some(id) = &request.external_session_id {
        params["threadId"] = json!(id);
        params["excludeTurns"] = json!(true);
        "thread/resume"
    } else {
        params["ephemeral"] = json!(false);
        "thread/start"
    };
    json!({"id": "thread", "method": method, "params": params})
}

fn user_input(prompt: &str, images: &[ImageAttachment]) -> Vec<Value> {
    let mut input = Vec::new();
    if !prompt.trim().is_empty() {
        input.push(json!({"type": "text", "text": prompt, "text_elements": []}));
    }
    input.extend(
        images
            .iter()
            .map(|image| json!({"type": "localImage", "path": image.path})),
    );
    input
}

fn turn_request(request: &RunnerRequest, cwd: &str, thread_id: &str) -> Value {
    let sandbox = match request.permission_mode {
        PermissionMode::CliDefault => None,
        PermissionMode::ReadOnly => Some(json!({"type": "readOnly", "networkAccess": false})),
        PermissionMode::AutoExecute => Some(json!({
            "type": "workspaceWrite",
            "writableRoots": [],
            "networkAccess": true,
            "excludeTmpdirEnvVar": false,
            "excludeSlashTmp": false
        })),
        PermissionMode::FullAccess => Some(json!({"type": "dangerFullAccess"})),
    };
    let mut params = json!({
        "threadId": thread_id,
        "input": user_input(&request.prompt, &request.images),
        "cwd": cwd,
        "effort": request.thinking_level,
    });
    if let Some(service_tier) = request.service_tier.as_deref() {
        params["serviceTier"] = json!(codex_service_tier(service_tier));
    }
    if let Some(sandbox) = sandbox {
        params["approvalPolicy"] = json!("never");
        params["sandboxPolicy"] = sandbox;
    }
    json!({"id": "turn", "method": "turn/start", "params": params})
}

#[derive(Deserialize)]
struct RpcMessage {
    id: Option<Value>,
    method: Option<String>,
    error: Option<RpcError>,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    params: Value,
}

#[derive(Deserialize)]
struct RpcError {
    code: Option<i64>,
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadResponse {
    thread: ResourceId,
    model: Option<String>,
    reasoning_effort: Option<String>,
    service_tier: Option<String>,
}

#[derive(Deserialize)]
struct TurnResponse {
    turn: ResourceId,
}

#[derive(Deserialize)]
struct ResourceId {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delta {
    item_id: String,
    delta: String,
}

#[derive(Deserialize)]
struct ItemUpdate {
    item: Item,
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Item {
    AgentMessage {
        id: String,
        text: String,
    },
    Reasoning {
        id: String,
        summary: Vec<String>,
    },
    CommandExecution {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        command: String,
        #[serde(default, alias = "aggregated_output")]
        aggregated_output: Option<String>,
        #[serde(default, alias = "exit_code")]
        exit_code: Option<i32>,
    },
    FileChange {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        changes: Vec<FileChange>,
    },
    McpToolCall {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        kind: Option<ToolCallKind>,
        #[serde(default)]
        server: String,
        #[serde(default)]
        tool: String,
    },
    DynamicToolCall {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        kind: Option<ToolCallKind>,
        #[serde(default)]
        tool: String,
    },
    CollabAgentToolCall {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        kind: Option<ToolCallKind>,
        #[serde(default)]
        tool: String,
    },
    WebSearch {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        kind: Option<ToolCallKind>,
        #[serde(default)]
        query: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
struct FileChange {
    #[serde(default)]
    path: String,
    #[serde(default)]
    diff: Option<String>,
}

#[derive(Deserialize)]
struct TurnCompleted {
    turn: TurnResult,
}

#[derive(Deserialize)]
struct TurnResult {
    status: String,
    error: Option<RpcError>,
}

#[derive(Default)]
struct CodexTurn {
    sent: bool,
    thread_id: String,
    model: Option<String>,
    turn_id: Option<String>,
    started: bool,
    streamed_messages: HashSet<String>,
    streamed_summaries: HashSet<String>,
    changed_files: BTreeSet<String>,
    file_changes: BTreeMap<String, String>,
    error: Option<String>,
}

impl CodexTurn {
    fn on_notification(
        &mut self,
        method: &str,
        params: Value,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<Option<RunnerOutcome>, RunnerError> {
        if params["threadId"].as_str() != Some(&self.thread_id) {
            return Ok(None);
        }
        let turn_id = params["turnId"]
            .as_str()
            .or_else(|| params["turn"]["id"].as_str());
        if let (Some(expected), Some(id)) = (&self.turn_id, turn_id) {
            if expected != id {
                return Ok(None);
            }
        }
        let kind = match method {
            "thread/tokenUsage/updated" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct TokenUsageUpdated {
                    token_usage: CodexTokenUsage,
                }
                if let Ok(update) = serde_json::from_value::<TokenUsageUpdated>(params) {
                    let usage = update.token_usage;
                    emit(RunnerEvent::UsageUpdated(Box::new(SessionUsage {
                        model: self.model.clone(),
                        context: Some(ContextUsage {
                            used_tokens: usage.last.total_tokens,
                            window_tokens: usage.model_context_window,
                        }),
                        last_turn: Some(usage.last.into()),
                        session_total: Some(usage.total.into()),
                        updated_at_ms: now_ms(),
                        last_turn_metrics: None,
                    })))?;
                }
                None
            }
            "turn/started" => {
                self.turn_id = turn_id.map(str::to_owned);
                self.started = true;
                None
            }
            "item/agentMessage/delta" | "item/reasoning/summaryTextDelta" => {
                let Delta { item_id, delta } = serde_json::from_value(params)?;
                if delta.is_empty() {
                    return Ok(None);
                }
                if method == "item/agentMessage/delta" {
                    self.streamed_messages.insert(item_id);
                    Some(SessionEventKind::AssistantDelta { text: delta })
                } else {
                    self.streamed_summaries.insert(item_id);
                    Some(SessionEventKind::ThoughtDelta { text: delta })
                }
            }
            "item/commandExecution/outputDelta"
            | "item/fileChange/outputDelta"
            | "item/reasoning/textDelta"
            | "item/plan/delta" => {
                if params["delta"]
                    .as_str()
                    .is_some_and(|delta| !delta.is_empty())
                {
                    emit(RunnerEvent::Activity)?;
                }
                None
            }
            "item/mcpToolCall/progress" | "turn/diff/updated" => {
                emit(RunnerEvent::Activity)?;
                None
            }
            "turn/plan/updated" => SessionEventKind::plan(&params["plan"]),
            "item/started" | "item/completed" => {
                let ItemUpdate { item } = serde_json::from_value(params)?;
                self.on_item(item, method == "item/completed")
            }
            "error" => {
                if params["willRetry"].as_bool() == Some(false) {
                    self.error = params["error"]["message"].as_str().map(str::to_owned);
                }
                None
            }
            "turn/completed" => {
                let TurnCompleted { turn } = serde_json::from_value(params)?;
                return match turn.status.as_str() {
                    "completed" => Ok(Some(RunnerOutcome::Completed {
                        summary: "Codex 已完成".into(),
                        changed_files: std::mem::take(&mut self.changed_files)
                            .into_iter()
                            .collect(),
                    })),
                    "interrupted" => Ok(Some(RunnerOutcome::Cancelled)),
                    _ => Err(RunnerError::Runtime(
                        turn.error
                            .map(|error| error.message)
                            .or_else(|| self.error.take())
                            .unwrap_or_else(|| format!("Codex 返回状态 {}", turn.status)),
                    )),
                };
            }
            _ => None,
        };
        if let Some(kind) = kind {
            emit(RunnerEvent::Progress(kind.normalized()))?;
        }
        if matches!(
            method,
            "item/started" | "item/completed" | "turn/plan/updated"
        ) {
            emit(RunnerEvent::Activity)?;
        }
        Ok(None)
    }

    fn on_item(&mut self, item: Item, completed: bool) -> Option<SessionEventKind> {
        let mut content = Vec::new();
        let mut locations = Vec::new();
        let mut failed = false;
        let (call_id, kind, tool_name, summary, raw) = match item {
            Item::AgentMessage { id, text }
                if completed && !text.is_empty() && !self.streamed_messages.remove(&id) =>
            {
                return Some(SessionEventKind::AssistantDelta { text });
            }
            Item::Reasoning { id, summary }
                if completed && !summary.is_empty() && !self.streamed_summaries.remove(&id) =>
            {
                return Some(SessionEventKind::ThoughtDelta {
                    text: summary.join("\n"),
                });
            }
            Item::CommandExecution {
                id,
                command,
                status,
                aggregated_output,
                exit_code,
            } => {
                failed = exit_code.is_some_and(|code| code != 0);
                content.push(ToolCallContent::Terminal {
                    command: Some(command.clone()),
                    output: aggregated_output.unwrap_or_default(),
                    exit_code,
                    truncated: None,
                    original_bytes: None,
                });
                (
                    id,
                    ToolCallKind::Execute,
                    "commandExecution".into(),
                    command,
                    status,
                )
            }
            Item::FileChange {
                id,
                changes,
                status,
            } => {
                let mut paths = Vec::new();
                for change in changes.into_iter().filter(|c| !c.path.is_empty()) {
                    paths.push(change.path.clone());
                    locations.push(ToolLocation {
                        path: change.path.clone(),
                        line: None,
                    });
                    if let Some(diff) = change.diff {
                        content.push(ToolCallContent::Diff {
                            path: change.path,
                            patch: Some(diff),
                            old_text: None,
                            new_text: None,
                            truncated: None,
                            original_bytes: None,
                        });
                    }
                }
                let mut summary = paths.join("\n");
                if let Some(id) = id.as_ref().filter(|id| !id.is_empty()) {
                    if completed {
                        if let Some(previous) = self.file_changes.remove(id) {
                            if paths.is_empty() {
                                summary = previous;
                                paths = summary.lines().map(str::to_owned).collect();
                                locations = paths
                                    .iter()
                                    .map(|path| ToolLocation {
                                        path: path.clone(),
                                        line: None,
                                    })
                                    .collect();
                            }
                        }
                    } else {
                        self.file_changes.insert(id.clone(), summary.clone());
                    }
                }
                if completed && status.as_deref().is_none_or(|s| s == "completed") {
                    self.changed_files.extend(paths);
                }
                (id, ToolCallKind::Edit, "fileChange".into(), summary, status)
            }
            Item::McpToolCall {
                id,
                kind,
                server,
                tool,
                status,
            } => (
                id,
                kind.unwrap_or(ToolCallKind::Other),
                format!("{server}/{tool}"),
                String::new(),
                status,
            ),
            Item::DynamicToolCall {
                id,
                kind,
                tool,
                status,
            }
            | Item::CollabAgentToolCall {
                id,
                kind,
                tool,
                status,
            } => (
                id,
                kind.unwrap_or(ToolCallKind::Other),
                tool,
                String::new(),
                status,
            ),
            Item::WebSearch {
                id,
                kind,
                query,
                status,
            } => (
                id,
                kind.unwrap_or(ToolCallKind::Search),
                "webSearch".into(),
                query,
                status,
            ),
            _ => return None,
        };
        let status = match raw.as_deref() {
            Some("failed" | "declined" | "cancelled" | "interrupted") => ToolCallStatus::Failed,
            _ if failed => ToolCallStatus::Failed,
            Some("completed") => ToolCallStatus::Completed,
            _ if completed => ToolCallStatus::Completed,
            Some("pending") => ToolCallStatus::Pending,
            _ => ToolCallStatus::InProgress,
        };
        Some(SessionEventKind::ToolCall {
            tool_name,
            summary,
            ok: status.ok(),
            call_id,
            kind: Some(kind),
            status: Some(status),
            locations,
            content,
        })
    }
}
