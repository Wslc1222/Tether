use std::{
    fs,
    sync::{mpsc, Arc},
    time::Duration,
};

use tether_core::{
    AccessMode, AgentRunner, CancellationToken, ImageAttachment, RunnerError, RunnerEvent,
    RunnerOutcome, RunnerRequest, SessionEventKind, SqliteStore, TetherRuntime,
};

use gpui_kit::{
    component::{Theme, ThemeMode},
    point, px, size, AppContext, EntityInputHandler, Focusable, MouseButton, TestAppContext,
    VisualTestContext,
};

use super::{thinking_label, DraftOptions, RunnerInfo, TetherWindow, View};
use crate::state::ConsoleState;

struct TestRunner(mpsc::Sender<RunnerRequest>);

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
            model_thinking_levels: Default::default(),
            supports_images: self.supports_images(),
        }
    }

    fn supports_images(&self) -> bool {
        true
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

#[gpui_kit::test]
fn submits_a_draft_as_a_new_session_and_its_first_prompt(cx: &mut TestAppContext) {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let (sent, calls) = mpsc::channel();
    let runner = Arc::new(TestRunner(sent));
    let runners = vec![runner.detect()];
    runtime.register_runner(runner);
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let image = ImageAttachment {
        path: directory.path().join("test.png"),
        mime_type: "image/png".into(),
        name: None,
    };
    fs::write(&image.path, b"\x89PNG\r\n\x1a\n").unwrap();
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
            view.collapsed_workspaces.insert(workspace.id.clone());
            view.begin_session(window, cx);
            let id = view.composer_id().unwrap().to_owned();
            let input = view.draft(&id, window, cx);
            assert!(input.read(cx).focus_handle(cx).is_focused(window));
            view.submit_prompt(window, cx);
            assert!(runtime.list_sessions().unwrap().is_empty());
            let draft = view.session_draft.as_mut().unwrap();
            draft.options.model = Some("test-model".into());
            draft.options.thinking_level = Some("high".into());
            input.update(cx, |input, cx| input.set_value(&text, window, cx));
            id
        })
        .unwrap();

    cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
    cx.simulate_keystrokes(handle.into(), "enter");

    handle
        .update(cx, |view, window, cx| {
            let row = view.state.active().unwrap();
            assert_eq!(row.session.title, "中文".repeat(30));
            assert_eq!(row.session.workspace_id, workspace.id);
            assert!(view.session_draft.is_none());
            assert!(!view.collapsed_workspaces.contains(&workspace.id));
            assert!(!view.drafts.contains_key(&draft_id));
            assert!(view.drafts[&row.session.id].read(cx).value().is_empty());

            view.begin_session(window, cx);
            let draft = view.session_draft.as_ref().unwrap();
            assert_eq!(draft.options.runner_id.as_deref(), Some("test-runner"));
            assert_eq!(draft.options.model.as_deref(), Some("test-model"));
            assert_eq!(draft.options.thinking_level.as_deref(), Some("high"));
            let id = draft.id.clone();
            view.draft_images.insert(id.clone(), vec![image.clone()]);

            view.submit_prompt(window, cx);

            assert_eq!(view.state.active().unwrap().session.title, "图片消息");
            assert!(!view.draft_images.contains_key(&id));
        })
        .unwrap();

    let sessions = runtime.list_sessions().unwrap();
    assert_eq!(sessions.len(), 2);
    // 两次发送在不同的工作线程上，按会话定位实际收到的请求。
    for _ in 0..2 {
        let request = calls.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(request.model.as_deref(), Some("test-model"));
        assert_eq!(request.thinking_level.as_deref(), Some("high"));
        let session = sessions
            .iter()
            .find(|session| session.id == request.session_id)
            .unwrap();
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
    let other_runner = RunnerInfo {
        id: "other".into(),
        display_name: "其他执行器".into(),
        detected_models: vec![],
        thinking_levels: vec!["low".into()],
        supports_images: false,
        ..runner.clone()
    };
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, true);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![runner, other_runner];
        view.runtime = Some(runtime);
        view.begin_session(window, cx);
        let draft = view.session_draft.as_mut().unwrap();
        draft.options.model = Some(model.into());
        draft.options.thinking_level = Some("high".into());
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
        let runner = visual.debug_bounds("CLI 执行器").unwrap();
        let model = visual.debug_bounds("模型").unwrap();
        let thinking = visual.debug_bounds("思考程度").unwrap();
        let send = visual.debug_bounds("composer-action").unwrap();
        assert!(workspace.left() >= card.left());
        assert!(workspace.right() <= runner.left());
        assert!(runner.right() <= model.left());
        assert!(model.right() <= thinking.left());
        assert!(thinking.right() <= send.left());
        assert!(send.right() <= card.right(), "{send:?} 超出 {card:?}");
    }

    let runner = visual.debug_bounds("CLI 执行器").unwrap();
    visual.simulate_mouse_down(runner.center(), MouseButton::Left, Default::default());
    visual.simulate_keystrokes("down down enter");
    handle
        .update(cx, |view, _, _| {
            let draft = view.session_draft.as_ref().unwrap();
            assert_eq!(draft.options.runner_id.as_deref(), Some("other"));
            assert_eq!(draft.options.model, None);
            assert_eq!(draft.options.thinking_level, None);
            assert!(!view.draft_runner(draft).unwrap().supports_images);
        })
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

    for keys in [Some("down down enter"), Some("escape"), None] {
        // 菜单打开前没有可恢复的焦点时，也必须主动聚焦当前草稿。
        handle
            .update(cx, |_, window, cx| window.blur(cx))
            .unwrap();
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let model = visual.debug_bounds("模型").unwrap();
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

    handle
        .update(cx, |_, window, cx| window.blur(cx))
        .unwrap();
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
fn composer_switches_models_clears_incompatible_effort_and_hides_fixed_options(
    cx: &mut TestAppContext,
) {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (sent, _) = mpsc::channel();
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
    let model = visual.debug_bounds("模型").unwrap();
    visual.simulate_mouse_down(model.center(), MouseButton::Left, Default::default());
    visual.simulate_keystrokes("down down down enter");
    handle
        .update(cx, |view, _, _| {
            let options = &view.session_draft.as_ref().unwrap().options;
            assert_eq!(options.model.as_deref(), Some("low-only"));
            assert_eq!(options.thinking_level, None);
        })
        .unwrap();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let thinking = visual.debug_bounds("思考程度").unwrap();
    visual.simulate_mouse_down(thinking.center(), MouseButton::Left, Default::default());
    visual.simulate_keystrokes("down down enter");
    handle
        .update(cx, |view, _, _| {
            let options = &view.session_draft.as_ref().unwrap().options;
            assert_eq!(options.thinking_level.as_deref(), Some("low"));
        })
        .unwrap();

    let session = runtime
        .create_session(
            &workspace.id,
            "test-runner",
            tether_core::SessionOrigin::Local,
            "空闲会话",
            Some("test-model".into()),
            Some("high".into()),
        )
        .unwrap();
    let id = session.id.clone();
    handle
        .update(cx, |view, window, cx| {
            view.state.upsert_session(session);
            view.select_session(&id, window, cx);
        })
        .unwrap();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    assert!(visual.debug_bounds("思考程度").is_some());
    let model = visual.debug_bounds("模型").unwrap();
    visual.simulate_mouse_down(model.center(), MouseButton::Left, Default::default());
    visual.simulate_keystrokes("down down down down enter");
    assert!(visual.debug_bounds("思考程度").is_none());
    let persisted = runtime.get_session(&id).unwrap().unwrap();
    assert_eq!(persisted.model.as_deref(), Some("fixed"));
    assert_eq!(persisted.thinking_level, None);
}

#[test]
fn switching_draft_runner_keeps_only_compatible_options() {
    let options = DraftOptions {
        runner_id: Some("previous".into()),
        model: Some("model".into()),
        thinking_level: Some("high".into()),
    };
    let mut runner = RunnerInfo {
        id: "next".into(),
        display_name: "另一个执行器".into(),
        binary_path: None,
        available: true,
        detected_models: vec!["other-model".into()],
        thinking_levels: vec!["high".into()],
        model_thinking_levels: Default::default(),
        supports_images: false,
    };
    let switched = options.for_runner(&runner);
    assert_eq!(switched.runner_id.as_deref(), Some("next"));
    assert_eq!(switched.model, None);
    assert_eq!(switched.thinking_level.as_deref(), Some("high"));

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
        (None, "思考 · 默认"),
        (Some("low"), "低"),
        (Some("medium"), "中"),
        (Some("high"), "高"),
        (Some("xhigh"), "极高"),
        (Some("max"), "最高"),
        (Some("ultra"), "极限"),
        (Some("minimal"), "minimal"),
    ] {
        assert_eq!(thinking_label(level), label);
    }
}
