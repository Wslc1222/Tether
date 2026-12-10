use std::{cell::RefCell, rc::Rc};

use gpui_kit::{base::v_flex, prelude::FluentBuilder as _, *};

use super::super::{reading_position::ReadingAnchor, TetherWindow, READING_WIDTH};

pub(in crate::ui) fn active_turn_index(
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
pub(in crate::ui) struct ChatViewport {
    pub(in crate::ui) timeline_scroll: ScrollHandle,
    pub(in crate::ui) rail_scroll: ScrollHandle,
    layout: Rc<RefCell<ViewportLayout>>,
}

#[derive(Default)]
enum ScrollIntent {
    #[default]
    Latest,
    AlignItem(String),
    Browse,
}

#[derive(Default)]
struct ViewportLayout {
    intent: ScrollIntent,
    first_item: Option<usize>,
    browse_anchor: Option<(String, Pixels)>,
    follow: bool,
    active: Option<usize>,
    laid_out_offset: Option<Pixels>,
    tail_padding: Pixels,
    last_anchor: Option<ReadingAnchor>,
}

impl ChatViewport {
    pub(in crate::ui) fn new(anchor: ReadingAnchor) -> Self {
        let intent = match anchor {
            ReadingAnchor::Latest => ScrollIntent::Latest,
            ReadingAnchor::Turn(id) => ScrollIntent::AlignItem(id),
        };
        Self {
            timeline_scroll: ScrollHandle::new(),
            rail_scroll: ScrollHandle::new(),
            layout: Rc::new(RefCell::new(ViewportLayout {
                intent,
                follow: true,
                ..ViewportLayout::default()
            })),
        }
    }

    pub(in crate::ui) fn scroll_to_latest(&self) {
        let mut layout = self.layout.borrow_mut();
        layout.intent = ScrollIntent::Latest;
        layout.laid_out_offset = None;
        layout.tail_padding = px(0.);
        layout.browse_anchor = None;
    }

    fn align_item(&self, id: String) {
        let mut layout = self.layout.borrow_mut();
        layout.intent = ScrollIntent::AlignItem(id);
        layout.laid_out_offset = None;
        layout.browse_anchor = None;
    }

    pub(in crate::ui) fn browse_history(&self) {
        let mut layout = self.layout.borrow_mut();
        layout.intent = ScrollIntent::Browse;
        layout.laid_out_offset = None;
        layout.browse_anchor = None;
    }

    pub(in crate::ui) fn browse_page(&self, follow: bool) {
        let mut layout = self.layout.borrow_mut();
        layout.intent = ScrollIntent::Browse;
        layout.follow = follow;
    }

    pub(in crate::ui) fn same_viewport(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.layout, &other.layout)
    }

    pub(in crate::ui) fn active_index(&self) -> Option<usize> {
        self.layout.borrow().active
    }

    pub(in crate::ui) fn jump(&self, index: usize, id: &str, latest: bool) -> ReadingAnchor {
        let anchor = if latest {
            self.scroll_to_latest();
            ReadingAnchor::Latest
        } else {
            self.align_item(id.to_owned());
            ReadingAnchor::Turn(id.to_owned())
        };
        self.layout.borrow_mut().active = Some(index);
        self.rail_scroll.scroll_to_item(index);
        anchor
    }

    fn observe_scroll(&self, layout: &mut ViewportLayout, legacy_margin: Option<Pixels>) {
        let Some(previous) = layout.laid_out_offset else {
            return;
        };
        let offset = self.timeline_scroll.offset().y;
        let max = self.timeline_scroll.max_offset().y;
        let clamped = offset.clamp(-max, px(0.));
        // GPUI 在输入事件中写入偏移，预绘制才按新的滚动范围钳制。
        let (toward_bottom, browsing) = if let Some(margin) = legacy_margin {
            (
                clamped == -max || (clamped < previous && max + clamped <= margin),
                clamped > previous,
            )
        } else {
            let bottom = -(max - layout.tail_padding).max(px(0.));
            (
                offset < previous && offset <= bottom,
                offset != previous && clamped != previous,
            )
        };
        if layout.follow && toward_bottom {
            layout.intent = ScrollIntent::Latest;
            layout.browse_anchor = None;
        } else if browsing {
            layout.intent = ScrollIntent::Browse;
            layout.browse_anchor = None;
        }
    }

    // 通用 scroll 原语沿用其既有的近底部恢复距离。
    pub(in crate::ui) fn follow_scroll(&self, layout: Div) -> Div {
        let mut state = self.layout.borrow_mut();
        self.observe_scroll(&mut state, Some(px(24.)));
        if matches!(state.intent, ScrollIntent::Latest) {
            self.timeline_scroll.scroll_to_bottom();
        }
        let viewport = self.clone();
        layout.on_children_prepainted(move |_, _, _| {
            viewport.layout.borrow_mut().laid_out_offset =
                Some(viewport.timeline_scroll.offset().y);
        })
    }

    pub(in crate::ui) fn prepare<'a>(
        &self,
        keys: impl ExactSizeIterator<Item = Option<&'a str>>,
        limit: usize,
        follow: bool,
    ) -> (usize, Option<usize>, Pixels) {
        let mut layout = self.layout.borrow_mut();
        let count = keys.len();
        if layout.follow != follow {
            layout.follow = follow;
            if !matches!(layout.intent, ScrollIntent::AlignItem(_)) {
                layout.intent = if follow {
                    ScrollIntent::Latest
                } else {
                    ScrollIntent::Browse
                };
                layout.laid_out_offset = None;
                layout.browse_anchor = None;
            }
        }
        self.observe_scroll(&mut layout, None);
        let target = match &layout.intent {
            ScrollIntent::AlignItem(id) => {
                let target = keys.into_iter().position(|key| key == Some(id.as_str()));
                if target.is_none() {
                    layout.intent = if follow {
                        ScrollIntent::Latest
                    } else {
                        ScrollIntent::Browse
                    };
                    layout.tail_padding = px(0.);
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
        let first = target.into_iter().chain(layout.first_item).min();
        let limit = first.map_or(limit, |first| limit.max(count.saturating_sub(first)));
        (limit, target, layout.tail_padding)
    }

    pub(in crate::ui) fn measure(
        &self,
        content: Div,
        measure: TimelineMeasure,
        cx: &Context<TetherWindow>,
    ) -> Div {
        let viewport = self.clone();
        let view = cx.weak_entity();
        let TimelineMeasure {
            items,
            target,
            keep_position,
            on_anchor,
        } = measure;
        content.on_children_prepainted(move |children, window, cx| {
            let scroll = &viewport.timeline_scroll;
            let offset = scroll.offset().y;
            let max = scroll.max_offset().y;
            let bounds = scroll.bounds();
            let origin = bounds.top() + window.pixel_snap(offset);
            let offsets: Vec<_> = items
                .iter()
                .filter_map(|item| {
                    children
                        .get(item.child)
                        .map(|child| (item.index, child.top() - origin))
                })
                .collect();
            let mut layout = viewport.layout.borrow_mut();
            layout.first_item = offsets.first().map(|&(index, _)| index);
            layout.laid_out_offset = Some(offset);
            let latest = matches!(layout.intent, ScrollIntent::Latest);
            let target_offset =
                target.and_then(|target| offsets.iter().find(|(index, _)| *index == target));
            let active = if latest {
                offsets.last().map(|&(index, _)| index)
            } else {
                target_offset
                    .map(|&(index, _)| index)
                    .or_else(|| active_turn_index(&offsets, -window.pixel_snap(offset)))
            };
            let rail_changed = layout.active != active;
            layout.active = active;

            let mut next_offset = offset;
            let mut next_padding = layout.tail_padding;
            if let Some(&(_, top)) = target_offset {
                let natural_bottom =
                    children.last().unwrap().bottom() - origin - layout.tail_padding;
                // 剩余内容不足一屏时，仅补齐将目标移到上沿所需的空间。
                next_padding =
                    window.pixel_snap((top + bounds.size.height - natural_bottom).max(px(0.)));
                next_offset = -if next_padding > layout.tail_padding {
                    top.max(px(0.))
                } else {
                    top.clamp(px(0.), max)
                };
            } else {
                if keep_position && matches!(layout.intent, ScrollIntent::Browse) {
                    if let Some((key, delta)) = &layout.browse_anchor {
                        if let Some(item) = items.iter().find(|item| &item.id == key) {
                            if let Some((_, top)) =
                                offsets.iter().find(|(index, _)| *index == item.index)
                            {
                                next_offset = (*delta - *top).clamp(-max, px(0.));
                            }
                        }
                    }
                }
                if -offset <= (max - layout.tail_padding).max(px(0.)) {
                    next_padding = px(0.);
                }
            }

            let geometry_changed =
                (next_offset - offset).abs() > px(0.01) || next_padding != layout.tail_padding;
            let active_item =
                active.and_then(|index| items.iter().find(|item| item.index == index));
            if keep_position && !geometry_changed {
                layout.browse_anchor = active_item.and_then(|item| {
                    offsets
                        .iter()
                        .find(|(index, _)| *index == item.index)
                        .map(|(_, top)| (item.id.clone(), *top + window.pixel_snap(offset)))
                });
            }
            let anchor = if latest {
                Some(ReadingAnchor::Latest)
            } else {
                active_item.map(|item| ReadingAnchor::Turn(item.id.clone()))
            };
            let anchor = anchor.filter(|anchor| layout.last_anchor.as_ref() != Some(anchor));
            if !geometry_changed && !rail_changed && anchor.is_none() {
                return;
            }
            if let Some(anchor) = &anchor {
                layout.last_anchor = Some(anchor.clone());
            }
            let viewport = viewport.clone();
            let view = view.clone();
            let on_anchor = on_anchor.clone();
            cx.defer(move |cx| {
                if let Some((anchor, on_anchor)) = anchor.zip(on_anchor) {
                    on_anchor(anchor, &viewport, cx);
                }
                if geometry_changed {
                    let mut layout = viewport.layout.borrow_mut();
                    layout.tail_padding = next_padding;
                    layout.laid_out_offset = Some(next_offset);
                    // 子项和 AppKit 卡片已预绘制，下一帧再应用新的位置。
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
                    if let Some(view) = view.upgrade() {
                        cx.notify(view.entity_id());
                    }
                }
            });
        })
    }
}

pub(in crate::ui) struct TimelineItem {
    pub id: String,
    pub index: usize,
    pub child: usize,
}

pub(in crate::ui) type OnReadingAnchor = Rc<dyn Fn(ReadingAnchor, &ChatViewport, &mut App)>;

pub(in crate::ui) struct TimelineMeasure {
    pub items: Vec<TimelineItem>,
    pub target: Option<usize>,
    pub keep_position: bool,
    pub on_anchor: Option<OnReadingAnchor>,
}

pub(in crate::ui) fn timeline_content(
    header: Vec<AnyElement>,
    items: Vec<AnyElement>,
    footer: Vec<AnyElement>,
    empty: Option<AnyElement>,
    gap: Pixels,
    tail_padding: Pixels,
) -> Div {
    v_flex()
        .w_full()
        .max_w(px(READING_WIDTH))
        .mx_auto()
        .gap(gap)
        .when(empty.is_some(), |content| content.min_h_full())
        .children(header)
        .children(items)
        .children(empty.map(|empty| {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(empty)
        }))
        .children(footer)
        .child(div().pt_4().child(div().h(tail_padding)))
}

pub(in crate::ui) struct Timeline {
    pub id: SharedString,
    pub selector: &'static str,
    pub viewport: ChatViewport,
    pub focus: Option<FocusHandle>,
    pub content: Div,
    pub rail: Option<Stateful<Div>>,
    pub sync_embeds: bool,
}

impl Timeline {
    pub fn render(self, cx: &Context<TetherWindow>) -> Div {
        let timeline = v_flex().relative().flex_1().min_w_0().min_h_0();
        #[cfg(target_os = "macos")]
        let timeline = timeline.when(self.sync_embeds, |timeline| {
            let view = cx.weak_entity();
            let scroll = self.viewport.timeline_scroll.clone();
            timeline.child(
                canvas(
                    |_, _, _| (),
                    move |_, (), _, cx| {
                        if let Some(view) = view.upgrade() {
                            view.read(cx)
                                .embed_webviews
                                .borrow_mut()
                                .set_viewport(scroll.bounds());
                        }
                    },
                )
                .absolute(),
            )
        });
        #[cfg(not(target_os = "macos"))]
        let _ = (cx, self.sync_embeds);
        timeline
            .child(
                div()
                    .id(self.id)
                    .when_some(self.focus, |timeline, focus| timeline.track_focus(&focus))
                    .debug_selector(move || self.selector.into())
                    .flex_1()
                    .min_h_0()
                    .px_6()
                    .when(self.rail.is_some(), |timeline| timeline.pl(px(36.)))
                    .pt_5()
                    .overflow_y_scroll()
                    .track_scroll(&self.viewport.timeline_scroll)
                    .child(self.content),
            )
            .children(self.rail)
    }
}

#[cfg(test)]
mod tests {
    use super::{px, ChatViewport, ReadingAnchor};

    #[test]
    fn aligning_an_older_item_keeps_its_page_without_scroll_range() {
        let keys = ["0", "1", "2", "3", "4", "5", "6"].into_iter().map(Some);
        let viewport = ChatViewport::new(ReadingAnchor::Turn("1".into()));
        assert_eq!(
            viewport.prepare(keys.clone(), 3, true),
            (6, Some(1), px(0.))
        );
        viewport.scroll_to_latest();
        assert_eq!(viewport.prepare(keys.clone(), 3, true), (3, None, px(0.)));
        viewport.align_item("missing".into());
        assert_eq!(viewport.prepare(keys, 3, true), (3, None, px(0.)));
    }
}
