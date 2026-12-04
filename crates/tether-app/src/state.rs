use std::collections::{BTreeMap, HashSet};

use tether_core::{
    is_brain_prompt_sender, ImageAttachment, PendingApproval, PendingUserQuestion, QueuedPrompt,
    RunnerBrand, RunnerInfo, RuntimeError, RuntimeEvent, Session, SessionEvent, SessionEventKind,
    SessionOrigin, SessionStatus, TetherRuntime, Workspace, WorkspaceGroup,
};

use crate::icons::register_runner_icon;

#[cfg(test)]
mod tests;

#[derive(Default)]
struct Timeline {
    events: Vec<SessionEvent>,
    seen: HashSet<String>,
}

impl Timeline {
    fn append(&mut self, event: SessionEvent) -> bool {
        // 首次查看时，数据库快照可能已经包含了队列中尚未处理的事件。
        if !self.seen.insert(event.id.clone()) {
            return false;
        }
        if let Some(last) = self
            .events
            .last_mut()
            .filter(|last| event.request_id.is_some() && last.request_id == event.request_id)
        {
            match (&mut last.kind, &event.kind) {
                (
                    SessionEventKind::AssistantDelta { text },
                    SessionEventKind::AssistantDelta { text: delta },
                )
                | (
                    SessionEventKind::ThoughtDelta { text },
                    SessionEventKind::ThoughtDelta { text: delta },
                ) => {
                    text.push_str(delta);
                    return true;
                }
                _ => {}
            }
        }
        if let (
            Some(request_id),
            SessionEventKind::ToolCall {
                tool_name,
                summary,
                ok: Some(ok),
            },
        ) = (&event.request_id, &event.kind)
        {
            let pending = self
                .events
                .iter_mut()
                .rev()
                .filter(|row| row.request_id.as_ref() == Some(request_id))
                .find_map(|row| match &mut row.kind {
                    SessionEventKind::ToolCall {
                        tool_name: name,
                        summary: result,
                        ok: pending @ None,
                    } if name == tool_name && result == summary => Some(pending),
                    _ => None,
                });
            if let Some(pending) = pending {
                *pending = Some(*ok);
                return true;
            }
        }
        self.events.push(event);
        true
    }
}

pub(crate) struct SessionTimeline {
    pub(crate) session: Session,
    pub(crate) queued: Vec<QueuedPrompt>,
    pub(crate) pending_question: Option<PendingUserQuestion>,
    pub(crate) pending_approval: Option<PendingApproval>,
    pub(crate) stopping: bool,
    pub(crate) save_error: Option<String>,
    timeline: Option<Timeline>,
}

impl SessionTimeline {
    fn new(session: Session) -> Self {
        Self {
            session,
            queued: Vec::new(),
            pending_question: None,
            pending_approval: None,
            stopping: false,
            save_error: None,
            timeline: None,
        }
    }

    pub(crate) fn events(&self) -> &[SessionEvent] {
        self.timeline
            .as_ref()
            .map_or(&[], |timeline| &timeline.events)
    }
}

#[derive(Default)]
pub(crate) struct ConsoleState {
    pub(crate) workspaces: Vec<Workspace>,
    pub(crate) workspace_groups: Vec<WorkspaceGroup>,
    pub(crate) sessions: Vec<SessionTimeline>,
    pub(crate) runners: Vec<RunnerInfo>,
    pub(crate) runner_brands: BTreeMap<String, RunnerBrand>,
    pub(crate) detecting: bool,
    selected_session: Option<String>,
}

impl ConsoleState {
    pub(crate) fn load(runtime: &TetherRuntime) -> Result<Self, RuntimeError> {
        let mut pending_questions = runtime.pending_questions();
        let mut pending_approvals = runtime.pending_approvals();
        let mut state = Self {
            workspaces: runtime.list_workspaces()?,
            workspace_groups: runtime.list_workspace_groups()?,
            sessions: runtime
                .list_sessions()?
                .into_iter()
                .map(|session| {
                    let queued = runtime.list_queued_prompts(&session.id);
                    SessionTimeline {
                        queued,
                        pending_question: pending_questions.remove(&session.id),
                        pending_approval: pending_approvals.remove(&session.id),
                        ..SessionTimeline::new(session)
                    }
                })
                .collect(),
            runner_brands: runtime.runner_brands(),
            ..Self::default()
        };
        for (id, brand) in &state.runner_brands {
            register_runner_icon(id, &brand.icon_svg);
        }
        if let Some(first_id) = state.sessions.first().map(|row| row.session.id.clone()) {
            // 启动时由桌面根据未读状态决定初始阅读位置。
            state.sessions[0].session.unread = state.select(runtime, &first_id)?;
        }
        Ok(state)
    }

    pub(crate) fn runner_brand(&self, runner_id: &str) -> Option<&RunnerBrand> {
        self.runner_brands.get(runner_id)
    }

    pub(crate) fn runner_display_name<'a>(&'a self, runner_id: &'a str) -> &'a str {
        self.runners
            .iter()
            .find(|runner| runner.id == runner_id)
            .map_or(runner_id, |runner| runner.display_name.as_str())
    }

    pub(crate) fn active(&self) -> Option<&SessionTimeline> {
        let id = self.selected_session.as_deref()?;
        self.sessions.iter().find(|row| row.session.id == id)
    }

    pub(crate) fn active_mut(&mut self) -> Option<&mut SessionTimeline> {
        let id = self.selected_session.as_deref()?;
        self.sessions.iter_mut().find(|row| row.session.id == id)
    }

    pub(crate) fn clear_selection(&mut self) {
        self.selected_session = None;
    }

    pub(crate) fn select_created(&mut self, session: Session) {
        self.selected_session = Some(session.id.clone());
        let mut row = SessionTimeline::new(session);
        row.timeline = Some(Timeline::default());
        self.sessions.insert(0, row);
    }

    /// 加载并选中会话，返回选中前的未读状态。
    pub(crate) fn select(
        &mut self,
        runtime: &TetherRuntime,
        id: &str,
    ) -> Result<bool, RuntimeError> {
        let index = if let Some(index) = self.sessions.iter().position(|row| row.session.id == id) {
            index
        } else {
            // 通知可能先于运行时事件到达，直接补齐目标会话及其工作区。
            let session = runtime
                .get_session(id)?
                .ok_or_else(|| RuntimeError::SessionNotFound(id.into()))?;
            if !self
                .workspaces
                .iter()
                .any(|workspace| workspace.id == session.workspace_id)
            {
                self.workspaces = runtime.list_workspaces()?;
                self.workspace_groups = runtime.list_workspace_groups()?;
            }
            self.sessions.insert(
                0,
                SessionTimeline {
                    queued: runtime.list_queued_prompts(id),
                    pending_question: runtime.pending_question(id),
                    ..SessionTimeline::new(session)
                },
            );
            0
        };
        let row = &mut self.sessions[index];
        if row.timeline.is_none() {
            let mut timeline = Timeline::default();
            for event in runtime.list_session_events(id)? {
                timeline.append(event);
            }
            row.timeline = Some(timeline);
        }
        self.selected_session = Some(id.into());
        Ok(std::mem::take(&mut row.session.unread))
    }

    pub(crate) fn upsert_session(&mut self, mut session: Session) {
        if let Some(row) = self
            .sessions
            .iter_mut()
            .find(|row| row.session.id == session.id)
        {
            // 未读取决于窗口当前显示的会话，运行时快照只更新会话数据。
            session.unread = row.session.unread;
            session.updated_at_ms = session.updated_at_ms.max(row.session.updated_at_ms);
            session.last_attention_at_ms = session
                .last_attention_at_ms
                .max(row.session.last_attention_at_ms);
            session.has_brain_prompt |= row.session.has_brain_prompt;
            if session.status != SessionStatus::Running {
                row.stopping = false;
            }
            row.session = session;
        } else {
            self.sessions.insert(0, SessionTimeline::new(session));
        }
    }

    pub(crate) fn submit_prompt_with_images(
        &mut self,
        runtime: &TetherRuntime,
        text: &str,
        images: &mut Vec<ImageAttachment>,
    ) -> Result<bool, RuntimeError> {
        let Some(row) = self.active_mut() else {
            return Ok(false);
        };
        if row.session.status == SessionStatus::Running
            || (text.trim().is_empty() && images.is_empty())
        {
            return Ok(false);
        }
        runtime.send_prompt_with_images(&row.session.id, "你", text, images.clone())?;
        images.clear();
        row.session.status = SessionStatus::Running;
        row.save_error = None;
        Ok(true)
    }

    /// 应用运行时事件。返回值表示当前可见的时间线是否有新内容。
    pub(crate) fn apply_event(
        &mut self,
        runtime: &TetherRuntime,
        event: RuntimeEvent,
        conversation_visible: bool,
    ) -> Result<bool, RuntimeError> {
        match event {
            RuntimeEvent::PermissionModeUpdated { .. } => {}
            RuntimeEvent::RunnerListUpdated(runners) => {
                for runner in &runners {
                    if let Some(brand) = &runner.brand {
                        register_runner_icon(&runner.id, &brand.icon_svg);
                        self.runner_brands.insert(runner.id.clone(), brand.clone());
                    }
                }
                self.runners = runners;
                self.detecting = false;
            }
            RuntimeEvent::WorkspaceChanged => {
                self.workspaces = runtime.list_workspaces()?;
                self.workspace_groups = runtime.list_workspace_groups()?;
                self.sessions.retain(|row| {
                    self.workspaces
                        .iter()
                        .any(|workspace| workspace.id == row.session.workspace_id)
                });
                if self.active().is_none() {
                    self.selected_session = None;
                }
            }
            RuntimeEvent::SessionUpserted(session) => {
                if self
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.id == session.workspace_id)
                {
                    self.upsert_session(session);
                }
            }
            RuntimeEvent::SessionDeleted(id) => {
                self.sessions.retain(|row| row.session.id != id);
                if self.selected_session.as_deref() == Some(&id) {
                    self.clear_selection();
                }
            }
            RuntimeEvent::QueueUpdated { session_id, queued } => {
                if let Some(row) = self
                    .sessions
                    .iter_mut()
                    .find(|row| row.session.id == session_id)
                {
                    row.queued = queued;
                }
            }
            RuntimeEvent::QueueStartFailed { .. }
            | RuntimeEvent::UsageUpdated { .. }
            | RuntimeEvent::AccountUpdated(_) => {}
            RuntimeEvent::QuestionUpdated {
                session_id,
                question,
            } => {
                let visible =
                    conversation_visible && self.selected_session.as_deref() == Some(&session_id);
                if let Some(row) = self
                    .sessions
                    .iter_mut()
                    .find(|row| row.session.id == session_id)
                {
                    row.session.unread |= question.is_some() && !visible;
                    row.pending_question = question;
                }
            }
            RuntimeEvent::ApprovalUpdated {
                session_id,
                approval,
            } => {
                let visible =
                    conversation_visible && self.selected_session.as_deref() == Some(&session_id);
                if let Some(row) = self
                    .sessions
                    .iter_mut()
                    .find(|row| row.session.id == session_id)
                {
                    row.session.unread |= approval.is_some() && !visible;
                    row.pending_approval = approval;
                }
            }
            RuntimeEvent::SessionEventAppended(event) => {
                let visible = conversation_visible
                    && self.selected_session.as_deref() == Some(&event.session_id);
                if let Some(row) = self
                    .sessions
                    .iter_mut()
                    .find(|row| row.session.id == event.session_id)
                {
                    let timestamp = event.timestamp_ms;
                    let terminal = matches!(
                        event.kind,
                        SessionEventKind::Completed { .. }
                            | SessionEventKind::Failed { .. }
                            | SessionEventKind::Cancelled
                    );
                    let is_prompt = if let SessionEventKind::Prompt { sender, .. } = &event.kind {
                        row.session.has_brain_prompt |= is_brain_prompt_sender(sender);
                        true
                    } else {
                        false
                    };
                    if row
                        .timeline
                        .as_mut()
                        .is_some_and(|timeline| !timeline.append(event))
                    {
                        return Ok(false);
                    }
                    if terminal {
                        row.session.updated_at_ms = row.session.updated_at_ms.max(timestamp);
                    }
                    row.session.unread = !visible;
                    if is_prompt {
                        row.save_error = None;
                    }
                    return Ok(visible);
                }
            }
            RuntimeEvent::RequestPersistenceFailed {
                session_id,
                message,
                ..
            } => {
                let visible =
                    conversation_visible && self.selected_session.as_deref() == Some(&session_id);
                if let Some(row) = self
                    .sessions
                    .iter_mut()
                    .find(|row| row.session.id == session_id)
                {
                    row.session.status = SessionStatus::Failed;
                    row.session.unread = !visible;
                    row.stopping = false;
                    row.save_error = Some(message);
                    return Ok(visible);
                }
            }
        }
        Ok(false)
    }
}

pub(crate) fn origin_label(origin: &SessionOrigin) -> String {
    match origin {
        SessionOrigin::Local => "本地".into(),
        SessionOrigin::Brain { brain_id } => {
            let mut chars = brain_id.chars();
            chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .chain(chars)
                .collect()
        }
    }
}
