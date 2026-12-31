use crate::ui::chat::message::collapsed_prompt_excerpt;
use crate::ui::chat::timeline::{active_turn_index, hover_minimap, painted_thumb};
use std::{
    collections::HashSet,
    sync::{mpsc, Arc},
    time::Duration,
};

use gpui_kit::{
    base::test_support::{snapshots, texts},
    point, px, size, EntityInputHandler, Focusable, MouseButton, ScrollDelta, ScrollEvent,
    TestAppContext, TouchPhase, VisualTestContext, Window,
};
use tether_core::{
    is_local_prompt_sender, AccessMode, AgentRunner, ApprovalDecision, ApprovalOption,
    CancellationToken, FollowUpMode, ImageAttachment, PendingUserQuestion, RunnerApprovalRequest,
    RunnerControl, RunnerError, RunnerEvent, RunnerInfo, RunnerOutcome, RunnerRequest,
    RuntimeEvent, Session, SessionOrigin, SessionStatus, SqliteStore, TetherRuntime, UserQuestion,
    Workspace,
};

struct FollowUpTestRunner {
    runner: TestRunner,
    accepted: mpsc::Sender<String>,
}

impl AgentRunner for FollowUpTestRunner {
    fn id(&self) -> &str {
        self.runner.id()
    }

    fn detect(&self) -> RunnerInfo {
        RunnerInfo {
            supports_steer: true,
            ..self.runner.detect()
        }
    }

    fn supports_steer(&self) -> bool {
        true
    }

    fn supports_images(&self) -> bool {
        true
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
        self.runner.0.send(request).unwrap();
        while !control.cancellation().is_cancelled() {
            if let Some(steer) = control.try_pop_steer() {
                let prompt = steer.prompt.clone();
                emit(RunnerEvent::SteerAccepted(steer))?;
                self.accepted.send(prompt).unwrap();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(RunnerOutcome::Cancelled)
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}

#[gpui_kit::test]
fn running_composer_supports_default_and_alternate_actions_and_removes_queue_items(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (start, calls) = mpsc::channel();
    let (accepted, steers) = mpsc::channel();
    let runner = Arc::new(FollowUpTestRunner {
        runner: TestRunner(start),
        accepted,
    });
    let info = runner.detect();
    runtime.register_runner(runner);
    let session = runtime
        .create_session(
            &workspace.id,
            &info.id,
            SessionOrigin::Local,
            "运行中的会话",
            Some("test-a-very-long-model-name-for-the-running-composer-toolbar".into()),
            Some("high".into()),
        )
        .unwrap();
    let id = &session.id;
    let events = runtime.subscribe();
    runtime.send_prompt(id, "你", "开始").unwrap();
    calls.recv_timeout(Duration::from_secs(3)).unwrap();

    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1208.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, true);
        view.load_test_right_panel(window, cx);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![RunnerInfo {
            display_name: "测试一个名称很长的执行器".into(),
            ..info
        }];
        view.runtime = Some(runtime.clone());
        view.select_session(id, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw =
        |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
    let click = |visual: &mut VisualTestContext, selector: &'static str| {
        draw(visual);
        let bounds = visual.debug_bounds(selector).unwrap();
        visual.simulate_click(bounds.center(), Default::default());
    };
    let set_draft = |visual: &mut VisualTestContext, text| {
        handle
            .update(visual, |view, window, cx| {
                view.drafts[id].update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.set_value(text, window, cx);
                });
            })
            .unwrap();
    };
    let sync = |visual: &mut VisualTestContext| {
        handle
            .update(visual, |view, window, cx| {
                view.sync_events(events.try_iter(), window, cx)
            })
            .unwrap();
        draw(visual);
    };

    draw(&mut visual);
    assert!(visual.debug_bounds("composer-queue").is_none());
    assert!(visual.debug_bounds("composer-alternate").is_none());
    handle
        .update(&mut visual, |view, window, cx| {
            view.drafts[id].update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, "jiuzheng", Some(8..8), window, cx);
            });
        })
        .unwrap();
    visual.simulate_keystrokes("enter");
    handle
        .update(&mut visual, |view, window, cx| {
            view.drafts[id].update(cx, |input, cx| {
                assert_eq!(input.value(), "jiuzheng");
                input.replace_text_in_range(None, "纠正", window, cx);
            });
        })
        .unwrap();
    set_draft(&mut visual, "纠正");
    draw(&mut visual);
    let composer = visual.debug_bounds("composer").unwrap();
    let model = visual.debug_bounds("model-picker").unwrap();
    let alternate = visual.debug_bounds("composer-alternate").unwrap();
    let stop = visual.debug_bounds("composer-stop").unwrap();
    let send = visual.debug_bounds("composer-action").unwrap();
    assert!(model.right() <= alternate.left());
    assert!(alternate.right() <= stop.left() && stop.right() <= send.left());
    assert!(send.right() <= composer.right());
    visual.simulate_click(model.center(), Default::default());
    assert!(visual.debug_bounds("model-picker-menu").is_none());
    visual.simulate_keystrokes("shift-enter");
    handle
        .update(&mut visual, |view, _, cx| {
            assert!(view.drafts[id].read(cx).value().contains('\n'));
        })
        .unwrap();
    assert!(steers.try_recv().is_err());
    set_draft(&mut visual, "纠正");
    visual.simulate_keystrokes("enter");
    assert_eq!(steers.recv_timeout(Duration::from_secs(3)).unwrap(), "纠正");
    sync(&mut visual);
    handle
        .update(&mut visual, |view, _, cx| {
            assert_eq!(
                session_turn_starts(view.state.active().unwrap().events()),
                [0]
            );
            assert!(view.drafts[id].read(cx).value().is_empty());
        })
        .unwrap();

    set_draft(&mut visual, "临时排队");
    click(&mut visual, "composer-alternate");
    sync(&mut visual);
    let queue = visual.debug_bounds("composer-queue").unwrap();
    let composer = visual.debug_bounds("composer").unwrap();
    assert_eq!(
        (queue.left(), queue.right()),
        (composer.left(), composer.right())
    );
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.state.active().unwrap().queued[0].text, "临时排队");
            assert_eq!(view.follow_up_mode, FollowUpMode::Steer);
        })
        .unwrap();

    let path = directory.path().join("截图.png");
    std::fs::write(&path, b"image").unwrap();
    handle
        .update(&mut visual, |view, _, cx| {
            view.follow_up_mode = FollowUpMode::Queue;
            view.draft_images.insert(
                id.clone(),
                vec![runtime
                    .stage_draft_image(&std::fs::read(path).unwrap(), "image/png", None)
                    .unwrap()],
            );
            cx.notify();
        })
        .unwrap();
    click(&mut visual, "composer-action");
    sync(&mut visual);
    let queued = runtime.list_queued_prompts(id);
    assert_eq!(queued.len(), 2);
    assert!(queued[1].text.is_empty());
    assert_eq!(queued[1].images.len(), 1);
    visual.update(|window, _| {
        let nodes = snapshots(window);
        for (index, (prompt, labels)) in queued
            .iter()
            .zip([&["临时排队"][..], &["图片消息", "1 张图片"]])
            .enumerate()
        {
            let row_id = gpui_kit::ElementId::Name(prompt.id.clone().into());
            let row = |node: &&gpui_kit::base::test_support::ElementSnapshot| {
                node.visible() && node.path().contains(&row_id)
            };
            for label in labels {
                assert!(
                    nodes.iter().filter(row).any(|node| {
                        node.role() == Some(gpui_kit::Role::Label) && node.value() == Some(label)
                    }),
                    "{label}"
                );
            }
            let remove_label = format!("移除第 {} 条待发消息", index + 1);
            assert!(nodes.iter().filter(row).any(|node| {
                node.role() == Some(gpui_kit::Role::Button)
                    && node.label() == Some(remove_label.as_str())
            }));
        }
    });
    handle
        .update(&mut visual, |view, _, _| {
            assert!(!view.draft_images.contains_key(id));
        })
        .unwrap();
    set_draft(&mut visual, "临时插话");
    click(&mut visual, "composer-alternate");
    assert_eq!(
        steers.recv_timeout(Duration::from_secs(3)).unwrap(),
        "临时插话"
    );
    assert_eq!(runtime.list_queued_prompts(id), queued);

    click(&mut visual, "remove-queued-prompt:0");
    sync(&mut visual);
    assert_eq!(runtime.list_queued_prompts(id), queued[1..]);
    assert!(visual.debug_bounds("remove-queued-prompt:1").is_none());
    click(&mut visual, "remove-queued-prompt:0");
    sync(&mut visual);
    assert!(visual.debug_bounds("composer-queue").is_none());
    click(&mut visual, "composer-action");
    assert!(
        std::iter::from_fn(|| events.recv_timeout(Duration::from_secs(3)).ok()).any(
            |event| matches!(event,
                RuntimeEvent::SessionUpserted(session) if session.status == SessionStatus::Cancelled
            )
        )
    );
}

use super::{
    minimap::turn_minimap_items, process_run, recent_session_events, session_indicator,
    session_turn_starts, workspace_activity_indicator, workspace_session_limit, Palette,
    SessionEvent, SessionEventKind, SessionIndicator, TetherWindow, View, SESSION_TURN_PAGE,
    WORKSPACE_SESSION_PAGE,
};
use super::{
    parse_workspace_session_order, serialize_workspace_session_order, sort_workspace_sessions,
    SessionSortMode, WorkspaceSessionOrder,
};
use crate::{
    icons::{has_runner_icon, AppIcon},
    notifications::{NotificationAction, NotificationManager, NotificationTarget},
    state::ConsoleState,
    ui::{new_session::tests::TestRunner, reading_position::ReadingAnchor},
};

fn sidebar_session(id: &str, workspace: &str, title: &str) -> Session {
    Session {
        id: id.into(),
        title: title.into(),
        workspace_id: workspace.into(),
        runner_id: "test-runner".into(),
        title_customized: false,
        has_bot_prompt: false,
        owner_plugin: None,
        origin: SessionOrigin::Local,
        status: SessionStatus::Completed,
        external_session_id: None,
        model: None,
        thinking_level: None,
        service_tier: None,
        permission_mode: None,
        unread: false,
        created_at_ms: 0,
        updated_at_ms: 0,
        last_attention_at_ms: None,
    }
}

#[test]
fn sorts_sessions_and_recovers_from_invalid_preferences() {
    let mut alpha = sidebar_session("a", "work", "alpha");
    let mut beta = sidebar_session("b", "work", "Beta");
    let mut gamma = sidebar_session("g", "work", "gamma");
    let mut delta = sidebar_session("d", "work", "Delta");
    (alpha.created_at_ms, alpha.updated_at_ms) = (1, 9);
    (beta.created_at_ms, beta.updated_at_ms) = (6, 7);
    (gamma.created_at_ms, gamma.updated_at_ms) = (4, 11);
    (delta.created_at_ms, delta.updated_at_ms) = (5, 8);
    let order = ["b".into(), "已删除".into(), "a".into()];
    for (mode, expected) in [
        (SessionSortMode::RecentUpdated, ["g", "a", "d", "b"]),
        (SessionSortMode::RecentCreated, ["b", "d", "g", "a"]),
        (SessionSortMode::Title, ["a", "b", "d", "g"]),
        (SessionSortMode::Manual, ["g", "d", "b", "a"]),
    ] {
        assert_eq!(SessionSortMode::parse(mode.serialize()), mode);
        let mut sessions = [&beta, &gamma, &alpha, &delta];
        sort_workspace_sessions(&mut sessions, mode, &order);
        assert_eq!(sessions.map(|session| session.id.as_str()), expected);
    }
    assert_eq!(
        SessionSortMode::parse("invalid"),
        SessionSortMode::RecentUpdated
    );
    assert_eq!(SessionSortMode::RecentUpdated.label(), "最近完成");
    assert_eq!(SessionSortMode::RecentUpdated.serialize(), "recent_updated");
    let saved = WorkspaceSessionOrder::from([("work".into(), order.to_vec())]);
    assert_eq!(
        parse_workspace_session_order(&serialize_workspace_session_order(&saved)),
        saved
    );
    for invalid in ["", "{", "[]", r#"{"work": false}"#] {
        assert!(parse_workspace_session_order(invalid).is_empty());
    }
}

#[test]
fn sidebar_order_tracks_renames_moves_and_manual_order() {
    let runtime = minimap_test_runtime(&[("alpha", 0), ("beta", 0)]);
    let mut state = ConsoleState::load(&runtime).unwrap();
    let mut cache = super::SidebarOrder::default();
    let mut manual = WorkspaceSessionOrder::default();
    cache.sync(&state, SessionSortMode::Title, &manual);
    let alpha = cache.sorted["workspace"][0];
    let beta = cache.sorted["workspace"][1];
    state.sessions[alpha].session.title = "Zeta".into();
    cache.sync(&state, SessionSortMode::Title, &manual);
    assert_eq!(cache.sorted["workspace"], [beta, alpha]);
    state.sessions.swap(alpha, beta);
    cache.sync(&state, SessionSortMode::Title, &manual);
    assert_eq!(cache.sorted["workspace"], [alpha, beta]);
    manual.insert("workspace".into(), vec!["alpha".into(), "beta".into()]);
    cache.sync(&state, SessionSortMode::Manual, &manual);
    assert_eq!(cache.sorted["workspace"], [beta, alpha]);
    manual.get_mut("workspace").unwrap().reverse();
    cache.sync(&state, SessionSortMode::Manual, &manual);
    assert_eq!(cache.sorted["workspace"], [alpha, beta]);
    state.sessions[alpha].session.workspace_id = "other".into();
    cache.sync(&state, SessionSortMode::Manual, &manual);
    assert_eq!(cache.sorted["workspace"], [beta]);
    assert_eq!(cache.sorted["other"], [alpha]);
}

#[gpui_kit::test]
fn completed_failed_and_new_control_requests_promote_sessions_in_each_sort_mode(
    cx: &mut TestAppContext,
) {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "项目".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    for id in ["completed", "failed", "question", "approval", "idle"] {
        store
            .create_session(&Session {
                status: SessionStatus::Idle,
                updated_at_ms: 100,
                created_at_ms: 100,
                ..sidebar_session(id, "work", id)
            })
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.session_sort_mode = SessionSortMode::Manual;
        view.focus_composer(window, cx);
        view.workspace_session_order.insert(
            "work".into(),
            ["idle", "completed", "failed", "question", "approval"]
                .map(str::to_owned)
                .to_vec(),
        );
        view
    });
    let terminal = |id: &str, kind| {
        RuntimeEvent::SessionEventAppended(SessionEvent {
            id: format!("event-{id}"),
            session_id: id.into(),
            request_id: None,
            timestamp_ms: 0,
            kind,
        })
    };
    let events = [
        (
            "completed",
            terminal(
                "completed",
                SessionEventKind::Completed {
                    summary: "完成".into(),
                    changed_files: Vec::new(),
                },
            ),
        ),
        (
            "failed",
            terminal(
                "failed",
                SessionEventKind::Failed {
                    message: "失败".into(),
                },
            ),
        ),
        (
            "question",
            RuntimeEvent::QuestionUpdated {
                session_id: "question".into(),
                question: Some(PendingUserQuestion {
                    question_id: "q".into(),
                    session_id: "question".into(),
                    request_id: "request".into(),
                    message: None,
                    questions: Vec::new(),
                }),
            },
        ),
        (
            "approval",
            RuntimeEvent::ApprovalUpdated {
                session_id: "approval".into(),
                approval: Some(tether_core::PendingApproval {
                    approval_id: "a".into(),
                    session_id: "approval".into(),
                    request_id: "request".into(),
                    title: "确认".into(),
                    detail: None,
                    options: Vec::new(),
                }),
            },
        ),
    ];
    for (timestamp, (id, event)) in events.into_iter().enumerate() {
        handle
            .update(cx, |view, window, cx| {
                let mut session = runtime.get_session(id).unwrap().unwrap();
                session.last_attention_at_ms = Some(timestamp as i64);
                view.sync_events(
                    [RuntimeEvent::SessionUpserted(session), event].into_iter(),
                    window,
                    cx,
                );
                assert_eq!(view.workspace_session_order["work"][0], id);
                assert_eq!(view.session_sort_mode, SessionSortMode::Manual);
                for mode in [
                    SessionSortMode::Manual,
                    SessionSortMode::RecentUpdated,
                    SessionSortMode::RecentCreated,
                    SessionSortMode::Title,
                ] {
                    let mut sessions: Vec<_> =
                        view.state.sessions.iter().map(|row| &row.session).collect();
                    sort_workspace_sessions(
                        &mut sessions,
                        mode,
                        &view.workspace_session_order["work"],
                    );
                    assert_eq!(sessions[0].id, id, "{mode:?}");
                }
            })
            .unwrap();
    }
    handle
        .update(cx, |view, window, cx| {
            view.sync_events(
                [
                    RuntimeEvent::QuestionUpdated {
                        session_id: "question".into(),
                        question: None,
                    },
                    RuntimeEvent::ApprovalUpdated {
                        session_id: "approval".into(),
                        approval: None,
                    },
                ]
                .into_iter(),
                window,
                cx,
            );
            assert_eq!(
                view.workspace_session_order["work"],
                ["approval", "question", "failed", "completed", "idle"]
            );
        })
        .unwrap();
}

#[gpui_kit::test]
fn session_badges_keep_the_bot_to_runner_chain_in_the_header_and_reveal_sidebar_source_on_hover(
    cx: &mut TestAppContext,
) {
    let store = SqliteStore::open_in_memory().unwrap();
    let workspace = Workspace {
        id: "work".into(),
        name: "项目".into(),
        path: std::env::temp_dir(),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
        group_id: None,
        sort_order: 0,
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
    let sidebar_title: &'static str = format!("session-title:{}", session.id).leak();
    let sidebar_bot: &'static str = format!("session-bot-badge:{}", session.id).leak();
    let bounds = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        (
            visual.debug_bounds(sidebar_icons).unwrap(),
            visual.debug_bounds(sidebar_title).unwrap(),
            visual
                .debug_bounds("session-metadata")
                .map(|bounds| bounds.size.width),
        )
    };
    let (icons, title, metadata_width) = bounds(&mut visual);
    assert_eq!(icons.size.width, px(13.5));
    assert_eq!(metadata_width, None);
    assert!(visual.debug_bounds("session-permission").is_none());
    let toolbar = visual.debug_bounds("composer-toolbar").unwrap();
    assert!(toolbar.contains(&visual.debug_bounds("全局权限").unwrap().center()));
    handle
        .update(&mut visual, |view, _, cx| {
            view.state.active_mut().unwrap().session.permission_mode =
                Some(tether_core::PermissionMode::CliDefault);
            cx.notify();
        })
        .unwrap();
    assert_eq!(bounds(&mut visual).2, None);
    assert!(visual.debug_bounds("全局权限").is_none());
    assert!(toolbar.contains(&visual.debug_bounds("session-permission").unwrap().center()));
    visual.update(|window, _| {
        assert!(texts(window)
            .iter()
            .any(|entry| entry.visible() && entry.text() == "跟随 CLI 原生"))
    });
    assert!(visual.debug_bounds(sidebar_bot).is_none());
    assert!(visual.debug_bounds("session-source-arrow").is_none());

    handle
        .update(&mut visual, |view, _, cx| {
            let event = SessionEvent {
                id: "prompt".into(),
                session_id: session.id.clone(),
                request_id: None,
                timestamp_ms: session.updated_at_ms,
                kind: SessionEventKind::Prompt {
                    sender: "bot-x".into(),
                    text: "继续".into(),
                    images: Vec::new(),
                },
            };
            view.state
                .apply_event(&runtime, RuntimeEvent::SessionEventAppended(event), true)
                .unwrap();
            assert_eq!(
                view.session_badge_label(&view.state.active().unwrap().session),
                "Bot 指令 → 测试执行器"
            );
            cx.notify();
        })
        .unwrap();
    let (bot_icons, bot_title, metadata_width) = bounds(&mut visual);
    assert_eq!(bot_icons, icons);
    assert_eq!(bot_title, title);
    assert!(visual.debug_bounds(sidebar_bot).is_none());
    assert!(visual.debug_bounds("session-source-arrow").is_some());
    assert!(visual.debug_bounds("session-permission").is_some());
    let bot_width = metadata_width.unwrap();
    assert!(bot_width > px(49.));
    visual.simulate_mouse_move(bot_title.center(), None, Default::default());
    let (_, hovered_title, _) = bounds(&mut visual);
    let bot = visual.debug_bounds(sidebar_bot).unwrap();
    assert_eq!(hovered_title.left(), title.left());
    assert_eq!(bot.center().y, hovered_title.center().y);
    assert!(bot.left() > hovered_title.right());
    assert_eq!(bot.size.width, px(13.));
    assert!(hovered_title.size.width < bot_title.size.width);
    visual.simulate_mouse_down(
        hovered_title.center(),
        MouseButton::Right,
        Default::default(),
    );
    visual.simulate_mouse_up(
        hovered_title.center(),
        MouseButton::Right,
        Default::default(),
    );
    visual.simulate_mouse_move(point(px(710.), px(260.)), None, Default::default());
    bounds(&mut visual);
    assert!(visual.debug_bounds(sidebar_bot).is_some());
    visual.simulate_keystrokes("escape");
    bounds(&mut visual);
    assert!(visual.debug_bounds(sidebar_bot).is_none());

    handle
        .update(&mut visual, |view, _, cx| {
            let session = &mut view.state.active_mut().unwrap().session;
            session.model = Some("long-model-".repeat(20));
            session.origin = SessionOrigin::Bot {
                bot_id: "remote".into(),
            };
            session.has_bot_prompt = false;
            cx.notify();
        })
        .unwrap();
    let (sidebar_bounds, _, metadata_width) = bounds(&mut visual);
    assert_eq!(sidebar_bounds, icons);
    assert_eq!(metadata_width, Some(bot_width));
    assert!(visual.debug_bounds("session-source-arrow").is_some());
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
                group_id: None,
                sort_order: 0,
            })
            .unwrap();
        store
            .create_session(&Session {
                id: session_id.into(),
                title: "侧栏会话标题".into(),
                workspace_id: workspace_id.into(),
                runner_id: "test-runner".into(),
                title_customized: false,
                has_bot_prompt: false,
                owner_plugin: None,
                origin: SessionOrigin::Local,
                status: SessionStatus::Completed,
                external_session_id: None,
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                unread: false,
                created_at_ms: 0,
                updated_at_ms: 0,
                last_attention_at_ms: None,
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

    for (header_selector, row_selector, content_selector, icons_selector, title_selector) in [
        (
            "workspace-header:first",
            "session-row:selected",
            "session-content:selected",
            "session-icons:selected",
            "session-title:selected",
        ),
        (
            "workspace-header:second",
            "session-row:unselected",
            "session-content:unselected",
            "session-icons:unselected",
            "session-title:unselected",
        ),
    ] {
        let header = visual.debug_bounds(header_selector).unwrap();
        let row = visual.debug_bounds(row_selector).unwrap();
        let content = visual.debug_bounds(content_selector).unwrap();
        let icons = visual.debug_bounds(icons_selector).unwrap();
        let title = visual.debug_bounds(title_selector).unwrap();
        assert_eq!(header.size.height, px(28.), "{header_selector}");
        assert_eq!(row.size.height, px(32.), "{row_selector}");
        assert_eq!(row.top() - header.bottom(), px(2.), "{row_selector}");
        assert_eq!(row.left() - header.left(), px(14.), "{row_selector}");
        assert_eq!(row.right(), header.right(), "{row_selector}");
        assert_eq!(content.size.height, px(17.), "{content_selector}");
        assert_eq!(content.center().y, row.center().y, "{content_selector}");
        assert_eq!(icons.left() - row.left(), px(6.), "{icons_selector}");
        assert_eq!(icons.size, size(px(13.5), px(13.5)), "{icons_selector}");
        // GPUI 将半像素图标的边缘对齐到物理像素。
        assert!(
            (icons.center().y - title.center().y).abs() <= px(0.5),
            "{icons_selector}"
        );
        assert_eq!(title.left() - icons.right(), px(6.), "{title_selector}");
        assert_eq!(row.right() - title.right(), px(6.), "{title_selector}");
        // 同样宽度的侧栏中，旧版普通会话的标题可用宽度为 176px。
        assert!(title.size.width >= px(176.), "{title_selector}");
    }
    let first_row = visual.debug_bounds("session-row:selected").unwrap();
    let second_header = visual.debug_bounds("workspace-header:second").unwrap();
    assert_eq!(second_header.top() - first_row.bottom(), px(16.));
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
            group_id: None,
            sort_order: 0,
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
                title_customized: false,
                has_bot_prompt: false,
                owner_plugin: None,
                origin: SessionOrigin::Local,
                status: SessionStatus::Completed,
                external_session_id: external_id.map(str::to_owned),
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                unread,
                created_at_ms: 0,
                updated_at_ms: 0,
                last_attention_at_ms: None,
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
    assert!(visual.update(|window, _| find(window, &other_label).is_some()));
    let title_width = |visual: &mut VisualTestContext| {
        visual
            .debug_bounds("session-title:other")
            .unwrap()
            .size
            .width
    };
    let full_width = title_width(&mut visual);

    visual.simulate_mouse_move(other.center(), None, Default::default());
    let trigger = visual.debug_bounds(actions).unwrap();
    assert_eq!(trigger.size, size(px(22.), px(22.)));
    assert_eq!(trigger.center().y, other.center().y);
    assert!(full_width - title_width(&mut visual) >= trigger.size.width);
    visual.simulate_click(trigger.center(), Default::default());
    let item = visual.update(|window, _| {
        assert!(find(window, "复制会话 ID").is_some());
        assert!(find(window, "复制 CLI 原生 ID").is_none());
        find(window, "复制会话 ID").unwrap().bounds().center()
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
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "test-runner:cli:原生/42"
            );
            assert!(find(window, "已复制会话 ID，关闭提示").is_some());
            assert!(view.drafts["current"]
                .read(cx)
                .focus_handle(cx)
                .is_focused(window));
        })
        .unwrap();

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
            assert!(find(window, "复制会话 ID").is_none());
            assert!(find(window, "复制 CLI 原生 ID").is_none());
            assert!(find(window, "删除会话").is_some());
        });
        if escape {
            visual.simulate_keystrokes("escape");
        } else {
            visual.simulate_click(point(px(400.), px(130.)), Default::default());
        }
        assert!(visual.update(|window, _| find(window, "删除会话").is_none()));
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

#[gpui_kit::test]
fn sidebar_titles_remain_stationary_and_accessible_on_hover(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "项目".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    let long_title = "侧栏会话标题".repeat(6);
    store
        .create_session(&sidebar_session("long", "work", &long_title))
        .unwrap();
    store
        .create_session(&sidebar_session("short", "work", "短标题"))
        .unwrap();
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(false);
    });
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.draft("long", window, cx);
        view
    });

    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let redraw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    redraw(&mut visual);
    let sort_trigger = visual.debug_bounds("session-sort").unwrap();
    visual.simulate_mouse_move(sort_trigger.center(), None, Default::default());
    visual.executor().advance_clock(Duration::from_secs(1));
    redraw(&mut visual);
    visual.update(|window, _| {
        assert!(texts(window)
            .iter()
            .any(|item| item.visible() && item.text() == "排序方式"));
    });

    let long = visual.debug_bounds("session-title:long").unwrap();
    let short = visual.debug_bounds("session-title:short").unwrap();
    let marquee = "session-title-marquee:long";
    assert!(visual.debug_bounds(marquee).is_none());
    visual.simulate_mouse_move(long.center(), None, Default::default());
    redraw(&mut visual);
    let start = visual.debug_bounds("session-title:long").unwrap();
    visual.executor().advance_clock(Duration::from_secs(1));
    redraw(&mut visual);
    assert_eq!(visual.debug_bounds("session-title:long"), Some(start));
    assert!(visual.debug_bounds(marquee).is_none());
    let label = format!("{long_title} · test-runner · 已完成");
    visual.update(|window, _| {
        let elements = snapshots(window);
        let find = |label| {
            elements
                .iter()
                .find(|item| item.visible() && item.label() == Some(label))
                .unwrap()
        };
        assert_eq!(find(label.as_str()).description(), None);
        assert!(!texts(window).iter().any(|item| item.text() == label));
    });

    visual.update(|window, cx| {
        cx.set_reduce_motion(true);
        window.refresh();
    });
    redraw(&mut visual);
    assert!(visual.debug_bounds(marquee).is_none());
    visual.update(|window, cx| {
        cx.set_reduce_motion(false);
        window.refresh();
    });
    visual.simulate_mouse_move(short.center(), None, Default::default());
    redraw(&mut visual);
    assert!(visual.debug_bounds(marquee).is_none());
    assert!(visual.debug_bounds("session-title-marquee:short").is_none());
}

#[gpui_kit::test]
fn sidebar_drag_reorders_only_within_the_workspace_and_preserves_clicks(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    for (id, name) in [("first", "项目 A"), ("second", "项目 B")] {
        store
            .create_workspace(&Workspace {
                id: id.into(),
                name: name.into(),
                path: std::env::temp_dir().join(id),
                access_mode: AccessMode::ReadOnly,
                default_runner: None,
                group_id: None,
                sort_order: 0,
            })
            .unwrap();
    }
    for (id, workspace, created) in [
        ("a", "first", 1),
        ("b", "first", 2),
        ("c", "first", 3),
        ("d", "second", 4),
    ] {
        store
            .create_session(&Session {
                created_at_ms: created,
                ..sidebar_session(id, workspace, id)
            })
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.focus_composer(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    let row = |visual: &mut VisualTestContext, id| visual.debug_bounds(id).unwrap().center();
    let (a, b, c, d) = (
        "session-row:a",
        "session-row:b",
        "session-row:c",
        "session-row:d",
    );
    let assert_order = |visual: &mut VisualTestContext, ids: [&'static str; 3]| {
        let [top, middle, bottom] = ids.map(|id| row(visual, id).y);
        assert!(
            top < middle && middle < bottom,
            "{ids:?} 应按顺序从上到下显示"
        );
    };
    assert_order(&mut visual, [a, b, c]);

    let sort_button = row(&mut visual, "session-sort");
    visual.simulate_click(sort_button, Default::default());
    let recent_created = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("最近创建"))
            .unwrap()
            .bounds()
            .center()
    });
    visual.simulate_click(recent_created, Default::default());
    assert_order(&mut visual, [c, b, a]);

    let drag = |visual: &mut VisualTestContext, from, to| {
        visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(
            from + point(px(0.), px(4.)),
            MouseButton::Left,
            Default::default(),
        );
        assert!(visual.update(|_, cx| cx.has_active_drag()));
        assert!(visual.debug_bounds("session-drag-preview").is_some());
        visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
        assert!(!visual.update(|_, cx| cx.has_active_drag()));
    };
    for (source, target, expected) in [(c, a, [b, a, c]), (c, b, [c, b, a]), (c, d, [c, b, a])] {
        let from = row(&mut visual, source);
        let to = row(&mut visual, target);
        drag(&mut visual, from, to);
        assert_order(&mut visual, expected);
    }
    let from = row(&mut visual, b);
    drag(&mut visual, from, point(px(430.), px(230.)));
    assert_order(&mut visual, [c, b, a]);
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.session_sort_mode, SessionSortMode::Manual);
            assert_eq!(view.workspace_session_order["first"], ["c", "b", "a"]);
            assert!(!view.workspace_session_order.contains_key("second"));
            assert_eq!(view.state.active().unwrap().session.id, "a");
        })
        .unwrap();

    let target = row(&mut visual, b);
    visual.simulate_click(target, Default::default());
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.state.active().unwrap().session.id, "b");
        })
        .unwrap();
}

#[gpui_kit::test]
fn sidebar_right_click_opens_actions_and_deleting_selects_the_next_composer(
    cx: &mut TestAppContext,
) {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "项目".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    for id in ["current", "next", "other"] {
        store
            .create_session(&sidebar_session(id, "work", id))
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.session_sort_mode = SessionSortMode::Manual;
        view.workspace_session_order.insert(
            "work".into(),
            vec!["current".into(), "next".into(), "other".into()],
        );
        view.session_turn_limits.insert("current".into(), 10);
        view.draft_images.insert("current".into(), Vec::new());
        view.focus_composer(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = |visual: &mut VisualTestContext, label| {
        visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some(label))
                .map(|item| item.bounds())
        })
    };
    let right_click = |visual: &mut VisualTestContext, pos| {
        visual.simulate_mouse_down(pos, MouseButton::Right, Default::default());
        visual.simulate_mouse_up(pos, MouseButton::Right, Default::default());
    };
    let next = visual.debug_bounds("session-row:next").unwrap();
    assert!(visual.debug_bounds("session-actions:next").is_none());
    right_click(&mut visual, next.center());
    let trigger = visual.debug_bounds("session-actions:next").unwrap();
    let delete = bounds(&mut visual, "删除会话").unwrap();
    assert!(delete.top() >= trigger.bottom());
    right_click(&mut visual, next.center());
    assert!(bounds(&mut visual, "删除会话").is_some());
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.open_session_menu.as_deref(), Some("next"));
            assert_eq!(view.state.active().unwrap().session.id, "current");
        })
        .unwrap();

    visual.simulate_keystrokes("escape");
    assert!(bounds(&mut visual, "删除会话").is_none());
    handle
        .update(&mut visual, |view, window, cx| {
            view.drafts["current"].update(cx, |input, cx| {
                assert!(input.focus_handle(cx).is_focused(window));
                input.replace_and_mark_text_in_range(None, "nihao", Some(5..5), window, cx);
                assert_eq!(input.marked_text_range(window, cx), Some(0..5));
                input.replace_text_in_range(None, "你好", window, cx);
                assert_eq!(input.value(), "你好");
            });
        })
        .unwrap();

    let other = visual.debug_bounds("session-row:other").unwrap();
    right_click(&mut visual, other.center());
    assert!(bounds(&mut visual, "删除会话").is_some());
    runtime.delete_session("other").unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx);
        })
        .unwrap();
    visual.run_until_parked();
    handle
        .update(&mut visual, |view, window, cx| {
            assert!(view.open_session_menu.is_none());
            assert!(view.drafts["current"]
                .read(cx)
                .focus_handle(cx)
                .is_focused(window));
        })
        .unwrap();

    for (selector, id, expected) in [
        ("session-row:current", "current", Some("next")),
        ("session-row:next", "next", None),
    ] {
        let row = visual.debug_bounds(selector).unwrap();
        right_click(&mut visual, row.center());
        let delete = bounds(&mut visual, "删除会话").unwrap();
        visual.simulate_click(delete.center(), Default::default());
        assert!(runtime.get_session(id).unwrap().is_some());
        visual.simulate_prompt_answer("删除");
        visual.run_until_parked();
        assert!(runtime.get_session(id).unwrap().is_none());
        assert!(bounds(&mut visual, "删除会话").is_none());
        handle
            .update(&mut visual, |view, window, cx| {
                // 手动派发实际运行时事件，避免测试依赖转发线程的调度时序。
                view.sync_events(events.try_iter(), window, cx);
                assert_eq!(
                    view.state.active().map(|row| row.session.id.as_str()),
                    expected
                );
                let composer = view.composer_id().unwrap();
                assert!(view.drafts[composer]
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window));
                assert!(!view.drafts.contains_key(id));
                assert!(!view.draft_images.contains_key(id));
                assert!(!view.session_turn_limits.contains_key(id));
                assert!(view.open_session_menu.is_none());
                match expected {
                    Some(next) => assert_eq!(view.workspace_session_order["work"], [next]),
                    None => {
                        assert!(view.workspace_session_order.is_empty());
                        assert!(view.session_draft.is_some());
                    }
                }
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        assert!(visual.debug_bounds(selector).is_none());
        assert!(bounds(&mut visual, "已删除会话，关闭提示").is_some());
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

#[gpui_kit::test]
fn restored_sidebar_collapses_hide_sessions_and_persist_toggles_and_deletions(
    cx: &mut TestAppContext,
) {
    let store = SqliteStore::open_in_memory().unwrap();
    for id in ["top", "grouped"] {
        store
            .create_workspace(&Workspace {
                id: id.into(),
                name: id.into(),
                path: std::env::temp_dir().join(id),
                access_mode: AccessMode::ReadOnly,
                default_runner: None,
                group_id: None,
                sort_order: 0,
            })
            .unwrap();
        let mut session = sidebar_session(id, id, id);
        if id == "grouped" {
            session.updated_at_ms += 1;
            session.unread = true;
        }
        store.create_session(&session).unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let group = runtime.create_workspace_group("项目分组").unwrap();
    runtime
        .move_workspace("grouped", Some(&group.id), None)
        .unwrap();
    let events = runtime.subscribe();
    let workspaces = HashSet::from(["top".into()]);
    let groups = HashSet::from([group.id.clone()]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.sidebar_collapse_preferences.save(&workspaces, &groups);
        (view.collapsed_workspaces, view.collapsed_workspace_groups) =
            view.sidebar_collapse_preferences.load();
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.restore_startup_session(window, cx);
        assert_eq!(view.state.active().unwrap().session.id, "grouped");
        assert_eq!(view.collapsed_workspaces, workspaces);
        assert_eq!(view.collapsed_workspace_groups, groups);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds("session-row:top").is_none());
    assert!(visual.debug_bounds("workspace-header:grouped").is_none());
    assert!(visual.debug_bounds("session-row:grouped").is_none());

    let group_header: &'static str = format!("workspace-group-header:{}", group.id).leak();
    for (header, session) in [
        ("workspace-header:top", "session-row:top"),
        (group_header, "session-row:grouped"),
    ] {
        let button = visual.debug_bounds(header).unwrap().center();
        for expanded in [true, false] {
            visual.simulate_click(button, Default::default());
            visual.update(|window, cx| window.draw(cx).clear(cx));
            assert_eq!(visual.debug_bounds(session).is_some(), expanded);
            handle
                .update(&mut visual, |view, _, _| {
                    let expected_workspaces = if expanded && header != group_header {
                        HashSet::new()
                    } else {
                        workspaces.clone()
                    };
                    let expected_groups = if expanded && header == group_header {
                        HashSet::new()
                    } else {
                        groups.clone()
                    };
                    assert_eq!(view.collapsed_workspaces, expected_workspaces);
                    assert_eq!(view.collapsed_workspace_groups, expected_groups);
                    assert_eq!(
                        view.sidebar_collapse_preferences.load(),
                        (expected_workspaces, expected_groups)
                    );
                })
                .unwrap();
        }
    }

    runtime.remove_workspace("top").unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx);
            assert!(view.collapsed_workspaces.is_empty());
            assert_eq!(
                view.sidebar_collapse_preferences.load(),
                (HashSet::new(), groups)
            );
        })
        .unwrap();
    runtime.delete_workspace_group(&group.id).unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx);
            assert!(view.collapsed_workspace_groups.is_empty());
            assert_eq!(view.sidebar_collapse_preferences.load(), Default::default());
        })
        .unwrap();
}

#[gpui_kit::test]
fn session_notification_opens_a_collapsed_workspace_and_reveals_the_target_page(
    cx: &mut TestAppContext,
) {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "工作区".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    for index in 0..=6 {
        let id = format!("session-{index}");
        store
            .create_session(&sidebar_session(&id, "work", &id))
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(920.), px(680.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Settings, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.session_sort_mode = SessionSortMode::Title;
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for (source, stale) in [(View::Settings, false), (View::BotWeb, true)] {
        handle
            .update(&mut visual, |view, window, cx| {
                view.set_view(source, window, cx);
                view.toggle_workspace("work");
                if stale {
                    view.state
                        .sessions
                        .retain(|row| row.session.id != "session-6");
                }
                view.open_notification(
                    NotificationAction::OpenSession("session-6".into()),
                    window,
                    cx,
                );
                assert_eq!(view.view, View::Command);
                assert_eq!(view.state.active().unwrap().session.id, "session-6");
                assert!(!view.collapsed_workspaces.contains("work"));
                assert_eq!(view.sidebar_collapse_preferences.load(), Default::default());
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        assert!(visual.debug_bounds("session-row:session-6").is_some());
        handle
            .update(&mut visual, |view, _, _| {
                assert_eq!(view.workspace_session_limits["work"], 10);
            })
            .unwrap();
    }
}

#[gpui_kit::test]
fn locate_active_session_opens_groups_reveals_the_exact_row_and_keeps_the_main_view(
    cx: &mut TestAppContext,
) {
    let store = SqliteStore::open_in_memory().unwrap();
    for id in ["top", "target"] {
        store
            .create_workspace(&Workspace {
                id: id.into(),
                name: id.into(),
                path: std::env::temp_dir().join(id),
                access_mode: AccessMode::ReadOnly,
                default_runner: None,
                group_id: None,
                sort_order: 0,
            })
            .unwrap();
        for index in 0..9 {
            let name = format!("{id}-{index}");
            store
                .create_session(&sidebar_session(&name, id, &name))
                .unwrap();
        }
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let group = runtime.create_workspace_group("项目分组").unwrap();
    runtime
        .move_workspace("target", Some(&group.id), None)
        .unwrap();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(350.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::BotWeb, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.select(&runtime, "target-8").unwrap();
        view.runtime = Some(runtime);
        view.session_sort_mode = SessionSortMode::Title;
        view.toggle_workspace("target");
        view.toggle_workspace_group(&group.id);
        cx.set_reduce_motion(true);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds("session-row:target-8").is_none());
    let locate = visual.debug_bounds("locate-active-session").unwrap();
    assert!(locate.right() < visual.debug_bounds("session-sort").unwrap().left());
    visual.simulate_click(locate.center(), Default::default());
    visual.update(|window, cx| window.draw(cx).clear(cx));

    let row = visual.debug_bounds("session-row:target-8").unwrap();
    let viewport = visual.debug_bounds("sidebar-scroll").unwrap();
    assert!(row.top() >= viewport.top() && row.bottom() <= viewport.bottom());
    assert!(visual.debug_bounds("session-locate-highlight").is_some());
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.view, View::BotWeb);
            assert_eq!(view.state.active().unwrap().session.id, "target-8");
            assert!(!view.collapsed_workspace_groups.contains(&group.id));
            assert!(!view.collapsed_workspaces.contains("target"));
            assert_eq!(view.sidebar_collapse_preferences.load(), Default::default());
            assert_eq!(view.workspace_session_limits["target"], 10);
            assert!(view.sidebar_scroll.offset().y < px(0.));
        })
        .unwrap();
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds("session-locate-highlight").is_none());

    handle
        .update(&mut visual, |view, _, cx| {
            view.state.clear_selection();
            cx.notify();
            assert!(!view.locate_active_session(cx));
        })
        .unwrap();
    visual.simulate_click(locate.center(), Default::default());
    handle
        .update(&mut visual, |view, _, _| {
            assert!(view.located_session.is_none())
        })
        .unwrap();
}

#[gpui_kit::test]
fn workspace_and_group_drag_moves_and_reorders_the_sidebar(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    for (sort_order, id) in ["a", "b", "c"].into_iter().enumerate() {
        store
            .create_workspace(&Workspace {
                id: id.into(),
                name: id.into(),
                path: std::env::temp_dir().join(id),
                access_mode: AccessMode::ReadOnly,
                default_runner: None,
                group_id: None,
                sort_order: sort_order as i64,
            })
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let first = runtime.create_workspace_group("第一组").unwrap();
    let second = runtime.create_workspace_group("第二组").unwrap();
    let first_header = format!("workspace-group-header:{}", first.id).leak();
    let second_header = format!("workspace-group-header:{}", second.id).leak();
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(560.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let render = |visual: &mut VisualTestContext| {
        handle
            .update(visual, |view, window, cx| {
                view.sync_events(events.try_iter(), window, cx)
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    render(&mut visual);
    let (a, b, c) = (
        "workspace-header:a",
        "workspace-header:b",
        "workspace-header:c",
    );
    let order = |visual: &mut VisualTestContext, first, second| {
        assert!(
            visual.debug_bounds(first).unwrap().top() < visual.debug_bounds(second).unwrap().top()
        );
    };
    let drag = |visual: &mut VisualTestContext, source, target, vertical_offset| {
        let from = visual.debug_bounds(source).unwrap().center();
        visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(
            from + point(px(0.), px(5.)),
            MouseButton::Left,
            Default::default(),
        );
        assert!(visual.update(|_, cx| cx.has_active_drag()));
        visual.update(|window, cx| window.draw(cx).clear(cx));
        assert!(visual.debug_bounds("workspace-drag-preview").is_some());
        let to = visual.debug_bounds(target).unwrap().center() + point(px(0.), px(vertical_offset));
        visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
        assert!(!visual.update(|_, cx| cx.has_active_drag()));
        render(visual);
    };

    order(&mut visual, a, b);
    drag(&mut visual, b, a, -6.);
    order(&mut visual, b, a);

    drag(&mut visual, a, first_header, 0.);
    drag(&mut visual, c, first_header, 0.);
    order(&mut visual, a, c);
    drag(&mut visual, a, c, 6.);
    order(&mut visual, c, a);

    let collapse_second = visual.debug_bounds(second_header).unwrap().center();
    visual.simulate_click(collapse_second, Default::default());
    handle
        .update(&mut visual, |view, _, _| {
            assert!(view
                .sidebar_collapse_preferences
                .load()
                .1
                .contains(&second.id));
        })
        .unwrap();
    drag(&mut visual, a, second_header, 0.);
    handle
        .update(&mut visual, |view, _, _| {
            assert!(!view.collapsed_workspace_groups.contains(&second.id));
            assert_eq!(view.sidebar_collapse_preferences.load(), Default::default());
        })
        .unwrap();
    assert_eq!(
        runtime
            .list_workspaces()
            .unwrap()
            .into_iter()
            .find(|workspace| workspace.id == "a")
            .unwrap()
            .group_id,
        Some(second.id.clone())
    );
    drag(&mut visual, a, "workspace-drop-top-level", 0.);
    order(&mut visual, b, a);
    order(&mut visual, a, first_header);

    drag(&mut visual, second_header, first_header, -6.);
    order(&mut visual, second_header, first_header);
    assert_eq!(runtime.list_workspace_groups().unwrap()[0].id, second.id);
}

#[gpui_kit::test]
fn workspace_group_editor_and_context_menu_keep_member_sessions_when_deleted(
    cx: &mut TestAppContext,
) {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "项目".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    store
        .create_session(&sidebar_session("session", "work", "保留会话"))
        .unwrap();
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.focus_composer(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let render = |visual: &mut VisualTestContext| {
        handle
            .update(visual, |view, window, cx| {
                view.sync_events(events.try_iter(), window, cx)
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    let label = |visual: &mut VisualTestContext, name| {
        visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some(name))
                .map(|item| item.bounds())
                .unwrap()
        })
    };
    let context_menu = |visual: &mut VisualTestContext, selector| {
        let position = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_mouse_down(position, MouseButton::Right, Default::default());
        visual.simulate_mouse_up(position, MouseButton::Right, Default::default());
    };
    render(&mut visual);
    let create = visual.debug_bounds("new-workspace-group").unwrap().center();
    visual.simulate_click(create, Default::default());
    visual.simulate_input("projects");
    visual.simulate_keystrokes("enter");
    render(&mut visual);
    let group = runtime.list_workspace_groups().unwrap().remove(0);
    assert_eq!(group.name, "projects");
    let header = format!("workspace-group-header:{}", group.id).leak();
    runtime
        .move_workspace("work", Some(&group.id), None)
        .unwrap();
    render(&mut visual);
    assert!(visual.debug_bounds("session-row:session").is_some());

    context_menu(&mut visual, "workspace-header:work");
    let move_out = label(&mut visual, "移出分组");
    visual.simulate_click(move_out.center(), Default::default());
    render(&mut visual);
    assert!(runtime.list_workspaces().unwrap()[0].group_id.is_none());
    runtime
        .move_workspace("work", Some(&group.id), None)
        .unwrap();
    render(&mut visual);

    context_menu(&mut visual, header);
    let rename = label(&mut visual, "重命名分组");
    visual.simulate_click(rename.center(), Default::default());
    handle
        .update(&mut visual, |view, window, cx| {
            view.workspace_group_name.update(cx, |input, cx| {
                assert!(input.focus_handle(cx).is_focused(window));
                input.set_value("交付", window, cx);
            });
        })
        .unwrap();
    visual.simulate_keystrokes("enter");
    render(&mut visual);
    assert_eq!(runtime.list_workspace_groups().unwrap()[0].name, "交付");

    context_menu(&mut visual, header);
    let delete = label(&mut visual, "删除分组");
    visual.simulate_click(delete.center(), Default::default());
    visual.simulate_prompt_answer("取消");
    render(&mut visual);
    assert_eq!(runtime.list_workspace_groups().unwrap().len(), 1);
    context_menu(&mut visual, header);
    let delete = label(&mut visual, "删除分组");
    visual.simulate_click(delete.center(), Default::default());
    visual.simulate_prompt_answer("删除");
    visual.run_until_parked();
    render(&mut visual);
    assert!(runtime.list_workspace_groups().unwrap().is_empty());
    assert!(runtime.list_workspaces().unwrap()[0].group_id.is_none());
    assert!(visual.debug_bounds(header).is_none());
    assert!(visual.debug_bounds("session-row:session").is_some());
}

#[gpui_kit::test]
fn local_message_supports_drag_selection_and_copies_its_original_text_on_hover(
    cx: &mut TestAppContext,
) {
    use gpui_kit::base::TextSelection;

    let original = "第一行  保留空白\n第二行 **原文**  ";
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "工作区".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    let session = sidebar_session("session", "work", "会话");
    store.create_session(&session).unwrap();
    store
        .append_event(&SessionEvent {
            id: "local".into(),
            session_id: session.id.clone(),
            request_id: Some("request".into()),
            timestamp_ms: 0,
            kind: SessionEventKind::Prompt {
                sender: "你".into(),
                text: original.into(),
                images: Vec::new(),
            },
        })
        .unwrap();
    store
        .append_event(&SessionEvent {
            id: "reply".into(),
            session_id: session.id.clone(),
            request_id: Some("request".into()),
            timestamp_ms: 1000,
            kind: SessionEventKind::AssistantDelta {
                text: "**回复原文**".into(),
            },
        })
        .unwrap();
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let opening = cx.update(|cx| {
        use gpui_kit::{AppContext, Bounds, WindowBounds, WindowOptions};
        gpui_kit::init(cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(920.), px(680.)),
                ))),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    let mut view = TetherWindow::loading(window, cx, View::Command, false);
                    view.state = ConsoleState::load(&runtime).unwrap();
                    view.runtime = Some(runtime);
                    view.focus_composer(window, cx);
                    view
                })
            },
        )
    });
    let (handle, _) = cx.foreground_executor().block_test(opening).unwrap();
    let mut visual = VisualTestContext::from_window(handle, cx);
    let draw =
        |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
    let copy = |visual: &mut VisualTestContext| {
        visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|button| button.visible() && button.label() == Some("复制消息"))
                .map(|button| button.bounds())
        })
    };
    draw(&mut visual);
    assert!(copy(&mut visual).is_none());
    let text = visual.debug_bounds("local-prompt-text").unwrap();
    assert_eq!(text.size.height, px(38.));
    let from = point(text.left() + px(1.), text.top() + px(9.));
    let to = point(text.left() + px(65.), from.y);
    visual.simulate_mouse_move(from, None, Default::default());
    draw(&mut visual);
    assert_eq!(visual.debug_bounds("local-prompt-text"), Some(text));
    let button = copy(&mut visual).unwrap();
    assert!(button.right() < text.left());

    visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
    visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
    let selection = visual.update(TextSelection::selected_text);
    assert!(!selection.is_empty() && original.starts_with(&selection));
    let copy_keys = if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    };
    visual.simulate_keystrokes(copy_keys);
    assert_eq!(
        visual.read_from_clipboard().unwrap().text().as_deref(),
        Some(selection.trim())
    );

    visual.simulate_mouse_move(button.center(), None, Default::default());
    visual.simulate_click(button.center(), Default::default());
    assert_eq!(
        visual.read_from_clipboard().unwrap().text().as_deref(),
        Some(original)
    );
    draw(&mut visual);
    visual
        .update(|window, _| assert!(texts(window).iter().any(|text| text.text() == "已复制消息")));
    let reply = visual.debug_bounds("assistant-reply:reply").unwrap();
    let copy_reply = |visual: &mut VisualTestContext| {
        visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|button| button.visible() && button.label() == Some("复制回复"))
                .map(|button| button.bounds())
        })
    };
    assert!(copy_reply(&mut visual).is_none());
    visual.simulate_mouse_move(reply.center(), None, Default::default());
    draw(&mut visual);
    let button = copy_reply(&mut visual).unwrap();
    assert!(button.center().x < reply.center().x);
    visual.simulate_click(button.center(), Default::default());
    assert_eq!(
        visual.read_from_clipboard().unwrap().text().as_deref(),
        Some("**回复原文**")
    );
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
            call_id: None,
            kind: None,
            status: None,
            locations: vec![],
            content: vec![],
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

#[gpui_kit::test]
fn changed_file_capsules_open_a_finder_menu_and_report_missing_targets(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("known.md"), "").unwrap();
    let store = SqliteStore::open_in_memory().unwrap();
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (send, _) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(send)));
    runtime.detect_runners();
    let session = runtime
        .create_session(
            &workspace.id,
            "test-runner",
            SessionOrigin::Local,
            "改动文件",
            Some("test-model".into()),
            Some("high".into()),
        )
        .unwrap();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(800.), px(520.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.select_session(&session.id, window, cx);
        view.state
            .apply_event(
                &runtime,
                RuntimeEvent::SessionEventAppended(SessionEvent {
                    id: "changed-event".into(),
                    session_id: session.id.clone(),
                    request_id: None,
                    timestamp_ms: 0,
                    kind: SessionEventKind::Completed {
                        summary: "".into(),
                        changed_files: vec!["known.md".into(), "missing.md".into()],
                    },
                }),
                true,
            )
            .unwrap();
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw =
        |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
    draw(&mut visual);
    let known = visual.debug_bounds("changed-file:0").unwrap().center();
    let missing = visual.debug_bounds("changed-file:1").unwrap().center();
    visual.simulate_mouse_down(known, MouseButton::Right, Default::default());
    visual.simulate_mouse_up(known, MouseButton::Right, Default::default());
    visual.run_until_parked();
    draw(&mut visual);
    visual.update(|window, _| {
        assert!(snapshots(window)
            .iter()
            .any(|item| item.label() == Some("在 Finder 中显示") && item.visible()));
    });
    visual.simulate_keystrokes("escape");
    visual.simulate_click(missing, Default::default());
    draw(&mut visual);
    visual.update(|window, _| {
        assert!(texts(window)
            .iter()
            .any(|text| text.text() == "找不到此文件"));
    });
}

#[gpui_kit::test]
fn timeline_shows_thinking_until_progress_question_or_completion(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "工作区".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    let mut session = sidebar_session("session", "work", "会话");
    store.create_session(&session).unwrap();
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
    let update = |visual: &mut VisualTestContext, event| {
        handle
            .update(visual, |view, window, cx| {
                view.sync_events(std::iter::once(event), window, cx);
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    let prompt = || SessionEventKind::Prompt {
        sender: "你".into(),
        text: "继续".into(),
        images: Vec::new(),
    };
    let append = |visual: &mut VisualTestContext, request_id: &str, id, kind| {
        update(
            visual,
            RuntimeEvent::SessionEventAppended(SessionEvent {
                id: format!("{request_id}-{id}"),
                session_id: "session".into(),
                request_id: Some(request_id.into()),
                timestamp_ms: 0,
                kind,
            }),
        );
    };
    let thinking = "timeline-thinking";

    session.status = SessionStatus::Running;
    update(&mut visual, RuntimeEvent::SessionUpserted(session.clone()));
    assert!(visual.debug_bounds(thinking).is_some());

    for (request_id, progress) in [
        (
            "reply",
            SessionEventKind::AssistantDelta {
                text: "回复".into(),
            },
        ),
        (
            "thought",
            SessionEventKind::ThoughtDelta {
                text: "思考".into(),
            },
        ),
        (
            "tool",
            SessionEventKind::ToolCall {
                tool_name: "读取".into(),
                summary: "README.md".into(),
                ok: None,
                call_id: None,
                kind: None,
                status: None,
                locations: vec![],
                content: vec![],
            },
        ),
    ] {
        append(&mut visual, request_id, "prompt", prompt());
        assert!(visual.debug_bounds(thinking).is_some(), "{request_id}");
        append(&mut visual, request_id, "progress", progress);
        assert!(visual.debug_bounds(thinking).is_none(), "{request_id}");
    }

    append(&mut visual, "question", "prompt", prompt());
    assert!(visual.debug_bounds(thinking).is_some());
    let question_updated = |question| RuntimeEvent::QuestionUpdated {
        session_id: session.id.clone(),
        question,
    };
    update(
        &mut visual,
        question_updated(Some(PendingUserQuestion {
            question_id: "question".into(),
            session_id: session.id.clone(),
            request_id: "question".into(),
            message: None,
            questions: vec![UserQuestion {
                id: "details".into(),
                header: None,
                prompt: "还需要检查哪些内容？".into(),
                options: Vec::new(),
                multi_select: false,
                allow_custom: true,
                secret: false,
            }],
        })),
    );
    assert!(visual.debug_bounds("composer-question").is_some());
    assert!(visual.debug_bounds(thinking).is_none());
    update(&mut visual, question_updated(None));
    assert!(visual.debug_bounds(thinking).is_some());

    session.status = SessionStatus::Completed;
    update(&mut visual, RuntimeEvent::SessionUpserted(session));
    assert!(visual.debug_bounds(thinking).is_none());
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
            "remote-bot",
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
            call_id: None,
            kind: None,
            status: None,
            locations: vec![],
            content: vec![],
        },
        SessionEventKind::ThoughtDelta {
            text: "仅思考".into(),
        },
        SessionEventKind::Plan {
            entries: vec![tether_core::PlanEntry {
                content: "不计入正文".into(),
                status: tether_core::PlanStatus::Completed,
                priority: None,
            }],
        },
        SessionEventKind::Completed {
            summary: " ".into(),
            changed_files: vec![],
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
    let items = turn_minimap_items(&events, &starts, 2);
    assert_eq!(items.len(), 6);
    assert_eq!(items[0].preview, "先前的错误");
    assert_eq!(items[1].preview, format!("{first_line}…"));
    assert!(items[1].from_bot && !items[1].is_user);
    assert_eq!(items[2].preview, "收到。");
    assert!(!items[2].loaded);
    assert!(items[3].loaded && items[3].is_user);
    assert_eq!(items[3].preview, "图片消息");
    assert_eq!(items[3].length, 0);
    assert_eq!(items[4].preview, "合计字符数");
    assert_eq!(items[5].length, 81);
    assert_eq!(items[5].event_index, 10);
}

#[test]
fn minimap_splits_steered_replies_within_one_turn() {
    let prompt = |text: &str| SessionEventKind::Prompt {
        sender: "你".into(),
        text: text.into(),
        images: vec![],
    };
    let events: Vec<_> = [
        prompt("一"),
        SessionEventKind::AssistantDelta { text: "答".into() },
        prompt("二"),
        SessionEventKind::Plan { entries: vec![] },
        SessionEventKind::AssistantDelta { text: " ".into() },
        SessionEventKind::AssistantDelta {
            text: "答二".into(),
        },
        SessionEventKind::AssistantDelta { text: "续".into() },
        prompt("三"),
        SessionEventKind::Completed {
            summary: "摘要".into(),
            changed_files: vec![],
        },
    ]
    .into_iter()
    .enumerate()
    .map(|(i, kind)| SessionEvent {
        id: i.to_string(),
        session_id: "s".into(),
        request_id: Some("r".into()),
        timestamp_ms: 0,
        kind,
    })
    .collect();
    let items = turn_minimap_items(&events, &session_turn_starts(&events), 0);
    assert_eq!(items.len(), 6);
    for (i, (event, length)) in [(0, 1), (1, 1), (2, 1), (5, 3), (7, 1), (8, 2)]
        .into_iter()
        .enumerate()
    {
        let item = &items[i];
        assert_eq!(
            (item.index, item.turn_index, item.event_index),
            (i, 0, event)
        );
        assert_eq!((item.is_user, item.length), (i % 2 == 0, length));
    }
}

#[test]
fn minimap_browsing_marks_the_turn_at_the_top_of_the_viewport() {
    let offsets = [(2, px(68.)), (3, px(240.)), (4, px(780.)), (5, px(999.))];
    let active = |scroll_top| active_turn_index(&offsets, px(scroll_top));
    assert_eq!(active(0.), Some(2)); // 顶部还有加载历史的按钮
    assert_eq!(active(239.), Some(2));
    assert_eq!(active(240.), Some(3));
    assert_eq!(active(720.), Some(3)); // 长回复中途保持当前轮
    assert_eq!(active(780.), Some(4));
    assert_eq!(active(998.), Some(4));
    assert_eq!(active(999.), Some(5));
    assert_eq!(active_turn_index(&[], px(0.)), None);
}

#[test]
fn distinguishes_local_prompt_senders_from_remote_bot_ids() {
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
    for sender in ["remote-bot", "custom-adapter", "本地 Bot"] {
        assert!(!is_local_prompt_sender(sender), "{sender:?}");
    }
}

#[test]
fn process_runs_follow_request_and_timeline_boundaries() {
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
                call_id: None,
                kind: None,
                status: None,
                locations: vec![],
                content: vec![],
            },
        )
    };
    let thought = |id, request, text: &str| {
        event(
            id,
            request,
            SessionEventKind::ThoughtDelta { text: text.into() },
        )
    };
    let events = [
        thought("plan", Some("first"), "先读取"),
        tool("read", Some("first"), "读取", "README.md", Some(true)),
        thought("review", Some("first"), "再检查"),
        tool("check", Some("first"), "检查", "cargo check", Some(false)),
        event(
            "reply",
            Some("first"),
            SessionEventKind::AssistantDelta {
                text: "回答".into(),
            },
        ),
        tool("inspect", Some("first"), "查看", "Cargo.toml", Some(true)),
        thought("thought", Some("first"), "思考"),
        tool("next", Some("second"), "读取", "AGENTS.md", Some(true)),
        thought("legacy-a", None, "旧记录"),
        tool("legacy-b", None, "读取", "b", Some(true)),
    ];
    for (index, expected) in [
        (0, &["plan", "read", "review", "check"][..]),
        (5, &["inspect", "thought"]),
        (7, &["next"]),
        (8, &["legacy-a"]),
        (9, &["legacy-b"]),
    ] {
        let run = process_run(&events[index..]).unwrap();
        assert_eq!(
            run.events
                .iter()
                .map(|event| event.id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }
    assert!(process_run(&events[4..]).is_none());
    assert!(process_run(&[]).is_none());
    for kind in [
        SessionEventKind::Prompt {
            sender: "你".into(),
            text: "开始".into(),
            images: Vec::new(),
        },
        SessionEventKind::Completed {
            summary: String::new(),
            changed_files: Vec::new(),
        },
        SessionEventKind::Failed {
            message: "失败".into(),
        },
        SessionEventKind::Cancelled,
    ] {
        let boundary = [
            events[0].clone(),
            event("boundary", Some("first"), kind),
            events[1].clone(),
        ];
        assert_eq!(process_run(&boundary).unwrap().events.len(), 1);
        assert!(process_run(&boundary[1..]).is_none());
    }
}

#[test]
fn process_header_tracks_running_tool_and_tail_thought() {
    let event = |kind| SessionEvent {
        id: String::new(),
        session_id: "session".into(),
        request_id: Some("request".into()),
        timestamp_ms: 0,
        kind,
    };
    let thought = |text: &str| event(SessionEventKind::ThoughtDelta { text: text.into() });
    let tool = |name: &str, summary: &str, ok| {
        event(SessionEventKind::ToolCall {
            tool_name: name.into(),
            summary: summary.into(),
            ok,
            call_id: None,
            kind: None,
            status: None,
            locations: vec![],
            content: vec![],
        })
    };
    let assert_header =
        |run: &crate::ui::chat::process::ProcessRun<'_>, live, at_tail, icon, title, running| {
            let (actual_icon, actual_title, actual_running) = run.header(live, at_tail);
            assert!(actual_icon == icon);
            assert_eq!(actual_title, title);
            assert_eq!(actual_running, running);
        };
    let mut events = [
        thought("检查项目"),
        tool("读取", "README.md", None),
        tool("测试", "cargo test\n细节", None),
        thought("\n核对结果\n完整过程"),
    ];
    let run = process_run(&events).unwrap();
    assert_header(
        &run,
        true,
        true,
        AppIcon::Wrench,
        "正在执行 · 测试 cargo test",
        true,
    );
    assert_header(
        &run,
        false,
        true,
        AppIcon::Wrench,
        "已思考并执行 2 个步骤",
        false,
    );
    events[1] = tool("读取", "README.md", Some(true));
    events[2] = tool("测试", "cargo test\n细节", Some(false));
    let run = process_run(&events).unwrap();
    assert_header(
        &run,
        true,
        true,
        AppIcon::Sparkles,
        "正在思考 · 核对结果",
        true,
    );
    assert_header(
        &run,
        true,
        false,
        AppIcon::Wrench,
        "已思考并执行 2 个步骤",
        false,
    );
    assert_header(
        &process_run(&events[1..3]).unwrap(),
        true,
        true,
        AppIcon::Wrench,
        "已执行 2 个步骤",
        false,
    );
    assert_header(
        &process_run(&events[2..3]).unwrap(),
        false,
        true,
        AppIcon::Wrench,
        "测试 cargo test",
        false,
    );
    let thoughts = [events[0].clone(), thought(" \n")];
    let run = process_run(&thoughts).unwrap();
    assert_header(&run, true, true, AppIcon::Sparkles, "正在思考", true);
    assert_header(
        &run,
        false,
        true,
        AppIcon::Sparkles,
        "已归纳 2 段思考",
        false,
    );
}

#[test]
fn only_long_bot_prompts_get_a_unicode_safe_excerpt() {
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
fn timeline_discloses_bot_prompts_and_mixed_process_items_independently(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    let workspace = Workspace {
        id: "workspace".into(),
        name: "工作区".into(),
        path: std::env::temp_dir(),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
        group_id: None,
        sort_order: 0,
    };
    store.create_workspace(&workspace).unwrap();
    let session = Session {
        id: "session".into(),
        title: "会话".into(),
        workspace_id: workspace.id,
        runner_id: "test-runner".into(),
        title_customized: false,
        has_bot_prompt: true,
        owner_plugin: None,
        origin: SessionOrigin::Bot {
            bot_id: "test-bot".into(),
        },
        status: SessionStatus::Completed,
        external_session_id: None,
        model: None,
        thinking_level: None,
        service_tier: None,
        permission_mode: None,
        unread: false,
        created_at_ms: 0,
        updated_at_ms: 0,
        last_attention_at_ms: None,
    };
    store.create_session(&session).unwrap();
    let prompt = |text: &str| SessionEventKind::Prompt {
        sender: "test-bot".into(),
        text: text.into(),
        images: Vec::new(),
    };
    let tool = |summary: &str, ok| SessionEventKind::ToolCall {
        tool_name: "读取文件".into(),
        summary: summary.into(),
        ok: Some(ok),
        call_id: None,
        kind: None,
        status: None,
        locations: vec![],
        content: vec![tether_core::ToolCallContent::Diff {
            path: "README.md".into(),
            old_text: None,
            new_text: None,
            patch: Some("+新增".into()),
            truncated: None,
            original_bytes: None,
        }],
    };
    let thought = |text: &str| SessionEventKind::ThoughtDelta { text: text.into() };
    for (id, kind) in [
        ("short", prompt("请继续。")),
        (
            "long",
            prompt("检查工作区\n检查时间线\n核对状态\n查看结果\n整理报告"),
        ),
        (
            "plan",
            SessionEventKind::Plan {
                entries: vec![tether_core::PlanEntry {
                    content: "单会话计划".into(),
                    status: tether_core::PlanStatus::Completed,
                    priority: None,
                }],
            },
        ),
        ("thought-a", thought("先梳理目录\n完整目录思考")),
        ("step-a", tool("README.md\n完整读取结果", true)),
        ("thought-b", thought("再核对配置\n完整配置思考")),
        ("step-b", tool("Cargo.toml", false)),
        (
            "reply",
            SessionEventKind::AssistantDelta {
                text: "已检查。".into(),
            },
        ),
        ("standalone", thought("单条思考\n单条思考全文")),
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
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let handle = cx.open_window(size(px(820.), px(1150.)), |window, cx| {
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
    for selector in [
        "disclosure:thought-a",
        "disclosure:step-a",
        "disclosure:thought-b",
        "disclosure:step-b",
    ] {
        assert!(visual.debug_bounds(selector).is_none());
    }
    assert!(visual.debug_bounds("process-group:standalone").is_none());
    assert!(visual.debug_bounds("disclosure:standalone").is_some());
    visual.update(|window, _| {
        let elements = snapshots(window);
        for label in ["已思考并执行 2 个步骤，已完成", "单条思考，已归纳"] {
            assert!(elements
                .iter()
                .any(|item| item.visible() && item.label() == Some(label)));
        }
        let texts = texts(window);
        assert!(texts
            .iter()
            .any(|item| item.visible() && item.text() == "单会话计划"));
        assert!(texts
            .iter()
            .any(|item| item.visible() && item.text() == "已检查。"));
        assert!(!texts
            .iter()
            .any(|item| item.text().contains("单条思考全文")));
    });
    let group = visual.debug_bounds("process-group:thought-a").unwrap();
    visual.simulate_click(group.center(), Default::default());
    redraw(&mut visual);
    let thought = visual.debug_bounds("disclosure:thought-a").unwrap();
    let step = visual.debug_bounds("disclosure:step-a").unwrap();
    let next_thought = visual.debug_bounds("disclosure:thought-b").unwrap();
    let next_step = visual.debug_bounds("disclosure:step-b").unwrap();
    for (previous, next) in [
        (group, thought),
        (thought, step),
        (step, next_thought),
        (next_thought, next_step),
    ] {
        assert!(next.top() >= previous.bottom());
    }
    visual.update(|window, _| {
        let elements = snapshots(window);
        for label in [
            "先梳理目录，已归纳",
            "读取文件，README.md，已完成",
            "再核对配置，已归纳",
            "读取文件，Cargo.toml，失败",
        ] {
            assert!(elements
                .iter()
                .any(|item| item.visible() && item.label() == Some(label)));
        }
    });
    visual.simulate_click(thought.center(), Default::default());
    redraw(&mut visual);
    redraw(&mut visual);
    let step = visual.debug_bounds("disclosure:step-a").unwrap();
    visual.simulate_click(step.center(), Default::default());
    redraw(&mut visual);
    redraw(&mut visual);
    visual.update(|window, _| {
        let texts = texts(window);
        for detail in [
            "先梳理目录\n完整目录思考",
            "README.md\n完整读取结果",
            "          +新增",
        ] {
            assert!(texts
                .iter()
                .any(|item| item.visible() && item.text() == detail));
        }
    });
    let prompt = visual.debug_bounds("prompt:long").unwrap();
    visual.simulate_click(prompt.center(), Default::default());
    visual.update(|window, cx| {
        let view = window.root::<TetherWindow>().unwrap().unwrap();
        let expanded = &view.read(cx).expanded_events;
        assert!(expanded.contains_key("prompt:long"));
        assert!(expanded.contains_key("process-group:thought-a"));
        assert!(expanded.contains_key("thought-a"));
        assert!(expanded.contains_key("step-a"));
        assert!(!expanded.contains_key("thought-b"));
    });
    redraw(&mut visual);
    let group = visual.debug_bounds("process-group:thought-a").unwrap();
    visual.simulate_click(group.center(), Default::default());
    redraw(&mut visual);
    assert!(visual.debug_bounds("disclosure:thought-a").is_none());
    let group = visual.debug_bounds("process-group:thought-a").unwrap();
    visual.simulate_click(group.center(), Default::default());
    redraw(&mut visual);
    redraw(&mut visual);
    visual.update(|window, _| {
        assert!(texts(window)
            .iter()
            .any(|item| item.visible() && item.text() == "先梳理目录\n完整目录思考"));
    });
}

const MINIMAP_TEST_SESSIONS: &[(&str, i64)] =
    &[("empty", 0), ("one", 1), ("many", 7), ("overflow", 22)];

fn minimap_test_runtime(sessions: &[(&str, i64)]) -> Arc<TetherRuntime> {
    let store = SqliteStore::open_in_memory().unwrap();
    let workspace = Workspace {
        id: "workspace".into(),
        name: "工作区".into(),
        path: std::env::temp_dir(),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
        group_id: None,
        sort_order: 0,
    };
    store.create_workspace(&workspace).unwrap();
    for &(id, turns) in sessions {
        store
            .create_session(&Session {
                id: id.into(),
                title: id.into(),
                workspace_id: workspace.id.clone(),
                runner_id: "test-runner".into(),
                title_customized: false,
                has_bot_prompt: turns > 1 || matches!(id, "long-one" | "long-image"),
                owner_plugin: None,
                origin: SessionOrigin::Local,
                status: SessionStatus::Completed,
                external_session_id: None,
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                unread: false,
                created_at_ms: 0,
                updated_at_ms: 0,
                last_attention_at_ms: None,
            })
            .unwrap();
        for index in 0..turns {
            let sender = if index == 0 && (turns > 1 || matches!(id, "long-one" | "long-image")) {
                "test-bot"
            } else {
                "你"
            };
            let text = if matches!(id, "long-one" | "long-image") {
                "这是可展开的 Bot 指令。\n\n".repeat(12)
            } else if sender == "你" {
                format!("第 {} 轮指令", index + 1)
            } else {
                "检查工作区\n检查时间线\n核对状态\n查看结果\n整理报告".into()
            };
            let reply = match id {
                "long-one" => format!(
                    "{}\n\n",
                    "这一段 Markdown 正文会根据窗口宽度换行。".repeat(4)
                )
                .repeat(18),
                "many" if index % 2 == 0 => "这是用于滚动定位的会话正文。\n\n".repeat(18),
                "overflow" if index + 1 == turns => "这是用于滚动定位的会话正文。\n\n".repeat(18),
                _ => "收到。".into(),
            };
            let prompt = SessionEventKind::Prompt {
                sender: sender.into(),
                text,
                images: (id == "long-image")
                    .then(|| ImageAttachment {
                        path: std::env::temp_dir().join("tether-collapsed-prompt-test.png"),
                        name: Some("长指令附件.png".into()),
                        mime_type: "image/png".into(),
                    })
                    .into_iter()
                    .collect(),
            };
            let process = [
                (
                    "thought",
                    SessionEventKind::ThoughtDelta {
                        text: "检查上下文".into(),
                    },
                ),
                (
                    "tool",
                    SessionEventKind::ToolCall {
                        tool_name: "读取".into(),
                        summary: "README.md".into(),
                        ok: Some(true),
                        call_id: None,
                        kind: None,
                        status: None,
                        locations: vec![],
                        content: vec![],
                    },
                ),
            ];
            for (part, kind) in [("prompt", prompt)]
                .into_iter()
                .chain((id == "many").then_some(process).into_iter().flatten())
                .chain([("reply", SessionEventKind::AssistantDelta { text: reply })])
            {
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

    Arc::new(TetherRuntime::new(store).unwrap())
}

#[gpui_kit::test]
fn session_state_reclaims_only_empty_drafts_and_keeps_turn_anchors(cx: &mut TestAppContext) {
    let ids = [
        "empty", "typed", "picture", "a", "b", "c", "d", "e", "f", "g", "h", "i",
    ];
    let runtime = minimap_test_runtime(&ids.map(|id| (id, 1)));
    let attachment = runtime
        .stage_draft_image(b"image", "image/png", None)
        .unwrap();
    cx.update(gpui_kit::init);
    cx.open_window(size(px(900.), px(680.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        for id in ids {
            view.select_session(id, window, cx);
            let anchor = if id == "empty" {
                ReadingAnchor::Latest
            } else {
                ReadingAnchor::Turn(format!("{id}-0-prompt"))
            };
            view.session_viewports
                .insert(id.into(), super::ChatViewport::new(anchor.clone()));
            view.session_reading_anchors.insert(id.into(), anchor);
            view.session_turn_limits.insert(id.into(), 30);
            view.toggle_event(&format!("key-{id}"), cx);
            if id == "typed" {
                view.drafts[id].update(cx, |state, cx| state.set_value(" ", window, cx));
            }
            if id == "picture" {
                view.draft_images
                    .insert(id.into(), vec![attachment.clone()]);
            }
        }
        assert!(!view.drafts.contains_key("empty"));
        assert_eq!(view.drafts["typed"].read(cx).value().as_ref(), " ");
        assert!(view.drafts.contains_key("picture"));
        assert!(Arc::ptr_eq(&view.draft_images["picture"][0], &attachment));
        assert!(!view.session_turn_limits.contains_key("empty"));
        assert_eq!(view.session_turn_limits["typed"], 30);
        assert_eq!(view.session_reading_anchors.len(), ids.len());
        assert_eq!(
            view.session_reading_anchors["typed"],
            ReadingAnchor::Turn("typed-0-prompt".into())
        );
        assert!(!view.session_viewports.contains_key("typed"));
        assert!(!view.expanded_events.contains_key("key-typed"));
        assert!(
            view.session_viewports.contains_key("i") && view.expanded_events.contains_key("key-i")
        );
        assert_eq!(view.session_viewports.len(), 9);
        view
    });
}

#[gpui_kit::test]
fn collapsed_external_prompt_keeps_its_attachment_visible(cx: &mut TestAppContext) {
    let runtime = minimap_test_runtime(&[("long-image", 1)]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(680.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.select_session("long-image", window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds("prompt:long-image-0-prompt").is_some());
    assert!(handle
        .read_with(&visual, |view, _| view.expanded_events.is_empty())
        .unwrap());
    assert!(
        visual.update(|window, _| snapshots(window).iter().any(|item| {
            item.visible() && item.label() == Some("打开图片 长指令附件.png")
        }))
    );
}

#[gpui_kit::test]
fn minimap_jumps_across_history_and_tracks_timeline_scroll(cx: &mut TestAppContext) {
    let runtime = minimap_test_runtime(MINIMAP_TEST_SESSIONS);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(740.)), |window, cx| {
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
        hover_minimap(visual);
        let active = visual.debug_bounds("turn-minimap-active").unwrap();
        let center = visual.debug_bounds(selector).unwrap().center();
        assert!((active.center().x - center.x).abs() <= px(0.5));
        assert!((active.center().y - center.y).abs() <= px(0.5));
    };

    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
    select("one", &mut visual);
    assert!(painted_thumb(&mut visual).is_none());
    assert!(visual.debug_bounds("turn-minimap").is_none());
    hover_minimap(&mut visual);
    visual.executor().advance_clock(Duration::from_millis(200));
    draw(&mut visual);
    let timeline = visual.debug_bounds("timeline").unwrap();
    let rail = visual.debug_bounds("turn-minimap").unwrap();
    assert_eq!(rail.size.height, px(48.));
    assert!((rail.center().y - timeline.center().y).abs() <= px(0.5));
    for (selector, source) in [("turn-minimap:0", "你"), ("turn-minimap:1", "AI")] {
        let row = visual.debug_bounds(selector).unwrap();
        visual.simulate_mouse_move(row.center(), None, Default::default());
        draw(&mut visual);
        let card = visual.debug_bounds("turn-minimap-preview").unwrap();
        assert!((card.center().y - row.center().y).abs() <= px(0.5));
        visual.update(|window, _| {
            assert!(texts(window).into_iter().any(
                |text| text.visible() && text.text().contains(&format!("第 1 轮 · {source}："))
            ));
        });
    }
    for y in [rail.top() - px(1.), rail.bottom()] {
        visual.simulate_mouse_move(point(rail.center().x, y), None, Default::default());
        draw(&mut visual);
        assert!(visual.debug_bounds("turn-minimap-preview").is_none());
    }
    visual.simulate_mouse_move(timeline.center(), None, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
    assert_eq!(
        visual.debug_bounds("turn-minimap-exit:0").unwrap().top(),
        rail.top()
    );
    select("many", &mut visual);
    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
    assert!(painted_thumb(&mut visual).is_some());
    hover_minimap(&mut visual);
    for index in 0..14 {
        let selector = format!("turn-minimap:{index}").leak();
        assert!(visual.debug_bounds(selector).is_some());
    }
    assert!(visual.debug_bounds("turn-minimap:14").is_none());
    assert!(visual.debug_bounds("prompt:many-0-prompt").is_none());
    assert!(visual
        .debug_bounds("process-group:many-0-thought")
        .is_none());
    assert_active(&mut visual, "turn-minimap:13");

    // 第二轮的回答尚未加载。切回时清掉扩页数量，仅靠事件锚点恢复。
    let answer = visual.debug_bounds("turn-minimap:3").unwrap();
    visual.simulate_click(answer.center(), Default::default());
    for _ in 0..3 {
        draw(&mut visual);
    }
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.session_turn_limits["many"], 6);
            assert_eq!(
                view.session_reading_anchors["many"],
                ReadingAnchor::Turn("many-1-reply".into())
            );
            view.session_turn_limits.remove("many");
        })
        .unwrap();
    select("one", &mut visual);
    select("many", &mut visual);
    for _ in 0..3 {
        draw(&mut visual);
    }
    assert_active(&mut visual, "turn-minimap:3");
    assert!(visual.debug_bounds("turn-prompt:many-0-prompt").is_none());
    let reply = visual.debug_bounds("assistant-reply:many-1-reply").unwrap();
    assert!((reply.top() - visual.debug_bounds("timeline").unwrap().top()).abs() <= px(1.));
    let first = visual.debug_bounds("turn-minimap:0").unwrap();
    visual.simulate_click(first.center(), Default::default());
    draw(&mut visual);
    draw(&mut visual);
    draw(&mut visual);
    let timeline = visual.debug_bounds("timeline").unwrap();
    let rail = visual.debug_bounds("turn-minimap").unwrap();
    let composer = visual.debug_bounds("composer").unwrap();
    let first_prompt = visual.debug_bounds("turn-prompt:many-0-prompt").unwrap();
    let first_group = visual.debug_bounds("process-group:many-0-thought").unwrap();
    assert!(first_group.top() >= first_prompt.bottom());
    assert!(first_prompt.right() < rail.left());
    assert!(rail.bottom() < composer.top());
    assert!((first_prompt.top() - timeline.top()).abs() <= px(1.));
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(
                view.session_reading_anchors["many"],
                ReadingAnchor::Turn("many-0-prompt".into())
            );
        })
        .unwrap();
    assert_active(&mut visual, "turn-minimap:0");

    let last = visual.debug_bounds("turn-minimap:13").unwrap();
    visual.simulate_click(last.center(), Default::default());
    draw(&mut visual);
    handle
        .update(&mut visual, |view, _, _| {
            let scroll = &view.session_viewports["many"].timeline_scroll;
            assert!(scroll.max_offset().y > px(540.));
            assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        })
        .unwrap();
    assert_active(&mut visual, "turn-minimap:13");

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
    hover_minimap(&mut visual);
    let rail = visual.debug_bounds("turn-minimap").unwrap();
    let latest = visual.debug_bounds("turn-minimap:43").unwrap();
    assert!(rail.contains(&latest.center()));
    let offset = visual.update(|window, cx| {
        let view = window.root::<TetherWindow>().unwrap().unwrap();
        view.read(cx).session_viewports["overflow"]
            .timeline_scroll
            .offset()
            .y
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
            assert_eq!(
                view.session_viewports["overflow"]
                    .timeline_scroll
                    .offset()
                    .y,
                offset
            );
        })
        .unwrap();

    visual.simulate_event(ScrollEvent {
        position: rail.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-300.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap:0").unwrap().top() < rail.top());
    visual.simulate_resize(size(px(820.), px(1600.)));
    draw(&mut visual);
    hover_minimap(&mut visual);
    let rail = visual.debug_bounds("turn-minimap").unwrap();
    assert_eq!(rail.size.height, px(44. * 24.));
    assert_eq!(
        visual.debug_bounds("turn-minimap:0").unwrap().top(),
        rail.top()
    );
    assert!(
        (rail.center().y - visual.debug_bounds("timeline").unwrap().center().y).abs() <= px(0.5)
    );
    select("one", &mut visual);
    hover_minimap(&mut visual);
    let rail = visual.debug_bounds("turn-minimap").unwrap();
    assert_eq!(rail.size.height, px(48.));
    assert!(
        (rail.center().y - visual.debug_bounds("timeline").unwrap().center().y).abs() <= px(0.5)
    );
    handle
        .update(&mut visual, |view, window, cx| {
            view.begin_session(window, cx)
        })
        .unwrap();
    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
}

#[gpui_kit::test]
fn minimap_shares_the_edge_with_dragging_and_keyboard_navigation(cx: &mut TestAppContext) {
    let runtime = minimap_test_runtime(MINIMAP_TEST_SESSIONS);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.select_session("overflow", window, cx);
        view
    });
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |v: &mut VisualTestContext| {
        for _ in 0..3 {
            v.update(|w, cx| {
                gpui_kit::base::test_support::begin_frame(w);
                w.draw(cx).clear(cx)
            });
        }
    };
    draw(&mut visual);
    let scroll = handle
        .read_with(&visual, |view, _| {
            view.session_viewports["overflow"].timeline_scroll.clone()
        })
        .unwrap();
    let timeline = visual.debug_bounds("timeline").unwrap();
    let thumb = painted_thumb(&mut visual).unwrap();
    assert!(thumb.size.height < timeline.size.height);
    let hover = |v: &mut VisualTestContext, pos| {
        v.simulate_mouse_move(pos, None, Default::default());
        draw(v);
    };
    hover(&mut visual, thumb.center());
    let rail = visual.debug_bounds("turn-minimap").unwrap();
    assert!(rail.right() < thumb.left());
    let pointer = rail.center();
    hover(&mut visual, pointer);
    let preview = |v: &mut VisualTestContext| {
        let card = v.debug_bounds("turn-minimap-preview").unwrap();
        assert!(card.right() < rail.left() && card.left() >= timeline.left());
        assert!((card.center().y - pointer.y).abs() <= px(12.));
        v.update(|window, _| {
            texts(window)
                .into_iter()
                .rfind(|t| {
                    t.visible() && card.contains(&t.bounds().center()) && t.text().contains("轮 ·")
                })
                .unwrap()
                .text()
                .to_owned()
        })
    };
    let before = preview(&mut visual);
    visual.simulate_event(ScrollEvent {
        position: pointer,
        delta: ScrollDelta::Pixels(point(px(0.), px(86.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert_ne!(preview(&mut visual), before);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    hover(&mut visual, thumb.center());
    assert!(visual.debug_bounds("turn-minimap").is_some());
    assert!(visual.debug_bounds("turn-minimap-preview").is_none());
    hover(&mut visual, timeline.center());
    assert!(visual.debug_bounds("turn-minimap").is_none());
    hover(&mut visual, pointer);
    assert!(visual.debug_bounds("turn-minimap-preview").is_some());
    visual.simulate_mouse_down(thumb.center(), MouseButton::Left, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
    assert!(visual.debug_bounds("turn-minimap-preview").is_none());
    visual.simulate_mouse_move(pointer, Some(MouseButton::Left), Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
    visual.simulate_mouse_up(timeline.center(), MouseButton::Left, Default::default());
    draw(&mut visual);
    assert!(scroll.offset().y < px(0.) && scroll.offset().y > -scroll.max_offset().y);
    hover(&mut visual, thumb.center());
    assert!(visual.debug_bounds("turn-minimap").is_some());
    visual.simulate_click(
        point(thumb.center().x, timeline.bottom() - px(2.)),
        Default::default(),
    );
    draw(&mut visual);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    hover(&mut visual, timeline.center());
    handle
        .update(&mut visual, |view, window, cx| {
            view.timeline_focus.focus(window, cx)
        })
        .unwrap();
    for _ in 0..32 {
        visual.update(|window, cx| window.focus_next(cx));
        draw(&mut visual);
        if visual.debug_bounds("turn-minimap").is_some() {
            break;
        }
    }
    assert!(visual.debug_bounds("turn-minimap").is_some());
    for key in ["enter", "up", "enter"] {
        visual.simulate_keystrokes(key);
        visual.simulate_event(gpui_kit::KeyUpEvent {
            keystroke: gpui_kit::Keystroke::parse(key).unwrap(),
        });
        draw(&mut visual);
        assert!(
            visual.debug_bounds("turn-minimap-preview").is_some(),
            "{key}"
        );
    }
    let active = visual.debug_bounds("turn-minimap-active").unwrap();
    assert!(visual
        .debug_bounds("turn-minimap:42")
        .unwrap()
        .contains(&active.center()));
    visual.simulate_keystrokes("escape");
    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
    assert!(handle
        .update(&mut visual, |view, window, _| view
            .timeline_focus
            .is_focused(window))
        .unwrap());
}

#[gpui_kit::test]
fn minimap_restores_each_session_and_follows_unread_and_live_replies(cx: &mut TestAppContext) {
    let runtime = minimap_test_runtime(MINIMAP_TEST_SESSIONS);
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.session_sort_mode = SessionSortMode::Manual;
        view.workspace_session_order.insert(
            "workspace".into(),
            ["overflow", "many", "one", "empty"]
                .map(str::to_owned)
                .into(),
        );
        view.select_session("many", window, cx);
        window.activate_window();
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |visual: &mut VisualTestContext| {
        for _ in 0..3 {
            visual.update(|window, cx| window.draw(cx).clear(cx));
        }
    };
    let click = |visual: &mut VisualTestContext, selector| {
        let bounds = visual.debug_bounds(selector).unwrap();
        visual.simulate_click(bounds.center(), Default::default());
        draw(visual);
    };
    let wheel = |visual: &mut VisualTestContext, selector, delta| {
        let bounds = visual.debug_bounds(selector).unwrap();
        visual.simulate_event(ScrollEvent {
            position: bounds.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: Default::default(),
        });
        draw(visual);
    };
    let position = |visual: &mut VisualTestContext, id: &str| {
        visual.update(|window, cx| {
            let view = window.root::<TetherWindow>().unwrap().unwrap();
            let scroll = &view.read(cx).session_viewports[id].timeline_scroll;
            (-scroll.offset().y, scroll.max_offset().y)
        })
    };
    let assert_many_prompt_at_top = |visual: &mut VisualTestContext| {
        let timeline = visual.debug_bounds("timeline").unwrap();
        let prompt = visual.debug_bounds("turn-prompt:many-4-prompt").unwrap();
        assert!((prompt.top() - timeline.top()).abs() <= px(1.));
    };
    let active = |visual: &mut VisualTestContext, selector| {
        hover_minimap(visual);
        let rail = visual.debug_bounds("turn-minimap").unwrap();
        let marker = visual.debug_bounds("turn-minimap-active").unwrap();
        let item = visual.debug_bounds(selector).unwrap();
        assert!(
            (marker.center().y - item.center().y).abs() <= px(0.5),
            "{selector}"
        );
        assert!(
            item.top() >= rail.top() && item.bottom() <= rail.bottom(),
            "{selector}: {item:?} 落在导航条 {rail:?} 外"
        );
    };
    let prompt = |index| {
        RuntimeEvent::SessionEventAppended(SessionEvent {
            id: format!("overflow-{index}-prompt"),
            session_id: "overflow".into(),
            request_id: Some(format!("overflow-{index}")),
            timestamp_ms: index,
            kind: SessionEventKind::Prompt {
                sender: "远程 Bot".into(),
                text: "新的指令".into(),
                images: Vec::new(),
            },
        })
    };
    let append = |visual: &mut VisualTestContext, event| {
        handle
            .update(visual, |view, window, cx| {
                view.sync_events(std::iter::once(event), window, cx);
            })
            .unwrap();
        draw(visual);
    };

    visual.run_until_parked();
    draw(&mut visual);
    hover_minimap(&mut visual);
    click(&mut visual, "turn-minimap:8");
    wheel(&mut visual, "timeline", -90.);
    let (many_top, many_max) = position(&mut visual, "many");
    assert!(many_top > px(0.) && many_top + px(24.) < many_max);
    active(&mut visual, "turn-minimap:8");

    click(&mut visual, "session-row:overflow");
    let (top, max) = position(&mut visual, "overflow");
    assert!(max > px(0.));
    assert_eq!(top, max);
    active(&mut visual, "turn-minimap:43");
    click(&mut visual, "session-row:many");
    assert!(position(&mut visual, "many").0 < many_top);
    assert_many_prompt_at_top(&mut visual);
    active(&mut visual, "turn-minimap:8");

    click(&mut visual, "session-row:overflow");
    hover_minimap(&mut visual);
    wheel(&mut visual, "turn-minimap", 10_000.);
    wheel(&mut visual, "turn-minimap", -8.);
    let rail = visual.debug_bounds("turn-minimap").unwrap();
    let first = visual.debug_bounds("turn-minimap:0").unwrap();
    assert!(first.top() < rail.top() && rail.contains(&first.center()));
    click(&mut visual, "turn-minimap:0");
    active(&mut visual, "turn-minimap:0");
    let history_top = position(&mut visual, "overflow").0;
    let history_prompt = visual
        .debug_bounds("turn-prompt:overflow-0-prompt")
        .unwrap();

    append(&mut visual, prompt(22));
    assert_eq!(position(&mut visual, "overflow").0, history_top);
    assert_eq!(
        visual.debug_bounds("turn-prompt:overflow-0-prompt"),
        Some(history_prompt)
    );
    active(&mut visual, "turn-minimap:0");
    click(&mut visual, "session-row:one");
    assert_eq!(position(&mut visual, "one"), (px(0.), px(0.)));
    assert!(visual.debug_bounds("turn-minimap").is_none());
    click(&mut visual, "session-row:overflow");
    assert_eq!(position(&mut visual, "overflow").0, history_top);
    active(&mut visual, "turn-minimap:0");

    click(&mut visual, "session-row:many");
    append(&mut visual, prompt(23));
    click(&mut visual, "session-row:overflow");
    let (top, max) = position(&mut visual, "overflow");
    assert_eq!(top, max);
    assert!(top > history_top);
    active(&mut visual, "turn-minimap:45");

    append(&mut visual, prompt(24));
    let (top, new_max) = position(&mut visual, "overflow");
    assert_eq!(top, new_max);
    assert!(new_max > px(0.));
    active(&mut visual, "turn-minimap:46");

    runtime.delete_session("overflow").unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(
                std::iter::once(prompt(25)).chain(events.try_iter()),
                window,
                cx,
            );
            assert!(!view.session_viewports.contains_key("overflow"));
            assert!(!view.session_reading_anchors.contains_key("overflow"));
            assert_eq!(view.composer_id(), Some("many"));
        })
        .unwrap();
    draw(&mut visual);
    assert_many_prompt_at_top(&mut visual);
    active(&mut visual, "turn-minimap:8");
}

#[gpui_kit::test]
fn persisted_turn_loads_earlier_history_and_top_aligns_even_with_a_short_tail(
    cx: &mut TestAppContext,
) {
    let runtime = minimap_test_runtime(&[("overflow", 22), ("short-history", 2)]);
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(720.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.select(&runtime, "overflow").unwrap();
        view.runtime = Some(runtime.clone());
        view.session_reading_anchors.extend([
            (
                "overflow".into(),
                ReadingAnchor::Turn("overflow-4-prompt".into()),
            ),
            (
                "short-history".into(),
                ReadingAnchor::Turn("short-history-0-prompt".into()),
            ),
        ]);
        view.draft("overflow", window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |visual: &mut VisualTestContext| {
        for _ in 0..3 {
            visual.update(|window, cx| window.draw(cx).clear(cx));
        }
    };
    let assert_prompt_at_top = |visual: &mut VisualTestContext, selector| {
        let timeline = visual.debug_bounds("timeline").unwrap();
        let prompt = visual.debug_bounds(selector).unwrap();
        assert!((prompt.top() - timeline.top()).abs() <= px(1.));
    };

    draw(&mut visual);
    assert!(visual
        .debug_bounds("turn-prompt:overflow-3-prompt")
        .is_none());
    assert_prompt_at_top(&mut visual, "turn-prompt:overflow-4-prompt");

    handle
        .update(&mut visual, |view, window, cx| {
            view.select_session("short-history", window, cx)
        })
        .unwrap();
    draw(&mut visual);
    assert_prompt_at_top(&mut visual, "turn-prompt:short-history-0-prompt");
    let short = handle
        .read_with(&visual, |view, _| {
            view.session_viewports["short-history"]
                .timeline_scroll
                .clone()
        })
        .unwrap();
    let range = short.max_offset().y;
    let thumb = painted_thumb(&mut visual).unwrap();
    let track = visual.debug_bounds("timeline-scrollbar").unwrap();
    let top = point(thumb.center().x, track.top());
    visual.simulate_mouse_down(thumb.center(), MouseButton::Left, Default::default());
    visual.simulate_mouse_move(top, Some(MouseButton::Left), Default::default());
    draw(&mut visual);
    assert_eq!(short.offset().y, px(0.));
    assert_eq!(short.max_offset().y, range);
    assert!(painted_thumb(&mut visual).is_some());
    assert!(visual.debug_bounds("turn-minimap").is_none());
    visual.simulate_mouse_up(top, MouseButton::Left, Default::default());
    draw(&mut visual);
    assert_eq!(short.max_offset().y, px(0.));
    assert!(painted_thumb(&mut visual).is_none());
    hover_minimap(&mut visual);
    handle
        .update(&mut visual, |view, window, cx| {
            view.show_view(View::Plugins, window, cx);
            view.state.active_mut().unwrap().session.unread = true;
            view.show_view(View::Command, window, cx);
        })
        .unwrap();
    draw(&mut visual);
    handle
        .update(&mut visual, |view, _, _| {
            let scroll = &view.session_viewports["short-history"].timeline_scroll;
            assert_eq!(scroll.offset().y, -scroll.max_offset().y);
            assert_eq!(
                view.session_reading_anchors["short-history"],
                ReadingAnchor::Latest
            );
        })
        .unwrap();

    runtime.remove_workspace("workspace").unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx);
            assert!(view.session_reading_anchors.is_empty());
        })
        .unwrap();
}

#[gpui_kit::test]
fn timeline_slow_drag_keeps_progress_across_frames_and_recovers_when_range_disappears(
    cx: &mut TestAppContext,
) {
    let runtime = minimap_test_runtime(&[("many", 7)]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.select_session("many", window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut visual);
    let scroll = handle
        .read_with(&visual, |view, _| {
            view.session_viewports["many"].timeline_scroll.clone()
        })
        .unwrap();
    let bottom = painted_thumb(&mut visual).unwrap().center();
    let track = visual.debug_bounds("timeline-scrollbar").unwrap();
    visual.simulate_click(point(bottom.x, track.top() + px(1.)), Default::default());
    draw(&mut visual);
    assert_eq!(scroll.offset().y, px(0.));
    let start = painted_thumb(&mut visual).unwrap().center();
    visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
    let mut pointer = start;
    for step in 1..=12 {
        let previous = scroll.offset().y;
        pointer.y = start.y + (bottom.y - start.y) * (step as f32 / 16.);
        visual.simulate_mouse_move(pointer, Some(MouseButton::Left), Default::default());
        draw(&mut visual);
        assert!(scroll.offset().y < previous, "第 {step} 帧发生停滞或回弹");
    }
    visual.simulate_mouse_up(pointer, MouseButton::Left, Default::default());
    draw(&mut visual);
    assert!((scroll.offset().y + scroll.max_offset().y * 0.75).abs() < px(1.));

    // 扩大窗口让正文完全可见，GPUI 不再为该轴注册松手监听。
    visual.simulate_mouse_down(pointer, MouseButton::Left, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("turn-minimap").is_none());
    visual.simulate_resize(size(px(820.), px(6000.)));
    draw(&mut visual);
    assert_eq!(scroll.max_offset().y, px(0.));
    visual.simulate_mouse_up(pointer, MouseButton::Left, Default::default());
    hover_minimap(&mut visual);
}

#[gpui_kit::test]
fn first_open_stays_at_latest_through_multiple_layouts_without_runtime_events(
    cx: &mut TestAppContext,
) {
    let runtime = minimap_test_runtime(&[("long-one", 1)]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.draft("long-one", window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    let position = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            let view = window.root::<TetherWindow>().unwrap().unwrap();
            let scroll = &view.read(cx).session_viewports["long-one"].timeline_scroll;
            (-scroll.offset().y, scroll.max_offset().y)
        })
    };
    let wheel = |visual: &mut VisualTestContext, delta| {
        let position = visual.debug_bounds("timeline").unwrap().center();
        visual.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: Default::default(),
        });
        draw(visual);
    };

    draw(&mut visual);
    let (top, max) = position(&mut visual);
    assert!(max > px(0.));
    assert_eq!(top, max);
    assert!(visual.debug_bounds("turn-minimap-trigger").is_some());
    assert!(painted_thumb(&mut visual).is_some());

    // 与嵌入卡片测高一样，只刷新窗口，保持视口和运行时事件不变。
    for expanded in [true, false] {
        handle
            .update(&mut visual, |view, window, _| {
                let key = "prompt:long-one-0-prompt";
                if expanded {
                    view.expanded_events
                        .insert(key.to_owned(), view.composer_id().unwrap().to_owned());
                } else {
                    view.expanded_events.remove(key);
                }
                window.refresh();
            })
            .unwrap();
        draw(&mut visual);
        let (top, new_max) = position(&mut visual);
        assert_eq!(top, new_max);
        if expanded {
            assert!(new_max > max);
        } else {
            assert_eq!(new_max, max);
        }
    }

    visual.simulate_resize(size(px(820.), px(2400.)));
    draw(&mut visual);
    assert_eq!(position(&mut visual), (px(0.), px(0.)));

    let mut previous_max = px(0.);
    for (width, height) in [(720., 480.), (660., 420.), (620., 360.)] {
        visual.simulate_resize(size(px(width), px(height)));
        draw(&mut visual);
        let (top, max) = position(&mut visual);
        assert!(max > previous_max);
        assert_eq!(top, max);
        previous_max = max;
    }

    wheel(&mut visual, 120.);
    let (top, max) = position(&mut visual);
    assert!(top < max - px(24.));
    visual.simulate_resize(size(px(620.), px(330.)));
    draw(&mut visual);
    let (top, max) = position(&mut visual);
    assert!(top < max - px(24.));

    wheel(&mut visual, -10_000.);
    let (top, max) = position(&mut visual);
    assert_eq!(top, max);
    visual.simulate_resize(size(px(600.), px(320.)));
    draw(&mut visual);
    let (top, max) = position(&mut visual);
    assert_eq!(top, max);
}

#[gpui_kit::test]
fn workspace_hover_actions_and_context_menu_use_the_same_workspace(cx: &mut TestAppContext) {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let root = tempfile::tempdir().unwrap();
    for name in ["A", "B"] {
        let folder = root.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        runtime.add_workspace(folder, AccessMode::ReadOnly).unwrap();
    }
    let [first, second]: [Workspace; 2] = runtime.list_workspaces().unwrap().try_into().unwrap();
    let (sender, _) = mpsc::channel();
    let runner = Arc::new(TestRunner(sender));
    let info = runner.detect();
    runtime.register_runner(runner);
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![info.clone()];
        view.runtime = Some(runtime.clone());
        view.begin_session_in_workspace(Some(&first.id), window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw =
        |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
    let header_selector = format!("workspace-header:{}", second.id).leak();
    let action_selector = format!("workspace-actions:{}", second.id).leak();
    let plus_selector = format!("workspace-new-session:{}", second.id).leak();
    let outside = point(px(700.), px(280.));
    let menu_item = |visual: &mut VisualTestContext, label| {
        visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some(label))
                .map(|item| item.bounds())
        })
    };
    draw(&mut visual);
    assert!(visual.debug_bounds(plus_selector).is_none());
    assert!(visual.debug_bounds(action_selector).is_none());
    let header = visual.debug_bounds(header_selector).unwrap().center();
    visual.simulate_mouse_move(header, None, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds(plus_selector).is_some());
    let actions = visual.debug_bounds(action_selector).unwrap().center();
    visual.simulate_click(actions, Default::default());
    draw(&mut visual);
    assert!(menu_item(&mut visual, "在 Finder 中打开").is_some());
    assert!(menu_item(&mut visual, "移除工作区").is_some());
    let runner_choice = menu_item(&mut visual, "测试执行器").unwrap().center();
    visual.simulate_click(runner_choice, Default::default());
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx)
        })
        .unwrap();
    assert_eq!(
        runtime.list_workspaces().unwrap()[1]
            .default_runner
            .as_deref(),
        Some(info.id.as_str())
    );

    visual.simulate_mouse_move(outside, None, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds(action_selector).is_none());
    visual.simulate_mouse_down(header, MouseButton::Right, Default::default());
    visual.simulate_mouse_up(header, MouseButton::Right, Default::default());
    draw(&mut visual);
    assert!(menu_item(&mut visual, "不指定").is_some());
    assert!(menu_item(&mut visual, "移除工作区").is_some());
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(
                view.open_workspace_menu.as_deref(),
                Some(second.id.as_str())
            );
            assert!(!view.collapsed_workspaces.contains(&second.id));
        })
        .unwrap();
    visual.simulate_keystrokes("escape");
    visual.simulate_mouse_move(header, None, Default::default());
    draw(&mut visual);
    let plus = visual.debug_bounds(plus_selector).unwrap().center();
    visual.simulate_click(plus, Default::default());
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.draft_workspace().unwrap().id, second.id);
            let draft = view.session_draft.as_ref().unwrap();
            assert_eq!(view.draft_runner(draft).unwrap().id, info.id);
            assert!(view.open_workspace_menu.is_none());
        })
        .unwrap();
}

struct ApprovalTestRunner {
    runner: TestRunner,
    decisions: mpsc::Sender<ApprovalDecision>,
}

impl AgentRunner for ApprovalTestRunner {
    fn id(&self) -> &str {
        self.runner.id()
    }

    fn detect(&self) -> RunnerInfo {
        self.runner.detect()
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
        _: RunnerRequest,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        let reply = control.register_approval("edit");
        emit(RunnerEvent::ApprovalRequested(RunnerApprovalRequest {
            approval_id: "edit".into(),
            title: "需要修改 README".into(),
            detail: Some("项目/README.md\n".repeat(18)),
            options: [("once", "允许一次", true), ("reject", "拒绝", false)]
                .map(|(id, label, allow)| ApprovalOption {
                    id: id.into(),
                    label: label.into(),
                    allow,
                })
                .into(),
        }))?;
        if let Ok(decision) = reply.recv_timeout(crate::test_support::WAIT) {
            let _ = self.decisions.send(decision);
        }
        Ok(RunnerOutcome::Cancelled)
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}

#[gpui_kit::test]
fn approval_card_replies_to_runner_and_background_notification_opens_the_session(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let folder = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(folder.path(), AccessMode::ReadOnly)
        .unwrap();
    let (sent, decisions) = mpsc::channel();
    let (started, _) = mpsc::channel();
    let runner = Arc::new(ApprovalTestRunner {
        runner: TestRunner(started),
        decisions: sent,
    });
    let info = runner.detect();
    runtime.register_runner(runner);
    let create = |name| {
        runtime
            .create_session(
                &workspace.id,
                &info.id,
                SessionOrigin::Local,
                name,
                None,
                None,
            )
            .unwrap()
    };
    let visible = create("当前会话");
    let pending = create("后台会话");
    let (notifications, notified) = NotificationManager::capturing_for_test();
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = vec![info];
        view.notifications = notifications;
        view.runtime = Some(runtime.clone());
        view.select_session(&visible.id, window, cx);
        window.activate_window();
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let update_until_approval = |visual: &mut VisualTestContext| {
        let mut batch = Vec::new();
        loop {
            let event = events.recv_timeout(crate::test_support::WAIT).unwrap();
            let approval_arrived = matches!(
                event,
                RuntimeEvent::ApprovalUpdated {
                    approval: Some(_),
                    ..
                }
            );
            batch.push(event);
            if approval_arrived {
                break;
            }
        }
        handle
            .update(visual, |view, window, cx| {
                view.sync_events(batch.into_iter(), window, cx)
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };

    runtime.send_prompt(&pending.id, "你", "更新文件").unwrap();
    update_until_approval(&mut visual);
    assert!(visual.debug_bounds("composer-approval").is_none());
    assert!(visual.debug_bounds("session-pending-approval").is_some());
    assert!(visual.debug_bounds("session-running-dot").is_none());
    assert!(visual.debug_bounds("session-unread-dot").is_none());
    let payload = notified.try_recv().unwrap();
    assert_eq!(payload.title, "测试执行器 等待确认");
    assert_eq!(payload.subtitle.as_deref(), Some("后台会话"));
    assert_eq!(payload.body, "需要修改 README");
    assert_eq!(
        payload.target,
        NotificationTarget::Session(pending.id.clone())
    );

    let activity_selector = format!("workspace-activity:{}", workspace.id).leak();
    handle
        .update(&mut visual, |view, _, cx| {
            view.toggle_workspace(&workspace.id);
            cx.notify();
        })
        .unwrap();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds(activity_selector).is_some());

    handle
        .update(&mut visual, |view, window, cx| {
            view.open_notification(
                NotificationAction::OpenSession(pending.id.clone()),
                window,
                cx,
            );
            assert!(!view.state.active().unwrap().session.unread);
            assert!(!view.collapsed_workspaces.contains(&workspace.id));
        })
        .unwrap();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    let card = visual.debug_bounds("composer-approval").unwrap();
    assert!(card.bottom() <= visual.debug_bounds("composer").unwrap().top());
    assert_eq!(
        visual.debug_bounds("approval-detail").unwrap().size.height,
        px(88.)
    );
    let allow = visual.debug_bounds("approval-option:0").unwrap().center();
    visual.simulate_click(allow, Default::default());
    assert_eq!(
        decisions.recv_timeout(crate::test_support::WAIT).unwrap(),
        ApprovalDecision::Selected("once".into())
    );
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx)
        })
        .unwrap();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds("composer-approval").is_none());
    assert!(runtime.pending_approval(&pending.id).is_none());

    loop {
        if runtime.get_session(&pending.id).unwrap().unwrap().status != SessionStatus::Running {
            break;
        }
        events.recv_timeout(crate::test_support::WAIT).unwrap();
    }
    runtime.send_prompt(&pending.id, "你", "再次更新").unwrap();
    update_until_approval(&mut visual);
    assert!(matches!(
        notified.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    let reject = visual.debug_bounds("approval-option:1").unwrap().center();
    visual.simulate_click(reject, Default::default());
    assert_eq!(
        decisions.recv_timeout(crate::test_support::WAIT).unwrap(),
        ApprovalDecision::Selected("reject".into())
    );
}

#[gpui_kit::test]
fn bot_web_clears_sidebar_session_highlight_until_returning_to_command(cx: &mut TestAppContext) {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "项目".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    store
        .create_session(&Session {
            id: "current".into(),
            workspace_id: "work".into(),
            title: "当前会话".into(),
            runner_id: "test-runner".into(),
            title_customized: false,
            has_bot_prompt: false,
            owner_plugin: None,
            origin: SessionOrigin::Local,
            status: SessionStatus::Completed,
            external_session_id: None,
            model: None,
            thinking_level: None,
            service_tier: None,
            permission_mode: None,
            unread: false,
            created_at_ms: 0,
            updated_at_ms: 0,
            last_attention_at_ms: None,
        })
        .unwrap();
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.select(&runtime, "current").unwrap();
        view.runtime = Some(runtime);
        view.draft("current", window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));

    let row = visual.debug_bounds("session-row:current").unwrap();
    let selected = visual.debug_bounds("session-row-selected").unwrap();
    assert_eq!(selected.center().y, row.center().y);

    handle
        .update(&mut visual, |view, window, cx| {
            view.show_view(View::BotWeb, window, cx);
        })
        .unwrap();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds("session-row:current").is_some());
    assert!(visual.debug_bounds("session-row-selected").is_none());

    let click_target = visual.debug_bounds("session-row:current").unwrap().center();
    visual.simulate_click(click_target, Default::default());
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        handle
            .read_with(&visual, |view, _| view.view.clone())
            .unwrap(),
        View::Command
    );
    let selected = visual.debug_bounds("session-row-selected").unwrap();
    assert_eq!(selected.center().y, row.center().y);
}

#[test]
fn session_indicator_rules_cover_all_four_states_mutually_exclusively() {
    let make = |id: &str, status: SessionStatus, unread: bool| Session {
        id: id.into(),
        workspace_id: "work".into(),
        title: id.into(),
        runner_id: "test-runner".into(),
        title_customized: false,
        has_bot_prompt: false,
        owner_plugin: None,
        origin: SessionOrigin::Local,
        status,
        external_session_id: None,
        model: None,
        thinking_level: None,
        service_tier: None,
        permission_mode: None,
        unread,
        created_at_ms: 0,
        updated_at_ms: 0,
        last_attention_at_ms: None,
    };

    let running_unread = make("running", SessionStatus::Running, true);
    let failed_read = make("failed", SessionStatus::Failed, false);
    let failed_unread = make("failed-unread", SessionStatus::Failed, true);
    let completed_unread = make("done-unread", SessionStatus::Completed, true);
    let completed_read = make("done-read", SessionStatus::Completed, false);
    let cancelled_unread = make("cancelled", SessionStatus::Cancelled, true);
    let idle_unread = make("idle", SessionStatus::Idle, true);

    assert_eq!(
        session_indicator(&running_unread, true, true),
        Some(SessionIndicator::WaitingQuestion)
    );
    assert_eq!(
        session_indicator(&running_unread, false, true),
        Some(SessionIndicator::WaitingApproval)
    );
    assert_eq!(
        session_indicator(&running_unread, false, false),
        Some(SessionIndicator::Running)
    );
    assert_eq!(
        session_indicator(&failed_read, false, false),
        Some(SessionIndicator::Failed)
    );
    assert_eq!(
        session_indicator(&failed_unread, false, false),
        Some(SessionIndicator::Failed)
    );
    assert_eq!(
        session_indicator(&completed_unread, false, false),
        Some(SessionIndicator::CompletedUnread)
    );
    assert_eq!(session_indicator(&completed_read, false, false), None);
    assert_eq!(session_indicator(&cancelled_unread, false, false), None);
    assert_eq!(session_indicator(&idle_unread, false, false), None);

    let palette = Palette::new(false);
    let empty = HashSet::new();
    let q_set = HashSet::from(["running"]);
    let a_set = HashSet::from(["running"]);
    assert_eq!(
        workspace_activity_indicator(
            [&completed_unread, &failed_read, &running_unread],
            &q_set,
            &empty,
            palette,
        ),
        Some(("有会话待回答", palette.status_warning))
    );
    assert_eq!(
        workspace_activity_indicator(
            [&completed_unread, &failed_read, &running_unread],
            &empty,
            &a_set,
            palette,
        ),
        Some(("有会话待确认", palette.status_warning))
    );
    assert_eq!(
        workspace_activity_indicator(
            [&completed_unread, &failed_read, &running_unread],
            &empty,
            &empty,
            palette,
        ),
        Some(("有会话运行中", palette.status_ok))
    );
    assert_eq!(
        workspace_activity_indicator([&completed_unread, &failed_read], &empty, &empty, palette),
        Some(("有会话执行错误", palette.status_error))
    );
    assert_eq!(
        workspace_activity_indicator(
            [&completed_read, &completed_unread],
            &empty,
            &empty,
            palette
        ),
        Some(("有已完成未读会话", palette.md_link))
    );
    assert_eq!(
        workspace_activity_indicator(
            [&completed_read, &cancelled_unread],
            &empty,
            &empty,
            palette
        ),
        None
    );
}

#[gpui_kit::test]
fn sidebar_session_rows_render_single_status_dot_for_running_failed_and_completed_unread(
    cx: &mut TestAppContext,
) {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "项目".into(),
            path: std::env::temp_dir(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    for (id, status, unread) in [
        ("running", SessionStatus::Running, true),
        ("failed", SessionStatus::Failed, true),
        ("done-unread", SessionStatus::Completed, true),
        ("done-read", SessionStatus::Completed, false),
    ] {
        store
            .create_session(&Session {
                id: id.into(),
                workspace_id: "work".into(),
                title: id.into(),
                runner_id: "test-runner".into(),
                title_customized: false,
                has_bot_prompt: false,
                owner_plugin: None,
                origin: SessionOrigin::Local,
                status,
                external_session_id: None,
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                unread,
                created_at_ms: 0,
                updated_at_ms: 0,
                last_attention_at_ms: None,
            })
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        if let Some(row) = view
            .state
            .sessions
            .iter_mut()
            .find(|row| row.session.id == "running")
        {
            row.session.status = SessionStatus::Running;
            row.session.unread = true;
        }
        view.runtime = Some(runtime);
        view.select_session("done-read", window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));

    let running_row = visual.debug_bounds("session-row:running").unwrap();
    let failed_row = visual.debug_bounds("session-row:failed").unwrap();
    let unread_row = visual.debug_bounds("session-row:done-unread").unwrap();

    let running_dot = visual.debug_bounds("session-running-dot").unwrap();
    let failed_dot = visual.debug_bounds("session-failed-dot").unwrap();
    let unread_dot = visual.debug_bounds("session-unread-dot").unwrap();

    assert_eq!(running_dot.center().y, running_row.center().y);
    assert_eq!(failed_dot.center().y, failed_row.center().y);
    assert_eq!(unread_dot.center().y, unread_row.center().y);
    // 三个圆点在各自不同行，且横向中心对齐。
    assert_eq!(running_dot.center().x, failed_dot.center().x);
    assert_eq!(failed_dot.center().x, unread_dot.center().x);

    // 等待首次布局和切换会话的过渡结束，再观察独立时钟的连续两次采样。
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();
    visual
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    visual.run_until_parked();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    let renders = handle
        .read_with(&visual, |view, _| view.render_count)
        .unwrap();
    let ticks = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| crate::ui::motion::LoopClock::ticks(window, cx))
    };
    let mut previous = ticks(&mut visual);
    for _ in 0..2 {
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(42));
        visual.run_until_parked();
        let current = ticks(&mut visual);
        assert!(current > previous);
        previous = current;
        assert_eq!(
            visual.debug_bounds("session-running-dot"),
            Some(running_dot)
        );
        if gpui_kit::GPUI_FAST {
            assert_eq!(
                handle
                    .read_with(&visual, |view, _| view.render_count)
                    .unwrap(),
                renders
            );
        }
    }

    // 点击蓝点后会选中对应会话并清除未读蓝点。
    visual.simulate_click(unread_dot.center(), Default::default());
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visual.debug_bounds("session-unread-dot").is_none());
    assert!(visual.debug_bounds("session-running-dot").is_some());
    assert!(visual.debug_bounds("session-failed-dot").is_some());
}

#[test]
fn test_format_copyable_session_id() {
    assert_eq!(
        super::format_copyable_session_id("codex", "12345"),
        "codex:12345"
    );
    assert_eq!(
        super::format_copyable_session_id("agy", "abcde"),
        "agy:abcde"
    );
    assert_eq!(
        super::format_copyable_session_id("", "native-123"),
        "native-123"
    );
}

#[gpui_kit::test]
fn command_header_replaces_its_only_tab_and_cancel_returns_to_previous_session(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{MouseDownEvent, MouseUpEvent, PlatformInput};
    let runtime = minimap_test_runtime(&[("first", 1), ("second", 1), ("third", 1)]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1160.), px(660.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.state.select(&runtime, "first").unwrap();
        view.restore_startup_session(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let click = |visual: &mut VisualTestContext, selector: &'static str| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let position = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("未显示 {selector}"))
            .center();
        let down = visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            )
        });
        assert!(down.default_prevented, "{selector} 不应触发标题栏手势");
        visual.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        });
    };
    let check = |visual: &mut VisualTestContext, active: &str| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        assert!(visual.debug_bounds("plugin-tab-strip:add").is_none());
        for (id, tab, close) in [
            ("first", "plugin-tab:first", "plugin-tab-close:first"),
            ("second", "plugin-tab:second", "plugin-tab-close:second"),
            ("third", "plugin-tab:third", "plugin-tab-close:third"),
        ] {
            assert_eq!(visual.debug_bounds(tab).is_some(), id == active);
            assert!(visual.debug_bounds(close).is_none());
        }
    };
    check(&mut visual, "first");
    let left = visual.debug_bounds("plugin-tab:first").unwrap().left();
    for (row, active) in [
        ("session-row:second", "second"),
        ("session-row:third", "third"),
    ] {
        let position = visual.debug_bounds(row).unwrap().center();
        visual.simulate_click(position, Default::default());
        check(&mut visual, active);
    }
    assert_eq!(
        visual.debug_bounds("plugin-tab:third").unwrap().left(),
        left
    );
    click(&mut visual, "plugin-tab:third");
    handle
        .update(&mut visual, |view, window, cx| {
            view.open_notification(NotificationAction::OpenSession("second".into()), window, cx);
        })
        .unwrap();
    check(&mut visual, "second");
    let add = visual.debug_bounds("new-session").unwrap().center();
    visual.simulate_click(add, Default::default());
    check(&mut visual, "draft");
    let id = handle
        .read_with(&visual, |view, _| {
            view.session_draft.as_ref().unwrap().id.clone()
        })
        .unwrap();
    assert!(visual
        .debug_bounds(format!("plugin-tab:{id}").leak())
        .is_some());
    click(&mut visual, format!("plugin-tab-close:{id}").leak());
    check(&mut visual, "second");
    assert_eq!(runtime.list_sessions().unwrap().len(), 3);
}

#[gpui_kit::test]
fn removed_workspaces_discard_only_their_unsubmitted_attachment_copies(cx: &mut TestAppContext) {
    use crate::attachments::AttachmentSource;
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("attachments");
    let runtime = Arc::new(
        TetherRuntime::new(SqliteStore::open_in_memory_with_attachments(&directory).unwrap())
            .unwrap(),
    );
    let [a, b, c] = ["A", "B", "C"].map(|name| {
        let path = root.path().join(name);
        std::fs::create_dir(&path).unwrap();
        runtime.add_workspace(path, AccessMode::ReadOnly).unwrap()
    });
    let source = root.path().join("original.png");
    std::fs::write(&source, b"\x89PNG\r\n\x1a\n").unwrap();
    let copy = || {
        AttachmentSource::File(source.clone())
            .save(&runtime)
            .unwrap()
    };
    let submitted = ImageAttachment {
        path: source.clone(),
        mime_type: "image/png".into(),
        name: None,
    };
    let (sent, requests) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(sent)));
    let session = runtime
        .create_session(
            &b.id,
            "test-runner",
            SessionOrigin::Local,
            "已提交",
            None,
            None,
        )
        .unwrap();
    runtime
        .send_prompt_with_images(&session.id, "你", "保留附件", vec![submitted.clone()])
        .unwrap();
    let request = requests.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(request.images[0].path, submitted.path);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1000.), px(600.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.restore_startup_session(window, cx);
        view
    });
    handle
        .update(cx, |view, window, cx| {
            let [(a_id, a_copy), (b_id, b_copy), (c_id, c_copy)] = [&a, &b, &c].map(|workspace| {
                view.begin_session_in_workspace(Some(&workspace.id), window, cx);
                let id = view.composer_id().unwrap().to_owned();
                let image = copy();
                view.draft_images.insert(id.clone(), vec![image.clone()]);
                (id, image.path.clone())
            });
            for (workspace, id, path) in [(&a, &a_id, &a_copy), (&c, &c_id, &c_copy)] {
                runtime.remove_workspace(&workspace.id).unwrap();
                view.state
                    .apply_event(&runtime, RuntimeEvent::WorkspaceChanged, true)
                    .unwrap();
                view.prune_workspace_drafts();
                assert!(!path.exists());
                assert!(!view.drafts.contains_key(id));
                assert!(!view.draft_images.contains_key(id));
                assert!(!view.parked_drafts.contains_key(&workspace.id));
                assert_eq!(view.parked_drafts[&b.id].id, b_id);
                assert!(view.draft_images.contains_key(&b_id));
                assert!(b_copy.exists() && submitted.path.exists() && source.exists());
                if workspace.id == a.id {
                    assert!(c_copy.exists());
                    assert_eq!(view.composer_id(), Some(c_id.as_str()));
                }
            }
            assert!(view.session_draft.is_none());
        })
        .unwrap();
}

#[gpui_kit::test]
fn deleted_sessions_and_removed_workspaces_only_clear_their_ui_state(cx: &mut TestAppContext) {
    let runtime = minimap_test_runtime(&[("deleted", 1), ("orphaned", 1)]);
    let (started, _) = std::sync::mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), tether_core::AccessMode::ReadOnly)
        .unwrap();
    let kept = runtime
        .create_session(
            &workspace.id,
            "test-runner",
            SessionOrigin::Local,
            "保留",
            None,
            None,
        )
        .unwrap();
    let feed = runtime.subscribe();
    cx.update(gpui_kit::init);
    let window = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.state.select(&runtime, &kept.id).unwrap();
        for id in ["deleted", "orphaned", &kept.id] {
            view.draft(id, window, cx);
            view.draft_images.insert(id.into(), Vec::new());
            view.expanded_events
                .insert(format!("event-{id}"), id.into());
        }
        view
    });
    runtime.delete_session("deleted").unwrap();
    window
        .update(cx, |view, window, cx| {
            view.sync_events(feed.try_iter(), window, cx);
            assert!(!view.drafts.contains_key("deleted"));
            assert!(!view.draft_images.contains_key("deleted"));
            assert!(!view.expanded_events.contains_key("event-deleted"));
            assert!(view.drafts.contains_key("orphaned"));
        })
        .unwrap();
    let removed = runtime
        .get_session("orphaned")
        .unwrap()
        .unwrap()
        .workspace_id;
    runtime.remove_workspace(&removed).unwrap();
    window
        .update(cx, |view, window, cx| {
            view.sync_events(feed.try_iter(), window, cx);
            assert!(!view.drafts.contains_key("orphaned"));
            assert!(!view.draft_images.contains_key("orphaned"));
            assert!(!view.expanded_events.contains_key("event-orphaned"));
            assert!(view.drafts.contains_key(&kept.id));
            assert!(view.draft_images.contains_key(&kept.id));
            assert!(view
                .expanded_events
                .contains_key(&format!("event-{}", kept.id)));
        })
        .unwrap();
}

#[cfg(target_os = "macos")]
fn window_with_animated_attachments(
    cx: &mut TestAppContext,
    fixture: &std::path::Path,
    count: usize,
) -> (
    gpui_kit::WindowHandle<TetherWindow>,
    Vec<crate::attachments::ThumbnailKey>,
) {
    use crate::attachments::{tests::animated_gif, ThumbnailKey, ThumbnailSize, MAX_IMAGES};

    let gif = animated_gif();
    let keys: Vec<_> = (0..count)
        .map(|index| {
            let path = fixture.join(format!("{index}.gif"));
            std::fs::write(&path, &gif).unwrap();
            ThumbnailKey {
                path,
                size: ThumbnailSize::Chat,
            }
        })
        .collect();
    let runtime = minimap_test_runtime(&[("attachments", 0)]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1000.), px(720.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        for (turn, images) in keys.chunks(MAX_IMAGES).enumerate() {
            view.state
                .apply_event(
                    &runtime,
                    RuntimeEvent::SessionEventAppended(SessionEvent {
                        id: format!("animation-prompt-{turn}"),
                        session_id: "attachments".into(),
                        request_id: Some(format!("request-{turn}")),
                        timestamp_ms: turn as i64,
                        kind: SessionEventKind::Prompt {
                            sender: "你".into(),
                            text: String::new(),
                            images: images
                                .iter()
                                .map(|key| ImageAttachment {
                                    path: key.path.clone(),
                                    mime_type: "image/gif".into(),
                                    name: None,
                                })
                                .collect(),
                        },
                    }),
                    true,
                )
                .unwrap();
        }
        view.runtime = Some(runtime);
        view.draft("attachments", window, cx);
        view
    });
    (handle, keys)
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn all_six_animated_attachments_become_ready_and_keep_visible_textures(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let (handle, keys) = window_with_animated_attachments(cx, fixture.path(), 6);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for _ in 0..5 {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
    }
    let cached = |visual: &mut VisualTestContext| {
        handle
            .update(visual, |view, window, _| {
                let cache = view.thumbnails.borrow();
                keys.iter()
                    .map(|key| {
                        assert!(cache.is_visible(key));
                        let animation = cache.image(key).expect("每张可见动图都应完成加载");
                        let (image, _) = animation.frame(false);
                        assert_eq!(image.frame_count(), 25);
                        assert!((0..image.frame_count())
                            .any(|i| window.has_image_frame_atlas_entry(image.id, i)));
                        animation
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap()
    };
    let first = cached(&mut visual);
    for _ in 0..3 {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        let current = cached(&mut visual);
        assert!(first
            .iter()
            .zip(current)
            .all(|(initial, current)| Arc::ptr_eq(initial, &current)));
    }
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn leaving_command_releases_visible_thumbnails_into_the_offscreen_lru(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    // 八张动图的解码数据超过 32 MiB，离屏时会实际触发淘汰。
    let (handle, keys) = window_with_animated_attachments(cx, fixture.path(), 8);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for target in [View::Settings, View::Plugins] {
        handle
            .update(&mut visual, |view, window, cx| {
                view.show_view(View::Command, window, cx);
            })
            .unwrap();
        for _ in 0..(keys.len().div_ceil(2) + 2) {
            visual.update(|window, cx| window.draw(cx).clear(cx));
            visual.run_until_parked();
        }
        let displayed = handle
            .update(&mut visual, |view, window, _| {
                let cache = view.thumbnails.borrow();
                keys.iter()
                    .map(|key| {
                        assert!(cache.is_visible(key));
                        let thumbnail = cache.image(key).unwrap();
                        let (image, _) = thumbnail.frame(false);
                        assert_eq!(image.frame_count(), 25);
                        assert!((0..image.frame_count())
                            .any(|i| window.has_image_frame_atlas_entry(image.id, i)));
                        thumbnail
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap();

        handle
            .update(&mut visual, |view, window, cx| {
                view.show_view(target.clone(), window, cx);
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        handle
            .update(&mut visual, |view, window, _| {
                let cache = view.thumbnails.borrow();
                let mut evicted = 0;
                for (key, thumbnail) in keys.iter().zip(&displayed) {
                    assert!(!cache.is_visible(key), "{target:?} 仍保留可见标记");
                    if cache.image(key).is_none() {
                        evicted += 1;
                        let (image, _) = thumbnail.frame(false);
                        assert!((0..image.frame_count())
                            .all(|i| !window.has_image_frame_atlas_entry(image.id, i)));
                    }
                }
                assert!(evicted > 0, "{target:?} 没有淘汰超出预算的缩略图");
            })
            .unwrap();
    }
}

#[gpui_kit::test]
fn sidebar_title_generation_reports_success_empty_content_conflicts_and_deletion(
    cx: &mut TestAppContext,
) {
    struct EditingRunner {
        runtime: std::sync::Weak<TetherRuntime>,
        delete: bool,
    }

    impl AgentRunner for EditingRunner {
        fn id(&self) -> &'static str {
            "test-runner"
        }

        fn detect(&self) -> RunnerInfo {
            RunnerInfo {
                id: self.id().into(),
                available: true,
                ..Default::default()
            }
        }

        fn run(
            &self,
            _: RunnerRequest,
            _: &CancellationToken,
            _: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
        ) -> Result<RunnerOutcome, RunnerError> {
            let runtime = self.runtime.upgrade().unwrap();
            if self.delete {
                runtime.delete_session("target").unwrap();
            } else {
                runtime
                    .update_session(
                        "target",
                        tether_core::SessionUpdate {
                            title: Some("新手动标题".into()),
                            ..Default::default()
                        },
                    )
                    .unwrap();
            }
            Ok(RunnerOutcome::Completed {
                summary: "过期标题".into(),
                changed_files: Vec::new(),
            })
        }

        fn terminal_handoff_command(&self, _: &str) -> Option<String> {
            None
        }
    }

    let runtime = minimap_test_runtime(&[("empty", 0), ("target", 1)]);
    let (send, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(send)));
    let events = runtime.subscribe();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(680.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime.clone());
        view.focus_composer(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let generate = |visual: &mut VisualTestContext, selector| {
        let pos = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_mouse_down(pos, MouseButton::Right, Default::default());
        visual.simulate_mouse_up(pos, MouseButton::Right, Default::default());
        let target = visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some("生成标题"))
                .unwrap()
                .bounds()
                .center()
        });
        visual.simulate_click(target, Default::default());
        visual.run_until_parked();
    };
    generate(&mut visual, "session-row:target");
    let request = calls.try_recv().unwrap();
    assert!(request.prompt.contains("第 1 轮指令"));
    assert!(visual.update(|window, _| snapshots(window)
        .iter()
        .any(|item| item.label() == Some("已更新标题：完成，关闭提示"))));
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx);
            assert!(view.generating_titles.is_empty());
            assert_eq!(view.state.active().unwrap().session.id, "empty");
            let updated = view
                .state
                .sessions
                .iter()
                .find(|row| row.session.id == "target")
                .unwrap();
            assert_eq!(updated.session.title, "完成");
            assert!(!updated.session.title_customized);
        })
        .unwrap();
    generate(&mut visual, "session-row:empty");
    assert!(calls.try_recv().is_err());
    assert!(visual.update(|window, _| snapshots(window)
        .iter()
        .any(|item| item.label() == Some("会话还没有可用于生成标题的消息，关闭提示"))));

    // 暂不消费运行时事件，确认提示依据实际存储状态而非侧栏缓存。
    for (delete, message) in [
        (false, "标题已在生成期间更新，已保留当前标题，关闭提示"),
        (true, "会话已删除，未更新标题，关闭提示"),
    ] {
        runtime.register_runner(Arc::new(EditingRunner {
            runtime: Arc::downgrade(&runtime),
            delete,
        }));
        generate(&mut visual, "session-row:target");
        assert!(visual.update(|window, _| snapshots(window)
            .iter()
            .any(|item| item.label() == Some(message))));
    }
}

#[gpui_kit::test]
fn command_tab_return_clears_only_unread_and_restores_composer(cx: &mut TestAppContext) {
    let runtime = minimap_test_runtime(&[("many", 7)]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1160.), px(660.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.select_session("many", window, cx);
        view.draft("many", window, cx)
            .update(cx, |input, cx| input.set_value("保留的草稿", window, cx));
        view.plugins
            .tabs_mut(&view.view)
            .items
            .push(crate::ui::plugin::CommandTab {
                return_view: None,
                plugin_id: "review".into(),
                title: "审阅".into(),
                icon: None,
                badge: None,
                badge_tone: None,
            });
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for (selector, unread) in [
        ("plugin-tab:many", false),
        ("plugin-tab:many", true),
        ("plugin-tab-close:review", true),
    ] {
        handle
            .update(&mut visual, |view, window, cx| {
                view.activate_command_tab(Some("review"), window, cx);
                assert!(!view.conversation_visible());
                view.state.active_mut().unwrap().session.unread = unread;
                view.session_reading_anchors
                    .insert("many".into(), ReadingAnchor::Turn("many-2-prompt".into()));
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let position = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_click(position, Default::default());
        handle
            .update(&mut visual, |view, window, cx| {
                assert!(view.conversation_visible());
                assert!(!view.state.active().unwrap().session.unread);
                let expected = if unread {
                    ReadingAnchor::Latest
                } else {
                    ReadingAnchor::Turn("many-2-prompt".into())
                };
                assert_eq!(view.session_reading_anchors["many"], expected);
                let input = view.draft("many", window, cx);
                assert_eq!(input.read(cx).value(), "保留的草稿");
                assert!(input.read(cx).focus_handle(cx).is_focused(window));
            })
            .unwrap();
    }
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn conversation_images_route_to_plugin_then_system_when_declined(cx: &mut TestAppContext) {
    use crate::plugin_worker::PluginWorker;
    use tether_plugins::{
        settings::{MemorySecretStore, PluginSettingsStore},
        PluginHost,
    };
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().to_path_buf();
    let plugin = root.join("viewer");
    std::fs::create_dir(&plugin).unwrap();
    std::fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version=3
id="viewer"
name="图片查看"
version="1"
entry="python3 -B main.py"
[[file_handlers]]
id="images"
label="图片"
extensions=["gif"]
"#,
    )
    .unwrap();
    std::fs::write(plugin.join("main.py"),r#"
import sys,json,pathlib
for line in sys.stdin:
    frame=json.loads(line)
    if frame.get("method")=="ui.open_file":
        path=pathlib.Path(frame["params"]["path"])
        pathlib.Path("called-"+path.name).touch()
        print(json.dumps(dict(id=frame["id"],ok=True,result=dict(handled=path.name=="0.gif"))),flush=True)
"#).unwrap();
    cx.executor().allow_parking();
    let (handle, keys) = window_with_animated_attachments(cx, fixture.path(), 2);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    handle
        .update(&mut visual, |view, window, cx| {
            let startup = PluginWorker::start(
                view.runtime.clone().unwrap(),
                None,
                move |runtime, bridge| {
                    Ok(PluginHost::discover_in_with_settings_and_bridge(
                        runtime,
                        [&root],
                        PluginSettingsStore::new(
                            root.join("settings.json"),
                            Arc::new(MemorySecretStore::default()),
                        ),
                        bridge,
                    ))
                },
            );
            view.attach_plugins(startup, window, cx);
        })
        .unwrap();
    for (i, key) in keys.iter().enumerate() {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let point = visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|item| {
                    item.visible() && item.label() == Some(format!("打开图片 {i}.gif").as_str())
                })
                .unwrap()
                .bounds()
                .center()
        });
        visual.simulate_click(point, Default::default());
        let until = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            visual.run_until_parked();
            if plugin.join(format!("called-{i}.gif")).is_file()
                && (i == 0 || visual.opened_path().is_some())
            {
                break;
            }
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(visual.opened_path(), (i == 1).then(|| key.path.clone()));
    }
}

#[gpui_kit::test]
fn empty_plan_does_not_suppress_first_visible_assistant_header(cx: &mut TestAppContext) {
    use crate::{
        state::ConsoleState,
        ui::{TetherWindow, View},
    };
    use tether_core::{SessionEvent, SessionEventKind, ToolCallKind, ToolCallStatus};

    let store = SqliteStore::open_in_memory().unwrap();
    let workspace = Workspace {
        id: "ws".into(),
        name: "ws".into(),
        path: tempfile::tempdir().unwrap().path().to_path_buf(),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
        group_id: None,
        sort_order: 0,
    };
    store.create_workspace(&workspace).unwrap();
    let session = Session {
        id: "session-empty-plan".into(),
        title: "空计划会话".into(),
        workspace_id: workspace.id.clone(),
        runner_id: "codex".into(),
        title_customized: false,
        has_bot_prompt: false,
        owner_plugin: None,
        origin: SessionOrigin::Local,
        status: SessionStatus::Completed,
        external_session_id: None,
        model: None,
        thinking_level: None,
        service_tier: None,
        permission_mode: None,
        unread: false,
        created_at_ms: 0,
        updated_at_ms: 0,
        last_attention_at_ms: None,
    };
    store.create_session(&session).unwrap();
    for (id, kind) in [
        (
            "p1",
            SessionEventKind::Prompt {
                sender: "local".into(),
                text: "检查 demo.rs".into(),
                images: vec![],
            },
        ),
        ("plan-empty", SessionEventKind::Plan { entries: vec![] }),
        (
            "tool-1",
            SessionEventKind::ToolCall {
                tool_name: "read".into(),
                summary: "读取 demo.rs".into(),
                ok: Some(true),
                call_id: Some("c1".into()),
                kind: Some(ToolCallKind::Read),
                status: Some(ToolCallStatus::Completed),
                locations: vec![],
                content: vec![],
            },
        ),
        (
            "reply-1",
            SessionEventKind::AssistantDelta {
                text: "已检查完成。".into(),
            },
        ),
    ] {
        store
            .append_event(&SessionEvent {
                id: id.into(),
                session_id: session.id.clone(),
                request_id: Some("req-1".into()),
                timestamp_ms: 1_700_000_000_000,
                kind,
            })
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let handle = cx.open_window(size(px(820.), px(720.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.draft(&session.id, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    visual.update(|window, _| {
        let rendered_texts = texts(window);
        assert!(rendered_texts
            .iter()
            .any(|item| item.visible() && item.text().eq_ignore_ascii_case("codex")));
        assert!(rendered_texts
            .iter()
            .any(|item| item.visible() && item.text() == "已检查完成。"));
        assert!(rendered_texts
            .iter()
            .any(|item| item.visible() && item.text().contains(':')));
    });
    assert!(visual.debug_bounds("chat-message-header").is_some());
}

#[gpui_kit::test]
fn streaming_session_holds_history_until_user_scrolls_down(cx: &mut TestAppContext) {
    let runtime = minimap_test_runtime(&[("many", 7)]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(840.), px(560.)), |w, cx| {
        let mut view = TetherWindow::loading(w, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.draft("many", w, cx);
        view.state.active_mut().unwrap().session.status = SessionStatus::Running;
        cx.set_reduce_motion(false);
        view
    });
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut v);
    draw(&mut v);
    let viewport = handle
        .read_with(&v, |view, _| view.session_viewports["many"].clone())
        .unwrap();
    let scroll = &viewport.timeline_scroll;
    let max = scroll.max_offset().y;
    assert!(max > px(600.));
    let wheel = |v: &mut VisualTestContext, dy| {
        let position = v.debug_bounds("timeline").unwrap().center();
        v.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: Default::default(),
        });
        draw(v);
    };
    wheel(&mut v, 500.1875);
    let offset = scroll.offset().y;
    assert!(offset > -max + px(490.));
    for i in 0..24 {
        handle.update(&mut v,|view,w,cx|{
            let kind=match i%4{
                0=>SessionEventKind::ThoughtDelta{text:"检查步骤".into()},
                1=>serde_json::from_value(serde_json::json!({"type":"tool_call","tool_name":"测试","summary":"构建","call_id":format!("test-{i}"),"ok":null})).unwrap(),
                _=>SessionEventKind::AssistantDelta{text:"追加流式段落。\n\n".repeat(3)},
            };
            view.sync_events(std::iter::once(RuntimeEvent::SessionEventAppended(SessionEvent{id:format!("delta-{i}"),request_id:Some("many-6".into()),session_id:"many".into(),timestamp_ms:i,kind})),w,cx);
        }).unwrap();
        v.executor()
            .advance_clock(Duration::from_nanos(1_000_000_000 / 24 + 1));
        draw(&mut v);
        assert_eq!(scroll.offset().y, offset, "frame {i}");
        assert_eq!(viewport.browsing_state(), (true, 0));
    }
    assert!(scroll.max_offset().y > max + px(150.));
    wheel(&mut v, -100000.);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    assert!(!viewport.browsing_state().0);
    let plan = |v: &mut VisualTestContext, show: bool| {
        let entries = if show {
            vec![
                tether_core::PlanEntry {
                    content: "流式计划".into(),
                    status: tether_core::PlanStatus::InProgress,
                    priority: None
                };
                4
            ]
        } else {
            vec![]
        };
        handle
            .update(v, |view, w, cx| {
                view.sync_events(
                    std::iter::once(RuntimeEvent::SessionEventAppended(SessionEvent {
                        id: format!("plan-{show}"),
                        request_id: Some("many-6".into()),
                        session_id: "many".into(),
                        timestamp_ms: 25,
                        kind: SessionEventKind::Plan { entries },
                    })),
                    w,
                    cx,
                )
            })
            .unwrap();
        draw(v);
    };
    plan(&mut v, true);
    wheel(&mut v, 12.1875);
    let reading = scroll.offset().y;
    plan(&mut v, false);
    assert_eq!(
        scroll.offset().y,
        reading,
        "计划撤下时不能把已上滑的读者拖到新底部"
    );
    assert!(viewport.browsing_state().0);
    wheel(&mut v, -100000.);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    assert!(!viewport.browsing_state().0);
}

#[gpui_kit::test]
fn session_timeline_placeholders_preserve_minimap_targets_and_expanded_turns(
    cx: &mut TestAppContext,
) {
    let runtime = minimap_test_runtime(&[("many", 20)]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(920.), px(660.)), |window, cx| {
        cx.set_reduce_motion(true);
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.session_turn_limits.insert("many".into(), 20);
        view.draft("many", window, cx);
        view.expanded_events
            .insert("process-group:many-3-thought".into(), "many".into());
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    for _ in 0..3 {
        draw(&mut visual);
    }
    let viewport = handle
        .read_with(&visual, |view, _| view.session_viewports["many"].clone())
        .unwrap();
    let scroll = &viewport.timeline_scroll;
    let extent = scroll.max_offset().y;
    let old = visual
        .debug_bounds("timeline-placeholder:many-10-reply")
        .unwrap();
    assert!(visual
        .debug_bounds("assistant-reply:many-10-reply")
        .is_none());
    assert!(visual.debug_bounds("turn-prompt:many-0-prompt").is_some());
    assert!(visual.debug_bounds("turn-prompt:many-19-prompt").is_some());
    assert!(visual
        .debug_bounds("assistant-reply:many-3-reply")
        .is_some());
    handle
        .update(&mut visual, |view, w, cx| view.timeline_focus.focus(w, cx))
        .unwrap();
    draw(&mut visual);
    assert!(visual
        .debug_bounds("assistant-reply:many-10-reply")
        .is_some());
    handle
        .update(&mut visual, |view, w, cx| view.focus_composer(w, cx))
        .unwrap();
    draw(&mut visual);
    assert!(visual
        .debug_bounds("timeline-placeholder:many-10-reply")
        .is_some());
    hover_minimap(&mut visual);
    viewport.rail_scroll.scroll_to_item(21);
    draw(&mut visual);
    let target = visual.debug_bounds("turn-minimap:21").unwrap();
    visual.simulate_click(target.center(), Default::default());
    for _ in 0..3 {
        draw(&mut visual);
    }
    let real = visual
        .debug_bounds("assistant-reply:many-10-reply")
        .unwrap();
    assert!((real.top() - scroll.bounds().top()).abs() <= px(1.));
    assert_eq!(old.size.height, real.size.height);
    assert!((scroll.max_offset().y - extent).abs() <= px(1.));
    assert_eq!(viewport.active_index(), Some(21));
    visual.simulate_resize(size(px(760.), px(600.)));
    for _ in 0..3 {
        draw(&mut visual);
    }
    let resized = visual
        .debug_bounds("assistant-reply:many-10-reply")
        .unwrap();
    assert!((resized.top() - scroll.bounds().top()).abs() <= px(1.));
    assert!(resized.size.width < real.size.width);
}

#[gpui_kit::test]
fn session_composer_only_notifies_parent_on_control_changes(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};
    let runtime = minimap_test_runtime(&[("typing", 1)]);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        cx.set_reduce_motion(true);
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.state.active_mut().unwrap().session.status = SessionStatus::Running;
        view.focus_composer(window, cx);
        view
    });
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    v.run_until_parked();
    let notified = Rc::new(Cell::new(0));
    let _subscription = v.update(|w, cx| {
        let root = w.root::<TetherWindow>().unwrap().unwrap();
        let notified = notified.clone();
        cx.observe(&root, move |_, _| notified.set(notified.get() + 1))
    });
    v.simulate_input("你");
    assert!(notified.get() > 0);
    assert!(v.debug_bounds("composer-alternate").is_some());
    notified.set(0);
    let renders = handle.read_with(&v, |view, _| view.render_count).unwrap();
    v.simulate_input("好");
    v.simulate_input("世界");
    assert_eq!(notified.get(), 0);
    if gpui_kit::GPUI_FAST {
        assert_eq!(
            handle.read_with(&v, |view, _| view.render_count).unwrap(),
            renders
        );
    }
    handle
        .update(&mut v, |view, w, cx| {
            let input = &view.drafts["typing"];
            assert_eq!(input.read(cx).value().as_str(), "你好世界");
            input.update(cx, |input, cx| input.set_value("  ", w, cx));
        })
        .unwrap();
    assert!(notified.get() > 0);
    assert!(v.debug_bounds("composer-alternate").is_none());
}
