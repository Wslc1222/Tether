use std::{
    sync::{mpsc, Arc},
    time::Duration,
};

use tether_core::{
    AccessMode, AgentRunner, CancellationToken, RunnerError, RunnerEvent, RunnerOutcome,
    RunnerRequest, SqliteStore,
};

use super::*;

const WAIT: Duration = Duration::from_secs(3);

struct TestRunner(mpsc::Sender<(RunnerRequest, mpsc::Sender<()>)>);

impl AgentRunner for TestRunner {
    fn id(&self) -> &'static str {
        "test"
    }

    fn supports_images(&self) -> bool {
        true
    }

    fn detect(&self) -> RunnerInfo {
        RunnerInfo {
            id: self.id().into(),
            display_name: "测试执行器".into(),
            binary_path: None,
            available: true,
            detected_models: vec!["test-model".into()],
            thinking_levels: Vec::new(),
            default_model: None,
            default_thinking_level: None,
            model_thinking_levels: Default::default(),
            supports_images: self.supports_images(),
            supports_steer: false,
            brand: Some(RunnerBrand {
                icon_svg: r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M2 12h20" stroke="currentColor"/></svg>"#.into(),
                accent_light: 0x456789,
                accent_dark: 0xABCDEF,
            }),
            ..RunnerInfo::default()
        }
    }

    fn run(
        &self,
        request: RunnerRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        if request.external_session_id.is_none() {
            emit(RunnerEvent::ExternalSessionId(format!(
                "native-{}",
                request.session_id
            )))?;
        }
        emit(RunnerEvent::Progress(SessionEventKind::AssistantDelta {
            text: request.prompt.clone(),
        }))?;
        let (release, done) = mpsc::channel();
        self.0.send((request, release)).unwrap();
        done.recv_timeout(WAIT).unwrap();
        if cancellation.is_cancelled() {
            Ok(RunnerOutcome::Cancelled)
        } else {
            Ok(RunnerOutcome::Completed {
                summary: "完成".into(),
                changed_files: vec!["src/main.rs".into()],
            })
        }
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}

#[test]
fn deleting_a_session_clears_only_its_selection() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, _) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let dir = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let create = |title| {
        runtime
            .create_session(
                &workspace.id,
                "test",
                SessionOrigin::Local,
                title,
                None,
                None,
            )
            .unwrap()
    };
    let current = create("当前");
    let other = create("其他");
    let mut state = ConsoleState::load(&runtime).unwrap();
    state.select(&runtime, &current.id).unwrap();
    let events = runtime.subscribe();

    runtime.delete_session(&other.id).unwrap();
    state
        .apply_event(&runtime, events.recv_timeout(WAIT).unwrap(), true)
        .unwrap();
    assert_eq!(state.sessions.len(), 1);
    assert_eq!(state.active().unwrap().session.id, current.id);

    runtime.delete_session(&current.id).unwrap();
    state
        .apply_event(&runtime, events.recv_timeout(WAIT).unwrap(), true)
        .unwrap();
    assert!(state.sessions.is_empty());
    assert!(state.selected_session.is_none());
}

#[test]
fn merges_adjacent_deltas_of_the_same_kind_and_request() {
    let thought = |text: &str| SessionEventKind::ThoughtDelta { text: text.into() };
    let reply = |text: &str| SessionEventKind::AssistantDelta { text: text.into() };
    let mut timeline = Timeline::default();
    for (number, request, kind) in [
        (0, "first", thought("先")),
        (1, "first", thought("检查")),
        (2, "first", reply("检查")),
        (3, "first", reply("完成")),
        (
            4,
            "first",
            SessionEventKind::ToolCall {
                tool_name: "核对文件".into(),
                summary: "读取 README.md".into(),
                ok: Some(true),
                call_id: None,
                kind: None,
                status: None,
                locations: vec![],
                content: vec![],
            },
        ),
        (5, "first", reply("补充")),
        (6, "second", reply("新一轮")),
        (7, "second", thought("核对")),
        (8, "third", thought("重新核对")),
    ] {
        assert!(timeline.append(SessionEvent {
            id: number.to_string(),
            session_id: "session".into(),
            request_id: Some(request.into()),
            timestamp_ms: number,
            kind,
        }));
    }

    let rows = timeline.events;
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["0", "2", "4", "5", "6", "7", "8"]
    );
    assert!(matches!(&rows[0].kind, SessionEventKind::ThoughtDelta { text } if text == "先检查"));
    assert!(
        matches!(&rows[1].kind, SessionEventKind::AssistantDelta { text } if text == "检查完成")
    );
    assert!(matches!(&rows[2].kind, SessionEventKind::ToolCall { .. }));
}

#[test]
fn matching_tool_completion_updates_the_original_row() {
    let mut timeline = Timeline::default();
    let tool = |id: &str, request: &str, ok| SessionEvent {
        id: id.into(),
        session_id: "session".into(),
        request_id: Some(request.into()),
        timestamp_ms: 0,
        kind: SessionEventKind::ToolCall {
            tool_name: "读取文件".into(),
            summary: "README.md".into(),
            ok,
            call_id: None,
            kind: None,
            status: None,
            locations: vec![],
            content: vec![],
        },
    };
    let completed = tool("done", "first", Some(true));
    assert!(timeline.append(tool("start", "first", None)));
    assert!(timeline.append(tool("next", "second", None)));
    assert!(timeline.append(completed.clone()));
    assert!(!timeline.append(completed));

    let [finished, running] = timeline.events.as_slice() else {
        panic!("完成通知应更新原工具行，同名的新请求应有独立行");
    };
    assert_eq!(finished.id, "start");
    assert!(matches!(
        finished.kind,
        SessionEventKind::ToolCall { ok: Some(true), .. }
    ));
    assert!(matches!(
        running.kind,
        SessionEventKind::ToolCall { ok: None, .. }
    ));
}

#[test]
fn parallel_tool_completions_update_their_original_rows() {
    let mut timeline = Timeline::default();
    let tool = |id: &str, summary: &str, ok| SessionEvent {
        id: id.into(),
        session_id: "session".into(),
        request_id: Some("request".into()),
        timestamp_ms: 0,
        kind: SessionEventKind::ToolCall {
            tool_name: "读取文件".into(),
            summary: summary.into(),
            ok,
            call_id: None,
            kind: None,
            status: None,
            locations: vec![],
            content: vec![],
        },
    };
    assert!(timeline.append(tool("start-a", "README.md", None)));
    assert!(timeline.append(tool("start-b", "Cargo.toml", None)));
    assert!(timeline.append(tool("done-a", "README.md", Some(true))));
    assert!(matches!(
        timeline.events[1].kind,
        SessionEventKind::ToolCall { ok: None, .. }
    ));
    assert!(timeline.append(tool("done-b", "Cargo.toml", Some(false))));

    let [finished_a, finished_b] = timeline.events.as_slice() else {
        panic!("并行工具完成后应只保留两条原始工具行");
    };
    assert_eq!(finished_a.id, "start-a");
    assert_eq!(finished_b.id, "start-b");
    assert!(matches!(
        finished_a.kind,
        SessionEventKind::ToolCall { ok: Some(true), .. }
    ));
    assert!(matches!(
        finished_b.kind,
        SessionEventKind::ToolCall {
            ok: Some(false),
            ..
        }
    ));
}

#[test]
fn empty_console_follows_runtime_workspace_and_runner_changes() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, _) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let feed = runtime.subscribe();
    let mut state = ConsoleState::load(&runtime).unwrap();
    assert!(state.active().is_none());
    assert!(state.workspaces.is_empty());
    assert_eq!(state.runner_display_name("test"), "test");
    assert!(state.runner_brand("test").is_none());
    assert!(!state
        .submit_prompt_with_images(&runtime, "没有会话", &mut Vec::new())
        .unwrap());

    let workspace = runtime
        .add_workspace(std::env::temp_dir(), AccessMode::ReadOnly)
        .unwrap();
    state.detecting = true;
    runtime.detect_runners();
    let session = runtime
        .create_session(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "会话",
            None,
            None,
        )
        .unwrap();
    for event in feed.try_iter() {
        state.apply_event(&runtime, event, true).unwrap();
    }
    assert_eq!(state.workspaces[0].access_mode, AccessMode::ReadOnly);
    assert_eq!(state.runners[0].detected_models, ["test-model"]);
    assert_eq!(state.runner_display_name("test"), "测试执行器");
    assert_eq!(state.runner_brand("test"), state.runners[0].brand.as_ref());
    assert!(crate::icons::has_runner_icon("test"));
    assert!(!state.detecting);
    state.select(&runtime, &session.id).unwrap();
    assert!(state.active().unwrap().events().is_empty());

    runtime
        .set_workspace_access_mode(&workspace.id, AccessMode::AutoExecute)
        .unwrap();
    for event in feed.try_iter() {
        state.apply_event(&runtime, event, true).unwrap();
    }
    assert_eq!(state.workspaces[0].access_mode, AccessMode::AutoExecute);

    runtime.remove_workspace(&workspace.id).unwrap();
    for event in feed.try_iter() {
        state.apply_event(&runtime, event, true).unwrap();
    }
    assert!(state.workspaces.is_empty());
    assert!(state.sessions.is_empty());
    assert!(state.active().is_none());
}

#[test]
fn remote_prompt_marks_a_local_session_even_before_an_upsert() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, _) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let workspace = runtime
        .add_workspace(std::env::temp_dir(), AccessMode::ReadOnly)
        .unwrap();
    let original = runtime
        .create_session(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "会话",
            None,
            None,
        )
        .unwrap();
    let mut state = ConsoleState::load(&runtime).unwrap();
    assert!(!state.active().unwrap().session.has_bot_prompt);

    for (sender, expected) in [
        (" USER ", false),
        ("plugin:review", false),
        ("bot-x", true),
        ("你", true),
    ] {
        let event = SessionEvent {
            id: sender.into(),
            session_id: original.id.clone(),
            request_id: None,
            timestamp_ms: original.updated_at_ms,
            kind: SessionEventKind::Prompt {
                sender: sender.into(),
                text: "继续".into(),
                images: Vec::new(),
            },
        };
        state
            .apply_event(&runtime, RuntimeEvent::SessionEventAppended(event), true)
            .unwrap();
        assert_eq!(state.active().unwrap().session.has_bot_prompt, expected);
        state
            .apply_event(
                &runtime,
                RuntimeEvent::SessionUpserted(original.clone()),
                true,
            )
            .unwrap();
        assert_eq!(state.active().unwrap().session.has_bot_prompt, expected);
    }
}

#[test]
fn selected_session_receives_prompts_and_other_sessions_keep_streaming() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, running) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let workspace = runtime
        .add_workspace(std::env::temp_dir(), AccessMode::ReadOnly)
        .unwrap();
    let first = runtime
        .create_session(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "第一条",
            None,
            None,
        )
        .unwrap();
    let second = runtime
        .create_session(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "第二条",
            None,
            None,
        )
        .unwrap();
    let feed = runtime.subscribe();
    let mut state = ConsoleState::load(&runtime).unwrap();
    state.select(&runtime, &first.id).unwrap();

    assert!(!state
        .submit_prompt_with_images(&runtime, " \n ", &mut Vec::new())
        .unwrap());
    assert!(state
        .submit_prompt_with_images(&runtime, "核对第一条", &mut Vec::new())
        .unwrap());
    let (_, release_first) = running.recv_timeout(WAIT).unwrap();
    assert!(!state
        .submit_prompt_with_images(&runtime, "重复提交", &mut Vec::new())
        .unwrap());

    state.select(&runtime, &second.id).unwrap();
    assert!(state
        .submit_prompt_with_images(&runtime, "核对第二条", &mut Vec::new())
        .unwrap());
    let (_, release_second) = running.recv_timeout(WAIT).unwrap();
    for event in feed.try_iter() {
        state.apply_event(&runtime, event, true).unwrap();
    }
    let first_row = state
        .sessions
        .iter()
        .find(|row| row.session.id == first.id)
        .unwrap();
    assert_eq!(first_row.session.status, SessionStatus::Running);
    assert!(first_row.session.unread);
    let selected = state.active().unwrap();
    assert_eq!(selected.session.status, SessionStatus::Running);
    assert!(!selected.session.unread);
    assert_eq!(selected.events().len(), 2);
    assert!(
        matches!(&selected.events()[0].kind, SessionEventKind::Prompt { text, .. } if text == "核对第二条")
    );

    assert!(runtime.cancel_session(&first.id));
    release_first.send(()).unwrap();
    release_second.send(()).unwrap();
    while state
        .sessions
        .iter()
        .any(|row| row.session.status == SessionStatus::Running)
    {
        state
            .apply_event(&runtime, feed.recv_timeout(WAIT).unwrap(), true)
            .unwrap();
    }
    assert!(matches!(
        &state.active().unwrap().events()[2].kind,
        SessionEventKind::Completed { changed_files, .. } if changed_files == &["src/main.rs"]
    ));
    state.select(&runtime, &first.id).unwrap();
    let selected = state.active().unwrap();
    assert_eq!(selected.session.status, SessionStatus::Cancelled);
    assert!(!selected.session.unread);
    assert_eq!(selected.events().len(), 3);
    assert!(
        matches!(&selected.events()[0].kind, SessionEventKind::Prompt { text, .. } if text == "核对第一条")
    );
    assert!(matches!(
        &selected.events()[2].kind,
        SessionEventKind::Cancelled
    ));
}

#[test]
fn sidebar_timestamps_advance_only_on_terminal_events() {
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
    let running = |id: &str, timestamp| Session {
        id: id.into(),
        title: format!("会话 {id}"),
        workspace_id: workspace.id.clone(),
        runner_id: "test".into(),
        owner_plugin: None,
        origin: SessionOrigin::Local,
        status: SessionStatus::Running,
        title_customized: false,
        has_bot_prompt: false,
        external_session_id: None,
        model: None,
        thinking_level: None,
        service_tier: None,
        permission_mode: None,
        unread: false,
        created_at_ms: timestamp,
        updated_at_ms: timestamp,
        last_attention_at_ms: None,
    };
    let a = running("A", 10);
    let b = running("B", 20);
    let runtime = TetherRuntime::new(store).unwrap();
    let assert_order = |state: &ConsoleState, expected| {
        let mut sessions: Vec<_> = state.sessions.iter().map(|row| &row.session).collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at_ms));
        assert_eq!(
            sessions
                .iter()
                .map(|session| (session.id.as_str(), session.updated_at_ms))
                .collect::<Vec<_>>(),
            expected
        );
    };
    let append = |session: &Session, timestamp_ms, kind| {
        RuntimeEvent::SessionEventAppended(SessionEvent {
            id: format!("{}-{timestamp_ms}", session.id),
            session_id: session.id.clone(),
            request_id: Some(format!("request-{}", session.id)),
            timestamp_ms,
            kind,
        })
    };
    for (status, terminal) in [
        (
            SessionStatus::Completed,
            SessionEventKind::Completed {
                summary: "已完成".into(),
                changed_files: Vec::new(),
            },
        ),
        (
            SessionStatus::Failed,
            SessionEventKind::Failed {
                message: "执行失败".into(),
            },
        ),
        (SessionStatus::Cancelled, SessionEventKind::Cancelled),
    ] {
        let mut state = ConsoleState {
            workspaces: vec![workspace.clone()],
            ..ConsoleState::default()
        };
        state.upsert_session(a.clone());
        state.upsert_session(b.clone());
        for session in [&a, &b] {
            let mut native = session.clone();
            native.external_session_id = Some(format!("native-{}", session.id));
            for event in [
                append(
                    session,
                    30,
                    SessionEventKind::Prompt {
                        sender: "你".into(),
                        text: "继续".into(),
                        images: Vec::new(),
                    },
                ),
                RuntimeEvent::SessionUpserted(native),
                append(
                    session,
                    40,
                    SessionEventKind::ThoughtDelta {
                        text: "思考".into(),
                    },
                ),
                append(
                    session,
                    50,
                    SessionEventKind::AssistantDelta {
                        text: "正文".into(),
                    },
                ),
                append(
                    session,
                    60,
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
            ] {
                state.apply_event(&runtime, event, true).unwrap();
                assert_order(&state, [("B", 20), ("A", 10)]);
            }
        }
        state
            .apply_event(&runtime, append(&a, 70, terminal), true)
            .unwrap();
        assert_order(&state, [("A", 70), ("B", 20)]);

        let mut ended = a.clone();
        ended.status = status;
        ended.updated_at_ms = 70;
        state
            .apply_event(&runtime, RuntimeEvent::SessionUpserted(ended), true)
            .unwrap();
        assert_order(&state, [("A", 70), ("B", 20)]);
        assert!(state
            .sessions
            .iter()
            .any(|row| row.session.id == "A" && row.session.status == status));
    }
}

#[test]
fn history_snapshot_and_queued_events_do_not_duplicate_output() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, running) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let workspace = runtime
        .add_workspace(std::env::temp_dir(), AccessMode::ReadOnly)
        .unwrap();
    let feed = runtime.subscribe();
    let mut state = ConsoleState::load(&runtime).unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "会话",
            None,
            None,
        )
        .unwrap();
    state
        .apply_event(&runtime, feed.recv_timeout(WAIT).unwrap(), true)
        .unwrap();
    runtime.send_prompt(&session.id, "你", "一段回复").unwrap();
    let (_, release) = running.recv_timeout(WAIT).unwrap();

    state.select(&runtime, &session.id).unwrap();
    for event in feed.try_iter() {
        let appended = matches!(event, RuntimeEvent::SessionEventAppended(_));
        let changed = state.apply_event(&runtime, event, true).unwrap();
        if appended {
            assert!(!changed);
        }
    }
    assert_eq!(state.active().unwrap().events().len(), 2);
    assert!(
        matches!(&state.active().unwrap().events()[1].kind, SessionEventKind::AssistantDelta { text } if text == "一段回复")
    );
    assert!(!state.active().unwrap().session.unread);
    release.send(()).unwrap();
}

#[test]
fn external_bot_sessions_appear_live_and_resume_in_the_console() {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let (started, running) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let workspace = runtime
        .add_workspace(std::env::temp_dir(), AccessMode::ReadOnly)
        .unwrap();
    let local = runtime
        .create_session(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "本地会话",
            None,
            None,
        )
        .unwrap();
    let feed = runtime.subscribe();
    let mut state = ConsoleState::load(&runtime).unwrap();

    // 模拟外部 Bot 在 MCP 入口对共享运行时发出的创建会话和提交指令操作。
    let bot = runtime.clone();
    let origin = SessionOrigin::Bot {
        bot_id: "remote-test".into(),
    };
    let remote = bot
        .create_session(
            &workspace.id,
            "test",
            origin.clone(),
            "远程会话",
            None,
            None,
        )
        .unwrap();
    let first_id = bot
        .send_prompt(&remote.id, "remote-test", "远程发起")
        .unwrap();
    let (first, finish_first) = running.recv_timeout(WAIT).unwrap();
    assert_eq!(first.request_id, first_id);
    for event in feed.try_iter() {
        state.apply_event(&runtime, event, true).unwrap();
    }
    assert_eq!(state.sessions.len(), 2);
    assert_eq!(state.active().unwrap().session.id, local.id);
    let remote_row = state
        .sessions
        .iter()
        .find(|row| row.session.id == remote.id)
        .unwrap();
    assert_eq!(remote_row.session.origin, origin);
    assert_eq!(remote_row.session.status, SessionStatus::Running);
    assert!(remote_row.session.unread);

    state.select(&runtime, &remote.id).unwrap();
    let active = state.active().unwrap();
    assert!(!active.session.unread);
    assert!(matches!(&active.events()[0].kind,
        SessionEventKind::Prompt { sender, text, .. } if sender == "remote-test" && text == "远程发起"));
    assert!(matches!(&active.events()[1].kind,
        SessionEventKind::AssistantDelta { text } if text == "远程发起"));
    assert!(!state
        .submit_prompt_with_images(&runtime, "重复提交", &mut Vec::new())
        .unwrap());
    finish_first.send(()).unwrap();
    while state.active().unwrap().session.status == SessionStatus::Running {
        state
            .apply_event(&runtime, feed.recv_timeout(WAIT).unwrap(), true)
            .unwrap();
    }
    assert_eq!(
        state.active().unwrap().session.status,
        SessionStatus::Completed
    );

    assert!(state
        .submit_prompt_with_images(&runtime, "本地接管续聊", &mut Vec::new())
        .unwrap());
    let (second, finish_second) = running.recv_timeout(WAIT).unwrap();
    assert_ne!(second.request_id, first_id);
    assert_eq!(second.session_id, remote.id);
    assert_eq!(
        second.external_session_id,
        Some(format!("native-{}", remote.id))
    );
    finish_second.send(()).unwrap();
    while state.active().unwrap().session.status == SessionStatus::Running {
        state
            .apply_event(&runtime, feed.recv_timeout(WAIT).unwrap(), true)
            .unwrap();
    }
    let active = state.active().unwrap();
    assert_eq!(active.session.status, SessionStatus::Completed);
    assert_eq!(active.session.origin, origin);
    assert_eq!(state.sessions.len(), 2);
    assert!(active.events().iter().any(|event| {
        event.request_id.as_deref() == Some(&second.request_id)
            && matches!(&event.kind, SessionEventKind::Prompt { sender, text, .. }
                if sender == "你" && text == "本地接管续聊")
    }));
    assert!(active.events().iter().any(|event| {
        event.request_id.as_deref() == Some(&second.request_id)
            && matches!(&event.kind, SessionEventKind::AssistantDelta { text }
                if text == "本地接管续聊")
    }));
}

#[test]
fn image_only_submission_clears_the_draft_only_after_acceptance() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, running) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "图片会话",
            None,
            None,
        )
        .unwrap();
    let mut state = ConsoleState::load(&runtime).unwrap();
    state.select(&runtime, &session.id).unwrap();
    let path = directory.path().join("image.png");
    let mut draft = vec![ImageAttachment {
        path: path.clone(),
        mime_type: "image/png".into(),
        name: None,
    }];
    assert!(matches!(
        state.submit_prompt_with_images(&runtime, "", &mut draft),
        Err(RuntimeError::InvalidAttachment(_))
    ));
    assert_eq!(draft.len(), 1);

    std::fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
    let image = draft[0].clone();
    assert!(state
        .submit_prompt_with_images(&runtime, "", &mut draft)
        .unwrap());
    assert!(draft.is_empty());
    assert_eq!(
        state.active().unwrap().session.status,
        SessionStatus::Running
    );
    let (request, release) = running.recv_timeout(WAIT).unwrap();
    assert!(request.prompt.is_empty());
    assert_eq!(request.images, [image]);
    release.send(()).unwrap();
}

#[test]
fn load_and_question_updates_track_pending_questions_and_visibility() {
    use crate::test_support::QuestionFixture;
    use tether_core::{UserQuestion, UserQuestionResponse};

    let fixture = QuestionFixture::start(vec![UserQuestion {
        id: "detail".into(),
        header: None,
        prompt: "请补充信息".into(),
        options: Vec::new(),
        multi_select: false,
        allow_custom: true,
        secret: false,
    }]);
    let runtime = &fixture.runtime;
    let session = &fixture.session;
    let other = runtime
        .create_session(
            &session.workspace_id,
            &session.runner_id,
            SessionOrigin::Local,
            "另一会话",
            None,
            None,
        )
        .unwrap();
    let mut state = ConsoleState::load(runtime).unwrap();
    let index = state
        .sessions
        .iter()
        .position(|row| row.session.id == session.id)
        .unwrap();
    assert_eq!(
        state.sessions[index].pending_question.as_ref(),
        Some(&fixture.pending)
    );
    assert!(state
        .sessions
        .iter()
        .find(|row| row.session.id == other.id)
        .unwrap()
        .pending_question
        .is_none());

    for (selected_id, conversation_visible, unread) in [
        (session.id.as_str(), true, false),
        (session.id.as_str(), false, true),
        (other.id.as_str(), true, true),
    ] {
        state.select(runtime, &session.id).unwrap();
        state.select(runtime, selected_id).unwrap();
        let update = |question| RuntimeEvent::QuestionUpdated {
            session_id: session.id.clone(),
            question,
        };
        state
            .apply_event(
                runtime,
                update(Some(fixture.pending.clone())),
                conversation_visible,
            )
            .unwrap();
        assert_eq!(
            state.sessions[index].pending_question.as_ref(),
            Some(&fixture.pending)
        );
        assert_eq!(state.sessions[index].session.unread, unread);
        state
            .apply_event(runtime, update(None), conversation_visible)
            .unwrap();
        assert!(state.sessions[index].pending_question.is_none());
        assert_eq!(state.sessions[index].session.unread, unread);
    }
    runtime
        .answer_question(
            &session.id,
            &fixture.pending.question_id,
            UserQuestionResponse::Dismissed,
        )
        .unwrap();
}

#[test]
fn plugin_registered_session_keeps_native_id_after_metadata_update() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, _) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let dir = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let mut state = ConsoleState::load(&runtime).unwrap();
    let events = runtime.subscribe();
    let session = runtime
        .create_session_with_external_id(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "登记会话",
            Some("native-thread".into()),
            None,
            None,
        )
        .unwrap();
    state
        .apply_event(&runtime, events.recv_timeout(WAIT).unwrap(), false)
        .unwrap();
    state.select(&runtime, &session.id).unwrap();
    runtime
        .update_session(
            &session.id,
            tether_core::SessionUpdate {
                title: Some("更新后的标题".into()),
                ..Default::default()
            },
        )
        .unwrap();
    for event in events.try_iter() {
        state.apply_event(&runtime, event, true).unwrap();
    }
    let active = &state.active().unwrap().session;
    assert_eq!(active.title, "更新后的标题");
    assert_eq!(active.external_session_id.as_deref(), Some("native-thread"));
}

fn timeline_store() -> SqliteStore {
    let store = SqliteStore::open_in_memory().unwrap();
    let workspace = Workspace {
        id: "lru-work".into(),
        name: "历史".into(),
        path: std::env::temp_dir(),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
        group_id: None,
        sort_order: 0,
    };
    store.create_workspace(&workspace).unwrap();
    for index in 0..RECENT_TIMELINES + 5 {
        let id = format!("lru-{index}");
        store
            .create_session(&Session {
                id: id.clone(),
                workspace_id: workspace.id.clone(),
                title: id.clone(),
                runner_id: "test".into(),
                owner_plugin: None,
                origin: SessionOrigin::Local,
                title_customized: false,
                has_bot_prompt: false,
                status: SessionStatus::Idle,
                external_session_id: None,
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                unread: false,
                created_at_ms: index as i64,
                updated_at_ms: index as i64,
                last_attention_at_ms: None,
            })
            .unwrap();
        store
            .append_event(&SessionEvent {
                id: format!("{id}-reply"),
                session_id: id,
                request_id: None,
                timestamp_ms: index as i64,
                kind: SessionEventKind::AssistantDelta {
                    text: format!("历史 {index}"),
                },
            })
            .unwrap();
    }
    store
}

#[test]
fn paged_timeline_coalesces_across_pages_and_keeps_raw_snapshot_tail() {
    let store = timeline_store();
    for i in 0..835 {
        let text = format!("{i},");
        let kind = if i < 403 {
            SessionEventKind::ThoughtDelta { text }
        } else {
            SessionEventKind::AssistantDelta { text }
        };
        store
            .append_event(&SessionEvent {
                id: format!("chunk-{i}"),
                session_id: "lru-0".into(),
                request_id: Some("turn".into()),
                timestamp_ms: i,
                kind,
            })
            .unwrap();
    }
    let runtime = TetherRuntime::new(store).unwrap();
    let timeline = Timeline::load(&runtime, "lru-0").unwrap();
    assert_eq!(timeline.snapshot_tail.as_deref(), Some("chunk-834"));
    assert_eq!(timeline.events.len(), 3);
    assert_eq!(timeline.events[1].id, "chunk-0");
    assert_eq!(timeline.events[2].id, "chunk-403");
    assert_eq!(
        timeline.events[1].kind,
        SessionEventKind::ThoughtDelta {
            text: (0..403).map(|i| format!("{i},")).collect(),
        }
    );
    assert_eq!(
        timeline.events[2].kind,
        SessionEventKind::AssistantDelta {
            text: (403..835).map(|i| format!("{i},")).collect(),
        }
    );
}

#[test]
fn timeline_byte_pressure_evicts_oldest_idle_only_and_preserves_pinned_rows() {
    let runtime = TetherRuntime::new(timeline_store()).unwrap();
    let mut state = ConsoleState::load(&runtime).unwrap();
    for i in 0..4 {
        state.select(&runtime, &format!("lru-{i}")).unwrap();
        if i == 0 {
            state.active_mut().unwrap().session.status = SessionStatus::Running;
        }
    }
    state.prepare_referenced_timelines(&runtime, BTreeSet::from(["lru-1".into()]));
    let loaded = |state: &ConsoleState, id: &str| {
        state
            .sessions
            .iter()
            .any(|row| row.session.id == id && row.timeline.is_some())
    };
    let before: usize = state
        .sessions
        .iter()
        .filter_map(|row| row.timeline.as_ref())
        .map(Timeline::bytes)
        .sum();
    let timeline = state.active_mut().unwrap().timeline.as_mut().unwrap();
    let mut large = timeline.events[0].clone();
    large.id = "large".into();
    large.kind = SessionEventKind::AssistantDelta {
        text: "x".repeat(4096),
    };
    timeline.append(large);
    state.trim_to_budget(before);
    assert!(loaded(&state, "lru-0") && loaded(&state, "lru-1") && loaded(&state, "lru-3"));
    assert!(!loaded(&state, "lru-2"));
}

#[test]
fn timeline_lru_evicts_old_idle_history_and_restores_it_from_sqlite() {
    let store = timeline_store();
    let runtime = TetherRuntime::new(store).unwrap();
    let mut state = ConsoleState::load(&runtime).unwrap();
    state.select(&runtime, "lru-0").unwrap();
    state.active_mut().unwrap().session.status = SessionStatus::Running;
    state.select(&runtime, "lru-1").unwrap();
    state.active_mut().unwrap().pending_approval = Some(PendingApproval {
        approval_id: "approval".into(),
        session_id: "lru-1".into(),
        request_id: "request".into(),
        title: "待确认".into(),
        detail: None,
        options: Vec::new(),
    });
    let referenced = state
        .sessions
        .iter_mut()
        .find(|row| row.session.id == "lru-3")
        .unwrap();
    referenced.session.unread = true;
    state.prepare_referenced_timelines(&runtime, BTreeSet::from(["lru-3".into()]));
    assert_eq!(state.active().unwrap().session.id, "lru-1");
    for index in 2..RECENT_TIMELINES + 5 {
        if index != 3 {
            state.select(&runtime, &format!("lru-{index}")).unwrap();
        }
    }
    let find = |state: &ConsoleState, index| {
        state
            .sessions
            .iter()
            .position(|row| row.session.id == format!("lru-{index}"))
            .unwrap()
    };
    assert_eq!(
        state
            .sessions
            .iter()
            .filter(|row| row.timeline.is_some())
            .count(),
        RECENT_TIMELINES + 4
    );
    assert!(state.sessions[find(&state, 0)].timeline.is_some());
    assert!(state.sessions[find(&state, 1)].timeline.is_some());
    assert!(state.sessions[find(&state, 2)].timeline.is_none());
    let old = find(&state, 2);
    state.sessions[old].session.unread = true;
    assert!(state.select(&runtime, "lru-2").unwrap());
    assert_eq!(state.active().unwrap().events()[0].id, "lru-2-reply");
    let referenced = find(&state, 3);
    assert_eq!(state.sessions[referenced].events()[0].id, "lru-3-reply");
    assert!(state.sessions[referenced].session.unread);
    state.prepare_referenced_timelines(&runtime, BTreeSet::new());
    assert!(state.sessions[referenced].timeline.is_none());
}

#[test]
fn snapshot_boundary_discards_overlap_and_live_deltas_keep_only_the_last_id() {
    let store = SqliteStore::open_in_memory().unwrap();
    let (started, running) = mpsc::channel();
    let runtime = TetherRuntime::new(store).unwrap();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let dir = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "历史",
            None,
            None,
        )
        .unwrap();
    let feed = runtime.subscribe();
    runtime.send_prompt(&session.id, "你", "正文").unwrap();
    let (_, release) = running.recv_timeout(WAIT).unwrap();
    let mut state = ConsoleState::load(&runtime).unwrap();
    let snapshot: Vec<_> = feed
        .try_iter()
        .filter_map(|event| match event {
            RuntimeEvent::SessionEventAppended(event) => Some(event),
            _ => None,
        })
        .collect();
    assert_eq!(snapshot.len(), 2);
    let timeline = state.active_mut().unwrap().timeline.as_mut().unwrap();
    for event in snapshot {
        assert!(timeline.snapshot_contains(&runtime, &event).unwrap());
    }
    assert!(timeline.snapshot_tail.is_none());
    let mut chunk = timeline.events.last().unwrap().clone();
    for index in 0..10_000 {
        chunk.id = format!("chunk-{index}");
        chunk.kind = SessionEventKind::AssistantDelta { text: ".".into() };
        assert!(timeline.append(chunk.clone()));
        assert!(!timeline.append(chunk.clone()));
    }
    assert_eq!(timeline.events.len(), 2);
    assert_eq!(timeline.last_live_id.as_deref(), Some("chunk-9999"));
    assert!(
        matches!(&timeline.events[1].kind, SessionEventKind::AssistantDelta { text } if text == &format!("正文{}", ".".repeat(10_000)))
    );
    release.send(()).unwrap();
}

#[test]
fn hidden_live_deltas_only_invalidate_for_the_first_unread_change() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, _) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let dir = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "test",
            SessionOrigin::Local,
            "后台流",
            None,
            None,
        )
        .unwrap();
    let mut state = ConsoleState::load(&runtime).unwrap();
    for (index, expected) in [true, false, false].into_iter().enumerate() {
        let event = RuntimeEvent::SessionEventAppended(SessionEvent {
            id: format!("delta-{index}"),
            session_id: session.id.clone(),
            request_id: Some("request".into()),
            timestamp_ms: index as i64,
            kind: SessionEventKind::AssistantDelta {
                text: index.to_string(),
            },
        });
        assert_eq!(
            state
                .apply_window_event(&runtime, event, false, true)
                .unwrap(),
            expected
        );
    }
    let row = state.active().unwrap();
    assert!(row.session.unread);
    assert!(
        matches!(&row.events()[0].kind, SessionEventKind::AssistantDelta { text } if text == "012")
    );
}

#[test]
fn explicit_unread_update_clears_only_the_target_background_session() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, _) = mpsc::channel();
    runtime.register_runner(Arc::new(TestRunner(started)));
    let dir = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let [target, other] = ["待清除", "继续未读"].map(|title| {
        runtime
            .create_session(
                &workspace.id,
                "test",
                SessionOrigin::Local,
                title,
                None,
                None,
            )
            .unwrap()
    });
    let mut state = ConsoleState::load(&runtime).unwrap();
    let unread = |state: &ConsoleState, id: &str| {
        state
            .sessions
            .iter()
            .find(|row| row.session.id == id)
            .unwrap()
            .session
            .unread
    };
    for session in [&target, &other] {
        assert!(state
            .apply_window_event(
                &runtime,
                RuntimeEvent::SessionEventAppended(SessionEvent {
                    id: format!("delta-{}", session.id),
                    session_id: session.id.clone(),
                    request_id: Some("request".into()),
                    timestamp_ms: 1,
                    kind: SessionEventKind::AssistantDelta {
                        text: "后台回复".into()
                    },
                }),
                false,
                true,
            )
            .unwrap());
        let mut completed = session.clone();
        completed.status = SessionStatus::Completed;
        assert!(!completed.unread);
        state
            .apply_window_event(
                &runtime,
                RuntimeEvent::SessionUpserted(completed),
                false,
                true,
            )
            .unwrap();
        assert!(unread(&state, &session.id));
    }

    let events = runtime.subscribe();
    runtime
        .update_session(
            &target.id,
            tether_core::SessionUpdate {
                unread: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
    state
        .apply_window_event(&runtime, events.try_recv().unwrap(), false, true)
        .unwrap();
    assert!(unread(&state, &target.id));
    let event = events.try_recv().unwrap();
    assert!(state
        .apply_window_event(&runtime, event.clone(), false, true)
        .unwrap());
    assert!(!unread(&state, &target.id));
    assert!(unread(&state, &other.id));
    assert!(!state
        .apply_window_event(&runtime, event, false, true)
        .unwrap());
}

#[test]
fn replay_and_live_snapshots_preserve_first_positions_for_parallel_tools_and_plan() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("events.sqlite");
    let rt = TetherRuntime::with_default_runners(SqliteStore::open(&db).unwrap()).unwrap();
    let ws = rt.add_workspace(dir.path(), AccessMode::ReadOnly).unwrap();
    let session = rt
        .create_session(&ws.id, "codex", SessionOrigin::Local, "测试", None, None)
        .unwrap();
    let store = SqliteStore::open(&db).unwrap();
    let mut live = Timeline::default();
    let tool = |id: &str, status: &str| json!({"type":"tool_call","tool_name":"sh","summary":"检查","call_id":id,"status":status});
    for (index, kind) in [
        tool("a", "pending"),
        tool("b", "pending"),
        json!({"type":"plan","entries":[{"content":"检查","status":"pending"}]}),
        tool("b", "failed"),
        tool("a", "completed"),
        tool("b", "in_progress"),
        tool("a", "completed"),
        json!({"type":"plan","entries":[{"content":"检查","status":"completed"}]}),
        json!({"type":"plan","entries":[]}),
        tool("c", "completed"),
        tool("", "pending"),
        json!({"type":"tool_call","tool_name":"sh","summary":"检查","ok":true}),
    ]
    .into_iter()
    .enumerate()
    {
        let event = SessionEvent {
            id: index.to_string(),
            session_id: session.id.clone(),
            request_id: Some("r".into()),
            timestamp_ms: index as i64,
            kind: serde_json::from_value::<SessionEventKind>(kind)
                .unwrap()
                .normalized(),
        };
        store.append_event(&event).unwrap();
        live.append(event);
        if index == 7 {
            assert!(
                matches!(&live.events[2].kind,SessionEventKind::Plan{entries} if entries[0].status==tether_core::PlanStatus::Completed)
            );
        }
    }
    assert_eq!(store.list_session_events(&session.id).unwrap().len(), 10);
    let replay = Timeline::load(&rt, &session.id).unwrap();
    assert_eq!(replay.events, live.events);
    assert_eq!(
        live.events
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["0", "1", "2", "9", "10"]
    );
    assert!(matches!(
        live.events[0].kind,
        SessionEventKind::ToolCall { ok: Some(true), .. }
    ));
    assert!(matches!(
        live.events[1].kind,
        SessionEventKind::ToolCall {
            ok: Some(false),
            ..
        }
    ));
    assert!(matches!(&live.events[2].kind,SessionEventKind::Plan{entries} if entries.is_empty()));
}
