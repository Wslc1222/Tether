use std::sync::{mpsc, Arc};

use gpui_kit::{
    base::test_support::snapshots, point, px, size, EntityInputHandler, Focusable, TestAppContext,
    VisualTestContext, Window,
};
use tether_core::{
    is_local_prompt_sender, AccessMode, AgentRunner, RuntimeEvent, Session, SessionOrigin,
    SessionStatus, SqliteStore, TetherRuntime, Workspace,
};

use super::{
    collapsed_prompt_excerpt, recent_session_events, session_turn_starts, tool_call_run,
    workspace_session_limit, SessionEvent, SessionEventKind, TetherWindow, View, SESSION_TURN_PAGE,
    WORKSPACE_SESSION_PAGE,
};
use crate::{icons::has_runner_icon, state::ConsoleState, ui::new_session::tests::TestRunner};

#[gpui_kit::test]
fn session_badges_show_brain_activity_and_only_display_the_explicit_model(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    let workspace = Workspace {
        id: "work".into(),
        name: "项目".into(),
        path: std::env::temp_dir(),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
    };
    store.create_workspace(&workspace).unwrap();
    let runtime = Arc::new(TetherRuntime::with_default_runners(store).unwrap());
    let (runner_id, _) = runtime.runner_brands().into_iter().next().unwrap();
    let (sent, _) = mpsc::channel();
    let mut runner = TestRunner(sent).detect();
    runner.id = runner_id.clone();
    let session = runtime
        .create_session(
            &workspace.id,
            &runner_id,
            SessionOrigin::Local,
            "本地会话",
            None,
            None,
        )
        .unwrap();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        assert!(view.state.runner_brand(&runner_id).is_some());
        assert!(has_runner_icon(&runner_id));
        assert_eq!(view.session_badge_label(&session), runner_id);
        view.state
            .apply_event(
                &runtime,
                RuntimeEvent::RunnerListUpdated(vec![runner]),
                true,
            )
            .unwrap();
        assert_eq!(view.session_badge_label(&session), "测试执行器");
        view.runtime = Some(runtime.clone());
        view.draft(&session.id, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let sidebar_icons: &'static str = format!("session-icons:{}", session.id).leak();
    let widths = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        (
            visual.debug_bounds(sidebar_icons).unwrap().size.width,
            visual.debug_bounds("session-metadata").unwrap().size.width,
        )
    };
    assert_eq!(widths(&mut visual), (px(13.5), px(29.5)));

    handle
        .update(&mut visual, |view, _, cx| {
            let event = SessionEvent {
                id: "prompt".into(),
                session_id: session.id.clone(),
                request_id: None,
                timestamp_ms: session.updated_at_ms,
                kind: SessionEventKind::Prompt {
                    sender: "brain-x".into(),
                    text: "继续".into(),
                    images: Vec::new(),
                },
            };
            view.state
                .apply_event(&runtime, RuntimeEvent::SessionEventAppended(event), true)
                .unwrap();
            assert_eq!(
                view.session_badge_label(&view.state.active().unwrap().session),
                "包含大脑指令 · 测试执行器"
            );
            cx.notify();
        })
        .unwrap();
    assert_eq!(widths(&mut visual), (px(33.), px(49.)));

    handle
        .update(&mut visual, |view, _, cx| {
            view.state.active_mut().unwrap().session.model = Some("long-model-".repeat(20));
            cx.notify();
        })
        .unwrap();
    let (sidebar_width, metadata_width) = widths(&mut visual);
    assert_eq!(sidebar_width, px(33.));
    assert!(metadata_width > px(49.) && metadata_width <= px(220.));
}

#[gpui_kit::test]
fn sidebar_session_actions_copy_ids_and_restore_composer(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "项目".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
        })
        .unwrap();
    for (id, external_id, unread) in [
        ("current", None, false),
        ("other", Some("cli:原生/42"), true),
    ] {
        store
            .create_session(&Session {
                id: id.into(),
                title: "侧栏会话标题".repeat(6),
                workspace_id: "work".into(),
                runner_id: "test-runner".into(),
                has_brain_prompt: false,
                origin: SessionOrigin::Local,
                status: SessionStatus::Completed,
                external_session_id: external_id.map(str::to_owned),
                model: None,
                thinking_level: None,
                unread,
                created_at_ms: 0,
                updated_at_ms: 0,
            })
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.select(&runtime, "current").unwrap();
        view.runtime = Some(runtime);
        view.focus_composer(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let redraw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    let find = |window: &Window, label: &str| {
        snapshots(window)
            .into_iter()
            .find(|element| element.label() == Some(label) && element.visible())
    };
    redraw(&mut visual);
    let other = visual.debug_bounds("session-row:other").unwrap();
    let current = visual.debug_bounds("session-row:current").unwrap();
    let actions = "session-actions:other";
    assert!(visual.debug_bounds(actions).is_none());
    let other_label = format!("{} · test-runner · 已完成，未读", "侧栏会话标题".repeat(6));
    let title_width = |visual: &mut VisualTestContext| {
        visual.update(|window, _| find(window, &other_label).unwrap().bounds().size.width)
    };
    let full_width = title_width(&mut visual);

    for (label, expected, toast) in [
        ("复制会话 ID", "other", "已复制会话 ID，关闭提示"),
        (
            "复制 CLI 原生 ID",
            "cli:原生/42",
            "已复制 CLI 原生 ID，关闭提示",
        ),
    ] {
        visual.simulate_mouse_move(other.center(), None, Default::default());
        let trigger = visual.debug_bounds(actions).unwrap();
        assert!(full_width - title_width(&mut visual) >= trigger.size.width);
        visual.simulate_click(trigger.center(), Default::default());
        let item = visual.update(|window, _| {
            assert!(find(window, "复制会话 ID").is_some());
            assert!(find(window, "复制 CLI 原生 ID").is_some());
            find(window, label).unwrap().bounds().center()
        });
        assert!(!other.contains(&item));
        visual.simulate_mouse_move(item, None, Default::default());
        assert_eq!(visual.debug_bounds(actions), Some(trigger));
        visual.simulate_click(item, Default::default());
        assert!(visual.debug_bounds(actions).is_none());
        assert_eq!(title_width(&mut visual), full_width);
        handle
            .update(&mut visual, |view, window, cx| {
                assert_eq!(view.state.active().unwrap().session.id, "current");
                assert!(view
                    .state
                    .sessions
                    .iter()
                    .any(|row| { row.session.id == "other" && row.session.unread }));
                assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), expected);
                assert!(find(window, toast).is_some());
                assert!(view.drafts["current"]
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window));
            })
            .unwrap();
    }

    for (external_id, escape) in [(None, true), (Some(String::new()), false)] {
        handle
            .update(&mut visual, |view, window, cx| {
                view.state.active_mut().unwrap().session.external_session_id = external_id;
                window.blur(cx);
                cx.notify();
            })
            .unwrap();
        redraw(&mut visual);
        visual.simulate_mouse_move(current.center(), None, Default::default());
        let trigger = visual.debug_bounds("session-actions:current").unwrap();
        visual.simulate_click(trigger.center(), Default::default());
        visual.update(|window, _| {
            assert!(find(window, "复制会话 ID").is_some());
            assert!(find(window, "复制 CLI 原生 ID").is_none());
        });
        if escape {
            visual.simulate_keystrokes("escape");
        } else {
            visual.simulate_click(point(px(400.), px(130.)), Default::default());
        }
        assert!(visual.update(|window, _| find(window, "复制会话 ID").is_none()));
        visual.simulate_input("x");
        handle
            .update(&mut visual, |view, window, cx| {
                view.drafts["current"].update(cx, |input, cx| {
                    assert!(input.focus_handle(cx).is_focused(window));
                    assert_eq!(input.value(), "x");
                    input.set_value("", window, cx);
                    input.replace_and_mark_text_in_range(None, "nihao", Some(5..5), window, cx);
                    assert_eq!(input.marked_text_range(window, cx), Some(0..5));
                    input.replace_text_in_range(None, "你好", window, cx);
                    assert_eq!(input.value(), "你好");
                    assert!(input.marked_text_range(window, cx).is_none());
                    input.set_value("", window, cx);
                });
            })
            .unwrap();
        visual.simulate_mouse_move(point(px(400.), px(130.)), None, Default::default());
    }
}

#[test]
fn workspace_pages_include_the_selected_session() {
    assert_eq!(WORKSPACE_SESSION_PAGE, 5);
    assert_eq!(workspace_session_limit(WORKSPACE_SESSION_PAGE, None), 5);
    for (index, expected) in [(0, 5), (4, 5), (5, 10), (9, 10), (10, 15)] {
        assert_eq!(
            workspace_session_limit(WORKSPACE_SESSION_PAGE, Some(index)),
            expected,
        );
    }
    assert_eq!(workspace_session_limit(10, Some(2)), 10);
}

#[gpui_kit::test]
fn collapsing_a_workspace_resets_its_session_page(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Command, false)
    });
    handle
        .update(cx, |view, _, _| {
            view.workspace_session_limits.insert("a".into(), 15);
            view.workspace_session_limits.insert("b".into(), 10);

            view.toggle_workspace("a");
            assert!(view.collapsed_workspaces.contains("a"));
            assert!(!view.workspace_session_limits.contains_key("a"));

            view.toggle_workspace("a");
            assert!(!view.collapsed_workspaces.contains("a"));
            assert!(!view.workspace_session_limits.contains_key("a"));
            assert_eq!(view.workspace_session_limits["b"], 10);
        })
        .unwrap();
}

#[test]
fn timeline_groups_events_at_prompts_and_shows_the_latest_five_turns() {
    let prompt = || SessionEventKind::Prompt {
        sender: "你".into(),
        text: "继续".into(),
        images: Vec::new(),
    };
    let events: Vec<_> = [
        SessionEventKind::ThoughtDelta {
            text: "准备".into(),
        },
        SessionEventKind::Cancelled,
        prompt(),
        SessionEventKind::ThoughtDelta {
            text: "思考".into(),
        },
        SessionEventKind::ToolCall {
            tool_name: "读取文件".into(),
            summary: String::new(),
            ok: Some(true),
        },
        SessionEventKind::AssistantDelta {
            text: "回答".into(),
        },
        SessionEventKind::Completed {
            summary: "完成".into(),
            changed_files: Vec::new(),
        },
        prompt(),
        SessionEventKind::Failed {
            message: "失败".into(),
        },
        prompt(),
        SessionEventKind::Cancelled,
        prompt(),
        prompt(),
        prompt(),
        prompt(),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, kind)| SessionEvent {
        id: index.to_string(),
        session_id: "session".into(),
        request_id: None,
        timestamp_ms: 0,
        kind,
    })
    .collect();

    assert_eq!(session_turn_starts(&events), [0, 2, 7, 9, 11, 12, 13, 14]);
    assert_eq!(SESSION_TURN_PAGE, 5);
    let (visible, remaining) = recent_session_events(&events, SESSION_TURN_PAGE);
    assert_eq!(remaining, 3);
    assert_eq!(visible.first().unwrap().id, "9");
    assert_eq!(visible.last().unwrap().id, "14");

    let (visible, remaining) = recent_session_events(&events, 2 * SESSION_TURN_PAGE);
    assert_eq!(remaining, 0);
    assert_eq!(visible.len(), events.len());
    assert_eq!(
        recent_session_events(&events[..2], SESSION_TURN_PAGE)
            .0
            .len(),
        2
    );
    let (visible, remaining) = recent_session_events(&[], SESSION_TURN_PAGE);
    assert!(visible.is_empty());
    assert_eq!(remaining, 0);
}

#[test]
fn distinguishes_local_prompt_senders_from_remote_brain_ids() {
    for sender in [
        "你",
        "本地",
        "local",
        "user",
        " \t本地\n",
        " UsEr ",
        "LOCAL",
        "",
    ] {
        assert!(is_local_prompt_sender(sender), "{sender:?}");
    }
    for sender in ["remote-brain", "custom-adapter", "本地大脑"] {
        assert!(!is_local_prompt_sender(sender), "{sender:?}");
    }
}

#[test]
fn tool_runs_follow_request_and_timeline_boundaries() {
    let event = |id: &str, request: Option<&str>, kind| SessionEvent {
        id: id.into(),
        session_id: "session".into(),
        request_id: request.map(str::to_owned),
        timestamp_ms: 0,
        kind,
    };
    let tool = |id, request, name: &str, summary: &str, ok| {
        event(
            id,
            request,
            SessionEventKind::ToolCall {
                tool_name: name.into(),
                summary: summary.into(),
                ok,
            },
        )
    };
    let events = [
        tool("read", Some("first"), "读取", "README.md", Some(true)),
        tool("check", Some("first"), "检查", "cargo check", Some(false)),
        tool("list", Some("first"), "列出", "src", None),
        tool("test", Some("first"), "测试", "cargo test", None),
        event(
            "reply",
            Some("first"),
            SessionEventKind::AssistantDelta {
                text: "回答".into(),
            },
        ),
        tool("inspect", Some("first"), "查看", "Cargo.toml", Some(true)),
        event(
            "thought",
            Some("first"),
            SessionEventKind::ThoughtDelta {
                text: "思考".into(),
            },
        ),
        tool("build", Some("first"), "构建", "cargo build", Some(true)),
        tool("next", Some("second"), "读取", "AGENTS.md", Some(true)),
        tool("legacy-a", None, "读取", "a", Some(true)),
        tool("legacy-b", None, "读取", "b", Some(true)),
    ];
    let run = tool_call_run(&events).unwrap();
    assert_eq!(
        run.events
            .iter()
            .map(|event| event.id.as_str())
            .collect::<Vec<_>>(),
        ["read", "check", "list", "test"]
    );
    assert_eq!((run.completed, run.failed), (2, 1));
    assert_eq!(run.events.len() - run.completed, 2);
    assert_eq!(run.latest_running, Some(("测试", "cargo test")));

    for index in [4, 6] {
        assert!(tool_call_run(&events[index..]).is_none());
    }
    for (index, id) in [(5, "inspect"), (7, "build"), (8, "next"), (9, "legacy-a")] {
        let run = tool_call_run(&events[index..]).unwrap();
        assert_eq!(run.events.len(), 1);
        assert_eq!(run.events[0].id, id);
        assert_eq!(
            (run.completed, run.failed, run.latest_running),
            (1, 0, None)
        );
    }
    assert!(tool_call_run(&[]).is_none());
}

#[test]
fn only_long_brain_prompts_get_a_unicode_safe_excerpt() {
    let four_lines = "第一行\n第二行\n第三行\n第四行";
    assert_eq!(collapsed_prompt_excerpt(""), None);
    assert_eq!(collapsed_prompt_excerpt("请检查本次改动"), None);
    assert_eq!(collapsed_prompt_excerpt(four_lines), None);
    let five_lines = format!("{four_lines}\n第五行");
    assert_eq!(collapsed_prompt_excerpt(&five_lines), Some(four_lines));

    let at_limit = "读".repeat(240);
    assert_eq!(collapsed_prompt_excerpt(&at_limit), None);
    let over_limit = format!("{at_limit}📄");
    assert_eq!(
        collapsed_prompt_excerpt(&over_limit),
        Some(at_limit.as_str())
    );
}

#[gpui_kit::test]
fn timeline_discloses_brain_prompts_and_tool_steps_independently(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    let workspace = Workspace {
        id: "workspace".into(),
        name: "工作区".into(),
        path: std::env::temp_dir(),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
    };
    store.create_workspace(&workspace).unwrap();
    let session = Session {
        id: "session".into(),
        title: "会话".into(),
        workspace_id: workspace.id,
        runner_id: "test-runner".into(),
        has_brain_prompt: true,
        origin: SessionOrigin::Brain {
            brain_id: "test-brain".into(),
        },
        status: SessionStatus::Completed,
        external_session_id: None,
        model: None,
        thinking_level: None,
        unread: false,
        created_at_ms: 0,
        updated_at_ms: 0,
    };
    store.create_session(&session).unwrap();
    let prompt = |text: &str| SessionEventKind::Prompt {
        sender: "test-brain".into(),
        text: text.into(),
        images: Vec::new(),
    };
    let tool = |summary: &str, ok| SessionEventKind::ToolCall {
        tool_name: "读取文件".into(),
        summary: summary.into(),
        ok: Some(ok),
    };
    for (id, kind) in [
        ("short", prompt("请继续。")),
        (
            "long",
            prompt("检查工作区\n检查时间线\n核对状态\n查看结果\n整理报告"),
        ),
        ("step-a", tool("README.md", true)),
        ("step-b", tool("Cargo.toml", false)),
        (
            "reply",
            SessionEventKind::AssistantDelta {
                text: "已检查。".into(),
            },
        ),
    ] {
        store
            .append_event(&SessionEvent {
                id: id.into(),
                session_id: session.id.clone(),
                request_id: Some("request".into()),
                timestamp_ms: 0,
                kind,
            })
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.draft(&session.id, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let redraw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    redraw(&mut visual);
    assert!(visual.debug_bounds("prompt:short").is_none());
    assert!(visual.debug_bounds("disclosure:step-a").is_none());
    let prompt = visual.debug_bounds("prompt:long").unwrap();
    let group = visual.debug_bounds("tool-group:step-a").unwrap();
    visual.simulate_click(group.center(), Default::default());
    redraw(&mut visual);
    let step = visual.debug_bounds("disclosure:step-a").unwrap();
    let next_step = visual.debug_bounds("disclosure:step-b").unwrap();
    assert!(step.top() >= group.bottom());
    assert!(next_step.top() >= step.bottom());
    visual.simulate_click(step.center(), Default::default());
    visual.simulate_click(prompt.center(), Default::default());
    visual.update(|window, cx| {
        let view = window.root::<TetherWindow>().unwrap().unwrap();
        let expanded = &view.read(cx).expanded_events;
        assert!(expanded.contains("prompt:long"));
        assert!(expanded.contains("tool-group:step-a"));
        assert!(expanded.contains("step-a"));
    });
    redraw(&mut visual);
    let group = visual.debug_bounds("tool-group:step-a").unwrap();
    visual.simulate_click(group.center(), Default::default());
    redraw(&mut visual);
    assert!(visual.debug_bounds("disclosure:step-a").is_none());
}
