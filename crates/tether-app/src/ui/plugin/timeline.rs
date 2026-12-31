use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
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
    ChatMessageAppearance, ChatMessageBlock, ChatMessageRole, ChatMinimapItem, ChatTimeline,
    ChatTimelinePresentation, Tone, UiNode,
};

use crate::ui::{
    chat::{
        minimap::{ChatMinimapEntry, Jump},
        timeline::{
            timeline_content, ChatViewport, ReadingColumn, Timeline, TimelineItem, TimelineMeasure,
            TimelineRow, WINDOW_ROWS,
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

#[derive(Default)]
pub(super) struct TimelineIndex<'a> {
    positions: HashMap<&'a str, usize>,
    messages: HashMap<&'a str, (ChatMessageRole, usize)>,
}

impl<'a> TimelineIndex<'a> {
    pub(super) fn record(&mut self, child: &'a UiNode, position: usize, rail: bool) {
        let Some(key) = child.key() else { return };
        self.positions.insert(key, position);
        if rail {
            if let UiNode::ChatMessage(message) = child {
                let length = message
                    .blocks
                    .iter()
                    .flatten()
                    .map(|block| match block {
                        ChatMessageBlock::Text { text, .. }
                        | ChatMessageBlock::Markdown { text, .. } => text.trim().chars().count(),
                        _ => 0,
                    })
                    .sum();
                self.messages.insert(key, (message.role, length));
            }
        }
    }

    pub(super) fn entry<'b>(&self, item: &'b ChatMinimapItem) -> ChatMinimapEntry<'b> {
        let loaded = item.loaded.unwrap_or(true) && self.positions.contains_key(item.id.as_str());
        let meta = self.messages.get(item.id.as_str()).filter(|_| loaded);
        ChatMinimapEntry {
            id: &item.id,
            preview: &item.preview,
            source: None,
            turn_number: None,
            is_user: item.role.or_else(|| meta.map(|(role, _)| *role))
                == Some(ChatMessageRole::User),
            length: item
                .length
                .map(|n| n as usize)
                .or_else(|| meta.map(|(_, len)| *len)),
            loaded,
            accent: item.accent.unwrap_or(false),
            substantial: item.substantial.unwrap_or(false),
            can_load: item.on_jump_unloaded_action_id.is_some(),
        }
    }
}

impl PluginRenderer<'_, '_> {
    fn timeline_rows<'a>(&self, node: &'a ChatTimeline) -> Vec<TimelineRow> {
        use tether_core::{SessionEventKind, SessionStatus};
        use tether_plugins::ui::TurnStreamPart;

        // 群聊的多条消息可以引用同一会话。只在引用正文时检查原生卡片，每个会话扫描一次。
        let mut sessions = HashMap::new();
        let mut embeds = HashMap::new();
        let mut pin_source = |session: &'a str, request: &str, content: bool| {
            let Some(row) = *sessions.entry(session).or_insert_with(|| {
                self.console
                    .sessions
                    .iter()
                    .find(|row| row.session.id == session)
            }) else {
                return false;
            };
            (row.session.status == SessionStatus::Running
                && row.events().last().and_then(|e| e.request_id.as_deref()) == Some(request))
                || row
                    .pending_approval
                    .as_ref()
                    .is_some_and(|a| a.request_id == request)
                || row
                    .pending_question
                    .as_ref()
                    .is_some_and(|q| q.request_id == request)
                || (content
                    && embeds
                        .entry(session)
                        .or_insert_with(|| {
                            row.events()
                                .iter()
                                .filter_map(|event| {
                                    let text = match &event.kind {
                                        SessionEventKind::AssistantDelta { text } => text,
                                        SessionEventKind::Completed { summary, .. } => summary,
                                        _ => return None,
                                    };
                                    event
                                        .request_id
                                        .as_deref()
                                        .filter(|_| TimelineRow::has_embed(text))
                                })
                                .collect::<HashSet<_>>()
                        })
                        .contains(request))
        };
        let mut rows = Vec::with_capacity(node.items.len());
        for (index, child) in node.items.iter().enumerate() {
            let Some(id) = child.key() else { continue };
            // 表头和条件节点会改变真实子项下标，挂载时再写入。
            let mut row = TimelineRow::new(id, index, index);
            let UiNode::ChatMessage(message) = child else {
                row.protected = true;
                rows.push(row);
                continue;
            };
            if node.items.len() < WINDOW_ROWS {
                rows.push(row);
                continue;
            }
            let opened = self
                .widgets
                .message_disclosures
                .get(format!("key/{id}").as_str())
                .is_some_and(|items| !items.borrow().is_empty());
            let mut signature = DefaultHasher::new();
            message.collapsed.hash(&mut signature);
            message.collapsed_preview.hash(&mut signature);
            message.content.hash(&mut signature);
            row.protected = opened
                || message.highlighted == Some(true)
                || node.minimap.first().is_some_and(|entry| entry.id == id)
                || node.minimap.last().is_some_and(|entry| entry.id == id)
                || message.status_detail.is_some()
                || message
                    .sender
                    .as_ref()
                    .is_some_and(|sender| sender.badges.iter().any(|b| b.dot == Some(true)))
                || message.process_groups.iter().flatten().any(|g| g.live)
                || message
                    .content
                    .as_deref()
                    .is_some_and(TimelineRow::has_embed)
                || message.source_turn.as_ref().is_some_and(|source| {
                    pin_source(&source.session_id, &source.request_id, false)
                });
            for action in message.actions.iter().chain(&message.tags) {
                action.visit(&mut |child| {
                    row.protected |= matches!(
                        child,
                        UiNode::Input { .. }
                            | UiNode::Textarea { .. }
                            | UiNode::ChatComposer(_)
                            | UiNode::DiffEditor(_)
                            | UiNode::Collapsible { .. }
                            | UiNode::ChatTimeline(_)
                            | UiNode::ChatMessage(_)
                            | UiNode::Markdown { .. }
                    );
                });
            }
            for block in message.blocks.iter().flatten() {
                std::mem::discriminant(block).hash(&mut signature);
                row.protected |= match block {
                    ChatMessageBlock::Markdown { text, .. }
                    | ChatMessageBlock::Text { text, .. } => {
                        text.hash(&mut signature);
                        TimelineRow::has_embed(text)
                    }
                    ChatMessageBlock::Custom { .. } => true,
                    ChatMessageBlock::Status {
                        thinking,
                        tone,
                        detail,
                        ..
                    } => {
                        detail.hash(&mut signature);
                        *thinking == Some(true) || *tone == Some(Tone::Warning)
                    }
                    ChatMessageBlock::ProcessGroup { group, .. } => group.live,
                    ChatMessageBlock::Diff { collapsed, .. } => {
                        collapsed.hash(&mut signature);
                        false
                    }
                    ChatMessageBlock::Terminal {
                        live, collapsed, ..
                    } => {
                        collapsed.hash(&mut signature);
                        *live == Some(true)
                    }
                    ChatMessageBlock::TurnStream {
                        session_id,
                        request_id,
                        include,
                        ..
                    } => pin_source(
                        session_id,
                        request_id,
                        include
                            .as_ref()
                            .is_none_or(|parts| parts.contains(&TurnStreamPart::Content)),
                    ),
                    _ => false,
                };
            }
            row.version = signature.finish();
            rows.push(row);
        }
        rows
    }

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
        let rail = node.minimap.len() >= 2;
        let viewport = &view.viewport;
        let follow = node.stick_to_bottom.unwrap_or(true);
        let target_index = |id: &str| {
            if rail {
                node.minimap.iter().position(|item| {
                    item.id == id
                        && item.loaded.unwrap_or(true)
                        && node.items.iter().any(|node| node.key() == Some(id))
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
        // 显式定位和补页必须先于窗口选择，首帧即构建目标的真实内容。
        let (_, target, tail_padding) = if rail {
            viewport.prepare(
                node.minimap.iter().map(|item| Some(item.id.as_str())),
                node.minimap.len(),
                follow,
            )
        } else {
            viewport.prepare(node.items.iter().map(UiNode::key), node.items.len(), follow)
        };
        let mut reading_rows = if node.items.len() >= WINDOW_ROWS || viewport.tracking_rows() {
            self.timeline_rows(node)
        } else {
            Vec::new()
        };
        viewport.window_rows(
            &mut reading_rows,
            &column,
            &view.focus,
            self.window,
            self.cx,
        );
        let mut row_iter = reading_rows.iter_mut().peekable();
        let mut timeline_index = TimelineIndex::default();
        for (index, child) in node.items.iter().enumerate() {
            let child_index = header.len() + items.len();
            let tracked = row_iter.next_if(|row| row.group == index);
            let fallback = || SharedString::from(format!("{path}/items/{index}"));
            let UiNode::ChatMessage(message) = child else {
                previous = None;
                if let Some(element) = self.node(child, fallback(), false) {
                    timeline_index.record(child, child_index, rail);
                    if let Some(row) = tracked {
                        row.child = child_index;
                    }
                    items.push(element);
                } else if let Some(row) = tracked {
                    row.child = usize::MAX;
                }
                continue;
            };
            let placeholder = tracked.and_then(|row| {
                row.child = child_index;
                row.placeholder
            });
            timeline_index.record(child, child_index, rail);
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

            // 时间线的非消息节点沿用 12px 基础间距，发言按实际相邻关系调节。
            let gap = if continuation {
                -6.
            } else if index > 0 && (previous.is_some() || sender.is_some()) {
                6.
            } else {
                0.
            };
            let row = div().mt(px(gap));
            let row = if let Some(height) = placeholder {
                row.debug_selector(|| format!("chat-placeholder:{index}"))
                    .h(height)
                    .flex_shrink_0()
            } else {
                row.debug_selector(|| format!("chat-row:{index}"))
                    .child(self.chat_message_row(message, key, column.outside_avatar, continuation))
            };
            items.push(row.into_any_element());
            previous = sender;
        }
        reading_rows.retain(|row| row.child != usize::MAX);
        let empty = node
            .empty_state
            .as_deref()
            .filter(|_| items.is_empty())
            .and_then(|empty| self.node(empty, format!("{path}/empty").into(), false));
        let positions = &timeline_index.positions;
        let mut measured = if rail {
            node.minimap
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
                .collect::<Vec<_>>()
        } else {
            node.items
                .iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    let id = item.key()?;
                    Some(TimelineItem {
                        id: id.to_owned(),
                        index,
                        child: *positions.get(id)?,
                    })
                })
                .collect()
        };
        measured.sort_by_key(|item| item.child);
        let content = timeline_content(header, items, footer, empty, px(12.), tail_padding);
        let content = viewport.measure(
            content,
            TimelineMeasure {
                items: measured,
                reading_rows,
                target,
                on_anchor: None,
            },
            self.cx,
        );
        let rail = rail.then(|| {
            let entries = node.minimap.iter().map(|item| timeline_index.entry(item));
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
