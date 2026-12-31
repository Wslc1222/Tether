//! 全平权插件执行器：完整映射 `AgentRunner` Trait（动态探测、实时插话、图片、问答/审批、额度、终端接管）。
use crate::{manifest::PluginRunnerSpec, rpc::RpcClient, PluginManifest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};
use tether_core::{
    AccountState, AgentRunner, ApprovalDecision, CancellationToken, PlanEntry, RunnerAccountInfo,
    RunnerApprovalRequest, RunnerControl, RunnerError, RunnerEvent, RunnerInfo, RunnerOutcome,
    RunnerQuestionRequest, RunnerRequest, RunnerSlashCommand, RunnerSlashInvocation, RunnerSteer,
    SessionEventKind, SessionUsage, TetherRuntime, ToolCallContent, ToolCallKind, ToolCallStatus,
    ToolLocation, UserQuestionAnswer, UserQuestionResponse,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginTurnEvent {
    Activity {},
    TurnDispatched,
    ExternalSessionId {
        external_session_id: String,
    },
    ResolvedOptions {
        model: Option<String>,
        thinking_level: Option<String>,
        #[serde(default)]
        service_tier: Option<String>,
    },
    ThoughtDelta {
        text: String,
    },
    AssistantDelta {
        text: String,
    },
    ToolCall {
        tool_name: String,
        summary: String,
        ok: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<ToolCallKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<ToolCallStatus>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        locations: Vec<ToolLocation>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        content: Vec<ToolCallContent>,
    },
    Plan {
        entries: Vec<PlanEntry>,
    },
    UsageUpdated {
        usage: Box<SessionUsage>,
    },
    AccountUpdated {
        account: RunnerAccountInfo,
    },
    QuestionRequested {
        question: RunnerQuestionRequest,
    },
    ApprovalRequested {
        approval: RunnerApprovalRequest,
    },
    SteerAccepted {
        steer: RunnerSteer,
    },
    Completed {
        summary: String,
        #[serde(default)]
        changed_files: Vec<String>,
    },
    Failed {
        message: String,
    },
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlResponse {
    Question {
        question_id: String,
        answers: Option<Vec<UserQuestionAnswer>>,
    },
    Approval {
        approval_id: String,
        option_id: Option<String>,
    },
}

struct TurnInbox {
    runner_id: String,
    session_id: String,
    events: tether_core::runner::RunnerSender<PluginTurnEvent>,
}

struct Bridge {
    rpc: Arc<RpcClient>,
    turns: Mutex<Option<HashMap<String, TurnInbox>>>,
}

pub(crate) struct RegisteredRunners {
    runtime: Arc<TetherRuntime>,
    registrations: Vec<Arc<dyn AgentRunner>>,
    bridge: Arc<Bridge>,
}

impl RegisteredRunners {
    pub(crate) fn new(
        runtime: Arc<TetherRuntime>,
        manifest: &PluginManifest,
        rpc: Arc<RpcClient>,
    ) -> Self {
        let bridge = Arc::new(Bridge {
            rpc,
            turns: Mutex::new(Some(HashMap::new())),
        });
        let mut registrations: Vec<Arc<dyn AgentRunner>> = Vec::new();
        for spec in &manifest.runners {
            let runner = Arc::new(PluginRunner {
                id: format!("{}.{}", manifest.id, spec.id),
                spec: spec.clone(),
                bridge: bridge.clone(),
                detected_commands: Mutex::default(),
                workspace_commands: Mutex::default(),
            });
            let initial = runner.fallback_info(true);
            runtime.register_available_runner(runner.clone(), initial);
            registrations.push(runner);
        }
        Self {
            runtime,
            registrations,
            bridge,
        }
    }

    pub(crate) fn turn_event(
        &self,
        runner_id: &str,
        session_id: &str,
        request_id: &str,
        event: PluginTurnEvent,
    ) -> bool {
        if matches!(&event, PluginTurnEvent::AccountUpdated { account } if account.runner_id != runner_id)
        {
            return false;
        }
        self.bridge
            .turns
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|turns| turns.get(request_id))
            .is_some_and(|turn| {
                turn.runner_id == runner_id
                    && turn.session_id == session_id
                    && turn.events.send(event).is_ok()
            })
    }

    pub(crate) fn unregister(&self) {
        if self.bridge.turns.lock().unwrap().take().is_none() {
            return;
        }
        for runner in &self.registrations {
            self.runtime.unregister_runner(runner);
        }
    }
}

impl Drop for RegisteredRunners {
    fn drop(&mut self) {
        self.unregister();
    }
}

struct PluginRunner {
    id: String,
    spec: PluginRunnerSpec,
    bridge: Arc<Bridge>,
    detected_commands: Mutex<Vec<RunnerSlashCommand>>,
    workspace_commands: Mutex<HashMap<PathBuf, Vec<RunnerSlashCommand>>>,
}

impl PluginRunner {
    fn fallback_info(&self, available: bool) -> RunnerInfo {
        RunnerInfo {
            id: self.id.clone(),
            display_name: self
                .spec
                .display_name
                .clone()
                .unwrap_or_else(|| self.spec.id.clone()),
            available,
            detected_models: self.spec.models.clone(),
            default_model: self
                .spec
                .default_model
                .clone()
                .or_else(|| self.spec.models.first().cloned()),
            model_display_names: self.spec.model_display_names.clone(),
            service_tiers: self.spec.service_tiers.clone(),
            model_service_tiers: self.spec.model_service_tiers.clone(),
            default_service_tier: self.spec.default_service_tier.clone(),
            model_default_service_tiers: self.spec.model_default_service_tiers.clone(),
            supports_images: self.spec.supports_images,
            supports_steer: self.spec.supports_steer,
            ..RunnerInfo::default()
        }
    }
}

fn disconnected() -> RunnerError {
    RunnerError::Runtime("执行器插件已离线".into())
}

impl AgentRunner for PluginRunner {
    fn id(&self) -> &str {
        &self.id
    }

    fn supports_images(&self) -> bool {
        self.spec.supports_images
    }

    fn supports_steer(&self) -> bool {
        self.spec.supports_steer
    }

    fn detect(&self) -> RunnerInfo {
        let alive = self.bridge.turns.lock().unwrap().is_some() && self.bridge.rpc.is_alive();
        if !alive {
            return self.fallback_info(false);
        }
        if let Ok(value) = self.bridge.rpc.blocking_call(
            "runner.detect",
            json!({ "runner_id": self.id }),
            Duration::from_secs(3),
        ) {
            #[derive(Deserialize)]
            struct Detection {
                #[serde(flatten)]
                info: RunnerInfo,
                #[serde(default)]
                commands: Vec<RunnerSlashCommand>,
            }
            if let Ok(Detection { mut info, commands }) = serde_json::from_value(value) {
                *self.detected_commands.lock().unwrap() = commands;
                info.id = self.id.clone();
                return info;
            }
        }
        self.fallback_info(true)
    }

    fn list_commands(
        &self,
        workspace: &Path,
        external_session_id: Option<&str>,
    ) -> Vec<RunnerSlashCommand> {
        let detected = self.detected_commands.lock().unwrap().clone();
        let mut commands = BTreeMap::new();
        for command in self.spec.commands.iter().cloned().chain(detected) {
            if RunnerSlashCommand::valid_name(&command.name) && !command.source.trim().is_empty() {
                commands.insert(command.name.clone(), command);
            }
        }
        if self.spec.supports_commands {
            let mut params = json!({"runner_id": self.id, "workspace_path": workspace});
            if let Some(id) = external_session_id {
                params["external_session_id"] = json!(id);
            }
            if let Ok(value) = self.bridge.rpc.blocking_call(
                "runner.list_commands",
                params,
                Duration::from_secs(3),
            ) {
                if let Ok(dynamic) = serde_json::from_value::<Vec<RunnerSlashCommand>>(value) {
                    for command in dynamic {
                        if RunnerSlashCommand::valid_name(&command.name)
                            && !command.source.trim().is_empty()
                        {
                            commands.insert(command.name.clone(), command);
                        }
                    }
                }
            }
        }
        let commands: Vec<_> = commands.into_values().collect();
        self.workspace_commands
            .lock()
            .unwrap()
            .insert(workspace.to_path_buf(), commands.clone());
        commands
    }

    fn command_needs_new_turn(&self, workspace: &Path, prompt: &str) -> bool {
        let detected = self.detected_commands.lock().unwrap();
        let workspace_commands = self.workspace_commands.lock().unwrap();
        let commands = self
            .spec
            .commands
            .iter()
            .chain(detected.iter())
            .chain(workspace_commands.get(workspace).into_iter().flatten());
        RunnerSlashInvocation::find(prompt, |name| {
            commands.clone().any(|command| command.name == name)
        })
        .is_some()
    }

    fn probe_account(&self) -> Option<RunnerAccountInfo> {
        if !self.spec.supports_account {
            return None;
        }
        let reply = self.bridge.rpc.blocking_call(
            "runner.probe_account",
            json!({ "runner_id": self.id }),
            Duration::from_secs(5),
        );
        match reply {
            Ok(Value::Null) => None,
            Ok(value) => match serde_json::from_value::<RunnerAccountInfo>(value) {
                Ok(mut info) => {
                    info.runner_id = self.id.clone();
                    Some(info)
                }
                Err(_) => Some(RunnerAccountInfo {
                    runner_id: self.id.clone(),
                    state: AccountState::Error,
                    message: Some("执行器插件返回了无效的账号信息".into()),
                    ..Default::default()
                }),
            },
            Err(_) => Some(RunnerAccountInfo {
                runner_id: self.id.clone(),
                state: AccountState::Error,
                message: Some("执行器插件未响应账号查询".into()),
                ..Default::default()
            }),
        }
    }

    fn terminal_handoff_command(&self, external_session_id: &str) -> Option<String> {
        let value = self
            .bridge
            .rpc
            .blocking_call(
                "runner.terminal_handoff",
                json!({
                    "runner_id": self.id,
                    "external_session_id": external_session_id,
                }),
                Duration::from_secs(2),
            )
            .ok()?;
        value
            .get("command")
            .and_then(Value::as_str)
            .or_else(|| value.as_str())
            .filter(|cmd| !cmd.trim().is_empty())
            .map(str::to_owned)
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
        let request_id = request.request_id.clone();
        let session_id = request.session_id.clone();
        let (events, inbox) = control.event_channel();
        self.bridge
            .turns
            .lock()
            .unwrap()
            .as_mut()
            .ok_or_else(disconnected)?
            .insert(
                request_id.clone(),
                TurnInbox {
                    runner_id: self.id.clone(),
                    session_id: session_id.clone(),
                    events,
                },
            );
        let mut question: Option<(String, mpsc::Receiver<UserQuestionResponse>)> = None;
        let mut approvals = BTreeMap::<String, mpsc::Receiver<ApprovalDecision>>::new();
        let send_control = |response: ControlResponse| {
            self.bridge
                .rpc
                .blocking_notify(
                    "runner.control_response",
                    json!({
                        "runner_id": self.id,
                        "session_id": session_id,
                        "request_id": request_id,
                        "response": response,
                    }),
                )
                .map_err(|_| disconnected())
        };
        let mut run = || {
            let mut payload = json!(request);
            if RunnerSlashInvocation::find(&request.prompt, |_| true).is_some() {
                let commands = self.list_commands(
                    &request.workspace_path,
                    request.external_session_id.as_deref(),
                );
                if let Some(command) = RunnerSlashInvocation::find(&request.prompt, |name| {
                    commands.iter().any(|command| command.name == name)
                }) {
                    payload["slash_command"] = json!(command);
                }
            }
            self.bridge
                .rpc
                .blocking_notify(
                    "runner.run_turn",
                    json!({
                        "runner_id": self.id,
                        "request": payload,
                    }),
                )
                .map_err(|_| disconnected())?;
            let mut cancelling = false;
            loop {
                if !cancelling && control.cancellation().is_cancelled() {
                    self.bridge
                        .rpc
                        .blocking_notify(
                            "runner.cancel_turn",
                            json!({
                                "runner_id": self.id,
                                "session_id": session_id,
                                "request_id": request_id,
                            }),
                        )
                        .map_err(|_| disconnected())?;
                    cancelling = true;
                }
                while let Some(steer) = control.try_pop_steer() {
                    self.bridge
                        .rpc
                        .blocking_notify(
                            "runner.steer",
                            json!({
                                "runner_id": self.id,
                                "session_id": session_id,
                                "request_id": request_id,
                                "steer": steer,
                            }),
                        )
                        .map_err(|_| disconnected())?;
                }
                if let Some((question_id, answer)) = question.as_ref().and_then(|(id, receiver)| {
                    receiver.try_recv().ok().map(|answer| (id.clone(), answer))
                }) {
                    question = None;
                    let answers = match answer {
                        UserQuestionResponse::Submitted(answers) => Some(answers),
                        UserQuestionResponse::Dismissed => None,
                    };
                    send_control(ControlResponse::Question {
                        question_id: question_id.clone(),
                        answers,
                    })?;
                    emit(RunnerEvent::QuestionResolved { question_id })?;
                }
                let mut resolved = Vec::new();
                for (approval_id, receiver) in &approvals {
                    if let Ok(decision) = receiver.try_recv() {
                        let option_id = match decision {
                            ApprovalDecision::Selected(id) => Some(id),
                            ApprovalDecision::Denied => None,
                        };
                        send_control(ControlResponse::Approval {
                            approval_id: approval_id.clone(),
                            option_id,
                        })?;
                        emit(RunnerEvent::ApprovalResolved {
                            approval_id: approval_id.clone(),
                        })?;
                        resolved.push(approval_id.clone());
                    }
                }
                for approval_id in resolved {
                    approvals.remove(&approval_id);
                }
                let event = match inbox.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => {
                        control.wait_for_event(None);
                        continue;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return Err(disconnected()),
                };
                let event = match event {
                    PluginTurnEvent::Activity {} => RunnerEvent::Activity,
                    PluginTurnEvent::TurnDispatched => RunnerEvent::TurnDispatched,
                    PluginTurnEvent::ExternalSessionId {
                        external_session_id,
                    } => RunnerEvent::ExternalSessionId(external_session_id),
                    PluginTurnEvent::ResolvedOptions {
                        model,
                        thinking_level,
                        service_tier,
                    } => RunnerEvent::ResolvedOptions {
                        model,
                        thinking_level,
                        service_tier,
                    },
                    PluginTurnEvent::ThoughtDelta { text } => {
                        RunnerEvent::Progress(SessionEventKind::ThoughtDelta { text })
                    }
                    PluginTurnEvent::AssistantDelta { text } => {
                        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text })
                    }
                    PluginTurnEvent::ToolCall {
                        tool_name,
                        summary,
                        ok,
                        call_id,
                        kind,
                        status,
                        locations,
                        content,
                    } => RunnerEvent::Progress(
                        SessionEventKind::ToolCall {
                            tool_name,
                            summary,
                            ok,
                            call_id,
                            kind,
                            status,
                            locations,
                            content,
                        }
                        .normalized(),
                    ),
                    PluginTurnEvent::Plan { entries } => {
                        RunnerEvent::Progress(SessionEventKind::Plan { entries }.normalized())
                    }
                    PluginTurnEvent::UsageUpdated { usage } => RunnerEvent::UsageUpdated(usage),
                    PluginTurnEvent::AccountUpdated { account } => {
                        RunnerEvent::AccountUpdated(account)
                    }
                    PluginTurnEvent::QuestionRequested { question: ask } => {
                        if question.is_some() {
                            return Err(RunnerError::Runtime("上一条问题尚未结束".into()));
                        }
                        question = Some((
                            ask.question_id.clone(),
                            control.register_question(&ask.question_id),
                        ));
                        RunnerEvent::QuestionRequested(ask)
                    }
                    PluginTurnEvent::ApprovalRequested { approval } => {
                        if approvals.contains_key(&approval.approval_id) {
                            return Err(RunnerError::Runtime("审批 id 重复".into()));
                        }
                        approvals.insert(
                            approval.approval_id.clone(),
                            control.register_approval(&approval.approval_id),
                        );
                        RunnerEvent::ApprovalRequested(approval)
                    }
                    PluginTurnEvent::SteerAccepted { steer } => RunnerEvent::SteerAccepted(steer),
                    PluginTurnEvent::Completed {
                        summary,
                        changed_files,
                    } => {
                        return Ok(RunnerOutcome::Completed {
                            summary,
                            changed_files,
                        })
                    }
                    PluginTurnEvent::Failed { message } => {
                        return Err(RunnerError::Runtime(message))
                    }
                    PluginTurnEvent::Cancelled => return Ok(RunnerOutcome::Cancelled),
                };
                emit(event)?;
            }
        };
        let outcome = run();
        if let Some(turns) = self.bridge.turns.lock().unwrap().as_mut() {
            turns.remove(&request_id);
        }
        outcome
    }
}
