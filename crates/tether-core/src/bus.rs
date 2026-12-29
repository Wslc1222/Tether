use crate::{
    PendingApproval, PendingUserQuestion, PermissionMode, QueuedPrompt, RunnerInfo, Session,
    SessionEvent,
};
use serde::Serialize;
use std::sync::{mpsc, Mutex};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuntimeEvent {
    SessionUpserted(Session),
    SessionUnreadUpdated {
        session_id: String,
        unread: bool,
    },
    UsageUpdated {
        session_id: String,
        usage: crate::SessionUsage,
    },
    AccountUpdated(crate::RunnerAccountInfo),
    SessionDeleted(String),
    SessionEventAppended(SessionEvent),
    SessionActivity {
        session_id: String,
        request_id: String,
    },
    WorkspaceChanged,
    PermissionModeUpdated {
        mode: PermissionMode,
    },
    TitleGenerationConfigUpdated {
        config: crate::TitleGenerationConfig,
    },
    RunnerListUpdated(Vec<RunnerInfo>),
    QueueUpdated {
        session_id: String,
        queued: Vec<QueuedPrompt>,
    },
    QueueStartFailed {
        session_id: String,
        message: String,
    },
    QuestionUpdated {
        session_id: String,
        question: Option<PendingUserQuestion>,
    },
    ApprovalUpdated {
        session_id: String,
        approval: Option<PendingApproval>,
    },
    RequestPersistenceFailed {
        session_id: String,
        request_id: String,
        message: String,
    },
}

/// 每个订阅者独立接收订阅之后发布的事件。历史事件可从 SQLite 读取。
#[derive(Default)]
pub struct EventBus {
    subscribers: Mutex<Vec<mpsc::Sender<RuntimeEvent>>>,
}

impl EventBus {
    pub fn subscribe(&self) -> mpsc::Receiver<RuntimeEvent> {
        let (sender, receiver) = mpsc::channel();
        self.subscribers.lock().unwrap().push(sender);
        receiver
    }

    pub(crate) fn publish(&self, event: RuntimeEvent) {
        self.subscribers
            .lock()
            .unwrap()
            .retain(|sender| sender.send(event.clone()).is_ok());
    }
}
