use std::{collections::HashSet, path::Path};

use gpui_kit::{
    base::{h_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        Icon, Sizable,
    },
    *,
};
use serde_json::{json, Value};
use tether_core::UserQuestionResponse;
use tether_plugins::ui::{
    AvatarShape, ChatAction, ChatComposer, ChatControl, CompletionItem, UiNode,
};

use super::{AppIcon, Palette, PluginInputKind, PluginRenderer, PluginWidgets};
use crate::ui::chat::composer::{self, QuestionCard, QuestionDraft, QueueRow};

pub(super) fn completion_avatar(
    item: &CompletionItem,
    workspace: Option<&Path>,
    cx: &App,
) -> Option<AnyElement> {
    use crate::ui::avatar;
    let tint = super::tone_color(item.tone.as_deref(), cx);
    if item.avatar_src.is_none()
        && item.avatar_seed.is_none()
        && item.avatar_shape.is_none()
        && item.avatar_variant.is_none()
    {
        return tint.map(|color| {
            div()
                .size(px(6.))
                .flex_shrink_0()
                .rounded_full()
                .bg(color)
                .into_any_element()
        });
    }
    let color = tint.unwrap_or(Palette::current(cx).accent);
    let radius = avatar::radius(item.avatar_shape.unwrap_or(AvatarShape::Circle), 22);
    let initials = avatar::initials(&item.label, true);
    Some(
        div()
            .debug_selector(|| "completion-avatar".into())
            .size(px(22.))
            .flex_shrink_0()
            .child(avatar::portrait(
                item.avatar_src.as_deref(),
                workspace,
                item.avatar_seed.as_deref(),
                item.avatar_variant,
                radius,
                move || {
                    h_flex()
                        .size_full()
                        .justify_center()
                        .rounded(radius)
                        .bg(color.opacity(0.18))
                        .text_color(color)
                        .text_size(px(10.))
                        .font_semibold()
                        .child(initials.clone())
                        .into_any_element()
                },
            ))
            .into_any_element(),
    )
}

pub(super) struct PluginQuestion {
    draft: Entity<QuestionDraft>,
    submit: (String, Value),
    skip: Option<(String, Value)>,
}

impl PluginWidgets {
    pub(super) fn retain_questions(&mut self, root: &UiNode, cx: &App) {
        if self.questions.is_empty() {
            return;
        }
        let mut retained = HashSet::new();
        root.visit(&mut |node| {
            if let UiNode::ChatComposer(composer) = node {
                for control in &composer.controls {
                    if let ChatControl::Question { id, questions, .. } = control {
                        let key = (composer.input_key.clone(), id.clone());
                        if self.questions.get(&key).is_some_and(|binding| {
                            binding.draft.read(cx).matches_questions(questions)
                        }) {
                            retained.insert(key);
                        }
                    }
                }
            }
        });
        self.questions.retain(|key, _| retained.contains(key));
    }
}

impl PluginRenderer<'_, '_> {
    pub(super) fn render_chat_composer(
        &mut self,
        node: &UiNode,
        composer: &ChatComposer,
        path: SharedString,
    ) -> AnyElement {
        let palette = Palette::current(self.cx);
        let input_path = SharedString::from(format!("key/{}", composer.input_key));
        self.widgets
            .rendered_inputs
            .insert(input_path.clone(), PluginInputKind::Textarea);
        self.widgets.rendered_widgets.insert(input_path.clone());
        let editor = self.render_textarea(node, input_path.clone());
        let focus = self.widgets.textareas[&input_path]
            .state
            .read(self.cx)
            .focus_handle(self.cx);
        let focused = focus.is_focused(self.window);

        let mut approval = None;
        let mut question = None;
        let count = composer.controls.len();
        let active = composer
            .active_control_index
            .unwrap_or_default()
            .min(count.saturating_sub(1));
        for (index, control) in composer.controls.iter().enumerate() {
            match control {
                ChatControl::Approval {
                    id,
                    title,
                    actor,
                    detail,
                    options,
                    extra_actions,
                } if index == active => {
                    let mut buttons: Vec<_> = options
                        .iter()
                        .enumerate()
                        .map(|(index, option)| {
                            composer::approval_option(index, option.label.clone(), option.allow)
                                .on_click(
                                    self.chat_action(&option.action_id, option.payload.as_ref()),
                                )
                                .into_any_element()
                        })
                        .collect();
                    buttons.extend(
                        extra_actions
                            .iter()
                            .enumerate()
                            .filter_map(|(index, node)| {
                                self.node(
                                    node,
                                    format!("{path}/approval/{id}/{index}").into(),
                                    false,
                                )
                            }),
                    );
                    approval = Some(composer::approval_card(
                        id.clone().into(),
                        title,
                        actor.as_deref(),
                        detail.as_deref(),
                        buttons,
                        palette,
                        self.cx,
                    ));
                }
                ChatControl::Question {
                    id,
                    title,
                    actor,
                    message,
                    questions,
                    submit_action_id,
                    submit_payload,
                    skip_action_id,
                    skip_payload,
                    extra_actions,
                } => {
                    if index != active {
                        continue;
                    }
                    let key = (composer.input_key.clone(), id.clone());
                    let submit = (
                        submit_action_id.clone(),
                        submit_payload.clone().unwrap_or(Value::Null),
                    );
                    let skip = skip_action_id.as_ref().map(|action| {
                        (action.clone(), skip_payload.clone().unwrap_or(Value::Null))
                    });
                    let plugin = self.plugin.to_owned();
                    let slot = self.slot;
                    let binding = self.widgets.questions.entry(key.clone()).or_insert_with(|| {
                        let draft = self.cx.new(|cx| QuestionDraft::new(questions, self.window, cx));
                        self.cx.observe(&draft, |_, _, cx| cx.notify()).detach();
                        self.cx.subscribe_in(&draft, self.window, move |view, _, response, _, cx| {
                            let Some(binding) = view.plugins.widgets_mut(&plugin, slot)
                                .and_then(|widgets| widgets.questions.get(&key))
                            else { return; };
                            let (action, payload) = match response {
                                UserQuestionResponse::Submitted(answers) => {
                                    let (action, payload) = &binding.submit;
                                    let answers = json!(answers);
                                    let payload = match payload.clone() {
                                        Value::Object(mut payload) => {
                                            payload.insert("answers".into(), answers);
                                            Value::Object(payload)
                                        }
                                        Value::Null => json!({ "answers": answers }),
                                        value => json!({ "value": value, "answers": answers }),
                                    };
                                    (action.clone(), payload)
                                }
                                UserQuestionResponse::Dismissed => {
                                    let Some(skip) = &binding.skip else { return; };
                                    skip.clone()
                                }
                            };
                            view.plugin_action(&plugin, &action, payload, slot.origin(), |_| {}, cx);
                        }).detach();
                        PluginQuestion { draft, submit: submit.clone(), skip: skip.clone() }
                    });
                    binding.submit = submit;
                    let can_skip = skip.is_some();
                    binding.skip = skip;
                    let draft = binding.draft.clone();
                    let extra_actions = extra_actions
                        .iter()
                        .enumerate()
                        .filter_map(|(index, node)| {
                            self.node(node, format!("{path}/question/{id}/{index}").into(), false)
                        })
                        .collect();
                    question = Some(composer::question_card(
                        &draft,
                        QuestionCard {
                            id: id.clone().into(),
                            title: Some(title),
                            actor: actor.as_deref(),
                            message: message.as_deref(),
                            can_skip,
                            extra_actions,
                        },
                        palette,
                        self.cx,
                    ));
                }
                ChatControl::Approval { .. } => {}
            }
        }
        let switcher = composer
            .next_control_action_id
            .as_ref()
            .filter(|_| count > 1)
            .map(|action| {
                let next = Button::new("next-control")
                    .ghost()
                    .small()
                    .label("切换查看")
                    .on_click(self.chat_action(action, composer.next_control_payload.as_ref()));
                composer::control_switch(count - 1, next, palette)
            });
        let queue = composer
            .queue
            .as_ref()
            .filter(|queue| !queue.items.is_empty())
            .map(|queue| {
                let resume = queue
                    .resume
                    .as_ref()
                    .map(|action| self.resume_button("resume-queued-prompt", action));
                let rows = queue.items.iter().enumerate().map(|(index, item)| {
                    QueueRow {
                        id: &item.id,
                        target: item.target.as_deref(),
                        preview: &item.preview,
                        image_count: item.image_count,
                        paused_hint: item.paused_hint.as_deref(),
                        resume: item
                            .resume
                            .as_ref()
                            .map(|action| self.resume_button("resume-queued-item", action)),
                        remove: composer::remove_queued_button(
                            &item.id,
                            index,
                            item.target.as_ref().map_or_else(
                                || format!("移除第 {} 条待发消息", index + 1),
                                |target| format!("取消发给 {target} 的排队消息"),
                            ),
                        )
                        .on_click(
                            self.chat_action(&item.remove_action_id, item.remove_payload.as_ref()),
                        ),
                    }
                    .render(palette)
                });
                composer::queue_bar(&queue.title, resume, rows, palette)
            });
        let reply = composer.reply_to.as_ref().map(|reply| {
            let cancel = Button::new("cancel-reply")
                .ghost()
                .xsmall()
                .icon(Icon::new(AppIcon::Close).size(px(13.)))
                .accessibility_label("取消引用")
                .tooltip("取消引用")
                .on_click(self.chat_action(&reply.cancel_action_id, reply.cancel_payload.as_ref()));
            composer::reply_bar(&reply.label, cancel, palette)
        });
        let leading = h_flex().min_w_0().gap_1().children(
            composer
                .leading_actions
                .iter()
                .enumerate()
                .filter_map(|(index, node)| {
                    self.node(node, format!("{path}/leading/{index}").into(), false)
                }),
        );
        let trailing = h_flex().min_w_0().gap_1().children(
            composer
                .trailing_actions
                .iter()
                .enumerate()
                .filter_map(|(index, node)| {
                    self.node(node, format!("{path}/trailing/{index}").into(), false)
                }),
        );
        let footer = composer
            .footer
            .as_deref()
            .and_then(|node| self.node(node, format!("{path}/footer").into(), false));
        let border = (ElementId::from("plugin-composer-border"), path.clone());
        let reply = composer::control_reveal(
            (ElementId::from("plugin-composer-reply"), path.clone()),
            reply.map(IntoElement::into_any_element),
            self.window,
            self.cx,
        );
        composer::Dock {
            question,
            switcher,
            queue,
            approval,
            frame: composer::frame(
                border,
                focused,
                composer.surface,
                palette,
                self.window,
                self.cx,
            )
            .children(reply)
            .child(composer::editor_field().child(editor))
            .child(composer::toolbar(leading, trailing)),
            footer: footer.map(|footer| composer::footer().child(footer).into_any_element()),
        }
        .render(path, self.window, self.cx)
        .into_any_element()
    }

    fn chat_action(
        &self,
        action: &str,
        payload: Option<&Value>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let (plugin, action, payload, origin) = (
            self.plugin.to_owned(),
            action.to_owned(),
            payload.cloned().unwrap_or(Value::Null),
            self.slot.origin(),
        );
        let view = self.cx.weak_entity();
        move |_, _, cx| {
            let _ = view.update(cx, |view, cx| {
                view.plugin_action(&plugin, &action, payload.clone(), origin, |_| {}, cx);
            });
        }
    }

    fn resume_button(&self, id: &'static str, action: &ChatAction) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .h(px(22.))
            .label(action.label.clone())
            .on_click(self.chat_action(&action.action_id, action.payload.as_ref()))
    }
}
