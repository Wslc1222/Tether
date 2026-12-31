use tether_core::{is_bot_prompt_sender, SessionEvent, SessionEventKind};
use unicode_segmentation::UnicodeSegmentation;

use super::session_turn_starts;
use crate::ui::chat::process::summary_line;

const PREVIEW_LENGTH: usize = 48;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TurnMinimapItem {
    pub(super) index: usize,
    pub(super) loaded: bool,
    pub(super) from_bot: bool,
    pub(super) turn_index: usize,
    pub(super) event_index: usize,
    pub(super) is_user: bool,
    pub(super) length: usize,
    pub(super) preview: String,
}

pub(super) fn turn_minimap_items(
    all_events: &[SessionEvent],
    starts: &[usize],
    earlier_turns: usize,
) -> Vec<TurnMinimapItem> {
    let mut items = Vec::new();
    for (turn_index, &start) in starts.iter().enumerate() {
        let end = starts
            .get(turn_index + 1)
            .copied()
            .unwrap_or(all_events.len());
        let mut push = |event_index, is_user, from_bot, length, text: &str| {
            let preview = match text.grapheme_indices(true).nth(PREVIEW_LENGTH) {
                Some((end, _)) => format!("{}…", &text[..end]),
                None => text.to_owned(),
            };
            items.push(TurnMinimapItem {
                index: items.len(),
                turn_index,
                event_index,
                loaded: turn_index >= earlier_turns,
                is_user,
                from_bot,
                length,
                preview,
            });
        };
        // 同一请求中的插话切分回答，但不增加轮次。
        let mut events = (start..end).map(|i| (i, &all_events[i].kind)).peekable();
        while events.peek().is_some() {
            if let Some((
                i,
                SessionEventKind::Prompt {
                    sender,
                    text,
                    images,
                },
            )) = events.next_if(|(_, kind)| matches!(kind, SessionEventKind::Prompt { .. }))
            {
                let from_bot = is_bot_prompt_sender(sender);
                let text = text.trim();
                let preview = text.lines().next().unwrap_or(if images.is_empty() {
                    "会话消息"
                } else {
                    "图片消息"
                });
                push(i, !from_bot, from_bot, text.chars().count(), preview.trim());
            }
            let mut reply = None;
            let mut length = 0;
            let mut fallback = None;
            while let Some((i, kind)) =
                events.next_if(|(_, kind)| !matches!(kind, SessionEventKind::Prompt { .. }))
            {
                match kind {
                    SessionEventKind::AssistantDelta { text } if !text.trim().is_empty() => {
                        length += text.trim().chars().count();
                        reply.get_or_insert((i, text.as_str()));
                    }
                    SessionEventKind::Completed { summary, .. } if !summary.trim().is_empty() => {
                        fallback = Some((i, summary.trim()));
                    }
                    SessionEventKind::Failed { message } => fallback = Some((i, message.trim())),
                    SessionEventKind::Cancelled => fallback = Some((i, "")),
                    _ => {}
                }
            }
            if let Some((i, text)) = reply {
                push(
                    i,
                    false,
                    false,
                    length,
                    summary_line(text).unwrap_or("AI 回答"),
                );
            } else if let Some((i, text)) = fallback {
                let preview = summary_line(text).unwrap_or(match all_events[i].kind {
                    SessionEventKind::Cancelled => "已停止",
                    SessionEventKind::Failed { .. } => "执行失败",
                    _ => "AI 回答",
                });
                push(i, false, false, text.chars().count(), preview);
            }
        }
    }
    items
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
            let keep = self
                .items
                .partition_point(|item| item.turn_index < first_turn);
            self.items.truncate(keep);
            let tail = &events[first_event..];
            let starts = session_turn_starts(tail);
            self.items.extend(
                turn_minimap_items(tail, &starts, 0)
                    .into_iter()
                    .map(|mut item| {
                        item.index += keep;
                        item.turn_index += first_turn;
                        item.event_index += first_event;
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
            event(
                "old",
                "a",
                SessionEventKind::Prompt {
                    sender: "你".into(),
                    text: "第一轮".into(),
                    images: vec![],
                },
            ),
            event(
                "answer",
                "a",
                SessionEventKind::AssistantDelta { text: "答".into() },
            ),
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
        assert_eq!(starts, [0, 2]);
        assert_eq!(items[3].length, 1);
        let old_preview = items[0].preview.as_ptr();
        let (_, items) = cache.update("session", &events, None);
        assert_eq!(items[0].preview.as_ptr(), old_preview);

        events.push(event(
            "more",
            "b",
            SessionEventKind::AssistantDelta {
                text: "长".repeat(160),
            },
        ));
        let (starts, items) = cache.update("session", &events, Some(4));
        assert_eq!(starts, [0, 2]);
        assert_eq!(items[3].length, 161);
        assert_eq!(items, super::turn_minimap_items(&events, starts, 0));
        assert_eq!(items[1].event_index, 1);
        assert_eq!(items[3].event_index, 3);
        assert_eq!(items[0].preview.as_ptr(), old_preview);

        let (starts, items) = cache.update("other", &events[..1], None);
        assert_eq!(starts, [0]);
        assert_eq!(items.len(), 1);
    }
}
