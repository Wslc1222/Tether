use super::{commands, resolve_model, split_model_effort, ModelOptions};
use crate::runners::ApprovalReplies;
use crate::{
    process::CliProcess, proxy::child_proxy_environment, storage::now_ms, ApprovalDecision,
    ApprovalOption, ContextUsage, PermissionMode, RunnerApprovalRequest, RunnerControl,
    RunnerError, RunnerEvent, RunnerOutcome, RunnerQuestionRequest, RunnerRequest,
    RunnerSlashCommand, RunnerSlashInvocation, SessionEventKind, SessionUsage, TokenBreakdown,
    UserQuestion, UserQuestionOption, UserQuestionResponse,
};
use crate::{ToolCallContent, ToolCallKind, ToolCallStatus, ToolLocation};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[cfg(test)]
mod tests;

const CANCEL_GRACE: Duration = Duration::from_secs(2);

pub(super) fn run_with_control(
    binary: &Path,
    request: &RunnerRequest,
    models: &ModelOptions,
    catalog: &commands::AcpCatalog,
    control: &RunnerControl,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    let cancellation = control.cancellation();
    let args: &[&str] = match request.permission_mode {
        PermissionMode::ReadOnly => &["acp", "--stdio", "--sandbox"],
        PermissionMode::CliDefault | PermissionMode::AutoExecute | PermissionMode::FullAccess => {
            &["acp", "--stdio"]
        }
    };
    let mut session = AcpSession::new(request, models);
    let mut first_legacy_failure = None;
    loop {
        let mut command = Command::new(binary);
        command
            .current_dir(&request.workspace_path)
            .args(args)
            .envs(child_proxy_environment())
            .envs(&request.env)
            .stdin(Stdio::piped());
        let Some(mut process) = CliProcess::spawn(command, cancellation, CANCEL_GRACE)? else {
            control.mark_turn_ended();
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
            &session,
            BufWriter::new(process.stdin.as_mut().expect("已配置 stdin 管道")),
            output,
            control,
            catalog,
            emit,
        );
        if !matches!(result, Ok(RpcOutcome::Retry(..))) {
            control.mark_turn_ended();
        }
        let exit = process.wait_for_exit(CANCEL_GRACE);
        if cancellation.is_cancelled() {
            control.mark_turn_ended();
            return Ok(RunnerOutcome::Cancelled);
        }
        let outcome = match (result, first_legacy_failure.take()) {
            (Err(error), Some(first)) => {
                let detail = match error {
                    RunnerError::Runtime(message) => message,
                    other => other.to_string(),
                };
                return Err(RunnerError::Runtime(format!(
                    "{detail}（首次尝试：{first}）"
                )));
            }
            (result, _) => result?,
        };
        exit?;
        match outcome {
            RpcOutcome::Finished(outcome) => return Ok(outcome),
            RpcOutcome::Retry(id, legacy_failure) => {
                session.recovery_id = Some(id);
                first_legacy_failure = legacy_failure;
            }
        }
        // 首次进程已关闭 stdin 并回收。恢复同一会话，退避期间仍可取消。
        let delay = if cfg!(test) { 2 } else { 20 };
        for _ in 0..delay {
            if cancellation.is_cancelled() {
                control.mark_turn_ended();
                return Ok(RunnerOutcome::Cancelled);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

struct AcpSession<'a> {
    request: &'a RunnerRequest,
    models: &'a ModelOptions,
    recovery_id: Option<String>,
}

impl<'a> AcpSession<'a> {
    fn new(request: &'a RunnerRequest, models: &'a ModelOptions) -> Self {
        Self {
            request,
            models,
            recovery_id: None,
        }
    }
}

#[derive(Debug)]
enum RpcOutcome {
    Finished(RunnerOutcome),
    Retry(String, Option<String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    Initialize = 1,
    Session,
    Mode,
    Model,
    ThoughtLevel,
    Prompt,
    LegacyModel,
}

#[derive(Deserialize)]
struct RpcMessage {
    id: Option<Value>,
    method: Option<String>,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    result: Value,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn requires_legacy_model(&self, reason: &str, model: &str, has_model_list: bool) -> bool {
        // 兼容旧版对带档位完整 ID 返回的特定错误，避免泛化到任意 invalid 参数。
        let legacy_id = !has_model_list
            && self.code == -32603
            && reason == "invalid model"
            && split_model_effort(model).is_some();
        let unsupported_config = self.code == -32601
            || [
                "method not found",
                "unknown method",
                "unsupported method",
                "method not supported",
                "set_config_option is not supported",
                "unknown config option",
                "unrecognized config option",
                "unsupported config option",
                "config option not found",
                "config option not supported",
                "config option is not supported",
                "unknown configid",
                "unsupported configid",
            ]
            .iter()
            .any(|phrase| reason.contains(phrase));
        unsupported_config || legacy_id
    }
}

struct ServerRequests<'a> {
    catalog: &'a commands::AcpCatalog,
    question: Option<PendingElicitation>,
    approvals: ApprovalReplies<AcpApproval>,
}

struct AcpApproval {
    rpc_id: Value,
    options: Vec<AcpApprovalOption>,
}

struct AcpApprovalOption {
    choice: ApprovalOption,
    rejects: bool,
}

impl AcpApproval {
    fn reply(self, input: &mut impl Write, decision: ApprovalDecision) -> Result<(), RunnerError> {
        let option = match decision {
            ApprovalDecision::Selected(id) => {
                self.options.iter().find(|option| option.choice.id == id)
            }
            ApprovalDecision::Denied => None,
        };
        let outcome = match option {
            Some(option) => json!({"outcome": "selected", "optionId": option.choice.id}),
            None => json!({"outcome": "cancelled"}),
        };
        send_rpc(
            input,
            json!({"jsonrpc": "2.0", "id": self.rpc_id, "result": {"outcome": outcome}}),
        )
    }
}

fn approval_options(params: &Value) -> Vec<AcpApprovalOption> {
    params["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let id = option["optionId"].as_str()?;
            let fallback_kind = id.replace('-', "_");
            let kind = option["kind"].as_str().unwrap_or(&fallback_kind);
            let (label, allow, rejects) = match kind {
                "allow_once" => ("允许一次", true, false),
                "allow_always" => ("始终允许", true, false),
                "reject_once" | "deny_once" => ("拒绝", false, true),
                "reject_always" | "deny_always" => ("始终拒绝", false, true),
                _ => (option["name"].as_str()?, false, false),
            };
            Some(AcpApprovalOption {
                choice: ApprovalOption {
                    id: id.into(),
                    label: label.into(),
                    allow,
                },
                rejects,
            })
        })
        .collect()
}

struct QuestionField {
    key: String,
    other_key: Option<String>,
    multi_select: bool,
    free_text: bool,
}

struct PendingElicitation {
    rpc_id: Value,
    question_id: String,
    fields: Vec<QuestionField>,
    rx: mpsc::Receiver<UserQuestionResponse>,
}

impl PendingElicitation {
    fn poll(&self, cancelled: bool) -> Option<Value> {
        if cancelled {
            return Some(json!({"action": "cancel"}));
        }
        match self.rx.try_recv() {
            Ok(UserQuestionResponse::Submitted(answers)) => {
                let mut content = Map::new();
                for answer in answers {
                    let Some(field) = self.fields.iter().find(|field| field.key == answer.id)
                    else {
                        continue;
                    };
                    let custom = answer.custom_text.as_deref().unwrap_or_default().trim();
                    if field.free_text {
                        content.insert(field.key.clone(), json!(custom));
                    } else if let Some(first) = answer.selected.first() {
                        let selected = if field.multi_select {
                            json!(answer.selected)
                        } else {
                            json!(first)
                        };
                        content.insert(field.key.clone(), selected);
                    }
                    if let Some(other_key) = &field.other_key {
                        content.insert(other_key.clone(), json!(custom));
                    }
                }
                Some(json!({"action": "accept", "content": content}))
            }
            Ok(UserQuestionResponse::Dismissed) | Err(mpsc::TryRecvError::Disconnected) => {
                Some(json!({"action": "decline"}))
            }
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }

    fn reply(
        self,
        input: &mut impl Write,
        result: Value,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        let sent = send_rpc(
            input,
            json!({"jsonrpc": "2.0", "id": self.rpc_id, "result": result}),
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

fn parse_questions(params: &Value) -> (Vec<UserQuestion>, Vec<QuestionField>) {
    let Some(properties) = params["requestedSchema"]["properties"].as_object() else {
        return (Vec::new(), Vec::new());
    };
    let mut keys: Vec<&str> = properties
        .keys()
        .map(String::as_str)
        .filter(|key| !key.ends_with("_other"))
        .collect();
    keys.sort_by_cached_key(|&key| {
        let number = key.strip_prefix('q').filter(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
        });
        match number {
            Some(number) => {
                let digits = number.trim_start_matches('0');
                (false, digits.len(), digits, key)
            }
            None => (true, 0, "", key),
        }
    });
    keys.into_iter()
        .filter_map(|key| {
            let property = &properties[key];
            let (multi_select, variants, enumeration) = match property["type"].as_str()? {
                "string" => (
                    false,
                    property["oneOf"].as_array(),
                    property["enum"].as_array(),
                ),
                "array" => {
                    let items = &property["items"];
                    let variants = items["anyOf"].as_array();
                    let enumeration = items["enum"].as_array();
                    if variants.is_none() && enumeration.is_none() {
                        return None;
                    }
                    (true, variants, enumeration)
                }
                _ => return None,
            };
            let options: Vec<_> = if let Some(variants) = variants {
                variants
                    .iter()
                    .filter_map(|variant| {
                        let value = variant["const"].as_str()?;
                        let label = variant["title"].as_str().unwrap_or(value);
                        Some(UserQuestionOption {
                            value: value.into(),
                            label: label.into(),
                            description: None,
                        })
                    })
                    .collect()
            } else {
                enumeration
                    .into_iter()
                    .flatten()
                    .filter_map(|value| {
                        let value = value.as_str()?;
                        Some(UserQuestionOption {
                            value: value.into(),
                            label: value.into(),
                            description: None,
                        })
                    })
                    .collect()
            };
            let other_key = format!("{key}_other");
            let other_key = properties.contains_key(&other_key).then_some(other_key);
            let prompt = ["title", "description"]
                .into_iter()
                .find_map(|name| {
                    property[name]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                })
                .unwrap_or(key);
            let field = QuestionField {
                key: key.into(),
                free_text: !multi_select && options.is_empty() && other_key.is_none(),
                other_key,
                multi_select,
            };
            let question = UserQuestion {
                id: key.into(),
                header: None,
                prompt: prompt.into(),
                multi_select,
                allow_custom: field.other_key.is_some() || options.is_empty(),
                options,
                secret: false,
            };
            Some((question, field))
        })
        .unzip()
}

fn run_rpc(
    session: &AcpSession<'_>,
    input: impl Write,
    output: mpsc::Receiver<io::Result<String>>,
    control: &RunnerControl,
    catalog: &commands::AcpCatalog,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RpcOutcome, RunnerError> {
    let mut requests = ServerRequests {
        catalog,
        approvals: ApprovalReplies::default(),
        question: None,
    };
    let result = drive_session(session, input, output, control, &mut requests, emit);
    let question = requests
        .question
        .map_or(Ok(()), |pending| pending.resolve(control, emit));
    let approvals = requests.approvals.clear(control, emit);
    result.and_then(|outcome| question.and(approvals).map(|()| outcome))
}

fn drive_session(
    session: &AcpSession<'_>,
    mut input: impl Write,
    output: mpsc::Receiver<io::Result<String>>,
    control: &RunnerControl,
    requests: &mut ServerRequests<'_>,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RpcOutcome, RunnerError> {
    let request = session.request;
    let models = session.models;
    let cancellation = control.cancellation();
    let cwd = request
        .workspace_path
        .to_str()
        .ok_or_else(|| RunnerError::Runtime("Antigravity 工作区路径必须是 UTF-8".into()))?;
    let model = request.model.as_deref();
    let mut default_level = None;
    let mut pending = Request::Initialize;
    send_request(
        &mut input,
        pending,
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {"elicitation": {"form": {}}},
            "clientInfo": {"name": "tether", "version": env!("CARGO_PKG_VERSION")}
        }),
    )?;

    let mut session_id = session
        .recovery_id
        .clone()
        .or_else(|| request.external_session_id.clone());
    let mut has_model_list = false;
    let mut legacy_reason = None;
    let mut current_level = None;
    let mut available_commands = if RunnerSlashInvocation::find(&request.prompt, |_| true).is_some()
        || initial_slash_word(&request.prompt).is_some()
    {
        commands::discover(&request.workspace_path)
    } else {
        BTreeMap::new()
    };
    requests.catalog.merge(
        &request.workspace_path,
        session_id.as_deref(),
        &mut available_commands,
    );
    let mut turn = Turn {
        usage: control.previous_usage.clone().unwrap_or_default(),
        ..Turn::default()
    };
    turn.usage.model = None;
    turn.usage.context = None;
    turn.usage.last_turn = None;
    let mut cancel_deadline = None;
    loop {
        let cancelled = cancellation.is_cancelled();
        if let Some(result) = requests
            .question
            .as_ref()
            .and_then(|pending| pending.poll(cancelled))
        {
            requests
                .question
                .take()
                .unwrap()
                .reply(&mut input, result, control, emit)?;
        }
        while let Some((approval_id, decision, reply)) = requests.approvals.pop_ready(cancelled) {
            let sent = reply.reply(&mut input, decision);
            control.clear_approval(&approval_id);
            sent.and(emit(RunnerEvent::ApprovalResolved { approval_id }))?;
        }
        if cancelled {
            let Some(sid) = &session_id else {
                return Ok(RpcOutcome::Finished(RunnerOutcome::Cancelled));
            };
            match cancel_deadline {
                Some(deadline) if Instant::now() >= deadline => {
                    return Ok(RpcOutcome::Finished(RunnerOutcome::Cancelled));
                }
                None => {
                    cancel_deadline = Some(Instant::now() + CANCEL_GRACE);
                    send_rpc(
                        &mut input,
                        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": sid}}),
                    )?;
                }
                _ => {}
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
            (Some("elicitation/create"), Some(id)) => {
                let (questions, fields) = parse_questions(&message.params);
                if questions.is_empty() || cancellation.is_cancelled() {
                    send_rpc(
                        &mut input,
                        json!({"jsonrpc": "2.0", "id": id, "result": {"action": "decline"}}),
                    )?;
                    continue;
                }
                if let Some(previous) = requests.question.take() {
                    previous.reply(&mut input, json!({"action": "decline"}), control, emit)?;
                }
                let question_id = Uuid::new_v4().to_string();
                let rx = control.register_question(&question_id);
                requests.question = Some(PendingElicitation {
                    rpc_id: id,
                    question_id: question_id.clone(),
                    fields,
                    rx,
                });
                emit(RunnerEvent::QuestionRequested(RunnerQuestionRequest {
                    question_id,
                    message: message.params["message"]
                        .as_str()
                        .filter(|message| !message.trim().is_empty())
                        .map(str::to_owned),
                    questions,
                }))?;
            }
            (Some("session/request_permission"), Some(id)) => {
                let params = &message.params;
                let options = approval_options(params);
                let reply = AcpApproval {
                    rpc_id: id,
                    options,
                };
                if request.permission_mode == PermissionMode::CliDefault
                    && !cancellation.is_cancelled()
                    && !reply.options.is_empty()
                {
                    let tool = &params["toolCall"];
                    let title = tool["title"]
                        .as_str()
                        .filter(|title| !title.trim().is_empty())
                        .unwrap_or("需要执行权限");
                    let raw_input =
                        tool.get("rawInput")
                            .filter(|value| !value.is_null())
                            .map(|value| {
                                value
                                    .as_str()
                                    .map_or_else(|| value.to_string(), str::to_owned)
                            });
                    let detail = tool["locations"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|location| location["path"].as_str())
                        .chain(raw_input.as_deref())
                        .collect::<Vec<_>>()
                        .join("\n");
                    requests.approvals.push(
                        control,
                        RunnerApprovalRequest {
                            approval_id: Uuid::new_v4().to_string(),
                            title: title.into(),
                            detail: (!detail.is_empty()).then_some(detail),
                            options: reply
                                .options
                                .iter()
                                .map(|option| option.choice.clone())
                                .collect(),
                        },
                        reply,
                        emit,
                    )?;
                } else {
                    let decision = reply
                        .options
                        .iter()
                        .find(|option| {
                            !cancellation.is_cancelled()
                                && match request.permission_mode {
                                    PermissionMode::CliDefault => false,
                                    PermissionMode::AutoExecute | PermissionMode::FullAccess => {
                                        option.choice.allow
                                    }
                                    PermissionMode::ReadOnly => option.rejects,
                                }
                        })
                        .map_or(ApprovalDecision::Denied, |option| {
                            ApprovalDecision::Selected(option.choice.id.clone())
                        });
                    reply.reply(&mut input, decision)?;
                }
            }
            (Some(method), Some(id)) => {
                send_rpc(
                    &mut input,
                    json!({"jsonrpc": "2.0", "id": id, "error": {
                        "code": -32601, "message": format!("不支持的 ACP 请求：{method}")
                    }}),
                )?;
            }
            (Some("session/update"), None) => {
                let update = &message.params["update"];
                let is_usage = update["sessionUpdate"] == "usage_update";
                let update_sid = message.params["sessionId"].as_str();
                let belongs_to_session = update_sid
                    .is_none_or(|id| session_id.as_deref().is_none_or(|expected| id == expected));
                if !belongs_to_session {
                    continue;
                }
                if update["sessionUpdate"] == "available_commands_update" {
                    if let Some(id) = update_sid.or(session_id.as_deref()) {
                        requests.catalog.update(&request.workspace_path, id, update);
                        requests.catalog.merge(
                            &request.workspace_path,
                            Some(id),
                            &mut available_commands,
                        );
                    }
                    // 命令目录在设置模型或发送提示词之前也可能到达。
                    emit(RunnerEvent::Activity)?;
                } else if pending == Request::Prompt && (cancel_deadline.is_none() || is_usage) {
                    turn.update(update, emit)?;
                }
            }
            (None, Some(id)) if id.as_u64() == Some(pending as u64) => {
                if pending == Request::Prompt {
                    control.mark_turn_ended();
                }
                if cancel_deadline.is_some() {
                    if pending == Request::Prompt {
                        turn.finish_usage(&message.result["usage"], emit)?;
                        return Ok(RpcOutcome::Finished(RunnerOutcome::Cancelled));
                    }
                    continue;
                }
                let succeeded = message.error.is_none();
                if let Some(error) = message.error {
                    let reason = error.message.to_ascii_lowercase();
                    if matches!(pending, Request::Model | Request::LegacyModel) {
                        let sid = session_id.as_deref().expect("已建立 ACP 会话");
                        let model = model.expect("设模请求必须有目标模型");
                        let unknown_model = reason.contains("unknown model id");
                        if pending == Request::Model
                            && !unknown_model
                            && error.requires_legacy_model(&reason, model, has_model_list)
                        {
                            legacy_reason = Some(error.message);
                            pending = Request::LegacyModel;
                            send_request(
                                &mut input,
                                pending,
                                "session/set_model",
                                json!({"sessionId": sid, "modelId": model}),
                            )?;
                            continue;
                        }
                        let missing_models = !has_model_list
                            && (unknown_model
                                || reason.contains("failed to get model config")
                                || reason.contains("failed to poll fetchavailablemodels"));
                        let legacy_failure = legacy_reason.map(|first| {
                            format!(
                                "session/set_config_option: {first}；session/set_model: {}",
                                error.message
                            )
                        });
                        // 只有 prompt 前的设模失败可以重启，第二次失败直接报告。
                        if missing_models && session.recovery_id.is_none() {
                            return Ok(RpcOutcome::Retry(sid.into(), legacy_failure));
                        }
                        let diagnostic = if missing_models {
                            let mut message = format!("Antigravity 未能获取可用模型列表，暂时无法选择 {model}。请稍后重试。");
                            if let Some(detail) = legacy_failure {
                                message.push_str(&format!("（{detail}）"));
                            } else if [
                                "timeout",
                                "timed out",
                                "connection reset",
                                "network is unreachable",
                                "connection refused",
                            ]
                            .iter()
                            .any(|detail| reason.contains(detail))
                            {
                                message.push_str(&error.message);
                            }
                            message
                        } else {
                            format!(
                                "Antigravity ACP: {}",
                                legacy_failure.unwrap_or(error.message)
                            )
                        };
                        return Err(RunnerError::Runtime(diagnostic));
                    }
                    let unsupported = error.code == -32601
                        || [
                            "not supported",
                            "unsupported",
                            "unknown",
                            "unrecognized",
                            "not found",
                        ]
                        .iter()
                        .any(|phrase| reason.contains(phrase));
                    if pending != Request::ThoughtLevel || !unsupported {
                        return Err(RunnerError::Runtime(format!(
                            "Antigravity ACP: {}",
                            error.message
                        )));
                    }
                }

                match pending {
                    Request::Initialize => {
                        pending = Request::Session;
                        let (method, params) = match &session_id {
                            Some(id) => (
                                "session/resume",
                                json!({"sessionId": id, "cwd": cwd, "mcpServers": []}),
                            ),
                            None => ("session/new", json!({"cwd": cwd, "mcpServers": []})),
                        };
                        send_request(&mut input, pending, method, params)?;
                    }
                    Request::Session
                    | Request::Mode
                    | Request::Model
                    | Request::LegacyModel
                    | Request::ThoughtLevel => {
                        if pending == Request::Session {
                            if session_id.is_none() {
                                session_id =
                                    message.result["sessionId"].as_str().map(str::to_owned);
                            }
                            let sid = session_id.as_deref().ok_or_else(|| {
                                RunnerError::Runtime("Antigravity ACP 未返回会话 ID".into())
                            })?;
                            if session.recovery_id.is_none() {
                                emit(RunnerEvent::ExternalSessionId(sid.into()))?;
                            }
                            has_model_list = has_available_models(&message.result);
                            let (resolved_model, mut resolved_level) =
                                resolved_options(&message.result, &models.model_thinking_levels);
                            turn.usage.model = resolved_model.clone();
                            if request.thinking_level.is_none()
                                && request.external_session_id.is_some()
                            {
                                // ACP 恢复的档位可能来自上一轮的临时覆盖。
                                let levels = model
                                    .or(resolved_model.as_deref())
                                    .filter(|id| models.default_model.as_deref() == Some(id))
                                    .and_then(|id| models.model_thinking_levels.get(id));
                                default_level =
                                    models.default_thinking_level.as_deref().filter(|level| {
                                        levels.is_some_and(|levels| {
                                            levels.iter().any(|available| available == level)
                                        })
                                    });
                            }
                            // 切换模型时，旧模型的档位不能用于判断新模型是否已匹配。
                            if model.is_none() || model == resolved_model.as_deref() {
                                current_level = resolved_level.clone();
                                if request
                                    .thinking_level
                                    .as_deref()
                                    .or(default_level)
                                    .is_some_and(|target| current_level.as_deref() != Some(target))
                                {
                                    resolved_level = None;
                                }
                                if resolved_model.is_some() || resolved_level.is_some() {
                                    emit(RunnerEvent::ResolvedOptions {
                                        model: resolved_model,
                                        thinking_level: resolved_level,
                                        service_tier: None,
                                    })?;
                                }
                            }
                            let mode = match request.permission_mode {
                                PermissionMode::CliDefault => None,
                                PermissionMode::ReadOnly => Some("plan"),
                                PermissionMode::AutoExecute | PermissionMode::FullAccess => {
                                    Some("auto")
                                }
                            };
                            if let Some(mode) = mode {
                                pending = Request::Mode;
                                send_request(
                                    &mut input,
                                    pending,
                                    "session/set_mode",
                                    json!({"sessionId": sid, "modeId": mode}),
                                )?;
                                continue;
                            }
                        }
                        if matches!(pending, Request::Model | Request::LegacyModel) {
                            let (model, thinking_level) =
                                resolved_options(&message.result, &models.model_thinking_levels);
                            turn.usage.model = model.clone().or_else(|| request.model.clone());
                            current_level = thinking_level.clone();
                            if request.thinking_level.is_none()
                                && thinking_level.is_some()
                                && default_level
                                    .is_none_or(|target| Some(target) == current_level.as_deref())
                            {
                                emit(RunnerEvent::ResolvedOptions {
                                    model,
                                    thinking_level,
                                    service_tier: None,
                                })?;
                            }
                        } else if let (Request::ThoughtLevel, Some(level), true) =
                            (pending, default_level, succeeded)
                        {
                            emit(RunnerEvent::ResolvedOptions {
                                model: None,
                                thinking_level: Some(level.to_owned()),
                                service_tier: None,
                            })?;
                        }
                        let sid = session_id.as_deref().expect("已建立 ACP 会话");
                        let has_embedded_effort = pending == Request::LegacyModel
                            && model.and_then(split_model_effort).is_some();
                        if let (Request::Session | Request::Mode, Some(model)) = (
                            pending,
                            model.filter(|id| Some(*id) != turn.usage.model.as_deref()),
                        ) {
                            pending = Request::Model;
                            send_request(
                                &mut input,
                                pending,
                                "session/set_config_option",
                                json!({"sessionId": sid, "configId": "model", "value": model}),
                            )?;
                        } else if let Some(level) = request
                            .thinking_level
                            .as_deref()
                            .or(default_level)
                            .filter(|level| {
                                pending != Request::ThoughtLevel
                                    && !has_embedded_effort
                                    && Some(*level) != current_level.as_deref()
                            })
                        {
                            pending = Request::ThoughtLevel;
                            send_request(
                                &mut input,
                                pending,
                                "session/set_config_option",
                                json!({"sessionId": sid, "configId": "thought_level", "value": level}),
                            )?;
                        } else {
                            let mut prompt = Vec::new();
                            if !request.prompt.trim().is_empty() {
                                prompt.push(json!({
                                    "type": "text",
                                    "text": prompt_text(&request.prompt, &available_commands)
                                }));
                            }
                            for image in &request.images {
                                if cancellation.is_cancelled() {
                                    break;
                                }
                                let data = base64(&fs::read(&image.path)?);
                                prompt.push(json!({"type": "image", "data": data, "mimeType": image.mime_type}));
                            }
                            if !cancellation.is_cancelled() {
                                pending = Request::Prompt;
                                send_request(
                                    &mut input,
                                    pending,
                                    "session/prompt",
                                    json!({"sessionId": sid, "prompt": prompt}),
                                )?;
                                emit(RunnerEvent::TurnDispatched)?;
                            }
                        }
                    }
                    Request::Prompt => {
                        turn.finish_usage(&message.result["usage"], emit)?;
                        return match message.result["stopReason"].as_str() {
                            Some("cancelled") => Ok(RpcOutcome::Finished(RunnerOutcome::Cancelled)),
                            None | Some("" | "end_turn") => {
                                Ok(RpcOutcome::Finished(RunnerOutcome::Completed {
                                    summary: turn.summary,
                                    changed_files: turn.changed_files.into_iter().collect(),
                                }))
                            }
                            Some(stop_reason) => {
                                let description = match stop_reason {
                                    "refusal" | "safety" | "content_filter" => "安全策略拒绝",
                                    _ => "非正常结束",
                                };
                                let mut error = format!(
                                    "Antigravity ACP {description}（stopReason: {stop_reason}）"
                                );
                                for key in ["error", "message", "reason"] {
                                    let detail = &message.result[key];
                                    if let Some(detail) = detail
                                        .as_str()
                                        .or_else(|| detail["message"].as_str())
                                        .map(str::trim)
                                        .filter(|detail| !detail.is_empty())
                                    {
                                        error.push('；');
                                        error.push_str(detail);
                                    }
                                }
                                Err(RunnerError::Runtime(error))
                            }
                        };
                    }
                }
            }
            _ => {}
        }
    }
    if cancellation.is_cancelled() {
        Ok(RpcOutcome::Finished(RunnerOutcome::Cancelled))
    } else {
        Err(RunnerError::Runtime(
            "Antigravity ACP 在收到结果前结束输出".into(),
        ))
    }
}

fn initial_slash_word(text: &str) -> Option<&str> {
    let word = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    RunnerSlashCommand::valid_name(word).then_some(word)
}

fn prompt_text(text: &str, available_commands: &BTreeMap<String, RunnerSlashCommand>) -> String {
    let known = |name: &str| {
        commands::builtin_description(name).is_some() || available_commands.contains_key(name)
    };
    if let Some(command) = RunnerSlashInvocation::find(text, known) {
        let mut native = format!("/{}", command.name);
        if !command.arguments.is_empty() {
            native.push(' ');
            native.push_str(command.arguments);
        }
        if !command.prefix.is_empty() {
            native.push('\n');
            native.push_str(command.prefix);
        }
        native
    } else if initial_slash_word(text).is_some_and(known) {
        // ACP 接收原生首词指令。不可见分隔符保留用户可见的字面文本。
        format!("\u{200b}{text}")
    } else {
        text.into()
    }
}

fn has_available_models(result: &Value) -> bool {
    let valid_id = |id: &Value| id.as_str().is_some_and(|id| !id.trim().is_empty());
    result["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|model| valid_id(&model["modelId"]))
        || result["configOptions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|config| config["id"] == "model")
            .flat_map(|config| config["options"].as_array().into_iter().flatten())
            .any(|option| {
                valid_id(&option["value"])
                    || option["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|entry| valid_id(&entry["value"]))
            })
}

fn resolved_options(
    result: &Value,
    model_thinking_levels: &BTreeMap<String, Vec<String>>,
) -> (Option<String>, Option<String>) {
    let config = |id| {
        result["configOptions"]
            .as_array()?
            .iter()
            .find_map(|option| {
                (option["id"] == id)
                    .then(|| option["currentValue"].as_str())
                    .flatten()
                    .filter(|value| !value.trim().is_empty())
            })
    };
    let model = config("model").or_else(|| {
        result["models"]["currentModelId"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
    });
    let (model, embedded_level) = model
        .map(|model| {
            let (model, level) = resolve_model(model, model_thinking_levels);
            (Some(model), level)
        })
        .unwrap_or_default();
    (
        model,
        config("thought_level")
            .map(str::to_owned)
            .or(embedded_level),
    )
}

fn send_request(
    input: &mut impl Write,
    id: Request,
    method: &str,
    params: Value,
) -> Result<(), RunnerError> {
    let mut message = json!({"jsonrpc": "2.0", "id": id as u64, "method": method});
    message["params"] = params;
    send_rpc(input, message)
}

fn send_rpc(mut input: impl Write, message: Value) -> Result<(), RunnerError> {
    serde_json::to_writer(&mut input, &message)?;
    input.write_all(b"\n")?;
    input.flush()?;
    Ok(())
}

#[derive(Default)]
struct Turn {
    usage: SessionUsage,
    summary: String,
    tools: crate::budget::TurnBudget,
    changed_files: BTreeSet<String>,
}

impl Turn {
    fn publish_usage(
        &mut self,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        self.usage.updated_at_ms = now_ms();
        emit(RunnerEvent::UsageUpdated(Box::new(self.usage.clone())))
    }

    fn finish_usage(
        &mut self,
        usage: &Value,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        let raw_input = usage["inputTokens"].as_u64();
        let cached_input = usage["cachedReadTokens"].as_u64();
        let cache_write = usage["cachedWriteTokens"].as_u64();
        let output = usage["outputTokens"].as_u64();
        let total = usage["totalTokens"].as_u64();
        let last = TokenBreakdown {
            input_tokens: normalize_input_tokens(
                raw_input,
                cached_input,
                cache_write,
                output,
                total,
            ),
            cached_input_tokens: cached_input,
            cache_write_tokens: cache_write,
            output_tokens: output,
            reasoning_tokens: usage["thoughtTokens"].as_u64(),
            total_tokens: total,
        };
        if last != TokenBreakdown::default() {
            self.usage.session_total = Some(match self.usage.session_total.take() {
                Some(total) => total.checked_sum(&last),
                None => last.clone(),
            });
            self.usage.last_turn = Some(last);
            self.publish_usage(emit)?;
        }
        Ok(())
    }

    fn update(
        &mut self,
        update: &Value,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        let Some(kind) = update["sessionUpdate"]
            .as_str()
            .filter(|kind| !kind.is_empty())
        else {
            return Ok(());
        };
        // 先上报可见进展，让内核合并同一帧的心跳。原始工具输出不进入展示快照。
        self.apply_update(kind, update, emit)?;
        emit(RunnerEvent::Activity)
    }

    fn apply_update(
        &mut self,
        update_kind: &str,
        update: &Value,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        let kind = match update_kind {
            "usage_update" => {
                if let Some(used_tokens) = update["used"].as_u64() {
                    self.usage.context = Some(ContextUsage {
                        used_tokens,
                        window_tokens: update["size"].as_u64(),
                    });
                    self.publish_usage(emit)?;
                }
                return Ok(());
            }
            kind @ ("agent_message_chunk" | "agent_thought_chunk") => {
                let Some(text) = update["content"]["text"].as_str() else {
                    return Ok(());
                };
                if kind == "agent_message_chunk" {
                    self.summary.push_str(text);
                    SessionEventKind::AssistantDelta { text: text.into() }
                } else {
                    SessionEventKind::ThoughtDelta { text: text.into() }
                }
            }
            "plan" => {
                let Some(plan) = SessionEventKind::plan(&update["entries"]) else {
                    return Ok(());
                };
                plan
            }
            "tool_call" | "tool_call_update" => {
                let Some(id) = update["toolCallId"].as_str() else {
                    return Ok(());
                };
                let previous = self.tools.latest.get(id);
                let mut snapshot =
                    previous
                        .cloned()
                        .unwrap_or_else(|| SessionEventKind::ToolCall {
                            call_id: Some(id.to_owned()),
                            tool_name: "工具调用".into(),
                            summary: String::new(),
                            kind: None,
                            status: Some(ToolCallStatus::Pending),
                            ok: None,
                            locations: vec![],
                            content: vec![],
                        });
                let SessionEventKind::ToolCall {
                    tool_name,
                    summary,
                    kind,
                    status,
                    locations,
                    content,
                    ..
                } = &mut snapshot
                else {
                    unreachable!()
                };
                if let Some(raw) = update["kind"].as_str() {
                    *kind = serde_json::from_value(Value::String(raw.into())).ok();
                    if raw != "other" {
                        *tool_name = raw.to_owned();
                    }
                }
                if let Some(title) = update["title"].as_str() {
                    *summary = title.into();
                    if (*kind == Some(ToolCallKind::Other) || kind.is_none()) && !title.is_empty() {
                        *tool_name = title.into();
                    }
                }
                if let Ok(next) = serde_json::from_value::<ToolCallStatus>(update["status"].clone())
                {
                    if status.and_then(ToolCallStatus::ok).is_some() && next.ok().is_none() {
                        return Ok(());
                    }
                    *status = Some(next);
                }
                if let Some(list) = update["locations"].as_array() {
                    locations
                        .extend(list.iter().filter_map(|v| {
                            serde_json::from_value::<ToolLocation>(v.clone()).ok()
                        }));
                }
                if let Some(items) = update["content"].as_array() {
                    *content = items
                        .iter()
                        .filter_map(|item| {
                            // 仅映射协议允许的展示字段；不读取 rawInput/rawOutput、环境或本地文件。
                            Some(match item["type"].as_str()? {
                                "content" => ToolCallContent::Text {
                                    text: item["content"]["text"].as_str()?.into(),
                                    truncated: None,
                                    original_bytes: None,
                                },
                                "diff" => ToolCallContent::Diff {
                                    path: item["path"].as_str()?.into(),
                                    old_text: item["oldText"].as_str().map(str::to_owned),
                                    new_text: item["newText"].as_str().map(str::to_owned),
                                    patch: item["patch"].as_str().map(str::to_owned),
                                    truncated: None,
                                    original_bytes: None,
                                },
                                "terminal"
                                    if item["output"].is_string()
                                        || item["command"].is_string() =>
                                {
                                    ToolCallContent::Terminal {
                                        command: item["command"].as_str().map(str::to_owned),
                                        output: item["output"].as_str().unwrap_or_default().into(),
                                        exit_code: item["exitCode"]
                                            .as_i64()
                                            .and_then(|n| n.try_into().ok()),
                                        truncated: None,
                                        original_bytes: None,
                                    }
                                }
                                _ => return None,
                            })
                        })
                        .take(33)
                        .collect();
                }
                if !self.tools.accept(&mut snapshot) {
                    return Ok(());
                }
                if let SessionEventKind::ToolCall {
                    ok: Some(true),
                    kind,
                    locations,
                    content,
                    ..
                } = &snapshot
                {
                    if matches!(
                        kind,
                        Some(ToolCallKind::Edit | ToolCallKind::Delete | ToolCallKind::Move)
                    ) {
                        self.changed_files
                            .extend(locations.iter().map(|loc| loc.path.clone()));
                    }
                    for item in content {
                        if let ToolCallContent::Diff { path, .. } = item {
                            self.changed_files.insert(path.clone());
                        }
                    }
                }
                snapshot
            }
            _ => return Ok(()),
        };
        emit(RunnerEvent::Progress(kind))
    }
}

fn normalize_input_tokens(
    raw_input: Option<u64>,
    cached_read: Option<u64>,
    cached_write: Option<u64>,
    output: Option<u64>,
    total: Option<u64>,
) -> Option<u64> {
    let input = raw_input?;
    let extra_cache = cached_read
        .unwrap_or(0)
        .checked_add(cached_write.unwrap_or(0))?;
    if extra_cache == 0 {
        return Some(input);
    }
    // 实测 agy ACP 的 inputTokens 不含缓存读取（input + cachedRead + output == total），
    // 按统一口径需补齐为总输入；若上游后续改为已包含口径（input + output == total），则不重复叠加。
    let already_includes_cache = extra_cache <= input
        && matches!((output, total), (Some(out), Some(tot)) if input.checked_add(out) == Some(tot));
    if already_includes_cache {
        Some(input)
    } else {
        input.checked_add(extra_cache)
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        result.push(ALPHABET[(a >> 2) as usize] as char);
        result.push(ALPHABET[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        result.push(if chunk.len() >= 2 {
            ALPHABET[(((b & 15) << 2) | (c >> 6)) as usize] as char
        } else {
            '='
        });
        result.push(if chunk.len() == 3 {
            ALPHABET[(c & 63) as usize] as char
        } else {
            '='
        });
    }
    result
}
