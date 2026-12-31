use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::Path,
    sync::{mpsc as sync_mpsc, Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use tether_core::{
    bot_tools::{ToolError, ToolReply, ToolTarget},
    AccessMode, AgentRunner, ApprovalDecision, ApprovalOption, CancellationToken, PermissionMode,
    RunnerApprovalRequest, RunnerControl, RunnerError, RunnerEvent, RunnerInfo, RunnerOutcome,
    RunnerQuestionRequest, RunnerRequest, RunnerSteer, ServiceTierOption, SessionEventKind,
    SessionOrigin, SessionScope, SessionStatus, SqliteStore, TetherRuntime, UserQuestion,
    UserQuestionAnswer, UserQuestionResponse,
};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSettingsStore},
    ActionScope, BridgeFuture, DialogSpec, HeaderActionMode, HostBridge, MainLayout,
    PluginAppState, PluginHost, PluginSlot,
    PluginSlot::{CommandTab, HeaderTools, LeftSidebar, MainHeader, MainView, Modal, Popover, RightPanel},
    PluginState, RpcFrame, SetSurfaceParams, SurfaceMode, UiNode,
};
use tokio::{
    sync::{mpsc, oneshot, Notify},
    time::timeout,
};

const PLUGIN: &str = "agent-group";
const GROUP: &str = "发布协作";
const RUNNER: &str = "synthetic";
const ALT_RUNNER: &str = "synthetic-alt";
const BOT: &str = "synthetic-bot";
const WAIT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct AppBridge {
    dialog_replies: Mutex<VecDeque<(&'static str, Value)>>,
    host: OnceLock<Weak<PluginHost>>,
    surface_calls: Mutex<Vec<SetSurfaceParams>>,
    surface_changed: Notify,
    avatar_picker: Notify,
}

impl HostBridge for AppBridge {
    fn call_app(&self, plugin_id: &str, method: &str, params: Value) -> BridgeFuture {
        assert_eq!(plugin_id, PLUGIN);
        let result = match method {
            "app.get_state" => {
                assert_eq!(params, json!({}));
                let calls = self.surface_calls.lock().unwrap();
                let surface = calls.last().filter(|call| call.open).map(|call| {
                    json!({
                        "plugin_id": plugin_id, "entry_id": call.entry_id,
                        "mode": call.mode, "visible": true
                    })
                });
                json!({"right_surface": surface})
            }
            "ui.pick_path" => {
                assert_eq!(
                    params,
                    json!({"files":true, "multiple":false, "prompt":"选择头像图片"})
                );
                self.avatar_picker.notify_one();
                json!({"paths":[]})
            }
            "ui.show_dialog" => {
                let dialog: DialogSpec =
                    serde_json::from_value(params).expect("桌面宿主必须能解析表单");
                let (title, values) = self.dialog_replies.lock().unwrap().pop_front().unwrap();
                assert_eq!(dialog.title, title);
                if title == "新建群聊" {
                    assert_eq!(
                        dialog
                            .fields
                            .iter()
                            .map(|field| field.key.as_str())
                            .collect::<Vec<_>>(),
                        ["name", "workspace_id"]
                    );
                }
                for field in values.as_object().unwrap().keys() {
                    assert!(
                        dialog.fields.iter().any(|spec| &spec.key == field),
                        "{field}"
                    );
                }
                json!({"submitted": true, "values": values})
            }
            "ui.set_surface" => {
                let request: SetSurfaceParams = serde_json::from_value(params).unwrap();
                let entry = request.entry_id.as_deref().unwrap();
                let mode = request.mode.unwrap();
                assert_eq!(entry, "view_options");
                let host = self.host.get().unwrap().upgrade().unwrap();
                let manifest = host.snapshot(plugin_id).unwrap().manifest;
                let action = manifest.resolve_surface(&request).unwrap();
                let mut calls = self.surface_calls.lock().unwrap();
                if let Some(previous) = calls.last().filter(|p| p.open) {
                    let old = previous.mode.unwrap();
                    let old_entry = previous.entry_id.as_deref().unwrap();
                    if old != mode || old_entry != entry {
                        assert!(request.open);
                        if old != mode {
                            host.set_slot_visible(plugin_id, action.surface_slot(old), false)
                                .unwrap();
                        }
                        host.surface_changed(plugin_id, old_entry, old, false);
                    }
                }
                host.set_slot_visible(plugin_id, action.surface_slot(mode), request.open)
                    .unwrap();
                host.surface_changed(plugin_id, entry, mode, request.open);
                calls.push(request);
                self.surface_changed.notify_one();
                json!({})
            }
            "ui.set_modal" => panic!("agent-group v3 不再调用 ui.set_modal：{params}"),
            "app.clipboard_write" | "app.toast" => json!({}),
            _ => panic!("未预期的桌面调用 {method}：{params}"),
        };
        Box::pin(async move { Ok(result) })
    }

    fn call_bots(&self, plugin_id: &str, method: &str, params: Value) -> BridgeFuture {
        assert_eq!(
            (plugin_id, method, params),
            (PLUGIN, "bots.list", json!({}))
        );
        Box::pin(async { Ok(json!({"bots": [{"id": BOT, "display_name": "合成 Bot"}]})) })
    }
}

enum RunnerStep {
    Delta(&'static str),
    ToolCall {
        tool_name: &'static str,
        summary: &'static str,
        call_id: &'static str,
        ok: Option<bool>,
    },
    Pause(oneshot::Sender<sync_mpsc::Sender<()>>),
    AcceptSteer(oneshot::Sender<RunnerSteer>),
    Approve(oneshot::Sender<ApprovalDecision>),
    Ask(oneshot::Sender<UserQuestionResponse>),
    Complete,
    Fail(&'static str),
}

struct Turn {
    request: RunnerRequest,
    steps: sync_mpsc::Sender<RunnerStep>,
}

impl Turn {
    fn delta(&self, text: &'static str) {
        self.steps.send(RunnerStep::Delta(text)).unwrap();
    }

    fn tool_call(
        &self,
        tool_name: &'static str,
        summary: &'static str,
        call_id: &'static str,
        ok: Option<bool>,
    ) {
        self.steps
            .send(RunnerStep::ToolCall {
                tool_name,
                summary,
                call_id,
                ok,
            })
            .unwrap();
    }

    async fn accept_steer(&self) -> RunnerSteer {
        let (tx, rx) = oneshot::channel();
        self.steps.send(RunnerStep::AcceptSteer(tx)).unwrap();
        timeout(WAIT, rx)
            .await
            .expect("等待 Runner 接受原生 steer 超时")
            .expect("Runner 未回传接受的 steer")
    }

    fn complete(self) {
        self.steps.send(RunnerStep::Complete).unwrap();
    }
}

struct SyntheticRunner {
    info: RunnerInfo,
    turns: mpsc::UnboundedSender<Turn>,
}

impl AgentRunner for SyntheticRunner {
    fn id(&self) -> &str {
        &self.info.id
    }

    fn detect(&self) -> RunnerInfo {
        self.info.clone()
    }

    fn supports_images(&self) -> bool {
        self.info.supports_images
    }

    fn supports_steer(&self) -> bool {
        self.info.supports_steer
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
        let (steps, commands) = sync_mpsc::channel();
        self.turns.send(Turn { request, steps }).unwrap();
        while !control.cancellation().is_cancelled() {
            match commands.recv_timeout(Duration::from_millis(10)) {
                Ok(RunnerStep::Delta(text)) => {
                    emit(RunnerEvent::Progress(SessionEventKind::AssistantDelta {
                        text: text.into(),
                    }))?;
                }
                Ok(RunnerStep::ToolCall {
                    tool_name,
                    summary,
                    call_id,
                    ok,
                }) => {
                    emit(RunnerEvent::Progress(SessionEventKind::ToolCall {
                        tool_name: tool_name.into(),
                        summary: summary.into(),
                        ok,
                        call_id: Some(call_id.into()),
                        kind: None,
                        status: None,
                        locations: Vec::new(),
                        content: Vec::new(),
                    }))?;
                }
                Ok(RunnerStep::Pause(ready)) => {
                    let (release, resume) = sync_mpsc::channel();
                    let _ = ready.send(release);
                    resume
                        .recv_timeout(WAIT)
                        .map_err(|err| RunnerError::Runtime(err.to_string()))?;
                }
                Ok(RunnerStep::AcceptSteer(reply)) => {
                    let deadline = std::time::Instant::now() + WAIT;
                    let steer = loop {
                        if let Some(steer) = control.try_pop_steer() {
                            break steer;
                        }
                        if control.cancellation().is_cancelled()
                            || std::time::Instant::now() >= deadline
                        {
                            return Err(RunnerError::Runtime("等待原生 steer 超时".into()));
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    };
                    emit(RunnerEvent::SteerAccepted(steer.clone()))?;
                    let _ = reply.send(steer);
                }
                Ok(RunnerStep::Approve(reply)) => {
                    let decisions = control.register_approval("write-review");
                    emit(RunnerEvent::ApprovalRequested(RunnerApprovalRequest {
                        approval_id: "write-review".into(),
                        title: "确认写入发布说明".into(),
                        detail: Some("release.md".into()),
                        options: vec![ApprovalOption {
                            id: "allow".into(),
                            label: "允许一次".into(),
                            allow: true,
                        }],
                    }))?;
                    let decision = decisions
                        .recv_timeout(WAIT)
                        .map_err(|err| RunnerError::Runtime(err.to_string()))?;
                    let _ = reply.send(decision);
                }
                Ok(RunnerStep::Ask(reply)) => {
                    let answers = control.register_question("publish");
                    emit(RunnerEvent::QuestionRequested(RunnerQuestionRequest {
                        question_id: "publish".into(),
                        message: Some("确认发布参数".into()),
                        questions: vec![UserQuestion {
                            id: "token".into(),
                            header: None,
                            prompt: "输入发布口令".into(),
                            options: vec![],
                            multi_select: false,
                            allow_custom: true,
                            secret: true,
                        }],
                    }))?;
                    let answer = answers
                        .recv_timeout(WAIT)
                        .map_err(|err| RunnerError::Runtime(err.to_string()))?;
                    let _ = reply.send(answer);
                }
                Ok(RunnerStep::Complete) => {
                    return Ok(RunnerOutcome::Completed {
                        summary: "完成".into(),
                        changed_files: Vec::new(),
                    });
                }
                Ok(RunnerStep::Fail(error)) => return Err(RunnerError::Runtime(error.into())),
                Err(sync_mpsc::RecvTimeoutError::Timeout) => {}
                Err(sync_mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(RunnerOutcome::Cancelled)
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}

struct AgentGroup {
    host: Arc<PluginHost>,
    runtime: Arc<TetherRuntime>,
    temp: tempfile::TempDir,
    bridge: Arc<AppBridge>,
    turns: mpsc::UnboundedReceiver<Turn>,
    workspace_id: String,
}

impl AgentGroup {
    async fn start() -> Self {
        Self::start_in_with_steer(tempfile::tempdir().unwrap(), false).await
    }

    async fn start_with_steer(native_steer: bool) -> Self {
        Self::start_in_with_steer(tempfile::tempdir().unwrap(), native_steer).await
    }

    async fn start_in(temp: tempfile::TempDir) -> Self {
        Self::start_in_with_steer(temp, false).await
    }

    async fn start_in_with_steer(temp: tempfile::TempDir, native_steer: bool) -> Self {
        let workspace = temp.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let workspace = runtime
            .add_workspace(&workspace, AccessMode::ReadOnly)
            .unwrap();
        let (started, turns) = mpsc::unbounded_channel();
        for (id, display_name, model, thinking_levels) in [
            (RUNNER, "合成执行器", "test-model", &["xhigh", "high"][..]),
            (ALT_RUNNER, "备用执行器", "alt-model", &["low"][..]),
        ] {
            let runner = Arc::new(SyntheticRunner {
                info: RunnerInfo {
                    id: id.into(),
                    display_name: display_name.into(),
                    binary_path: None,
                    available: true,
                    detected_models: vec![model.into()],
                    thinking_levels: thinking_levels
                        .iter()
                        .map(|level| (*level).into())
                        .collect(),
                    default_model: None,
                    default_thinking_level: None,
                    model_thinking_levels: BTreeMap::new(),
                    model_service_tiers: if id == RUNNER {
                        BTreeMap::from([(
                            model.into(),
                            vec![
                                ServiceTierOption {
                                    id: "default".into(),
                                    label: "标准".into(),
                                    description: None,
                                },
                                ServiceTierOption {
                                    id: "priority".into(),
                                    label: "Fast".into(),
                                    description: None,
                                },
                            ],
                        )])
                    } else {
                        BTreeMap::new()
                    },
                    default_service_tier: (id == RUNNER).then(|| "default".into()),
                    supports_images: id == RUNNER,
                    supports_steer: native_steer && id == RUNNER,
                    brand: None,
                    ..RunnerInfo::default()
                },
                turns: started.clone(),
            });
            runtime.register_available_runner(runner.clone(), runner.detect());
        }

        let settings_path = temp.path().join("settings.json");
        let settings =
            || PluginSettingsStore::new(&settings_path, Arc::new(MemorySecretStore::default()));
        let bridge = Arc::new(AppBridge::default());
        let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let discovered = PluginHost::discover_in_with_settings_and_bridge(
            runtime.clone(),
            [plugins.clone()],
            settings(),
            bridge.clone(),
        );
        assert!(
            discovered.discovery_issues().is_empty(),
            "{:?}",
            discovered.discovery_issues()
        );
        let original = discovered.snapshot(PLUGIN).expect("发现 agent-group 清单");
        let rail = original.manifest.entries.rail.unwrap();
        assert_eq!(rail.main_layout, Some(MainLayout::Fixed));
        assert_eq!(rail.hide_host_header, Some(true));
        assert!(rail.context_actions);
        let actions = &original.manifest.entries.header_actions;
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].mode, HeaderActionMode::Popover);
        assert!(!original.manifest.panel_header && !original.manifest.popover_header);
        assert_eq!(actions[0].scope, Some(ActionScope::ViewLocal));
        assert_eq!(
            actions[0].surfaces.as_deref(),
            Some([SurfaceMode::Card, SurfaceMode::Panel, SurfaceMode::Tab].as_slice())
        );
        assert_eq!(actions[0].surface_slot(SurfaceMode::Tab), CommandTab);
        assert!(actions[0].fullscreen_mode.is_none());
        assert!(original.manifest.slots.contains(&CommandTab));
        assert!(original.manifest.slots.contains(&HeaderTools));
        assert_eq!(actions[0].id, "view_options");
        assert_eq!(actions[0].icon, "layers");
        assert!(actions[0].requires.is_empty());
        assert!(!original.manifest.subscribe.iter().any(|s| s == "accounts"));
        assert!(original.manifest.slots.contains(&RightPanel));
        assert!(!original.manifest.slots.contains(&Modal));

        // 仅在测试目录改写入口，记录原始帧，再交给真实宿主。执行的仍是仓库中的 main.py。
        let recorded = temp.path().join(PLUGIN);
        fs::create_dir(&recorded).unwrap();
        let manifest = fs::read_to_string(original.manifest_path).unwrap();
        let manifest_json: Value = toml::from_str(&manifest).unwrap();
        let schema = serde_json::from_str(include_str!(
            "../../../schemas/plugin-manifest-v3.schema.json"
        ))
        .unwrap();
        jsonschema::draft202012::new(&schema)
            .unwrap()
            .validate(&manifest_json)
            .expect("agent-group 清单必须符合 v3 Schema");
        let entry = r#"entry = "python3 main.py""#;
        assert!(manifest.contains(entry));
        fs::write(
            recorded.join("plugin.toml"),
            manifest.replace(entry, r#"entry = "python3 -B record.py""#),
        )
        .unwrap();
        fs::write(
            recorded.join("record.py"),
            format!(
                r#"from pathlib import Path
import runpy
import sys

main = {}
sys.path.insert(0, str(Path(main).parent))
stdout = sys.stdout

with open("wire.ndjson", "w", encoding="utf-8") as wire:
    class RecordingStdout:
        def write(self, line):
            wire.write(line)
            wire.flush()
            return stdout.write(line)

        def flush(self):
            stdout.flush()

    sys.stdout = RecordingStdout()
    runpy.run_path(main, run_name="__main__")
"#,
                json!(plugins.join(PLUGIN).join("main.py")),
            ),
        )
        .unwrap();

        let host = Arc::new(PluginHost::discover_in_with_settings_and_bridge(
            runtime.clone(),
            [temp.path()],
            settings(),
            bridge.clone(),
        ));
        assert!(bridge.host.set(Arc::downgrade(&host)).is_ok());
        assert!(
            host.discovery_issues().is_empty(),
            "{:?}",
            host.discovery_issues()
        );
        host.push_app_state(PluginAppState {
            active_view: Some(format!("plugin:{PLUGIN}")),
            active_workspace_id: Some(workspace.id.clone()),
            ..PluginAppState::default()
        });

        let events = runtime.subscribe();
        let weak_host = Arc::downgrade(&host);
        std::thread::spawn(move || {
            while let (Ok(event), Some(host)) = (events.recv(), weak_host.upgrade()) {
                host.push_runtime_event(event);
            }
        });
        host.start_plugin(PLUGIN).await.unwrap();
        host.set_slot_visible(PLUGIN, MainView, true).unwrap();
        host.set_slot_visible(PLUGIN, MainHeader, true).unwrap();
        host.set_slot_visible(PLUGIN, HeaderTools, true).unwrap();

        let fixture = Self {
            host,
            runtime,
            temp,
            bridge,
            turns,
            workspace_id: workspace.id,
        };
        fixture
            .wait_view(LeftSidebar, |view| action(view, "new_group").is_some())
            .await;
        fixture
            .wait_main(|view| action(view, "new_group").is_some())
            .await;
        fixture
            .wait_view(HeaderTools, |view| action(view, "view_options").is_some())
            .await;
        // 工具和事件通过独立 RPC 注册，宿主可能并发处理。等两个目录都就绪。
        let directory = &fixture.runtime.bot_tools;
        let mut changes = directory.subscribe();
        timeout(WAIT, async {
            while directory
                .get_for(ToolTarget::Bots, "agent-group.list_groups")
                .is_none()
                || directory
                    .get_event_for(ToolTarget::Bots, "agent-group.control_required")
                    .is_none()
            {
                changes.changed().await.unwrap();
            }
        })
        .await
        .expect("等待 agent-group 注册 MCP 工具和事件超时");
        assert_eq!(
            fixture.host.snapshot(PLUGIN).unwrap().state,
            PluginState::Running
        );
        fixture
    }

    async fn wait_main(&self, predicate: impl Fn(&Value) -> bool) -> Value {
        self.wait_view(MainView, predicate).await
    }

    async fn wait_main_stopped(&self, predicate: impl Fn(&Value) -> bool) -> Value {
        let view = self.wait_main(predicate).await;
        self.wait_view(HeaderTools, |header| !topic_running(header))
            .await;
        view
    }

    async fn wait_view(&self, slot: PluginSlot, predicate: impl Fn(&Value) -> bool) -> Value {
        let mut changes = self.host.subscribe();
        timeout(WAIT, async {
            loop {
                let snapshot = self.host.snapshot(PLUGIN).unwrap();
                if let Some(root) = snapshot.views.get(&slot) {
                    let view = serde_json::to_value(root).unwrap();
                    if predicate(&view) {
                        return view;
                    }
                }
                changes.recv().await.unwrap();
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "等待 {slot:?} 渲染超时：{:?}",
                self.host.snapshot(PLUGIN).unwrap().logs
            )
        })
    }

    async fn click(&self, action_id: &str) {
        self.click_from(action_id, MainView, None).await;
    }

    async fn topic_action(&self, field: &str, topic: &Value) {
        let header = self
            .wait_view(MainHeader, |view| {
                keyed(view, "topic-tabs").is_some_and(|strip| {
                    strip["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|item| item["id"] == *topic)
                        && (field == "select_action_id" || strip["active_id"] == *topic)
                })
            })
            .await;
        let strip = keyed(&header, "topic-tabs").unwrap();
        let payload = if field == "add_action_id" {
            strip["add_payload"].clone()
        } else {
            let item = strip["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == *topic)
                .unwrap();
            let mut payload = item["payload"].clone();
            payload["id"] = topic.clone();
            payload
        };
        self.host
            .dispatch_action_from(
                PLUGIN,
                strip[field].as_str().unwrap(),
                payload,
                "slot",
                Some(MainHeader),
            )
            .await
            .unwrap();
    }

    async fn click_from(&self, action_id: &str, slot: PluginSlot, inputs: Option<Value>) {
        let view = self
            .wait_view(slot, |view| action(view, action_id).is_some())
            .await;
        let button = action(&view, action_id).unwrap();
        if let Some(inputs) = &inputs {
            let input_keys = button["include_input_keys"].as_array().unwrap();
            let values = inputs.as_object().unwrap();
            assert_eq!(input_keys.len(), values.len());
            for key in input_keys {
                let key = key.as_str().unwrap();
                assert!(values[key].is_string());
                let field = keyed(&view, key).unwrap();
                assert!(matches!(
                    field["kind"].as_str(),
                    Some("input" | "textarea" | "chat_composer")
                ));
            }
        }
        self.click_node(button, slot, inputs).await;
    }

    async fn click_node(&self, node: &Value, slot: PluginSlot, inputs: Option<Value>) {
        let mut payload = node["payload"].clone();
        if let Some(inputs) = inputs {
            payload["inputs"] = inputs;
        }
        self.host
            .dispatch_action_from(
                PLUGIN,
                node["action_id"].as_str().unwrap(),
                payload,
                "slot",
                Some(slot),
            )
            .await
            .unwrap();
    }

    async fn set_surface(&self, mode: SurfaceMode, open: bool) {
        self.bridge
            .call_app(
                PLUGIN,
                "ui.set_surface",
                json!({"entry_id": "view_options", "mode": mode, "open": open}),
            )
            .await
            .unwrap();
    }

    async fn open_filters(&self) -> Value {
        self.set_surface(SurfaceMode::Panel, true).await;
        self.wait_view(RightPanel, |view| {
            keyed(view, "group-view-options").is_some()
        })
        .await
    }

    async fn open_settings(&self) -> Value {
        self.set_surface(SurfaceMode::Tab, true).await;
        self.select_in(CommandTab, "switch_tab", "settings").await;
        self.wait_view(CommandTab, |view| {
            keyed(view, "panel-group-settings").is_some()
        })
        .await
    }

    async fn select_panel(&self, action_id: &str, value: &str) -> Value {
        self.select_in(CommandTab, action_id, value).await
    }

    async fn select_in(&self, slot: PluginSlot, action_id: &str, value: &str) -> Value {
        let control = |node: &Value| {
            node["action_id"] == action_id
                && matches!(node["kind"].as_str(), Some("select" | "segmented"))
        };
        let panel = self
            .wait_view(slot, |panel| find_node(panel, &control).is_some())
            .await;
        let field = find_node(&panel, &control).unwrap();
        assert_ne!(field["selected"], value);
        assert!(
            field["options"]
                .as_array()
                .unwrap()
                .iter()
                .any(|option| option["value"] == value),
            "{action_id} 未提供选项 {value}：{field}"
        );
        self.host
            .dispatch_action_from(
                PLUGIN,
                action_id,
                json!({"value": value}),
                "slot",
                Some(slot),
            )
            .await
            .unwrap();
        self.wait_view(slot, |panel| {
            find_node(panel, &control).is_some_and(|field| field["selected"] == value)
        })
        .await
    }

    async fn pick_model(&self, runner: &str, model: &str, thinking: &str, tier: Option<&str>) {
        let panel = self
            .wait_view(CommandTab, |panel| {
                keyed(panel, "mf_model_picker").is_some()
            })
            .await;
        let picker = keyed(&panel, "mf_model_picker").unwrap();
        let mut payload = picker["payload"].clone();
        let selection = json!({
            "runner_id": runner, "model": model, "thinking_level": thinking, "service_tier": tier,
        });
        payload
            .as_object_mut()
            .unwrap()
            .extend(selection.as_object().unwrap().clone());
        self.host
            .dispatch_action_from(PLUGIN, "mf_model_picker", payload, "slot", Some(CommandTab))
            .await
            .unwrap();
        self.wait_view(CommandTab, |panel| {
            keyed(panel, "mf_model_picker").is_some_and(|picker| {
                selection
                    .as_object()
                    .unwrap()
                    .iter()
                    .all(|(key, value)| &picker[key] == value)
            })
        })
        .await;
    }

    async fn expect_member_surfaces(&self, expected: &[(SurfaceMode, bool)]) {
        timeout(WAIT, async {
            loop {
                {
                    let calls = self.bridge.surface_calls.lock().unwrap();
                    if calls.len() >= expected.len() {
                        assert!(calls
                            .iter()
                            .all(|call| call.entry_id.as_deref() == Some("view_options")));
                        let opened: Vec<_> = calls
                            .iter()
                            .map(|call| (call.mode.unwrap(), call.open))
                            .collect();
                        assert_eq!(opened, expected);
                        return;
                    }
                }
                self.bridge.surface_changed.notified().await;
            }
        })
        .await
        .expect("未收到插件的右侧面板请求");
    }

    async fn send(&self, text: &str) {
        let view = self
            .wait_main(|view| keyed(view, "composer-send").is_some())
            .await;
        self.click_node(
            keyed(&view, "composer-send").unwrap(),
            MainView,
            Some(json!({"composer_input": text})),
        )
        .await;
    }

    async fn type_draft(&self, text: &str) {
        let view = self
            .wait_main(|view| keyed(view, "composer_input").is_some())
            .await;
        let composer = keyed(&view, "composer_input").unwrap();
        self.host
            .dispatch_action_from(
                PLUGIN,
                composer["action_id"].as_str().unwrap(),
                json!({"value": text, "trigger": "change"}),
                "slot",
                Some(MainView),
            )
            .await
            .unwrap();
    }

    async fn create_group(&self) -> String {
        self.bridge.dialog_replies.lock().unwrap().push_back((
            "新建群聊",
            json!({"name": GROUP, "workspace_id": self.workspace_id}),
        ));
        self.click_from("new_group", LeftSidebar, None).await;
        self.expect_member_surfaces(&[(SurfaceMode::Tab, true)])
            .await;
        let panel = self
            .wait_view(CommandTab, |view| action(view, "add_member").is_some())
            .await;
        let tabs = keyed(&panel, "workspace-tabs").unwrap();
        assert_eq!(tabs["kind"], "segmented");
        assert_eq!(tabs["selected"], "members");
        let tab_values: Vec<_> = tabs["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option["value"].as_str().unwrap())
            .collect();
        assert_eq!(tab_values, ["members", "settings", "history", "canvas"]);
        let group_id = action(&panel, "add_member").unwrap()["payload"]["group_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let blank = self.group_state(&group_id).await;
        assert_eq!(blank["members"], json!([]));

        for (name, runner, model, thinking, tier) in [
            ("成员 A", RUNNER, "test-model", "high", Some("default")),
            ("成员 B", ALT_RUNNER, "alt-model", "low", None),
        ] {
            self.click_from("add_member", CommandTab, None).await;
            let panel = self
                .wait_view(CommandTab, |view| action(view, "save_member").is_some())
                .await;
            let form = keyed(&panel, "panel-member-form").unwrap();
            let picker = keyed(form, "mf_model_picker").unwrap();
            assert_eq!(picker["kind"], "model_picker");
            assert_eq!(picker["runner_id"], RUNNER);
            assert_eq!(picker["allow_runner_switch"], true);
            assert_eq!(picker["allow_default"], false);
            assert_eq!(picker["model"], "test-model");
            assert_eq!(picker["thinking_level"], "xhigh");
            assert_eq!(picker["full_width"], true);
            assert!(keyed(form, "mf_alias").is_none());
            self.pick_model(runner, model, thinking, tier).await;
            self.click_from(
                "save_member",
                CommandTab,
                Some(json!({
                    "mf_display_name": name,
                    "mf_role_prompt": format!("处理 {name} 的分工"),
                })),
            )
            .await;
            self.wait_view(CommandTab, |view| {
                keyed(view, "panel-member-form").is_none() && has_text(view, name)
            })
            .await;
            self.wait_main(|view| {
                keyed(view, "composer_input").is_some_and(|composer| {
                    composer["kind"] == "chat_composer"
                        && composer["completions"].as_array().is_some_and(|triggers| {
                            triggers.iter().any(|trigger| {
                                trigger["trigger"] == "@"
                                    && trigger["items"].as_array().is_some_and(|items| {
                                        items.iter().any(|item| item["value"] == name)
                                    })
                            })
                        })
                })
            })
            .await;
        }

        let panel = self
            .wait_view(CommandTab, |view| has_text(view, "成员 B"))
            .await;
        assert!(!panel.to_string().contains("本群累计 Token"));
        assert!(!panel.to_string().contains("跟随全局"));
        assert!(has_text(&panel, "合成执行器 · test-model · 最大 high"));
        let group = self.group_state(&group_id).await;
        assert!(group["group"]["lead_member_id"].is_null());
        let members = group["members"].as_array().unwrap();
        assert_eq!(members.len(), 2);
        for (member, (name, runner, model, thinking, tier)) in members.iter().zip([
            ("成员 A", RUNNER, "test-model", "high", Some("default")),
            ("成员 B", ALT_RUNNER, "alt-model", "low", None),
        ]) {
            let card = keyed(&panel, &format!("panel-member-{}", member["id"].as_str().unwrap()))
                .unwrap();
            let edit = action(card, "edit_member").unwrap();
            assert_eq!(edit["payload"]["group_id"], group_id);
            assert_eq!(edit["payload"]["member_id"], member["id"]);
            let menu = keyed(
                card,
                &format!("member-menu-{}", member["id"].as_str().unwrap()),
            )
            .unwrap();
            assert_eq!(menu["kind"], "button");
            assert_eq!(menu["icon"], "ellipsis");
            let actions = menu["menu_items"].as_array().unwrap();
            assert_eq!(actions.len(), 2);
            for (item, expected) in actions
                .iter()
                .zip(["save_member_as_template", "remove_member"])
            {
                assert_eq!(item["action_id"], expected);
                assert_eq!(item["payload"]["group_id"], group_id);
                assert_eq!(item["payload"]["member_id"], member["id"]);
                assert_ne!(item["disabled"], true);
            }
            assert_eq!(actions[1]["tone"], "danger");
            assert!(member.get("alias").is_none());
            assert_eq!(member["display_name"], name);
            assert_eq!(member["role_prompt"], format!("处理 {name} 的分工"));
            assert_eq!(member["runner_id"], runner);
            assert_eq!(member["model"], model);
            assert_eq!(member["thinking_level"], thinking);
            assert_eq!(member["service_tier"].as_str(), tier);
            assert!(member["session_id"].is_null());
        }
        assert!(self.runtime.list_sessions().unwrap().is_empty());
        assert_eq!(
            json!(self.host.snapshot(PLUGIN).unwrap().view_context),
            json!({"view":"plugin:agent-group","workspace_id":self.workspace_id,"session_id":null,
                   "runner_ids":[RUNNER,ALT_RUNNER]})
        );
        group_id
    }

    async fn next_turn(&mut self, name: &str) -> Turn {
        let thinking = if name == "成员 A" { "high" } else { "low" };
        self.next_turn_with_level(name, thinking).await
    }

    async fn next_turn_with_level(&mut self, name: &str, thinking: &str) -> Turn {
        let turn = timeout(WAIT, self.turns.recv())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "等待 {name} 启动超时：{:?}",
                    self.host.snapshot(PLUGIN).unwrap().logs
                )
            })
            .unwrap();
        let session = self
            .runtime
            .get_session(&turn.request.session_id)
            .unwrap()
            .unwrap();
        let (runner, model) = if name == "成员 A" {
            (RUNNER, "test-model")
        } else {
            (ALT_RUNNER, "alt-model")
        };
        assert_eq!(session.runner_id, runner);
        assert_eq!(turn.request.model.as_deref(), Some(model));
        assert_eq!(turn.request.thinking_level.as_deref(), Some(thinking));
        turn
    }

    async fn no_turn(&mut self) {
        if let Ok(Some(turn)) = timeout(Duration::from_millis(100), self.turns.recv()).await {
            panic!("不应触发新的成员轮次：{:?}", turn.request);
        }
    }

    async fn group_state(&self, group_id: &str) -> Value {
        self.tool(ToolTarget::Bots, "get_group", json!({"group_id": group_id}))
            .await
    }

    async fn call_tool(
        &self,
        target: ToolTarget,
        name: &str,
        args: Value,
    ) -> Result<ToolReply, ToolError> {
        let tool = self
            .runtime
            .bot_tools
            .get_for(target, &format!("{PLUGIN}.{name}"))
            .unwrap_or_else(|| panic!("{target:?} 未注册 {name}"));
        let caller = match target {
            ToolTarget::Bots => BOT,
            ToolTarget::Runners => RUNNER,
        };
        timeout(
            WAIT,
            (tool.call)(caller.into(), args.as_object().unwrap().clone()),
        )
        .await
        .unwrap()
    }

    async fn tool(&self, target: ToolTarget, name: &str, args: Value) -> Value {
        let result = self
            .call_tool(target, name, args)
            .await
            .unwrap_or_else(|err| panic!("{target:?} 调用 {name} 失败：{err:?}"));
        Value::Object(result.structured.unwrap())
    }

    async fn wait_control(&self, group_id: &str, kind: &str) -> Value {
        timeout(WAIT, async {
            loop {
                let pending = self
                    .tool(
                        ToolTarget::Bots,
                        "list_pending_controls",
                        json!({"group_id":group_id}),
                    )
                    .await;
                if let Some(card) = pending["controls"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|card| card["control_type"] == kind)
                {
                    return card.clone();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("未收到 {kind} 控制卡"))
    }

    fn wire_frames(&self) -> Vec<Value> {
        fs::read_to_string(self.temp.path().join(PLUGIN).join("wire.ndjson"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn finish(self) {
        self.finish_with_dialogs(1).await;
    }

    async fn finish_with_dialogs(self, dialog_count: usize) {
        assert!(self.bridge.dialog_replies.lock().unwrap().is_empty());
        assert!(self.host.stop_all().await.is_empty());
        let snapshot = self.host.snapshot(PLUGIN).unwrap();
        assert!(
            snapshot
                .logs
                .iter()
                .all(|log| !matches!(log.level.as_str(), "warning" | "error")),
            "{:?}",
            snapshot.logs,
        );
        let schema = serde_json::from_str(include_str!(
            "../../../schemas/plugin-protocol-v3.schema.json"
        ))
        .unwrap();
        let validator = jsonschema::draft202012::new(&schema).unwrap();
        let frames = self.wire_frames();
        for frame in &frames {
            serde_json::from_value::<RpcFrame>(frame.clone()).unwrap();
            validator
                .validate(frame)
                .unwrap_or_else(|err| panic!("NDJSON 帧不符合 v3 Schema：{err}\n{frame}"));
            let node = match frame["method"].as_str() {
                Some("ui.render") => Some(&frame["params"]["root"]),
                Some("ui.render_patch") => Some(&frame["params"]["node"]),
                _ => None,
            };
            if let Some(node) = node {
                serde_json::from_value::<UiNode>(node.clone())
                    .unwrap_or_else(|err| panic!("宿主无法解析 UI 节点：{err}\n{node}"));
                if frame["method"] == "ui.render" && frame["params"]["slot"] == "right_panel" {
                    assert_eq!(node["grow"], true);
                    let children = node["children"].as_array().unwrap();
                    let close = action(&children[0], "close_right_panel").unwrap();
                    assert_eq!(close["icon_only"], true);
                    assert_eq!(children[1]["kind"], "scroll");
                    assert_eq!(children[1]["grow"], true);
                    assert!(
                        keyed(node, "view-mode").is_none()
                            && action(node, "expand_surface").is_none()
                    );
                }
                assert!(
                    find_node(node, &|button| {
                        button["kind"] == "button"
                            && button["icon"].is_string()
                            && button["icon_only"] == true
                            && (button["label"].as_str().is_none_or(str::is_empty)
                                || button["tooltip"] != button["label"])
                    })
                    .is_none(),
                    "图标按钮应提供可读的标签和提示：{node}",
                );
                for obsolete in [
                    "惰性待命",
                    "实际文件权限仍由执行器设置决定",
                    "每个槽位有独立会话",
                    "暂无上下文用量",
                    "云端 Bot · MCP",
                    "允许并发多开",
                    "滚动摘要",
                ] {
                    assert!(
                        find_node(node, &|item| ["label", "value"].iter().any(|field| {
                            item[*field]
                                .as_str()
                                .is_some_and(|text| text.contains(obsolete))
                        }))
                        .is_none(),
                        "仍有待清理文案 {obsolete}",
                    );
                }
            }
            assert!(
                frame["event"] != "app.toast"
                    || !matches!(frame["params"]["tone"].as_str(), Some("warning" | "error"))
                    || frame["params"]["message"]
                        .as_str()
                        .is_some_and(|message| message.ends_with("群聊尚未指定 Lead，请手动处理。")),
                "群聊操作返回告警：{frame}"
            );
        }
        assert_eq!(
            frames
                .iter()
                .filter(|frame| frame["method"] == "ui.show_dialog")
                .count(),
            dialog_count,
            "宿主对话框数量不符"
        );
        for slot in ["left_sidebar", "main_view"] {
            let initial = frames
                .iter()
                .find(|frame| frame["method"] == "ui.render" && frame["params"]["slot"] == slot)
                .unwrap();
            assert!(
                find_node(&initial["params"]["root"], &|node| node["action_id"]
                    == "new_group")
                .is_some()
            );
        }
        let initial_header = frames
            .iter()
            .find(|frame| {
                frame["method"] == "ui.render" && frame["params"]["slot"] == "main_header"
            })
            .unwrap();
        assert!(has_text(&initial_header["params"]["root"], "智能体群聊"));
        let tools = frames
            .iter()
            .find(|frame| {
                frame["method"] == "ui.render" && frame["params"]["slot"] == "header_tools"
            })
            .unwrap();
        assert!(action(&tools["params"]["root"], "view_options").is_some());
        assert!(action(&initial_header["params"]["root"], "view_options").is_none());
    }
}

fn find_node<'a>(root: &'a Value, predicate: &impl Fn(&Value) -> bool) -> Option<&'a Value> {
    if predicate(root) {
        return Some(root);
    }
    [
        "children",
        "leading_actions",
        "trailing_actions",
        "extra_actions",
        "controls",
        "actions",
        "tags",
        "header",
        "items",
        "footer",
    ]
    .into_iter()
    .filter_map(|slot| root[slot].as_array())
    .flatten()
    .chain(root.get("footer").filter(|node| node.is_object()))
    .chain(root.get("empty_state").filter(|node| node.is_object()))
    .find_map(|child| find_node(child, predicate))
}

fn action<'a>(root: &'a Value, id: &str) -> Option<&'a Value> {
    let enabled = |node: &Value| node["action_id"] == id && node["disabled"] != true;
    let control = find_node(root, &|node| {
        matches!(node["kind"].as_str(), Some("button" | "box"))
            && node["disabled"] != true
            && (node["action_id"] == id
                || node["menu_items"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(enabled)))
    })?;
    match control["menu_items"].as_array() {
        Some(items) if !items.is_empty() => items.iter().find(|item| enabled(item)),
        _ => Some(control),
    }
}

fn keyed<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    find_node(root, &|node| node["key"] == key)
}

fn collect_message_cards<'a>(root: &'a Value, out: &mut Vec<&'a Value>) {
    if root["kind"] == "chat_message"
        && root["key"]
            .as_str()
            .is_some_and(|key| key.starts_with("msg-"))
    {
        out.push(root);
        return;
    }
    for slot in [
        "children",
        "leading_actions",
        "trailing_actions",
        "extra_actions",
        "controls",
        "actions",
        "tags",
        "header",
        "items",
        "footer",
    ] {
        if let Some(children) = root[slot].as_array() {
            for child in children {
                collect_message_cards(child, out);
            }
        }
    }
    for slot in ["footer", "empty_state"] {
        if let Some(child) = root.get(slot).filter(|node| node.is_object()) {
            collect_message_cards(child, out);
        }
    }
}

fn message_cards(root: &Value) -> Vec<&Value> {
    let mut cards = Vec::new();
    collect_message_cards(root, &mut cards);
    cards
}

fn card_has_badge(card: &Value, label: &str) -> bool {
    card["sender"]["badges"]
        .as_array()
        .is_some_and(|badges| badges.iter().any(|badge| badge["label"] == label))
}

fn topic_running(header: &Value) -> bool {
    keyed(header, "member-overview").is_some_and(|overview| {
        find_node(overview, &|node| {
            node["kind"] == "dot" && node["pulse"] == true
        })
        .is_some()
    })
}

fn composer_queue(view: &Value) -> &[Value] {
    keyed(view, "composer_input")
        .and_then(|composer| composer["queue"]["items"].as_array())
        .map_or(&[], Vec::as_slice)
}

fn block<'a>(node: &'a Value, kind: &str) -> &'a Value {
    node["blocks"]
        .as_array()
        .and_then(|blocks| blocks.iter().find(|b| b["kind"] == kind))
        .unwrap_or(&Value::Null)
}

fn has_text(root: &Value, text: &str) -> bool {
    find_node(root, &|node| {
        node["value"] == text
            || block(node, "text")["text"] == text
            || (node["collapsed"] != true && block(node, "markdown")["text"] == text)
            || block(node, "status")["detail"] == text
            || node["sender"]["name"] == text
            || node["directions"]
                .as_array()
                .is_some_and(|directions| directions.iter().any(|direction| direction == text))
    })
    .is_some()
}

#[tokio::test]
async fn pending_decision_cards_render_and_dismiss_through_the_host() {
    let group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    let created = group
        .tool(
            ToolTarget::Runners,
            "request_user_decision",
            json!({
                "group_id": group_id, "title": "上线范围", "summary": "选择发布方案",
                "options": [{"id":"a","label":"灰度","recommended":true}]
            }),
        )
        .await;
    let key = format!("decision-{}", created["decision_id"].as_str().unwrap());
    let view = group.wait_main(|view| keyed(view, &key).is_some()).await;
    assert!(action(&view, "confirm_decision").is_none());
    group.click("preview_decision").await;
    group
        .wait_main(|view| action(view, "confirm_decision").is_some())
        .await;
    group.click("dismiss_decision").await;
    group.wait_main(|view| keyed(view, &key).is_none()).await;
    let pending = group
        .tool(
            ToolTarget::Bots,
            "list_pending_decisions",
            json!({"group_id":group_id}),
        )
        .await;
    assert_eq!(pending["decisions"], json!([]));
    group.finish().await;
}

#[tokio::test]
async fn empty_main_header_can_toggle_view_options() {
    let group = AgentGroup::start().await;
    let header = group
        .wait_view(MainHeader, |header| has_text(header, "智能体群聊"))
        .await;
    assert!(keyed(&header, "topic-tabs").is_none());
    assert!(action(&header, "view_options").is_none());
    let tools = group
        .wait_view(HeaderTools, |view| action(view, "view_options").is_some())
        .await;
    assert!(find_node(&tools, &|n| {
        n["kind"] == "button" && n["action_id"] == "view_options"
    })
    .is_none());
    let overview = keyed(&tools, "member-overview").unwrap();
    assert_eq!(overview["action_id"], "view_options");
    assert_eq!(overview["popover_trigger"], true);
    assert_eq!(overview["right_panel_trigger"], true);
    assert!(has_text(overview, "0 成员"));
    group.click_from("view_options", HeaderTools, None).await;
    let filters = group
        .wait_view(Popover, |view| keyed(view, "group-view-options").is_some())
        .await;
    assert_eq!(filters["kind"], "column");
    assert!(has_text(&filters, "先在左侧选择一个群聊"));
    assert!(action(&filters, "close_roster").is_some());
    assert_eq!(
        json!(group.host.snapshot(PLUGIN).unwrap().view_context),
        json!({"view":"plugin:agent-group","workspace_id":null,"session_id":null,"runner_ids":[]})
    );
    group
        .wait_view(HeaderTools, |header| {
            keyed(header, "member-overview")
                .is_some_and(|capsule| capsule["node_style"]["bg"] == "$tint.selected")
        })
        .await;
    group.click_from("view_options", HeaderTools, None).await;
    group
        .wait_view(HeaderTools, |header| {
            keyed(header, "member-overview")
                .is_some_and(|capsule| capsule["node_style"]["bg"] == "$tint.soft")
        })
        .await;
    group
        .host
        .set_slot_visible(PLUGIN, RightPanel, true)
        .unwrap();
    group
        .host
        .surface_changed(PLUGIN, "view_options", SurfaceMode::Panel, true);
    group
        .wait_view(RightPanel, |view| has_text(view, "先在左侧选择一个群聊"))
        .await;
    group.finish_with_dialogs(0).await;
}

#[tokio::test]
async fn roster_and_canvas_share_selection_and_keep_composers_and_workspace_tabs_separate() {
    let mut group = AgentGroup::start().await;
    let gid = group.create_group().await;
    let state = group.group_state(&gid).await;
    let mid = state["members"][0]["id"].as_str().unwrap();
    let key = format!("select-member-{mid}");
    group.set_surface(SurfaceMode::Panel, true).await;
    let panel = group
        .wait_view(RightPanel, |v| keyed(v, &key).is_some())
        .await;
    group
        .click_node(keyed(&panel, &key).unwrap(), RightPanel, None)
        .await;
    group
        .wait_view(RightPanel, |v| action(v, "mention_member").is_some())
        .await;
    group.click_from("mention_member", RightPanel, None).await;
    let main = group
        .wait_main(|v| keyed(v, "composer_input").is_some_and(|c| c["value"] == "@成员 A "))
        .await;
    let original = keyed(&main, "composer_input").unwrap();
    group.set_surface(SurfaceMode::Card, true).await;
    let roster = group.wait_view(Popover, |v| keyed(v, &key).is_some()).await;
    assert!(keyed(&roster, "member-roster").is_some());
    assert!(keyed(&roster, "collaboration-canvas").is_none());
    group
        .click_node(keyed(&roster, &key).unwrap(), Popover, None)
        .await;
    group
        .expect_member_surfaces(&[
            (SurfaceMode::Tab, true),
            (SurfaceMode::Panel, true),
            (SurfaceMode::Card, true),
            (SurfaceMode::Panel, true),
        ])
        .await;
    group
        .wait_view(RightPanel, |v| keyed(v, "canvas-detail").is_some())
        .await;
    let main = group
        .wait_main(|v| keyed(v, "composer_input").is_some())
        .await;
    assert!(keyed(&main, "filter-banner").is_none());
    assert!(keyed(&main, "show-collaborative-replies").is_none());
    group.set_surface(SurfaceMode::Tab, true).await;
    let full = group
        .wait_view(CommandTab, |v| keyed(v, "canvas-detail").is_some())
        .await;
    assert!(keyed(&full, "canvas-full").is_some());
    assert!(keyed(&full, "collaboration-canvas").is_some());
    assert_eq!(
        keyed(&full, "canvas_input").unwrap()["input_key"],
        "canvas_input"
    );
    assert_eq!(
        keyed(&full, "canvas-send").unwrap()["include_input_keys"],
        json!(["canvas_input"])
    );
    group.click_from("mention_member", CommandTab, None).await;
    let full = group
        .wait_view(CommandTab, |v| {
            keyed(v, "canvas_input").is_some_and(|c| c["value"] == "@成员 A ")
        })
        .await;
    group
        .click_node(
            keyed(&full, "canvas-send").unwrap(),
            CommandTab,
            Some(json!({"canvas_input":"@成员 A 快捷发送"})),
        )
        .await;
    let turn = group.next_turn("成员 A").await;
    assert!(turn.request.prompt.contains("快捷发送"));
    turn.delta("画布回复");
    turn.complete();
    let rendered = group.wait_main(|v| has_text(v, "画布回复")).await;
    let draft = keyed(&rendered, "composer_input").unwrap();
    assert_eq!(draft["revision"], original["revision"]);
    assert_eq!(draft["value"], original["value"]);
    group
        .wait_view(CommandTab, |v| {
            keyed(v, "canvas_input").is_some_and(|c| c["value"] == "")
                && keyed(v, "workspace-tabs").is_some()
        })
        .await;
    group.select_in(CommandTab, "switch_tab", "history").await;
    group
        .wait_view(CommandTab, |v| {
            keyed(v, "history").is_some() && keyed(v, "canvas_input").is_none()
        })
        .await;
    group.select_in(CommandTab, "switch_tab", "canvas").await;
    group
        .wait_view(CommandTab, |v| keyed(v, "canvas_input").is_some())
        .await;
    group
        .click_from("open_member_templates", LeftSidebar, None)
        .await;
    group
        .wait_view(CommandTab, |v| {
            keyed(v, "templates").is_some() && action(v, "add_member_template").is_some()
        })
        .await;
    group.select_in(CommandTab, "switch_tab", "canvas").await;
    group
        .wait_view(CommandTab, |v| {
            keyed(v, "canvas_input").is_some() && action(v, "return_to_panel").is_some()
        })
        .await;
    group.click_from("return_to_panel", CommandTab, None).await;
    group
        .wait_view(RightPanel, |v| keyed(v, "canvas-detail").is_some())
        .await;
    assert!(!group
        .wire_frames()
        .iter()
        .any(|f| f["method"] == "ui.set_modal"));
    group.finish().await;
}

#[tokio::test]
async fn blank_group_routes_incremental_mentions_until_manually_stopped() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;

    let view = group.wait_main(|view| action(view, "send").is_some()).await;
    assert!(keyed(&view, "group-header").is_none());
    assert!(keyed(&view, "topic-tab-bar").is_none());
    assert!(keyed(&view, "topic-tabs").is_none());
    let header = group
        .wait_view(MainHeader, |header| keyed(header, "topic-tabs").is_some())
        .await;
    let tools = group
        .wait_view(HeaderTools, |header| {
            keyed(header, "member-overview").is_some()
        })
        .await;
    assert_eq!(header["key"], "group-header");
    assert!(keyed(&header, "group-title").is_none());
    assert!(!has_text(&header, GROUP));
    assert_eq!(header["children"].as_array().unwrap().len(), 1);
    let strip = &header["children"][0];
    assert_eq!(strip["key"], "topic-tabs");
    assert_eq!(strip["kind"], "tab_strip");
    assert_eq!(tools["kind"], "row");
    assert_eq!(strip["reorder_action_id"], "reorder_topics");
    assert_eq!(strip["items"][0]["id"], strip["active_id"]);
    assert_eq!(strip["items"][0]["label"], "新话题");
    assert_eq!(strip["items"][0]["closable"], false);
    let actions = tools["children"].as_array().unwrap();
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0]["kind"], "context_actions");
    assert_eq!(actions[1]["key"], "member-overview");
    assert_eq!(strip["rename_action_id"], "rename_topic");
    assert!(action(&header, "open_history").is_none());
    assert!(find_node(&tools, &|n| {
        n["kind"] == "button" && n["action_id"] == "view_options"
    })
    .is_none());
    assert!(keyed(&view, "chat-filter-bar").is_none());
    assert!(action(&view, "filter_member").is_none());
    assert_eq!(header["direction"], "row");
    assert!(header.get("height").is_none());
    assert_eq!(header["padding_x"], "md");
    assert_eq!(header["padding_y"], "none");
    assert_eq!(header["wrap"], false);
    assert!(action(&tools, "members").is_none());
    let overview = keyed(&tools, "member-overview").unwrap();
    assert_eq!(overview["action_id"], "view_options");
    assert_eq!(overview["right_panel_trigger"], true);
    assert_eq!(overview["popover_trigger"], true);
    assert_eq!(overview["padding_x"], "sm");
    assert_eq!(overview["padding_y"], "xs");
    let avatars = &overview["children"][0];
    assert_eq!(avatars["gap"], "none");
    for (index, avatar) in avatars["children"].as_array().unwrap().iter().enumerate() {
        assert_eq!(avatar["kind"], "avatar");
        assert_eq!(avatar["overlap"] == true, index > 0);
        assert!(avatar["tone"].is_string());
        assert_eq!(avatar["shape"], "squircle");
        assert_eq!(avatar["size"], 18);
        assert_eq!(avatar["variant"], "face");
        assert!(avatar["seed"].is_string());
    }
    let timeline = keyed(&view, "chat_scroll").unwrap();
    assert_eq!(timeline["kind"], "chat_timeline");
    let topic = group.group_state(&group_id).await["group"]["topic_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(timeline["anchor_key"], format!("group:{group_id}:{topic}"));
    assert!(timeline.get("max_width").is_none());
    let panel = group.open_settings().await;
    let settings = keyed(&panel, "panel-group-settings").unwrap();
    assert!(keyed(settings, "gs_desc").is_none());
    let editor = keyed(settings, "avatar-editor").unwrap();
    let cover = find_node(editor, &|n| n["kind"] == "avatar").unwrap();
    assert_eq!(cover["size"], 64);
    assert_eq!(cover["shape"], "squircle");
    assert_eq!(cover["variant"], "bauhaus");
    assert_eq!(cover["seed"], format!("group:{GROUP}"));
    assert!(action(editor, "avatar_pick").is_some());
    assert_eq!(keyed(settings, "gs_name").unwrap()["value"], GROUP);
    assert_eq!(
        keyed(settings, "gs_workspace").unwrap()["selected"],
        group.workspace_id
    );
    assert!(has_text(settings, "当前话题摘要"));
    for (id, label) in [
        ("save_group_settings", "保存群聊设置"),
        ("archive_group", "归档此群聊"),
    ] {
        let button = action(settings, id).unwrap();
        assert_eq!(button["label"], label);
        assert_eq!(button["icon_only"], false);
    }
    let renamed = "发布联调";
    group
        .click_from(
            "save_group_settings",
            CommandTab,
            Some(json!({"gs_name": renamed, "gs_context_warn_percent": "80", "gs_watchdog_idle_seconds": "90", "gs_watchdog_tool_seconds": "300"})),
        )
        .await;
    group
        .wait_view(CommandTab, |panel| {
            keyed(panel, "gs_name").is_some_and(|field| field["value"] == renamed)
        })
        .await;
    let saved = group.group_state(&group_id).await;
    assert_eq!(saved["group"]["name"], renamed);
    assert_eq!(
        keyed(settings, "gs_follow_up_mode").unwrap()["selected"],
        "steer"
    );
    let updated = group
        .wait_view(CommandTab, |view| {
            keyed(view, "gs_context_warn_percent").is_some_and(|node| node["value"] == "80")
        })
        .await;
    assert_eq!(
        keyed(&updated, "gs_watchdog_idle_seconds").unwrap()["value"],
        "90"
    );
    assert_eq!(
        keyed(&updated, "gs_watchdog_tool_seconds").unwrap()["value"],
        "300"
    );
    assert_eq!(saved["group"]["description"], "");

    let composer = keyed(&view, "composer_input").unwrap();
    assert_eq!(composer["kind"], "chat_composer");
    assert_eq!(composer["surface"], "tinted");
    assert_eq!(composer["submit_on_enter"], true);
    let revision = composer["revision"].as_u64().unwrap();

    let old_context = format!("仅同步旧背景{}", "旧".repeat(450));
    group.send(&old_context).await;
    let view = group.wait_main(|view| has_text(view, &old_context)).await;
    let composer = keyed(&view, "composer_input").unwrap();
    assert_eq!(composer["revision"], revision + 1);
    assert_eq!(composer["value"], "");
    group.no_turn().await;
    assert!(group.runtime.list_sessions().unwrap().is_empty());

    group.send("@成员 A 准备发布说明").await;
    let a = group.next_turn("成员 A").await;
    let a_session = a.request.session_id.clone();
    assert!(a.request.prompt.contains(renamed));
    assert!(!a.request.prompt.contains("群简介"));
    assert!(a.request.prompt.contains("处理 成员 A 的分工"));
    assert!(
        !a.request.prompt.contains(&old_context),
        "定向消息不应自动回灌早先无关旧背景"
    );
    assert_eq!(
        group
            .runtime
            .get_session(&a_session)
            .unwrap()
            .unwrap()
            .title,
        "准备发布说明"
    );
    assert_eq!(group.runtime.list_sessions().unwrap().len(), 1);
    let mut changes = group.host.subscribe();
    timeout(WAIT, async {
        loop {
            let snapshot = group.host.snapshot(PLUGIN).unwrap();
            if let Some(tag) = snapshot.session_tags.get(&a_session) {
                assert!(tag.label.starts_with(&format!("{renamed} · ")));
                assert!(tag.label.ends_with(" · 成员 A"));
                assert_eq!(tag.tooltip, Some(format!("群聊：{}", tag.label)));
                assert_eq!(tag.icon.as_deref(), Some("messages-square"));
                assert_eq!(tag.action_id.as_deref(), Some("open_group"));
                assert_eq!(
                    tag.payload,
                    Some(json!({"group_id": group_id, "topic_id": topic}))
                );
                assert_eq!(snapshot.session_tags.len(), 1);
                break;
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("A 的惰性会话未获得群聊标签");
    group.no_turn().await;
    a.delta("给用户看的选型对比表。\n\n---\n\n@成员 B 首次交接发布说明");
    a.complete();

    let b = group.next_turn("成员 B").await;
    let b_session = b.request.session_id.clone();
    assert_eq!(
        b.request.prompt.matches("@成员 B 首次交接发布说明").count(),
        1
    );
    assert!(!b.request.prompt.contains("给用户看的选型对比表"));
    assert!(!b.request.prompt.contains(&old_context));
    b.delta("@成员 A 请复核变更");
    b.complete();

    let a = group.next_turn("成员 A").await;
    assert_eq!(a.request.session_id, a_session);
    assert!(a.request.prompt.contains("@成员 A 请复核变更"));
    a.delta("@成员 B 二次交接仅含新增变更");
    a.complete();
    let b = group.next_turn("成员 B").await;
    assert_eq!(b.request.session_id, b_session);
    assert_eq!(
        b.request
            .prompt
            .matches("@成员 B 二次交接仅含新增变更")
            .count(),
        1
    );
    for old in [old_context.as_str(), "准备发布说明", "首次交接发布说明"] {
        assert!(!b.request.prompt.contains(old), "B 收到重复群消息：{old}");
    }
    b.delta("@成员 A 复核新增变更");
    b.complete();

    let a = group.next_turn("成员 A").await;
    assert_eq!(a.request.session_id, a_session);
    assert!(a.request.prompt.contains("@成员 A 复核新增变更"));
    a.delta("@成员 B 确认最终版本");
    a.complete();
    let b = group.next_turn("成员 B").await;
    assert_eq!(b.request.prompt, "[成员 A] @成员 B 确认最终版本");
    group
        .wait_main(|view| has_text(view, "@成员 B 确认最终版本"))
        .await;
    group
        .tool(
            ToolTarget::Bots,
            "stop_group_relay",
            json!({"group_id": group_id, "topic_id": topic}),
        )
        .await;
    group
        .wait_view(HeaderTools, |view| !topic_running(view))
        .await;
    let stopped = group.group_state(&group_id).await;
    assert_eq!(stopped["relay_runs"], json!([]));
    group.no_turn().await;
    group.finish().await;
}

#[tokio::test]
async fn parallel_replies_return_to_lead_across_multiple_waves_without_warning_cards() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    group.click_from("edit_member", CommandTab, None).await;
    group
        .wait_view(CommandTab, |view| keyed(view, "mf_is_lead").is_some())
        .await;
    group
        .host
        .dispatch_action_from(
            PLUGIN,
            "mf_is_lead",
            json!({"checked": true}),
            "slot",
            Some(CommandTab),
        )
        .await
        .unwrap();
    group
        .click_from(
            "save_member",
            CommandTab,
            Some(json!({"mf_display_name": "成员 A", "mf_role_prompt": "协调发布"})),
        )
        .await;
    group
        .wait_view(CommandTab, |view| {
            keyed(view, "panel-member-form").is_none()
        })
        .await;

    group.click_from("add_member", CommandTab, None).await;
    group.pick_model(ALT_RUNNER, "alt-model", "low", None).await;
    group
        .click_from(
            "save_member",
            CommandTab,
            Some(json!({"mf_display_name": "成员 C", "mf_role_prompt": "核对变更"})),
        )
        .await;
    group
        .wait_view(CommandTab, |view| {
            has_text(view, "成员 C") && keyed(view, "panel-member-form").is_none()
        })
        .await;

    group.send("请分轮核对发布").await;
    let mut lead = group.next_turn("成员 A").await;
    let lead_session = lead.request.session_id.clone();
    let mut previous_replies = Vec::new();
    for (wave, (dispatch, left_reply, right_reply)) in [
        (
            "@成员 B 核对构建\n@成员 C 核对文档",
            "构建结果完整",
            "文档结果完整",
        ),
        (
            "@成员 B 核对权限\n@成员 C 核对配置",
            "权限已复核",
            "配置已复核",
        ),
        (
            "@成员 B 核对测试\n@成员 C 核对版本",
            "测试均通过",
            "版本已确认",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        lead.delta(dispatch);
        lead.complete();
        let first = group.next_turn("成员 B").await;
        let second = group.next_turn("成员 C").await;
        assert_ne!(first.request.session_id, second.request.session_id);
        let (left, right) = if first.request.prompt.contains("[成员 A] @成员 B") {
            (first, second)
        } else {
            (second, first)
        };
        assert!(left.request.prompt.contains("[成员 A] @成员 B"));
        assert!(right.request.prompt.contains("[成员 A] @成员 C"));
        right.delta(right_reply);
        right.complete();
        group.wait_main(|view| has_text(view, right_reply)).await;
        group.no_turn().await;
        left.delta(left_reply);
        left.complete();

        lead = group.next_turn("成员 A").await;
        assert_eq!(lead.request.session_id, lead_session);
        assert!(lead.request.prompt.contains("[接力汇回]"));
        for (name, reply) in [("成员 B", left_reply), ("成员 C", right_reply)] {
            assert_eq!(
                lead.request
                    .prompt
                    .matches(&format!("[{name}] {reply}"))
                    .count(),
                1
            );
        }
        for reply in &previous_replies {
            assert!(!lead.request.prompt.contains(reply));
        }
        previous_replies.extend([left_reply, right_reply]);
        let state = group.group_state(&group_id).await;
        let run = &state["relay_runs"][0];
        assert_eq!(run["auto_returns"], json!(wave + 1));
        assert_eq!(run["watchdog_wakeups"], 0);
    }

    lead.delta("三轮核对全部结束");
    lead.complete();
    let all = group
        .wait_main_stopped(|view| has_text(view, "三轮核对全部结束"))
        .await;
    assert!(!has_text(&all, "群聊看门狗"));
    let filters = group.open_filters().await;
    assert!(keyed(&filters, "view-mode").is_none());
    let lead = group.group_state(&group_id).await["group"]["lead_member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    group
        .click_node(
            keyed(&filters, &format!("select-member-{lead}")).unwrap(),
            RightPanel,
            None,
        )
        .await;
    let filters = group
        .wait_view(RightPanel, |view| {
            keyed(view, &format!("canvas-ring-{lead}")).is_some()
                && keyed(view, "member-speeches").is_some()
        })
        .await;
    let reset = keyed(&filters, "canvas-background").unwrap();
    assert_eq!(reset["action_id"], "clear_selection");
    let speech = find_node(&filters, &|node| node["action_id"] == "jump_to_message").unwrap();
    let jumped_msg = format!("msg-{}", speech["payload"]["msg_id"]);
    group.click_node(speech, RightPanel, None).await;
    group
        .wait_main(|view| {
            keyed(view, "chat_scroll").is_some_and(|timeline| {
                timeline["scroll_to_item"] == jumped_msg
                    && timeline["scroll_to_revision"].as_u64().is_some_and(|r| r > 0)
            }) && keyed(view, &jumped_msg).is_some_and(|card| card["highlighted"] == true)
                && keyed(view, "show-collaborative-replies").is_none()
        })
        .await;
    group.click_node(reset, RightPanel, None).await;
    group
        .wait_view(RightPanel, |view| {
            keyed(view, &format!("canvas-ring-{lead}")).is_none()
        })
        .await;
    let main = group
        .wait_main(|view| has_text(view, "三轮核对全部结束"))
        .await;
    assert!(!has_text(&main, "群聊看门狗"));
    assert_eq!(group.group_state(&group_id).await["relay_runs"], json!([]));
    group.no_turn().await;
    group.finish().await;
}

#[tokio::test]
async fn round_robin_streams_with_keyed_patches_and_waits_for_approval() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    group.send("@all 评审发布说明").await;
    let a = group.next_turn("成员 A").await;
    let a_session = a.request.session_id.clone();
    group.wait_view(HeaderTools, topic_running).await;
    group.no_turn().await;

    let matches_turn = |node: &Value| node["source_turn"]["request_id"] == a.request.request_id;
    let pending = group
        .wait_main(|view| find_node(view, &matches_turn).is_some())
        .await;
    let empty = find_node(&pending, &matches_turn).unwrap();
    assert!(block(empty, "markdown").is_null() && block(empty, "status")["thinking"] == true);

    a.delta("已读发布");
    group.wait_main(|view| has_text(view, "已读发布")).await;
    a.delta("说明");
    group.wait_main(|view| has_text(view, "已读发布说明")).await;
    let frames = group.wire_frames();
    let patch_key = |content| {
        let patch = frames
            .iter()
            .find(|frame| {
                frame["method"] == "ui.render_patch"
                    && frame["params"]["slot"] == "main_view"
                    && has_text(&frame["params"]["node"], content)
            })
            .expect("流式正文必须使用 ui.render_patch");
        assert_eq!(patch["params"]["node"]["key"], patch["params"]["key"]);
        patch["params"]["key"].as_str().unwrap()
    };
    let patch = frames
        .iter()
        .find(|frame| {
            frame["method"] == "ui.render_patch"
                && block(&frame["params"]["node"], "markdown")["text"] == "已读发布说明"
        })
        .unwrap();
    let message = &patch["params"]["node"];
    assert_eq!(message["kind"], "chat_message");
    assert_eq!(
        message["source_turn"],
        json!({"session_id":a.request.session_id, "request_id":a.request.request_id})
    );
    assert!(message.get("process_groups").is_none());
    assert!(message.get("changed_files").is_none());
    assert_eq!(patch_key("已读发布"), patch_key("已读发布说明"));

    let (reply, decision) = oneshot::channel();
    a.steps.send(RunnerStep::Approve(reply)).unwrap();
    let approval = group
        .wait_main(|view| find_node(view, &|node| node["kind"] == "approval").is_some())
        .await;
    let composer = approval["children"].as_array().unwrap().last().unwrap();
    assert_eq!(composer["kind"], "chat_composer");
    assert_eq!(composer["surface"], "tinted");
    assert!(composer["queue"]["items"].is_array());
    let card = &composer["controls"][0];
    assert_eq!(card["title"], "确认写入发布说明");
    assert_eq!(card["options"][0]["label"], "允许一次");
    let pending = group
        .runtime
        .pending_approval(&a.request.session_id)
        .unwrap();
    assert_eq!(pending.approval_id, "write-review");
    let paused = group.group_state(&group_id).await;
    assert_eq!(paused["relay_runs"][0]["status"], "paused_by_control");
    assert_eq!(
        paused["relay_runs"][0]["pending_queue"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    group.no_turn().await;

    group.click_node(&card["options"][0], MainView, None).await;
    assert_eq!(
        timeout(WAIT, decision).await.unwrap().unwrap(),
        ApprovalDecision::Selected("allow".into())
    );
    group
        .wait_main(|view| find_node(view, &|node| node["kind"] == "approval").is_none())
        .await;
    assert!(group.runtime.pending_approval(&a_session).is_none());
    let resumed = group.group_state(&group_id).await;
    assert_eq!(resumed["relay_runs"][0]["status"], "active");
    group.no_turn().await;
    a.complete();
    let b = group.next_turn("成员 B").await;
    let b_session = b.request.session_id.clone();
    assert!(b.request.prompt.contains("已读发布说明"));
    b.delta("评审结束");
    b.complete();
    group
        .wait_main_stopped(|view| has_text(view, "评审结束"))
        .await;

    group.send("@all 请汇报本轮进展").await;
    let a = group.next_turn("成员 A").await;
    assert_eq!(a.request.session_id, a_session);
    assert!(a.request.prompt.contains("[你] @all 请汇报本轮进展"));
    group.no_turn().await;
    a.delta("A 的本轮发言");
    a.complete();
    let b = group.next_turn("成员 B").await;
    assert_eq!(b.request.session_id, b_session);
    assert!(b.request.prompt.contains("A 的本轮发言"));
    b.delta("依次发言结束");
    b.complete();
    group
        .wait_main_stopped(|view| has_text(view, "依次发言结束"))
        .await;
    group.finish().await;
}

#[tokio::test]
async fn planner_and_broadcast_clamp_thinking_levels_to_member_maximum() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    group.send("@成员 B 为发布说明分派审核").await;
    let planner = group.next_turn("成员 B").await;
    assert!(planner
        .request
        .prompt
        .contains("**@成员 A**（思考档位：`high`，最大：`high`）"));
    assert!(planner.request.prompt.contains("用 `@显示名[档位]`"));
    planner.delta("@成员 A【 XHIGH 】 审核发布说明");
    planner.complete();

    let executor = group.next_turn_with_level("成员 A", "high").await;
    let executor_session_id = executor.request.session_id.clone();
    let session = group
        .runtime
        .get_session(&executor_session_id)
        .unwrap()
        .unwrap();
    assert_eq!(session.title, "审核发布说明");
    assert_eq!(session.thinking_level.as_deref(), Some("high"));
    assert_eq!(session.service_tier.as_deref(), Some("default"));
    assert_eq!(executor.request.service_tier.as_deref(), Some("default"));
    executor.delta("深度审核完成");
    executor.complete();
    group
        .wait_main_stopped(|view| has_text(view, "深度审核完成"))
        .await;

    let history = group
        .tool(
            ToolTarget::Bots,
            "read_group_messages",
            json!({"group_id": group_id}),
        )
        .await;
    let reply = history["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["content"] == "深度审核完成")
        .unwrap();
    assert_eq!(reply["thinking_level"], "high");
    let reply_key = format!("msg-{}", reply["id"]);
    group
        .wait_main(|view| {
            keyed(view, &reply_key).is_some_and(|card| {
                card["sender"]["subtitle"]
                    .as_str()
                    .is_some_and(|subtitle| subtitle.split(" · ").any(|item| item == "high"))
            })
        })
        .await;
    group
        .wait_view(CommandTab, |view| {
            has_text(view, "合成执行器 · test-model · 最大 high")
        })
        .await;

    group.send("@all[XhIgH] 依次复核").await;
    let executor = group.next_turn_with_level("成员 A", "high").await;
    assert_eq!(executor.request.session_id, executor_session_id);
    let round_robin = group.group_state(&group_id).await;
    let pending = &round_robin["relay_runs"][0]["pending_queue"];
    assert_eq!(pending[0]["member_id"], round_robin["members"][1]["id"]);
    assert_eq!(pending[0].get("thinking_level"), Some(&json!("low")));
    executor.delta("已复核");
    executor.complete();
    let planner = group.next_turn("成员 B").await;
    planner.delta("以默认档位复核完毕");
    planner.complete();
    group
        .wait_main_stopped(|view| has_text(view, "以默认档位复核完毕"))
        .await;

    group.send("@成员 A 检查默认档位").await;
    let executor = group.next_turn("成员 A").await;
    assert_eq!(executor.request.session_id, executor_session_id);
    assert_eq!(
        group
            .runtime
            .get_session(&executor_session_id)
            .unwrap()
            .unwrap()
            .thinking_level
            .as_deref(),
        Some("high")
    );
    assert!(!executor.request.prompt.contains("直接回复群聊"));
    executor.delta("以原默认档位完成");
    executor.complete();
    group
        .wait_main_stopped(|view| has_text(view, "以原默认档位完成"))
        .await;

    group.click_from("edit_member", CommandTab, None).await;
    group
        .pick_model(RUNNER, "test-model", "xhigh", Some("priority"))
        .await;
    group
        .click_from(
            "save_member",
            CommandTab,
            Some(json!({
                "mf_display_name": "成员 A",
                "mf_role_prompt": "处理 成员 A 的分工",
            })),
        )
        .await;
    group
        .wait_view(CommandTab, |view| {
            has_text(view, "合成执行器 · test-model · 最大 xhigh")
                && find_node(view, &|node| {
                    node["kind"] == "badge" && node["label"] == "Fast"
                })
                .is_some()
        })
        .await;
    let members = group.group_state(&group_id).await;
    assert_eq!(members["members"][0]["session_id"], executor_session_id);
    assert_eq!(members["members"][0]["service_tier"], "priority");
    let session = group
        .runtime
        .get_session(&executor_session_id)
        .unwrap()
        .unwrap();
    assert_eq!(session.thinking_level.as_deref(), Some("xhigh"));
    assert_eq!(session.service_tier.as_deref(), Some("priority"));
    assert_eq!(group.runtime.list_sessions().unwrap().len(), 2);

    group.send("@成员 A 核对名册").await;
    let executor = group.next_turn_with_level("成员 A", "xhigh").await;
    assert_eq!(executor.request.session_id, executor_session_id);
    assert_eq!(executor.request.service_tier.as_deref(), Some("priority"));
    assert!(executor
        .request
        .prompt
        .contains("**@成员 A**（思考档位：`high/xhigh`，最大：`xhigh`）"));
    executor.delta("名册已更新");
    executor.complete();
    group
        .wait_main_stopped(|view| has_text(view, "名册已更新"))
        .await;
    group.finish().await;
}

#[tokio::test]
async fn direct_follow_up_inherits_the_latest_delegation_for_the_same_session() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    group.click_from("edit_member", CommandTab, None).await;
    group
        .pick_model(RUNNER, "test-model", "xhigh", Some("default"))
        .await;
    group
        .click_from(
            "save_member",
            CommandTab,
            Some(json!({"mf_display_name": "成员 A", "mf_role_prompt": "审核发布说明"})),
        )
        .await;
    group
        .wait_view(CommandTab, |view| {
            has_text(view, "合成执行器 · test-model · 最大 xhigh")
        })
        .await;

    group.send("@成员 B 分派检查").await;
    let planner = group.next_turn("成员 B").await;
    planner.delta("@成员 A[high] 审核发布说明");
    planner.complete();
    let executor = group.next_turn_with_level("成员 A", "high").await;
    let session_id = executor.request.session_id.clone();
    executor.delta("初审完成");
    executor.complete();
    group
        .wait_main_stopped(|view| has_text(view, "初审完成"))
        .await;
    assert_eq!(
        group.group_state(&group_id).await["members"][0]["delegated_thinking_level"],
        "high"
    );

    group.send("@成员 A 请补充细节").await;
    let follow_up = group.next_turn_with_level("成员 A", "high").await;
    assert_eq!(follow_up.request.session_id, session_id);
    follow_up.delta("已补充细节");
    follow_up.complete();
    group
        .wait_main_stopped(|view| has_text(view, "已补充细节"))
        .await;

    group.send("@成员 B 再分派一次").await;
    let planner = group.next_turn("成员 B").await;
    planner.delta("@成员 A 再次审核");
    planner.complete();
    let executor = group.next_turn_with_level("成员 A", "xhigh").await;
    assert_eq!(executor.request.session_id, session_id);
    executor.delta("复审完成");
    executor.complete();
    group
        .wait_main_stopped(|view| has_text(view, "复审完成"))
        .await;
    assert_eq!(
        group.group_state(&group_id).await["members"][0]["delegated_thinking_level"],
        Value::Null
    );
    group.finish().await;
}

#[tokio::test]
async fn round_robin_bare_delegation_replaces_an_earlier_thinking_override() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    group.click_from("add_member", CommandTab, None).await;
    group
        .wait_view(CommandTab, |view| action(view, "save_member").is_some())
        .await;
    group
        .click_from(
            "save_member",
            CommandTab,
            Some(json!({"mf_display_name": "执行成员", "mf_role_prompt": "复核发布说明"})),
        )
        .await;
    group
        .wait_view(CommandTab, |view| {
            has_text(view, "执行成员") && has_text(view, "合成执行器 · test-model · 最大 xhigh")
        })
        .await;

    group.send("@all 请依次发言").await;
    let first = group.next_turn("成员 A").await;
    first.delta("@执行成员[high] 初步复核");
    first.complete();
    let second = group.next_turn("成员 B").await;
    second.delta("@执行成员 继续复核");
    second.complete();
    let worker = timeout(WAIT, group.turns.recv()).await.unwrap().unwrap();
    assert!(worker.request.prompt.contains("你是「执行成员」"));
    assert_eq!(worker.request.thinking_level.as_deref(), Some("xhigh"));
    worker.delta("复核完毕");
    worker.complete();
    group
        .wait_main_stopped(|view| has_text(view, "复核完毕"))
        .await;
    assert_eq!(
        group.group_state(&group_id).await["members"][2]["delegated_thinking_level"],
        Value::Null
    );
    group.finish().await;
}

#[tokio::test]
async fn mcp_steer_restarts_a_busy_member_and_preserves_its_queue() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    group.send("@成员 A 开始").await;
    let active = group.next_turn("成员 A").await;
    let session_id = active.request.session_id.clone();
    active.delta("旧回复");
    group.send("@成员 B 并行工作").await;
    let parallel = group.next_turn("成员 B").await;
    let queued = group
        .tool(
            ToolTarget::Bots,
            "post_group_message",
            json!({"group_id": group_id, "content": "@成员 A 稍后处理"}),
        )
        .await;
    assert_eq!(queued["dispatches"][0]["delivery"], "queued");
    assert_eq!(queued["dispatches"][0]["queued_count"], 1);
    group.no_turn().await;

    // 本用例验证插话回执先到。若旧轮先退出，新轮 Prompt 可先行确认 started。
    let (ready, paused) = oneshot::channel();
    active.steps.send(RunnerStep::Pause(ready)).unwrap();
    let release = timeout(WAIT, paused).await.unwrap().unwrap();
    let steered = group
        .tool(
            ToolTarget::Bots,
            "post_group_message",
            json!({"group_id": group_id, "content": "@成员 A 先修正方向", "delivery_mode": "steer"}),
        )
        .await;
    assert_eq!(steered["dispatches"][0]["delivery"], "steered");
    release.send(()).unwrap();
    let corrected = group.next_turn("成员 A").await;
    assert_eq!(corrected.request.session_id, session_id);
    assert_ne!(corrected.request.request_id, active.request.request_id);
    assert!(corrected.request.prompt.contains("先修正方向"));
    assert_eq!(
        group.group_state(&group_id).await["members"][1]["status"],
        "running"
    );
    corrected.delta("修正完成");
    corrected.complete();
    let deferred = group.next_turn("成员 A").await;
    assert_eq!(deferred.request.session_id, session_id);
    assert!(deferred.request.prompt.contains("稍后处理"));
    deferred.delta("排队工作完成");
    deferred.complete();
    group
        .tool(
            ToolTarget::Bots,
            "stop_member",
            json!({"group_id": group_id, "member_name": "成员 B"}),
        )
        .await;
    group
        .wait_main_stopped(|view| has_text(view, "排队工作完成"))
        .await;
    let history = group
        .tool(
            ToolTarget::Bots,
            "read_group_messages",
            json!({"group_id": group_id}),
        )
        .await;
    let messages = history["messages"].as_array().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["content"] == "旧回复" && message["status"] == "cancelled"));
    assert!(messages
        .iter()
        .all(|message| message["sender_name"] != "群聊看门狗"));
    assert_ne!(parallel.request.session_id, session_id);
    group.finish().await;
}

#[tokio::test]
async fn host_queue_removal_and_resume_update_the_group_composer() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    group.send("@成员 A 开始").await;
    let active = group.next_turn("成员 A").await;
    let session_id = active.request.session_id.clone();
    for content in ["@成员 A 从原会话移除", "@成员 A 恢复后继续"] {
        let posted = group
            .tool(
                ToolTarget::Bots,
                "post_group_message",
                json!({"group_id": group_id, "content": content, "delivery_mode": "queue"}),
            )
            .await;
        assert_eq!(posted["dispatches"][0]["delivery"], "queued");
    }
    group
        .wait_main(|view| {
            let items = composer_queue(view);
            items
                .iter()
                .any(|row| row["preview"] == "@成员 A 从原会话移除")
                && items
                    .iter()
                    .any(|row| row["preview"] == "@成员 A 恢复后继续")
        })
        .await;
    let queued = timeout(WAIT, async {
        loop {
            let queued = group.runtime.list_queued_prompts(&session_id);
            if queued.len() == 2 {
                break queued;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("两条追问应进入内核队列");
    assert!(group
        .runtime
        .remove_queued_prompt(&session_id, &queued[0].id));
    group
        .wait_main(|view| {
            let items = composer_queue(view);
            !items
                .iter()
                .any(|row| row["preview"] == "@成员 A 从原会话移除")
                && items
                    .iter()
                    .any(|row| row["preview"] == "@成员 A 恢复后继续")
        })
        .await;

    active.steps.send(RunnerStep::Fail("模拟运行失败")).unwrap();
    let paused = group
        .wait_main(|view| {
            composer_queue(view).iter().any(|row| {
                row["paused_hint"] == "队列已暂停" && row["resume"]["action_id"] == "resume_queue"
            })
        })
        .await;
    group.no_turn().await;
    let resume = composer_queue(&paused)
        .iter()
        .find_map(|row| row.get("resume"))
        .unwrap();
    group.click_node(resume, MainView, None).await;
    let resumed = group.next_turn("成员 A").await;
    assert_eq!(resumed.request.session_id, session_id);
    assert!(resumed.request.prompt.contains("恢复后继续"));
    group
        .wait_main(|view| composer_queue(view).is_empty())
        .await;
    resumed.delta("已继续");
    resumed.complete();
    group.finish().await;
}

#[tokio::test]
async fn main_view_cancels_a_queued_follow_up_and_canvas_jumps_to_messages() {
    const REPORT: &str =
        "发布回执\n登录\n权限\n搜索\n排序\n同步\n缓存\n重试\n归档\n回滚\n清理\n回执末尾";
    const ERROR: &str = "合成连接异常\nrequest_id=preview-42";
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    let state = group.group_state(&group_id).await;
    let a_select = format!(
        "select-member-{}",
        state["members"][0]["id"].as_str().unwrap()
    );

    group.send("@成员 A 核对发布").await;
    let active = group.next_turn("成员 A").await;
    active.delta(REPORT);
    let streaming = group.wait_main(|view| has_text(view, REPORT)).await;
    assert!(find_node(&streaming, &|node| {
        node["kind"] == "chat_message"
            && node["directions"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
    })
    .is_none());
    assert!(keyed(&streaming, &a_select).is_none());
    assert!(action(&streaming, "toggle_message").is_none());
    let filters = group.open_filters().await;
    let target = keyed(&filters, &a_select).unwrap();
    assert!(target["tooltip"].as_str().unwrap().contains("生成中"));
    let avatar = find_node(target, &|n| n["kind"] == "avatar").unwrap();
    assert_eq!(avatar["shape"], "squircle");
    assert_eq!(avatar["size"], 44);
    let message = find_node(&streaming, &|n| block(n, "markdown")["text"] == REPORT).unwrap();
    assert_eq!(message["card_tint"], "avatar");
    assert_eq!(message["sender"]["avatar_seed"], avatar["seed"]);
    assert_eq!(message["sender"]["avatar_shape"], "squircle");
    group.click_node(target, RightPanel, None).await;
    let selected_panel = group
        .wait_view(RightPanel, |view| {
            keyed(view, "canvas-detail").is_some() && keyed(view, "member-speeches").is_some()
        })
        .await;
    assert!(group
        .host
        .snapshot(PLUGIN)
        .unwrap()
        .view_context
        .unwrap()
        .session_id
        .is_none());
    assert!(find_node(&selected_panel, &|node| {
        node["kind"] == "badge" && node["label"] == "生成中"
    })
    .is_some());
    group.click_from("mention_member", RightPanel, None).await;
    let busy = group
        .wait_main(|view| keyed(view, "composer-send-alternate").is_some())
        .await;
    let main = keyed(&busy, "composer-send").unwrap();
    let queue = keyed(&busy, "composer-send-alternate").unwrap();
    assert_eq!(main["payload"]["delivery_mode"], "steer");
    assert_eq!(main["label"], "插话");
    assert_eq!(queue["payload"]["delivery_mode"], "queue");
    assert_eq!(queue["label"], "排队");
    assert_eq!(main["include_input_keys"], json!(["composer_input"]));
    assert_eq!(queue["include_input_keys"], json!(["composer_input"]));
    group
        .click_node(queue, MainView, Some(json!({"composer_input": "@成员 A 稍后处理"})))
        .await;
    let queued = group
        .wait_main(|view| {
            composer_queue(view)
                .iter()
                .any(|row| row["target"] == "成员 A" && row["preview"] == "@成员 A 稍后处理")
        })
        .await;
    let row = &composer_queue(&queued)[0];
    assert_eq!(row["remove_action_id"], "cancel_queued");
    assert!(row["remove_payload"]["queued_id"].is_string());
    group
        .click_node(
            &json!({"action_id": row["remove_action_id"], "payload": row["remove_payload"]}),
            MainView,
            None,
        )
        .await;
    group
        .wait_main(|view| composer_queue(view).is_empty())
        .await;
    group.no_turn().await;

    active.complete();
    let collapsed = group
        .wait_main(|view| action(view, "toggle_message").is_some() && !has_text(view, REPORT))
        .await;
    assert_eq!(
        action(&collapsed, "toggle_message").unwrap()["label"],
        "展开全文"
    );
    group.click("toggle_message").await;
    group.wait_main(|view| has_text(view, REPORT)).await;
    let panel_with_speech = group
        .wait_view(RightPanel, |view| {
            find_node(view, &|n| n["action_id"] == "jump_to_message").is_some()
        })
        .await;
    let speech =
        find_node(&panel_with_speech, &|n| n["action_id"] == "jump_to_message").unwrap();
    let jumped_msg = format!("msg-{}", speech["payload"]["msg_id"]);
    group.click_node(speech, RightPanel, None).await;
    group
        .wait_main(|view| {
            keyed(view, "chat_scroll").is_some_and(|timeline| {
                timeline["scroll_to_item"] == jumped_msg
                    && timeline["scroll_to_revision"].as_u64().is_some_and(|r| r > 0)
            }) && keyed(view, &jumped_msg).is_some_and(|card| card["highlighted"] == true)
                && keyed(view, "show-collaborative-replies").is_none()
        })
        .await;
    group.click("toggle_message").await;
    group.wait_main(|view| !has_text(view, REPORT)).await;

    group.send("@成员 B 复核发布").await;
    let verifier = group.next_turn("成员 B").await;
    verifier.delta(REPORT);
    verifier.steps.send(RunnerStep::Fail(ERROR)).unwrap();
    let failure = group
        .wait_main(|view| {
            find_node(view, &|node| {
                node["appearance"] == "warning" && has_text(node, "群聊看门狗")
            })
            .is_some()
        })
        .await;
    assert!(find_node(&failure, &|card| {
        card["appearance"] == "danger"
            && card.get("card_tint").is_none()
            && block(card, "status")["tone"] == "danger"
            && has_text(card, REPORT)
            && has_text(card, &format!("执行出错: {}", ERROR.replace('\n', " ")))
    })
    .is_some());
    let b_select = format!(
        "select-member-{}",
        state["members"][1]["id"].as_str().unwrap()
    );
    group
        .wait_view(RightPanel, |view| {
            keyed(view, &b_select)
                .is_some_and(|chip| chip["tooltip"].as_str().is_some_and(|s| s.contains("失败")))
        })
        .await;
    group.finish().await;
}

#[tokio::test]
async fn bound_lead_can_reset_a_worker_and_dispatch_to_a_fresh_session() {
    let mut group = AgentGroup::start().await;
    let gid = group.create_group().await;
    group
        .tool(
            ToolTarget::Bots,
            "update_member",
            json!({"group_id":gid,"member_name":"成员 B","is_lead":true}),
        )
        .await;
    group.send("@成员 A 第一项任务").await;
    let worker = group.next_turn("成员 A").await;
    let old = worker.request.session_id.clone();
    worker.delta("旧任务结果");
    worker.complete();
    group.wait_main_stopped(|v| has_text(v, "旧任务结果")).await;

    group.send("@成员 B 切换任务").await;
    let lead = group.next_turn("成员 B").await;
    let reset = group
        .runtime
        .bot_tools
        .get_for(ToolTarget::Runners, "agent-group.reset_member")
        .unwrap();
    let args = json!({"group_id":gid,"member_name":"成员 A"});
    for caller in [old.as_str(), RUNNER] {
        let denied = (reset.call)(caller.into(), args.as_object().unwrap().clone()).await;
        assert!(matches!(denied, Err(ToolError::Execution(msg)) if msg.contains("Lead")));
    }
    let reply = (reset.call)(
        lead.request.session_id.clone(),
        args.as_object().unwrap().clone(),
    )
    .await
    .unwrap();
    assert_eq!(reply.structured.unwrap()["reset"], true);
    assert!(group.runtime.get_session(&old).unwrap().is_some());
    lead.delta("已切换任务");
    lead.complete();
    group.wait_main_stopped(|v| has_text(v, "已切换任务")).await;
    group.send("@成员 A 第二项任务").await;
    let fresh = group.next_turn("成员 A").await;
    assert_ne!(fresh.request.session_id, old);
    assert!(!fresh.request.prompt.contains("旧任务结果"));
    fresh.delta("第二项完成");
    fresh.complete();
    group.wait_main_stopped(|v| has_text(v, "第二项完成")).await;
    group.finish().await;
}

#[tokio::test]
async fn both_mcp_targets_can_discover_models_and_update_members() {
    let group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    for (target, name) in [
        (ToolTarget::Bots, "成员 A"),
        (ToolTarget::Runners, "成员 B"),
    ] {
        let catalog = group
            .tool(
                target,
                "list_runners",
                json!({"include_unavailable": false}),
            )
            .await;
        let runner = catalog["runners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|runner| runner["id"] == RUNNER)
            .unwrap();
        let model = &runner["models"][0];
        assert_eq!(model["id"], "test-model");
        assert_eq!(model["thinking_levels"], json!(["high", "xhigh"]));
        let mut args = json!({
            "group_id":group_id,"member_name":name,"runner_id":RUNNER,
            "model":model["id"],"thinking_level":"xhigh","service_tier":null,
            "permission_mode":null,"max_concurrency":2.0
        });
        if target == ToolTarget::Runners {
            // 即使 caller 名称与 Bot 相同，执行器端点也无权覆盖权限。
            let tool = group
                .runtime
                .bot_tools
                .get_for(target, "agent-group.update_member")
                .unwrap();
            let failure = (tool.call)(BOT.into(), args.as_object().unwrap().clone())
                .await
                .unwrap_err();
            assert!(
                matches!(failure,tether_core::bot_tools::ToolError::Execution(message) if message.contains("permission_mode"))
            );
            args.as_object_mut().unwrap().remove("permission_mode");
        }
        let updated = group.tool(target, "update_member", args).await;
        assert_eq!(updated["sessions_reset"], false);
        assert_eq!(updated["member"]["display_name"], name);
        assert_eq!(updated["member"]["max_concurrency"], 2);
        let state = group.group_state(&group_id).await;
        let saved = state["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|member| member["id"] == updated["member"]["id"])
            .unwrap();
        assert_eq!(saved["thinking_level"], "xhigh");
        assert_eq!(saved["model"], model["id"]);
        assert!(saved["service_tier"].is_null());

        let tool = group
            .runtime
            .bot_tools
            .get_for(target, "agent-group.update_member")
            .unwrap();
        let schema = Value::Object((*tool.input_schema).clone());
        let validator = jsonschema::draft202012::new(&schema).unwrap();
        for invalid in [
            json!({"group_id": group_id, "member_name": name, "max_concurrency": 6}),
            json!({"group_id": group_id, "member_name": name, "model": ""}),
            json!({"group_id": group_id, "member_name": name, "role_prompt": "", "topic_id": "t"}),
        ] {
            assert!(!validator.is_valid(&invalid));
        }
    }
    group.finish().await;
}

#[tokio::test]
async fn mcp_tools_and_resources_are_callable_by_both_targets() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    let group_args = json!({"group_id": group_id});

    for (target, caller, sender, content) in [
        (ToolTarget::Bots, BOT, "bot", "@成员 A Bot 发起接力"),
        (ToolTarget::Runners, RUNNER, "member", "执行器同步进展"),
    ] {
        let listed = group.tool(target, "list_groups", json!({})).await;
        assert_eq!(listed["groups"][0]["id"], group_id);
        let queried = group.tool(target, "get_group", group_args.clone()).await;
        assert_eq!(queried["group"]["id"], group_id);
        assert_eq!(queried["members"].as_array().unwrap().len(), 2);

        let posted = group
            .tool(
                target,
                "post_group_message",
                json!({"group_id": group_id, "content": content}),
            )
            .await;
        assert_eq!(posted["message"]["sender_type"], sender);
        assert_eq!(posted["message"]["sender_id"], caller);
        assert_eq!(posted["message"]["content"], content);
        let messages = group.tool(
            target,
            "read_group_messages",
            json!({"group_id": group_id, "after_id": posted["message"]["id"].as_u64().unwrap() - 1, "limit": 1.0}),
        ).await;
        assert!(messages["messages"]
            .as_array()
            .unwrap()
            .contains(&posted["message"]));
        assert_eq!(messages["next_after_id"], posted["message"]["id"]);
        let searched = group
            .tool(
                target,
                "search_group_messages",
                json!({"group_id": group_id, "query": content, "limit": 5}),
            )
            .await;
        let matched = searched["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["id"] == posted["message"]["id"])
            .expect("检索结果包含刚发送的消息");
        for (field, value) in posted["message"].as_object().unwrap() {
            assert_eq!(&matched[field], value);
        }
        assert_eq!(matched["topic_ordinal"], 1);

        if target == ToolTarget::Runners {
            group.no_turn().await;
            group.send("@成员 A 执行器将停止此轮").await;
        }
        let active = group.next_turn("成员 A").await;
        let stopped = group
            .tool(target, "stop_group_relay", group_args.clone())
            .await;
        assert_eq!(stopped["stopped"], 1);
        timeout(WAIT, async {
            while group
                .runtime
                .get_session(&active.request.session_id)
                .unwrap()
                .unwrap()
                .status
                != SessionStatus::Cancelled
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("停止接力应取消真实内核轮次");
        assert_eq!(
            group.tool(target, "get_group", group_args.clone()).await["relay_runs"],
            json!([])
        );

        let summary_uri = format!("agent-group://group/{group_id}/summary");
        for (uri, key) in [("agent-group://groups", "groups"), (&summary_uri, "name")] {
            let resource = group
                .runtime
                .bot_tools
                .get_resource_for(target, uri)
                .unwrap_or_else(|| panic!("{target:?} 未注册 {uri}"));
            let contents = timeout(WAIT, (resource.read)(caller.into(), uri.into()))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(contents.len(), 1);
            assert_eq!(contents[0].uri, uri);
            assert_eq!(contents[0].mime_type.as_deref(), Some("application/json"));
            let data: Value = serde_json::from_str(contents[0].text.as_deref().unwrap()).unwrap();
            if key == "groups" {
                assert_eq!(data[key][0]["id"], group_id);
            } else {
                assert_eq!(data["id"], group_id);
                assert_eq!(data[key], GROUP);
                assert_eq!(data["summary"], "");
                assert_eq!(data["summary_until_msg_id"], 0);
            }
        }
    }
    group.finish().await;
}

#[tokio::test]
async fn composer_images_reach_the_lead_and_follow_handoffs_and_quotes() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    let sidebar = group
        .wait_view(LeftSidebar, |view| action(view, "new_group").is_some())
        .await;
    let new_group = action(&sidebar, "new_group").unwrap();
    assert_eq!(new_group["label"], "新建群聊");
    assert_eq!(new_group["icon"], "plus");
    group.click_from("edit_member", CommandTab, None).await;
    let form = group
        .wait_view(CommandTab, |view| keyed(view, "mf_is_lead").is_some())
        .await;
    assert_eq!(keyed(&form, "mf_is_lead").unwrap()["label"], "设为群 Lead");
    group
        .host
        .dispatch_action_from(
            PLUGIN,
            "mf_is_lead",
            json!({"checked": true}),
            "slot",
            Some(CommandTab),
        )
        .await
        .unwrap();
    group
        .click_from(
            "save_member",
            CommandTab,
            Some(json!({"mf_display_name": "成员 A", "mf_role_prompt": "协调发布"})),
        )
        .await;
    group
        .wait_view(CommandTab, |panel| {
            find_node(panel, &|node| {
                node["kind"] == "badge" && node["label"] == "Lead"
            })
            .is_some()
        })
        .await;

    let view = group.wait_main(|view| action(view, "send").is_some()).await;
    let textarea = keyed(&view, "composer_input").unwrap();
    assert_eq!(textarea["kind"], "chat_composer");
    assert_eq!(textarea["input_key"], "composer_input");
    assert_eq!(textarea["allow_images"], true);
    let revision = textarea["revision"].as_u64().unwrap();
    let tools = keyed(textarea, "composer-actions").unwrap();
    let picker = &textarea["leading_actions"][0];
    assert_eq!(picker["pick_images_for_key"], "composer_input");
    assert_eq!(picker["icon"], "image");
    assert!(picker.get("action_id").is_none());
    let send = action(tools, "send").unwrap();
    assert_eq!(send["include_input_keys"], json!(["composer_input"]));
    assert_eq!(send["icon"], "arrow-up");
    assert_eq!(send["tone"], "primary");
    assert_eq!(
        send["payload"]["topic_id"],
        group.group_state(&group_id).await["group"]["topic_id"]
    );

    let png = json!({
        "media_type": "image/png",
        "data_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jD1sAAAAASUVORK5CYII=",
        "filename": "截图.png", "width": 1, "height": 1,
    });
    group
        .host
        .dispatch_action_from(
            PLUGIN,
            textarea["action_id"].as_str().unwrap(),
            json!({"value": "", "trigger": "submit", "images": [png]}),
            "slot",
            Some(MainView),
        )
        .await
        .unwrap();
    let lead = group.next_turn("成员 A").await;
    let [attachment] = lead.request.images.as_slice() else {
        panic!("仅发图片也应触发 Lead 轮次");
    };
    let attachment = attachment.clone();
    let path = attachment.path.to_str().unwrap();
    assert_eq!(attachment.mime_type, "image/png");
    assert_eq!(attachment.name.as_deref(), Some("截图.png"));
    assert!(attachment.path.parent().unwrap().ends_with("attachments"));
    assert!(fs::read(&attachment.path)
        .unwrap()
        .starts_with(b"\x89PNG\r\n\x1a\n"));
    let view = group
        .wait_main(|view| {
            keyed(view, "composer_input").is_some_and(|field| field["revision"] == revision + 1)
                && find_node(view, &|node| {
                    node["kind"] == "chat_message"
                        && block(node, "images")["items"][0]["path"] == path
                })
                .is_some()
        })
        .await;
    let bubble = find_node(&view, &|node| {
        node["kind"] == "chat_message" && block(node, "images")["items"][0]["path"] == path
    })
    .unwrap();
    assert_eq!(bubble["role"], "user");
    assert_eq!(
        block(bubble, "images")["items"][0],
        json!({"path":path, "alt":"截图.png", "media_type":"image/png"})
    );
    group
        .wait_view(LeftSidebar, |view| has_text(view, "你：[图片]"))
        .await;

    lead.delta("前置分析。\n\n@成员 B 核对截图");
    lead.complete();
    let text_only = group.next_turn("成员 B").await;
    assert!(text_only.request.images.is_empty());
    assert!(text_only
        .request
        .prompt
        .contains(&format!("[图片: 截图.png] {path}")));
    assert!(!text_only.request.prompt.contains("前置分析"));
    text_only.delta("@成员 A 请继续核对");
    text_only.complete();
    let continued = group.next_turn("成员 A").await;
    assert_eq!(continued.request.images, std::slice::from_ref(&attachment));
    continued.complete();

    let history = group
        .tool(
            ToolTarget::Bots,
            "read_group_messages",
            json!({"group_id": group_id, "limit": 1}),
        )
        .await;
    let first = &history["messages"][0];
    assert_eq!(first["content"], format!("[图片: 截图.png] {path}"));
    assert_eq!(
        first["images"][0],
        json!({"path": path, "media_type": "image/png", "filename": "截图.png", "width": 1, "height": 1}),
    );
    group
        .host
        .dispatch_action_from(
            PLUGIN,
            "reply",
            json!({"group_id": group_id, "msg_id": first["id"]}),
            "slot",
            Some(MainView),
        )
        .await
        .unwrap();
    group
        .wait_main(|view| {
            keyed(view, "composer_input")
                .is_some_and(|composer| composer["reply_to"]["label"] == "回复：[图片]")
        })
        .await;
    let mut second = png;
    second["filename"] = json!("补充.png");
    group
        .host
        .dispatch_action_from(
            PLUGIN,
            "send",
            json!({
                "group_id": group_id,
                "inputs": {"composer_input": "@成员 A 比较两张图"},
                "input_images": {"composer_input": [second]},
            }),
            "slot",
            Some(MainView),
        )
        .await
        .unwrap();
    let mixed = group.next_turn("成员 A").await;
    assert!(mixed.request.prompt.contains("比较两张图"));
    assert_eq!(mixed.request.images.len(), 2);
    assert_eq!(mixed.request.images[0], attachment);
    assert_eq!(mixed.request.images[1].name.as_deref(), Some("补充.png"));
    group
        .wait_view(LeftSidebar, |view| {
            has_text(view, "你：[图片] @成员 A 比较两张图")
        })
        .await;
    let view = group
        .wait_main(|view| has_text(view, "@成员 A 比较两张图"))
        .await;
    assert!(find_node(&view, &|node| block(node, "images")["items"]
        .as_array()
        .is_some_and(|images| {
            images.iter().any(|image| image["alt"] == "补充.png")
        }))
    .is_some());
    mixed.complete();
    group.finish().await;
}

#[tokio::test]
async fn avatar_picker_only_reaches_desktop_for_a_local_action() {
    let temp = tempfile::tempdir().unwrap();
    let phone = temp.path().join("phone");
    fs::create_dir(&phone).unwrap();
    fs::write(
        phone.join("plugin.toml"),
        r#"
protocol_version=3
id="phone"
name="测试远端"
version="1"
entry="python3 -B main.py"
remote_surface=true
subscribe=["plugins"]
"#,
    )
    .unwrap();
    fs::write(phone.join("main.py"), r#"
import json, sys
for line in sys.stdin:
    f = json.loads(line)
    if f.get("event") == "host.init":
        print(json.dumps({"id":1,"method":"plugins.dispatch_action","params":{
            "plugin_id":"agent-group","surface_id":"mobile","action_id":"avatar_pick","slot":"command_tab",
            "source":"slot","origin":"desktop","payload":{"origin":"desktop"}
        }}), flush=True)
    elif f.get("event") == "plugins.surface_event":
        p = f["params"]
        if p["kind"] == "toast" and p["plugin_id"] == "agent-group" and p["surface_id"] == "mobile":
            print(json.dumps({"event":"app.log","params":{"level":"info","message":p["params"]["message"]}}), flush=True)
    elif f.get("event") == "host.shutdown":
        break
"#).unwrap();

    let group = AgentGroup::start_in(temp).await;
    group.create_group().await;
    group.click_from("edit_member", CommandTab, None).await;
    group
        .wait_view(CommandTab, |v| action(v, "avatar_pick").is_some())
        .await;
    let mut changes = group.host.subscribe();
    group.host.start_plugin("phone").await.unwrap();
    timeout(WAIT, async {
        loop {
            let event = changes.recv().await.unwrap();
            if event.plugin_id == "phone" && event.change == tether_plugins::PluginChange::Logs {
                break;
            }
        }
    })
    .await
    .expect("远端应收到群聊插件定向返回的选图提示");
    let phone = group.host.snapshot("phone").unwrap();
    assert_eq!(phone.logs.back().unwrap().message, "请在桌面端选择本机图片");
    assert!(!group
        .wire_frames()
        .iter()
        .any(|f| f["method"] == "ui.pick_path"));

    // 保持远端在线，通过桌面通道点击同一表单按钮，桥接层模拟用户取消。
    group.click_from("avatar_pick", CommandTab, None).await;
    timeout(WAIT, group.bridge.avatar_picker.notified())
        .await
        .expect("桌面选图请求没有送达");
    assert!(group.host.stop_all().await.is_empty());
    assert_eq!(
        group
            .wire_frames()
            .iter()
            .filter(|f| f["method"] == "ui.pick_path")
            .count(),
        1
    );
}

#[tokio::test]
async fn changing_avatar_preserves_live_session_and_updates_stream_and_completions() {
    let mut group = AgentGroup::start().await;
    let gid = group.create_group().await;
    group.send("@成员 A 更新头像").await;
    let turn = group.next_turn("成员 A").await;
    group.click_from("edit_member", CommandTab, None).await;
    let form = group
        .wait_view(CommandTab, |v| keyed(v, "avatar-editor").is_some())
        .await;
    group.select_panel("avatar_variant", "pixel").await;
    let updated = group
        .wait_view(CommandTab, |v| {
            find_node(v, &|n| n["kind"] == "avatar" && n["variant"] == "pixel").is_some()
        })
        .await;
    for key in ["mf_display_name", "mf_role_prompt"] {
        assert_eq!(keyed(&form, key).unwrap(), keyed(&updated, key).unwrap());
    }
    group
        .click_from(
            "save_member",
            CommandTab,
            Some(json!({
                "mf_display_name":"成员 A", "mf_role_prompt":"处理 成员 A 的分工"
            })),
        )
        .await;
    let panel = group
        .wait_view(CommandTab, |v| {
            keyed(v, "members").is_some()
                && find_node(v, &|n| {
                    n["kind"] == "avatar" && n["size"] == 28 && n["variant"] == "pixel"
                })
                .is_some()
        })
        .await;
    let avatar = find_node(&panel, &|n| n["variant"] == "pixel").unwrap();
    let state = group.group_state(&gid).await;
    let member = &state["members"][0];
    assert_eq!(member["session_id"], turn.request.session_id);
    assert!(member.get("avatar").is_none());
    turn.delta("头像已更新");
    let view = group.wait_main(|v| has_text(v, "头像已更新")).await;
    let sender = &find_node(&view, &|n| {
        has_text(n, "头像已更新") && n["kind"] == "chat_message"
    })
    .unwrap()["sender"];
    let completion = &keyed(&view, "composer_input").unwrap()["completions"][0]["items"][0];
    for node in [sender, completion] {
        assert_eq!(node["avatar_shape"], "squircle");
        assert_eq!(node["avatar_seed"], avatar["seed"]);
        assert_eq!(node["avatar_variant"], "pixel");
    }
    turn.complete();
    group.wait_main_stopped(|v| has_text(v, "头像已更新")).await;
    group.finish().await;
}

#[tokio::test]
async fn multi_instance_member_dispatches_and_stops_each_slot_independently() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    let member_id = group.group_state(&group_id).await["members"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    group.click_from("edit_member", CommandTab, None).await;
    let form = group
        .wait_view(CommandTab, |view| keyed(view, "mf_allow_multi").is_some())
        .await;
    let switch = keyed(&form, "mf_allow_multi").unwrap();
    assert_eq!(switch["kind"], "switch");
    assert_eq!(switch["checked"], false);
    group
        .host
        .dispatch_action_from(
            PLUGIN,
            "mf_allow_multi",
            json!({"checked": true}),
            "slot",
            Some(CommandTab),
        )
        .await
        .unwrap();
    let form = group
        .wait_view(CommandTab, |view| {
            keyed(view, "mf_max_concurrency").is_some()
        })
        .await;
    assert_eq!(keyed(&form, "mf_max_concurrency").unwrap()["selected"], "3");
    group.select_panel("mf_max_concurrency", "2").await;
    group
        .pick_model(RUNNER, "test-model", "xhigh", Some("default"))
        .await;
    group
        .click_from(
            "save_member",
            CommandTab,
            Some(json!({"mf_display_name": "执行者", "mf_role_prompt": "处理分派任务"})),
        )
        .await;
    let card_key = format!("panel-member-{member_id}");
    group
        .wait_view(CommandTab, |view| {
            keyed(view, &card_key)
                .is_some_and(|card| has_text(card, "合成执行器 · test-model · 最大 xhigh · ×2"))
        })
        .await;
    assert_eq!(
        group.group_state(&group_id).await["members"][0]["instances"],
        json!([])
    );
    group
        .send("@执行者[high] 编译应用\n@执行者【xhigh】检查文档")
        .await;
    let first = timeout(WAIT, group.turns.recv()).await.unwrap().unwrap();
    let second = timeout(WAIT, group.turns.recv()).await.unwrap().unwrap();
    let (slot1, slot2) = if first.request.prompt.contains("你是「执行者-1」") {
        (first, second)
    } else {
        (second, first)
    };
    for (turn, slot, level, task, other) in [
        (&slot1, 1, "high", "编译应用", "检查文档"),
        (&slot2, 2, "xhigh", "检查文档", "编译应用"),
    ] {
        assert!(turn
            .request
            .prompt
            .contains(&format!("你是「执行者-{slot}」")));
        assert!(turn.request.prompt.contains(task));
        assert!(!turn.request.prompt.contains(other));
        assert_eq!(turn.request.thinking_level.as_deref(), Some(level));
    }
    let first_session = slot1.request.session_id.clone();
    let second_session = slot2.request.session_id.clone();
    assert_ne!(first_session, second_session);
    let view = group
        .wait_main(|view| {
            keyed(view, "composer_input").is_some_and(|composer| {
                composer["completions"][0]["items"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["value"] == "执行者-2"))
            })
        })
        .await;
    assert!(keyed(&view, "chat-filter-bar").is_none());
    let filters = &group.open_filters().await;
    assert_eq!(filters["key"], "group-view-options");
    let topic_id = group.group_state(&group_id).await["group"]["topic_id"].clone();
    for slot in [1, 2] {
        let chip = keyed(filters, &format!("select-member-{member_id}#{slot}")).unwrap();
        assert_eq!(chip["action_id"], "select_member");
        assert!(has_text(chip, &format!("执行者-{slot}")));
        assert!(chip["tooltip"].as_str().unwrap().contains("生成中"));
        let avatar = find_node(chip, &|n| n["kind"] == "avatar").unwrap();
        assert_eq!(avatar["seed"], "member:执行者");
        assert!(keyed(chip, &format!("slot-badge-{member_id}#{slot}")).is_some());
        assert_eq!(
            chip["payload"],
            json!({"group_id": group_id, "topic_id": topic_id, "member_id": member_id, "instance_slot": slot})
        );
    }
    let header = group.wait_view(HeaderTools, topic_running).await;
    assert!(action(&header, "stop_group").is_none());
    let controls = header["children"].as_array().unwrap();
    assert_eq!(controls.len(), 2);
    assert_eq!(controls[0]["kind"], "context_actions");
    assert_eq!(controls[1]["key"], "member-overview");
    for key in ["track-rail", "track-focus-bar", "concurrent-runners"] {
        assert!(keyed(&view, key).is_none());
    }
    assert!(action(&view, "toggle_track_rail").is_none());
    let (reply, _decision) = oneshot::channel();
    slot1.steps.send(RunnerStep::Approve(reply)).unwrap();
    group
        .wait_main(|view| {
            find_node(view, &|node| {
                node["kind"] == "approval" && node["actor"] == "执行者-1"
            })
            .is_some()
        })
        .await;
    let chip = keyed(filters, &format!("select-member-{member_id}#1")).unwrap();
    group.click_node(chip, RightPanel, None).await;
    let status_key = format!("select-member-{member_id}#1");
    let updated = group
        .wait_view(RightPanel, |view| {
            keyed(view, &status_key).is_some_and(|row| {
                row["tooltip"]
                    .as_str()
                    .is_some_and(|s| s.contains("待审批"))
            })
        })
        .await;
    group.set_surface(SurfaceMode::Tab, true).await;
    group
        .wait_view(CommandTab, |panel| {
            keyed(panel, "workspace-tabs").is_some_and(|tabs| tabs["selected"] == "canvas")
        })
        .await;
    group.select_in(CommandTab, "switch_tab", "members").await;
    let panel = group
        .wait_view(CommandTab, |panel| {
            keyed(panel, &format!("panel-instance-{member_id}#1"))
                .is_some_and(|row| has_text(row, "待审批"))
        })
        .await;
    for (slot, session) in [(1, &first_session), (2, &second_session)] {
        let row = keyed(&panel, &format!("panel-instance-{member_id}#{slot}")).unwrap();
        let chip = keyed(filters, &format!("select-member-{member_id}#{slot}")).unwrap();
        assert_eq!(
            action(row, "open_session").unwrap()["payload"]["session_id"],
            session.as_str()
        );
        assert_eq!(
            action(row, "stop_member").unwrap()["payload"],
            chip["payload"]
        );
        assert_eq!(
            group.runtime.get_session(session).unwrap().unwrap().status,
            SessionStatus::Running
        );
    }
    let first_row = keyed(&panel, &format!("panel-instance-{member_id}#1")).unwrap();
    let stop = action(first_row, "stop_member").unwrap();
    assert_eq!(stop["payload"]["instance_slot"], 1);
    assert_eq!(
        keyed(&updated, &status_key).unwrap()["payload"],
        stop["payload"]
    );
    group.click_node(stop, CommandTab, None).await;
    group
        .wait_main(|view| {
            has_text(view, "已停止")
                && find_node(view, &|node| node["kind"] == "approval").is_none()
        })
        .await;
    assert_eq!(
        group
            .runtime
            .get_session(&second_session)
            .unwrap()
            .unwrap()
            .status,
        SessionStatus::Running
    );
    slot2.delta("文档核对完成");
    slot2.complete();
    group
        .wait_view(CommandTab, |view| {
            keyed(view, &format!("panel-instance-{member_id}#2"))
                .is_some_and(|row| action(row, "reset_member").is_some())
        })
        .await;
    let messages = group
        .tool(
            ToolTarget::Bots,
            "read_group_messages",
            json!({"group_id": group_id}),
        )
        .await;
    let rows = messages["messages"].as_array().unwrap();
    assert!(rows.iter().any(|row| {
        row["instance_slot"] == 1
            && row["session_id"] == first_session
            && row["status"] == "cancelled"
    }));
    assert!(rows.iter().any(|row| {
        row["instance_slot"] == 2
            && row["session_id"] == second_session
            && row["content"] == "文档核对完成"
    }));
    group.finish().await;
}

#[tokio::test]
async fn parallel_topics_isolate_turns_and_archive_only_the_selected_topic() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    let old_topic = group.group_state(&group_id).await["group"]["topic_id"].clone();
    group.send("@成员 A 旧话题任务").await;
    let old = group.next_turn("成员 A").await;
    let old_session = old.request.session_id.clone();
    old.delta("旧话题历史回复");
    group
        .wait_main(|view| has_text(view, "旧话题历史回复"))
        .await;

    group.topic_action("add_action_id", &old_topic).await;
    let parallel = group
        .wait_main(|view| {
            action(view, "send").is_some_and(|button| button["payload"]["topic_id"] != old_topic)
        })
        .await;
    let current_topic = action(&parallel, "send").unwrap()["payload"]["topic_id"].clone();
    assert!(!has_text(&parallel, "旧话题历史回复"));
    assert_eq!(
        group
            .runtime
            .get_session(&old_session)
            .unwrap()
            .unwrap()
            .status,
        SessionStatus::Running
    );

    group.send("@成员 A 新话题任务").await;
    let fresh = group.next_turn("成员 A").await;
    let header = group
        .wait_view(MainHeader, |view| {
            keyed(view, "topic-tabs").is_some_and(|tabs| {
                tabs["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|item| item["dot_tone"] == "info")
                    .count()
                    == 2
            })
        })
        .await;
    assert!(action(&header, "open_history").is_none());
    let main = group
        .wait_main(|view| has_text(view, "@成员 A 新话题任务"))
        .await;
    assert!(keyed(&main, "topic-workspace-conflict").is_none());
    assert!(keyed(&main, "chat-filter-bar").is_none());
    assert_ne!(fresh.request.session_id, old_session);
    assert!(fresh.request.prompt.contains("新话题任务"));
    assert!(!fresh.request.prompt.contains("旧话题"));
    let fresh_session = fresh.request.session_id.clone();
    let fresh_request = fresh.request.request_id.clone();
    fresh.delta("新话题回复");
    fresh.complete();
    let current = group
        .wait_main_stopped(|view| has_text(view, "新话题回复"))
        .await;
    assert!(!has_text(&current, "旧话题历史回复"));
    let page = group
        .tool(
            ToolTarget::Bots,
            "read_group_messages",
            json!({"group_id": group_id, "current_topic_only": true, "latest": true}),
        )
        .await;
    let messages = page["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["content"], "@成员 A 新话题任务");
    assert_eq!(messages[1]["content"], "新话题回复");
    assert_eq!(
        group
            .runtime
            .get_session(&old_session)
            .unwrap()
            .unwrap()
            .status,
        SessionStatus::Running
    );

    assert!(keyed(&current, "topic-tabs").is_none());
    group.topic_action("select_action_id", &old_topic).await;
    group
        .wait_main(|view| has_text(view, "旧话题历史回复"))
        .await;
    group
        .bridge
        .dialog_replies
        .lock()
        .unwrap()
        .push_back(("停止此话题的任务并归档？", json!({})));
    group.topic_action("close_action_id", &old_topic).await;
    timeout(WAIT, async {
        while group
            .runtime
            .get_session(&old_session)
            .unwrap()
            .unwrap()
            .status
            != SessionStatus::Cancelled
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("归档应取消原话题的轮次");
    let selected = group.wait_main(|view| has_text(view, "新话题回复")).await;
    assert!(!has_text(&selected, "旧话题历史回复"));
    assert_eq!(
        group.group_state(&group_id).await["group"]["topic_id"],
        current_topic
    );

    let canvas = group.open_filters().await;
    assert!(keyed(&canvas, &format!("archive-{}", old_topic.as_str().unwrap())).is_none());
    group.set_surface(SurfaceMode::Tab, true).await;
    group.select_in(CommandTab, "switch_tab", "history").await;
    let archived_key = format!("history-topic-{}", old_topic.as_str().unwrap());
    let history = group
        .wait_view(CommandTab, |view| keyed(view, &archived_key).is_some())
        .await;
    let archived = keyed(&history, &archived_key).unwrap();
    assert!(has_text(archived, "已归档"));
    assert!(has_text(archived, "@成员 A 旧话题任务"));
    let archived_entry = action(archived, "history_open_topic").unwrap();
    group.click_node(archived_entry, CommandTab, None).await;
    let expanded = group
        .wait_view(CommandTab, |view| {
            keyed(view, "history-topic-view").is_some() && has_text(view, "旧话题历史回复")
        })
        .await;
    let preview = keyed(&expanded, "history-topic-view").unwrap();
    assert!(action(preview, "reply").is_none());
    assert!(action(preview, "history_continue").is_some());
    assert_eq!(
        action(preview, "open_session").unwrap()["payload"]["session_id"],
        old_session
    );
    assert_eq!(
        group.group_state(&group_id).await["group"]["topic_id"],
        current_topic
    );
    group
        .click_from(
            "history_search",
            CommandTab,
            Some(json!({"history-query": "旧话题任务"})),
        )
        .await;
    let topic_results = group
        .wait_view(CommandTab, |view| {
            keyed(view, "history-mode").is_some_and(|node| node["selected"] == "topics")
                && keyed(view, &archived_key).is_some()
        })
        .await;
    assert_eq!(
        action(keyed(&topic_results, &archived_key).unwrap(), "history_open_topic").unwrap()["payload"]["topic_id"],
        old_topic
    );
    group.select_in(CommandTab, "history_mode", "search").await;
    let results = group
        .wait_view(CommandTab, |view| {
            keyed(view, "history-mode").is_some_and(|node| node["selected"] == "search")
                && action(view, "history_open_topic").is_some()
        })
        .await;
    assert_eq!(
        action(&results, "history_open_topic").unwrap()["payload"]["topic_id"],
        old_topic
    );

    let archived_page = group
        .tool(
            ToolTarget::Bots,
            "read_group_messages",
            json!({"group_id": group_id, "topic_id": old_topic}),
        )
        .await;
    assert!(archived_page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|message| message["content"] == "旧话题历史回复"));
    let next = group
        .tool(
            ToolTarget::Runners,
            "start_new_topic",
            json!({"group_id": group_id}),
        )
        .await;
    assert_ne!(next["topic_id"], current_topic);
    assert_eq!(next["stopped_runs"], 0);
    assert_eq!(next["reset_sessions"], 0);

    let frames = group.wire_frames();
    assert!(frames.iter().any(|frame| {
        frame["method"] == "core.update_session"
            && frame["params"]
                == json!({
                    "session_id": fresh_session,
                    "unread": false,
                    "unread_request_id": fresh_request,
                })
    }));
    let dialog = frames
        .iter()
        .find(|frame| {
            frame["method"] == "ui.show_dialog"
                && frame["params"]["title"] == "停止此话题的任务并归档？"
        })
        .unwrap();
    assert_eq!(dialog["params"]["submit_label"], "停止并归档");
    group.finish_with_dialogs(2).await;
}

#[tokio::test]
async fn member_permissions_reach_runner_and_templates_use_the_command_tab() {
    let mut group = AgentGroup::start().await;
    let group_id = group.create_group().await;
    group
        .runtime
        .set_permission_mode(PermissionMode::AutoExecute);
    let member_inputs =
        json!({"mf_display_name": "成员 A", "mf_role_prompt": "处理 成员 A 的分工"});
    group.click_from("edit_member", CommandTab, None).await;
    group.select_panel("mf_permission_mode", "read_only").await;
    group
        .click_from("save_member", CommandTab, Some(member_inputs.clone()))
        .await;
    group
        .wait_view(CommandTab, |view| {
            keyed(view, "panel-member-form").is_none()
        })
        .await;
    assert_eq!(
        group.group_state(&group_id).await["members"][0]["permission_mode"],
        "read_only"
    );

    group.send("@成员 A 核对权限").await;
    let first = group.next_turn("成员 A").await;
    let session_id = first.request.session_id.clone();
    assert_eq!(first.request.permission_mode, PermissionMode::ReadOnly);
    assert!(first
        .request
        .prompt
        .contains("本次只读，不修改工作区文件。"));
    first.delta("权限已核对");
    first.complete();
    group
        .wait_main_stopped(|view| has_text(view, "权限已核对"))
        .await;

    group
        .click_from("save_member_as_template", CommandTab, None)
        .await;
    let modal = group
        .wait_view(CommandTab, |view| {
            action(view, "save_member_template").is_some()
        })
        .await;
    assert_eq!(keyed(&modal, "mf_display_name").unwrap()["value"], "成员 A");
    assert_eq!(
        keyed(&modal, "mf_permission_mode").unwrap()["selected"],
        "read_only"
    );
    assert_eq!(
        keyed(&modal, "mf_role_prompt").unwrap()["value"],
        "处理 成员 A 的分工"
    );
    group
        .select_in(CommandTab, "mf_permission_mode", "full_access")
        .await;
    let template_inputs = json!({"mf_display_name": "通用模版", "mf_role_prompt": "处理部署任务"});
    group
        .click_from(
            "save_member_template",
            CommandTab,
            Some(template_inputs.clone()),
        )
        .await;
    group
        .wait_view(CommandTab, |view| {
            keyed(view, "templates").is_some() && has_text(view, "通用模版")
        })
        .await;
    group
        .click_from("edit_member_template", CommandTab, None)
        .await;
    group
        .select_in(CommandTab, "mf_permission_mode", "auto_execute")
        .await;
    group
        .click_from("save_member_template", CommandTab, Some(template_inputs))
        .await;
    group
        .wait_view(CommandTab, |view| {
            find_node(view, &|node| {
                node["kind"] == "badge" && node["label"] == "工作区自动"
            })
            .is_some()
        })
        .await;

    group
        .bridge
        .dialog_replies
        .lock()
        .unwrap()
        .push_back(("删除模版 通用模版？", json!({})));
    group
        .click_from("delete_member_template", CommandTab, None)
        .await;
    group
        .wait_view(CommandTab, |view| has_text(view, "还没有成员模版"))
        .await;
    group.set_surface(SurfaceMode::Tab, false).await;
    group
        .click_from("open_member_templates", LeftSidebar, None)
        .await;
    group
        .wait_view(CommandTab, |view| {
            action(view, "add_member_template").is_some()
        })
        .await;
    group.click_from("switch_tab", CommandTab, None).await;
    group.click_from("edit_member", CommandTab, None).await;
    group.select_panel("mf_permission_mode", "global").await;
    group
        .click_from("save_member", CommandTab, Some(member_inputs))
        .await;
    group
        .wait_view(CommandTab, |view| {
            keyed(view, "panel-member-form").is_none()
        })
        .await;
    let updated = group.runtime.get_session(&session_id).unwrap().unwrap();
    assert!(updated.permission_mode.is_none());
    group.send("@成员 A 继续核对").await;
    let second = group.next_turn("成员 A").await;
    assert_eq!(second.request.session_id, session_id);
    assert_eq!(second.request.permission_mode, PermissionMode::AutoExecute);
    assert!(!second
        .request
        .prompt
        .contains("本次只读，不修改工作区文件。"));
    let state = group.group_state(&group_id).await;
    let menu = format!(
        "member-menu-{}",
        state["members"][0]["id"].as_str().unwrap()
    );
    // 等待成员 A 的运行帧，不能把上一轮的空闲顶栏当作本轮完成。
    group
        .wait_view(CommandTab, |panel| {
            keyed(panel, &menu).is_some_and(|node| action(node, "remove_member").is_none())
        })
        .await;
    second.complete();
    group
        .wait_view(HeaderTools, |view| !topic_running(view))
        .await;
    group
        .bridge
        .dialog_replies
        .lock()
        .unwrap()
        .push_back(("移除成员 成员 A？", json!({})));
    let panel = group
        .wait_view(CommandTab, |panel| {
            keyed(panel, &menu).is_some_and(|node| action(node, "remove_member").is_some())
        })
        .await;
    let remove = action(keyed(&panel, &menu).unwrap(), "remove_member").unwrap();
    group.click_node(remove, CommandTab, None).await;
    group
        .wait_view(CommandTab, |view| {
            has_text(view, "成员 B") && !has_text(view, "成员 A")
        })
        .await;
    let remaining = group.group_state(&group_id).await;
    assert_eq!(remaining["members"].as_array().unwrap().len(), 1);
    assert_eq!(remaining["members"][0]["display_name"], "成员 B");
    group.finish_with_dialogs(3).await;
}

#[tokio::test]
async fn member_sessions_are_isolated_from_main_discovery_and_sync() {
    let mut group = AgentGroup::start().await;
    group.create_group().await;
    let runtime = group.runtime.clone();
    let main = runtime
        .create_session(
            &group.workspace_id,
            RUNNER,
            SessionOrigin::Local,
            "普通会话",
            None,
            None,
        )
        .unwrap();
    group.send("@成员 A 核对归属").await;
    let turn = group.next_turn("成员 A").await;
    let member = runtime
        .get_session(&turn.request.session_id)
        .unwrap()
        .unwrap();
    assert_eq!(member.owner_plugin.as_deref(), Some(PLUGIN));
    assert_eq!(member.origin, SessionOrigin::Local);
    assert!(runtime
        .get_session(&main.id)
        .unwrap()
        .unwrap()
        .owner_plugin
        .is_none());
    let workspace = Some(group.workspace_id.as_str());
    for (scope, owner, expected) in [
        (SessionScope::Main, None, &main.id),
        (SessionScope::Plugin, None, &member.id),
        (SessionScope::All, Some(PLUGIN), &member.id),
    ] {
        let sessions = runtime
            .list_sessions_scoped(workspace, scope, owner)
            .unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(&sessions[0].id, expected);
        let page = runtime
            .list_session_changes_scoped(0, 1, workspace, scope, owner)
            .unwrap();
        assert!(!page.has_more);
        assert_eq!(page.changes.len(), 1);
        assert_eq!(&page.changes[0].session_id, expected);
    }
    assert!(runtime
        .list_sessions_scoped(workspace, SessionScope::Plugin, Some("task-board"))
        .unwrap()
        .is_empty());
    turn.delta("归属核对完成");
    turn.complete();
    group
        .wait_main_stopped(|view| has_text(view, "归属核对完成"))
        .await;
    group.finish().await;
}

#[tokio::test]
async fn mcp_catalog_enforces_bot_only_targets_and_all_behavior_hints() {
    use ToolTarget::{Bots, Runners};
    let group = AgentGroup::start().await;
    let dir = &group.runtime.bot_tools;
    let bot_only = [
        "list_pending_controls",
        "list_pending_decisions",
        "respond_approval",
        "answer_question",
        "resolve_user_decision",
        "create_group",
        "update_group",
        "add_member",
        "remove_member",
        "rename_topic",
        "mark_topic_read",
    ];
    let runner_only = ["request_user_decision"];
    let read_only = [
        "list_groups",
        "list_runners",
        "list_topics",
        "get_group",
        "read_group_messages",
        "search_group_messages",
        "list_pending_controls",
        "list_pending_decisions",
    ];
    let destructive = [
        "update_member",
        "update_group",
        "remove_member",
        "archive_topic",
        "stop_member",
        "reset_member",
        "stop_group_relay",
    ];
    let open_world = ["post_group_message", "respond_approval"];
    let bot_tools = dir.list_for(Bots);
    let runner_tools = dir.list_for(Runners);
    assert_eq!(bot_tools.len(), 26);
    assert_eq!(runner_tools.len(), 16);
    for name in read_only
        .into_iter()
        .chain(destructive)
        .chain(open_world)
        .chain([
            "start_new_topic",
            "create_topic",
            "reopen_topic",
            "answer_question",
            "create_group",
            "add_member",
            "rename_topic",
            "mark_topic_read",
            "request_user_decision",
            "resolve_user_decision",
        ])
    {
        let key = format!("{PLUGIN}.{name}");
        for target in [Bots, Runners] {
            let tool = dir.get_for(target, &key);
            if target == Runners && bot_only.contains(&name) {
                assert!(!runner_tools.iter().any(|item| item.name == key), "{key}");
                assert!(tool.is_none(), "执行器不应取得 {key} 的调用句柄");
                continue;
            }
            if target == Bots && runner_only.contains(&name) {
                assert!(!bot_tools.iter().any(|item| item.name == key), "{key}");
                assert!(tool.is_none(), "Bot 不应取得 {key} 的调用句柄");
                continue;
            }
            let tool = tool.unwrap_or_else(|| panic!("{target:?} 缺少 {key}"));
            assert_eq!(
                json!(tool.annotations),
                json!({
                    "read_only_hint": read_only.contains(&name),
                    "destructive_hint": destructive.contains(&name) || open_world.contains(&name),
                    "idempotent_hint": read_only.contains(&name)
                        || matches!(
                            name,
                            "mark_topic_read" | "request_user_decision" | "resolve_user_decision"
                        ),
                    "open_world_hint": open_world.contains(&name),
                }),
                "{target:?} {key}"
            );
        }
    }
    let bot_events = dir.list_events_for(Bots);
    let mut bot_event_names: Vec<_> = bot_events.iter().map(|event| event.name.as_str()).collect();
    bot_event_names.sort_unstable();
    assert_eq!(
        bot_event_names,
        [
            "agent-group.control_required",
            "agent-group.decision_required"
        ]
    );
    for event in bot_events {
        assert_eq!(event.targets, vec![Bots], "{}", event.name);
        assert_eq!(
            event.input_schema.get("additionalProperties"),
            Some(&json!(false)),
            "{}",
            event.name
        );
        assert_eq!(
            event.payload_schema.get("additionalProperties"),
            Some(&json!(false)),
            "{}",
            event.name
        );
    }
    assert!(dir.list_events_for(Runners).is_empty());
    group.finish_with_dialogs(0).await;
}

#[tokio::test]
async fn bot_approves_and_answers_a_secret_question_without_disclosing_controls() {
    use ToolTarget::{Bots, Runners};
    let mut group = AgentGroup::start().await;
    let gid = group.create_group().await;
    let other = group
        .tool(
            Bots,
            "create_group",
            json!({"workspace_id":group.workspace_id,"name":"其他群"}),
        )
        .await;
    let update = json!({"group_id":gid,"member_name":"成员 A","permission_mode":"full_access"});
    let tool = group
        .runtime
        .bot_tools
        .get_for(Runners, "agent-group.update_member")
        .unwrap();
    for caller in [RUNNER, BOT] {
        let denied = (tool.call)(caller.into(), update.as_object().unwrap().clone()).await;
        assert!(
            matches!(denied,Err(ToolError::Execution(message)) if message.contains("permission_mode"))
        );
    }
    assert_ne!(
        group.group_state(&gid).await["members"][0]["permission_mode"],
        "full_access"
    );
    group.tool(Bots, "update_member", update).await;
    group
        .tool(
            Bots,
            "post_group_message",
            json!({"group_id":gid,"content":"@成员 A 准备发布"}),
        )
        .await;
    let turn = group.next_turn("成员 A").await;
    assert_eq!(turn.request.permission_mode, PermissionMode::FullAccess);
    let sid = turn.request.session_id.clone();
    let (tx, rx) = oneshot::channel();
    turn.steps.send(RunnerStep::Approve(tx)).unwrap();
    let pending = group.wait_control(&gid, "approval").await;
    assert_eq!(pending["control_id"], "write-review");
    assert_eq!(pending["session_id"], sid);
    assert_eq!(pending["detail"], "release.md");
    assert_eq!(pending["options"][0]["id"], "allow");
    let redacted = group
        .call_tool(Runners, "get_group", json!({"group_id":gid}))
        .await
        .unwrap();
    let redacted = format!("{redacted:?}");
    for hidden in ["write-review", "release.md", "确认写入发布说明", "允许一次"] {
        assert!(!redacted.contains(hidden));
    }
    let report = group
        .tool(Bots, "list_groups", json!({"only_attention":true}))
        .await;
    assert_eq!(report["groups"].as_array().unwrap().len(), 1);
    assert_eq!(report["groups"][0]["waiting_count"], 1);
    assert_eq!(report["groups"][0]["id"], gid);
    let approve = json!({
        "group_id":gid, "topic_id":pending["topic_id"], "session_id":sid,
        "approval_id":pending["control_id"], "option_id":"allow"
    });
    for (key, value) in [
        ("group_id", other["group"]["id"].clone()),
        ("topic_id", other["topic_id"].clone()),
        ("approval_id", json!("expired")),
        ("option_id", json!("invalid")),
    ] {
        let mut invalid = approve.clone();
        invalid[key] = value;
        assert!(
            matches!(
                group.call_tool(Bots, "respond_approval", invalid).await,
                Err(ToolError::Execution(_))
            ),
            "{key}"
        );
        assert!(group.runtime.pending_approval(&sid).is_some());
    }
    let accepted = group.tool(Bots, "respond_approval", approve.clone()).await;
    assert_eq!(accepted["responded"], true);
    assert_eq!(
        timeout(WAIT, rx).await.unwrap().unwrap(),
        ApprovalDecision::Selected("allow".into())
    );
    assert!(group
        .call_tool(Bots, "respond_approval", approve)
        .await
        .is_err());
    let (tx, rx) = oneshot::channel();
    turn.steps.send(RunnerStep::Ask(tx)).unwrap();
    let question = group.wait_control(&gid, "question").await;
    assert_eq!(question["questions"][0]["secret"], true);
    assert_eq!(question["session_id"], sid);
    let secret = "synthetic-answer-92743";
    let answer = json!({
        "group_id":gid, "session_id":sid, "question_id":question["control_id"],
        "answers":[{"id":"token","custom_text":secret}]
    });
    let mut invalid = answer.clone();
    invalid["answers"][0]["selected"] = json!(["invalid"]);
    let error = group
        .call_tool(Bots, "answer_question", invalid)
        .await
        .unwrap_err();
    assert!(matches!(&error,ToolError::Execution(message) if !message.contains(secret)));
    assert!(group.runtime.pending_question(&sid).is_some());
    let reply = group
        .call_tool(Bots, "answer_question", answer.clone())
        .await
        .unwrap();
    assert!(!format!("{reply:?}").contains(secret));
    assert_eq!(reply.structured.unwrap()["answered_count"], 1);
    assert_eq!(
        timeout(WAIT, rx).await.unwrap().unwrap(),
        UserQuestionResponse::Submitted(vec![UserQuestionAnswer {
            id: "token".into(),
            selected: vec![],
            custom_text: Some(secret.into())
        }])
    );
    let expired = group
        .call_tool(Bots, "answer_question", answer)
        .await
        .unwrap_err();
    assert!(!format!("{expired:?}").contains(secret));
    turn.delta("发布参数已确认");
    turn.complete();
    group
        .wait_main_stopped(|view| has_text(view, "发布参数已确认"))
        .await;
    assert_eq!(
        group.runtime.get_session(&sid).unwrap().unwrap().status,
        SessionStatus::Completed
    );
    assert_eq!(
        group.tool(Bots, "list_pending_controls", json!({})).await["controls"],
        json!([])
    );
    group.finish().await;
}

#[tokio::test]
async fn desktop_and_bot_cannot_both_resolve_the_same_approval() {
    let mut group = AgentGroup::start().await;
    let gid = group.create_group().await;
    group.send("@成员 A 核对审批").await;
    let turn = group.next_turn("成员 A").await;
    let (tx, rx) = oneshot::channel();
    turn.steps.send(RunnerStep::Approve(tx)).unwrap();
    let card = group.wait_control(&gid, "approval").await;
    let sid = turn.request.session_id.clone();
    let args = json!({
        "group_id":gid, "session_id":sid, "approval_id":card["control_id"],"option_id":"allow"
    });
    // 先让 Bot 请求入队，再从桌面使用的内核入口提交相反决定。
    let (bot, desktop) = tokio::join!(
        biased;
        group.call_tool(ToolTarget::Bots, "respond_approval", args),
        async {
            tokio::task::yield_now().await;
            group.runtime.respond_approval(&sid, "write-review", ApprovalDecision::Denied)
        }
    );
    assert_ne!(bot.is_ok(), desktop.is_ok());
    assert_eq!(
        timeout(WAIT, rx).await.unwrap().unwrap(),
        if desktop.is_ok() {
            ApprovalDecision::Denied
        } else {
            ApprovalDecision::Selected("allow".into())
        }
    );
    assert!(group
        .runtime
        .pending_approval(&turn.request.session_id)
        .is_none());
    turn.delta("单次审批完成");
    turn.complete();
    group
        .wait_main_stopped(|view| has_text(view, "单次审批完成"))
        .await;
    group.finish().await;
}

#[tokio::test]
async fn bot_manages_group_topics_and_members_and_filters_live_activity() {
    use ToolTarget::Bots;
    let mut group = AgentGroup::start().await;
    group
        .host
        .set_slot_visible(PLUGIN, MainView, false)
        .unwrap();
    let created = group
        .tool(
            Bots,
            "create_group",
            json!({
                "name":"待发布", "workspace_id":group.workspace_id,
                "members":[{
                    "display_name":"成员 A", "runner_id":RUNNER,
                    "model":"test-model", "thinking_level":"high"
                }]
            }),
        )
        .await;
    let gid = &created["group"]["id"];
    let tid = &created["topic_id"];
    let member = &created["members"][0];
    assert_eq!(member["display_name"], "成员 A");
    let updated = group
        .tool(
            Bots,
            "update_group",
            json!({
                "group_id":gid, "name":GROUP, "description":"发布巡检",
                "lead_member_id":member["id"]
            }),
        )
        .await;
    assert_eq!(updated["group"]["name"], GROUP);
    assert_eq!(updated["group"]["lead_member_id"], member["id"]);
    let renamed = group
        .tool(
            Bots,
            "rename_topic",
            json!({"group_id":gid,"topic_id":tid,"title":"部署"}),
        )
        .await;
    assert_eq!(renamed["topic"]["title"], "部署");
    let added = group
        .tool(
            Bots,
            "add_member",
            json!({
                "group_id":gid, "display_name":"成员 B", "runner_id":ALT_RUNNER,
                "model":"alt-model", "thinking_level":"low"
            }),
        )
        .await;
    assert_eq!(
        group.group_state(gid.as_str().unwrap()).await["members"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let removed = group
        .tool(
            Bots,
            "remove_member",
            json!({"group_id":gid,"member_name":"成员 B"}),
        )
        .await;
    assert_eq!(removed["member_id"], added["member"]["id"]);
    assert_eq!(removed["removed"], true);

    let lead_prompt = group
        .tool(
            Bots,
            "post_group_message",
            json!({"group_id":gid,"content":"@成员 A 同步准备状态"}),
        )
        .await;
    assert_eq!(lead_prompt["dispatches"][0]["delivery"], "started");
    let lead_turn = group.next_turn("成员 A").await;
    lead_turn.delta("已就绪，等待发布检查");
    lead_turn.complete();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let unread = loop {
        let found = group
            .tool(Bots, "list_groups", json!({"only_unread":true}))
            .await;
        if found["groups"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
        {
            break found;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "Lead 发言后未产生未读"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert_eq!(unread["groups"][0]["id"], *gid);
    assert_eq!(unread["groups"][0]["unread_count"], 1);
    assert_eq!(unread["groups"][0]["has_attention"], true);
    let attention = group
        .tool(Bots, "list_groups", json!({"only_attention":true}))
        .await;
    assert_eq!(attention["groups"][0]["id"], *gid);
    assert_eq!(attention["groups"][0]["unread_count"], 1);
    assert_eq!(
        group
            .tool(
                Bots,
                "mark_topic_read",
                json!({"group_id":gid,"topic_id":tid}),
            )
            .await["unread_count"],
        0
    );

    let post = group
        .tool(
            Bots,
            "post_group_message",
            json!({"group_id":gid,"content":"@成员 A 检查发布"}),
        )
        .await;
    let turn = group.next_turn("成员 A").await;
    assert_eq!(
        group
            .tool(Bots, "list_groups", json!({"only_unread":true}))
            .await["groups"],
        json!([])
    );
    let active = group
        .tool(Bots, "list_groups", json!({"only_active":true}))
        .await;
    let row = &active["groups"][0];
    assert_eq!(row["id"], *gid);
    assert_eq!(row["unread_count"], 0);
    assert_eq!(row["has_attention"], false);
    assert_eq!(row["active_topic_count"], 1);
    assert_eq!(row["running_count"], 1);
    assert_eq!(row["queued_count"], 0);
    assert_eq!(row["waiting_count"], 0);
    assert_eq!(row["stalled_count"], 0);
    assert_eq!(row["latest_message_id"], post["message"]["id"]);
    assert_eq!(row["last_message_preview"], "@成员 A 检查发布");
    assert_eq!(row["last_message_sender"], post["message"]["sender_name"]);
    assert_eq!(row["last_message_at_ms"], post["message"]["created_at_ms"]);
    let topics = group
        .tool(Bots, "list_topics", json!({"group_id":gid}))
        .await;
    assert_eq!(topics["active_topic_id"], *tid);
    let topic = &topics["topics"][0];
    assert_eq!(topic["title"], "部署");
    for key in [
        "running_count",
        "queued_count",
        "waiting_count",
        "stalled_count",
        "unread_count",
        "latest_message_id",
        "last_message_preview",
        "last_message_sender",
        "last_message_at_ms",
    ] {
        assert_eq!(topic[key], row[key], "{key}");
    }
    let since = row["last_activity_at_ms"].as_i64().unwrap();
    let unchanged = group
        .tool(Bots, "list_groups", json!({"updated_after_ms":since}))
        .await;
    assert_eq!(unchanged["groups"], json!([]));
    let queued = group
        .tool(
            Bots,
            "post_group_message",
            json!({"group_id":gid,"topic_id":tid,"content":"@成员 A 再核对一次"}),
        )
        .await;
    assert_eq!(queued["dispatches"][0]["delivery"], "queued");
    let changed = group
        .tool(Bots, "list_groups", json!({"updated_after_ms":since}))
        .await;
    assert_eq!(changed["groups"][0]["queued_count"], 1);
    assert_eq!(
        changed["groups"][0]["latest_message_id"],
        queued["message"]["id"]
    );
    let read = group
        .tool(
            Bots,
            "mark_topic_read",
            json!({"group_id":gid,"topic_id":tid}),
        )
        .await;
    assert_eq!(read["unread_count"], 0);
    for filter in ["only_attention", "only_unread"] {
        assert_eq!(
            group
                .tool(Bots, "list_groups", json!({(filter):true}))
                .await["groups"],
            json!([])
        );
    }
    assert_eq!(
        group
            .tool(Bots, "list_topics", json!({"group_id":gid}))
            .await["topics"][0]["unread_count"],
        0
    );

    let busy = group
        .call_tool(
            Bots,
            "update_member",
            json!({
                "group_id":gid,"member_id":member["id"],"permission_mode":"full_access"
            }),
        )
        .await;
    assert!(matches!(busy, Err(ToolError::Execution(_))));
    let mut remove = json!({"group_id":gid,"member_id":member["id"]});
    let rejected = group.call_tool(Bots, "remove_member", remove.clone()).await;
    assert!(matches!(rejected,Err(ToolError::Execution(message)) if message.contains("运行")));
    assert_eq!(
        group
            .runtime
            .get_session(&turn.request.session_id)
            .unwrap()
            .unwrap()
            .status,
        SessionStatus::Running
    );
    remove["force"] = json!(true);
    let forced = group.tool(Bots, "remove_member", remove).await;
    assert_eq!(forced["member_id"], member["id"]);
    assert_eq!(
        group.tool(Bots, "get_group", json!({"group_id":gid})).await["members"],
        json!([])
    );
    assert_eq!(
        group
            .tool(Bots, "list_groups", json!({"only_active":true}))
            .await["groups"],
        json!([])
    );
    group.no_turn().await;
    assert_eq!(
        group
            .runtime
            .get_session(&turn.request.session_id)
            .unwrap()
            .unwrap()
            .status,
        SessionStatus::Cancelled
    );
    group
        .tool(
            Bots,
            "update_group",
            json!({"group_id":gid,"archived":true}),
        )
        .await;
    assert_eq!(
        group.tool(Bots, "list_groups", json!({})).await["groups"],
        json!([])
    );
    let archived = group
        .tool(Bots, "list_groups", json!({"include_archived":true}))
        .await;
    assert_eq!(archived["groups"][0]["id"], *gid);
    group.finish_with_dialogs(0).await;
}

#[tokio::test]
async fn native_steer_splits_segments_and_keeps_wave_count_stable() {
    let mut group = AgentGroup::start_with_steer(true).await;
    let group_id = group.create_group().await;
    group.send("@成员 A 起草发布说明").await;
    let active = group.next_turn("成员 A").await;
    let session_id = active.request.session_id.clone();
    let request_id = active.request.request_id.clone();
    assert!(group
        .runtime
        .detect_runners()
        .into_iter()
        .any(|r| r.id == RUNNER && r.supports_steer));

    active.tool_call("读取", "CHANGELOG.md", "call-1", Some(true));
    active.delta("前段草稿 @成员 B");
    group
        .wait_main(|view| has_text(view, "前段草稿 @成员 B"))
        .await;

    group.type_draft("@成员 A ").await;
    let ready = group
        .wait_main(|view| {
            keyed(view, "composer-send").is_some_and(|btn| {
                btn["label"] == "插话"
                    && btn["tooltip"] == "插话（支持实时纠正）"
                    && btn["payload"]["delivery_mode"] == "steer"
            })
        })
        .await;
    let steer_button = keyed(&ready, "composer-send").unwrap();
    group
        .click_node(
            steer_button,
            MainView,
            Some(json!({"composer_input": "@成员 A 改用简洁要点"})),
        )
        .await;
    let accepted = active.accept_steer().await;
    assert!(accepted.prompt.contains("改用简洁要点"));

    let split = group
        .wait_main(|view| {
            let cards = message_cards(view);
            cards.len() == 4
                && cards[1]["source_turn"]["segment"] == 0
                && cards[3]["source_turn"]["segment"] == 1
                && cards[2]["blocks"]
                    .as_array()
                    .is_some_and(|blocks| blocks.iter().all(|b| b["kind"] != "status"))
        })
        .await;
    let cards = message_cards(&split);
    assert_eq!(cards.len(), 4);
    assert_eq!(cards[0]["role"], "user");
    assert_eq!(block(cards[0], "text")["text"], "@成员 A 起草发布说明");

    assert_eq!(cards[1]["role"], "assistant");
    assert_eq!(cards[1]["source_turn"]["session_id"], session_id);
    assert_eq!(cards[1]["source_turn"]["request_id"], request_id);
    assert_eq!(cards[1]["source_turn"]["segment"], 0);
    assert_eq!(block(cards[1], "turn_stream")["segment"], 0);
    assert!(cards[1]["sender"]["subtitle"]
        .as_str()
        .is_some_and(|s| s.contains("已接续插话")));
    assert!(!card_has_badge(cards[1], "生成中"));
    assert!(block(cards[1], "status").is_null());
    assert_eq!(block(cards[1], "markdown")["text"], "前段草稿 @成员 B");

    assert_eq!(cards[2]["role"], "user");
    assert_eq!(block(cards[2], "text")["text"], "@成员 A 改用简洁要点");
    assert!(block(cards[2], "status").is_null());

    assert_eq!(cards[3]["role"], "assistant");
    assert_eq!(cards[3]["source_turn"]["session_id"], session_id);
    assert_eq!(cards[3]["source_turn"]["request_id"], request_id);
    assert_eq!(cards[3]["source_turn"]["segment"], 1);
    assert_eq!(block(cards[3], "turn_stream")["segment"], 1);
    assert!(card_has_badge(cards[3], "生成中"));
    assert!(cards[3]["sender"]["subtitle"]
        .as_str()
        .is_none_or(|s| !s.contains("已接续插话")));

    let wave = find_node(&split, &|node| {
        node["key"]
            .as_str()
            .is_some_and(|key| key.starts_with("relay-wave-"))
    })
    .expect("应渲染波次进度条");
    assert!(find_node(wave, &|node| {
        node["kind"] == "badge" && node["label"] == "1 进行中"
    })
    .is_some());
    assert!(!wave.to_string().contains("已完成"));
    assert!(!wave.to_string().contains("2 进行中"));

    active.delta("续写要点完成");
    let streaming = group
        .wait_main(|view| {
            let cards = message_cards(view);
            cards.len() == 4
                && block(cards[3], "markdown")["text"] == "续写要点完成"
                && card_has_badge(cards[3], "生成中")
        })
        .await;
    let streaming_cards = message_cards(&streaming);
    assert_eq!(streaming_cards[3]["source_turn"]["request_id"], request_id);
    assert_eq!(streaming_cards[3]["source_turn"]["segment"], 1);

    active.complete();
    let done = group
        .wait_main_stopped(|view| {
            let cards = message_cards(view);
            cards.len() == 4 && !card_has_badge(cards[3], "生成中")
        })
        .await;
    let done_wave = find_node(&done, &|node| {
        node["key"]
            .as_str()
            .is_some_and(|key| key.starts_with("relay-wave-"))
    })
    .expect("完成后应保留波次进度条");
    assert!(has_text(done_wave, "· 1 已完成"));
    assert!(!done_wave.to_string().contains("进行中"));
    assert!(!done_wave.to_string().contains("2 已完成"));
    group.no_turn().await;

    let history = group
        .tool(
            ToolTarget::Bots,
            "read_group_messages",
            json!({"group_id": group_id}),
        )
        .await;
    let messages = history["messages"].as_array().unwrap();
    let member_segments: Vec<_> = messages
        .iter()
        .filter(|msg| msg["sender_type"] == "member" && msg["request_id"] == request_id)
        .collect();
    assert_eq!(member_segments.len(), 2);
    assert_eq!(member_segments[0]["turn_segment"], 0);
    assert_eq!(member_segments[0]["content"], "前段草稿 @成员 B");
    assert_eq!(member_segments[0]["steer_continued"], 1);
    assert_eq!(member_segments[1]["turn_segment"], 1);
    assert_eq!(member_segments[1]["content"], "续写要点完成");
    assert_eq!(member_segments[1]["steer_continued"], 0);
    group.finish().await;
}

#[tokio::test]
async fn native_steer_hides_empty_segment_and_dispatches_only_final_segment() {
    let mut group = AgentGroup::start_with_steer(true).await;
    let group_id = group.create_group().await;
    group.send("@成员 A 准备发布").await;
    let active = group.next_turn("成员 A").await;
    let request_id = active.request.request_id.clone();

    // 仅输出空白不应算作可见内容，插话切段时应隐藏空壳气泡。
    active.delta("   ");
    group.type_draft("@成员 A ").await;
    let ready = group
        .wait_main(|view| {
            keyed(view, "composer-send").is_some_and(|btn| {
                btn["label"] == "插话"
                    && btn["tooltip"] == "插话（支持实时纠正）"
                    && btn["payload"]["delivery_mode"] == "steer"
            })
        })
        .await;
    let steer_button = keyed(&ready, "composer-send").unwrap();
    group
        .click_node(
            steer_button,
            MainView,
            Some(json!({"composer_input": "@成员 A 改派给 B"})),
        )
        .await;
    let accepted = active.accept_steer().await;
    assert!(accepted.prompt.contains("改派给 B"));

    active.delta("@成员 B 请接手发布核验");
    let view = group
        .wait_main(|view| {
            let cards = message_cards(view);
            cards.len() == 3
                && block(cards[2], "markdown")["text"] == "@成员 B 请接手发布核验"
                && cards[1]["blocks"]
                    .as_array()
                    .is_some_and(|blocks| blocks.iter().all(|b| b["kind"] != "status"))
        })
        .await;
    let cards = message_cards(&view);
    assert_eq!(cards.len(), 3);
    assert_eq!(cards[0]["role"], "user");
    assert_eq!(block(cards[0], "text")["text"], "@成员 A 准备发布");
    assert_eq!(cards[1]["role"], "user");
    assert_eq!(block(cards[1], "text")["text"], "@成员 A 改派给 B");
    assert_eq!(cards[2]["role"], "assistant");
    assert_eq!(cards[2]["source_turn"]["request_id"], request_id);
    assert_eq!(cards[2]["source_turn"]["segment"], 1);
    assert_eq!(block(cards[2], "turn_stream")["segment"], 1);
    assert!(card_has_badge(cards[2], "生成中"));
    assert!(cards[2]["sender"]["subtitle"]
        .as_str()
        .is_none_or(|s| !s.contains("已接续插话")));

    active.complete();
    let delegated = group.next_turn("成员 B").await;
    assert!(delegated.request.prompt.contains("请接手发布核验"));
    delegated.delta("已核验完成");
    delegated.complete();
    group
        .wait_main_stopped(|view| has_text(view, "已核验完成"))
        .await;
    group.no_turn().await;

    let history = group
        .tool(
            ToolTarget::Bots,
            "read_group_messages",
            json!({"group_id": group_id}),
        )
        .await;
    let messages = history["messages"].as_array().unwrap();
    let member_a_messages: Vec<_> = messages
        .iter()
        .filter(|msg| msg["sender_type"] == "member" && msg["request_id"] == request_id)
        .collect();
    assert_eq!(member_a_messages.len(), 1);
    assert_eq!(member_a_messages[0]["turn_segment"], 1);
    assert_eq!(member_a_messages[0]["content"], "@成员 B 请接手发布核验");
    assert!(messages.iter().all(|msg| {
        !(msg["sender_type"] == "member"
            && msg["content"].as_str().is_some_and(|text| text.trim().is_empty()))
    }));
    let user_positions: Vec<_> = messages
        .iter()
        .enumerate()
        .filter_map(|(i, msg)| (msg["sender_type"] == "user").then_some(i))
        .collect();
    assert_eq!(user_positions, [0, 1]);
    group.finish().await;
}
