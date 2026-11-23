use super::{find_binary, shell_quote, ModelOptions};
use crate::{
    process::CliProcess, proxy::child_proxy_environment, AccessMode, AgentRunner,
    CancellationToken, RunnerBrand, RunnerError, RunnerEvent, RunnerInfo, RunnerOutcome,
    RunnerRequest, SessionEventKind,
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{btree_map::Entry, BTreeMap, HashSet},
    env, fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

mod acp;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub struct AgyRunner {
    model_thinking_levels: Mutex<BTreeMap<String, Vec<String>>>,
}

const MODEL_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

impl AgentRunner for AgyRunner {
    fn id(&self) -> &'static str {
        "agy"
    }

    fn brand(&self) -> Option<RunnerBrand> {
        Some(RunnerBrand {
            icon_svg: r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
  <path d="M12 3.3c2.4 0 3.9 2.9 5.1 7.4 1 3.6 2.1 6.3 3.6 7.9.8.8.2 1.9-.9 1.8-2.2-.2-4.3-2.1-5.8-4.9-.8-1.5-1.4-2.4-2-2.4s-1.2.9-2 2.4c-1.5 2.8-3.6 4.7-5.8 4.9-1.1.1-1.7-1-.9-1.8 1.5-1.6 2.6-4.3 3.6-7.9C8.1 6.2 9.6 3.3 12 3.3z"/>
</svg>"#
                .into(),
            accent_light: 0x0284C7,
            accent_dark: 0x38BDF8,
        })
    }

    fn supports_images(&self) -> bool {
        true
    }

    fn detect(&self) -> RunnerInfo {
        let binary_path = binary_path();
        let ids = binary_path
            .as_deref()
            .and_then(|path| probe_models(path, MODEL_PROBE_TIMEOUT))
            .unwrap_or_default();
        let settings =
            env::home_dir().map(|home| home.join(".gemini/antigravity-cli/settings.json"));
        let ModelOptions {
            detected_models,
            default_model,
            default_thinking_level,
            thinking_levels,
            model_thinking_levels,
        } = model_options(&ids, settings.as_deref());
        *self.model_thinking_levels.lock().unwrap() = model_thinking_levels.clone();
        RunnerInfo {
            id: self.id().into(),
            display_name: "Antigravity".into(),
            available: binary_path.is_some(),
            binary_path,
            detected_models,
            default_model,
            default_thinking_level,
            thinking_levels,
            model_thinking_levels,
            supports_images: self.supports_images(),
            supports_steer: false,
            brand: self.brand(),
        }
    }

    fn run(
        &self,
        request: RunnerRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        let binary = binary_path().ok_or_else(|| RunnerError::BinaryNotFound(self.id().into()))?;
        let model_thinking_levels = self.model_thinking_levels.lock().unwrap().clone();
        if !request.images.is_empty() {
            return acp::run(
                &binary,
                &request,
                &model_thinking_levels,
                cancellation,
                emit,
            );
        }
        let Some(mut process) = CliProcess::spawn(
            prompt_command(&binary, &request),
            cancellation,
            Duration::ZERO,
        )?
        else {
            return Ok(RunnerOutcome::Cancelled);
        };
        let output = BufReader::new(process.stdout.as_mut().expect("已配置 stdout 管道"));
        let result = read_stream(output, &model_thinking_levels, cancellation, emit);
        let status = process.wait_for_exit(Duration::from_secs(1))?;
        if cancellation.is_cancelled() {
            return Ok(RunnerOutcome::Cancelled);
        }
        if let (Ok(RunnerOutcome::Completed { .. }), Some(status)) = (&result, status) {
            if !status.success() {
                return Err(RunnerError::Runtime(format!("agy 退出异常（{status}）")));
            }
        }
        result
    }

    fn terminal_handoff_command(&self, external_session_id: &str) -> Option<String> {
        Some(format!(
            "agy --conversation {}",
            shell_quote(external_session_id)
        ))
    }
}

fn binary_path() -> Option<PathBuf> {
    find_binary(
        "agy",
        std::env::home_dir().map(|home| home.join(".local/bin/agy")),
    )
}

fn prompt_command(binary: &Path, request: &RunnerRequest) -> Command {
    let mode = match request.access_mode {
        AccessMode::ReadOnly => "plan",
        AccessMode::AutoExecute => "auto",
    };
    let mut command = Command::new(binary);
    command
        .current_dir(&request.workspace_path)
        .envs(child_proxy_environment())
        .stdin(Stdio::null())
        .args([
            "-p",
            &request.prompt,
            "--output-format",
            "stream-json",
            "--mode",
            mode,
            "--sandbox",
        ]);
    if let Some(id) = &request.external_session_id {
        command.args(["--conversation", id]);
    }
    if let Some(model) = &request.model {
        command.args(["--model", model]);
    }
    if let Some(effort) = request.thinking_level.as_ref().filter(|_| {
        request
            .model
            .as_deref()
            .and_then(split_model_effort)
            .is_none()
    }) {
        command.args(["--effort", effort]);
    }
    command
}

fn split_model_effort(model: &str) -> Option<(&str, &str)> {
    model
        .rsplit_once('-')
        .filter(|(base, effort)| !base.is_empty() && EFFORTS.contains(effort))
}

fn resolve_model(
    model: &str,
    model_thinking_levels: &BTreeMap<String, Vec<String>>,
) -> (String, Option<String>) {
    // 目录中未归并的完整 ID 是固定模型，即使名称带有档位后缀。
    match split_model_effort(model).filter(|_| !model_thinking_levels.contains_key(model)) {
        Some((base, effort)) => (base.into(), Some(effort.into())),
        None => (model.into(), None),
    }
}

fn model_options(ids: &[String], settings_path: Option<&Path>) -> ModelOptions {
    #[derive(Deserialize)]
    struct Settings {
        model: Option<String>,
    }

    let mut variants = BTreeMap::<_, HashSet<_>>::new();
    for (base, effort) in ids.iter().filter_map(|id| split_model_effort(id)) {
        variants.entry(base).or_default().insert(effort);
    }
    variants.retain(|_, efforts| efforts.len() >= 2);

    let mut detected_models = Vec::new();
    let mut model_thinking_levels = BTreeMap::new();
    for id in ids {
        let model = split_model_effort(id)
            .map(|(base, _)| base)
            .filter(|base| variants.contains_key(base))
            .unwrap_or(id);
        if let Entry::Vacant(entry) = model_thinking_levels.entry(model.to_owned()) {
            detected_models.push(model.to_owned());
            entry.insert(
                EFFORTS
                    .into_iter()
                    .filter(|effort| {
                        variants
                            .get(model)
                            .is_some_and(|levels| levels.contains(effort))
                    })
                    .map(str::to_owned)
                    .collect(),
            );
        }
    }
    let thinking_levels = EFFORTS
        .into_iter()
        .filter(|effort| ids.is_empty() || variants.values().any(|levels| levels.contains(effort)))
        .map(str::to_owned)
        .collect();
    let configured_model = settings_path
        .and_then(|path| fs::read(path).ok())
        .and_then(|data| serde_json::from_slice::<Settings>(&data).ok())
        .and_then(|settings| settings.model)
        .filter(|model| !model.trim().is_empty());
    let (default_model, default_thinking_level) = configured_model
        .as_ref()
        .or_else(|| ids.first())
        .map(|id| {
            let (model, level) = resolve_model(id, &model_thinking_levels);
            (Some(model), level)
        })
        .unwrap_or_default();
    ModelOptions {
        detected_models,
        default_model,
        default_thinking_level,
        thinking_levels,
        model_thinking_levels,
    }
}

fn probe_models(binary: &Path, timeout: Duration) -> Option<Vec<String>> {
    let mut command = Command::new(binary);
    command
        .envs(child_proxy_environment())
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .args(["--output-format", "json", "models"]);
    let start = Instant::now();
    let cancellation = CancellationToken::default();
    let mut process = CliProcess::spawn(command, &cancellation, Duration::ZERO).ok()??;
    let mut stdout = process.stdout.take()?;
    let (send, receive) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            let mut output = Vec::new();
            let result = stdout.read_to_end(&mut output).map(|_| output);
            let _ = send.send(result);
        })
        .ok()?;
    let output = receive
        .recv_timeout(timeout.saturating_sub(start.elapsed()))
        .ok()?
        .ok()?;
    let status = process
        .wait_for_exit(timeout.saturating_sub(start.elapsed()))
        .ok()??;
    if !status.success() {
        return None;
    }
    parse_model_output(&output)
}

fn parse_model_output(output: &[u8]) -> Option<Vec<String>> {
    std::iter::once(output)
        .chain(output.split(|byte| *byte == b'\n'))
        .filter_map(|candidate| serde_json::from_slice::<Value>(candidate).ok())
        .find_map(|result| {
            if let Some(models) = result.pointer("/command/data/models") {
                return Some(
                    models
                        .as_array()?
                        .iter()
                        .filter_map(|model| model["id"].as_str().filter(|id| !id.is_empty()))
                        .map(str::to_owned)
                        .collect(),
                );
            }
            Some(
                result["response"]
                    .as_str()?
                    .lines()
                    .filter_map(|line| line.split('\t').next())
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect(),
            )
        })
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum StreamEvent {
    Init {
        #[serde(alias = "session_id")]
        conversation_id: Option<String>,
        init: Option<Conversation>,
    },
    StepUpdate {
        step_update: Step,
    },
    Result {
        result: PrintResult,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
struct Conversation {
    #[serde(alias = "session_id")]
    conversation_id: Option<String>,
    model: Option<String>,
}

#[derive(Deserialize)]
struct Step {
    #[serde(alias = "session_id")]
    conversation_id: Option<String>,
    step_index: u64,
    step_type: String,
    state: String,
    text_delta: Option<String>,
    thinking_summary: Option<String>,
    tool_name: Option<String>,
    tool_info: Option<ToolInfo>,
}

#[derive(Deserialize)]
struct ToolInfo {
    name: Option<String>,
    parameters: Option<Value>,
    error: Option<ToolError>,
}

#[derive(Deserialize)]
struct ToolError {
    message: Option<String>,
}

#[derive(Deserialize)]
struct PrintResult {
    #[serde(alias = "session_id")]
    conversation_id: Option<String>,
    status: String,
    response: Option<String>,
    error: Option<String>,
    finished_reason: Option<String>,
}

fn read_stream(
    output: impl BufRead,
    model_thinking_levels: &BTreeMap<String, Vec<String>>,
    cancellation: &CancellationToken,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    let mut conversation_id = None;
    let mut has_assistant_delta = false;
    let mut tools = HashSet::new();
    for line in output.split(b'\n') {
        if cancellation.is_cancelled() {
            return Ok(RunnerOutcome::Cancelled);
        }
        let Ok(event) = serde_json::from_slice::<StreamEvent>(&line?) else {
            continue;
        };
        let id = match &event {
            StreamEvent::Init {
                conversation_id,
                init,
            } => conversation_id
                .as_deref()
                .or_else(|| init.as_ref()?.conversation_id.as_deref()),
            StreamEvent::StepUpdate { step_update } => step_update.conversation_id.as_deref(),
            StreamEvent::Result { result } => result.conversation_id.as_deref(),
            StreamEvent::Unknown => None,
        };
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            if conversation_id.as_deref() != Some(id) {
                conversation_id = Some(id.to_owned());
                emit(RunnerEvent::ExternalSessionId(id.into()))?;
            }
        }
        match event {
            StreamEvent::Init { init, .. } => {
                if let Some(id) = init
                    .and_then(|init| init.model)
                    .filter(|id| !id.trim().is_empty())
                {
                    let (model, thinking_level) = resolve_model(&id, model_thinking_levels);
                    emit(RunnerEvent::ResolvedOptions {
                        model: Some(model),
                        thinking_level,
                    })?;
                }
            }
            StreamEvent::StepUpdate { step_update: step } => {
                if let Some(text) = step.thinking_summary.filter(|text| !text.is_empty()) {
                    emit(RunnerEvent::Progress(SessionEventKind::ThoughtDelta {
                        text,
                    }))?;
                }
                let text = step.text_delta.filter(|text| !text.is_empty());
                let progress = match step.step_type.as_str() {
                    "agent_response" => text.map(|text| {
                        has_assistant_delta = true;
                        SessionEventKind::AssistantDelta { text }
                    }),
                    "thinking" | "reasoning" | "thought" => {
                        text.map(|text| SessionEventKind::ThoughtDelta { text })
                    }
                    "tool" => {
                        let info = step.tool_info.as_ref();
                        let Some(tool_name) = step
                            .tool_name
                            .or_else(|| info.and_then(|info| info.name.clone()))
                        else {
                            continue;
                        };
                        let error = info.and_then(|info| info.error.as_ref());
                        let ok = match step.state.as_str() {
                            "DONE" => Some(error.is_none()),
                            "ACTIVE" if tools.insert(step.step_index) => None,
                            _ => continue,
                        };
                        let summary = error
                            .and_then(|error| error.message.clone())
                            .or_else(|| {
                                let parameters = info?.parameters.as_ref()?;
                                ["CommandLine", "TargetFile", "AbsolutePath"]
                                    .iter()
                                    .find_map(|key| parameters[*key].as_str().map(str::to_owned))
                            })
                            .unwrap_or_default();
                        Some(SessionEventKind::ToolCall {
                            tool_name,
                            summary,
                            ok,
                        })
                    }
                    _ => None,
                };
                if let Some(kind) = progress {
                    emit(RunnerEvent::Progress(kind))?;
                }
            }
            StreamEvent::Result { result } => {
                if !has_assistant_delta {
                    if let Some(text) = result.response.filter(|text| !text.is_empty()) {
                        emit(RunnerEvent::Progress(SessionEventKind::AssistantDelta {
                            text,
                        }))?;
                    }
                }
                return match (result.status.as_str(), result.finished_reason.as_deref()) {
                    ("CANCELED" | "INTERRUPTED", _) | (_, Some("interrupted")) => {
                        Ok(RunnerOutcome::Cancelled)
                    }
                    ("SUCCESS", None) => Ok(RunnerOutcome::Completed {
                        summary: "Antigravity 已完成".into(),
                        changed_files: Vec::new(),
                    }),
                    _ => Err(RunnerError::Runtime(
                        result
                            .error
                            .or(result.finished_reason)
                            .unwrap_or_else(|| format!("agy 返回状态 {}", result.status)),
                    )),
                };
            }
            StreamEvent::Unknown => {}
        }
    }
    if cancellation.is_cancelled() {
        Ok(RunnerOutcome::Cancelled)
    } else {
        Err(RunnerError::Runtime("agy 在收到 result 前结束输出".into()))
    }
}
