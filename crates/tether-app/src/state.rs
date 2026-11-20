use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use tether_brains::{BrainConnectionState, BrainStatus};
use tether_core::{
    AccessMode, Session, SessionEvent, SessionEventKind, SessionOrigin, SessionStatus, Workspace,
};
use tether_plugins::{PluginSlot, UiNode};

pub(crate) const DEMO_PLUGIN_NAME: &str = "示例状态面板";

pub(crate) struct SessionTimeline {
    pub(crate) session: Session,
    pub(crate) events: Vec<SessionEvent>,
}

pub(crate) struct DemoState {
    pub(crate) workspaces: Vec<Workspace>,
    pub(crate) brains: Vec<BrainStatus>,
    pub(crate) sessions: Vec<SessionTimeline>,
    pub(crate) selected_session: usize,
}

impl DemoState {
    pub(crate) fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("tether-app 应位于工作区的 crates 目录下");
        let demo_prompt = |sender: &str, text: &str| SessionEventKind::Prompt {
            sender: sender.into(),
            text: text.into(),
        };
        let sessions = [
            (
                "window",
                "原生窗口骨架",
                "tether",
                "codex",
                SessionOrigin::Local,
                SessionStatus::Completed,
                vec![
                    demo_prompt("你", "梳理 Tether 的应用入口，确认接入原生窗口需要改动哪些模块。"),
                    SessionEventKind::ThoughtDelta {
                        text: "先看工作区清单和应用入口，再确认会话类型与插件协议能否直接用于窗口。".into(),
                    },
                    SessionEventKind::ToolCall {
                        tool_name: "读取文件".into(),
                        summary: "查看 Cargo.toml 和 crates/tether-app/src/main.rs，确认了应用入口和依赖关系。".into(),
                        ok: Some(true),
                    },
                    SessionEventKind::AssistantDelta {
                        text: "窗口可以由 tether-app 独立启动。左侧会话和主区时间线共用核心会话类型，右侧面板可以直接渲染 UiNode。".into(),
                    },
                ],
            ),
            (
                "timeline",
                "检查会话时间线",
                "tether",
                "agy",
                SessionOrigin::Brain {
                    brain_id: "dot".into(),
                },
                SessionStatus::Running,
                vec![
                    demo_prompt("Dot", "检查从不同入口发起的会话是否使用同一套事件类型。"),
                    SessionEventKind::ToolCall {
                        tool_name: "检查事件定义".into(),
                        summary: "正在读取会话事件枚举。".into(),
                        ok: None,
                    },
                ],
            ),
            (
                "plugin",
                "检查插件清单",
                "plugins",
                "codex",
                SessionOrigin::Brain {
                    brain_id: "grok".into(),
                },
                SessionStatus::Completed,
                vec![
                    demo_prompt("Grok", "确认示例插件声明了哪些挂载槽位。"),
                    SessionEventKind::AssistantDelta {
                        text: "示例插件声明了右侧面板和状态栏槽位。".into(),
                    },
                ],
            ),
            (
                "plugin-notes",
                "整理插件接入笔记",
                "plugins",
                "agy",
                SessionOrigin::Local,
                SessionStatus::Idle,
                vec![],
            ),
        ]
        .into_iter()
        .map(|(id, title, workspace_id, runner_id, origin, status, events)| {
            let created_at_ms = 1_795_132_800_000;
            let mut timeline = SessionTimeline {
                session: Session {
                    id: id.into(),
                    title: title.into(),
                    workspace_id: workspace_id.into(),
                    runner_id: runner_id.into(),
                    origin,
                    status,
                    external_session_id: None,
                    model: None,
                    thinking_level: None,
                    unread: false,
                    created_at_ms,
                    updated_at_ms: created_at_ms,
                },
                events: Vec::with_capacity(events.len()),
            };
            for kind in events {
                timeline.push(kind, timeline.session.updated_at_ms + 1000);
            }
            timeline
        })
        .collect();

        Self {
            workspaces: vec![
                Workspace {
                    id: "tether".into(),
                    name: "Tether".into(),
                    path: root.into(),
                    access_mode: AccessMode::AutoExecute,
                    default_runner: Some("codex".into()),
                },
                Workspace {
                    id: "plugins".into(),
                    name: "插件示例".into(),
                    path: root.join("plugins/hello-status"),
                    access_mode: AccessMode::ReadOnly,
                    default_runner: Some("agy".into()),
                },
            ],
            brains: vec![
                BrainStatus {
                    brain_id: "dot".into(),
                    display_name: "Dot".into(),
                    state: BrainConnectionState::LocalReady,
                    detail: Some("示例 · 本地 MCP 端点就绪".into()),
                },
                BrainStatus {
                    brain_id: "grok".into(),
                    display_name: "Grok".into(),
                    state: BrainConnectionState::Disconnected,
                    detail: None,
                },
            ],
            sessions,
            selected_session: 0,
        }
    }

    pub(crate) fn active(&self) -> &SessionTimeline {
        &self.sessions[self.selected_session]
    }

    pub(crate) fn origin_label<'a>(&'a self, origin: &'a SessionOrigin) -> &'a str {
        match origin {
            SessionOrigin::Local => "本地",
            SessionOrigin::Brain { brain_id } => self
                .brains
                .iter()
                .find(|brain| brain.brain_id == *brain_id)
                .map_or(brain_id.as_str(), |brain| brain.display_name.as_str()),
        }
    }

    pub(crate) fn append_prompt(&mut self, text: &str) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let timeline = &mut self.sessions[self.selected_session];
        timeline.push(
            SessionEventKind::Prompt {
                sender: "你".into(),
                text: text.into(),
            },
            now.max(timeline.session.updated_at_ms),
        );
        true
    }

    pub(crate) fn plugin_preview(&self, slot: PluginSlot) -> Option<UiNode> {
        (slot == PluginSlot::RightPanel).then(|| {
            let count = self
                .sessions
                .iter()
                .map(|session| session.events.len())
                .sum::<usize>();
            UiNode::Card {
                title: Some("会话状态".into()),
                children: vec![
                    UiNode::Row {
                        children: vec![
                            UiNode::Text {
                                value: "会话事件".into(),
                                muted: false,
                            },
                            UiNode::Badge {
                                label: format!("{count} 条"),
                                tone: Some("info".into()),
                            },
                        ],
                    },
                    UiNode::Button {
                        label: "刷新状态".into(),
                        action_id: "refresh".into(),
                    },
                ],
            }
        })
    }
}

impl SessionTimeline {
    fn push(&mut self, kind: SessionEventKind, timestamp_ms: i64) {
        self.events.push(SessionEvent {
            id: format!("{}:{}", self.session.id, self.events.len() + 1),
            session_id: self.session.id.clone(),
            request_id: None,
            timestamp_ms,
            kind,
        });
        self.session.updated_at_ms = timestamp_ms;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_only_to_the_selected_session_and_ignores_blank_prompts() {
        let mut state = DemoState::new();
        let first_count = state.active().events.len();
        state.selected_session = 1;
        let selected_count = state.active().events.len();

        assert!(!state.append_prompt(" \n "));
        assert!(state.append_prompt("继续检查"));
        assert!(state.append_prompt("汇总结果"));

        let selected = state.active();
        assert_eq!(state.sessions[0].events.len(), first_count);
        assert_eq!(selected.events.len(), selected_count + 2);
        let appended = &selected.events[selected_count..];
        assert_ne!(appended[0].id, appended[1].id);
        assert!(appended
            .iter()
            .all(|event| event.session_id == selected.session.id));
        assert!(
            matches!(&appended[1].kind, SessionEventKind::Prompt { text, .. } if text == "汇总结果")
        );
    }
}
