use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

use tether_core::{
    is_bot_prompt_sender, ImageAttachment, PendingApproval, PendingUserQuestion, QueuedPrompt,
    RunnerBrand, RunnerInfo, RuntimeError, RuntimeEvent, Session, SessionEvent, SessionEventKind,
    SessionOrigin, SessionStatus, StoreError, TetherRuntime, TitleGenerationConfig, Workspace,
    WorkspaceGroup,
};

use crate::icons::register_runner_icon;

#[cfg(test)]
mod tests;

const RECENT_TIMELINES: usize = 8;
const TIMELINE_BUDGET: usize = 96 << 20;

#[derive(Default)]
struct Timeline {
    events: Vec<SessionEvent>,
    last_live_id: Option<String>,
    snapshot_tail: Option<String>,
    replaying_snapshot: bool,
    dirty_from: Cell<Option<usize>>,
    estimated_bytes: Cell<Option<usize>>,
}

impl Timeline {
    fn append(&mut self, event: SessionEvent) -> bool {
        if self.last_live_id.as_ref() == Some(&event.id) {
            return false;
        }
        self.last_live_id = Some(event.id.clone());
        self.merge(event);
        true
    }

    fn snapshot_contains(
        &mut self,
        runtime: &TetherRuntime,
        event: &SessionEvent,
    ) -> Result<bool, RuntimeError> {
        let Some(tail) = &self.snapshot_tail else {
            return Ok(false);
        };
        if tail == &event.id {
            self.last_live_id = self.snapshot_tail.take();
            return Ok(true);
        }
        if self.replaying_snapshot {
            return Ok(true);
        }
        // 内核在同一把存储锁内按 SQLite 顺序写入并广播。首次收到的
        // 会话事件要么在快照里，要么紧跟其尾部，无需保留所有分片 ID。
        match runtime.list_session_events_page(&event.session_id, Some(&event.id), 1) {
            Ok(previous) if previous.events.last().is_none_or(|event| &event.id != tail) => {
                self.replaying_snapshot = true;
                Ok(true)
            }
            Ok(_) | Err(RuntimeError::Storage(StoreError::SessionEventCursorNotFound { .. })) => {
                self.snapshot_tail = None;
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn merge_delta(last: &mut SessionEvent, event: &SessionEvent) -> bool {
        if event.request_id.is_none() || last.request_id != event.request_id {
            return false;
        }
        use SessionEventKind::{AssistantDelta, ThoughtDelta};
        match (&mut last.kind, &event.kind) {
            (AssistantDelta { text }, AssistantDelta { text: delta })
            | (ThoughtDelta { text }, ThoughtDelta { text: delta }) => {
                text.push_str(delta);
                true
            }
            _ => false,
        }
    }

    fn merge(&mut self, event: SessionEvent) {
        let len = self.events.len();
        if self
            .events
            .last_mut()
            .is_some_and(|last| Self::merge_delta(last, &event))
        {
            self.mark_dirty(len - 1);
            return;
        }
        if event.request_id.is_some()
            && matches!(
                event.kind,
                SessionEventKind::Plan { .. } | SessionEventKind::ToolCall { .. }
            )
        {
            for (index, row) in self.events.iter_mut().enumerate().rev() {
                if row.request_id != event.request_id {
                    continue;
                }
                let matches = match (&row.kind, &event.kind) {
                    // 计划按插话分段，工具完成快照仍需回写到起始段。
                    (SessionEventKind::Prompt { .. }, SessionEventKind::Plan { .. }) => break,
                    (SessionEventKind::Plan { .. }, SessionEventKind::Plan { .. }) => true,
                    (
                        SessionEventKind::ToolCall {
                            call_id: a,
                            tool_name: an,
                            summary: at,
                            ok: ao,
                            ..
                        },
                        SessionEventKind::ToolCall {
                            call_id: b,
                            tool_name: bn,
                            summary: bt,
                            ok: bo,
                            ..
                        },
                    ) => {
                        match (
                            a.as_deref().unwrap_or_default(),
                            b.as_deref().unwrap_or_default(),
                        ) {
                            ("", "") => ao.is_none() && bo.is_some() && an == bn && at == bt,
                            (left, right) => left == right,
                        }
                    }
                    _ => false,
                };
                if !matches {
                    continue;
                }
                if matches!(row.kind, SessionEventKind::ToolCall { ok: Some(_), .. })
                    && matches!(event.kind, SessionEventKind::ToolCall { ok: None, .. })
                {
                    return;
                }
                row.kind = event.kind;
                self.mark_dirty(index);
                return;
            }
        }
        self.events.push(event);
        self.mark_dirty(len);
    }

    fn mark_dirty(&self, index: usize) {
        self.estimated_bytes.set(None);
        self.dirty_from.set(Some(
            self.dirty_from
                .get()
                .map_or(index, |first| first.min(index)),
        ));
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
    last_visit: u64,
}

impl Timeline {
    fn load(runtime: &TetherRuntime, session_id: &str) -> Result<Self, RuntimeError> {
        // 存储按 before_id 从尾部翻页。页内先合并连续分片，最后正序处理跨页
        // 增量、计划和工具完成回写，保留未合并的快照尾 ID 供实时流去重。
        let mut timeline = Self::default();
        let mut pages = Vec::new();
        let mut before = None;
        loop {
            let mut page = runtime.list_session_events_page(session_id, before.as_deref(), 200)?;
            if before.is_none() {
                timeline.snapshot_tail = page.events.last().map(|event| event.id.clone());
            }
            page.events
                .dedup_by(|next, last| Self::merge_delta(last, next));
            page.events.shrink_to_fit();
            before = page.events.first().map(|event| event.id.clone());
            pages.push(page.events);
            if !page.has_older {
                break;
            }
        }
        for event in pages.into_iter().rev().flatten() {
            timeline.merge(event);
        }
        timeline.events.shrink_to_fit();
        for event in &mut timeline.events {
            if let SessionEventKind::AssistantDelta { text }
            | SessionEventKind::ThoughtDelta { text } = &mut event.kind
            {
                text.shrink_to_fit();
            }
        }
        Ok(timeline)
    }

    // 仅在淘汰时统计实际分配容量。未发生变更的时间线复用上次统计。
    fn bytes(&self) -> usize {
        use tether_core::ToolCallContent;
        if let Some(bytes) = self.estimated_bytes.get() {
            return bytes;
        }
        let optional = |s: &Option<String>| s.as_ref().map_or(0, String::capacity);
        let mut bytes = self.events.capacity() * size_of::<SessionEvent>()
            + optional(&self.snapshot_tail)
            + optional(&self.last_live_id);
        for event in &self.events {
            bytes +=
                event.id.capacity() + event.session_id.capacity() + optional(&event.request_id);
            bytes += match &event.kind {
                SessionEventKind::AssistantDelta { text }
                | SessionEventKind::ThoughtDelta { text } => text.capacity(),
                SessionEventKind::Prompt {
                    sender,
                    text,
                    images,
                } => {
                    sender.capacity()
                        + text.capacity()
                        + images.capacity() * size_of::<ImageAttachment>()
                        + images
                            .iter()
                            .map(|image| {
                                image.path.capacity()
                                    + image.mime_type.capacity()
                                    + optional(&image.name)
                            })
                            .sum::<usize>()
                }
                SessionEventKind::ToolCall {
                    tool_name,
                    summary,
                    call_id,
                    locations,
                    content,
                    ..
                } => {
                    tool_name.capacity()
                        + summary.capacity()
                        + optional(call_id)
                        + locations.capacity() * size_of::<tether_core::ToolLocation>()
                        + locations
                            .iter()
                            .map(|loc| loc.path.capacity())
                            .sum::<usize>()
                        + content.capacity() * size_of::<ToolCallContent>()
                        + content
                            .iter()
                            .map(|part| match part {
                                ToolCallContent::Text { text, .. } => text.capacity(),
                                ToolCallContent::Diff {
                                    path,
                                    old_text,
                                    new_text,
                                    patch,
                                    ..
                                } => {
                                    path.capacity()
                                        + optional(old_text)
                                        + optional(new_text)
                                        + optional(patch)
                                }
                                ToolCallContent::Terminal {
                                    command, output, ..
                                } => optional(command) + output.capacity(),
                            })
                            .sum::<usize>()
                }
                SessionEventKind::Plan { entries } => {
                    entries.capacity() * size_of::<tether_core::PlanEntry>()
                        + entries
                            .iter()
                            .map(|entry| entry.content.capacity())
                            .sum::<usize>()
                }
                SessionEventKind::Completed {
                    summary,
                    changed_files,
                } => {
                    summary.capacity()
                        + changed_files.capacity() * size_of::<String>()
                        + changed_files.iter().map(String::capacity).sum::<usize>()
                }
                SessionEventKind::Failed { message } => message.capacity(),
                SessionEventKind::Cancelled => 0,
            };
        }
        self.estimated_bytes.set(Some(bytes));
        bytes
    }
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
            last_visit: 0,
        }
    }

    pub(crate) fn events(&self) -> &[SessionEvent] {
        self.timeline
            .as_ref()
            .map_or(&[], |timeline| &timeline.events)
    }
    pub(crate) fn take_timeline_change(&self) -> Option<usize> {
        self.timeline.as_ref()?.dirty_from.take()
    }
}

#[derive(Default)]
pub(crate) struct ConsoleState {
    pub(crate) workspaces: Vec<Workspace>,
    pub(crate) workspace_groups: Vec<WorkspaceGroup>,
    pub(crate) sessions: Vec<SessionTimeline>,
    pub(crate) runners: Vec<RunnerInfo>,
    pub(crate) title_generation: TitleGenerationConfig,
    pub(crate) runner_brands: BTreeMap<String, RunnerBrand>,
    pub(crate) detecting: bool,
    selected_session: Option<String>,
    referenced_sessions: BTreeSet<String>,
    visit: u64,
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
            title_generation: runtime.title_generation_config(),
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
        self.trim_timelines();
    }

    pub(crate) fn select_created(&mut self, session: Session) {
        self.selected_session = Some(session.id.clone());
        let mut row = SessionTimeline::new(session);
        row.timeline = Some(Timeline::default());
        self.visit += 1;
        row.last_visit = self.visit;
        self.sessions.insert(0, row);
        self.trim_timelines();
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
                    pending_approval: runtime.pending_approval(id),
                    ..SessionTimeline::new(session)
                },
            );
            0
        };
        let row = &mut self.sessions[index];
        if row.timeline.is_none() {
            row.timeline = Some(Timeline::load(runtime, id)?);
        }
        self.selected_session = Some(id.into());
        self.visit += 1;
        row.last_visit = self.visit;
        let unread = std::mem::take(&mut row.session.unread);
        self.trim_timelines();
        Ok(unread)
    }

    pub(crate) fn prepare_referenced_timelines(
        &mut self,
        runtime: &TetherRuntime,
        mut sessions: BTreeSet<String>,
    ) {
        sessions.retain(|id| self.sessions.iter().any(|row| &row.session.id == id));
        if self.referenced_sessions == sessions {
            return;
        }
        for row in &mut self.sessions {
            if sessions.contains(&row.session.id)
                && !self.referenced_sessions.contains(&row.session.id)
            {
                if row.timeline.is_none() {
                    row.timeline = Timeline::load(runtime, &row.session.id)
                        .map_err(|error| {
                            eprintln!("加载插件引用的会话 {} 失败：{error}", row.session.id)
                        })
                        .ok();
                }
                self.visit += 1;
                row.last_visit = self.visit;
            }
        }
        self.referenced_sessions = sessions;
        self.trim_timelines();
    }

    fn trim_timelines(&mut self) {
        self.trim_to_budget(TIMELINE_BUDGET);
    }

    fn trim_to_budget(&mut self, budget: usize) {
        let mut bytes = 0;
        let mut recent = Vec::new();
        for row in &mut self.sessions {
            let Some(timeline) = &row.timeline else {
                continue;
            };
            let size = timeline.bytes();
            bytes += size;
            if self.selected_session.as_ref() != Some(&row.session.id)
                && !self.referenced_sessions.contains(&row.session.id)
                && row.session.status != SessionStatus::Running
                && row.pending_question.is_none()
                && row.pending_approval.is_none()
                && row.save_error.is_none()
            {
                recent.push((row, size));
            }
        }
        if recent.len() <= RECENT_TIMELINES && bytes <= budget {
            return;
        }
        recent.sort_unstable_by_key(|(row, _)| std::cmp::Reverse(row.last_visit));
        while recent.len() > RECENT_TIMELINES || bytes > budget {
            let Some((row, size)) = recent.pop() else {
                break;
            };
            row.timeline = None;
            bytes -= size;
        }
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
            session.has_bot_prompt |= row.session.has_bot_prompt;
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

    #[cfg(test)]
    pub(crate) fn apply_event(
        &mut self,
        runtime: &TetherRuntime,
        event: RuntimeEvent,
        conversation_visible: bool,
    ) -> Result<bool, RuntimeError> {
        self.apply_window_event(runtime, event, conversation_visible, true)
    }

    /// 应用运行时事件。返回值表示界面使用的状态是否发生变化。
    pub(crate) fn apply_window_event(
        &mut self,
        runtime: &TetherRuntime,
        event: RuntimeEvent,
        conversation_visible: bool,
        app_active: bool,
    ) -> Result<bool, RuntimeError> {
        match event {
            RuntimeEvent::TitleGenerationConfigUpdated { config } => {
                let changed = self.title_generation != config;
                self.title_generation = config;
                return Ok(changed);
            }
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
                return Ok(true);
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
                return Ok(true);
            }
            RuntimeEvent::SessionUpserted(session) => {
                if self
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.id == session.workspace_id)
                {
                    let changed = self
                        .sessions
                        .iter()
                        .find(|row| row.session.id == session.id)
                        .is_none_or(|row| {
                            let old = &row.session;
                            old.title != session.title
                                || old.title_customized != session.title_customized
                                || old.workspace_id != session.workspace_id
                                || old.runner_id != session.runner_id
                                || old.origin != session.origin
                                || (!old.has_bot_prompt && session.has_bot_prompt)
                                || old.status != session.status
                                || old.external_session_id != session.external_session_id
                                || old.model != session.model
                                || old.thinking_level != session.thinking_level
                                || old.service_tier != session.service_tier
                                || old.permission_mode != session.permission_mode
                                || old.updated_at_ms < session.updated_at_ms
                                || old.last_attention_at_ms < session.last_attention_at_ms
                                || (row.stopping && session.status != SessionStatus::Running)
                        });
                    let ended = session.status != SessionStatus::Running;
                    self.upsert_session(session);
                    if changed && ended {
                        self.trim_timelines();
                    }
                    return Ok(changed);
                }
            }
            RuntimeEvent::SessionUnreadUpdated { session_id, unread } => {
                if let Some(row) = self
                    .sessions
                    .iter_mut()
                    .find(|row| row.session.id == session_id && row.session.unread != unread)
                {
                    row.session.unread = unread;
                    return Ok(true);
                }
            }
            RuntimeEvent::SessionDeleted(id) => {
                self.referenced_sessions.remove(&id);
                let count = self.sessions.len();
                self.sessions.retain(|row| row.session.id != id);
                if self.selected_session.as_deref() == Some(&id) {
                    self.clear_selection();
                }
                return Ok(count != self.sessions.len());
            }
            RuntimeEvent::QueueUpdated { session_id, queued } => {
                if let Some(row) = self
                    .sessions
                    .iter_mut()
                    .find(|row| row.session.id == session_id)
                {
                    let changed = row.queued != queued;
                    row.queued = queued;
                    return Ok(changed
                        && conversation_visible
                        && self.selected_session.as_deref() == Some(&session_id));
                }
            }
            RuntimeEvent::QueueStartFailed { .. }
            | RuntimeEvent::SessionActivity { .. }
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
                    let unread = row.session.unread;
                    row.session.unread |= question.is_some() && !(visible && app_active);
                    let changed = row.pending_question != question || row.session.unread != unread;
                    let cleared = question.is_none();
                    row.pending_question = question;
                    if changed && cleared {
                        self.trim_timelines();
                    }
                    return Ok(changed);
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
                    let unread = row.session.unread;
                    row.session.unread |= approval.is_some() && !(visible && app_active);
                    let changed = row.pending_approval != approval || row.session.unread != unread;
                    let cleared = approval.is_none();
                    row.pending_approval = approval;
                    if changed && cleared {
                        self.trim_timelines();
                    }
                    return Ok(changed);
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
                    if let Some(timeline) = &mut row.timeline {
                        if timeline.snapshot_contains(runtime, &event)?
                            || timeline.last_live_id.as_ref() == Some(&event.id)
                        {
                            return Ok(false);
                        }
                    }
                    let unread = row.session.unread;
                    let updated_at = row.session.updated_at_ms;
                    let bot_prompt = row.session.has_bot_prompt;
                    if let SessionEventKind::Prompt { sender, .. } = &event.kind {
                        row.session.has_bot_prompt |= is_bot_prompt_sender(sender);
                        row.save_error = None;
                    }
                    if matches!(
                        event.kind,
                        SessionEventKind::Completed { .. }
                            | SessionEventKind::Failed { .. }
                            | SessionEventKind::Cancelled
                    ) {
                        row.session.updated_at_ms = updated_at.max(event.timestamp_ms);
                    }
                    row.session.unread = !(visible && app_active);
                    let referenced = self.referenced_sessions.contains(&event.session_id);
                    if let Some(timeline) = &mut row.timeline {
                        timeline.append(event);
                    }
                    return Ok(visible
                        || referenced
                        || row.session.unread != unread
                        || row.session.updated_at_ms != updated_at
                        || row.session.has_bot_prompt != bot_prompt);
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
                    row.session.unread = !(visible && app_active);
                    row.stopping = false;
                    row.save_error = Some(message);
                    self.trim_timelines();
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

pub(crate) fn origin_label(origin: &SessionOrigin) -> String {
    match origin {
        SessionOrigin::Local => "本地".into(),
        SessionOrigin::Bot { bot_id } => {
            let mut chars = bot_id.chars();
            chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .chain(chars)
                .collect()
        }
    }
}
