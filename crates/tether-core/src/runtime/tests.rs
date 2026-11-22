use super::*;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(5);

enum Finish {
    Success,
    Fail,
    Panic,
}

struct Call {
    request: RunnerRequest,
    finish: mpsc::Sender<Finish>,
}

struct MockRunner(mpsc::Sender<Call>, bool);

impl AgentRunner for MockRunner {
    fn id(&self) -> &'static str {
        "mock"
    }

    fn supports_images(&self) -> bool {
        self.1
    }

    fn detect(&self) -> RunnerInfo {
        RunnerInfo {
            id: self.id().into(),
            display_name: "Mock".into(),
            binary_path: None,
            available: true,
            detected_models: vec!["test-model".into()],
            thinking_levels: Vec::new(),
            default_model: None,
            default_thinking_level: None,
            model_thinking_levels: Default::default(),
            supports_images: self.supports_images(),
            brand: None,
        }
    }

    fn run(
        &self,
        request: RunnerRequest,
        cancellation: &CancellationToken,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        emit(RunnerEvent::ExternalSessionId(format!(
            "native-{}",
            request.session_id
        )))?;
        emit(RunnerEvent::ResolvedOptions {
            model: Some("resolved-model".into()),
            thinking_level: Some("xhigh".into()),
        })?;
        emit(RunnerEvent::Progress(SessionEventKind::ThoughtDelta {
            text: "检查工作区".into(),
        }))?;
        emit(RunnerEvent::Progress(SessionEventKind::AssistantDelta {
            text: "已读取".into(),
        }))?;
        let (finish, ready) = mpsc::channel();
        self.0.send(Call { request, finish }).unwrap();
        while !cancellation.is_cancelled() {
            match ready.recv_timeout(Duration::from_millis(10)) {
                Ok(Finish::Success) => {
                    return Ok(RunnerOutcome::Completed {
                        summary: "完成".into(),
                        changed_files: vec!["README.md".into()],
                    })
                }
                Ok(Finish::Fail) => return Err(RunnerError::Runtime("测试失败".into())),
                Ok(Finish::Panic) => panic!("测试 Runner 异常退出"),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(RunnerOutcome::Cancelled)
    }

    fn terminal_handoff_command(&self, external_session_id: &str) -> Option<String> {
        Some(format!("mock resume {}", shell_quote(external_session_id)))
    }
}

fn runtime() -> (TetherRuntime, mpsc::Receiver<Call>) {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, false)));
    (runtime, calls)
}

#[test]
fn default_runner_brands_are_available_before_detection() {
    let runtime =
        TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap();
    let brands = runtime.runner_brands();
    assert_eq!(brands.len(), 2);
    for (id, light, dark) in [("codex", 0x694BE0, 0xA48BFF), ("agy", 0x0284C7, 0x38BDF8)] {
        let brand = &brands[id];
        assert!(brand.icon_svg.starts_with("<svg"));
        assert_eq!((brand.accent_light, brand.accent_dark), (light, dark));
    }
}

#[test]
fn brain_prompt_marks_a_local_session_in_the_first_running_update() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    assert!(!session.has_brain_prompt);
    let events = runtime.subscribe();

    runtime.send_prompt(&session.id, "brain-x", "继续").unwrap();
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::SessionEventAppended(event)
            if event.session_id == session.id
                && matches!(&event.kind, SessionEventKind::Prompt { sender, .. } if sender == "brain-x")
    ));
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::SessionUpserted(updated)
            if updated.id == session.id && updated.has_brain_prompt
                && updated.origin == SessionOrigin::Local && updated.status == SessionStatus::Running
    ));
    let call = calls.recv_timeout(WAIT).unwrap();
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
}

#[test]
fn deletes_idle_sessions_and_broadcasts_deletion_but_refuses_running_sessions() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let idle = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let running = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();

    runtime.delete_session(&idle.id).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), RuntimeEvent::SessionDeleted(id) if id == idle.id)
    );
    assert!(runtime.get_session(&idle.id).unwrap().is_none());
    assert!(
        matches!(runtime.delete_session(&idle.id), Err(RuntimeError::SessionNotFound(id)) if id == idle.id)
    );

    runtime.send_prompt(&running.id, "你", "继续").unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    assert!(
        matches!(runtime.delete_session(&running.id), Err(RuntimeError::SessionBusy(id)) if id == running.id)
    );
    assert_eq!(
        runtime.get_session(&running.id).unwrap().unwrap().status,
        SessionStatus::Running
    );
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &running.id, SessionStatus::Completed);
}

#[test]
fn updates_idle_session_options_in_storage_and_broadcasts_them() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("test.db");
    let runtime = TetherRuntime::new(SqliteStore::open(&database).unwrap()).unwrap();
    let (started, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, false)));
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    assert!(matches!(
        runtime.update_session_options("missing", None, None),
        Err(RuntimeError::SessionNotFound(id)) if id == "missing"
    ));
    let updated = runtime
        .update_session_options(&session.id, Some("new-model".into()), Some("high".into()))
        .unwrap();
    let stored = SqliteStore::open(&database)
        .unwrap()
        .get_session(&session.id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.model.as_deref(), Some("new-model"));
    assert_eq!(stored.thinking_level.as_deref(), Some("high"));
    assert_eq!(updated.model, stored.model);
    assert_eq!(updated.thinking_level, stored.thinking_level);
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::SessionUpserted(session)
            if session.id == updated.id && session.model == updated.model
                && session.thinking_level == updated.thinking_level
    ));
    runtime.send_prompt(&session.id, "你", "继续").unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(call.request.model, stored.model);
    assert_eq!(call.request.thinking_level, stored.thinking_level);
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
    let cleared = runtime
        .update_session_options(&session.id, Some(" \t\n".into()), Some("  ".into()))
        .unwrap();
    assert_eq!((cleared.model, cleared.thinking_level), (None, None));
}

#[test]
fn persists_and_broadcasts_resolved_options_without_overwriting_explicit_choices() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("test.db");
    let runtime = TetherRuntime::new(SqliteStore::open(&database).unwrap()).unwrap();
    let (started, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, false)));
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let events = runtime.subscribe();

    for model in [None, Some("selected-model".to_owned())] {
        let session = runtime
            .create_session(
                &workspace.id,
                "mock",
                SessionOrigin::Local,
                "测试会话",
                model.clone(),
                None,
            )
            .unwrap();
        runtime.send_prompt(&session.id, "本地", "开始").unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(call.request.model, model);
        assert_eq!(call.request.thinking_level, None);
        let expected_model = model.as_deref().unwrap_or("resolved-model");
        next_event(&events, |event| {
            matches!(event, RuntimeEvent::SessionUpserted(updated)
                if updated.id == session.id && updated.status == SessionStatus::Running
                    && updated.model.as_deref() == Some(expected_model)
                    && updated.thinking_level.as_deref() == Some("xhigh"))
        });
        let stored = SqliteStore::open(&database)
            .unwrap()
            .get_session(&session.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.model.as_deref(), Some(expected_model));
        assert_eq!(stored.thinking_level.as_deref(), Some("xhigh"));
        call.finish.send(Finish::Success).unwrap();
        wait_status(&events, &session.id, SessionStatus::Completed);
    }
}

#[test]
fn rejects_updates_while_active_or_marked_running() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let mut session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    runtime.send_prompt(&session.id, "你", "继续").unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    assert!(matches!(
        runtime.update_session_options(&session.id, Some("other-model".into()), None),
        Err(RuntimeError::SessionBusy(id)) if id == session.id
    ));
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);

    session.status = SessionStatus::Running;
    let state = runtime.inner.state.lock().unwrap();
    assert!(state.active.is_empty());
    state.store.update_session(&session).unwrap();
    drop(state);
    assert!(matches!(
        runtime.update_session_options(&session.id, None, None),
        Err(RuntimeError::SessionBusy(id)) if id == session.id
    ));
}

#[test]
fn image_only_prompt_is_persisted_and_validated_before_starting_the_runner() {
    let (runtime, _) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let mut image = ImageAttachment {
        path: directory.path().join("截图.png"),
        mime_type: "image/png".into(),
        name: Some("截图.png".into()),
    };
    assert!(matches!(
        runtime.send_prompt_with_images(&session.id, "你", "", vec![image.clone()]),
        Err(RuntimeError::ImagesNotSupported(id)) if id == "mock"
    ));
    let (started, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, true)));
    for path in [&image.path, directory.path()] {
        assert!(matches!(
            runtime.send_prompt_with_images(
                &session.id, "你", "", vec![ImageAttachment { path: path.to_owned(), ..image.clone() }]
            ),
            Err(RuntimeError::InvalidAttachment(invalid)) if invalid == path
        ));
    }
    assert!(runtime.session_timeline(&session.id).unwrap().1.is_empty());

    fs::write(&image.path, b"\x89PNG\r\n\x1a\n").unwrap();
    image.path = std::path::absolute(&image.path).unwrap();
    let events = runtime.subscribe();
    let request_id = runtime
        .send_prompt_with_images(&session.id, "你", "", vec![image.clone()])
        .unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(call.request.request_id, request_id);
    assert!(call.request.prompt.is_empty());
    assert_eq!(call.request.images, [image.clone()]);
    let (_, history) = runtime.session_timeline(&session.id).unwrap();
    assert!(
        matches!(&history[0].kind, SessionEventKind::Prompt { text, images, .. }
        if text.is_empty() && images == &[image])
    );
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
}

fn next_event(
    events: &mpsc::Receiver<RuntimeEvent>,
    matches: impl Fn(&RuntimeEvent) -> bool,
) -> RuntimeEvent {
    let deadline = Instant::now() + WAIT;
    loop {
        let event = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("未收到预期的运行时事件");
        if matches(&event) {
            return event;
        }
    }
}

fn wait_status(events: &mpsc::Receiver<RuntimeEvent>, id: &str, status: SessionStatus) {
    next_event(events, |event| {
        matches!(event,
            RuntimeEvent::SessionUpserted(session) if session.id == id && session.status == status
        )
    });
}

fn create_session(runtime: &TetherRuntime, workspace_id: &str, origin: SessionOrigin) -> Session {
    runtime
        .create_session(
            workspace_id,
            "mock",
            origin,
            "测试会话",
            Some("test-model".into()),
            Some("high".into()),
        )
        .unwrap()
}

#[test]
fn parallel_sessions_stream_to_every_subscriber_and_resume_with_native_id() {
    let (runtime, calls) = runtime();
    let left = runtime.subscribe();
    let right = runtime.subscribe();
    let directory = tempfile::tempdir().unwrap();
    let project = directory.path().join("repo with quote's");
    fs::create_dir(&project).unwrap();
    let workspace = runtime
        .add_workspace(&project, AccessMode::ReadOnly)
        .unwrap();
    assert_eq!(runtime.detect_runners()[0].detected_models, ["test-model"]);
    next_event(
        &left,
        |event| matches!(event, RuntimeEvent::RunnerListUpdated(info) if info[0].id == "mock"),
    );
    let first = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let second = create_session(
        &runtime,
        &workspace.id,
        SessionOrigin::Brain {
            brain_id: "brain".into(),
        },
    );
    assert!(second.has_brain_prompt);
    assert!(runtime.terminal_handoff_command(&first.id).is_none());
    let first_request = runtime
        .send_prompt(&first.id, "本地", "读取 README")
        .unwrap();
    let first_call = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(first_call.request.request_id, first_request);
    assert_eq!(first_call.request.workspace_path, workspace.path);
    assert_eq!(first_call.request.access_mode, AccessMode::ReadOnly);
    assert_eq!(first_call.request.model.as_deref(), Some("test-model"));
    assert_eq!(first_call.request.thinking_level.as_deref(), Some("high"));
    assert!(first_call.request.external_session_id.is_none());
    assert!(matches!(
        runtime.send_prompt(&first.id, "本地", "重复请求"),
        Err(RuntimeError::SessionBusy(id)) if id == first.id
    ));

    let second_request = runtime
        .send_prompt(&second.id, "brain", "查看测试")
        .unwrap();
    let second_call = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(second_call.request.request_id, second_request);
    assert_eq!(
        runtime.get_session(&second.id).unwrap().unwrap().status,
        SessionStatus::Running
    );
    let stored = runtime.list_session_events(&first.id).unwrap();
    assert_eq!(stored.len(), 3);
    assert!(matches!(&stored[0].kind,
        SessionEventKind::Prompt { sender, text, .. } if sender == "本地" && text == "读取 README"
    ));
    for subscriber in [&left, &right] {
        next_event(subscriber, |event| {
            matches!(event,
                RuntimeEvent::SessionEventAppended(event) if event.id == stored[0].id
            )
        });
        wait_status(subscriber, &first.id, SessionStatus::Running);
        next_event(subscriber, |event| {
            matches!(event,
                RuntimeEvent::SessionEventAppended(event) if event.id == stored[2].id
            )
        });
    }
    let active = runtime.get_session(&first.id).unwrap().unwrap();
    let native_id = format!("native-{}", first.id);
    assert_eq!(
        active.external_session_id.as_deref(),
        Some(native_id.as_str())
    );
    assert_eq!(
        runtime.terminal_handoff_command(&first.id).unwrap(),
        format!(
            "cd {} && mock resume '{native_id}'",
            shell_quote(workspace.path.to_str().unwrap())
        )
    );

    first_call.finish.send(Finish::Success).unwrap();
    wait_status(&left, &first.id, SessionStatus::Completed);
    assert_eq!(
        runtime.get_session(&second.id).unwrap().unwrap().status,
        SessionStatus::Running
    );
    second_call.finish.send(Finish::Success).unwrap();
    wait_status(&left, &second.id, SessionStatus::Completed);
    wait_status(&right, &first.id, SessionStatus::Completed);
    runtime
        .set_workspace_access_mode(&workspace.id, AccessMode::AutoExecute)
        .unwrap();

    let follow_up = runtime
        .send_prompt(&first.id, "本地", "再核对一次")
        .unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    assert_ne!(follow_up, first_request);
    assert_eq!(
        call.request.external_session_id.as_deref(),
        Some(native_id.as_str())
    );
    assert_eq!(call.request.access_mode, AccessMode::AutoExecute);
    call.finish.send(Finish::Success).unwrap();
    wait_status(&left, &first.id, SessionStatus::Completed);
    let stored = runtime.list_session_events(&first.id).unwrap();
    assert_eq!(stored.len(), 8);
    assert!(
        matches!(&stored[7].kind, SessionEventKind::Completed { changed_files, .. } if changed_files == &["README.md"])
    );
    assert_eq!(stored[7].request_id.as_deref(), Some(follow_up.as_str()));
}

#[test]
fn cancels_by_request_and_session_and_releases_busy_workspace() {
    let (runtime, calls) = runtime();
    let events = runtime.subscribe();
    let directory = tempfile::tempdir().unwrap();
    let work = runtime
        .add_workspace(directory.path(), AccessMode::AutoExecute)
        .unwrap();
    let first = create_session(&runtime, &work.id, SessionOrigin::Local);
    let second = create_session(&runtime, &work.id, SessionOrigin::Local);

    let request_id = runtime.send_prompt(&first.id, "本地", "第一轮").unwrap();
    let _first_call = calls.recv_timeout(WAIT).unwrap();
    runtime
        .send_prompt(&second.id, "本地", "第二个会话")
        .unwrap();
    let _second_call = calls.recv_timeout(WAIT).unwrap();
    assert!(matches!(
        runtime.remove_workspace(&work.id),
        Err(RuntimeError::WorkspaceBusy(_))
    ));
    assert!(matches!(
        runtime.set_workspace_access_mode(&work.id, AccessMode::ReadOnly),
        Err(RuntimeError::WorkspaceBusy(_))
    ));
    assert!(runtime.cancel_request(&request_id));
    wait_status(&events, &first.id, SessionStatus::Cancelled);
    assert!(!runtime.cancel_request(&request_id));
    assert_eq!(
        runtime.get_session(&second.id).unwrap().unwrap().status,
        SessionStatus::Running
    );
    assert!(runtime.cancel_session(&second.id));
    wait_status(&events, &second.id, SessionStatus::Cancelled);
    assert!(!runtime.cancel_session(&second.id));
    assert!(matches!(
        runtime
            .list_session_events(&first.id)
            .unwrap()
            .last()
            .unwrap()
            .kind,
        SessionEventKind::Cancelled
    ));
    runtime
        .set_workspace_access_mode(&work.id, AccessMode::ReadOnly)
        .unwrap();
    runtime.remove_workspace(&work.id).unwrap();
    assert!(runtime.list_workspaces().unwrap().is_empty());
    assert!(runtime.list_sessions().unwrap().is_empty());
}

#[test]
fn failed_and_panicking_runners_release_the_session_for_retry() {
    let (runtime, calls) = runtime();
    let events = runtime.subscribe();
    let directory = tempfile::tempdir().unwrap();
    let work = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &work.id, SessionOrigin::Local);
    for (finish, message) in [
        (Finish::Fail, "测试失败"),
        (Finish::Panic, "Runner 异常退出"),
    ] {
        let request = runtime
            .send_prompt(&session.id, "本地", "尝试执行")
            .unwrap();
        calls
            .recv_timeout(WAIT)
            .unwrap()
            .finish
            .send(finish)
            .unwrap();
        wait_status(&events, &session.id, SessionStatus::Failed);
        let timeline = runtime.list_session_events(&session.id).unwrap();
        let last = timeline.last().unwrap();
        assert_eq!(last.request_id.as_deref(), Some(request.as_str()));
        assert!(
            matches!(&last.kind, SessionEventKind::Failed { message: error } if error.contains(message))
        );
    }
    runtime.send_prompt(&session.id, "本地", "重试").unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    assert!(call.request.external_session_id.is_some());
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
}

#[test]
fn validates_workspace_paths_and_requires_registered_runners() {
    let (runtime, _) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let file = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
    assert!(matches!(
        runtime.add_workspace(file.path(), AccessMode::ReadOnly),
        Err(RuntimeError::NotDirectory(_))
    ));
    assert!(matches!(
        runtime.add_workspace(directory.path().join("missing"), AccessMode::ReadOnly),
        Err(RuntimeError::WorkspacePath { .. })
    ));
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    assert!(matches!(
        runtime.add_workspace(directory.path().join("."), AccessMode::ReadOnly),
        Err(RuntimeError::WorkspaceAlreadyAdded(_))
    ));
    assert!(matches!(
        runtime.create_session(
            &workspace.id,
            "unknown",
            SessionOrigin::Local,
            "测试",
            None,
            None
        ),
        Err(RuntimeError::RunnerNotRegistered(_))
    ));
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    drop(file);
    drop(directory);
    assert!(matches!(
        runtime.send_prompt(&session.id, "本地", "开始"),
        Err(RuntimeError::WorkspacePath { .. })
    ));
    assert!(runtime.list_session_events(&session.id).unwrap().is_empty());
}
