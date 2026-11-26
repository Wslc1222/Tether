use super::{find_binary, shell_quote, ModelOptions};
use crate::{
    process::CliProcess, proxy::child_proxy_environment, AccessMode, AgentRunner,
    CancellationToken, ImageAttachment, RunnerBrand, RunnerControl, RunnerError, RunnerEvent,
    RunnerInfo, RunnerOutcome, RunnerQuestionRequest, RunnerRequest, RunnerSteer, SessionEventKind,
    UserQuestion, UserQuestionOption, UserQuestionResponse,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet, HashSet, VecDeque},
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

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

    fn detect(&self) -> RunnerInfo {
        let binary_path = binary_path();
        let directory = env::var_os("CODEX_HOME")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::home_dir().map(|home| home.join(".codex")));
        let ModelOptions {
            detected_models,
            default_model,
            default_thinking_level,
            thinking_levels,
            model_thinking_levels,
        } = detect_options(directory.as_deref());
        RunnerInfo {
            id: self.id().into(),
            display_name: "Codex".into(),
            available: binary_path.is_some(),
            binary_path,
            detected_models,
            default_model,
            default_thinking_level,
            thinking_levels,
            model_thinking_levels,
            supports_images: self.supports_images(),
            supports_steer: self.supports_steer(),
            brand: self.brand(),
        }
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
        request: RunnerRequest,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        let cancellation = control.cancellation();
        let binary = binary_path().ok_or_else(|| RunnerError::BinaryNotFound(self.id().into()))?;
        let mut command = Command::new(binary);
        command
            .current_dir(&request.workspace_path)
            .args(["app-server", "--listen", "stdio://"])
            .envs(child_proxy_environment())
            .stdin(Stdio::piped());
        let Some(mut process) = CliProcess::spawn(command, cancellation, SHUTDOWN_GRACE)? else {
            return Ok(RunnerOutcome::Cancelled);
        };
        let stdout = process.stdout.take().expect("已配置 stdout 管道");
        let (send, output) = mpsc::sync_channel(32);
        thread::Builder::new().spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if send.send(line).is_err() {
                    break;
                }
            }
        })?;
        let result = run_rpc(
            &request,
            process.stdin.as_mut().expect("已配置 stdin 管道"),
            output,
            control,
            emit,
        );
        // turn/completed 之后关闭 stdin，让 app-server 完成会话收尾。
        process.wait_for_exit(SHUTDOWN_GRACE)?;
        if cancellation.is_cancelled() {
            return Ok(RunnerOutcome::Cancelled);
        }
        result
    }

    fn terminal_handoff_command(&self, external_session_id: &str) -> Option<String> {
        Some(format!(
            "codex resume -- {}",
            shell_quote(external_session_id)
        ))
    }
}

fn binary_path() -> Option<PathBuf> {
    find_binary("codex", Some(PathBuf::from("/opt/homebrew/bin/codex")))
}

fn detect_options(directory: Option<&Path>) -> ModelOptions {
    #[derive(Deserialize)]
    struct Cache {
        models: Vec<Model>,
    }
    #[derive(Deserialize)]
    struct Model {
        slug: String,
        default_reasoning_level: Option<String>,
        supported_reasoning_levels: Option<Vec<ReasoningLevel>>,
    }
    #[derive(Deserialize)]
    struct ReasoningLevel {
        effort: String,
    }
    #[derive(Deserialize)]
    struct Config {
        model: Option<String>,
        model_reasoning_effort: Option<String>,
    }

    let config = directory
        .and_then(|dir| fs::read_to_string(dir.join("config.toml")).ok())
        .and_then(|text| toml::from_str::<Config>(&text).ok());
    let (mut default_model, mut default_thinking_level) = config
        .map(|config| {
            (
                config.model.filter(|value| !value.trim().is_empty()),
                config
                    .model_reasoning_effort
                    .filter(|value| !value.trim().is_empty()),
            )
        })
        .unwrap_or_default();
    let mut detected_models = Vec::new();
    let mut thinking_levels = Vec::new();
    let mut model_thinking_levels = BTreeMap::<_, Vec<_>>::new();
    if let Some(cache) = directory
        .and_then(|dir| fs::read(dir.join("models_cache.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<Cache>(&bytes).ok())
    {
        for model in cache.models {
            if model.slug.trim().is_empty() {
                continue;
            }
            if default_model.get_or_insert_with(|| model.slug.clone()) == &model.slug
                && default_thinking_level.is_none()
            {
                default_thinking_level = model
                    .default_reasoning_level
                    .filter(|value| !value.trim().is_empty());
            }
            let entry = model_thinking_levels.entry(model.slug);
            if let Entry::Vacant(entry) = &entry {
                detected_models.push(entry.key().clone());
            }
            let levels = entry.or_default();
            for level in model.supported_reasoning_levels.into_iter().flatten() {
                if level.effort.trim().is_empty() || levels.contains(&level.effort) {
                    continue;
                }
                if !thinking_levels.contains(&level.effort) {
                    thinking_levels.push(level.effort.clone());
                }
                levels.push(level.effort);
            }
        }
    }
    if detected_models.is_empty() {
        detected_models.extend(default_model.iter().cloned());
        thinking_levels = ["low", "medium", "high", "xhigh"].map(String::from).into();
    }
    ModelOptions {
        detected_models,
        default_model,
        default_thinking_level,
        thinking_levels,
        model_thinking_levels,
    }
}

#[derive(Default)]
struct SteerRequests {
    pending: VecDeque<RunnerSteer>,
    in_flight: Option<(String, RunnerSteer)>,
    next_id: u64,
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
    input: impl Write,
    output: mpsc::Receiver<io::Result<String>>,
    control: &RunnerControl,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    let mut steers = SteerRequests::default();
    let mut pending_question = None;
    let mut result = drive_server(
        request,
        input,
        output,
        control,
        &mut steers,
        &mut pending_question,
        emit,
    );
    if let Some(pending) = pending_question {
        let resolved = pending.resolve(control, emit);
        result = result.and_then(|outcome| resolved.map(|()| outcome));
    }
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
    mut input: impl Write,
    output: mpsc::Receiver<io::Result<String>>,
    control: &RunnerControl,
    steers: &mut SteerRequests,
    pending_question: &mut Option<PendingCodexQuestion>,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    let cancellation = control.cancellation();
    let cwd = request
        .workspace_path
        .to_str()
        .ok_or_else(|| RunnerError::Runtime("Codex 工作区路径必须是 UTF-8".into()))?;
    send_rpc(
        &mut input,
        json!({
            "id": "initialize",
            "method": "initialize",
            "params": {
                "clientInfo": {"name": "tether", "title": "Tether", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": true}
            }
        }),
    )?;
    let mut turn: Option<CodexTurn> = None;
    let mut cancel_deadline = None;
    let mut interrupt_sent = false;
    let mut fork_attempted = false;
    loop {
        while let Some(steer) = control.try_pop_steer() {
            steers.pending.push_back(steer);
        }
        let cancelled = cancellation.is_cancelled();
        if let Some(pending) = pending_question.as_ref() {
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
                pending_question
                    .take()
                    .unwrap()
                    .reply(&mut input, response, control, emit)?;
            }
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
        } else if steers.in_flight.is_none() {
            if let Some((turn, turn_id)) = turn
                .as_ref()
                .filter(|turn| turn.started)
                .and_then(|turn| Some((turn, turn.turn_id.as_deref()?)))
            {
                if let Some(steer) = steers.pending.pop_front() {
                    steers.next_id += 1;
                    let id = format!("steer-{}", steers.next_id);
                    let message = json!({
                        "id": id,
                        "method": "turn/steer",
                        "params": {
                            "threadId": turn.thread_id,
                            "expectedTurnId": turn_id,
                            "input": user_input(&steer.prompt, &steer.images),
                        },
                    });
                    steers.in_flight = Some((id, steer));
                    send_rpc(&mut input, message)?;
                }
            }
        }
        let line = match output.recv_timeout(Duration::from_millis(25)) {
            Ok(line) => line?,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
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
                if let Some(previous) = pending_question.take() {
                    previous.reply(&mut input, UserQuestionResponse::Dismissed, control, emit)?;
                }
                let question_id = Uuid::new_v4().to_string();
                let rx = control.register_question(&question_id);
                *pending_question = Some(PendingCodexQuestion {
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
            (Some(method), Some(id)) => {
                let response = match method {
                    "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                        json!({"id": id, "result": {"decision": "decline"}})
                    }
                    "item/permissions/requestApproval" => {
                        json!({"id": id, "result": {"permissions": {}, "scope": "turn"}})
                    }
                    "mcpServer/elicitation/request" => {
                        json!({"id": id, "result": {"action": "decline", "content": null, "_meta": null}})
                    }
                    _ => {
                        json!({"id": id, "error": {"code": -32601, "message": format!("不支持的 Codex 请求：{method}")}})
                    }
                };
                send_rpc(&mut input, response)?;
            }
            (Some(method), None) => {
                if let Some(turn) = &mut turn {
                    if let Some(outcome) = turn.on_notification(method, message.params, emit)? {
                        return Ok(outcome);
                    }
                }
            }
            (None, Some(id)) => {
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
                    if id.as_str() == Some("thread") {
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
                            let mut fork = thread_request(request, cwd);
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
                    Some("initialize") => {
                        send_rpc(&mut input, json!({"method": "initialized"}))?;
                        send_rpc(&mut input, thread_request(request, cwd))?;
                    }
                    Some("thread") => {
                        let response: ThreadResponse = serde_json::from_value(message.result)?;
                        let thread_id = response.thread.id;
                        emit(RunnerEvent::ExternalSessionId(thread_id.clone()))?;
                        let model = response.model.filter(|value| !value.trim().is_empty());
                        let thinking_level = response
                            .reasoning_effort
                            .filter(|value| !value.trim().is_empty());
                        if model.is_some() || thinking_level.is_some() {
                            emit(RunnerEvent::ResolvedOptions {
                                model,
                                thinking_level,
                            })?;
                        }
                        if cancellation.is_cancelled() {
                            return Ok(RunnerOutcome::Cancelled);
                        }
                        send_rpc(&mut input, turn_request(request, cwd, &thread_id))?;
                        turn = Some(CodexTurn {
                            thread_id,
                            ..Default::default()
                        });
                    }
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

fn send_rpc(input: &mut impl Write, message: Value) -> Result<(), RunnerError> {
    let mut line = serde_json::to_vec(&message)?;
    line.push(b'\n');
    input.write_all(&line)?;
    input.flush()?;
    Ok(())
}

fn thread_request(request: &RunnerRequest, cwd: &str) -> Value {
    let sandbox = match request.access_mode {
        AccessMode::ReadOnly => "read-only",
        AccessMode::AutoExecute => "workspace-write",
    };
    let mut params = json!({
        "cwd": cwd,
        "model": request.model,
        "approvalPolicy": "never",
        "sandbox": sandbox,
        "config": {"features": {"default_mode_request_user_input": true}},
    });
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
    let sandbox = match request.access_mode {
        AccessMode::ReadOnly => json!({"type": "readOnly", "networkAccess": false}),
        AccessMode::AutoExecute => json!({
            "type": "workspaceWrite",
            "writableRoots": [],
            "networkAccess": true,
            "excludeTmpdirEnvVar": false,
            "excludeSlashTmp": false
        }),
    };
    json!({"id": "turn", "method": "turn/start", "params": {
        "threadId": thread_id,
        "input": user_input(&request.prompt, &request.images),
        "cwd": cwd,
        "approvalPolicy": "never",
        "sandboxPolicy": sandbox,
        "effort": request.thinking_level,
    }})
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
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadResponse {
    thread: ResourceId,
    model: Option<String>,
    reasoning_effort: Option<String>,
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
        command: String,
        status: String,
        exit_code: Option<i64>,
    },
    FileChange {
        changes: Vec<FileChange>,
        status: String,
    },
    McpToolCall {
        server: String,
        tool: String,
        status: String,
    },
    DynamicToolCall {
        tool: String,
        status: String,
    },
    CollabAgentToolCall {
        tool: String,
        status: String,
    },
    WebSearch {
        query: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
struct FileChange {
    path: String,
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
    thread_id: String,
    turn_id: Option<String>,
    started: bool,
    streamed_messages: HashSet<String>,
    streamed_summaries: HashSet<String>,
    changed_files: BTreeSet<String>,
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
            emit(RunnerEvent::Progress(kind))?;
        }
        Ok(None)
    }

    fn on_item(&mut self, item: Item, completed: bool) -> Option<SessionEventKind> {
        let (tool_name, summary, ok) = match item {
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
                command,
                status,
                exit_code,
            } => (
                "commandExecution".into(),
                command,
                completed.then(|| status == "completed" && exit_code.unwrap_or_default() == 0),
            ),
            Item::FileChange { changes, status } => {
                let paths: Vec<_> = changes.into_iter().map(|change| change.path).collect();
                let ok = completed.then(|| status == "completed");
                if ok == Some(true) {
                    self.changed_files.extend(paths.iter().cloned());
                }
                ("fileChange".into(), paths.join("\n"), ok)
            }
            Item::McpToolCall {
                server,
                tool,
                status,
            } => (
                format!("{server}/{tool}"),
                String::new(),
                completed.then(|| status == "completed"),
            ),
            Item::DynamicToolCall { tool, status } | Item::CollabAgentToolCall { tool, status } => {
                (
                    tool,
                    String::new(),
                    completed.then(|| status == "completed"),
                )
            }
            Item::WebSearch { query } => ("webSearch".into(), query, completed.then_some(true)),
            _ => return None,
        };
        Some(SessionEventKind::ToolCall {
            tool_name,
            summary,
            ok,
        })
    }
}
