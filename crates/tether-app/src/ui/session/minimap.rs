use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui_kit::{
    base::{
        motion::{transition, Transition},
        v_flex, Placement,
    },
    component::button::{Button, ButtonVariants},
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{is_brain_prompt_sender, SessionEvent, SessionEventKind};
use unicode_segmentation::UnicodeSegmentation;

use super::{session_turn_starts, summary_line, Palette, TetherWindow, HOVER};
use crate::ui::reading_position::ReadingAnchor;

const PREVIEW_LENGTH: usize = 48;
const SUBSTANTIAL_LENGTH: usize = 160;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TurnMinimapItem {
    pub(super) index: usize,
    pub(super) loaded: bool,
    pub(super) from_brain: bool,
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
            let mut from_brain = false;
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
                        from_brain |= is_brain_prompt_sender(sender);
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
                from_brain,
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

pub(super) fn active_turn_index(
    turn_offsets: &[(usize, Pixels)],
    scroll_top: Pixels,
) -> Option<usize> {
    turn_offsets
        .iter()
        .rev()
        .find(|&&(_, offset)| offset <= scroll_top + px(0.01))
        .or_else(|| turn_offsets.first())
        .map(|&(index, _)| index)
}

#[derive(Clone)]
pub(in crate::ui) struct SessionViewport {
    pub(in crate::ui) timeline_scroll: ScrollHandle,
    rail_scroll: ScrollHandle,
    layout: Rc<RefCell<TurnLayout>>,
}

#[derive(Default)]
enum ScrollIntent {
    #[default]
    Latest,
    AlignTurn(String),
    Browse,
}

#[derive(Default)]
struct TurnLayout {
    intent: ScrollIntent,
    first_turn: Option<usize>,
    active: Option<usize>,
    laid_out_offset: Option<Pixels>,
    tail_padding: Pixels,
    last_anchor: Option<ReadingAnchor>,
}

impl SessionViewport {
    pub(in crate::ui) fn new(anchor: ReadingAnchor) -> Self {
        let intent = match anchor {
            ReadingAnchor::Latest => ScrollIntent::Latest,
            ReadingAnchor::Turn(id) => ScrollIntent::AlignTurn(id),
        };
        Self {
            timeline_scroll: ScrollHandle::new(),
            rail_scroll: ScrollHandle::new(),
            layout: Rc::new(RefCell::new(TurnLayout {
                intent,
                ..TurnLayout::default()
            })),
        }
    }

    pub(in crate::ui) fn scroll_to_latest(&self) {
        let mut layout = self.layout.borrow_mut();
        layout.intent = ScrollIntent::Latest;
        layout.laid_out_offset = None;
        layout.tail_padding = px(0.);
    }

    fn align_turn(&self, id: String) {
        let mut layout = self.layout.borrow_mut();
        layout.intent = ScrollIntent::AlignTurn(id);
        layout.laid_out_offset = None;
    }

    pub(super) fn browse_history(&self) {
        let mut layout = self.layout.borrow_mut();
        layout.intent = ScrollIntent::Browse;
        layout.laid_out_offset = None;
    }

    pub(super) fn prepare(
        &self,
        events: &[SessionEvent],
        starts: &[usize],
        limit: usize,
    ) -> (usize, Option<usize>, Pixels) {
        let mut layout = self.layout.borrow_mut();
        let offset = self.timeline_scroll.offset().y;
        let max = self.timeline_scroll.max_offset().y;
        if let Some(previous) = layout
            .laid_out_offset
            .filter(|&previous| offset != previous)
        {
            // GPUI 在事件中直接写入偏移。到本帧预绘制时才会按新高度钳制它。
            let natural_bottom = -(max - layout.tail_padding).max(px(0.));
            if offset < previous && offset <= natural_bottom {
                layout.intent = ScrollIntent::Latest;
            } else if offset.clamp(-max, px(0.)) != previous {
                layout.intent = ScrollIntent::Browse;
            }
        }
        let target = match &layout.intent {
            ScrollIntent::AlignTurn(id) => {
                let target = starts.iter().position(|&start| events[start].id == *id);
                if target.is_none() {
                    layout.intent = ScrollIntent::Latest;
                }
                target
            }
            _ => None,
        };
        if matches!(layout.intent, ScrollIntent::Latest) {
            // 本帧用重新计算的滚动范围追底，包括只由图片、WebKit 或窗口触发的重排。
            self.timeline_scroll.scroll_to_bottom();
            layout.tail_padding = px(0.);
            return (limit, None, px(0.));
        }
        // 保留浏览中的页面起点。新追加轮次时分页不能裁掉视口之前的内容。
        let first = target.into_iter().chain(layout.first_turn).min();
        let limit = first.map_or(limit, |first| limit.max(starts.len() - first));
        (limit, target, layout.tail_padding)
    }

    pub(super) fn measure_timeline(
        &self,
        timeline: Div,
        turn_children: Vec<(String, usize)>,
        turns: Range<usize>,
        target: Option<usize>,
        session_id: &str,
        cx: &Context<TetherWindow>,
    ) -> Div {
        let viewport = self.clone();
        let view = cx.weak_entity();
        let session_id = session_id.to_owned();
        timeline.on_children_prepainted(move |children, window, cx| {
            let scroll = &viewport.timeline_scroll;
            let offset = scroll.offset().y;
            let max = scroll.max_offset().y;
            let bounds = scroll.bounds();
            // 内层的子项已经位移，扣除 GPUI 实际像素对齐后的滚动量。
            let origin = bounds.top() + window.pixel_snap(offset);
            let offsets: Vec<_> = turns
                .clone()
                .zip(
                    turn_children
                        .iter()
                        .map(|(_, child)| children[*child].top() - origin),
                )
                .collect();
            let mut layout = viewport.layout.borrow_mut();
            layout.first_turn = offsets.first().map(|&(index, _)| index);
            layout.laid_out_offset = Some(offset);
            let latest = matches!(layout.intent, ScrollIntent::Latest);
            let active = if latest {
                turns.end.checked_sub(1)
            } else {
                target.or_else(|| active_turn_index(&offsets, -window.pixel_snap(offset)))
            };
            let rail_changed = layout.active != active;
            layout.active = active;

            let mut next_offset = offset;
            let mut next_padding = layout.tail_padding;
            if let Some(target) = target {
                let top = offsets[target - turns.start].1;
                let natural_bottom =
                    children.last().unwrap().bottom() - origin - layout.tail_padding;
                // 当剩余正文不足一屏时，只补齐把问题移到视口上沿所需的空间。
                next_padding =
                    window.pixel_snap((top + bounds.size.height - natural_bottom).max(px(0.)));
                // 增补尾部空间时，下一次预绘制会按新的范围钳制这一偏移。
                next_offset = -if next_padding > layout.tail_padding {
                    top.max(px(0.))
                } else {
                    top.clamp(px(0.), max)
                };
            } else if -offset <= (max - layout.tail_padding).max(px(0.)) {
                next_padding = px(0.);
            }

            let geometry_changed =
                (next_offset - offset).abs() > px(0.01) || next_padding != layout.tail_padding;
            let anchor = if latest {
                ReadingAnchor::Latest
            } else if let Some(active) = active {
                ReadingAnchor::Turn(turn_children[active - turns.start].0.clone())
            } else {
                return;
            };
            let anchor = (layout.last_anchor.as_ref() != Some(&anchor)).then_some(anchor);
            if !geometry_changed && !rail_changed && anchor.is_none() {
                return;
            }
            if let Some(anchor) = anchor.as_ref() {
                layout.last_anchor = Some(anchor.clone());
            }
            let viewport = viewport.clone();
            let view = view.clone();
            let session_id = session_id.clone();
            cx.defer(move |cx| {
                let _ = view.update(cx, |view, cx| {
                    if view.composer_id() != Some(session_id.as_str())
                        || !view
                            .session_viewports
                            .get(&session_id)
                            .is_some_and(|current| Rc::ptr_eq(&current.layout, &viewport.layout))
                    {
                        return;
                    }
                    if let Some(anchor) = anchor
                        .filter(|_| view.state.active().is_some_and(|row| !row.session.unread))
                    {
                        view.record_session_reading_anchor(&session_id, anchor, cx);
                    }
                    if geometry_changed {
                        let mut layout = viewport.layout.borrow_mut();
                        layout.tail_padding = next_padding;
                        layout.laid_out_offset = Some(next_offset);
                        // 已预绘制的子项和 AppKit 卡片使用当前偏移，下一帧再应用新位置。
                        viewport
                            .timeline_scroll
                            .set_offset(point(px(0.), next_offset));
                    }
                    if rail_changed {
                        if let Some(active) = active {
                            viewport.rail_scroll.scroll_to_item(active);
                        }
                    }
                    if geometry_changed || rail_changed {
                        cx.notify();
                    }
                });
            });
        })
    }

    pub(super) fn rail<'a>(
        &self,
        session_id: &str,
        items: impl ExactSizeIterator<Item = (&'a TurnMinimapItem, &'a str)>,
        earlier_turns: usize,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> Stateful<Div> {
        let total_turns = items.len();
        let active = self.layout.borrow().active;
        let session_id = SharedString::from(session_id.to_owned());
        v_flex()
            .id(SharedString::from(format!("turn-minimap:{session_id}")))
            .debug_selector(|| "turn-minimap".into())
            .role(Role::Navigation)
            .aria_label("对话轮次跳转")
            .absolute()
            .left(px(10.))
            .top(px(20.))
            .bottom(px(20.))
            .w(px(18.))
            .overflow_y_scroll()
            .track_scroll(&self.rail_scroll)
            .occlude()
            .children(items.map(|(item, turn_id)| {
                let turn_id = turn_id.to_owned();
                let index = item.index;
                let loaded = index >= earlier_turns;
                let is_active = active == Some(index);
                let color = match (is_active, item.from_brain, loaded) {
                    (true, true, _) => palette.brain_accent,
                    (true, false, _) => palette.text_primary.opacity(0.88),
                    (false, _, true) => palette.text_secondary.opacity(0.36),
                    (false, _, false) => palette.text_secondary.opacity(0.20),
                };
                let key = ("turn-minimap-item", index);
                let (hovered, color) = window.with_element_namespace(key, |window| {
                    let hovered = window.use_keyed_state("hovered", cx, |_, _| false);
                    let color = if *hovered.read(cx) {
                        palette.accent
                    } else {
                        color
                    };
                    let color = transition("marker", color, Transition::new(HOVER), window, cx);
                    (hovered, color)
                });
                let source = if item.from_brain {
                    "大脑指令"
                } else {
                    "你"
                };
                let hint = if loaded {
                    ""
                } else {
                    "（点击加载并跳转）"
                };
                let label = format!("第 {} 轮 · {source}：{}{hint}", index + 1, item.preview);
                let session_id = session_id.clone();
                let button = Button::new(key)
                    .debug_selector(|| format!("turn-minimap:{index}"))
                    .ghost()
                    .cursor_pointer()
                    .w(px(18.))
                    .h(px(24.))
                    .p_0()
                    .tooltip_placement(Placement::Right)
                    .tooltip(label.clone())
                    .accessibility_label(if is_active {
                        format!("{label}，当前轮次")
                    } else {
                        label
                    })
                    .child(
                        div()
                            .rounded_full()
                            .bg(color)
                            .when(is_active, |marker| {
                                marker.debug_selector(|| "turn-minimap-active".into())
                            })
                            .when_else(
                                item.substantial,
                                |marker| marker.w(px(4.5)).h(px(15.)),
                                |marker| marker.size(px(6.)),
                            ),
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.composer_id() != Some(session_id.as_ref()) {
                            return;
                        }
                        let Some(viewport) = view.session_viewports.get(session_id.as_ref()) else {
                            return;
                        };
                        if !loaded {
                            let limit = view
                                .session_turn_limits
                                .entry(session_id.to_string())
                                .or_default();
                            *limit = (*limit).max(total_turns - index);
                        }
                        let anchor = if index + 1 == total_turns {
                            viewport.scroll_to_latest();
                            ReadingAnchor::Latest
                        } else {
                            viewport.align_turn(turn_id.clone());
                            ReadingAnchor::Turn(turn_id.clone())
                        };
                        viewport.layout.borrow_mut().active = Some(index);
                        viewport.rail_scroll.scroll_to_item(index);
                        view.record_session_reading_anchor(session_id.as_ref(), anchor, cx);
                        cx.notify();
                    }));
                div()
                    .id(("turn-minimap-hitbox", index))
                    .flex_shrink_0()
                    .on_hover(move |next, _, cx| {
                        hovered.update(cx, |current, cx| {
                            if current != next {
                                *current = *next;
                                cx.notify();
                            }
                        });
                    })
                    .child(button)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{px, ReadingAnchor, ScrollIntent, SessionEvent, SessionEventKind, SessionViewport};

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

    #[test]
    fn aligning_an_older_turn_keeps_its_page_without_scroll_range() {
        let events: Vec<_> = (0..7)
            .map(|index| SessionEvent {
                id: index.to_string(),
                session_id: "session".into(),
                request_id: None,
                timestamp_ms: index,
                kind: SessionEventKind::Cancelled,
            })
            .collect();
        let starts = [0, 1, 2, 3, 4, 5, 6];
        let viewport = SessionViewport::new(ReadingAnchor::Turn("1".into()));
        assert_eq!(viewport.prepare(&events, &starts, 3), (6, Some(1), px(0.)));
        viewport.scroll_to_latest();
        assert_eq!(viewport.prepare(&events, &starts, 3), (3, None, px(0.)));

        viewport.align_turn("missing".into());
        assert_eq!(viewport.prepare(&events, &starts, 3), (3, None, px(0.)));
        assert!(matches!(
            viewport.layout.borrow().intent,
            ScrollIntent::Latest
        ));
    }
}
