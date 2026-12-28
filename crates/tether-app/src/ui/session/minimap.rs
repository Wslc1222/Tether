use tether_core::{is_bot_prompt_sender, SessionEvent, SessionEventKind};
use unicode_segmentation::UnicodeSegmentation;

use super::session_turn_starts;
use crate::ui::chat::process::summary_line;

const PREVIEW_LENGTH: usize = 48;
const SUBSTANTIAL_LENGTH: usize = 160;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TurnMinimapItem {
    pub(super) index: usize,
    pub(super) loaded: bool,
    pub(super) from_bot: bool,
    pub(super) substantial: bool,
    pub(super) preview: String,
}

pub(super) fn turn_minimap_items(
    all_events: &[SessionEvent],
    starts: &[usize],
    earlier_turns: usize,
) -> Vec<TurnMinimapItem> {
    starts
        .iter()
        .enumerate()
        .map(|(index, &start)| {
            let end = starts.get(index + 1).copied().unwrap_or(all_events.len());
            let mut from_bot = false;
            let mut prompt_preview = None;
            let mut reply_preview = None;
            let mut has_reply = false;
            let mut text_length = 0;
            let mut substantial = false;
            for event in &all_events[start..end] {
                let (text, count_text) = match &event.kind {
                    SessionEventKind::Prompt {
                        sender,
                        text,
                        images,
                    } => {
                        from_bot |= is_bot_prompt_sender(sender);
                        if prompt_preview.is_none() {
                            prompt_preview = text
                                .lines()
                                .map(str::trim)
                                .find(|line| !line.is_empty())
                                .or_else(|| (!images.is_empty()).then_some("图片消息"));
                        }
                        continue;
                    }
                    SessionEventKind::ThoughtDelta { text } => (text.as_str(), true),
                    SessionEventKind::AssistantDelta { text } => {
                        has_reply |= !text.trim().is_empty();
                        (text.as_str(), true)
                    }
                    SessionEventKind::Plan { entries } => {
                        let Some(entry) = entries.first() else {
                            continue;
                        };
                        substantial = true;
                        (entry.content.as_str(), false)
                    }
                    SessionEventKind::ToolCall {
                        tool_name, summary, ..
                    } => {
                        substantial = true;
                        let text = if summary.trim().is_empty() {
                            tool_name
                        } else {
                            summary
                        };
                        (text.as_str(), false)
                    }
                    SessionEventKind::Completed { summary, .. } => (summary.as_str(), !has_reply),
                    SessionEventKind::Failed { message } => (
                        if message.trim().is_empty() {
                            "执行失败"
                        } else {
                            message.as_str()
                        },
                        false,
                    ),
                    SessionEventKind::Cancelled => ("已停止", false),
                };
                if prompt_preview.is_none() && reply_preview.is_none() {
                    reply_preview = summary_line(text);
                }
                if count_text && !substantial {
                    text_length += text.chars().take(SUBSTANTIAL_LENGTH - text_length).count();
                    substantial = text_length >= SUBSTANTIAL_LENGTH;
                }
            }
            let preview = prompt_preview.or(reply_preview).unwrap_or("会话消息");
            let preview = match preview.grapheme_indices(true).nth(PREVIEW_LENGTH) {
                Some((end, _)) => format!("{}…", &preview[..end]),
                None => preview.to_owned(),
            };
            TurnMinimapItem {
                index,
                loaded: index >= earlier_turns,
                from_bot,
                substantial,
                preview,
            }
        })
        .collect()
}

#[derive(Default)]
pub(in crate::ui) struct TurnMinimap {
    session_id: String,
    starts: Vec<usize>,
    items: Vec<TurnMinimapItem>,
}

impl TurnMinimap {
    pub(super) fn update(
        &mut self,
        session_id: &str,
        events: &[SessionEvent],
        changed_from: Option<usize>,
    ) -> (&[usize], &[TurnMinimapItem]) {
        let first_turn = if self.session_id != session_id {
            self.session_id = session_id.to_owned();
            self.starts.clear();
            self.items.clear();
            Some(0)
        } else {
            changed_from.map(|index| {
                self.starts
                    .partition_point(|&start| start <= index)
                    .saturating_sub(1)
            })
        };
        if let Some(first_turn) = first_turn {
            let first_event = self.starts.get(first_turn).copied().unwrap_or(0);
            self.starts.truncate(first_turn);
            self.items.truncate(first_turn);
            let tail = &events[first_event..];
            let starts = session_turn_starts(tail);
            self.items.extend(
                turn_minimap_items(tail, &starts, 0)
                    .into_iter()
                    .map(|mut item| {
                        item.index += first_turn;
                        item
                    }),
            );
            self.starts
                .extend(starts.into_iter().map(|start| start + first_event));
        }
        (&self.starts, &self.items)
    }
}

#[cfg(test)]
mod tests {
    use super::{SessionEvent, SessionEventKind};

    #[test]
    fn cached_turns_refresh_the_changed_tail_and_reset_on_session_switch() {
        let event = |id: &str, request: &str, kind| SessionEvent {
            id: id.into(),
            session_id: "session".into(),
            request_id: Some(request.into()),
            timestamp_ms: 0,
            kind,
        };
        let mut events = vec![
            event("old", "a", SessionEventKind::Cancelled),
            event(
                "prompt",
                "b",
                SessionEventKind::Prompt {
                    sender: "你".into(),
                    text: "第二轮".into(),
                    images: Vec::new(),
                },
            ),
            event(
                "reply",
                "b",
                SessionEventKind::AssistantDelta { text: "短".into() },
            ),
        ];
        let mut cache = super::TurnMinimap::default();
        let (starts, items) = cache.update("session", &events, None);
        assert_eq!(starts, [0, 1]);
        assert!(!items[1].substantial);
        let old_preview = items[0].preview.as_ptr();
        let (_, items) = cache.update("session", &events, None);
        assert_eq!(items[0].preview.as_ptr(), old_preview);

        events[2].kind = SessionEventKind::AssistantDelta {
            text: "长".repeat(160),
        };
        let (starts, items) = cache.update("session", &events, Some(2));
        assert_eq!(starts, [0, 1]);
        assert!(items[1].substantial);
        assert_eq!(items[0].preview.as_ptr(), old_preview);

        let (starts, items) = cache.update("other", &events[..1], None);
        assert_eq!(starts, [0]);
        assert_eq!(items.len(), 1);
    }
}
