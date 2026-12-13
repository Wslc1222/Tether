use std::{
    sync::{mpsc, Arc},
    time::Duration,
};

use gpui_kit::{Bounds, Quad, ScaledPixels};
use tether_core::{
    AccessMode, AgentRunner, CancellationToken, PendingUserQuestion, RunnerControl, RunnerError,
    RunnerEvent, RunnerInfo, RunnerOutcome, RunnerQuestionRequest, RunnerRequest, RuntimeEvent,
    Session, SessionOrigin, SqliteStore, TetherRuntime, UserQuestion, UserQuestionResponse,
};

pub(crate) const WAIT: Duration = Duration::from_secs(3);

// GPUI 将圆角矩形拆成中心和边缘分片，每片都有独立的裁切范围。
pub(crate) fn painted_bounds<'a>(
    quads: impl Iterator<Item = &'a Quad>,
) -> Option<Bounds<ScaledPixels>> {
    quads
        .map(|quad| quad.bounds.intersect(&quad.content_mask.bounds))
        .filter(|bounds| !bounds.is_empty())
        .reduce(|a, b| a.union(&b))
}

struct QuestionRunner {
    questions: Vec<UserQuestion>,
    answers: mpsc::Sender<UserQuestionResponse>,
}

impl AgentRunner for QuestionRunner {
    fn id(&self) -> &'static str {
        "question-test"
    }

    fn detect(&self) -> RunnerInfo {
        RunnerInfo {
            id: self.id().into(),
            display_name: "测试执行器".into(),
            binary_path: None,
            available: true,
            detected_models: Vec::new(),
            thinking_levels: Vec::new(),
            default_model: None,
            default_thinking_level: None,
            model_thinking_levels: Default::default(),
            supports_images: false,
            supports_steer: false,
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
        _: RunnerRequest,
        control: &RunnerControl,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        let question_id = "question";
        let answer = control.register_question(question_id);
        emit(RunnerEvent::QuestionRequested(RunnerQuestionRequest {
            question_id: question_id.into(),
            message: None,
            questions: self.questions.clone(),
        }))?;
        if let Ok(answer) = answer.recv_timeout(Duration::from_secs(15)) {
            let _ = self.answers.send(answer);
        }
        Ok(RunnerOutcome::Completed {
            summary: "完成".into(),
            changed_files: Vec::new(),
        })
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}

pub(crate) struct QuestionFixture {
    pub(crate) runtime: Arc<TetherRuntime>,
    pub(crate) session: Session,
    pub(crate) pending: PendingUserQuestion,
    pub(crate) events: mpsc::Receiver<RuntimeEvent>,
    pub(crate) answers: mpsc::Receiver<UserQuestionResponse>,
    _directory: tempfile::TempDir,
}

impl QuestionFixture {
    pub(crate) fn start(questions: Vec<UserQuestion>) -> Self {
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let directory = tempfile::tempdir().unwrap();
        let workspace = runtime
            .add_workspace(directory.path(), AccessMode::ReadOnly)
            .unwrap();
        let (sender, answers) = mpsc::channel();
        let runner = Arc::new(QuestionRunner {
            questions,
            answers: sender,
        });
        let runner_id = runner.id();
        runtime.register_runner(runner.clone());
        let session = runtime
            .create_session(
                &workspace.id,
                runner_id,
                SessionOrigin::Local,
                "测试会话",
                None,
                None,
            )
            .unwrap();
        let events = runtime.subscribe();
        runtime.send_prompt(&session.id, "你", "开始").unwrap();
        let pending = loop {
            if let RuntimeEvent::QuestionUpdated {
                question: Some(question),
                ..
            } = events.recv_timeout(WAIT).unwrap()
            {
                break question;
            }
        };
        Self {
            runtime,
            session,
            pending,
            events,
            answers,
            _directory: directory,
        }
    }
}
