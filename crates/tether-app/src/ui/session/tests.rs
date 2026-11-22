use std::sync::{mpsc, Arc};

use gpui_kit::{
    base::test_support::snapshots, point, px, size, EntityInputHandler, Focusable, ScrollDelta,
    ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, Window,
};
use tether_core::{
    is_local_prompt_sender, AccessMode, AgentRunner, ImageAttachment, RuntimeEvent, Session,
    SessionOrigin, SessionStatus, SqliteStore, TetherRuntime, Workspace,
};

use super::{
    collapsed_prompt_excerpt,
    minimap::{active_turn_index, turn_minimap_items, TurnMinimapItem},
    recent_session_events, session_turn_starts, tool_call_run, tool_group_header,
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
fn sidebar_workspace_spacing_and_session_content_are_consistent(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    for (workspace_id, workspace_name, session_id) in [
        ("first", "工作区 A", "selected"),
        ("second", "工作区 B", "unselected"),
    ] {
        store
            .create_workspace(&Workspace {
                id: workspace_id.into(),
                name: workspace_name.into(),
                path: std::env::temp_dir().join(workspace_id),
                access_mode: AccessMode::ReadOnly,
                default_runner: None,
            })
            .unwrap();
        store
            .create_session(&Session {
                id: session_id.into(),
                title: "侧栏会话标题".into(),
                workspace_id: workspace_id.into(),
                runner_id: "test-runner".into(),
                has_brain_prompt: false,
                origin: SessionOrigin::Local,
                status: SessionStatus::Completed,
                external_session_id: None,
                model: None,
                thinking_level: None,
                unread: false,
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
        view.state.select(&runtime, "selected").unwrap();
        view.runtime = Some(runtime);
        view.draft("selected", window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));

    for (header_selector, row_selector, content_selector, icons_selector) in [
        (
            "workspace-header:first",
            "session-row:selected",
            "session-content:selected",
            "session-icons:selected",
        ),
        (
            "workspace-header:second",
            "session-row:unselected",
            "session-content:unselected",
            "session-icons:unselected",
        ),
    ] {
        let header = visual.debug_bounds(header_selector).unwrap();
        let row = visual.debug_bounds(row_selector).unwrap();
        let content = visual.debug_bounds(content_selector).unwrap();
        let icons = visual.debug_bounds(icons_selector).unwrap();
        assert_eq!(header.size.height, px(26.), "{header_selector}");
        assert_eq!(row.size.height, px(46.), "{row_selector}");
        assert_eq!(row.top() - header.bottom(), px(2.), "{row_selector}");
        assert_eq!(content.size.height, px(34.), "{content_selector}");
        assert_eq!(content.top() - row.top(), px(6.), "{content_selector}");
        assert_eq!(
            row.bottom() - content.bottom(),
            px(6.),
            "{content_selector}"
        );
        assert_eq!(icons.size.height, px(14.), "{icons_selector}");
    }
    let first_row = visual.debug_bounds("session-row:selected").unwrap();
    let second_header = visual.debug_bounds("workspace-header:second").unwrap();
    assert_eq!(second_header.top() - first_row.bottom(), px(12.));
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

    let starts = session_turn_starts(&events);
    assert_eq!(starts, [0, 2, 7, 9, 11, 12, 13, 14]);
    assert_eq!(SESSION_TURN_PAGE, 5);
    let (visible, remaining) = recent_session_events(&events, &starts, SESSION_TURN_PAGE);
    assert_eq!(remaining, 3);
    assert_eq!(visible.first().unwrap().id, "9");
    assert_eq!(visible.last().unwrap().id, "14");

    let (visible, remaining) = recent_session_events(&events, &starts, 2 * SESSION_TURN_PAGE);
    assert_eq!(remaining, 0);
    assert_eq!(visible.len(), events.len());
    assert_eq!(
        recent_session_events(&events[..2], &[0], SESSION_TURN_PAGE)
            .0
            .len(),
        2
    );
    let (visible, remaining) = recent_session_events(&[], &[], SESSION_TURN_PAGE);
    assert!(visible.is_empty());
    assert_eq!(remaining, 0);
}

#[test]
fn minimap_summarizes_turns_across_the_loaded_page_boundary() {
    let prompt = |sender: &str, text: String, images| SessionEventKind::Prompt {
        sender: sender.into(),
        text,
        images,
    };
    let first_line = format!("{}👩‍💻", "读".repeat(47));
    let events: Vec<_> = [
        SessionEventKind::Failed {
            message: "\n先前的错误\n错误详情".into(),
        },
        prompt(
            "remote-brain",
            format!("\n {first_line}完\n第二行"),
            Vec::new(),
        ),
        SessionEventKind::AssistantDelta {
            text: "收到。".into(),
        },
        prompt(
            "你",
            " \n".into(),
            vec![ImageAttachment {
                path: "image.png".into(),
                mime_type: "image/png".into(),
                name: None,
            }],
        ),
        SessionEventKind::ToolCall {
            tool_name: "查看".into(),
            summary: String::new(),
            ok: None,
        },
        prompt(" local ", "合计字符数".into(), Vec::new()),
        SessionEventKind::ThoughtDelta {
            text: "想".repeat(79),
        },
        SessionEventKind::AssistantDelta {
            text: "答".repeat(81),
        },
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
    let starts = session_turn_starts(&events);
    assert!(turn_minimap_items(&[], &[], 0).is_empty());
    assert_eq!(
        turn_minimap_items(&events, &starts, 2),
        [
            TurnMinimapItem {
                index: 0,
                loaded: false,
                from_brain: false,
                substantial: false,
                preview: "先前的错误".into()
            },
            TurnMinimapItem {
                index: 1,
                loaded: false,
                from_brain: true,
                substantial: false,
                preview: format!("{first_line}…")
            },
            TurnMinimapItem {
                index: 2,
                loaded: true,
                from_brain: false,
                substantial: true,
                preview: "图片消息".into()
            },
            TurnMinimapItem {
                index: 3,
                loaded: true,
                from_brain: false,
                substantial: true,
                preview: "合计字符数".into()
            },
        ]
    );
}

#[test]
fn minimap_active_turn_follows_the_viewport_and_bottom_threshold() {
    let offsets = [(2, px(68.)), (3, px(240.)), (4, px(780.)), (5, px(999.))];
    let active = |scroll_top| active_turn_index(&offsets, px(scroll_top), px(940.), 6);
    assert_eq!(active(0.), 2); // 顶部还有加载历史的按钮
    assert_eq!(active(191.), 2);
    assert_eq!(active(192.), 3);
    assert_eq!(active(720.), 3); // 长回复中途保持当前轮
    assert_eq!(active(732.), 4);
    assert_eq!(active(915.), 4);
    assert_eq!(active(916.), 5);
    assert_eq!(active(940.), 5);
    assert_eq!(active_turn_index(&offsets, px(0.), px(0.), 6), 5);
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
    assert_eq!(
        tool_group_header(&run, true),
        ("正在执行 · 测试 cargo test".into(), "执行中", true)
    );
    assert_eq!(
        tool_group_header(&run, false),
        ("已执行 4 个步骤".into(), "已完成", false)
    );

    let finished = tool_call_run(&events[..2]).unwrap();
    assert_eq!(
        tool_group_header(&finished, true),
        ("已执行 2 个步骤".into(), "已完成", false)
    );
    let failed_step = tool_call_run(&events[1..2]).unwrap();
    assert_eq!(
        tool_group_header(&failed_step, false),
        ("检查 cargo check".into(), "已完成", false)
    );

    for index in [4, 6] {
        assert!(tool_call_run(&events[index..]).is_none());
    }
    for (index, id) in [(5, "inspect"), (7, "build"), (8, "next"), (9, "legacy-a")] {
        let run = tool_call_run(&events[index..]).unwrap();
        assert_eq!(run.events.len(), 1);
        assert_eq!(run.events[0].id, id);
        assert!(run.latest_running.is_none());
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

#[gpui_kit::test]
fn minimap_jumps_across_history_and_tracks_timeline_scroll(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    let workspace = Workspace {
        id: "workspace".into(),
        name: "工作区".into(),
        path: std::env::temp_dir(),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
    };
    store.create_workspace(&workspace).unwrap();
    for (id, turns) in [("empty", 0), ("one", 1), ("many", 7), ("overflow", 22)] {
        store
            .create_session(&Session {
                id: id.into(),
                title: id.into(),
                workspace_id: workspace.id.clone(),
                runner_id: "test-runner".into(),
                has_brain_prompt: turns > 1,
                origin: SessionOrigin::Local,
                status: SessionStatus::Completed,
                external_session_id: None,
                model: None,
                thinking_level: None,
                unread: false,
                created_at_ms: 0,
                updated_at_ms: 0,
            })
            .unwrap();
        for index in 0..turns {
            let sender = if index == 0 && turns > 1 {
                "test-brain"
            } else {
                "你"
            };
            let text = if sender == "你" {
                format!("第 {} 轮指令", index + 1)
            } else {
                "检查工作区\n检查时间线\n核对状态\n查看结果\n整理报告".into()
            };
            let reply = if (turns == 7 && index % 2 == 0) || (turns > 7 && index + 1 == turns) {
                "这是用于滚动定位的会话正文。\n\n".repeat(18)
            } else {
                "收到。".into()
            };
            for (part, kind) in [
                (
                    "prompt",
                    SessionEventKind::Prompt {
                        sender: sender.into(),
                        text,
                        images: Vec::new(),
                    },
                ),
                ("reply", SessionEventKind::AssistantDelta { text: reply }),
            ] {
                store
                    .append_event(&SessionEvent {
                        id: format!("{id}-{index}-{part}"),
                        session_id: id.into(),
                        request_id: Some(format!("{id}-{index}")),
                        timestamp_ms: index,
                        kind,
                    })
                    .unwrap();
            }
        }
    }

    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.select_session("empty", window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    let select = |id, visual: &mut VisualTestContext| {
        handle
            .update(visual, |view, window, cx| {
                view.select_session(id, window, cx)
            })
            .unwrap();
        draw(visual);
    };
    let assert_active = |visual: &mut VisualTestContext, selector| {
        let active = visual.debug_bounds("turn-minimap-active").unwrap();
        let center = visual.debug_bounds(selector).unwrap().center();
        assert!((active.center().x - center.x).abs() <= px(0.5));
        assert!((active.center().y - center.y).abs() <= px(0.5));
    };

    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
    select("one", &mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
    select("many", &mut visual);
    draw(&mut visual);
    for index in 0..7 {
        let selector = format!("turn-minimap:{index}").leak();
        assert!(visual.debug_bounds(selector).is_some());
    }
    assert!(visual.debug_bounds("turn-minimap:7").is_none());
    assert!(visual.debug_bounds("prompt:many-0-prompt").is_none());
    assert_active(&mut visual, "turn-minimap:6");

    let first = visual.debug_bounds("turn-minimap:0").unwrap();
    visual.simulate_click(first.center(), Default::default());
    draw(&mut visual);
    draw(&mut visual);
    let timeline = visual.debug_bounds("timeline").unwrap();
    let rail = visual.debug_bounds("turn-minimap").unwrap();
    let composer = visual.debug_bounds("composer").unwrap();
    let first_prompt = visual.debug_bounds("prompt:many-0-prompt").unwrap();
    assert!(first_prompt.left() > rail.right());
    assert!(rail.bottom() < composer.top());
    assert!((timeline.top()..timeline.top() + px(65.)).contains(&first_prompt.top()));
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.session_turn_limits["many"], 7);
            assert!((-view.timeline_scroll.offset().y - px(4.)).abs() <= px(1.));
        })
        .unwrap();
    assert_active(&mut visual, "turn-minimap:0");

    let last = visual.debug_bounds("turn-minimap:6").unwrap();
    visual.simulate_click(last.center(), Default::default());
    draw(&mut visual);
    handle
        .update(&mut visual, |view, _, _| {
            let scroll = &view.timeline_scroll;
            assert!(scroll.max_offset().y > px(540.));
            assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        })
        .unwrap();
    assert_active(&mut visual, "turn-minimap:6");

    visual.simulate_event(ScrollEvent {
        position: timeline.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(10_000.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    draw(&mut visual);
    assert_active(&mut visual, "turn-minimap:0");

    select("overflow", &mut visual);
    draw(&mut visual);
    let rail = visual.debug_bounds("turn-minimap").unwrap();
    let latest = visual.debug_bounds("turn-minimap:21").unwrap();
    assert!(rail.contains(&latest.center()));
    let offset = visual.update(|window, cx| {
        let view = window.root::<TetherWindow>().unwrap().unwrap();
        view.read(cx).timeline_scroll.offset().y
    });
    assert!(offset < px(0.));
    visual.simulate_event(ScrollEvent {
        position: rail.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(1000.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert!(rail.contains(&visual.debug_bounds("turn-minimap:0").unwrap().center()));
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.timeline_scroll.offset().y, offset);
        })
        .unwrap();

    handle
        .update(&mut visual, |view, window, cx| {
            view.begin_session(window, cx)
        })
        .unwrap();
    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
}
