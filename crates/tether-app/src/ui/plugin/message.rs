use std::{collections::HashMap, rc::Rc};

use gpui_kit::{
    base::{h_flex, v_flex},
    component::Icon,
    prelude::FluentBuilder,
    *,
};
use tether_plugins::ui::{
    ChatCardTint, ChatMessage, ChatMessageAppearance, ChatMessageBlock as Block, ChatMessageRole,
    Tone, TurnStreamPart,
};

use crate::ui::chat::{
    blocks::{self, BlockView, Projection},
    message::{image_thumbnail, sender_header, Message},
    process::{self, DisclosureState},
};

use super::{plugin_icon, tone_color, Palette, PluginRenderer};

impl PluginRenderer<'_, '_> {
    pub(super) fn render_chat_message(
        &mut self,
        node: &ChatMessage,
        path: SharedString,
    ) -> AnyElement {
        self.chat_message_row(node, path, false, false)
    }

    pub(super) fn chat_message_row(
        &mut self,
        node: &ChatMessage,
        path: SharedString,
        outside_avatar: bool,
        continuation: bool,
    ) -> AnyElement {
        let action_nodes = |nodes: &[tether_plugins::UiNode], slot: &str, renderer: &mut Self| {
            nodes
                .iter()
                .enumerate()
                .filter_map(|(index, child)| {
                    renderer.node(child, format!("{path}/{slot}/{index}").into(), false)
                })
                .collect()
        };
        let console = self.console;
        let (_, workspace, file_source) = match &node.source_turn {
            Some(source) => blocks::source(console, &source.session_id),
            None => (None, self.markdown_workspace, self.file_source.clone()),
        };
        let outer_workspace = self.markdown_workspace;
        self.markdown_workspace = workspace;
        let outer_source = std::mem::replace(&mut self.file_source, file_source);
        let actions = action_nodes(&node.actions, "actions", self);
        let tags = action_nodes(&node.tags, "tags", self);

        let scope = format!("plugin/{}/{:?}/{path}/", self.plugin, self.slot);
        let mut message = Message::new(&scope, node.role);
        message.appearance = node.appearance.unwrap_or(ChatMessageAppearance::Plain);
        let portrait = node
            .sender
            .as_ref()
            .filter(|_| !continuation || node.card_tint == Some(ChatCardTint::Avatar))
            .and_then(|sender| sender.avatar_src.as_deref())
            .and_then(|path| crate::ui::avatar::Portrait::file(path, workspace));
        message.card_tone = tone_color(node.card_tone.map(Tone::as_str), self.cx);
        if !matches!(
            message.appearance,
            ChatMessageAppearance::Danger | ChatMessageAppearance::Warning
        ) && !matches!(node.card_tone, Some(Tone::Danger | Tone::Warning))
        {
            message.card_tone = match node.card_tint {
                Some(ChatCardTint::Avatar) => node.sender.as_ref().and_then(|sender| {
                    crate::ui::avatar::accent_color(
                        portrait.as_ref(),
                        sender.avatar_seed.as_deref(),
                        sender.avatar_variant,
                        self.window,
                        self.cx,
                    )
                }),
                Some(ChatCardTint::Accent) => Some(Palette::current(self.cx).accent),
                None => None,
            }
            .or(message.card_tone);
        }
        message.hover_actions =
            node.actions_visibility == Some(tether_plugins::ui::ChatActionsVisibility::Hover);
        message.workspace = workspace;
        message.file_source = self.file_source.clone();
        message.surface = node.surface;
        message.content = node.content.as_deref();
        message.format = node.content_format;
        message.collapsed = node.collapsed.unwrap_or(false);
        message.collapsed_preview = node.collapsed_preview.as_deref();
        message.directions = &node.directions;
        message.quote = node
            .reply_to
            .as_ref()
            .map(|quote| quote.label.as_str())
            .filter(|text| !text.trim().is_empty());
        message.status = node
            .status_detail
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .map(|text| (text, node.status_tone.unwrap_or(Tone::Muted)));
        message.timestamp = node.timestamp.as_deref().filter(|_| !continuation);
        message.copy_text = node.copy_text.as_deref();
        message.actions = actions;
        message.tags = tags;
        message.accent = tone_color(
            node.sender
                .as_ref()
                .and_then(|s| s.avatar_tone)
                .map(Tone::as_str),
            self.cx,
        );
        if let Some(sender) = node.sender.as_ref().filter(|_| !continuation) {
            message.outside_avatar =
                outside_avatar && node.role == tether_plugins::ui::ChatMessageRole::Assistant;
            message.avatar_shape = sender.avatar_shape.unwrap_or(message.avatar_shape);
            let icon = sender.icon.as_deref().and_then(plugin_icon);
            let icon_size = px(if message.outside_avatar { 19. } else { 13. });
            let initial = sender.name.chars().next();
            if icon.is_some()
                || initial.is_some()
                || sender.avatar_src.is_some()
                || sender.avatar_seed.is_some()
            {
                message.avatar = Some(crate::ui::avatar::resolved_portrait(
                    portrait,
                    sender.avatar_seed.as_deref(),
                    sender.avatar_variant,
                    message.avatar_radius(),
                    move || {
                        h_flex()
                            .size_full()
                            .justify_center()
                            .children(icon.map(|icon| Icon::new(icon).size(icon_size)))
                            .children(initial.filter(|_| icon.is_none()).map(|c| c.to_string()))
                            .into_any_element()
                    },
                ));
            }
            message.header = Some(
                sender_header(
                    &sender.name,
                    sender.subtitle.as_deref(),
                    sender.model.as_deref(),
                    &sender.badges,
                    self.cx,
                )
                .into_any_element(),
            );
        }

        if !message.collapsed {
            let opened = self
                .widgets
                .message_disclosures
                .entry(path.clone())
                .or_default()
                .clone();
            let expanded = |key: &str| opened.borrow().contains(key);
            let toggle = opened.clone();
            let view = self.cx.weak_entity();
            let cache = self.widgets.inline_diffs.clone();
            let compact = message.appearance == ChatMessageAppearance::Compact;
            let state = DisclosureState {
                view: BlockView {
                    workspace,
                    file_source: &message.file_source,
                    compact,
                    user: node.role == ChatMessageRole::User,
                    thumbnails: self.thumbnails,
                    cache: &cache,
                },
                scope: &scope,
                expanded: &expanded,
                toggle: Rc::new(move |key, cx| {
                    let mut expanded = toggle.borrow_mut();
                    if !expanded.remove(key) {
                        expanded.insert(key.to_owned());
                    }
                    if let Some(view) = view.upgrade() {
                        cx.notify(view.entity_id());
                    }
                }),
            };
            if let Some(blocks) = &node.blocks {
                let mut projections = HashMap::new();
                for (index, block) in blocks.iter().enumerate() {
                    let id = blocks::scope(&scope, block, index);
                    let expanded = |item: &str| (state.expanded)(&format!("{id}{item}"));
                    let prefix = id.clone();
                    let toggle = state.toggle.clone();
                    let scoped = DisclosureState {
                        view: state.view,
                        scope: &id,
                        expanded: &expanded,
                        toggle: Rc::new(move |item, cx| toggle(&format!("{prefix}{item}"), cx)),
                    };

                    let elements: Vec<_> = match block {
                        Block::Custom { node } => self
                            .node(node, id.clone().into(), false)
                            .into_iter()
                            .collect(),
                        Block::TurnStream {
                            session_id,
                            request_id,
                            segment,
                            include,
                            ..
                        } => {
                            if include.as_ref().is_some_and(Vec::is_empty) {
                                continue;
                            }
                            projections
                                .entry((session_id, request_id, *segment))
                                .or_insert_with(|| {
                                    Projection::new(console, session_id, request_id, *segment)
                                })
                                .render(include.as_deref(), &scoped, compact, self.window, self.cx)
                        }
                        Block::Text { text, .. }
                            if blocks.len() == 1
                                && node.role == ChatMessageRole::System
                                && node.appearance.is_none()
                                && node.surface.is_none() =>
                        {
                            message.content = Some(text);
                            continue;
                        }
                        _ => scoped
                            .view
                            .render(
                                blocks::BlockRef::Message(block),
                                &scoped,
                                self.window,
                                self.cx,
                            )
                            .into_iter()
                            .collect(),
                    };
                    if !elements.is_empty() {
                        message.blocks.push(
                            v_flex()
                                .id(SharedString::from(id))
                                .min_w_0()
                                .gap_2()
                                .children(elements)
                                .into_any_element(),
                        );
                    }
                }
            } else {
                let palette = Palette::current(self.cx);
                message.images = node
                    .images
                    .iter()
                    .enumerate()
                    .filter_map(|(index, image)| {
                        let path = if image.path.is_absolute() {
                            image.path.clone()
                        } else {
                            workspace?.join(&image.path)
                        };
                        Some(image_thumbnail(
                            self.thumbnails,
                            index,
                            &path,
                            image.alt.as_deref(),
                            &message.file_source,
                            palette,
                            self.cx,
                        ))
                    })
                    .collect();

                let projection = node
                    .source_turn
                    .as_ref()
                    .filter(|_| node.process_groups.is_none() || node.changed_files.is_none())
                    .map(|source| {
                        Projection::new(
                            console,
                            &source.session_id,
                            &source.request_id,
                            source.segment,
                        )
                    });
                message.changed_files = node
                    .changed_files
                    .as_deref()
                    .or_else(|| projection.as_ref().map(Projection::changed_files))
                    .unwrap_or_default();

                if let Some(groups) = &node.process_groups {
                    message.processes = groups
                        .iter()
                        .filter_map(|group| {
                            process::render_explicit(group, &state, self.window, self.cx)
                        })
                        .map(IntoElement::into_any_element)
                        .collect();
                } else if let Some(turn) = projection {
                    message.processes = turn.render(
                        Some(&[TurnStreamPart::Process]),
                        &state,
                        false,
                        self.window,
                        self.cx,
                    );
                    // 显式 process_groups（包括空数组）由插件自行控制，不补投影或占位。
                    message.streaming_placeholder = turn.live
                        && node.role == tether_plugins::ui::ChatMessageRole::Assistant
                        && message.processes.is_empty()
                        && message.content.is_none_or(|text| text.trim().is_empty())
                        && message.images.is_empty()
                        && message.changed_files.is_empty()
                        && message.quote.is_none();
                }
            }
        }
        self.markdown_workspace = outer_workspace;
        self.file_source = outer_source;

        div()
            .id(path)
            .debug_selector(|| "plugin-node:chat-message".into())
            .child(message.render(self.cx))
            .when(node.highlighted == Some(true), |row| {
                // 浮在消息表面，切换高亮时不改变行高或阅读锚点。
                let accent = Palette::current(self.cx).accent;
                row.relative().child(
                    div()
                        .debug_selector(|| "chat-message-highlight".into())
                        .absolute()
                        .inset_0()
                        .rounded(px(14.))
                        .border_1()
                        .border_color(accent.opacity(0.85))
                        .bg(accent.opacity(0.08)),
                )
            })
            .into_any_element()
    }
}
