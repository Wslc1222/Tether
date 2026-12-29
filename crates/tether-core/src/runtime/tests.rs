use super::*;
use crate::{
    ApprovalOption, CancellationToken, RunnerApprovalRequest, RunnerQuestionRequest, UserQuestion,
    UserQuestionAnswer,
};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(5);

enum Finish {
    Success,
    Fail,
    Panic,
    Usage(Box<SessionUsage>),
    AcceptSteer,
    RejectSteer,
    WaitForRelease(mpsc::Sender<()>, mpsc::Receiver<()>),
    Ask(mpsc::Sender<mpsc::Receiver<UserQuestionResponse>>),
    ResolveQuestion(String, mpsc::Sender<()>),
    Approve(String, mpsc::Sender<mpsc::Receiver<ApprovalDecision>>),
}

struct Call {
    request: RunnerRequest,
    finish: mpsc::Sender<Finish>,
}

struct MockRunner(mpsc::Sender<Call>, bool, bool);

impl AgentRunner for MockRunner {
    fn id(&self) -> &'static str {
        "mock"
    }

    fn supports_images(&self) -> bool {
        self.1
    }

    fn supports_steer(&self) -> bool {
        self.2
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
            supports_steer: self.supports_steer(),
            brand: None,
            ..RunnerInfo::default()
        }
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
        emit(RunnerEvent::ExternalSessionId(format!(
            "native-{}",
            request.session_id
        )))?;
        emit(RunnerEvent::ResolvedOptions {
            model: Some("resolved-model".into()),
            thinking_level: Some("xhigh".into()),
            service_tier: None,
        })?;
        emit(RunnerEvent::TurnDispatched)?;
        if request.prompt == "计划测试" {
            for entries in [
                vec![crate::PlanEntry {
                    content: "编译".into(),
                    status: crate::PlanStatus::Pending,
                    priority: None,
                }],
                vec![],
                vec![],
            ] {
                emit(RunnerEvent::Progress(SessionEventKind::Plan { entries }))?;
            }
        }
        emit(RunnerEvent::Progress(SessionEventKind::ThoughtDelta {
            text: "检查工作区".into(),
        }))?;
        emit(RunnerEvent::Progress(SessionEventKind::AssistantDelta {
            text: "已读取".into(),
        }))?;
        emit(RunnerEvent::Progress(SessionEventKind::ToolCall {
            tool_name: "读取".into(),
            summary: "README.md".into(),
            ok: Some(true),
            call_id: None,
            kind: None,
            status: None,
            locations: vec![],
            content: vec![],
        }))?;
        let (finish, ready) = mpsc::channel();
        self.0.send(Call { request, finish }).unwrap();
        while !control.cancellation().is_cancelled() {
            match ready.recv_timeout(Duration::from_millis(10)) {
                Ok(Finish::Success) => {
                    return Ok(RunnerOutcome::Completed {
                        summary: "完成".into(),
                        changed_files: vec!["README.md".into()],
                    })
                }
                Ok(Finish::Fail) => return Err(RunnerError::Runtime("测试失败".into())),
                Ok(Finish::Panic) => panic!("测试 Runner 异常退出"),
                Ok(Finish::Usage(usage)) => emit(RunnerEvent::UsageUpdated(usage))?,
                Ok(Finish::AcceptSteer) => {
                    emit(RunnerEvent::SteerAccepted(control.try_pop_steer().unwrap()))?;
                }
                Ok(Finish::RejectSteer) => {
                    emit(RunnerEvent::SteerRejected(control.try_pop_steer().unwrap()))?;
                }
                Ok(Finish::WaitForRelease(waiting, release)) => {
                    waiting.send(()).unwrap();
                    release.recv_timeout(WAIT).unwrap();
                }
                Ok(Finish::Ask(registered)) => {
                    let question_id = Uuid::new_v4().to_string();
                    let answers = control.register_question(&question_id);
                    emit(RunnerEvent::QuestionRequested(RunnerQuestionRequest {
                        question_id,
                        message: Some("确认参数".into()),
                        questions: vec![UserQuestion {
                            id: "note".into(),
                            header: None,
                            prompt: "补充说明".into(),
                            options: Vec::new(),
                            multi_select: false,
                            allow_custom: true,
                            secret: false,
                        }],
                    }))?;
                    registered.send(answers).unwrap();
                }
                Ok(Finish::ResolveQuestion(question_id, resolved)) => {
                    control.clear_question(&question_id);
                    emit(RunnerEvent::QuestionResolved { question_id })?;
                    resolved.send(()).unwrap();
                }
                Ok(Finish::Approve(approval_id, registered)) => {
                    let decisions = control.register_approval(&approval_id);
                    emit(RunnerEvent::ApprovalRequested(RunnerApprovalRequest {
                        approval_id,
                        title: "需要写入".into(),
                        detail: Some("README.md".into()),
                        options: vec![ApprovalOption {
                            id: "allow".into(),
                            label: "允许一次".into(),
                            allow: true,
                        }],
                    }))?;
                    registered.send(decisions).unwrap();
                }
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
    runtime.register_runner(Arc::new(MockRunner(started, false, false)));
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
fn bot_prompt_marks_a_local_session_in_the_first_running_update() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    assert!(!session.has_bot_prompt);
    let events = runtime.subscribe();

    runtime.send_prompt(&session.id, "bot-x", "继续").unwrap();
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::SessionEventAppended(event)
            if event.session_id == session.id
                && matches!(&event.kind, SessionEventKind::Prompt { sender, .. } if sender == "bot-x")
    ));
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::SessionUpserted(updated)
            if updated.id == session.id && updated.has_bot_prompt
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
    runtime.register_runner(Arc::new(MockRunner(started, false, false)));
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
    runtime.register_runner(Arc::new(MockRunner(started, false, false)));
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
fn per_turn_thinking_level_does_not_change_session_defaults_or_backfill_override() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("test.db");
    let runtime = TetherRuntime::new(SqliteStore::open(&database).unwrap()).unwrap();
    let (started, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, false, false)));
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let events = runtime.subscribe();

    for default_level in [Some("medium".to_owned()), None] {
        let session = runtime
            .create_session(
                &workspace.id,
                "mock",
                SessionOrigin::Local,
                "单轮档位",
                None,
                default_level.clone(),
            )
            .unwrap();
        runtime
            .send_prompt_with_options(
                &session.id,
                "你",
                "深度检查",
                vec![],
                Some(" xhigh \n".into()),
                None,
            )
            .unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(call.request.thinking_level.as_deref(), Some("xhigh"));
        call.finish.send(Finish::Success).unwrap();
        wait_status(&events, &session.id, SessionStatus::Completed);

        let stored = SqliteStore::open(&database)
            .unwrap()
            .get_session(&session.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.model.as_deref(), Some("resolved-model"));
        assert_eq!(stored.thinking_level, default_level);

        runtime
            .send_prompt_with_options(
                &session.id,
                "你",
                "继续检查",
                vec![],
                Some(" \t".into()),
                None,
            )
            .unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(call.request.thinking_level, default_level);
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
        runtime.remove_workspace(&workspace.id),
        Err(RuntimeError::WorkspaceBusy(id)) if id == workspace.id
    ));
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
    runtime.register_runner(Arc::new(MockRunner(started, true, false)));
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

fn ask_question(
    call: &Call,
    events: &mpsc::Receiver<RuntimeEvent>,
) -> (PendingUserQuestion, mpsc::Receiver<UserQuestionResponse>) {
    let (registered, answers) = mpsc::channel();
    call.finish.send(Finish::Ask(registered)).unwrap();
    let RuntimeEvent::QuestionUpdated {
        session_id,
        question: Some(question),
    } = next_event(events, |event| {
        matches!(event, RuntimeEvent::QuestionUpdated { .. })
    })
    else {
        panic!("未广播挂起问答");
    };
    assert_eq!(session_id, call.request.session_id);
    assert_eq!(question.session_id, session_id);
    assert_eq!(question.request_id, call.request.request_id);
    (question, answers.recv_timeout(WAIT).unwrap())
}

#[test]
fn queries_pending_questions_and_delivers_one_matching_answer() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let reply = UserQuestionResponse::Dismissed;
    assert!(matches!(
        runtime.answer_question("missing", "question", reply.clone()),
        Err(RuntimeError::SessionNotFound(id)) if id == "missing"
    ));
    assert!(matches!(
        runtime.answer_question(&session.id, "question", reply.clone()),
        Err(RuntimeError::SessionNotRunning(id)) if id == session.id
    ));
    let events = runtime.subscribe();
    runtime.send_prompt(&session.id, "你", "继续").unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    let (question, answers) = ask_question(&call, &events);
    let requested_at = runtime
        .get_session(&session.id)
        .unwrap()
        .unwrap()
        .last_attention_at_ms;
    assert!(requested_at.is_some());
    assert_eq!(question.message.as_deref(), Some("确认参数"));
    assert_eq!(question.questions[0].prompt, "补充说明");
    assert_eq!(
        runtime.pending_question(&session.id),
        Some(question.clone())
    );
    assert_eq!(
        runtime.pending_questions(),
        HashMap::from([(session.id.clone(), question.clone())])
    );
    assert!(matches!(
        runtime.answer_question(&session.id, "wrong", reply.clone()),
        Err(RuntimeError::QuestionNotPending { session_id, question_id })
            if session_id == session.id && question_id == "wrong"
    ));
    assert_eq!(
        runtime.pending_question(&session.id),
        Some(question.clone())
    );

    let response = UserQuestionResponse::Submitted(vec![UserQuestionAnswer {
        id: "note".into(),
        selected: Vec::new(),
        custom_text: Some("继续执行".into()),
    }]);
    runtime
        .answer_question(&session.id, &question.question_id, response.clone())
        .unwrap();
    assert_eq!(answers.recv_timeout(WAIT).unwrap(), response);
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::QuestionUpdated { session_id, question: None } if session_id == session.id
    ));
    assert!(runtime.pending_questions().is_empty());
    assert_eq!(
        runtime
            .get_session(&session.id)
            .unwrap()
            .unwrap()
            .last_attention_at_ms,
        requested_at
    );
    assert!(matches!(
        runtime.answer_question(&session.id, &question.question_id, reply),
        Err(RuntimeError::QuestionNotPending { session_id, question_id })
            if session_id == session.id && question_id == question.question_id
    ));

    let (next_question, next_answers) = ask_question(&call, &events);
    let (resolved, observed) = mpsc::channel();
    call.finish
        .send(Finish::ResolveQuestion(
            question.question_id,
            resolved.clone(),
        ))
        .unwrap();
    observed.recv_timeout(WAIT).unwrap();
    assert_eq!(
        runtime.pending_question(&session.id),
        Some(next_question.clone())
    );
    assert!(matches!(events.try_recv(), Err(mpsc::TryRecvError::Empty)));
    call.finish
        .send(Finish::ResolveQuestion(next_question.question_id, resolved))
        .unwrap();
    observed.recv_timeout(WAIT).unwrap();
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::QuestionUpdated { session_id, question: None } if session_id == session.id
    ));
    assert!(runtime.pending_questions().is_empty());
    assert!(matches!(
        next_answers.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
}

#[test]
fn clears_unanswered_questions_on_completion_failure_panic_and_cancellation() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    for (finish, status) in [
        (Some(Finish::Success), SessionStatus::Completed),
        (Some(Finish::Fail), SessionStatus::Failed),
        (Some(Finish::Panic), SessionStatus::Failed),
        (None, SessionStatus::Cancelled),
    ] {
        runtime.send_prompt(&session.id, "你", "继续").unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        let (_, answers) = ask_question(&call, &events);
        if let Some(finish) = finish {
            call.finish.send(finish).unwrap();
        } else {
            assert!(runtime.cancel_request(&call.request.request_id));
        }
        assert!(matches!(
            events.recv_timeout(WAIT).unwrap(),
            RuntimeEvent::QuestionUpdated { session_id, question: None } if session_id == session.id
        ));
        wait_status(&events, &session.id, status);
        assert!(runtime.pending_question(&session.id).is_none());
        assert!(runtime.pending_questions().is_empty());
        assert!(matches!(
            answers.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }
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
fn queued_follow_ups_run_in_order_and_can_be_removed() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    let submit = |text, level: Option<&str>| {
        runtime
            .submit_follow_up_with_options(
                &session.id,
                "你",
                text,
                vec![],
                FollowUpMode::Queue,
                level.map(str::to_owned),
                None,
            )
            .unwrap()
    };

    let FollowUpOutcome::Started { request_id } = submit("第一轮", None) else {
        panic!("会话应立即启动")
    };
    let first = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(first.request.request_id, request_id);
    assert!(matches!(
        runtime.send_prompt(&session.id, "你", "旧接口"),
        Err(RuntimeError::SessionBusy(_))
    ));
    let FollowUpOutcome::Queued { queued_id } = submit("将被移除", None) else {
        panic!("应入队")
    };
    submit("第二轮", Some("low"));
    submit("第三轮", Some(" xhigh "));
    assert!(runtime.remove_queued_prompt(&session.id, &queued_id));
    assert!(!runtime.remove_queued_prompt(&session.id, &queued_id));
    next_event(&events, |event| {
        matches!(event, RuntimeEvent::QueueUpdated { session_id, queued }
        if session_id == &session.id && queued.len() == 2 && queued[0].text == "第二轮"
            && queued[0].thinking_level.as_deref() == Some("low")
            && queued[1].thinking_level.as_deref() == Some("xhigh"))
    });
    assert!(calls.try_recv().is_err());

    first.finish.send(Finish::Success).unwrap();
    for (prompt, level) in [("第二轮", "low"), ("第三轮", "xhigh")] {
        let call = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(call.request.prompt, prompt);
        assert_eq!(call.request.thinking_level.as_deref(), Some(level));
        assert_eq!(
            call.request.external_session_id.as_deref(),
            Some(format!("native-{}", session.id).as_str())
        );
        call.finish.send(Finish::Success).unwrap();
    }
    next_event(
        &events,
        |event| matches!(event, RuntimeEvent::QueueUpdated { queued, .. } if queued.is_empty()),
    );
    wait_status(&events, &session.id, SessionStatus::Completed);
    assert!(runtime.list_queued_prompts(&session.id).is_empty());
    assert_eq!(
        runtime
            .list_session_events(&session.id)
            .unwrap()
            .iter()
            .filter(|event| {
                matches!(&event.kind, SessionEventKind::Prompt { text, .. } if text == "将被移除")
            })
            .count(),
        0
    );
}

#[test]
fn steer_with_an_explicit_thinking_level_waits_for_a_new_turn() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, false, true)));
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    let first_id = runtime.send_prompt(&session.id, "你", "开始").unwrap();
    let first = calls.recv_timeout(WAIT).unwrap();

    let outcome = runtime
        .submit_follow_up_with_options(
            &session.id,
            "你",
            "换一档继续",
            vec![],
            FollowUpMode::Steer,
            Some("low".into()),
            None,
        )
        .unwrap();
    let FollowUpOutcome::Queued { queued_id } = outcome else {
        panic!("指定档位的插话应排队");
    };
    assert_ne!(queued_id, first_id);
    first.finish.send(Finish::Success).unwrap();
    let next = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(next.request.request_id, queued_id);
    assert_eq!(next.request.thinking_level.as_deref(), Some("low"));
    next.finish.send(Finish::Success).unwrap();
    next_event(&events, |event| {
        matches!(event, RuntimeEvent::SessionEventAppended(event)
            if event.request_id.as_deref() == Some(queued_id.as_str())
                && matches!(event.kind, SessionEventKind::Completed { .. }))
    });
}

#[test]
fn user_stop_and_failure_leave_unsent_prompts_for_manual_resume() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    for status in [SessionStatus::Cancelled, SessionStatus::Failed] {
        let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
        let events = runtime.subscribe();
        runtime.send_prompt(&session.id, "你", "执行").unwrap();
        let first = calls.recv_timeout(WAIT).unwrap();
        for text in ["继续执行", "仍待发送"] {
            runtime
                .submit_follow_up(&session.id, "你", text, vec![], FollowUpMode::Queue)
                .unwrap();
        }
        if status == SessionStatus::Cancelled {
            assert!(runtime.cancel_session(&session.id));
        } else {
            first.finish.send(Finish::Fail).unwrap();
        }
        wait_status(&events, &session.id, status);
        assert_eq!(runtime.list_queued_prompts(&session.id).len(), 2);
        assert!(calls.try_recv().is_err());

        let resumed = runtime.resume_queued_prompt(&session.id).unwrap().unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(call.request.request_id, resumed);
        assert_eq!(call.request.prompt, "继续执行");
        assert!(runtime.cancel_request(&resumed));
        wait_status(&events, &session.id, SessionStatus::Cancelled);
        assert_eq!(runtime.list_queued_prompts(&session.id)[0].text, "仍待发送");
        runtime.delete_session(&session.id).unwrap();
        assert!(runtime.list_queued_prompts(&session.id).is_empty());
    }
}

#[test]
fn native_steers_share_the_current_request_and_unaccepted_steers_resume_in_order() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let (started, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, false, true)));
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    let request_id = runtime.send_prompt(&session.id, "你", "开始").unwrap();
    let first = calls.recv_timeout(WAIT).unwrap();
    let updated_at_ms = runtime
        .get_session(&session.id)
        .unwrap()
        .unwrap()
        .updated_at_ms;
    let steer = |prompt| {
        assert_eq!(
            runtime
                .submit_follow_up(&session.id, "你", prompt, vec![], FollowUpMode::Steer)
                .unwrap(),
            FollowUpOutcome::Steered {
                request_id: request_id.clone()
            }
        );
    };
    steer("已纠正");
    first.finish.send(Finish::AcceptSteer).unwrap();
    next_event(&events, |event| {
        matches!(event, RuntimeEvent::SessionEventAppended(event)
        if event.request_id.as_deref() == Some(&request_id)
            && matches!(&event.kind, SessionEventKind::Prompt { text, .. } if text == "已纠正"))
    });
    let current = runtime.get_session(&session.id).unwrap().unwrap();
    assert_eq!(current.updated_at_ms, updated_at_ms);
    assert_eq!(current.status, SessionStatus::Running);
    assert!(runtime.list_queued_prompts(&session.id).is_empty());

    runtime
        .submit_follow_up(&session.id, "你", "普通排队", vec![], FollowUpMode::Queue)
        .unwrap();
    steer("已拒绝");
    steer("未消费");
    first.finish.send(Finish::RejectSteer).unwrap();
    next_event(&events, |event| {
        matches!(event, RuntimeEvent::QueueUpdated { queued, .. }
        if queued.len() == 2 && queued[0].text == "已拒绝")
    });
    first.finish.send(Finish::Success).unwrap();
    for prompt in ["已拒绝", "未消费", "普通排队"] {
        let call = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(call.request.prompt, prompt);
        assert_ne!(call.request.request_id, request_id);
        call.finish.send(Finish::Success).unwrap();
    }
    next_event(
        &events,
        |event| matches!(event, RuntimeEvent::QueueUpdated { queued, .. } if queued.is_empty()),
    );
    wait_status(&events, &session.id, SessionStatus::Completed);
    let stored = runtime.list_session_events(&session.id).unwrap();
    let prompts: Vec<_> = stored
        .iter()
        .filter_map(|event| match &event.kind {
            SessionEventKind::Prompt { text, .. }
                if event.request_id.as_deref() == Some(&request_id) =>
            {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(prompts, ["开始", "已纠正"]);
}

#[test]
fn non_native_steer_interrupts_and_resumes_the_same_external_session() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    runtime
        .update_session(
            &session.id,
            SessionUpdate {
                service_tier: Some(Some("standard".into())),
                ..SessionUpdate::default()
            },
        )
        .unwrap();
    let events = runtime.subscribe();
    runtime.send_prompt(&session.id, "你", "开始").unwrap();
    let first = calls.recv_timeout(WAIT).unwrap();
    runtime
        .submit_follow_up_with_options(
            &session.id,
            "你",
            "使用单轮覆盖",
            vec![],
            FollowUpMode::Queue,
            Some("medium".into()),
            Some("fast".into()),
        )
        .unwrap();
    runtime
        .submit_follow_up(&session.id, "你", "原队列", vec![], FollowUpMode::Queue)
        .unwrap();
    first.finish.send(Finish::Success).unwrap();
    let overridden = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(overridden.request.thinking_level.as_deref(), Some("medium"));
    assert_eq!(overridden.request.service_tier.as_deref(), Some("fast"));
    assert_eq!(
        runtime
            .submit_follow_up(
                &session.id,
                "你",
                "打断并优先续聊",
                vec![],
                FollowUpMode::Steer
            )
            .unwrap(),
        FollowUpOutcome::Steered {
            request_id: overridden.request.request_id,
        },
    );
    wait_status(&events, &session.id, SessionStatus::Cancelled);
    let second = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(second.request.prompt, "打断并优先续聊");
    assert_eq!(second.request.thinking_level.as_deref(), Some("medium"));
    assert_eq!(second.request.service_tier.as_deref(), Some("fast"));
    assert_eq!(
        second.request.external_session_id,
        Some(format!("native-{}", first.request.session_id))
    );
    assert_eq!(runtime.list_queued_prompts(&session.id)[0].text, "原队列");
    second.finish.send(Finish::Success).unwrap();
    let third = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(third.request.prompt, "原队列");
    assert_eq!(third.request.thinking_level.as_deref(), Some("high"));
    assert_eq!(third.request.service_tier.as_deref(), Some("standard"));
    third.finish.send(Finish::Success).unwrap();
    next_event(&events, |event| {
        matches!(event, RuntimeEvent::SessionEventAppended(event)
            if event.request_id.as_deref() == Some(third.request.request_id.as_str())
                && matches!(event.kind, SessionEventKind::Completed { .. }))
    });
}

#[test]
fn steer_during_user_cancellation_queues_for_manual_resume() {
    let directory = tempfile::tempdir().unwrap();
    for supports_steer in [false, true] {
        let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
        let (started, calls) = mpsc::channel();
        runtime.register_runner(Arc::new(MockRunner(started, false, supports_steer)));
        let workspace = runtime
            .add_workspace(directory.path(), AccessMode::ReadOnly)
            .unwrap();
        let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
        let events = runtime.subscribe();
        let request_id = runtime.send_prompt(&session.id, "你", "开始").unwrap();
        let first = calls.recv_timeout(WAIT).unwrap();

        let (waiting, parked) = mpsc::channel();
        let (release, released) = mpsc::channel();
        first
            .finish
            .send(Finish::WaitForRelease(waiting, released))
            .unwrap();
        parked.recv_timeout(WAIT).unwrap();
        assert!(runtime.cancel_request(&request_id));
        let outcome = runtime
            .submit_follow_up(&session.id, "你", "继续", vec![], FollowUpMode::Steer)
            .unwrap();
        let queued_before_exit = runtime.list_queued_prompts(&session.id);
        release.send(()).unwrap();
        wait_status(&events, &session.id, SessionStatus::Cancelled);
        let FollowUpOutcome::Queued { queued_id } = outcome else {
            panic!(
                "手动取消后应将追问排队（supports_steer={supports_steer}），实际返回 {outcome:?}"
            );
        };
        assert_eq!(queued_before_exit.len(), 1);
        assert_eq!(queued_before_exit[0].id, queued_id);
        assert_eq!(runtime.list_queued_prompts(&session.id), queued_before_exit);
        assert!(calls.try_recv().is_err());

        assert_eq!(
            runtime.resume_queued_prompt(&session.id).unwrap(),
            Some(queued_id.clone())
        );
        let next = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(next.request.request_id, queued_id);
        assert_eq!(next.request.prompt, "继续");
        next.finish.send(Finish::Success).unwrap();
        wait_status(&events, &session.id, SessionStatus::Completed);
    }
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
        SessionOrigin::Bot {
            bot_id: "bot".into(),
        },
    );
    assert!(second.has_bot_prompt);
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

    let second_request = runtime.send_prompt(&second.id, "bot", "查看测试").unwrap();
    let second_call = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(second_call.request.request_id, second_request);
    assert_eq!(
        runtime.get_session(&second.id).unwrap().unwrap().status,
        SessionStatus::Running
    );
    let stored = runtime.list_session_events(&first.id).unwrap();
    assert_eq!(stored.len(), 4);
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
    assert_eq!(stored.len(), 10);
    assert!(
        matches!(&stored[9].kind, SessionEventKind::Completed { changed_files, .. } if changed_files == &["README.md"])
    );
    assert_eq!(stored[9].request_id.as_deref(), Some(follow_up.as_str()));
}

#[test]
fn parallel_sessions_only_reorder_when_a_request_ends() {
    for terminal in [
        SessionStatus::Completed,
        SessionStatus::Failed,
        SessionStatus::Cancelled,
    ] {
        let (runtime, calls) = runtime();
        let directory = tempfile::tempdir().unwrap();
        let workspace = runtime
            .add_workspace(directory.path(), AccessMode::ReadOnly)
            .unwrap();
        let create = |title, timestamp| {
            let mut session = runtime
                .create_session(
                    &workspace.id,
                    "mock",
                    SessionOrigin::Local,
                    title,
                    None,
                    None,
                )
                .unwrap();
            assert_eq!(session.updated_at_ms, session.created_at_ms);
            // 固定旧会话的排序时间，避免依赖两个请求之间的毫秒差。
            session.updated_at_ms = timestamp;
            runtime
                .inner
                .state
                .lock()
                .unwrap()
                .store
                .update_session(&session)
                .unwrap();
            session
        };
        let first = create("会话 A", 10);
        let second = create("会话 B", 20);
        let events = runtime.subscribe();
        let options = runtime
            .update_session_options(&second.id, Some("已选模型".into()), None)
            .unwrap();
        assert_eq!(options.updated_at_ms, 20);

        runtime.send_prompt(&second.id, "你", "开始 B").unwrap();
        let second_call = calls.recv_timeout(WAIT).unwrap();
        runtime.send_prompt(&first.id, "你", "继续 A").unwrap();
        let first_call = calls.recv_timeout(WAIT).unwrap();
        for event in events.try_iter() {
            if let RuntimeEvent::SessionUpserted(session) = event {
                let expected = if session.id == first.id { 10 } else { 20 };
                assert_eq!(session.updated_at_ms, expected);
            }
        }
        let sessions = runtime.list_sessions().unwrap();
        assert_eq!(
            sessions
                .iter()
                .map(|session| (session.id.as_str(), session.updated_at_ms, session.status))
                .collect::<Vec<_>>(),
            [
                (second.id.as_str(), 20, SessionStatus::Running),
                (first.id.as_str(), 10, SessionStatus::Running),
            ]
        );
        for session in &sessions {
            assert!(session.external_session_id.is_some());
            assert_eq!(session.thinking_level.as_deref(), Some("xhigh"));
            let timeline = runtime.list_session_events(&session.id).unwrap();
            assert!(matches!(
                timeline
                    .iter()
                    .map(|event| &event.kind)
                    .collect::<Vec<_>>()
                    .as_slice(),
                [
                    SessionEventKind::Prompt { .. },
                    SessionEventKind::ThoughtDelta { .. },
                    SessionEventKind::AssistantDelta { .. },
                    SessionEventKind::ToolCall { .. },
                ]
            ));
            assert!(timeline.iter().all(|event| event.timestamp_ms > 20));
        }

        match terminal {
            SessionStatus::Completed => first_call.finish.send(Finish::Success).unwrap(),
            SessionStatus::Failed => first_call.finish.send(Finish::Fail).unwrap(),
            SessionStatus::Cancelled => assert!(runtime.cancel_session(&first.id)),
            _ => unreachable!("测试仅覆盖终态"),
        }
        let RuntimeEvent::SessionEventAppended(event) = events.recv_timeout(WAIT).unwrap() else {
            panic!("应先广播终态事件");
        };
        let RuntimeEvent::SessionUpserted(updated) = events.recv_timeout(WAIT).unwrap() else {
            panic!("应广播已结束的会话快照");
        };
        assert_eq!(event.session_id, first.id);
        assert_eq!(updated.id, first.id);
        assert_eq!(updated.status, terminal);
        assert_eq!(updated.updated_at_ms, event.timestamp_ms);
        if terminal == SessionStatus::Cancelled {
            assert_eq!(updated.last_attention_at_ms, None);
        } else {
            assert_eq!(updated.last_attention_at_ms, Some(event.timestamp_ms));
        }
        let sessions = runtime.list_sessions().unwrap();
        assert_eq!(sessions[0].id, first.id);
        assert_eq!(sessions[0].updated_at_ms, event.timestamp_ms);
        assert_eq!(sessions[1].id, second.id);
        assert_eq!(sessions[1].updated_at_ms, 20);
        assert_eq!(sessions[1].status, SessionStatus::Running);

        second_call.finish.send(Finish::Success).unwrap();
        wait_status(&events, &second.id, SessionStatus::Completed);
    }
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

#[test]
fn validates_approval_decisions_and_surfaces_the_next_pending_request() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::AutoExecute)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    let request_id = runtime.send_prompt(&session.id, "你", "继续").unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(call.request.permission_mode, PermissionMode::CliDefault);
    assert_eq!(call.request.access_mode, AccessMode::AutoExecute);
    let (registered, answers) = mpsc::channel();
    call.finish
        .send(Finish::Approve("first".into(), registered.clone()))
        .unwrap();
    call.finish
        .send(Finish::Approve("second".into(), registered))
        .unwrap();
    let (first, second) = (
        answers.recv_timeout(WAIT).unwrap(),
        answers.recv_timeout(WAIT).unwrap(),
    );
    let RuntimeEvent::ApprovalUpdated {
        session_id,
        approval: Some(approval),
    } = next_event(&events, |event| {
        matches!(event, RuntimeEvent::ApprovalUpdated { .. })
    })
    else {
        panic!("未广播挂起审批");
    };
    assert_eq!(session_id, session.id);
    assert_eq!(approval.approval_id, "first");
    assert_eq!(approval.request_id, request_id);
    let first_requested_at = runtime
        .get_session(&session.id)
        .unwrap()
        .unwrap()
        .last_attention_at_ms;
    assert!(first_requested_at.is_some());
    assert_eq!(
        runtime.pending_approvals(),
        HashMap::from([(session.id.clone(), approval.clone())])
    );
    assert!(matches!(
        runtime.respond_approval(&session.id, "second", ApprovalDecision::Denied),
        Err(RuntimeError::ApprovalNotPending { .. })
    ));
    assert!(matches!(
        runtime.respond_approval(&session.id, "first", ApprovalDecision::Selected("bad".into())),
        Err(RuntimeError::InvalidApprovalOption(id)) if id == "bad"
    ));
    assert_eq!(runtime.pending_approval(&session.id), Some(approval));
    assert!(matches!(first.try_recv(), Err(mpsc::TryRecvError::Empty)));
    assert!(matches!(events.try_recv(), Err(mpsc::TryRecvError::Empty)));

    let response = ApprovalDecision::Selected("allow".into());
    runtime
        .respond_approval(&session.id, "first", response.clone())
        .unwrap();
    assert_eq!(first.recv_timeout(WAIT).unwrap(), response);
    let RuntimeEvent::SessionUpserted(promoted) = events.recv_timeout(WAIT).unwrap() else {
        panic!("应先广播更新后的会话排序时间");
    };
    assert!(promoted.last_attention_at_ms > first_requested_at);
    assert!(matches!(events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::ApprovalUpdated { approval: Some(approval), .. } if approval.approval_id == "second"
    ));
    assert!(runtime
        .respond_approval(&session.id, "first", ApprovalDecision::Denied)
        .is_err());
    runtime
        .respond_approval(&session.id, "second", ApprovalDecision::Denied)
        .unwrap();
    assert_eq!(second.recv_timeout(WAIT).unwrap(), ApprovalDecision::Denied);
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::ApprovalUpdated { approval: None, .. }
    ));
    assert!(runtime.pending_approvals().is_empty());
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
    runtime.set_permission_mode(PermissionMode::ReadOnly);
    assert_eq!(runtime.permission_mode(), PermissionMode::ReadOnly);
    runtime.send_prompt(&session.id, "你", "继续").unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(call.request.permission_mode, PermissionMode::ReadOnly);
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
}

#[test]
fn clears_all_pending_approvals_on_completion_failure_panic_and_cancellation() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    for (finish, status) in [
        (Some(Finish::Success), SessionStatus::Completed),
        (Some(Finish::Fail), SessionStatus::Failed),
        (Some(Finish::Panic), SessionStatus::Failed),
        (None, SessionStatus::Cancelled),
    ] {
        runtime.send_prompt(&session.id, "你", "继续").unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        let (registered, answers) = mpsc::channel();
        call.finish
            .send(Finish::Approve("first".into(), registered.clone()))
            .unwrap();
        call.finish
            .send(Finish::Approve("second".into(), registered))
            .unwrap();
        let (first, second) = (
            answers.recv_timeout(WAIT).unwrap(),
            answers.recv_timeout(WAIT).unwrap(),
        );
        next_event(&events, |event| {
            matches!(
                event,
                RuntimeEvent::ApprovalUpdated {
                    approval: Some(_),
                    ..
                }
            )
        });
        if let Some(finish) = finish {
            call.finish.send(finish).unwrap();
        } else {
            assert!(runtime.cancel_session(&session.id));
        }
        assert!(matches!(events.recv_timeout(WAIT).unwrap(),
            RuntimeEvent::ApprovalUpdated { session_id, approval: None } if session_id == session.id
        ));
        wait_status(&events, &session.id, status);
        assert!(runtime.pending_approval(&session.id).is_none());
        assert!(runtime.pending_approvals().is_empty());
        for answers in [first, second] {
            assert!(matches!(
                answers.try_recv(),
                Err(mpsc::TryRecvError::Disconnected)
            ));
        }
    }
}

#[test]
fn updates_a_workspace_default_runner_without_rewriting_its_legacy_access_mode() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tether.db");
    let runtime = TetherRuntime::new(SqliteStore::open(&path).unwrap()).unwrap();
    let (started, _calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, false, false)));
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::AutoExecute)
        .unwrap();
    let events = runtime.subscribe();
    assert!(matches!(
        runtime.update_workspace_default_runner(&workspace.id, Some("unknown")),
        Err(RuntimeError::RunnerNotRegistered(_))
    ));
    runtime
        .update_workspace_default_runner(&workspace.id, Some("mock"))
        .unwrap();
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        RuntimeEvent::WorkspaceChanged
    ));
    let stored = SqliteStore::open(&path)
        .unwrap()
        .get_workspace(&workspace.id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.default_runner.as_deref(), Some("mock"));
    assert_eq!(stored.access_mode, AccessMode::AutoExecute);
    runtime
        .update_workspace_default_runner(&workspace.id, None)
        .unwrap();
    assert!(runtime.list_workspaces().unwrap()[0]
        .default_runner
        .is_none());
}

#[test]
fn usage_is_readable_while_streaming_and_persists_with_terminal_event() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("tether.db");
    let runtime = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
    let (started, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, false, false)));
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "mock",
            SessionOrigin::Local,
            "用量测试",
            None,
            None,
        )
        .unwrap();
    let events = runtime.subscribe();
    runtime
        .send_prompt(&session.id, "本地", "检查用量")
        .unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    let usage = SessionUsage {
        context: Some(crate::ContextUsage {
            used_tokens: 75,
            window_tokens: None,
        }),
        updated_at_ms: 1234,
        ..SessionUsage::default()
    };
    call.finish
        .send(Finish::Usage(Box::new(usage.clone())))
        .unwrap();
    next_event(&events, |event| {
        matches!(event,
            RuntimeEvent::UsageUpdated { session_id, usage: update } if session_id == &session.id && update == &usage
        )
    });
    assert_eq!(runtime.session_usage(&session.id), Some(usage.clone()));
    assert!(SqliteStore::open(&db)
        .unwrap()
        .session_usages()
        .unwrap()
        .is_empty());
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
    let RuntimeEvent::UsageUpdated {
        usage: finished, ..
    } = next_event(&events, |event| {
        matches!(event, RuntimeEvent::UsageUpdated { session_id, usage }
            if session_id == &session.id && usage.last_turn_metrics.is_some())
    })
    else {
        unreachable!();
    };
    let metrics = finished.last_turn_metrics.as_ref().unwrap();
    assert_eq!(finished.context, usage.context);
    assert!(metrics.startup_ms.is_some());
    assert!(metrics.ttft_ms.is_some());
    assert!(metrics.first_text_ms.is_some());
    assert_eq!(metrics.tool_calls, Some(1));

    runtime
        .send_prompt(&session.id, "本地", "检查下一轮用量")
        .unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    let next_usage = SessionUsage {
        updated_at_ms: 5678,
        last_turn_metrics: Some(TurnMetrics::default()),
        ..usage.clone()
    };
    call.finish
        .send(Finish::Usage(Box::new(next_usage.clone())))
        .unwrap();
    let preserved = SessionUsage {
        last_turn_metrics: finished.last_turn_metrics.clone(),
        ..next_usage
    };
    next_event(&events, |event| {
        matches!(event, RuntimeEvent::UsageUpdated { session_id, usage }
            if session_id == &session.id && usage == &preserved)
    });
    assert!(runtime.cancel_request(&call.request.request_id));
    wait_status(&events, &session.id, SessionStatus::Cancelled);
    let RuntimeEvent::UsageUpdated {
        usage: cancelled, ..
    } = next_event(
        &events,
        |event| matches!(event, RuntimeEvent::UsageUpdated { session_id, .. } if session_id == &session.id),
    )
    else {
        unreachable!();
    };
    assert!(cancelled
        .last_turn_metrics
        .as_ref()
        .unwrap()
        .ttft_ms
        .is_some());
    let current = runtime.session_usage(&session.id).unwrap();
    assert_eq!(current, cancelled);

    let legacy = runtime
        .create_session(
            &workspace.id,
            "mock",
            SessionOrigin::Local,
            "旧用量",
            None,
            None,
        )
        .unwrap();
    let legacy_json = serde_json::json!({
        "model": null,
        "context": {"used_tokens": 75},
        "last_turn": null,
        "session_total": null,
        "updated_at_ms": 1234
    });
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE sessions SET usage_json = ?2 WHERE id = ?1",
            rusqlite::params![legacy.id, legacy_json.to_string()],
        )
        .unwrap();
    let reopened = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
    assert_eq!(reopened.session_usage(&session.id), Some(current));
    assert_eq!(reopened.session_usage(&legacy.id), Some(usage));
    reopened.delete_session(&session.id).unwrap();
    assert!(reopened.session_usage(&session.id).is_none());
}

#[test]
fn turn_metrics_use_dispatch_and_count_overlapping_pauses_once() {
    let mut active = ActiveRequest {
        request_id: String::new(),
        workspace_id: String::new(),
        control: Arc::default(),
        pending_question: None,
        approvals: VecDeque::new(),
        supports_steer: false,
        thinking_level: None,
        service_tier: None,
        has_thinking_override: false,
        has_service_tier_override: false,
        interrupt_for_steer: false,
        requeued_steers: 0,
        steers: VecDeque::new(),
        usage_updated: false,
        timing: TurnTiming::new(Instant::now(), None),
    };
    active.observe_progress(&SessionEventKind::Plan { entries: vec![] }, 10);
    assert_eq!(active.timing.first_output_at_ms, Some(10));
    assert_eq!(active.timing.first_text_at_ms, None);
    for (id, status, count) in [
        ("a", "pending", 1),
        ("a", "in_progress", 1),
        ("a", "in_progress", 1),
        ("b", "pending", 2),
        ("b", "failed", 1),
        ("a", "completed", 0),
        ("a", "completed", 0),
        ("a", "in_progress", 0),
        ("c", "completed", 0),
    ] {
        let event:SessionEventKind=serde_json::from_value(serde_json::json!({"type":"tool_call","call_id":id,"status":status,"tool_name":"sh","summary":"同名"})).unwrap();
        active.observe_progress(&event, 20);
        assert_eq!(active.timing.active_ids.len(), count);
    }
    assert_eq!(active.timing.tool_calls, 3);
    assert!(active.timing.pause_started_at_ms.is_none());
    active.timing = TurnTiming::new(Instant::now(), None);
    let tool = |tool_name: &str, ok| SessionEventKind::ToolCall {
        tool_name: tool_name.into(),
        summary: String::new(),
        ok,
        call_id: None,
        kind: None,
        status: None,
        locations: vec![],
        content: vec![],
    };
    let empty = SessionEventKind::AssistantDelta {
        text: String::new(),
    };
    let thought = SessionEventKind::ThoughtDelta {
        text: "思考".into(),
    };
    let text = SessionEventKind::AssistantDelta {
        text: "正文".into(),
    };
    let question = PendingUserQuestion {
        question_id: "question".into(),
        session_id: "session".into(),
        request_id: "request".into(),
        message: None,
        questions: vec![],
    };
    active.pending_question = Some(question.clone());
    active.update_pause(60);
    active.pending_question = None;
    active.update_pause(80);
    active.pending_question = Some(question);
    active.update_pause(90);
    assert_eq!(active.timing.finish(95).tool_and_wait_ms, Some(25));
    assert_eq!(active.timing.finish(95).duration_ms, Some(95));
    assert_eq!(active.timing.finish(95).startup_ms, None);

    active.timing.dispatch(100);
    active.observe_progress(&empty, 115);
    active.observe_progress(&thought, 140);
    active.observe_progress(&tool("shell", None), 150);
    active.pending_question = None;
    active.update_pause(160);
    active.observe_progress(&tool("shell", None), 170);
    active.approvals.push_back(PendingApproval {
        approval_id: "approval".into(),
        session_id: "session".into(),
        request_id: "request".into(),
        title: "审批".into(),
        detail: None,
        options: vec![],
    });
    active.update_pause(180);
    active.observe_progress(&tool("shell", Some(true)), 200);
    active.observe_progress(&tool("stat", Some(true)), 205);
    active.observe_progress(&text, 240);
    active.observe_progress(&tool("shell", Some(false)), 260);
    active.approvals.clear();
    active.update_pause(290);

    let mut usage = SessionUsage {
        last_turn: Some(TokenBreakdown {
            input_tokens: Some(100),
            output_tokens: Some(32),
            reasoning_tokens: Some(7),
            total_tokens: Some(139),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(active.timing.finish(338).output_tps, None);
    active.timing.observe_usage(&usage);
    assert_eq!(active.timing.finish(338).output_tps, None);
    active.observe_progress(&tool("read", None), 450);
    assert_eq!(
        active.timing.finish(500),
        TurnMetrics {
            startup_ms: Some(100),
            ttft_ms: Some(40),
            first_text_ms: Some(140),
            duration_ms: Some(400),
            generation_ms: Some(160),
            tool_and_wait_ms: Some(240),
            output_tps: Some(243.75),
            output_tokens: Some(39),
            reasoning_tokens: Some(7),
            tool_calls: Some(4),
        }
    );
    usage.last_turn.as_mut().unwrap().total_tokens = Some(132);
    active.timing.observe_usage(&usage);
    assert_eq!(active.timing.finish(500).output_tps, Some(200.0));
    usage.last_turn.as_mut().unwrap().output_tokens = None;
    active.timing.observe_usage(&usage);
    assert_eq!(active.timing.finish(500).output_tps, Some(43.75));
}

#[test]
fn turn_metrics_accumulate_codex_usage_across_tool_steps() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let session_id = &session.id;
    let events = runtime.subscribe();
    let tokens = |output, reasoning| TokenBreakdown {
        output_tokens: Some(output),
        reasoning_tokens: Some(reasoning),
        ..Default::default()
    };
    let baseline = tokens(900, 300);
    let first = tokens(100, 12);
    let last = tokens(20, 5);
    for with_baseline in [true, false] {
        {
            let mut state = runtime.inner.state.lock().unwrap();
            state.usages.remove(session_id);
            if with_baseline {
                state.usages.insert(
                    session_id.clone(),
                    SessionUsage {
                        session_total: Some(baseline.clone()),
                        ..Default::default()
                    },
                );
            }
        }
        runtime
            .send_prompt(session_id, "本地", "运行两步工具")
            .unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        // 固定逻辑时钟，模拟协议结束后执行器仍在回收进程。
        {
            let mut state = runtime.inner.state.lock().unwrap();
            let active = state.active.get_mut(session_id).unwrap();
            let ended_at = Instant::now() - Duration::from_secs(5);
            active.timing.started_at = ended_at - Duration::from_millis(2400);
            active.timing.dispatched_at_ms = Some(100);
            active.timing.first_output_at_ms = Some(200);
            active.timing.first_text_at_ms = Some(300);
            active.timing.tool_and_wait_ms = 200;
            active.timing.post_first_output_pause_ms = 200;
            active.control.turn_ended_at.set(ended_at).unwrap();
            active.control.mark_turn_ended();
        }
        for (last, total, context) in [
            (&first, tokens(1000, 312), 5100),
            (&last, tokens(1020, 317), 6020),
            (&last, tokens(1020, 317), 6020),
        ] {
            call.finish
                .send(Finish::Usage(Box::new(SessionUsage {
                    context: Some(crate::ContextUsage {
                        used_tokens: context,
                        window_tokens: None,
                    }),
                    last_turn: Some(last.clone()),
                    session_total: Some(total),
                    ..Default::default()
                })))
                .unwrap();
        }
        call.finish.send(Finish::Success).unwrap();
        wait_status(&events, session_id, SessionStatus::Completed);
        let usage = runtime.session_usage(session_id).unwrap();
        assert_eq!(usage.context.unwrap().used_tokens, 6020);
        assert_eq!(usage.last_turn, Some(last.clone()));
        let metrics = usage.last_turn_metrics.unwrap();
        assert_eq!(metrics.duration_ms, Some(2300));
        assert_eq!(metrics.generation_ms, Some(2000));
        assert_eq!(metrics.output_tokens, Some(120));
        assert_eq!(metrics.reasoning_tokens, Some(17));
        assert_eq!(metrics.output_tps, Some(60.0));
    }
}

#[test]
fn turn_metrics_exclude_tokens_from_terminal_continuation() {
    let tokens = |output_tokens, reasoning_tokens| TokenBreakdown {
        output_tokens: Some(output_tokens),
        reasoning_tokens: Some(reasoning_tokens),
        ..Default::default()
    };
    let baseline = tokens(100, 0);
    let mut timing = TurnTiming::new(Instant::now(), Some(&baseline));
    timing.first_output_at_ms = Some(100);
    timing.observe_usage(&SessionUsage {
        session_total: Some(baseline),
        last_turn: Some(tokens(100, 0)),
        ..Default::default()
    });
    assert_eq!(timing.finish(100).output_tokens, None);
    assert_eq!(timing.finish(100).reasoning_tokens, None);

    for (last, total) in [
        (tokens(100, 0), tokens(700, 100)),
        (tokens(20, 17), tokens(720, 117)),
        (tokens(20, 17), tokens(720, 117)),
    ] {
        timing.observe_usage(&SessionUsage {
            session_total: Some(total),
            last_turn: Some(last),
            ..Default::default()
        });
    }

    let metrics = timing.finish(2100);
    assert_eq!(metrics.output_tokens, Some(120));
    assert_eq!(metrics.reasoning_tokens, Some(17));
    assert_eq!(metrics.output_tps, Some(60.0));
}

#[test]
fn turn_token_totals_without_last_use_local_baseline() {
    let mut count = TurnTokenCount {
        baseline_total: Some(100),
        ..Default::default()
    };
    count.observe(Some(100), None);
    assert_eq!(count.accumulated, None);
    count.observe(Some(140), None);
    count.observe(Some(155), None);
    count.observe(Some(155), None);
    assert_eq!(count.accumulated, Some(55));
}

#[test]
fn update_session_and_create_with_external_id_work_for_general_callers() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (started, _calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, false, false)));
    let session = runtime
        .create_session_with_external_id(
            &workspace.id,
            "mock",
            SessionOrigin::Local,
            "初始标题",
            Some("native-ext-1".into()),
            Some("m1".into()),
            None,
        )
        .unwrap();
    assert_eq!(session.external_session_id.as_deref(), Some("native-ext-1"));
    assert!(!session.unread);
    let events = runtime.subscribe();
    runtime
        .update_session(
            &session.id,
            SessionUpdate {
                unread: Some(false),
                ..SessionUpdate::default()
            },
        )
        .unwrap();
    assert!(matches!(
        events.try_recv().unwrap(),
        RuntimeEvent::SessionUpserted(updated) if updated.id == session.id && !updated.unread
    ));
    assert!(matches!(
        events.try_recv().unwrap(),
        RuntimeEvent::SessionUnreadUpdated { session_id, unread: false }
            if session_id == session.id
    ));
    let updated = runtime
        .update_session(
            &session.id,
            SessionUpdate {
                title: Some("新标题".into()),
                model: Some(Some("m2".into())),
                thinking_level: Some(Some("high".into())),
                unread: Some(true),
                ..SessionUpdate::default()
            },
        )
        .unwrap();
    assert_eq!(updated.title, "新标题");
    assert_eq!(updated.model.as_deref(), Some("m2"));
    assert_eq!(updated.thinking_level.as_deref(), Some("high"));
    assert!(updated.unread);
    assert!(matches!(
        events.try_recv().unwrap(),
        RuntimeEvent::SessionUpserted(updated) if updated.id == session.id && updated.unread
    ));
    assert!(matches!(
        events.try_recv().unwrap(),
        RuntimeEvent::SessionUnreadUpdated { session_id, unread: true }
            if session_id == session.id
    ));
}

#[test]
fn delayed_unread_clear_cannot_affect_an_independent_queued_turn() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let set_unread = || {
        runtime
            .update_session(
                &session.id,
                SessionUpdate {
                    unread: Some(true),
                    ..SessionUpdate::default()
                },
            )
            .unwrap();
    };
    let request_a = runtime.send_prompt(&session.id, "你", "群聊轮次").unwrap();
    let first = calls.recv_timeout(WAIT).unwrap();
    let clear_a = |title: &str| {
        runtime
            .update_session(
                &session.id,
                SessionUpdate {
                    title: Some(title.into()),
                    unread: Some(false),
                    unread_request_id: Some(request_a.clone()),
                    ..SessionUpdate::default()
                },
            )
            .unwrap()
    };

    set_unread();
    let matching = runtime.subscribe();
    assert!(!clear_a("匹配当前轮次").unread);
    next_event(&matching, |event| {
        matches!(event, RuntimeEvent::SessionUnreadUpdated { session_id, unread: false }
                  if session_id == &session.id)
    });
    assert!(matches!(
        runtime
            .submit_follow_up(
                &session.id,
                "你",
                "指挥台独立轮次",
                vec![],
                FollowUpMode::Queue
            )
            .unwrap(),
        FollowUpOutcome::Queued { .. }
    ));
    first.finish.send(Finish::Success).unwrap();
    let second = calls.recv_timeout(WAIT).unwrap();
    assert_ne!(second.request.request_id, request_a);
    assert_eq!(second.request.prompt, "指挥台独立轮次");
    set_unread();

    for (status, title) in [
        (SessionStatus::Running, "运行中"),
        (SessionStatus::Completed, "已完成"),
    ] {
        let stale = runtime.subscribe();
        let updated = clear_a(title);
        assert_eq!(updated.status, status);
        assert_eq!(updated.title, title);
        assert!(updated.unread);
        assert!(runtime.get_session(&session.id).unwrap().unwrap().unread);
        assert!(!stale
            .try_iter()
            .any(|event| matches!(event, RuntimeEvent::SessionUnreadUpdated { .. })));

        if status == SessionStatus::Running {
            second.finish.send(Finish::Success).unwrap();
            wait_status(&stale, &session.id, SessionStatus::Completed);
        }
    }
}

#[test]
fn global_permission_mode_notifies_subscribers_only_on_change() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let events = runtime.subscribe();
    runtime.set_permission_mode(PermissionMode::CliDefault);
    assert!(matches!(events.try_recv(), Err(mpsc::TryRecvError::Empty)));

    for mode in [PermissionMode::FullAccess, PermissionMode::ReadOnly] {
        runtime.set_permission_mode(mode);
        assert_eq!(runtime.permission_mode(), mode);
        assert!(matches!(
            events.try_recv().unwrap(),
            RuntimeEvent::PermissionModeUpdated { mode: updated } if updated == mode
        ));
        runtime.set_permission_mode(mode);
        assert!(matches!(events.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
}

#[test]
fn session_permission_overrides_the_global_mode_until_cleared() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    runtime.set_permission_mode(PermissionMode::ReadOnly);
    let session = runtime
        .create_session_with_options(
            &workspace.id,
            "mock",
            SessionOrigin::Local,
            "会话权限",
            None,
            None,
            None,
            None,
            Some(PermissionMode::FullAccess),
            None,
        )
        .unwrap();
    for (update, expected) in [
        (None, PermissionMode::FullAccess),
        (
            Some(Some(PermissionMode::AutoExecute)),
            PermissionMode::AutoExecute,
        ),
        (Some(None), PermissionMode::ReadOnly),
    ] {
        let updated = runtime
            .update_session(
                &session.id,
                SessionUpdate {
                    title: Some("继续会话".into()),
                    permission_mode: update,
                    ..SessionUpdate::default()
                },
            )
            .unwrap();
        assert_eq!(
            updated.permission_mode,
            update.unwrap_or(session.permission_mode)
        );
        let events = runtime.subscribe();
        runtime.send_prompt(&session.id, "你", "继续").unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(call.request.permission_mode, expected);
        assert!(matches!(
            runtime.update_session(
                &session.id,
                SessionUpdate {
                    permission_mode: Some(None),
                    ..SessionUpdate::default()
                },
            ),
            Err(RuntimeError::SessionBusy(id)) if id == session.id
        ));
        call.finish.send(Finish::Success).unwrap();
        wait_status(&events, &session.id, SessionStatus::Completed);
    }
}

#[test]
fn obsolete_runner_registration_cannot_remove_replacement_or_interrupt_active_work() {
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (started, original_calls) = mpsc::channel();
    let old: Arc<dyn AgentRunner> = Arc::new(MockRunner(started, false, false));
    runtime.register_available_runner(old.clone(), old.detect());
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    runtime.send_prompt(&session.id, "你", "旧实例").unwrap();
    let old_call = original_calls.recv_timeout(WAIT).unwrap();
    let (started, replacement_calls) = mpsc::channel();
    let replacement: Arc<dyn AgentRunner> = Arc::new(MockRunner(started, false, false));
    runtime.register_available_runner(replacement.clone(), replacement.detect());
    assert!(!runtime.unregister_runner(&old));
    assert_eq!(runtime.runners().len(), 1);
    old_call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
    runtime.send_prompt(&session.id, "你", "新实例").unwrap();
    let next = replacement_calls.recv_timeout(WAIT).unwrap();
    assert!(runtime.unregister_runner(&replacement));
    assert!(runtime.runners().is_empty());
    assert!(runtime.accounts().is_empty());
    next.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
}

#[test]
fn title_settings_are_normalized_broadcast_and_restored() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("settings.db");
    let runtime = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
    assert_eq!(
        runtime.title_generation_config(),
        TitleGenerationConfig::default()
    );
    let events = runtime.subscribe();
    let saved = runtime
        .set_title_generation_config(TitleGenerationConfig {
            enabled: true,
            runner_id: Some("  mock ".into()),
            model: Some(" \t ".into()),
            thinking_level: Some(" low ".into()),
            service_tier: Some(" fast ".into()),
        })
        .unwrap();
    assert_eq!(saved.runner_id.as_deref(), Some("mock"));
    assert_eq!(saved.model, None);
    assert_eq!(saved.thinking_level.as_deref(), Some("low"));
    assert_eq!(saved.service_tier.as_deref(), Some("fast"));
    assert!(
        matches!(events.try_recv().unwrap(), RuntimeEvent::TitleGenerationConfigUpdated { config } if config == saved)
    );
    drop(runtime);
    let restored = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
    assert_eq!(restored.title_generation_config(), saved);
    restored
        .set_title_generation_config(Default::default())
        .unwrap();
    drop(restored);
    let reset = TetherRuntime::new(SqliteStore::open(db).unwrap()).unwrap();
    assert!(!reset.title_generation_config().enabled);
}

#[test]
fn generates_titles_from_text_messages_and_session_with_option_precedence() {
    struct SummaryRunner(mpsc::Sender<RunnerRequest>);
    impl AgentRunner for SummaryRunner {
        fn id(&self) -> &str {
            "brief"
        }
        fn detect(&self) -> RunnerInfo {
            RunnerInfo {
                id: self.id().into(),
                available: true,
                default_model: Some("default".into()),
                ..Default::default()
            }
        }
        fn run(
            &self,
            request: RunnerRequest,
            _: &CancellationToken,
            _: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
        ) -> Result<RunnerOutcome, RunnerError> {
            self.0.send(request).unwrap();
            Ok(RunnerOutcome::Completed {
                summary: "\n### **标题：**「转码🦀工具。」\n解释".into(),
                changed_files: Vec::new(),
            })
        }
        fn terminal_handoff_command(&self, _: &str) -> Option<String> {
            None
        }
    }
    let (runtime, calls) = runtime();
    let (send, titles) = mpsc::channel();
    runtime.register_runner(Arc::new(SummaryRunner(send)));
    runtime.set_runner_env("EXAMPLE", "yes");
    assert!(matches!(
        runtime.generate_session_title(Default::default()),
        Err(RuntimeError::EmptyPrompt)
    ));
    let generated = runtime
        .generate_session_title(TitleGenerationRequest {
            text: Some("请优化转码".into()),
            max_chars: Some(3),
            apply: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(generated.title, "转码🦀");
    assert!(!generated.applied);
    assert_eq!(generated.runner_id, "brief");
    assert_eq!(generated.model.as_deref(), Some("default"));
    let request = titles.try_recv().unwrap();
    assert!(request.prompt.contains("请优化转码"));
    assert_eq!(request.env["EXAMPLE"], "yes");
    assert!(!request.workspace_path.exists());

    let dir = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(dir.path(), AccessMode::AutoExecute)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    runtime
        .send_prompt(&session.id, "你", "实际会话正文")
        .unwrap();
    calls
        .recv_timeout(WAIT)
        .unwrap()
        .finish
        .send(Finish::Success)
        .unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
    let before = runtime
        .update_session(
            &session.id,
            SessionUpdate {
                unread: Some(true),
                title: Some("手工标题".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(before.title_customized);

    runtime
        .set_title_generation_config(TitleGenerationConfig {
            runner_id: Some("brief".into()),
            model: Some("config-model".into()),
            thinking_level: Some("low".into()),
            service_tier: Some("default".into()),
            ..Default::default()
        })
        .unwrap();
    let events = runtime.subscribe();
    let generated = runtime
        .generate_session_title(TitleGenerationRequest {
            session_id: Some(session.id.clone()),
            apply: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(generated.title, "转码🦀工具");
    assert!(generated.applied);
    let request = titles.try_recv().unwrap();
    assert!(request
        .prompt
        .contains("user: 实际会话正文\nassistant: 已读取"));
    assert!(!request.prompt.contains("README.md"));
    assert!(!request.prompt.contains("检查工作区"));
    assert_eq!(request.model.as_deref(), Some("config-model"));
    assert_eq!(request.thinking_level.as_deref(), Some("low"));
    assert_eq!(request.service_tier.as_deref(), Some("default"));
    let RuntimeEvent::SessionUpserted(after) = events.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(after.title, generated.title);
    assert!(!after.title_customized);
    assert!(after.unread);
    assert_eq!(after.last_attention_at_ms, before.last_attention_at_ms);
    assert_eq!(after.external_session_id, before.external_session_id);

    let preview = runtime
        .generate_session_title(TitleGenerationRequest {
            messages: vec![TitleGenerationMessage {
                role: "成员".into(),
                text: "群聊消息".into(),
            }],
            model: Some(" override ".into()),
            thinking_level: Some("medium".into()),
            service_tier: Some("fast".into()),
            prompt: Some("概括讨论".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(!preview.applied);
    let request = titles.try_recv().unwrap();
    assert!(request.prompt.starts_with("概括讨论"));
    assert!(request.prompt.contains("成员: 群聊消息"));
    assert_eq!(request.model.as_deref(), Some("override"));
    assert_eq!(request.thinking_level.as_deref(), Some("medium"));
    assert_eq!(request.service_tier.as_deref(), Some("fast"));

    let id = session.id.clone();
    let worker = runtime.clone();
    let preview = thread::spawn(move || {
        worker.generate_session_title(TitleGenerationRequest {
            session_id: Some(id),
            runner_id: Some("mock".into()),
            ..Default::default()
        })
    });
    let call = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(call.request.model, before.model);
    assert_eq!(call.request.thinking_level, before.thinking_level);
    assert_eq!(call.request.service_tier, before.service_tier);
    call.finish.send(Finish::Success).unwrap();
    let result = preview.join().unwrap().unwrap();
    assert_eq!(result.model.as_deref(), Some("resolved-model"));
    assert_eq!(result.title, "已读取");
    assert!(!result.applied);
    assert!(events.try_recv().is_err());

    runtime
        .set_title_generation_config(Default::default())
        .unwrap();
    assert!(runtime.unregister_runner(&runtime.runner("mock").unwrap()));
    let request = TitleGenerationRequest {
        session_id: Some(session.id),
        ..Default::default()
    };
    let fallback = runtime.generate_session_title(request.clone()).unwrap();
    assert_eq!(fallback.runner_id, "brief");
    assert_eq!(fallback.model.as_deref(), Some("default"));
    assert!(matches!(
        runtime.generate_session_title(TitleGenerationRequest {
            runner_id: Some("mock".into()),
            ..request
        }),
        Err(RuntimeError::RunnerNotRegistered(_))
    ));
}

#[test]
fn explicit_title_only_replaces_edits_that_predate_generation() {
    let (runtime, calls) = runtime();
    let dir = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let rename = |title: &str| {
        runtime
            .update_session(
                &session.id,
                SessionUpdate {
                    title: Some(title.into()),
                    ..Default::default()
                },
            )
            .unwrap();
    };
    rename("原手动标题");
    for edit in [Some("新手动标题"), Some("新手动标题"), None] {
        let worker = runtime.clone();
        let id = session.id.clone();
        let generation = thread::spawn(move || {
            worker.generate_session_title(TitleGenerationRequest {
                session_id: Some(id),
                text: Some("正文".into()),
                apply: true,
                ..Default::default()
            })
        });
        let call = calls.recv_timeout(WAIT).unwrap();
        if let Some(title) = edit {
            rename(title);
        }
        let cursor = runtime
            .list_session_changes(0, 100, None)
            .unwrap()
            .next_cursor;
        let events = runtime.subscribe();
        call.finish.send(Finish::Success).unwrap();
        let result = generation.join().unwrap().unwrap();
        let saved = runtime.get_session(&session.id).unwrap().unwrap();
        assert_eq!(result.title, "已读取");
        assert_eq!(result.applied, edit.is_none());
        assert_eq!(saved.title, edit.unwrap_or("已读取"));
        assert_eq!(saved.title_customized, edit.is_some());
        assert_eq!(
            runtime
                .list_session_changes(cursor, 100, None)
                .unwrap()
                .changes
                .len(),
            usize::from(result.applied)
        );
        assert_eq!(
            matches!(events.try_recv(), Ok(RuntimeEvent::SessionUpserted(_))),
            result.applied,
        );
    }
}

#[test]
fn automatic_title_runs_concurrently_once_and_respects_late_edits_and_deletion() {
    for case in [
        "normal",
        "renamed",
        "regenerated",
        "deleted",
        "failed",
        "customized",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("title.db");
        let runtime = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
        let (send, calls) = mpsc::channel();
        runtime.register_runner(Arc::new(MockRunner(send, false, false)));
        let workspace = runtime
            .add_workspace(dir.path(), AccessMode::AutoExecute)
            .unwrap();
        let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
        runtime
            .set_title_generation_config(TitleGenerationConfig {
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let rename = || {
            runtime
                .update_session(
                    &session.id,
                    SessionUpdate {
                        title: Some(" 人工命名 ".into()),
                        ..Default::default()
                    },
                )
                .unwrap()
        };
        if case == "customized" {
            rename();
        }
        let events = runtime.subscribe();
        let id = runtime.send_prompt(&session.id, "你", "首次提问").unwrap();
        let mut main = calls.recv_timeout(WAIT).unwrap();
        if case != "customized" {
            let mut title = calls.recv_timeout(WAIT).unwrap();
            if title.request.request_id == id {
                std::mem::swap(&mut main, &mut title);
            }
            assert_eq!(main.request.request_id, id);
            assert_ne!(title.request.session_id, session.id);
            assert!(title.request.external_session_id.is_none());
            assert_eq!(title.request.access_mode, AccessMode::ReadOnly);
            assert_eq!(title.request.permission_mode, PermissionMode::ReadOnly);
            assert_eq!(title.request.model, session.model);
            assert!(title.request.prompt.contains("首次提问"));
            if case == "renamed" {
                rename();
            }
            if case == "regenerated" {
                let worker = runtime.clone();
                let id = session.id.clone();
                let explicit = thread::spawn(move || {
                    worker.generate_session_title(TitleGenerationRequest {
                        session_id: Some(id),
                        max_chars: Some(2),
                        apply: true,
                        ..Default::default()
                    })
                });
                calls
                    .recv_timeout(WAIT)
                    .unwrap()
                    .finish
                    .send(Finish::Success)
                    .unwrap();
                let result = explicit.join().unwrap().unwrap();
                assert!(result.applied);
                assert_eq!(result.title, "已读");
            }
            if case == "deleted" {
                main.finish.send(Finish::Success).unwrap();
                wait_status(&events, &session.id, SessionStatus::Completed);
                runtime.delete_session(&session.id).unwrap();
            }
            title
                .finish
                .send(if case == "failed" {
                    Finish::Fail
                } else {
                    Finish::Success
                })
                .unwrap();
            if case == "normal" {
                next_event(&events, |event| {
                    matches!(event,
                        RuntimeEvent::SessionUpserted(s) if s.title == "已读取" && !s.title_customized && s.status == SessionStatus::Running
                    )
                });
            }
        }
        if case != "deleted" {
            main.finish.send(Finish::Success).unwrap();
            wait_status(&events, &session.id, SessionStatus::Completed);
            runtime.send_prompt(&session.id, "你", "再次提问").unwrap();
            let second = calls.recv_timeout(WAIT).unwrap();
            assert_eq!(second.request.session_id, session.id);
            second.finish.send(Finish::Success).unwrap();
            wait_status(&events, &session.id, SessionStatus::Completed);
        }
        // 所有工作线程退出才会释放 MockRunner，避免依赖休眠判定没有多余调用。
        drop(runtime);
        assert!(matches!(
            calls.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        let store = SqliteStore::open(db).unwrap();
        let saved = store.get_session(&session.id).unwrap();
        if case == "deleted" {
            assert!(saved.is_none());
            continue;
        }
        let saved = saved.unwrap();
        assert_eq!(saved.status, SessionStatus::Completed);
        assert_eq!(
            saved.title_customized,
            matches!(case, "renamed" | "customized")
        );
        assert_eq!(
            saved.title,
            match case {
                "normal" => "已读取",
                "regenerated" => "已读",
                "failed" => &session.title,
                _ => "人工命名",
            }
        );
        let history = store.list_session_events(&session.id).unwrap();
        assert_eq!(
            history
                .iter()
                .filter(|e| matches!(e.kind, SessionEventKind::Prompt { .. }))
                .count(),
            2
        );
        assert_eq!(
            history
                .iter()
                .filter(|e| matches!(e.kind, SessionEventKind::Completed { .. }))
                .count(),
            2
        );
    }
}

fn attachment_runtime(root: &Path) -> (TetherRuntime, Session, mpsc::Receiver<Call>) {
    let runtime = TetherRuntime::new(
        SqliteStore::open_in_memory_with_attachments(root.join("attachments")).unwrap(),
    )
    .unwrap();
    let (sent, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(sent, true, true)));
    let ws = runtime.add_workspace(root, AccessMode::ReadOnly).unwrap();
    let session = create_session(&runtime, &ws.id, SessionOrigin::Local);
    (runtime, session, calls)
}

#[test]
fn attachment_ingest_rolls_back_partial_batches_worker_and_transaction_failures() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, s, calls) = attachment_runtime(root.path());
    let draft = runtime
        .stage_draft_image(b"original", "image/png", None)
        .unwrap();
    let submit = |sources| {
        runtime.submit_image_sources(&s.id, "你".into(), String::new(), sources, None, None, None)
    };
    let source = || PromptImageSource::Draft(draft.clone());
    let dir = draft
        .path
        .ancestors()
        .nth(3)
        .unwrap()
        .join("sessions")
        .join(&s.id);
    assert!(submit(vec![
        source(),
        PromptImageSource::Inline {
            bytes: vec![0],
            mime_type: "bad".into(),
            name: None
        }
    ])
    .is_err());
    assert!(!dir.exists());
    runtime.inner.state.lock().unwrap().fail_worker = true;
    assert!(matches!(
        submit(vec![source()]),
        Err(RuntimeError::Worker(_))
    ));
    assert!(!dir.exists());
    {
        let mut state = runtime.inner.state.lock().unwrap();
        state.fail_worker = false;
        state.store.db.execute_batch("CREATE TRIGGER fail BEFORE INSERT ON session_events BEGIN SELECT RAISE(ABORT,'fail'); END;").unwrap();
    }
    assert!(submit(vec![source(), source()]).is_err());
    assert!(!dir.exists() && calls.try_recv().is_err());
    assert_eq!(fs::read(&draft.path).unwrap(), b"original");
    assert!(runtime.list_session_events(&s.id).unwrap().is_empty());
    let state = runtime.inner.state.lock().unwrap();
    assert!(runtime
        .inner
        .attachments
        .registered(&state.store, &s.id)
        .unwrap()
        .is_empty());
}

#[test]
fn attachment_steer_and_queue_ownership_survives_failed_start_and_delete() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, s, calls) = attachment_runtime(root.path());
    let events = runtime.subscribe();
    let submit = |sender: &str, text: &str, mode| {
        runtime
            .submit_image_sources(
                &s.id,
                sender.into(),
                text.into(),
                vec![PromptImageSource::Inline {
                    bytes: text.as_bytes().to_vec(),
                    mime_type: "image/png".into(),
                    name: None,
                }],
                Some(mode),
                None,
                None,
            )
            .unwrap()
    };
    submit("你", "start", FollowUpMode::Queue);
    let first = calls.recv_timeout(WAIT).unwrap();
    let dir = first.request.images[0].path.parent().unwrap();
    for (sender, text) in [("你", "append"), ("bot-x", "record")] {
        submit(sender, text, FollowUpMode::Steer);
        first.finish.send(Finish::AcceptSteer).unwrap();
        next_event(
            &events,
            |e| matches!(e,RuntimeEvent::SessionEventAppended(event) if matches!(&event.kind,SessionEventKind::Prompt{text:t,..} if t==text)),
        );
    }
    {
        let state = runtime.inner.state.lock().unwrap();
        assert_eq!(
            runtime
                .inner
                .attachments
                .registered(&state.store, &s.id)
                .unwrap()
                .len(),
            3
        );
    }
    submit("你", "cancel", FollowUpMode::Queue);
    submit("你", "last", FollowUpMode::Queue);
    submit("你", "reject", FollowUpMode::Steer);
    submit("你", "drain", FollowUpMode::Steer);
    assert_eq!(runtime.scan_orphan_attachments().unwrap().count, 0);
    let cancel = runtime.list_queued_prompts(&s.id).remove(0);
    assert!(runtime.remove_queued_prompt(&s.id, &cancel.id));
    assert!(!cancel.images[0].path.exists());
    first.finish.send(Finish::RejectSteer).unwrap();
    first.finish.send(Finish::Fail).unwrap();
    wait_status(&events, &s.id, SessionStatus::Failed);
    let queue = runtime.list_queued_prompts(&s.id);
    assert_eq!(
        queue.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(),
        ["reject", "drain", "last"]
    );
    let sql = |sql| {
        runtime
            .inner
            .state
            .lock()
            .unwrap()
            .store
            .db
            .execute_batch(sql)
            .unwrap()
    };
    sql("CREATE TRIGGER fail BEFORE INSERT ON session_attachments BEGIN SELECT RAISE(ABORT,'fail'); END;
         CREATE TRIGGER stop BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT,'fail'); END;");
    assert!(runtime.resume_queued_prompt(&s.id).is_err());
    assert!(runtime.delete_session(&s.id).is_err());
    assert!(runtime.remove_workspace(&s.workspace_id).is_err());
    assert_eq!(runtime.list_queued_prompts(&s.id), queue);
    assert!(queue.iter().all(|p| p.images[0].path.exists()));
    sql("DROP TRIGGER fail; DROP TRIGGER stop;");
    runtime.resume_queued_prompt(&s.id).unwrap();
    let retry = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(retry.request.images, queue[0].images);
    retry.finish.send(Finish::Fail).unwrap();
    wait_status(&events, &s.id, SessionStatus::Failed);
    runtime.remove_workspace(&s.workspace_id).unwrap();
    assert!(!dir.exists());
}

#[test]
fn attachment_scan_rechecks_shared_borrowed_paths_and_rejects_corrupt_history() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, a, calls) = attachment_runtime(root.path());
    let b = create_session(&runtime, &a.workspace_id, SessionOrigin::Local);
    let events = runtime.subscribe();
    let base = root.path().join("attachments");
    let legacy = base.join(format!("{}.png", Uuid::new_v4()));
    let plugin = root
        .path()
        .join("plugins/agent-group/attachments")
        .join(format!("{}.png", Uuid::new_v4()));
    fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    for p in [&legacy, &plugin, &base.join("unknown.png")] {
        fs::write(p, b"shared").unwrap();
    }
    let scan = runtime.scan_orphan_attachments().unwrap();
    assert_eq!((scan.count, scan.bytes, scan.legacy), (1, 6, 1));
    for s in [&a, &b] {
        let images = [&legacy, &plugin].map(|path| ImageAttachment {
            path: path.clone(),
            mime_type: "image/png".into(),
            name: None,
        });
        runtime
            .send_prompt_with_images(&s.id, "plugin:group", "", images.to_vec())
            .unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        assert_eq!(call.request.images, images);
        call.finish.send(Finish::Success).unwrap();
        wait_status(&events, &s.id, SessionStatus::Completed);
    }
    runtime.delete_session(&a.id).unwrap();
    let result = runtime.cleanup_orphan_attachments(&scan.token).unwrap();
    assert_eq!((result.count, result.skipped), (0, 1));
    assert!(legacy.exists() && plugin.exists());
    let extra = base.join(format!("{}.jpg", Uuid::new_v4()));
    fs::write(&extra, b"extra").unwrap();
    let scan = runtime.scan_orphan_attachments().unwrap();
    assert_eq!(scan.count, 1);
    for sql in [
        "UPDATE session_events SET kind='{'",
        "DROP TABLE session_events",
    ] {
        runtime
            .inner
            .state
            .lock()
            .unwrap()
            .store
            .db
            .execute_batch(sql)
            .unwrap();
        assert!(runtime.scan_orphan_attachments().is_err());
        assert!(runtime.cleanup_orphan_attachments(&scan.token).is_err());
        assert!(extra.exists() && legacy.exists() && plugin.exists());
    }
}

#[cfg(unix)]
#[test]
fn attachment_scan_skips_unrelated_files_links_and_other_databases() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let (runtime, s, calls) = attachment_runtime(root.path());
    let (other, _, _) = attachment_runtime(root.path());
    let events = runtime.subscribe();
    let draft = runtime
        .stage_draft_image(b"draft", "image/png", None)
        .unwrap();
    let foreign = other
        .stage_draft_image(b"foreign", "image/png", None)
        .unwrap();
    assert_ne!(
        draft.path.ancestors().nth(3),
        foreign.path.ancestors().nth(3)
    );
    runtime
        .submit_image_sources(
            &s.id,
            "你".into(),
            String::new(),
            vec![PromptImageSource::Draft(draft.clone())],
            None,
            None,
            None,
        )
        .unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &s.id, SessionStatus::Completed);
    let owned = &call.request.images[0].path;
    let dir = owned.parent().unwrap();
    let orphan = dir.join(format!("{}.png", Uuid::new_v4()));
    fs::write(&orphan, b"orphan").unwrap();
    fs::write(dir.join("unknown.png"), b"unknown").unwrap();
    symlink(&foreign.path, dir.join(format!("{}.png", Uuid::new_v4()))).unwrap();
    symlink(dir, dir.parent().unwrap().join(Uuid::new_v4().to_string())).unwrap();
    assert_eq!(other.scan_orphan_attachments().unwrap().count, 0);
    let scan = runtime.scan_orphan_attachments().unwrap();
    assert_eq!((scan.count, scan.unregistered), (1, 1));
    let result = runtime.cleanup_orphan_attachments(&scan.token).unwrap();
    assert_eq!((result.count, result.bytes), (1, 6));
    assert!(!orphan.exists());
    fs::remove_file(owned).unwrap();
    symlink(&foreign.path, owned).unwrap();
    runtime.delete_session(&s.id).unwrap();
    assert!(owned.is_symlink() && dir.join("unknown.png").exists() && foreign.path.exists());
}

#[test]
fn attachment_store_reuses_identity_and_reclaims_only_unlocked_runs() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("db");
    let open = || TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
    let first = open();
    let draft = first
        .stage_draft_image(b"first", "image/png", None)
        .unwrap();
    let old = draft
        .path
        .parent()
        .unwrap()
        .join(format!("{}.png", Uuid::new_v4()));
    fs::write(&old, b"abandoned").unwrap();
    let second = open();
    let next = second
        .stage_draft_image(b"second", "image/png", None)
        .unwrap();
    assert_ne!(next.path.parent(), draft.path.parent());
    assert_eq!(next.path.ancestors().nth(3), draft.path.ancestors().nth(3));
    assert!(old.exists() && draft.path.exists());
    assert!(second.scan_orphan_attachments().is_err());
    drop(first);
    drop(draft);
    let third = open();
    assert!(!old.exists() && next.path.exists());
    drop(third);
    assert_eq!(second.scan_orphan_attachments().unwrap().count, 0);
}

#[test]
fn attachment_scan_stops_when_database_identity_or_owner_changes() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("tether.db");
    let runtime = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
    let path = root
        .path()
        .join("attachments")
        .join(format!("{}.png", Uuid::new_v4()));
    fs::write(&path, b"image").unwrap();
    let scan = runtime.scan_orphan_attachments().unwrap();
    let original = {
        let state = runtime.inner.state.lock().unwrap();
        state
            .store
            .db
            .execute(
                "UPDATE runtime_settings SET value=?1 WHERE key='attachment_store_id'",
                [Uuid::new_v4().to_string()],
            )
            .unwrap();
        state.store.attachment_id.to_string()
    };
    assert!(runtime.cleanup_orphan_attachments(&scan.token).is_err());
    assert!(path.exists());
    runtime
        .inner
        .state
        .lock()
        .unwrap()
        .store
        .db
        .execute(
            "UPDATE runtime_settings SET value=?1 WHERE key='attachment_store_id'",
            [original],
        )
        .unwrap();
    drop(runtime);
    let copy = root.path().join("copy.db");
    fs::copy(&db, &copy).unwrap();
    let other = TetherRuntime::new(SqliteStore::open(copy).unwrap()).unwrap();
    assert!(other.scan_orphan_attachments().is_err());
    drop(other);
    let reopened = TetherRuntime::new(SqliteStore::open(db).unwrap()).unwrap();
    assert!(reopened.scan_orphan_attachments().is_err() && path.exists());
}

#[test]
fn attachment_failed_steer_registration_keeps_the_original_queue_and_rolls_back_prompt() {
    for sender in ["你", "bot-x"] {
        let root = tempfile::tempdir().unwrap();
        let (runtime, s, calls) = attachment_runtime(root.path());
        let events = runtime.subscribe();
        runtime.send_prompt(&s.id, "你", "start").unwrap();
        let first = calls.recv_timeout(WAIT).unwrap();
        for (mode, text) in [
            (FollowUpMode::Queue, "queued"),
            (FollowUpMode::Steer, "steer"),
        ] {
            let image = runtime
                .stage_draft_image(text.as_bytes(), "image/png", None)
                .unwrap();
            runtime
                .submit_image_sources(
                    &s.id,
                    sender.into(),
                    text.into(),
                    vec![PromptImageSource::Draft(image)],
                    Some(mode),
                    None,
                    None,
                )
                .unwrap();
        }
        runtime.inner.state.lock().unwrap().store.db.execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON session_attachments BEGIN SELECT RAISE(ABORT,'fail'); END;"
        ).unwrap();
        first.finish.send(Finish::AcceptSteer).unwrap();
        wait_status(&events, &s.id, SessionStatus::Failed);
        let queue = runtime.list_queued_prompts(&s.id);
        assert_eq!(queue.len(), 2);
        for (prompt, text) in queue.iter().zip(["steer", "queued"]) {
            assert_eq!(prompt.text, text);
            assert_eq!(fs::read(&prompt.images[0].path).unwrap(), text.as_bytes());
        }
        let history = runtime.list_session_events(&s.id).unwrap();
        assert_eq!(
            history
                .iter()
                .filter(|event| matches!(event.kind, SessionEventKind::Prompt { .. }))
                .count(),
            1
        );
        assert!(
            matches!(&history.last().unwrap().kind, SessionEventKind::Failed{message} if message.contains("fail"))
        );
        runtime.delete_session(&s.id).unwrap();
        assert!(!queue[0].images[0].path.parent().unwrap().exists());
    }
}

fn completed_attachment(
    runtime: &TetherRuntime,
    session: &Session,
    calls: &mpsc::Receiver<Call>,
) -> ImageAttachment {
    let events = runtime.subscribe();
    runtime
        .submit_image_sources(
            &session.id,
            "你".into(),
            String::new(),
            vec![PromptImageSource::Inline {
                bytes: b"owned".to_vec(),
                mime_type: "image/png".into(),
                name: None,
            }],
            None,
            None,
            None,
        )
        .unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, &session.id, SessionStatus::Completed);
    call.request.images[0].clone()
}

#[test]
fn attachment_delete_requires_exclusive_database_identity() {
    for scenario in ["copy", "shared", "identity", "marker"] {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("tether.db");
        let mut runtime = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
        let (sent, calls) = mpsc::channel();
        runtime.register_runner(Arc::new(MockRunner(sent, true, true)));
        let ws = runtime
            .add_workspace(root.path(), AccessMode::ReadOnly)
            .unwrap();
        let a = create_session(&runtime, &ws.id, SessionOrigin::Local);
        let b = create_session(&runtime, &ws.id, SessionOrigin::Local);
        let first = completed_attachment(&runtime, &a, &calls);
        let second = completed_attachment(&runtime, &b, &calls);
        let home = first.path.ancestors().nth(3).unwrap();
        match scenario {
            "copy" => {
                let copy = root.path().join("copy.db");
                runtime
                    .inner
                    .state
                    .lock()
                    .unwrap()
                    .store
                    .db
                    .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
                    .unwrap();
                drop(runtime);
                runtime = TetherRuntime::new(SqliteStore::open(copy).unwrap()).unwrap();
                assert!(home.join(".shared").exists());
            }
            "identity" => {
                runtime
                    .inner
                    .state
                    .lock()
                    .unwrap()
                    .store
                    .db
                    .execute(
                        "UPDATE runtime_settings SET value=?1 WHERE key='attachment_store_id'",
                        [Uuid::new_v4().to_string()],
                    )
                    .unwrap();
            }
            "marker" => fs::write(home.join(".database"), b"foreign").unwrap(),
            _ => fs::write(home.join(".shared"), b"").unwrap(),
        }
        runtime.delete_session(&a.id).unwrap();
        assert!(runtime.get_session(&a.id).unwrap().is_none());
        runtime.remove_workspace(&ws.id).unwrap();
        assert!(runtime.get_session(&b.id).unwrap().is_none());
        for path in [&first.path, &second.path] {
            assert_eq!(fs::read(path).unwrap(), b"owned", "{scenario}");
        }
        if scenario == "copy" {
            let original = SqliteStore::open(db).unwrap();
            assert!(original.get_session(&a.id).unwrap().is_some());
            assert!(original.get_session(&b.id).unwrap().is_some());
        }
    }
}

#[test]
fn attachment_delete_preserves_history_queue_and_steer_borrowers() {
    for remove_workspace in [false, true] {
        for mode in [None, Some(FollowUpMode::Queue), Some(FollowUpMode::Steer)] {
            let root = tempfile::tempdir().unwrap();
            let (runtime, a, calls) = attachment_runtime(root.path());
            let other = root.path().join("other");
            fs::create_dir(&other).unwrap();
            let ws = runtime.add_workspace(&other, AccessMode::ReadOnly).unwrap();
            let b = create_session(&runtime, &ws.id, SessionOrigin::Local);
            let image = completed_attachment(&runtime, &a, &calls);
            let mut borrowed = image.clone();
            #[cfg(unix)]
            if remove_workspace {
                borrowed.path = other.join("alias.png");
                std::os::unix::fs::symlink(&image.path, &borrowed.path).unwrap();
            }
            let events = runtime.subscribe();
            let call = if let Some(mode) = mode {
                runtime.send_prompt(&b.id, "你", "start").unwrap();
                let call = calls.recv_timeout(WAIT).unwrap();
                runtime
                    .submit_follow_up(&b.id, "plugin:test", "", vec![borrowed], mode)
                    .unwrap();
                Some(call)
            } else {
                runtime
                    .send_prompt_with_images(&b.id, "plugin:test", "", vec![borrowed])
                    .unwrap();
                calls
                    .recv_timeout(WAIT)
                    .unwrap()
                    .finish
                    .send(Finish::Success)
                    .unwrap();
                wait_status(&events, &b.id, SessionStatus::Completed);
                None
            };
            if remove_workspace {
                runtime.remove_workspace(&a.workspace_id).unwrap();
            } else {
                runtime.delete_session(&a.id).unwrap();
            }
            assert_eq!(fs::read(&image.path).unwrap(), b"owned");
            assert_eq!(runtime.scan_orphan_attachments().unwrap().count, 0);
            if let Some(call) = call {
                call.finish.send(Finish::Fail).unwrap();
                wait_status(&events, &b.id, SessionStatus::Failed);
            }
            runtime.delete_session(&b.id).unwrap();
            let scan = runtime.scan_orphan_attachments().unwrap();
            assert_eq!((scan.unregistered, scan.bytes), (1, 5));
            let result = runtime.cleanup_orphan_attachments(&scan.token).unwrap();
            assert_eq!(result.count, 1);
            assert!(!image.path.exists());
        }
    }
}

#[test]
fn attachment_delete_skips_files_when_remaining_events_cannot_be_verified() {
    for sql in [
        "UPDATE session_events SET kind='{'",
        "DROP TABLE session_events",
    ] {
        let root = tempfile::tempdir().unwrap();
        let (runtime, a, calls) = attachment_runtime(root.path());
        let b = create_session(&runtime, &a.workspace_id, SessionOrigin::Local);
        let first = completed_attachment(&runtime, &a, &calls);
        completed_attachment(&runtime, &b, &calls);
        runtime
            .inner
            .state
            .lock()
            .unwrap()
            .store
            .db
            .execute_batch(sql)
            .unwrap();
        runtime.delete_session(&a.id).unwrap();
        assert!(first.path.exists());
    }
}

#[test]
fn attachment_scan_excludes_legacy_files_if_an_unmigrated_database_appears() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("tether.db");
    let runtime = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
    let base = root.path().join("attachments");
    let legacy = base.join(format!("{}.png", Uuid::new_v4()));
    fs::write(&legacy, b"old").unwrap();
    let scan = runtime.scan_orphan_attachments().unwrap();
    assert_eq!(scan.legacy, 1);
    let old = root.path().join("old-backup");
    let old_db = rusqlite::Connection::open(&old).unwrap();
    old_db
        .execute_batch("CREATE TABLE session_events (kind TEXT NOT NULL)")
        .unwrap();
    old_db.execute("INSERT INTO session_events VALUES (?1)",[serde_json::json!({
        "type":"prompt","sender":"你","text":"","images":[{"path":legacy,"mime_type":"image/png"}]
    }).to_string()]).unwrap();
    drop(old_db);
    assert_eq!(
        runtime
            .cleanup_orphan_attachments(&scan.token)
            .unwrap()
            .skipped,
        1
    );
    let id = runtime.inner.state.lock().unwrap().store.attachment_id;
    let session = base.join(format!("stores/{id}/sessions/{}", Uuid::new_v4()));
    fs::create_dir_all(&session).unwrap();
    let orphan = session.join(format!("{}.jpg", Uuid::new_v4()));
    fs::write(&orphan, b"orphan").unwrap();
    let scan = runtime.scan_orphan_attachments().unwrap();
    assert_eq!((scan.legacy, scan.unregistered), (0, 1));
    assert!(scan
        .note
        .contains("检测到同目录存在其他数据库，已跳过历史扁平附件扫描"));
    let result = runtime.cleanup_orphan_attachments(&scan.token).unwrap();
    assert_eq!(result.count, 1);
    assert!(!orphan.exists() && legacy.exists());
    fs::remove_file(old).unwrap();
    assert!(root.path().join("tether.db-wal").exists());
    let scan = runtime.scan_orphan_attachments().unwrap();
    assert_eq!(scan.legacy, 1);
    assert_eq!(
        runtime
            .cleanup_orphan_attachments(&scan.token)
            .unwrap()
            .count,
        1
    );
    assert!(!legacy.exists());
}

#[test]
fn attachment_shutdown_keeps_published_queue_files_until_references_are_checked() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("tether.db");
    let runtime = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
    let (started, calls) = mpsc::channel();
    runtime.register_runner(Arc::new(MockRunner(started, true, true)));
    let ws = runtime
        .add_workspace(root.path(), AccessMode::ReadOnly)
        .unwrap();
    let a = create_session(&runtime, &ws.id, SessionOrigin::Local);
    let b = create_session(&runtime, &ws.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    runtime.send_prompt(&a.id, "你", "正在执行").unwrap();
    let _running = calls.recv_timeout(WAIT).unwrap();
    for name in ["借用后退出", "借用后撤队", "未借用撤队", "未借用退出"] {
        runtime
            .submit_image_sources(
                &a.id,
                "你".into(),
                name.into(),
                vec![PromptImageSource::Inline {
                    bytes: name.as_bytes().to_vec(),
                    mime_type: "image/png".into(),
                    name: None,
                }],
                Some(FollowUpMode::Queue),
                None,
                None,
            )
            .unwrap();
    }
    let queue = runtime.list_queued_prompts(&a.id);
    let borrowed = queue[..2]
        .iter()
        .map(|q| q.images[0].clone())
        .collect::<Vec<_>>();
    runtime
        .send_prompt_with_images(&b.id, "plugin:test", "", borrowed.clone())
        .unwrap();
    calls
        .recv_timeout(WAIT)
        .unwrap()
        .finish
        .send(Finish::Success)
        .unwrap();
    wait_status(&events, &b.id, SessionStatus::Completed);
    assert!(runtime.cancel_session(&a.id));
    wait_status(&events, &a.id, SessionStatus::Cancelled);
    for item in &queue[1..3] {
        assert!(runtime.remove_queued_prompt(&a.id, &item.id));
    }
    assert!(borrowed[1].path.exists());
    assert!(!queue[2].images[0].path.exists());
    assert_eq!(runtime.list_queued_prompts(&a.id).len(), 2);
    let store = Arc::downgrade(&runtime.inner.attachments);
    drop(runtime);
    let deadline = Instant::now() + WAIT;
    while store.upgrade().is_some() {
        assert!(Instant::now() < deadline, "等待运行时退出超时");
        thread::yield_now();
    }
    let reopened = TetherRuntime::new(SqliteStore::open(db).unwrap()).unwrap();
    let history = reopened.list_session_events(&b.id).unwrap();
    let SessionEventKind::Prompt { images, .. } = &history[0].kind else {
        panic!("缺少借用指令")
    };
    assert_eq!(images, &borrowed);
    for (item, image) in queue.iter().zip(images) {
        assert_eq!(fs::read(&image.path).unwrap(), item.text.as_bytes());
    }
    let scan = reopened.scan_orphan_attachments().unwrap();
    assert_eq!(scan.unregistered, 1);
    assert_eq!(
        reopened
            .cleanup_orphan_attachments(&scan.token)
            .unwrap()
            .count,
        1
    );
    assert!(!queue[3].images[0].path.exists());
    assert!(images.iter().all(|image| image.path.exists()));
}

#[test]
fn withdrawn_prompt_cannot_start_while_attachment_cleanup_is_deferred() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, session, calls) = attachment_runtime(root.path());
    let id = &session.id;
    let events = runtime.subscribe();
    runtime.send_prompt(id, "你", "start").unwrap();
    let first = calls.recv_timeout(WAIT).unwrap();
    let image = runtime
        .stage_draft_image(b"cancel", "image/png", None)
        .unwrap();
    runtime
        .submit_image_sources(
            id,
            "你".into(),
            "withdraw".into(),
            vec![PromptImageSource::Draft(image)],
            Some(FollowUpMode::Queue),
            None,
            None,
        )
        .unwrap();
    runtime
        .submit_follow_up(id, "你", "next", vec![], FollowUpMode::Queue)
        .unwrap();
    first.finish.send(Finish::Fail).unwrap();
    wait_status(&events, id, SessionStatus::Failed);
    let queue = runtime.list_queued_prompts(id);
    let updates = runtime.subscribe();
    let reclaim = runtime
        .remove_queued_prompt_deferred(id, &queue[0].id)
        .unwrap();
    assert!(
        matches!(updates.try_recv(),Ok(RuntimeEvent::QueueUpdated{queued,..}) if queued==queue[1..])
    );
    runtime.resume_queued_prompt(id).unwrap().unwrap();
    let next = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(next.request.prompt, "next");
    assert!(queue[0].images[0].path.exists());
    reclaim();
    assert!(!queue[0].images[0].path.exists());
    next.finish.send(Finish::Success).unwrap();
    wait_status(&events, id, SessionStatus::Completed);
}

#[test]
fn deletion_events_precede_blocked_attachment_maintenance() {
    for workspace in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (runtime, session, calls) = attachment_runtime(root.path());
        let image = completed_attachment(&runtime, &session, &calls);
        let events = runtime.subscribe();
        let lock = runtime.inner.attachments.maintenance().unwrap();
        let worker = runtime.clone();
        let target = session.clone();
        let deletion = thread::spawn(move || {
            if workspace {
                worker.remove_workspace(&target.workspace_id)
            } else {
                worker.delete_session(&target.id)
            }
        });
        let event = events.recv_timeout(WAIT).unwrap();
        if workspace {
            assert!(matches!(event, RuntimeEvent::WorkspaceChanged));
        } else {
            assert!(matches!(event,RuntimeEvent::SessionDeleted(id) if id==session.id));
        }
        assert!(runtime.get_session(&session.id).unwrap().is_none());
        assert!(!deletion.is_finished() && image.path.exists());
        drop(lock);
        deletion.join().unwrap().unwrap();
        assert!(!image.path.exists());
    }
}

#[test]
fn session_env_provider_can_reenter_runtime_and_fail_without_starting_runner() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let events = runtime.subscribe();
    let reader = runtime.clone();
    runtime.set_runner_env_provider(Some(Arc::new(move |id| {
        assert!(reader.get_session(id).unwrap().is_some());
        Err("无法生成会话配置".into())
    })));
    runtime.send_prompt(&session.id, "user", "hi").unwrap();
    wait_status(&events, &session.id, SessionStatus::Failed);
    assert!(calls.try_recv().is_err());
    assert!(
        matches!(&runtime.list_session_events(&session.id).unwrap().last().unwrap().kind,
        SessionEventKind::Failed {message} if message.contains("无法生成会话配置"))
    );
    runtime.set_runner_env_provider(None);
    runtime.remove_workspace(&workspace.id).unwrap();
    next_event(
        &events,
        |event| matches!(event, RuntimeEvent::SessionDeleted(id) if id == &session.id),
    );
}

#[test]
fn session_revocation_runs_synchronously_after_deletion_outside_the_state_lock() {
    let (runtime, _) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let create = || create_session(&runtime, &workspace.id, SessionOrigin::Local).id;
    let (a, b, c) = (create(), create(), create());
    let state = Arc::downgrade(&runtime.inner);
    let (tx, rx) = mpsc::channel();
    runtime.set_runner_session_revoker(Some(Arc::new(move |id| {
        let inner = state.upgrade().unwrap();
        let guard = inner.state.try_lock().expect("撤销回调不能持有全局状态锁");
        assert!(guard.store.get_session(id).unwrap().is_none());
        tx.send(id.to_owned()).unwrap();
    })));
    runtime.delete_session(&a).unwrap();
    assert_eq!(rx.try_recv().unwrap(), a);
    assert!(runtime.delete_session(&a).is_err());
    assert!(rx.try_recv().is_err());
    runtime.remove_workspace(&workspace.id).unwrap();
    assert_eq!(rx.try_iter().collect::<HashSet<_>>(), HashSet::from([b, c]));
}

#[test]
fn runner_plan_is_persisted_once_per_change_before_cancel_or_failure() {
    let (rt, calls) = runtime();
    let dir = tempfile::tempdir().unwrap();
    let ws = rt.add_workspace(dir.path(), AccessMode::ReadOnly).unwrap();
    let session = create_session(&rt, &ws.id, SessionOrigin::Local);
    let events = rt.subscribe();
    for status in [SessionStatus::Failed, SessionStatus::Cancelled] {
        let id = rt.send_prompt(&session.id, "你", "计划测试").unwrap();
        let call = calls.recv_timeout(WAIT).unwrap();
        if status == SessionStatus::Failed {
            call.finish.send(Finish::Fail).unwrap();
        } else {
            assert!(rt.cancel_request(&id));
        }
        wait_status(&events, &session.id, status);
        let sizes = rt
            .list_session_events(&session.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.request_id.as_ref() == Some(&id))
            .filter_map(|e| match e.kind {
                SessionEventKind::Plan { entries } => Some(entries.len()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(sizes, [1, 0]);
    }
}

#[test]
fn activity_is_throttled_per_request_and_never_persisted() {
    let (runtime, calls) = runtime();
    let directory = tempfile::tempdir().unwrap();
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = create_session(&runtime, &workspace.id, SessionOrigin::Local);
    let sid = &session.id;
    let request = runtime.send_prompt(sid, "本地", "查看进展").unwrap();
    let call = calls.recv_timeout(WAIT).unwrap();
    let runner = runtime.runner("mock").unwrap();
    let events = runtime.subscribe();
    let emit = |event| {
        runtime
            .on_runner_event(&runner, sid, &request, event)
            .unwrap()
    };
    let advance = |seconds| {
        let mut state = runtime.inner.state.lock().unwrap();
        let timing = &mut state.active.get_mut(sid).unwrap().timing;
        timing.last_activity = Some(Instant::now() - Duration::from_secs(seconds));
    };
    let before = runtime.list_session_events(sid).unwrap();
    emit(RunnerEvent::Activity);
    assert!(events.try_recv().is_err(), "普通进展已刷新节流窗口");
    advance(4);
    emit(RunnerEvent::Activity);
    assert!(events.try_recv().is_err());
    advance(5);
    for _ in 0..3 {
        emit(RunnerEvent::Activity);
    }
    assert!(
        matches!(events.try_recv().unwrap(),RuntimeEvent::SessionActivity{session_id,request_id} if session_id==*sid && request_id==request)
    );
    assert!(events.try_recv().is_err());
    advance(5);
    emit(RunnerEvent::UsageUpdated(Box::default()));
    emit(RunnerEvent::Activity);
    assert!(matches!(
        events.try_recv().unwrap(),
        RuntimeEvent::UsageUpdated { .. }
    ));
    assert!(events.try_recv().is_err());
    assert_eq!(runtime.list_session_events(sid).unwrap(), before);
    let plan = || RunnerEvent::Progress(SessionEventKind::Plan { entries: vec![] });
    emit(plan());
    assert!(matches!(
        events.try_recv().unwrap(),
        RuntimeEvent::SessionEventAppended(_)
    ));
    advance(5);
    emit(plan());
    assert!(matches!(
        events.try_recv().unwrap(),
        RuntimeEvent::SessionActivity { .. }
    ));
    assert_eq!(
        runtime.list_session_events(sid).unwrap().len(),
        before.len() + 1
    );
    call.finish.send(Finish::Success).unwrap();
    wait_status(&events, sid, SessionStatus::Completed);
}
