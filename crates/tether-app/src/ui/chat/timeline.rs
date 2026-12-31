use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use gpui_kit::{
    base::v_flex,
    component::{
        scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode},
        ActiveTheme,
    },
    prelude::FluentBuilder as _,
    *,
};

use super::super::{reading_position::ReadingAnchor, Palette, TetherWindow};

// 仅在主窗口构建当前帧子树期间可用。嵌套插件仍须测量自己的可用宽度。
pub(in crate::ui) struct ReadingLayout {
    pub sides_closed: bool,
    pub resizing: bool,
}
impl Global for ReadingLayout {}

pub(in crate::ui) struct ReadingColumn {
    width: Pixels,
    pub left: Pixels,
    pub right: Pixels,
    pub limit: Pixels,
    pub outside_avatar: bool,
    pub rail_inset: Pixels,
    pub measure: AnyElement,
}

impl ReadingColumn {
    pub fn new(id: ElementId, window: &mut Window, cx: &mut App) -> Self {
        let measured = window.use_keyed_state((id.clone(), "chat-width"), cx, |_, _| px(0.));
        let width = *measured.read(cx);
        let shell = cx.try_global::<ReadingLayout>();
        let immersive = width >= px(1150.) && shell.is_some_and(|s| s.sides_closed);
        let resizing = shell.is_some_and(|s| s.resizing);
        let wide = Palette::current(cx).reading_width == tether_plugins::ReadingWidth::Wide;
        let outside_avatar = (width - px(740.)) / 2. >= px(56.);
        let (left, right) = if outside_avatar {
            (px(56.), px(56.))
        } else {
            (px(16.), super::minimap::hot_width() + px(4.))
        };
        let limit = gpui_kit::base::motion::transition(
            (id, "reading-limit"),
            if wide {
                px(1180.)
            } else if immersive {
                px(900.)
            } else {
                px(740.)
            },
            gpui_kit::base::motion::Transition::new(if resizing || cx.reduce_motion() {
                std::time::Duration::ZERO
            } else {
                cx.theme().motion_tokens().duration_normal
            })
            .easing(cx.theme().motion_tokens().easing_move.clone()),
            window,
            cx,
        );
        // 头像移到外侧的临界宽度为 740 + 2×56。提前逐步留出边距，
        // 避免跨过临界点时正文突然缩窄并重新换行。
        let limit = if outside_avatar { limit } else { px(740.) };
        let rail_inset = if immersive {
            ((width - limit) / 2. - px(24.) - super::minimap::hot_width()).max(px(0.))
        } else {
            px(0.)
        };
        let measure = canvas(
            move |bounds, _, cx| {
                if width != bounds.size.width {
                    measured.update(cx, |value, cx| {
                        *value = bounds.size.width;
                        cx.notify();
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element();
        Self {
            width: (width - left - right).min(limit),
            left,
            right,
            limit,
            outside_avatar,
            rail_inset,
            measure,
        }
    }
}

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

struct BrowseAnchor {
    key: String,
    top: Pixels,
    // 行间距中的回退锚点可能本来就在视口上方。
    contains_top: bool,
}

#[derive(Default)]
struct ViewportLayout {
    intent: ScrollIntent,
    first_item: Option<usize>,
    browse_anchor: Option<BrowseAnchor>,
    // 折叠首帧的布局盒尚带 min_h，滑块与下一次滚动输入先使用本帧的自然范围。
    reclaimed_max: Option<Pixels>,
    dragging: bool,
    follow: bool,
    active: Option<usize>,
    laid_out_offset: Option<Pixels>,
    tail_padding: Pixels,
    last_anchor: Option<ReadingAnchor>,
    row_style: Option<RowStyle>,
    measured: HashMap<SharedString, RowBounds>,
    #[cfg(test)]
    corrections: usize,
}

// 首帧和未测量的行始终保留真实内容。只记当前已加载页的布局，不保留元素或正文。
pub(in crate::ui) const WINDOW_ROWS: usize = 32;

#[derive(PartialEq)]
struct RowStyle {
    width: Pixels,
    outside_avatar: bool,
    rem: Pixels,
    scale: f32,
    appearance: super::super::palette::AppearanceKey,
    font: (SharedString, Pixels),
    mono: (SharedString, Pixels),
}

struct RowBounds {
    top: Pixels,
    height: Pixels,
    version: u64,
    protected: bool,
}

pub(in crate::ui) struct TimelineRow {
    pub id: SharedString,
    pub child: usize,
    pub group: usize,
    pub protected: bool,
    pub version: u64,
    pub placeholder: Option<Pixels>,
}

impl TimelineRow {
    pub fn new(id: &str, child: usize, group: usize) -> Self {
        Self {
            id: id.to_owned().into(),
            child,
            group,
            protected: false,
            version: 0,
            placeholder: None,
        }
    }

    pub fn has_embed(text: &str) -> bool {
        // 嵌套在引用、列表中的围栏也能挂载原生卡片。
        ["```", "~~~"].into_iter().any(|marker| {
            text.match_indices(marker).any(|(at, _)| {
                let rest = text[at..]
                    .trim_start_matches(['`', '~'])
                    .trim_start_matches([' ', '\t']);
                let name = rest.split(char::is_whitespace).next().unwrap_or_default();
                ["html", "htm", "agent-embed", "html-widget", "generative-ui"]
                    .iter()
                    .any(|kind| name.eq_ignore_ascii_case(kind))
            })
        })
    }
}

pub(super) const TRACK_INSET: Pixels = px(4.);
pub(super) const TRACK_WIDTH: Pixels = Scrollbar::width();

#[derive(Clone)]
struct TimelineScrollbarHandle(ChatViewport);

impl ScrollbarHandle for TimelineScrollbarHandle {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        let mut bounds = self.0.timeline_scroll.bounds();
        bounds.size.width -= TRACK_INSET;
        bounds
    }

    fn offset(&self) -> Point<Pixels> {
        self.0.timeline_scroll.offset()
    }

    fn content_size(&self) -> Size<Pixels> {
        let mut size = self.0.timeline_scroll.content_size();
        if let Some(max) = self.0.layout.borrow().reclaimed_max {
            size.height = self.0.timeline_scroll.bounds().size.height + max;
        }
        size
    }

    fn set_offset(&self, mut next: Point<Pixels>) {
        let scroll = &self.0.timeline_scroll;
        let max = self
            .0
            .layout
            .borrow()
            .reclaimed_max
            .unwrap_or_else(|| scroll.max_offset().y);
        next.y = next.y.clamp(-max, px(0.));
        let previous = scroll.offset().y;
        if next.y == previous {
            return;
        }
        let mut layout = self.0.layout.borrow_mut();
        // 从补白向上拖时仍在浏览，只有向下抵达自然底部才恢复追底。
        if layout.follow && next.y < previous && -next.y >= (max - layout.tail_padding).max(px(0.))
        {
            layout.intent = ScrollIntent::Latest;
        } else {
            layout.intent = ScrollIntent::Browse;
        }
        layout.browse_anchor = None;
        layout.laid_out_offset = Some(next.y);
        scroll.set_offset(next);
    }

    fn start_drag(&self) {
        self.0.layout.borrow_mut().dragging = true;
    }

    fn end_drag(&self) {
        self.0.layout.borrow_mut().dragging = false;
    }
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

    pub(super) fn dragging(&self) -> bool {
        self.layout.borrow().dragging
    }

    pub(super) fn reset_drag(&self) {
        self.layout.borrow_mut().dragging = false;
    }

    pub(in crate::ui) fn tracking_rows(&self) -> bool {
        let state = self.layout.borrow();
        !state.dragging && matches!(state.intent, ScrollIntent::Browse)
    }

    #[cfg(test)]
    pub(in crate::ui) fn browsing_state(&self) -> (bool, usize) {
        let layout = self.layout.borrow();
        (
            matches!(layout.intent, ScrollIntent::Browse),
            layout.corrections,
        )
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
        let max = layout
            .reclaimed_max
            .unwrap_or_else(|| self.timeline_scroll.max_offset().y);
        let clamped = offset.clamp(-max, px(0.));
        // GPUI 在输入事件中写入偏移，预绘制才按新的滚动范围钳制。
        let (toward_bottom, browsing) = if let Some(margin) = legacy_margin {
            (
                clamped == -max || (clamped < previous && max + clamped <= margin),
                clamped > previous,
            )
        } else {
            let bottom = -(max - layout.tail_padding).max(px(0.));
            // 只比较上次实际布局与本次输入，范围变动及越界回弹不表示主动追底。
            // 临时补白使当前位置正好等于 max 时，向下滚仍然是有效的追底请求。
            (
                offset < previous && clamped <= bottom,
                clamped != previous.clamp(-max, px(0.)),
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
        layout.follow = follow;
        if !follow && matches!(layout.intent, ScrollIntent::Latest) {
            layout.intent = ScrollIntent::Browse;
        }
        self.observe_scroll(&mut layout, None);
        // 拖动时保留页面与补白，松手后的首帧再执行定位或追底，避免轨道中途塌缩。
        let target = match &layout.intent {
            ScrollIntent::AlignItem(id) if !layout.dragging => {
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
        if !layout.dragging && matches!(layout.intent, ScrollIntent::Latest) {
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

    pub(in crate::ui) fn window_rows(
        &self,
        rows: &mut [TimelineRow],
        column: &ReadingColumn,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut layout = self.layout.borrow_mut();
        if rows.len() < WINDOW_ROWS {
            layout.measured.clear();
            layout.row_style = None;
            return;
        }
        let theme = cx.theme();
        let style = RowStyle {
            width: column.width,
            outside_avatar: column.outside_avatar,
            rem: window.rem_size(),
            scale: window.scale_factor(),
            appearance: Palette::current(cx).key(),
            font: (theme.font_family.clone(), theme.font_size),
            mono: (theme.mono_font_family.clone(), theme.mono_font_size),
        };
        if layout.row_style.as_ref() != Some(&style) {
            layout.row_style = Some(style);
            layout.measured.clear();
            return;
        }
        let height = self.timeline_scroll.bounds().size.height;
        // 选区可能跨越多行，焦点可能在消息内的任意控件，保留完整的选择与焦点树。
        if height <= px(0.)
            || focus.contains_focused(window, cx)
            || gpui_kit::base::TextSelection::has_selection(window, cx)
        {
            return;
        }
        let target = match &layout.intent {
            ScrollIntent::AlignItem(id) if !layout.dragging => Some(id.as_str()),
            _ => None,
        };
        let top = if let Some(id) = target {
            let Some(item) = layout.measured.get(id) else {
                return;
            };
            item.top
        } else if matches!(layout.intent, ScrollIntent::Latest) && !layout.dragging {
            self.timeline_scroll.max_offset().y
        } else {
            -self.timeline_scroll.offset().y
        };
        let current = -self.timeline_scroll.offset().y;
        let mut start = top - height * 2.;
        // 巨大的末轮可能在本帧折叠。追底时至少保留它前一屏，避免底部突然露出占位。
        if matches!(layout.intent, ScrollIntent::Latest) && !layout.dragging {
            if let Some(tail) = layout.measured.get(&rows.last().unwrap().id) {
                start = start.min(tail.top - height);
            }
        }
        let end = top + height * 3.;
        let first = rows[0].group;
        let last = rows.last().unwrap().group;
        // 主对话按轮次整组决定，插件按消息决定。保留原有每个子项的索引和外边距。
        for group in rows.chunk_by_mut(|a, b| a.group == b.group) {
            if group[0].group == first
                || group[0].group == last
                || group.iter().any(|row| {
                    row.protected
                        || target == Some(row.id.as_ref())
                        || layout
                            .browse_anchor
                            .as_ref()
                            .is_some_and(|a| a.key == row.id.as_ref())
                        || layout.measured.get(&row.id).is_none_or(|old| {
                            // 跳转校正要到下一帧才生效，当前屏也要完整绘制。
                            let bottom = old.top + old.height;
                            old.protected
                                || old.version != row.version
                                || (old.top < end && bottom > start)
                                || (old.top < current + height && bottom > current)
                        })
                })
            {
                continue;
            }
            for row in group {
                row.placeholder = Some(layout.measured[&row.id].height);
            }
        }
    }

    pub(in crate::ui) fn measure(
        &self,
        mut content: TimelineContent,
        measure: TimelineMeasure,
        cx: &Context<TetherWindow>,
    ) -> MeasuredContent {
        let viewport = self.clone();
        let view = cx.weak_entity();
        let TimelineMeasure {
            items,
            reading_rows,
            target,
            on_anchor,
        } = measure;
        let mut layout = self.layout.borrow_mut();
        let reclaimed = layout.reclaimed_max.take().is_some();
        let scroll = &self.timeline_scroll;
        let browsing = !layout.dragging && matches!(layout.intent, ScrollIntent::Browse);
        // 仅为当前阅读位置补高，不能把上帧 min_h 产生的空白当成内容高度。
        let hold = browsing
            && layout.follow
            && !reclaimed
            && scroll.offset().y < px(0.)
            && !reading_rows.is_empty();
        if hold {
            if let Some(previous) = scroll.bounds_for_item(0) {
                let floor = scroll.bounds().bottom() - previous.top() - scroll.offset().y;
                content.layout = content.layout.min_h(floor.ceil());
            }
        }
        let anchor = layout
            .browse_anchor
            .as_ref()
            .filter(|_| browsing)
            .and_then(|anchor| {
                let row = reading_rows
                    .iter()
                    .find(|row| row.id.as_ref() == anchor.key)?;
                Some((
                    AnchorItem::track(content.children.get_mut(row.child)?),
                    anchor.top,
                    anchor.contains_top,
                ))
            });
        // 末项为固定底边距与定位补白，实际下沿不受父元素 min_h 影响。
        let tail_padding = layout.tail_padding;
        let probe = (hold || anchor.is_some()).then(|| {
            let tail = AnchorItem::track(content.children.last_mut().unwrap());
            let viewport = self.clone();
            canvas(
                move |bounds, window, _| {
                    let scroll = &viewport.timeline_scroll;
                    let mut offset = scroll.offset();
                    let mut lost_anchor = false;
                    if let Some((id, old_top, inside)) = &anchor {
                        let row = window.layout_bounds(id.get().unwrap());
                        let top = row.top() - bounds.top();
                        offset.y += window.pixel_snap(*old_top - top);
                        if *inside && row.bottom() + window.pixel_snap(offset.y) <= bounds.top() {
                            lost_anchor = true;
                            offset.y = -top;
                        }
                    }
                    let natural_bottom =
                        window.layout_bounds(tail.get().unwrap()).bottom() - tail_padding;
                    let max = (natural_bottom - bounds.bottom()).max(px(0.));
                    // 跳转定位的补白可供用户主动浏览，不计入内容收缩产生的空白。
                    let visible_end = natural_bottom + offset.y;
                    let gap = bounds.bottom() - visible_end - tail_padding;
                    // 小幅撤下计划或思考占位时保持原位。锚点折走或半屏以上都是
                    // 空白时，在子树生成命中区域前收回偏移，下一帧撤下 min_h。
                    if lost_anchor
                        || (offset.y < px(0.)
                            && (visible_end <= bounds.top() || gap > bounds.size.height / 2.))
                    {
                        offset.y = offset.y.clamp(-max, px(0.));
                        viewport.layout.borrow_mut().reclaimed_max = Some(max);
                        window.request_animation_frame();
                    }
                    if offset.y != scroll.offset().y {
                        scroll.set_offset(offset);
                        #[cfg(test)]
                        {
                            viewport.layout.borrow_mut().corrections += 1;
                        }
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0()
            .into_any_element()
        });
        drop(layout);
        let content = content.layout.children(content.children);
        let body = content.on_children_prepainted(move |children, window, cx| {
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
            // 实测位置随滚动、补高与页首插入更新。只保留本页，避免历史翻页后缓存无限增长。
            let mut restore_visible = false;
            if layout.row_style.is_some() {
                layout.measured.clear();
                for row in &reading_rows {
                    let Some(child) = children.get(row.child) else {
                        continue;
                    };
                    restore_visible |= row.placeholder.is_some()
                        && child.size.height > px(0.)
                        && child.top() < bounds.bottom()
                        && child.bottom() > bounds.top();
                    layout.measured.insert(
                        row.id.clone(),
                        RowBounds {
                            top: child.top() - origin,
                            height: child.size.height,
                            version: row.version,
                            protected: row.protected,
                        },
                    );
                }
            }
            // 内容缩短或窗口变高时，GPUI 会跳过无溢出轴的 MouseUp 监听。
            if layout.dragging && max <= px(0.) {
                layout.dragging = false;
                window.request_animation_frame();
            }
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
            } else if !layout.dragging
                && (layout.reclaimed_max.is_some()
                    || -offset <= (max - layout.tail_padding).max(px(0.)))
            {
                next_padding = px(0.);
            }

            let geometry_changed = window.pixel_snap(next_offset) != window.pixel_snap(offset)
                || next_padding != layout.tail_padding;
            let active_item =
                active.and_then(|index| items.iter().find(|item| item.index == index));
            if matches!(layout.intent, ScrollIntent::Browse) && !layout.dragging {
                layout.browse_anchor = reading_rows
                    .iter()
                    .find_map(|row| {
                        let child = children.get(row.child)?;
                        (child.top() <= bounds.top() && child.bottom() > bounds.top()).then(|| {
                            BrowseAnchor {
                                key: row.id.to_string(),
                                top: child.top() - origin,
                                contains_top: true,
                            }
                        })
                    })
                    .or_else(|| {
                        active_item.and_then(|item| {
                            children.get(item.child).map(|child| BrowseAnchor {
                                key: item.id.clone(),
                                top: child.top() - origin,
                                contains_top: false,
                            })
                        })
                    });
            }
            let anchor = if latest {
                Some(ReadingAnchor::Latest)
            } else {
                active_item.map(|item| ReadingAnchor::Turn(item.id.clone()))
            };
            let anchor = anchor.filter(|anchor| {
                on_anchor.is_some() && layout.last_anchor.as_ref() != Some(anchor)
            });
            if !restore_visible && !geometry_changed && !rail_changed && anchor.is_none() {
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
                if geometry_changed && viewport.timeline_scroll.offset().y == offset {
                    let mut layout = viewport.layout.borrow_mut();
                    if layout.dragging || layout.laid_out_offset != Some(offset) {
                        return;
                    }
                    #[cfg(test)]
                    {
                        layout.corrections += 1;
                    }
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
                if restore_visible || geometry_changed || rail_changed {
                    if let Some(view) = view.upgrade() {
                        cx.notify(view.entity_id());
                    }
                }
            });
        });
        MeasuredContent { body, probe }
    }
}

// 只转发原节点的布局 ID，不额外创建布局盒或改变 Markdown 的状态路径。
struct AnchorItem {
    child: AnyElement,
    id: Rc<Cell<Option<LayoutId>>>,
}
impl AnchorItem {
    fn track(child: &mut AnyElement) -> Rc<Cell<Option<LayoutId>>> {
        let id = Rc::new(Cell::new(None));
        *child = Self {
            child: std::mem::replace(child, div().into_any_element()),
            id: id.clone(),
        }
        .into_any();
        id
    }
}
impl Element for AnchorItem {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let id = self.child.request_layout(window, cx);
        self.id.set(Some(id));
        (id, ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

pub(in crate::ui) struct TimelineContent {
    layout: Div,
    children: Vec<AnyElement>,
}
pub(in crate::ui) struct MeasuredContent {
    body: Div,
    probe: Option<AnyElement>,
}

pub(in crate::ui) struct TimelineItem {
    pub id: String,
    pub index: usize,
    pub child: usize,
}

pub(in crate::ui) type OnReadingAnchor = Rc<dyn Fn(ReadingAnchor, &ChatViewport, &mut App)>;

pub(in crate::ui) struct TimelineMeasure {
    pub items: Vec<TimelineItem>,
    pub reading_rows: Vec<TimelineRow>,
    pub target: Option<usize>,
    pub on_anchor: Option<OnReadingAnchor>,
}

pub(in crate::ui) fn timeline_content(
    header: Vec<AnyElement>,
    items: Vec<AnyElement>,
    footer: Vec<AnyElement>,
    empty: Option<AnyElement>,
    gap: Pixels,
    tail_padding: Pixels,
) -> TimelineContent {
    let layout = v_flex()
        .w_full()
        .mx_auto()
        .gap(gap)
        .when(empty.is_some(), |content| content.min_h_full());
    let mut children = header;
    children.extend(items);
    if let Some(empty) = empty {
        children.push(
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(empty)
                .into_any_element(),
        );
    }
    children.extend(footer);
    children.push(div().pt_4().child(div().h(tail_padding)).into_any_element());
    TimelineContent { layout, children }
}

pub(in crate::ui) struct Timeline {
    pub id: SharedString,
    pub selector: &'static str,
    pub viewport: ChatViewport,
    pub focus: FocusHandle,
    pub content: MeasuredContent,
    pub column: ReadingColumn,
    pub rail: Option<super::minimap::Minimap>,
    pub sync_embeds: bool,
}

impl Timeline {
    pub fn render(self, cx: &Context<TetherWindow>) -> Div {
        let thumb = cx.theme().scrollbar_thumb;
        let hover = cx.theme().scrollbar_thumb_hover;
        let scrollbar = Scrollbar::vertical(&TimelineScrollbarHandle(self.viewport.clone()))
            .id(SharedString::from(format!(
                "timeline-scrollbar:{}",
                self.id
            )))
            .mode(ScrollbarMode::Always)
            .styles(|styles| {
                styles
                    .track(|s| {
                        s.width(TRACK_WIDTH)
                            .bg(transparent_black())
                            .border_color(transparent_black())
                    })
                    .track_hover(|s| s.bg(transparent_black()).border_color(transparent_black()))
                    .track_active(|s| s.bg(transparent_black()).border_color(transparent_black()))
                    .thumb(|s| s.bg(thumb).radius(px(4.)))
                    .thumb_hover(|s| s.bg(hover).radius(px(4.)))
                    .thumb_active(|s| s.bg(hover).radius(px(4.)))
            });
        let timeline = v_flex().relative().flex_1().min_w_0().min_h_0();
        #[cfg(target_os = "macos")]
        let timeline = timeline.when(self.sync_embeds, |timeline| {
            let view = cx.weak_entity();
            let preview = self.rail.as_ref().and_then(|rail| rail.preview_bounds);
            let scroll = self.viewport.timeline_scroll.clone();
            timeline.child(
                canvas(
                    |_, _, _| (),
                    move |_, (), _, cx| {
                        if let Some(view) = view.upgrade() {
                            view.read(cx)
                                .embed_webviews
                                .borrow_mut()
                                .set_timeline_viewport(scroll.bounds(), preview);
                        }
                    },
                )
                .absolute(),
            )
        });
        #[cfg(not(target_os = "macos"))]
        let _ = self.sync_embeds;
        timeline
            .child(self.column.measure)
            .children(self.content.probe)
            .child(
                div()
                    .id(self.id)
                    .track_focus(&self.focus)
                    .debug_selector(move || self.selector.into())
                    .flex_1()
                    .min_h_0()
                    .pl(self.column.left)
                    .pr(self.column.right)
                    .pt_5()
                    .overflow_y_scroll()
                    .track_scroll(&self.viewport.timeline_scroll)
                    .child(self.content.body.max_w(self.column.limit)),
            )
            .when_some(self.rail, |timeline, rail| {
                timeline
                    .child(rail.trigger.on_key_down(move |event, window, cx| {
                        if event.keystroke.key == "escape" {
                            self.focus.focus(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .children(rail.preview)
            })
            .child(
                div()
                    .absolute()
                    .right(TRACK_INSET)
                    .top_0()
                    .bottom_0()
                    .w(TRACK_WIDTH)
                    .debug_selector(|| "timeline-scrollbar".into())
                    .child(scrollbar),
            )
    }
}

#[cfg(test)]
pub(in crate::ui) fn hover_minimap(visual: &mut VisualTestContext) {
    let trigger = visual.debug_bounds("turn-minimap-trigger").unwrap();
    visual.simulate_mouse_move(trigger.center(), None, Default::default());
    for _ in 0..2 {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert!(visual.debug_bounds("turn-minimap").is_some());
}

#[cfg(test)]
pub(in crate::ui) fn painted_thumb(visual: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    let track = visual.debug_bounds("timeline-scrollbar").unwrap();
    visual.update(|window, cx| {
        let scale = window.scale_factor();
        let track = track.scale(scale);
        crate::test_support::painted_bounds(window.painted_quads().iter().filter(|quad| {
            track.contains(&quad.bounds.center())
                && (quad.background == cx.theme().scrollbar_thumb.into()
                    || quad.background == cx.theme().scrollbar_thumb_hover.into())
        }))
        .map(|bounds| bounds.map(|v| px(v.0 / scale)))
    })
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
