use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    base::h_flex,
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        Sizable,
    },
    *,
};
use tether_plugins::ui::{
    ChatMessageAppearance, ChatMessageBlock, ChatMessageRole, ChatTimeline,
    ChatTimelinePresentation, Tone, UiNode,
};

use crate::ui::{
    chat::{
        minimap::{ChatMinimapEntry, Jump},
        timeline::{
            timeline_content, ChatViewport, ReadingColumn, Timeline, TimelineItem, TimelineMeasure,
        },
    },
    markdown::RenderCache,
    reading_position::ReadingAnchor,
};

use super::{Palette, PluginRenderer, Surface};
use tether_plugins::PluginSlot;

const RECENT_ANCHORS: usize = 32;

struct PendingPage {
    id: String,
    from: Arc<()>,
}

#[derive(Clone)]
pub(super) struct TimelineView {
    pub(super) viewport: ChatViewport,
    focus: FocusHandle,
    last_scroll_revision: Rc<Cell<u64>>,
    pending_page: Rc<RefCell<Option<PendingPage>>>,
}

pub(super) type TimelineCache = RenderCache<SharedString, TimelineView>;

impl PluginRenderer<'_, '_> {
    pub(super) fn render_chat_timeline(
        &mut self,
        node: &ChatTimeline,
        path: SharedString,
    ) -> AnyElement {
        let anchor = SharedString::from(node.anchor_key.clone().unwrap_or_default());
        let scope = SharedString::from(format!("{}:{path}:{anchor}", path.len()));
        let cache = self
            .widgets
            .timeline_views
            .entry(path.clone())
            .or_insert_with(|| TimelineCache::new(RECENT_ANCHORS, usize::MAX));
        let view = if let Some(view) = cache.get_mut(&anchor) {
            view.clone()
        } else {
            let view = TimelineView {
                viewport: ChatViewport::new(ReadingAnchor::Latest),
                focus: self.cx.focus_handle(),
                last_scroll_revision: Rc::default(),
                pending_page: Rc::default(),
            };
            cache.insert(anchor, view.clone(), 0);
            view
        };

        let mut header = Vec::new();
        if node.presentation == Some(ChatTimelinePresentation::Terminal) {
            let palette = Palette::current(self.cx);
            let handoff = node.terminal_session_id.as_ref().and_then(|id| {
                self.console
                    .sessions
                    .iter()
                    .any(|row| row.session.id == *id)
                    .then(|| {
                        let id = id.clone();
                        Button::new("timeline-terminal-handoff")
                            .small()
                            .ghost()
                            .label("在系统终端打开")
                            .on_click(self.cx.listener(move |view, _, _, cx| {
                                view.open_session_terminal(&id, cx);
                            }))
                    })
            });
            header.push(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(
                        Label::new("当前显示结构化时间线")
                            .text_xs()
                            .text_color(palette.text_secondary),
                    )
                    .children(handoff)
                    .into_any_element(),
            );
        }
        let column = ReadingColumn::new(scope.clone().into(), self.window, self.cx);
        let mut render_nodes = |slot: &str, nodes: &[UiNode]| {
            nodes
                .iter()
                .enumerate()
                .filter_map(|(index, child)| {
                    self.node(child, format!("{path}/{slot}/{index}").into(), false)
                })
                .collect::<Vec<_>>()
        };
        header.extend(render_nodes("header", &node.header));
        let footer = render_nodes("footer", &node.footer);
        let mut items = Vec::with_capacity(node.items.len());
        let mut previous = None;
        for (index, child) in node.items.iter().enumerate() {
            let fallback = || SharedString::from(format!("{path}/items/{index}"));
            let UiNode::ChatMessage(message) = child else {
                previous = None;
                items.extend(self.node(child, fallback(), false));
                continue;
            };
            let sender = message
                .sender
                .as_ref()
                .filter(|_| message.role == ChatMessageRole::Assistant)
                .map(|sender| sender.name.as_str());
            let continuation = sender.is_some()
                && sender == previous
                && message.reply_to.is_none()
                && !message.blocks.iter().flatten().any(|block| {
                    matches!(
                        block,
                        ChatMessageBlock::Quote { .. }
                            | ChatMessageBlock::Status {
                                tone: Some(Tone::Danger | Tone::Warning),
                                ..
                            }
                    )
                })
                && !matches!(
                    message.appearance,
                    Some(ChatMessageAppearance::Danger | ChatMessageAppearance::Warning)
                )
                && !matches!(message.status_tone, Some(Tone::Danger | Tone::Warning))
                && !matches!(message.card_tone, Some(Tone::Danger | Tone::Warning));
            // 与单独的 chat_message 同用 key，分页及合并不能重置过程展开状态。
            let key = message
                .key
                .as_ref()
                .map_or_else(fallback, |key| format!("key/{key}").into());
            self.widgets.rendered_widgets.insert(key.clone());
            let row = self.chat_message_row(message, key, column.outside_avatar, continuation);
            // 时间线的非消息节点沿用 12px 基础间距，发言按实际相邻关系调节。
            let gap = if continuation {
                -6.
            } else if index > 0 && (previous.is_some() || sender.is_some()) {
                6.
            } else {
                0.
            };
            items.push(
                div()
                    .debug_selector(|| format!("chat-row:{index}"))
                    .mt(px(gap))
                    .child(row)
                    .into_any_element(),
            );
            previous = sender;
        }
        let empty = node
            .empty_state
            .as_deref()
            .filter(|_| items.is_empty())
            .and_then(|empty| self.node(empty, format!("{path}/empty").into(), false));
        let header_len = header.len();
        let positions: HashMap<_, _> = node
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| item.key().map(|key| (key, header_len + index)))
            .collect();
        let viewport = &view.viewport;
        let follow = node.stick_to_bottom.unwrap_or(true);
        let rail = node.minimap.len() >= 2;
        let target_index = |id: &str| {
            if rail {
                node.minimap.iter().position(|item| {
                    item.id == id && item.loaded.unwrap_or(true) && positions.contains_key(id)
                })
            } else {
                node.items.iter().position(|item| item.key() == Some(id))
            }
        };
        if let Some((revision, id)) = node
            .scroll_to_revision
            .filter(|rev| *rev > view.last_scroll_revision.get())
            .zip(node.scroll_to_item.as_deref())
        {
            // 显式定位覆盖旧分页请求，目标进入当前页后才消费版本。
            view.pending_page.borrow_mut().take();
            if let Some(index) = target_index(id) {
                viewport.jump(index, id, false);
                view.last_scroll_revision.set(revision);
            }
        } else if let Some(PendingPage { id, .. }) = view
            .pending_page
            .borrow_mut()
            .take_if(|pending| !Arc::ptr_eq(&pending.from, &node.page_identity))
        {
            if let Some(index) = target_index(&id) {
                viewport.jump(index, &id, false);
            } else {
                viewport.browse_page(follow);
            }
        }
        let (target, tail_padding, mut measured) = if rail {
            let (_, target, tail_padding) = viewport.prepare(
                node.minimap.iter().map(|item| Some(item.id.as_str())),
                node.minimap.len(),
                follow,
            );
            let items = node
                .minimap
                .iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    let child = positions.get(item.id.as_str()).copied()?;
                    item.loaded.unwrap_or(true).then(|| TimelineItem {
                        id: item.id.clone(),
                        index,
                        child,
                    })
                })
                .collect::<Vec<_>>();
            (target, tail_padding, items)
        } else {
            let (_, target, tail_padding) =
                viewport.prepare(node.items.iter().map(UiNode::key), node.items.len(), follow);
            let items = node
                .items
                .iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    let id = item.key()?.to_owned();
                    Some(TimelineItem {
                        id,
                        index,
                        child: header_len + index,
                    })
                })
                .collect();
            (target, tail_padding, items)
        };
        measured.sort_by_key(|item| item.child);
        let content = timeline_content(header, items, footer, empty, px(12.), tail_padding);
        let content = viewport.measure(
            content,
            TimelineMeasure {
                items: measured,
                reading_rows: if viewport.tracking_rows() {
                    node.items
                        .iter()
                        .enumerate()
                        .filter_map(|(index, item)| {
                            item.key().map(|key| (key.to_owned(), header_len + index))
                        })
                        .collect()
                } else {
                    Vec::new()
                },
                target,
                on_anchor: None,
            },
            self.cx,
        );
        let rail = rail.then(|| {
            let entries = node.minimap.iter().map(|item| ChatMinimapEntry {
                id: &item.id,
                preview: &item.preview,
                source: None,
                loaded: item.loaded.unwrap_or(true) && positions.contains_key(item.id.as_str()),
                accent: item.accent.unwrap_or(false),
                substantial: item.substantial.unwrap_or(false),
                can_load: item.on_jump_unloaded_action_id.is_some(),
            });
            let unloaded: Vec<_> = node
                .minimap
                .iter()
                .map(|item| {
                    item.on_jump_unloaded_action_id.as_ref().map(|action| {
                        (
                            action.clone(),
                            item.on_jump_unloaded_payload.clone().unwrap_or_default(),
                        )
                    })
                })
                .collect();
            let count = node.minimap.len();
            let handle = self.cx.weak_entity();
            let jump_viewport = viewport.clone();
            let plugin = self.plugin.to_owned();
            let origin = self.slot.origin();
            let pending_page = view.pending_page.clone();
            let from = node.page_identity.clone();
            let jump: Jump = Rc::new(move |index, id, loaded, cx| {
                let _ = handle.update(cx, |view, cx| {
                    if loaded {
                        pending_page.borrow_mut().take();
                        jump_viewport.jump(index, id, follow && index + 1 == count);
                    } else if let Some((action, payload)) = &unloaded[index] {
                        jump_viewport.browse_page(follow);
                        *pending_page.borrow_mut() = Some(PendingPage {
                            id: id.to_owned(),
                            from: from.clone(),
                        });
                        view.plugin_action(&plugin, action, payload.clone(), origin, |_| {}, cx);
                    }
                    cx.notify();
                });
            });
            viewport.rail(
                &scope,
                entries,
                jump,
                column.rail_inset,
                self.window,
                self.cx,
            )
        });

        Timeline {
            id: scope,
            selector: "plugin-node:chat-timeline",
            column,
            viewport: view.viewport,
            focus: view.focus,
            content,
            rail,
            sync_embeds: self.slot == Surface::Slot(PluginSlot::MainView),
        }
        .render(self.cx)
        .into_any_element()
    }
}
