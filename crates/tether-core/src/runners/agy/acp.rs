use super::{resolve_model, split_model_effort};
use crate::{
    process::CliProcess, proxy::child_proxy_environment, AccessMode, CancellationToken,
    RunnerError, RunnerEvent, RunnerOutcome, RunnerRequest, SessionEventKind,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

const CANCEL_GRACE: Duration = Duration::from_secs(2);

pub(super) fn run(
    binary: &Path,
    request: &RunnerRequest,
    model_thinking_levels: &BTreeMap<String, Vec<String>>,
    cancellation: &CancellationToken,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    let mut command = Command::new(binary);
    command
        .current_dir(&request.workspace_path)
        .args(["acp", "--stdio", "--sandbox"])
        .envs(child_proxy_environment())
        .stdin(Stdio::piped());
    let Some(mut process) = CliProcess::spawn(command, cancellation, CANCEL_GRACE)? else {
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
        request,
        model_thinking_levels,
        BufWriter::new(process.stdin.as_mut().expect("已配置 stdin 管道")),
        output,
        cancellation,
        emit,
    );
    let exit = process.wait_for_exit(CANCEL_GRACE);
    if cancellation.is_cancelled() {
        return Ok(RunnerOutcome::Cancelled);
    }
    let outcome = result?;
    exit?;
    Ok(outcome)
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

fn run_rpc(
    request: &RunnerRequest,
    model_thinking_levels: &BTreeMap<String, Vec<String>>,
    mut input: impl Write,
    output: mpsc::Receiver<io::Result<String>>,
    cancellation: &CancellationToken,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    let cwd = request
        .workspace_path
        .to_str()
        .ok_or_else(|| RunnerError::Runtime("Antigravity 工作区路径必须是 UTF-8".into()))?;
    let model = request.model.as_deref();
    let mut pending = Request::Initialize;
    send_request(
        &mut input,
        pending,
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {"name": "tether", "version": env!("CARGO_PKG_VERSION")}
        }),
    )?;

    let mut session_id = request.external_session_id.clone();
    let mut turn = Turn::default();
    let mut cancel_deadline = None;
    loop {
        if cancellation.is_cancelled() {
            let Some(sid) = &session_id else {
                return Ok(RunnerOutcome::Cancelled);
            };
            match cancel_deadline {
                Some(deadline) if Instant::now() >= deadline => {
                    return Ok(RunnerOutcome::Cancelled);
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
            (Some("session/request_permission"), Some(id)) => {
                let option = message.params["options"].as_array().and_then(|options| {
                    options.iter().find_map(|option| {
                        let id = option["optionId"].as_str()?;
                        let key = id.to_ascii_lowercase();
                        let allowed = match request.access_mode {
                            AccessMode::AutoExecute => key.contains("allow"),
                            AccessMode::ReadOnly => key.contains("reject") || key.contains("deny"),
                        };
                        (allowed && !cancellation.is_cancelled()).then_some(id)
                    })
                });
                let outcome = match option {
                    Some(option) => json!({"outcome": "selected", "optionId": option}),
                    None => json!({"outcome": "cancelled"}),
                };
                send_rpc(
                    &mut input,
                    json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}}),
                )?;
            }
            (Some(method), Some(id)) => {
                send_rpc(
                    &mut input,
                    json!({"jsonrpc": "2.0", "id": id, "error": {
                        "code": -32601, "message": format!("不支持的 ACP 请求：{method}")
                    }}),
                )?;
            }
            (Some("session/update"), None)
                if pending == Request::Prompt && cancel_deadline.is_none() =>
            {
                turn.update(&message.params["update"], emit)?;
            }
            (None, Some(id)) if id.as_u64() == Some(pending as u64) => {
                if cancel_deadline.is_some() {
                    if pending == Request::Prompt {
                        return Ok(RunnerOutcome::Cancelled);
                    }
                    continue;
                }
                if let Some(error) = message.error {
                    let reason = error.message.to_ascii_lowercase();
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
                    if pending == Request::Model
                        && (unsupported || error.code == -32602 || reason.contains("invalid"))
                    {
                        let sid = session_id.as_deref().expect("已建立 ACP 会话");
                        pending = Request::LegacyModel;
                        send_request(
                            &mut input,
                            pending,
                            "session/set_model",
                            json!({"sessionId": sid, "modelId": model}),
                        )?;
                        continue;
                    }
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
                    Request::Session => {
                        if session_id.is_none() {
                            session_id = message.result["sessionId"].as_str().map(str::to_owned);
                        }
                        let sid = session_id.as_deref().ok_or_else(|| {
                            RunnerError::Runtime("Antigravity ACP 未返回会话 ID".into())
                        })?;
                        emit(RunnerEvent::ExternalSessionId(sid.into()))?;
                        let (resolved_model, mut thinking_level) =
                            resolved_options(&message.result, model_thinking_levels);
                        if model
                            .is_some_and(|requested| resolved_model.as_deref() != Some(requested))
                        {
                            // 模型切换前的档位可能属于另一个模型。
                            thinking_level = None;
                        }
                        if resolved_model.is_some() || thinking_level.is_some() {
                            emit(RunnerEvent::ResolvedOptions {
                                model: resolved_model,
                                thinking_level,
                            })?;
                        }
                        let mode = match request.access_mode {
                            AccessMode::ReadOnly => "plan",
                            AccessMode::AutoExecute => "auto",
                        };
                        pending = Request::Mode;
                        send_request(
                            &mut input,
                            pending,
                            "session/set_mode",
                            json!({"sessionId": sid, "modeId": mode}),
                        )?;
                    }
                    Request::Mode
                    | Request::Model
                    | Request::LegacyModel
                    | Request::ThoughtLevel => {
                        if matches!(pending, Request::Model | Request::LegacyModel)
                            && request.thinking_level.is_none()
                        {
                            let (model, thinking_level) =
                                resolved_options(&message.result, model_thinking_levels);
                            if thinking_level.is_some() {
                                emit(RunnerEvent::ResolvedOptions {
                                    model,
                                    thinking_level,
                                })?;
                            }
                        }
                        let sid = session_id.as_deref().expect("已建立 ACP 会话");
                        let has_embedded_effort = pending == Request::LegacyModel
                            && model.and_then(split_model_effort).is_some();
                        if let (Request::Mode, Some(model)) = (pending, model) {
                            pending = Request::Model;
                            send_request(
                                &mut input,
                                pending,
                                "session/set_config_option",
                                json!({"sessionId": sid, "configId": "model", "value": model}),
                            )?;
                        } else if let Some(level) = request
                            .thinking_level
                            .as_ref()
                            .filter(|_| pending != Request::ThoughtLevel && !has_embedded_effort)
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
                                prompt.push(json!({"type": "text", "text": request.prompt}));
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
                            }
                        }
                    }
                    Request::Prompt => {
                        return if message.result["stopReason"] == "cancelled" {
                            Ok(RunnerOutcome::Cancelled)
                        } else {
                            Ok(RunnerOutcome::Completed {
                                summary: turn.summary,
                                changed_files: turn.changed_files.into_iter().collect(),
                            })
                        };
                    }
                }
            }
            _ => {}
        }
    }
    if cancellation.is_cancelled() {
        Ok(RunnerOutcome::Cancelled)
    } else {
        Err(RunnerError::Runtime(
            "Antigravity ACP 在收到结果前结束输出".into(),
        ))
    }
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
    summary: String,
    tools: HashMap<String, ToolCall>,
    changed_files: BTreeSet<String>,
}

#[derive(Default)]
struct ToolCall {
    name: String,
    summary: String,
    edits_files: bool,
    locations: BTreeSet<String>,
    diffs: BTreeSet<String>,
}

impl Turn {
    fn update(
        &mut self,
        update: &Value,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        let kind = match update["sessionUpdate"].as_str() {
            Some(kind @ ("agent_message_chunk" | "agent_thought_chunk")) => {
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
            Some(kind @ ("tool_call" | "tool_call_update")) => {
                let Some(id) = update["toolCallId"].as_str() else {
                    return Ok(());
                };
                let is_initial = kind == "tool_call";
                let tool = if is_initial {
                    self.tools.entry(id.into()).or_default()
                } else if let Some(tool) = self.tools.get_mut(id) {
                    tool
                } else {
                    return Ok(());
                };
                let tool_kind = update["kind"].as_str();
                if is_initial {
                    let title = update["title"].as_str().unwrap_or_default();
                    tool.name = tool_kind
                        .filter(|kind| *kind != "other")
                        .or_else(|| (!title.is_empty()).then_some(title))
                        .unwrap_or("工具调用")
                        .into();
                    if title != tool.name {
                        tool.summary = title.into();
                    }
                }
                tool.edits_files |= matches!(tool_kind, Some("edit" | "delete" | "move"));
                if let Some(locations) = update["locations"].as_array() {
                    tool.locations.extend(
                        locations
                            .iter()
                            .filter_map(|location| location["path"].as_str().map(str::to_owned)),
                    );
                }
                if let Some(content) = update["content"].as_array() {
                    tool.diffs.extend(content.iter().filter_map(|item| {
                        (item["type"] == "diff")
                            .then(|| item["path"].as_str())
                            .flatten()
                            .map(str::to_owned)
                    }));
                }

                let ok = if is_initial {
                    None
                } else {
                    match update["status"].as_str() {
                        Some("completed") => Some(true),
                        Some("failed") => Some(false),
                        _ => return Ok(()),
                    }
                };
                let event = SessionEventKind::ToolCall {
                    tool_name: tool.name.clone(),
                    summary: tool.summary.clone(),
                    ok,
                };
                if ok.is_some() {
                    let tool = self.tools.remove(id).expect("已记录工具调用");
                    if ok == Some(true) {
                        self.changed_files.extend(tool.diffs);
                        if tool.edits_files {
                            self.changed_files.extend(tool.locations);
                        }
                    }
                }
                event
            }
            _ => return Ok(()),
        };
        emit(RunnerEvent::Progress(kind))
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
