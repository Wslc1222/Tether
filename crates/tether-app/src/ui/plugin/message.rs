use std::rc::Rc;

use gpui_kit::{base::h_flex, component::Icon, *};
use tether_core::{SessionEventKind, SessionStatus};
use tether_plugins::ui::{ChatMessage, ChatMessageAppearance, Tone};

use crate::ui::chat::{
    message::{image_thumbnail, sender_header, Message},
    process::{self, DisclosureState},
};

use super::{plugin_icon, tone_color, FileSource, Palette, PluginRenderer};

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
        let row = node.source_turn.as_ref().and_then(|source| {
            self.console
                .sessions
                .iter()
                .find(|row| row.session.id == source.session_id)
        });
        let (workspace, file_source) = match (&node.source_turn, row) {
            (None, _) => (self.markdown_workspace, self.file_source.clone()),
            (Some(_), None) => (None, FileSource::Unavailable),
            (_, Some(row)) => (
                self.console
                    .workspaces
                    .iter()
                    .find(|w| w.id == row.session.workspace_id)
                    .map(|w| w.path.as_path()),
                FileSource::Session(row.session.id.clone().into()),
            ),
        };
        let outer_workspace = self.markdown_workspace;
        self.markdown_workspace = workspace;
        let outer_source = std::mem::replace(&mut self.file_source, file_source);
        let actions = action_nodes(&node.actions, "actions", self);
        let tags = action_nodes(&node.tags, "tags", self);
        self.markdown_workspace = outer_workspace;
        let file_source = std::mem::replace(&mut self.file_source, outer_source);

        let scope = format!("plugin/{}/{:?}/{path}/", self.plugin, self.slot);
        let mut message = Message::new(&scope, node.role);
        message.appearance = node.appearance.unwrap_or(ChatMessageAppearance::Plain);
        message.card_tone = tone_color(node.card_tone.map(Tone::as_str), self.cx);
        message.hover_actions =
            node.actions_visibility == Some(tether_plugins::ui::ChatActionsVisibility::Hover);
        message.workspace = workspace;
        message.file_source = file_source;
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
                message.avatar = Some(crate::ui::avatar::portrait(
                    sender.avatar_src.as_deref(),
                    workspace,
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

            if let Some(files) = &node.changed_files {
                message.changed_files = files;
            } else if let Some((source, row)) = node.source_turn.as_ref().zip(row) {
                message.changed_files = row
                    .events()
                    .iter()
                    .rev()
                    .filter(|event| event.request_id.as_deref() == Some(source.request_id.as_str()))
                    .find_map(|event| match &event.kind {
                        SessionEventKind::Completed { changed_files, .. } => {
                            Some(changed_files.as_slice())
                        }
                        _ => None,
                    })
                    .unwrap_or_default();
            }

            let opened = self
                .widgets
                .message_disclosures
                .entry(path.clone())
                .or_default()
                .clone();
            let expanded = |key: &str| opened.borrow().contains(key);
            let toggle = opened.clone();
            let view = self.cx.weak_entity();
            let state = DisclosureState {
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
            if let Some(groups) = &node.process_groups {
                message.processes = groups
                    .iter()
                    .filter_map(|group| {
                        process::render_explicit(group, &state, self.window, self.cx)
                    })
                    .map(IntoElement::into_any_element)
                    .collect();
            } else if let Some((source, row)) = node.source_turn.as_ref().zip(row) {
                let events = row.events();
                let request = Some(source.request_id.as_str());
                let live = row.session.status == SessionStatus::Running
                    && events.last().and_then(|event| event.request_id.as_deref()) == request;
                let mut remaining = events;
                while let Some((event, rest)) = remaining.split_first() {
                    if event.request_id.as_deref() == request {
                        if let Some(run) = process::process_run(remaining) {
                            remaining = &remaining[run.events.len()..];
                            message.processes.push(
                                process::render_events(
                                    run,
                                    live,
                                    remaining.is_empty(),
                                    &state,
                                    self.window,
                                    self.cx,
                                )
                                .into_any_element(),
                            );
                            continue;
                        }
                    }
                    remaining = rest;
                }
                // 显式 process_groups（包括空数组）由插件自行控制，不补投影或占位。
                message.streaming_placeholder = live
                    && node.role == tether_plugins::ui::ChatMessageRole::Assistant
                    && message.processes.is_empty()
                    && message.content.is_none_or(|text| text.trim().is_empty())
                    && message.images.is_empty()
                    && message.changed_files.is_empty()
                    && message.quote.is_none();
            }
        }

        div()
            .id(path)
            .debug_selector(|| "plugin-node:chat-message".into())
            .child(message.render(self.cx))
            .into_any_element()
    }
}
