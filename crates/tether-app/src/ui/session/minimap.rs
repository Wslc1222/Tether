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
use tether_core::{is_local_prompt_sender, SessionEvent, SessionEventKind};
use unicode_segmentation::UnicodeSegmentation;

use super::{summary_line, Palette, TetherWindow, HOVER};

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
                        from_brain |= !is_local_prompt_sender(sender);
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

pub(super) fn active_turn_index(
    turn_offsets: &[(usize, Pixels)],
    scroll_top: Pixels,
    max_scroll_y: Pixels,
    total_turns: usize,
) -> usize {
    if max_scroll_y - scroll_top <= px(24.) {
        return total_turns.saturating_sub(1);
    }
    turn_offsets
        .iter()
        .rev()
        .find(|&&(_, offset)| offset <= scroll_top + px(48.))
        .or_else(|| turn_offsets.first())
        .map_or(0, |&(index, _)| index)
}

#[derive(Default)]
pub(in crate::ui) struct TurnMinimap {
    session_id: Option<String>,
    rail_scroll: ScrollHandle,
    layout: Rc<RefCell<TurnLayout>>,
}

#[derive(Default)]
struct TurnLayout {
    turn_offsets: Vec<(usize, Pixels)>,
    active: Option<usize>,
    pending_turn_jump: Option<(String, usize)>,
    jumped_at: Option<(Pixels, usize)>,
}

impl TurnLayout {
    fn jump(&mut self, index: usize, total_turns: usize, scroll: &ScrollHandle) -> bool {
        let Some(&(_, offset)) = self.turn_offsets.iter().find(|&&(turn, _)| turn == index) else {
            return false;
        };
        let max_scroll_y = scroll.max_offset().y;
        let target_y = if index + 1 == total_turns {
            max_scroll_y
        } else {
            (offset - px(16.)).clamp(px(0.), max_scroll_y)
        };
        scroll.set_offset(point(px(0.), -target_y));
        self.active = Some(index);
        self.jumped_at = Some((target_y, total_turns));
        true
    }
}

impl TurnMinimap {
    pub(in crate::ui) fn forget_session(&mut self, id: &str) {
        if self.session_id.as_deref() == Some(id) {
            self.reset_for(None);
        }
    }

    pub(super) fn reset_for(&mut self, session_id: Option<&str>) {
        if self.session_id.as_deref() != session_id {
            *self = Self {
                session_id: session_id.map(str::to_owned),
                ..Self::default()
            };
        }
    }

    pub(super) fn measure_timeline(
        &self,
        timeline: Div,
        turn_children: Vec<usize>,
        turns: Range<usize>,
        timeline_scroll: &ScrollHandle,
        cx: &Context<TetherWindow>,
    ) -> Div {
        let measurements = self.layout.clone();
        let timeline_scroll = timeline_scroll.clone();
        let rail_scroll = self.rail_scroll.clone();
        let view = cx.weak_entity();
        timeline.on_children_prepainted(move |children, window, cx| {
            let scroll_top = -timeline_scroll.offset().y;
            // 子元素的坐标已包含滚动偏移，减去同一坐标系中的内容原点。
            let content_origin = timeline_scroll.bounds().top() + window.pixel_snap(-scroll_top);
            let mut layout = measurements.borrow_mut();
            layout.turn_offsets = turns
                .clone()
                .zip(
                    turn_children
                        .iter()
                        .map(|&child| children[child].top() - content_origin),
                )
                .collect();
            let total_turns = turns.end;
            if layout
                .pending_turn_jump
                .as_ref()
                .is_some_and(|(_, index)| turns.contains(index))
            {
                let measurements = measurements.clone();
                let timeline_scroll = timeline_scroll.clone();
                let view = view.clone();
                // 当前帧已用旧偏移完成布局，等它结束再更新滚动位置。
                cx.defer(move |cx| {
                    let _ = view.update(cx, |view, cx| {
                        let mut layout = measurements.borrow_mut();
                        if let Some((id, index)) = layout.pending_turn_jump.take() {
                            if view.composer_id() == Some(id.as_str())
                                && layout.jump(index, total_turns, &timeline_scroll)
                            {
                                cx.notify();
                            }
                        }
                    });
                });
                return;
            }
            // 短轮次挨得很近或无需滚动时，点击仍选中目标，实际滚动后再按视口判定。
            if layout.jumped_at == Some((scroll_top, total_turns)) {
                return;
            }
            layout.jumped_at = None;
            let active = active_turn_index(
                &layout.turn_offsets,
                scroll_top,
                timeline_scroll.max_offset().y,
                total_turns,
            );
            if layout.active != Some(active) {
                layout.active = Some(active);
                let rail_scroll = rail_scroll.clone();
                let id = view.entity_id();
                cx.defer(move |cx| {
                    rail_scroll.scroll_to_item(active);
                    cx.notify(id);
                });
            }
        })
    }

    pub(super) fn rail(
        &self,
        session_id: &str,
        items: Vec<TurnMinimapItem>,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> Stateful<Div> {
        let total_turns = items.len();
        let active = self.layout.borrow().active;
        let session_id = SharedString::from(session_id.to_owned());
        v_flex()
            .id("turn-minimap")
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
            .children(items.into_iter().map(|item| {
                let index = item.index;
                let is_active = active == Some(index);
                let color = match (is_active, item.from_brain, item.loaded) {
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
                let hint = if item.loaded {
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
                        if !item.loaded {
                            let limit = view
                                .session_turn_limits
                                .entry(session_id.to_string())
                                .or_default();
                            *limit = (*limit).max(total_turns - index);
                        }
                        let mut layout = view.turn_minimap.layout.borrow_mut();
                        layout.pending_turn_jump = (!item.loaded
                            || !layout.jump(index, total_turns, &view.timeline_scroll))
                        .then(|| (session_id.to_string(), index));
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
