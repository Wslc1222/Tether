use super::{find_binary, shell_quote, ModelOptions};
use crate::{
    process::CliProcess, proxy::child_proxy_environment, AgentRunner, CancellationToken,
    RunnerAccountInfo, RunnerBrand, RunnerControl, RunnerError, RunnerEvent, RunnerInfo,
    RunnerOutcome, RunnerRequest, RunnerSlashCommand, RunnerSlashInvocation, TextCompletionRequest,
    TextCompletionResult,
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{btree_map::Entry, BTreeMap, HashSet},
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

mod account;
mod acp;
mod commands;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub struct AgyRunner {
    models: Mutex<Arc<ModelOptions>>,
    commands: commands::AcpCatalog,
}

const MODEL_PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const MODEL_PROBE_RETRY_DELAY: Duration = Duration::from_millis(300);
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

    fn list_commands(
        &self,
        workspace: &Path,
        external_session_id: Option<&str>,
    ) -> Vec<RunnerSlashCommand> {
        let mut commands = commands::discover(workspace);
        self.commands
            .merge(workspace, external_session_id, &mut commands);
        commands.into_values().collect()
    }

    fn command_needs_new_turn(&self, _workspace: &Path, prompt: &str) -> bool {
        RunnerSlashInvocation::find(prompt, |name| commands::builtin_description(name).is_some())
            .is_some()
    }

    fn detect(&self) -> RunnerInfo {
        let binary_path = binary_path();
        let cache = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::home_dir().map(|home| home.join(".cache")))
            .map(|root| root.join("tether/agy-models.json"));
        let ids = detect_model_ids(binary_path.as_deref(), cache.as_deref(), |path| {
            probe_models(path, MODEL_PROBE_TIMEOUT)
        });
        let settings =
            env::home_dir().map(|home| home.join(".gemini/antigravity-cli/settings.json"));
        let models = model_options(&ids, settings.as_deref());
        *self.models.lock().unwrap() = Arc::new(models.clone());
        let ModelOptions {
            detected_models,
            default_model,
            default_thinking_level,
            thinking_levels,
            model_thinking_levels,
        } = models;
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
            ..RunnerInfo::default()
        }
    }

    fn probe_account(&self) -> Option<RunnerAccountInfo> {
        Some(account::probe())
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
        request: RunnerRequest,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        let binary = binary_path().ok_or_else(|| RunnerError::BinaryNotFound(self.id().into()))?;
        let models = self.models.lock().unwrap().clone();
        acp::run_with_control(&binary, &request, &models, &self.commands, control, emit)
    }

    fn terminal_handoff_command(&self, external_session_id: &str) -> Option<String> {
        Some(format!(
            "agy --conversation {}",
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
    // print 模式下需要人工确认的工具会被拒绝。单次设置不改变用户的全局权限。
    command
        .args([
            "--print",
            "--output-format",
            "text",
            "--mode",
            "plan",
            "--sandbox",
            "--disable-slash-commands",
            "--settings",
            r#"{"toolPermission":"strict"}"#,
            "--print-timeout",
        ])
        .arg(format!("{}ms", request.timeout.as_millis().max(1)));
    if let Some(model) = &request.model {
        command.arg("--model").arg(model);
    }
    if let Some(level) = &request.thinking_level {
        command.arg("--effort").arg(level);
    }
    Ok(TextCompletionResult {
        text: CliProcess::complete_text(command, &request, cancellation)?,
        model: request.model,
    })
}

fn binary_path() -> Option<PathBuf> {
    find_binary(
        "agy",
        std::env::home_dir().map(|home| home.join(".local/bin/agy")),
    )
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

fn detect_model_ids(
    binary: Option<&Path>,
    cache: Option<&Path>,
    mut probe: impl FnMut(&Path) -> Option<Vec<String>>,
) -> Vec<String> {
    let Some(binary) = binary else {
        return Vec::new();
    };
    let nonempty = |ids: &Vec<String>| !ids.is_empty();
    let models = probe(binary).filter(nonempty).or_else(|| {
        thread::sleep(MODEL_PROBE_RETRY_DELAY);
        probe(binary).filter(nonempty)
    });
    if let Some(models) = models {
        if let Some((path, parent)) = cache.and_then(|path| Some((path, path.parent()?))) {
            let _ = (|| -> Option<()> {
                fs::create_dir_all(parent).ok()?;
                let mut file = tempfile::NamedTempFile::new_in(parent).ok()?;
                serde_json::to_writer(file.as_file_mut(), &models).ok()?;
                file.persist(path).ok()?;
                Some(())
            })();
        }
        models
    } else {
        cache
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
}

fn probe_models(binary: &Path, timeout: Duration) -> Option<Vec<String>> {
    let mut command = Command::new(binary);
    command
        .envs(child_proxy_environment())
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .args(["--output-format", "json", "models"]);
    parse_model_output(&probe_output(command, timeout)?)
}

fn probe_output(command: Command, timeout: Duration) -> Option<Vec<u8>> {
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
    Some(output)
}

fn parse_model_output(output: &[u8]) -> Option<Vec<String>> {
    let starts = std::iter::once(0).chain(
        output
            .iter()
            .enumerate()
            .filter_map(|(index, byte)| (*byte == b'\n').then_some(index + 1)),
    );
    starts
        .filter_map(|start| {
            serde_json::Deserializer::from_slice(&output[start..])
                .into_iter::<Value>()
                .next()?
                .ok()
        })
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
