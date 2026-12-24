use std::{
    fs,
    sync::{mpsc, Arc},
    time::Duration,
};

use tether_core::{
    AccessMode, AgentRunner, CancellationToken, RunnerError, RunnerEvent, RunnerOutcome,
    RunnerRequest, Session, SessionEventKind, SessionOrigin, SessionStatus, SqliteStore,
    TetherRuntime, Workspace,
};

use gpui_kit::{
    component::{Theme, ThemeMode},
    point, px, size, EntityInputHandler, Focusable, TestAppContext, VisualTestContext,
};

use super::{
    missing_composer_requirement, thinking_label, DraftOptions, RunnerInfo, TetherWindow, View,
};
use crate::state::ConsoleState;

pub(in crate::ui) struct TestRunner(pub(in crate::ui) mpsc::Sender<RunnerRequest>);

impl AgentRunner for TestRunner {
    fn id(&self) -> &'static str {
        "test-runner"
    }

    fn detect(&self) -> RunnerInfo {
        RunnerInfo {
            id: self.id().into(),
            display_name: "测试执行器".into(),
            binary_path: None,
            available: true,
            detected_models: vec!["test-model".into()],
            thinking_levels: vec!["high".into()],
            default_model: None,
            default_thinking_level: None,
            model_thinking_levels: Default::default(),
            supports_images: self.supports_images(),
            supports_steer: false,
            brand: None,
            ..RunnerInfo::default()
        }
    }

    fn supports_images(&self) -> bool {
        true
    }

    fn list_commands(
        &self,
        _: &std::path::Path,
        _: Option<&str>,
    ) -> Vec<tether_core::RunnerSlashCommand> {
        [
            (
                "code-review",
                "审查代码",
                "工作区",
                tether_core::RunnerSlashCommandKind::Skill,
            ),
            (
                "compact",
                "压缩上下文",
                "内置",
                tether_core::RunnerSlashCommandKind::Command,
            ),
        ]
        .into_iter()
        .map(
            |(name, description, source, kind)| tether_core::RunnerSlashCommand {
                name: name.into(),
                description: description.into(),
                source: source.into(),
                kind,
            },
        )
        .collect()
    }

    fn run(
        &self,
        request: RunnerRequest,
        _: &CancellationToken,
        _: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        self.0.send(request).unwrap();
        Ok(RunnerOutcome::Completed {
            summary: "完成".into(),
            changed_files: Vec::new(),
        })
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}

pub(crate) fn add_test_speed_tiers(info: &mut RunnerInfo) {
    info.service_tiers = [
        ("default", "标准", "默认速度与用量"),
        ("priority", "Fast", "更快的响应速度"),
    ]
    .map(|(id, label, description)| tether_core::ServiceTierOption {
        id: id.into(),
        label: label.into(),
        description: Some(description.into()),
    })
    .into();
    info.default_service_tier = Some("default".into());
}

#[gpui_kit::test]
fn submits_a_draft_as_a_new_session_and_its_first_prompt(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let (sent, calls) = mpsc::channel();
    let runner = Arc::new(TestRunner(sent));
    let mut info = runner.detect();
    info.default_model = Some("test-model".into());
    info.default_thinking_level = Some("high".into());
    add_test_speed_tiers(&mut info);
    let runners = vec![info];
    runtime.register_runner(runner);
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let group = runtime.create_workspace_group("项目分组").unwrap();
    runtime
        .move_workspace(&workspace.id, Some(&group.id), None)
        .unwrap();
    let image = runtime
        .stage_draft_image(b"image", "image/png", None)
        .unwrap();
    let draft_path = image.path.clone();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = runners;
        view.runtime = Some(runtime.clone());
        view
    });

    let first_line = "中文".repeat(35);
    let text = format!("  \n {first_line} \n后续正文");
    let draft_id = handle
        .update(cx, |view, window, cx| {
            view.toggle_workspace(&workspace.id);
            view.toggle_workspace_group(&group.id);
            view.begin_session(window, cx);
            let id = view.composer_id().unwrap().to_owned();
            let input = view.draft(&id, window, cx);
            assert!(input.read(cx).focus_handle(cx).is_focused(window));
            assert!(view.session_draft.as_ref().unwrap().options.model.is_none());
            input.update(cx, |input, cx| input.set_value(&text, window, cx));
            id
        })
        .unwrap();

    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let send = visual.debug_bounds("composer-action").unwrap();
    assert!(visual.debug_bounds("思考程度").is_none());
    visual.simulate_click(send.center(), Default::default());
    handle
        .update(cx, |view, _, _| assert!(view.toast.is_none()))
        .unwrap();
    visual.simulate_keystrokes("enter");
    handle
        .update(cx, |view, window, cx| {
            assert!(view.toast.take().is_some());
            view.submit_new_session(&text, window, cx);
            assert!(view.toast.take().is_some());
            assert!(runtime.list_sessions().unwrap().is_empty());
            assert_eq!(view.drafts[&draft_id].read(cx).value().as_ref(), text);
        })
        .unwrap();

    let capsule = visual.debug_bounds("model-picker").unwrap();
    visual.simulate_click(capsule.center(), Default::default());
    assert!(visual.debug_bounds("model-picker-runners").is_none());
    assert!(visual.debug_bounds("model-picker-options").is_some());
    handle
        .update(cx, |view, _, _| {
            assert!(view.model_picker.is_some());
            assert!(view
                .open_overlays
                .iter()
                .any(|key| key.starts_with("composer-model-picker/")));
        })
        .unwrap();
    let speed = visual.debug_bounds("model-picker-speed:priority").unwrap();
    visual.simulate_click(speed.center(), Default::default());
    assert!(visual.debug_bounds("model-picker-menu").is_some());
    let thinking = visual.debug_bounds("model-picker-thinking:high").unwrap();
    visual.simulate_click(thinking.center(), Default::default());
    assert!(visual.debug_bounds("model-picker-menu").is_none());
    handle
        .update(cx, |view, _, _| {
            assert!(view.open_overlays.is_empty());
            let draft = view.session_draft.as_ref().unwrap();
            assert_eq!(draft.options.model.as_deref(), Some("test-model"));
            assert_eq!(draft.options.thinking_level.as_deref(), Some("high"));
            assert_eq!(draft.options.service_tier.as_deref(), Some("priority"));
        })
        .unwrap();
    let send = visual.debug_bounds("composer-action").unwrap();
    visual.simulate_click(send.center(), Default::default());

    handle
        .update(cx, |view, window, cx| {
            let row = view.state.active().unwrap();
            assert!(view.draft_return_session.is_none());
            assert_eq!(row.session.title, "中文".repeat(30));
            assert_eq!(row.session.workspace_id, workspace.id);
            assert!(view.session_draft.is_none());
            assert!(!view.collapsed_workspaces.contains(&workspace.id));
            assert!(!view.collapsed_workspace_groups.contains(&group.id));
            assert_eq!(view.sidebar_collapse_preferences.load(), Default::default());
            assert!(!view.drafts.contains_key(&draft_id));
            assert!(view.drafts[&row.session.id].read(cx).value().is_empty());

            view.begin_session(window, cx);
            let draft = view.session_draft.as_ref().unwrap();
            assert_eq!(draft.options.runner_id.as_deref(), Some("test-runner"));
            assert_eq!(draft.options.model.as_deref(), Some("test-model"));
            assert_eq!(draft.options.thinking_level.as_deref(), Some("high"));
            assert_eq!(draft.options.service_tier.as_deref(), Some("priority"));
            let id = draft.id.clone();
            view.draft_images.insert(id.clone(), vec![image]);

            view.submit_prompt(window, cx);

            assert_eq!(view.state.active().unwrap().session.title, "图片消息");
            assert!(!view.draft_images.contains_key(&id));
        })
        .unwrap();

    cx.run_until_parked();
    assert!(!draft_path.exists());
    let sessions = runtime.list_sessions().unwrap();
    assert_eq!(sessions.len(), 2);
    // 两次发送在不同的工作线程上，按会话定位实际收到的请求。
    for _ in 0..2 {
        let request = calls.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(request.model.as_deref(), Some("test-model"));
        assert_eq!(request.thinking_level.as_deref(), Some("high"));
        assert_eq!(request.service_tier.as_deref(), Some("priority"));
        let session = sessions
            .iter()
            .find(|session| session.id == request.session_id)
            .unwrap();
        assert_eq!(session.service_tier.as_deref(), Some("priority"));
        let is_image = session.title == "图片消息";
        let expected_text = if is_image { "" } else { &text };
        assert_eq!(request.prompt, expected_text);
        let history = runtime.list_session_events(&session.id).unwrap();
        assert!(matches!(
            &history[0].kind,
            SessionEventKind::Prompt { text, images, .. }
                if text == expected_text && images == &request.images && images.len() == usize::from(is_image)
        ));
    }
}

#[gpui_kit::test]
fn composer_controls_fit_and_switch_runner_at_minimum_window_width(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let directory = tempfile::tempdir().unwrap();
    for name in ["一个名称很长的测试工作区", "另一个名称很长的测试工作区"]
    {
        let workspace = directory.path().join(name);
        fs::create_dir(&workspace).unwrap();
        runtime
            .add_workspace(workspace, AccessMode::ReadOnly)
            .unwrap();
    }
    let (sent, _) = mpsc::channel();
    let mut runner = TestRunner(sent).detect();
    let model = "test-a-very-long-model-name-for-the-composer-toolbar";
    runner.display_name = "测试一个名称很长的执行器".into();
    runner.detected_models = vec![model.into()];
    runner.default_model = Some(model.into());
    runner.default_thinking_level = Some("high".into());
    let other_runner = RunnerInfo {
        id: "other".into(),
        display_name: "其他执行器".into(),
        detected_models: vec![model.into()],
        thinking_levels: vec!["low".into()],
        default_model: None,
        default_thinking_level: None,
        supports_images: false,
        supports_steer: false,
        brand: None,
        ..runner.clone()
    };
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1208.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, true);
        view.load_test_right_panel(window, cx);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![runner, other_runner];
        view.runtime = Some(runtime);
        view.last_draft_options = Some(DraftOptions {
            runner_id: Some("test-runner".into()),
            model: Some(model.into()),
            thinking_level: Some("high".into()),
            service_tier: None,
        });
        view.begin_session(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        visual.update(|window, cx| {
            Theme::change(mode, None, cx);
            window.draw(cx).clear(cx);
        });
        let card = visual.debug_bounds("composer").unwrap();
        let workspace = visual.debug_bounds("工作区").unwrap();
        let capsule = visual.debug_bounds("model-picker").unwrap();
        let send = visual.debug_bounds("composer-action").unwrap();
        let attach = visual.debug_bounds("attach-images").unwrap();
        let permission = visual.debug_bounds("全局权限").unwrap();
        assert!(attach.left() >= card.left() && attach.right() < capsule.left());
        assert!(capsule.right() <= permission.left());
        assert!(permission.right() <= workspace.left());
        assert!(workspace.right() <= send.left());
        assert_eq!(send.size, size(px(30.), px(30.)));
        assert!(card.size.height >= px(98.));
        assert!(visual.debug_bounds("header-workspace").is_none());
        assert!(send.right() <= card.right(), "{send:?} 超出 {card:?}");
    }

    let capsule = visual.debug_bounds("model-picker").unwrap();
    visual.simulate_click(capsule.center(), Default::default());
    let runners = visual.debug_bounds("model-picker-runners").unwrap();
    let models = visual.debug_bounds("model-picker-models").unwrap();
    let options = visual.debug_bounds("model-picker-options").unwrap();
    let direction = if options.center().x < runners.center().x {
        assert!(options.right() <= models.left() && models.right() <= runners.left());
        "left"
    } else {
        assert!(runners.right() <= models.left() && models.right() <= options.left());
        "right"
    };
    assert!(runners.bottom() < capsule.top());
    visual.simulate_keystrokes(&format!("down {direction} enter"));
    handle
        .update(cx, |view, _, _| {
            let draft = view.session_draft.as_ref().unwrap();
            assert_eq!(draft.options.runner_id.as_deref(), Some("other"));
            assert_eq!(draft.options.model.as_deref(), Some(model));
            assert_eq!(draft.options.thinking_level.as_deref(), Some("low"));
            assert!(!view.draft_runner(draft).unwrap().supports_images);
            assert!(view.last_draft_options.as_ref() == Some(&draft.options));
        })
        .unwrap();

    let capsule = visual.debug_bounds("model-picker").unwrap();
    visual.simulate_click(capsule.center(), Default::default());
    handle
        .update(cx, |view, _, cx| {
            assert!(view.model_picker.is_some());
            view.state.runners.clear();
            cx.notify();
        })
        .unwrap();
    assert!(visual.debug_bounds("model-picker-menu").is_none());
    handle
        .update(cx, |view, _, _| assert!(view.open_overlays.is_empty()))
        .unwrap();
}

#[gpui_kit::test]
fn draft_composer_accepts_ime_after_model_menu_closes(cx: &mut TestAppContext) {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let directory = tempfile::tempdir().unwrap();
    runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (sent, _) = mpsc::channel();
    let runner = TestRunner(sent).detect();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![runner];
        view.runtime = Some(runtime);
        view.begin_session(window, cx);
        view
    });

    for keys in [Some("down enter"), Some("escape"), None] {
        // 菜单打开前没有可恢复的焦点时，也必须主动聚焦当前草稿。
        handle.update(cx, |_, window, cx| window.blur(cx)).unwrap();
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let model = visual.debug_bounds("model-picker").unwrap();
        visual.simulate_click(model.center(), Default::default());
        visual.update(|window, cx| {
            let root = window.root::<TetherWindow>().unwrap().unwrap();
            let view = root.read(cx);
            let input = &view.drafts[view.composer_id().unwrap()];
            assert!(window.focused(cx).is_some());
            assert!(!input.read(cx).focus_handle(cx).is_focused(window));
        });
        if let Some(keys) = keys {
            visual.simulate_keystrokes(keys);
        } else {
            visual.simulate_click(point(px(400.), px(130.)), Default::default());
        }

        handle
            .update(cx, |view, window, cx| {
                let draft = view.session_draft.as_ref().unwrap();
                assert_eq!(draft.options.model.as_deref(), Some("test-model"));
                view.drafts[&draft.id].update(cx, |input, cx| {
                    assert!(input.focus_handle(cx).is_focused(window));
                    input.replace_and_mark_text_in_range(None, "nihao", Some(5..5), window, cx);
                    assert_eq!(input.marked_text_range(window, cx), Some(0..5));
                    input.replace_text_in_range(None, "你好", window, cx);
                    assert_eq!(input.value(), "你好");
                    assert_eq!(input.marked_text_range(window, cx), None);
                    input.set_value("", window, cx);
                });
            })
            .unwrap();
    }

    handle.update(cx, |_, window, cx| window.blur(cx)).unwrap();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let card = visual.debug_bounds("composer").unwrap();
    visual.simulate_click(
        point(card.left() + px(5.), card.top() + px(5.)),
        Default::default(),
    );
    handle
        .update(cx, |view, window, cx| {
            let input = &view.drafts[view.composer_id().unwrap()];
            assert!(input.read(cx).focus_handle(cx).is_focused(window));
        })
        .unwrap();
}

#[gpui_kit::test]
fn composer_switches_to_compatible_defaults_and_persists_session_speed(cx: &mut TestAppContext) {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (sent, calls) = mpsc::channel();
    let runner = Arc::new(TestRunner(sent));
    let mut info = runner.detect();
    info.detected_models = vec!["test-model".into(), "low-only".into(), "fixed".into()];
    info.thinking_levels = vec!["high".into(), "low".into()];
    info.model_thinking_levels = [
        ("test-model".into(), vec!["high".into(), "low".into()]),
        ("low-only".into(), vec!["low".into()]),
        ("fixed".into(), vec![]),
    ]
    .into();
    add_test_speed_tiers(&mut info);
    info.model_service_tiers.insert("fixed".into(), vec![]);
    runtime.register_runner(runner);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![info];
        view.runtime = Some(runtime.clone());
        view.begin_session(window, cx);
        let draft = view.session_draft.as_mut().unwrap();
        draft.options.model = Some("test-model".into());
        draft.options.thinking_level = Some("high".into());
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let capsule = visual.debug_bounds("model-picker").unwrap();
    visual.simulate_click(capsule.center(), Default::default());
    let model = visual.debug_bounds("model-picker-model:low-only").unwrap();
    visual.simulate_click(model.center(), Default::default());
    assert!(visual.debug_bounds("model-picker-menu").is_none());
    handle
        .update(cx, |view, _, _| {
            let options = &view.session_draft.as_ref().unwrap().options;
            assert_eq!(options.model.as_deref(), Some("low-only"));
            assert_eq!(options.thinking_level.as_deref(), Some("low"));
            assert_eq!(options.service_tier.as_deref(), Some("default"));
        })
        .unwrap();

    let session = runtime
        .create_session(
            &workspace.id,
            "test-runner",
            SessionOrigin::Local,
            "空闲会话",
            None,
            None,
        )
        .unwrap();
    let id = session.id.clone();
    handle
        .update(cx, |view, window, cx| {
            view.state.upsert_session(session);
            view.select_session(&id, window, cx);
            view.drafts[&id].update(cx, |input, cx| input.set_value("继续", window, cx));
            view.submit_prompt(window, cx);
            assert!(view.toast.take().is_some());
            assert!(runtime.list_session_events(&id).unwrap().is_empty());
        })
        .unwrap();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let capsule = visual.debug_bounds("model-picker").unwrap();
    visual.simulate_click(capsule.center(), Default::default());
    assert!(visual.debug_bounds("model-picker-runners").is_none());
    let speed = visual.debug_bounds("model-picker-speed:priority").unwrap();
    visual.simulate_click(speed.center(), Default::default());
    assert!(visual.debug_bounds("model-picker-menu").is_some());
    let persisted = runtime.get_session(&id).unwrap().unwrap();
    assert_eq!(persisted.model.as_deref(), Some("test-model"));
    assert_eq!(persisted.service_tier.as_deref(), Some("priority"));

    let fixed = visual.debug_bounds("model-picker-model:fixed").unwrap();
    visual.simulate_mouse_move(fixed.center(), None, Default::default());
    visual.run_until_parked();
    visual.executor().advance_clock(Duration::from_millis(120));
    visual.run_until_parked();
    assert!(visual.debug_bounds("model-picker-options").is_none());
    visual.simulate_click(fixed.center(), Default::default());
    assert!(visual.debug_bounds("model-picker-menu").is_none());
    let persisted = runtime.get_session(&id).unwrap().unwrap();
    assert_eq!(persisted.model.as_deref(), Some("fixed"));
    assert_eq!(persisted.thinking_level, None);
    assert_eq!(persisted.service_tier, None);
    let send = visual.debug_bounds("composer-action").unwrap();
    visual.simulate_click(send.center(), Default::default());
    let request = calls.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(request.prompt, "继续");
    assert_eq!(request.model.as_deref(), Some("fixed"));
    assert_eq!(request.thinking_level, None);
    handle
        .update(cx, |view, window, cx| {
            view.begin_session(window, cx);
            let draft = view.session_draft.as_ref().unwrap();
            assert_eq!(draft.options.model.as_deref(), Some("fixed"));
            assert_eq!(draft.options.thinking_level, None);
        })
        .unwrap();
}

#[test]
fn switching_draft_runner_keeps_only_compatible_options() {
    let options = DraftOptions {
        runner_id: Some("previous".into()),
        model: Some("model".into()),
        thinking_level: Some("high".into()),
        service_tier: Some("priority".into()),
    };
    let mut runner = RunnerInfo {
        id: "next".into(),
        display_name: "另一个执行器".into(),
        binary_path: None,
        available: true,
        detected_models: vec!["other-model".into()],
        thinking_levels: vec!["high".into()],
        default_model: None,
        default_thinking_level: None,
        model_thinking_levels: Default::default(),
        supports_images: false,
        supports_steer: false,
        brand: None,
        ..RunnerInfo::default()
    };
    let switched = options.for_runner(&runner);
    assert_eq!(switched.runner_id.as_deref(), Some("next"));
    assert_eq!(switched.model, None);
    assert_eq!(switched.thinking_level, None);

    runner.detected_models = vec!["model".into()];
    runner
        .model_thinking_levels
        .insert("model".into(), vec!["max".into()]);
    let switched = options.for_runner(&runner);
    assert_eq!(switched.model.as_deref(), Some("model"));
    assert_eq!(switched.thinking_level, None);
}

#[test]
fn displays_compact_thinking_labels_and_preserves_new_values() {
    for (level, label) in [
        ("low", "低"),
        ("medium", "中"),
        ("high", "高"),
        ("xhigh", "极高"),
        ("max", "最高"),
        ("ultra", "极限"),
        ("minimal", "minimal"),
    ] {
        assert_eq!(thinking_label(level), label);
    }
}

#[test]
fn composer_requires_available_runner_and_compatible_options() {
    let (sent, _) = mpsc::channel();
    let mut runner = TestRunner(sent).detect();
    runner.detected_models.push("fixed".into());
    runner.model_thinking_levels.insert("fixed".into(), vec![]);
    assert_eq!(
        missing_composer_requirement(None, None, None, true),
        Some("暂无可用执行器")
    );
    for (model, level, expected) in [
        (None, None, Some("请先选择模型")),
        (Some("unknown"), Some("high"), Some("请先选择模型")),
        (Some("test-model"), None, Some("请先选择思考程度")),
        (Some("test-model"), Some("low"), Some("请先选择思考程度")),
        (Some("test-model"), Some("high"), None),
        (Some("fixed"), None, None),
    ] {
        assert_eq!(
            missing_composer_requirement(Some(&runner), model, level, true),
            expected
        );
    }
}

#[gpui_kit::test]
fn initializes_draft_from_most_recent_updated_local_session_with_a_model(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let store = SqliteStore::open_in_memory().unwrap();
    let (sent, _) = mpsc::channel();
    let mut runner = TestRunner(sent).detect();
    runner.detected_models.push("newer-model".into());
    let workspace = Workspace {
        id: "test-workspace".into(),
        name: "测试工作区".into(),
        path: directory.path().to_owned(),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
        group_id: None,
        sort_order: 0,
    };
    store.create_workspace(&workspace).unwrap();
    for (id, origin, model, created, updated) in [
        (
            "recently-updated",
            SessionOrigin::Local,
            Some("test-model"),
            1,
            4,
        ),
        (
            "recently-created",
            SessionOrigin::Local,
            Some("newer-model"),
            2,
            2,
        ),
        ("no-model", SessionOrigin::Local, None, 5, 5),
        (
            "remote",
            SessionOrigin::Bot {
                bot_id: "test-bot".into(),
            },
            Some("newer-model"),
            6,
            6,
        ),
    ] {
        store
            .create_session(&Session {
                id: id.into(),
                title: id.into(),
                workspace_id: workspace.id.clone(),
                runner_id: runner.id.clone(),
                title_customized: false,
                has_bot_prompt: matches!(origin, SessionOrigin::Bot { .. }),
                owner_plugin: None,
                origin,
                status: SessionStatus::Idle,
                external_session_id: None,
                model: model.map(str::to_owned),
                thinking_level: Some("high".into()),
                service_tier: None,
                permission_mode: None,
                unread: false,
                created_at_ms: created,
                updated_at_ms: updated,
                last_attention_at_ms: None,
            })
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![runner];
        view.runtime = Some(runtime);
        view.begin_session(window, cx);
        view
    });
    handle
        .update(cx, |view, _, _| {
            let options = &view.session_draft.as_ref().unwrap().options;
            assert_eq!(options.runner_id.as_deref(), Some("test-runner"));
            assert_eq!(options.model.as_deref(), Some("test-model"));
            assert_eq!(options.thinking_level.as_deref(), Some("high"));
        })
        .unwrap();
}

#[gpui_kit::test]
fn sidebar_drafts_keep_text_images_and_submission_in_their_workspace(cx: &mut TestAppContext) {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let (sent, calls) = mpsc::channel();
    let runner = Arc::new(TestRunner(sent));
    let info = runner.detect();
    runtime.register_runner(runner);
    let root = tempfile::tempdir().unwrap();
    let [a, b] = ["A", "B"].map(|name| {
        let path = root.path().join(name);
        fs::create_dir(&path).unwrap();
        let ws = runtime.add_workspace(path, AccessMode::ReadOnly).unwrap();
        runtime
            .create_session(
                &ws.id,
                "test-runner",
                SessionOrigin::Local,
                name,
                Some("test-model".into()),
                Some("high".into()),
            )
            .unwrap()
    });
    let image = runtime
        .stage_draft_image(b"image", "image/png", Some("A.png".into()))
        .unwrap();
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1100.), px(650.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![info];
        view.runtime = Some(runtime.clone());
        view.select_session(&b.id, window, cx);
        view.select_session(&a.id, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let click = |visual: &mut VisualTestContext, selector: &'static str| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let center = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_click(center, Default::default());
    };
    let row_a = format!("session-row:{}", a.id).leak();
    let row_b = format!("session-row:{}", b.id).leak();
    click(&mut visual, "new-session");
    visual.simulate_input("QA draft for A");
    let draft_a = handle
        .update(&mut visual, |view, _, _| {
            let draft = view.session_draft.as_ref().unwrap();
            assert_eq!(draft.workspace_id, a.workspace_id);
            view.draft_images
                .insert(draft.id.clone(), vec![image.clone()]);
            draft.id.clone()
        })
        .unwrap();

    click(&mut visual, row_b);
    click(&mut visual, "new-session");
    let draft_b = handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(
                std::iter::once(tether_core::RuntimeEvent::WorkspaceChanged),
                window,
                cx,
            );
            let draft = view.session_draft.as_ref().unwrap();
            assert_eq!(draft.workspace_id, b.workspace_id);
            assert_ne!(draft.id, draft_a);
            assert!(view.drafts[&draft.id].read(cx).value().is_empty());
            assert!(!view.draft_images.contains_key(&draft.id));
            draft.id.clone()
        })
        .unwrap();
    visual.simulate_input("QA draft for B");
    let image_b = runtime
        .stage_draft_image(b"image", "image/png", Some("B.png".into()))
        .unwrap();
    handle
        .update(&mut visual, |view, _, _| {
            view.draft_images
                .insert(draft_b.clone(), vec![image_b.clone()]);
        })
        .unwrap();
    click(&mut visual, row_a);
    click(&mut visual, "new-session");
    handle
        .update(&mut visual, |view, window, cx| {
            assert_eq!(view.composer_id(), Some(draft_a.as_str()));
            assert_eq!(
                view.drafts[&draft_a].read(cx).value().as_ref(),
                "QA draft for A"
            );
            assert!(Arc::ptr_eq(&view.draft_images[&draft_a][0], &image));
            view.submit_prompt(window, cx);
            assert!(!view.drafts.contains_key(&draft_a));
            assert!(!view.draft_images.contains_key(&draft_a));
            assert!(!view.parked_drafts.contains_key(&a.workspace_id));
            assert_eq!(
                view.state.active().unwrap().session.workspace_id,
                a.workspace_id
            );
        })
        .unwrap();
    visual.run_until_parked();
    let call = calls.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(
        call.workspace_path,
        root.path().join("A").canonicalize().unwrap()
    );
    assert_eq!(call.prompt, "QA draft for A");
    assert_ne!(call.images[0].path, image.path);
    assert_eq!(fs::read(&call.images[0].path).unwrap(), b"image");
    click(&mut visual, row_b);
    click(&mut visual, "new-session");
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx);
            assert_eq!(view.composer_id(), Some(draft_b.as_str()));
            assert_eq!(
                view.drafts[&draft_b].read(cx).value().as_ref(),
                "QA draft for B"
            );
            assert!(Arc::ptr_eq(&view.draft_images[&draft_b][0], &image_b));
        })
        .unwrap();
    click(&mut visual, format!("plugin-tab-close:{draft_b}").leak());
    handle
        .read_with(&visual, |view, _| {
            assert!(view.session_draft.is_none());
            assert_eq!(view.state.active().unwrap().session.id, b.id);
            assert!(!view.parked_drafts.contains_key(&b.workspace_id));
            assert!(!view.drafts.contains_key(&draft_b));
            assert!(!view.draft_images.contains_key(&draft_b));
        })
        .unwrap();
}

#[gpui_kit::test]
fn submitting_images_preserves_later_edits_and_session_deletion_releases_both_copies(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let runtime = Arc::new(
        TetherRuntime::new(
            SqliteStore::open_in_memory_with_attachments(root.path().join("attachments")).unwrap(),
        )
        .unwrap(),
    );
    let (sent, requests) = mpsc::channel();
    let runner = Arc::new(TestRunner(sent));
    let info = runner.detect();
    runtime.register_runner(runner);
    let workspace = runtime
        .add_workspace(root.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "test-runner",
            SessionOrigin::Local,
            "测试",
            Some("test-model".into()),
            Some("high".into()),
        )
        .unwrap();
    let id = session.id.clone();
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(960.), px(600.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![info];
        view.runtime = Some(runtime.clone());
        view.restore_startup_session(window, cx);
        view.draft(&id, window, cx);
        view
    });
    let (first, later) = handle
        .update(cx, |view, window, cx| {
            let first = crate::attachments::AttachmentSource::Bytes(b"\x89PNG\r\n\x1a\n".to_vec())
                .save(&runtime)
                .unwrap();
            let later = runtime
                .stage_draft_image(b"later", "image/png", None)
                .unwrap();
            let paths = (first.path.clone(), later.path.clone());
            view.draft_images.insert(id.clone(), vec![first]);
            view.submit_prompt(window, cx);
            view.draft_images.get_mut(&id).unwrap().push(later);
            view.drafts[&id].update(cx, |input, cx| input.set_value("下一条", window, cx));
            paths
        })
        .unwrap();
    cx.run_until_parked();
    let request = requests.recv_timeout(Duration::from_secs(3)).unwrap();
    let owned = &request.images[0].path;
    assert!(!first.exists() && later.exists() && owned.exists());
    handle
        .update(cx, |view, _, cx| {
            assert_eq!(view.drafts[&id].read(cx).value().as_str(), "下一条");
            assert_eq!(view.draft_images[&id].len(), 1);
        })
        .unwrap();
    loop {
        if matches!(events.recv_timeout(Duration::from_secs(3)).unwrap(),tether_core::RuntimeEvent::SessionUpserted(s) if s.status==SessionStatus::Completed)
        {
            break;
        }
    }
    runtime.delete_session(&id).unwrap();
    handle
        .update(cx, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx)
        })
        .unwrap();
    assert!(!later.exists() && !owned.parent().unwrap().exists());
}
