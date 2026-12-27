use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

use gpui_kit::{
    base::{h_flex, v_flex, SelectableText, StyledExt, TestTextExt},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        menu::{ContextMenuExt, PopupMenuItem},
        tooltip::Tooltip,
        ActiveTheme, Icon,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{is_local_prompt_sender, SessionEvent, SessionEventKind, SessionOrigin};
use tether_plugins::ui::{
    AvatarShape, ChatContentFormat, ChatMessageAppearance, ChatMessageBadge, ChatMessageRole, Tone,
};

use crate::{
    attachments::{self, ThumbnailCache, ThumbnailKey, ThumbnailSize},
    icons::AppIcon,
    state::origin_label,
};

use super::super::{
    icon_button,
    markdown::{changed_file_target, FileSource},
    palette::{tabular_numbers, RADIUS_CARD, RADIUS_CONTROL, RADIUS_MICRO},
    Palette, TetherWindow, ToastKind,
};

const PROMPT_PREVIEW_LINES: usize = 4;
const PROMPT_PREVIEW_CHARS: usize = 240;

pub(in crate::ui) struct Message<'a> {
    pub id: &'a str,
    pub role: ChatMessageRole,
    pub appearance: ChatMessageAppearance,
    pub avatar: Option<AnyElement>,
    pub outside_avatar: bool,
    pub avatar_shape: AvatarShape,
    pub header: Option<AnyElement>,
    pub header_action: Option<Button>,
    pub accent: Option<Hsla>,
    pub card_tone: Option<Hsla>,
    pub hover_actions: bool,
    pub directions: &'a [String],
    pub quote: Option<&'a str>,
    pub content: Option<&'a str>,
    pub format: Option<ChatContentFormat>,
    pub collapsed: bool,
    pub collapsed_preview: Option<&'a str>,
    pub preview_lines: usize,
    pub images: Vec<AnyElement>,
    pub processes: Vec<AnyElement>,
    pub changed_files: &'a [String],
    pub streaming_placeholder: bool,
    pub status: Option<(&'a str, Tone)>,
    pub timestamp: Option<&'a str>,
    pub copy_text: Option<&'a str>,
    pub actions: Vec<AnyElement>,
    pub tags: Vec<AnyElement>,
    pub workspace: Option<&'a Path>,
    pub file_source: FileSource,
    pub text_focus: Option<FocusHandle>,
}

impl<'a> Message<'a> {
    pub fn new(id: &'a str, role: ChatMessageRole) -> Self {
        Self {
            id,
            role,
            appearance: ChatMessageAppearance::Plain,
            avatar: None,
            outside_avatar: false,
            avatar_shape: AvatarShape::Squircle,
            header: None,
            header_action: None,
            accent: None,
            card_tone: None,
            hover_actions: false,
            directions: &[],
            quote: None,
            content: None,
            format: None,
            collapsed: false,
            collapsed_preview: None,
            preview_lines: 3,
            images: Vec::new(),
            processes: Vec::new(),
            changed_files: &[],
            streaming_placeholder: false,
            status: None,
            timestamp: None,
            copy_text: None,
            actions: Vec::new(),
            tags: Vec::new(),
            workspace: None,
            file_source: FileSource::Focus,
            text_focus: None,
        }
    }

    pub fn avatar_radius(&self) -> Pixels {
        crate::ui::avatar::radius(self.avatar_shape, if self.outside_avatar { 34 } else { 22 })
    }

    pub fn render(self, cx: &Context<TetherWindow>) -> Div {
        let avatar_radius = self.avatar_radius();
        let palette = Palette::current(cx);
        let user_bubble =
            self.role == ChatMessageRole::User && self.appearance == ChatMessageAppearance::Plain;
        let system_separator = self.card_tone.is_none()
            && self.role == ChatMessageRole::System
            && self.appearance == ChatMessageAppearance::Plain
            && self.format.is_none()
            && self.header.is_none()
            && self.status.is_none()
            && !self.streaming_placeholder
            && self.content.is_some_and(|text| !text.trim().is_empty())
            && self.directions.is_empty()
            && self.quote.is_none()
            && self.images.is_empty()
            && self.processes.is_empty()
            && self.changed_files.is_empty()
            && self.actions.is_empty()
            && self.tags.is_empty()
            && self.timestamp.is_none()
            && !self.collapsed;
        let compact = self.appearance == ChatMessageAppearance::Compact;
        let alert = match self.appearance {
            ChatMessageAppearance::Danger => Some(palette.status_error),
            ChatMessageAppearance::Warning => Some(palette.status_warning),
            _ => None,
        };
        if system_separator {
            return h_flex()
                .gap_2()
                .child(div().flex_1().h(px(1.)).bg(palette.hairline))
                .children(
                    self.content.map(|text| {
                        badge("system-message-label", text, palette.text_secondary, false)
                    }),
                )
                .child(div().flex_1().h(px(1.)).bg(palette.hairline));
        }

        let body = if self.collapsed {
            self.collapsed_preview
                .or(self.content)
                .filter(|text| !text.trim().is_empty())
                .map(|preview| {
                    div()
                        .id("message-preview")
                        .focusable()
                        .role(Role::Label)
                        .aria_value(preview.to_owned())
                        .w_full()
                        .min_w_0()
                        .line_clamp(self.preview_lines)
                        .text_ellipsis()
                        .child(SelectableText::new("message-preview", preview.to_owned()))
                        .test_text(preview.to_owned())
                        .into_any_element()
                })
        } else {
            self.content
                .filter(|text| !text.trim().is_empty())
                .map(|text| {
                    let markdown = self
                        .format
                        .map_or(self.role == ChatMessageRole::Assistant, |format| {
                            format == ChatContentFormat::Markdown
                        });
                    if markdown {
                        TetherWindow::markdown(self.id, text, self.workspace, &self.file_source, cx)
                            .into_any_element()
                    } else {
                        div()
                            .id("message-plain-text")
                            .when(self.text_focus.is_none(), |el| el.focusable())
                            .role(Role::Label)
                            .aria_value(text.to_owned())
                            .when(user_bubble, |el| {
                                el.debug_selector(|| "local-prompt-text".into())
                            })
                            .when_some(self.text_focus, |el, focus| {
                                el.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    focus.focus(window, cx)
                                })
                            })
                            .child(SelectableText::new("local-prompt-text", text.to_owned()))
                            .test_text(text.to_owned())
                            .into_any_element()
                    }
                })
        };
        let heading = (self.header.is_some() || self.timestamp.is_some()).then(|| {
            h_flex()
                .debug_selector(|| "chat-message-header".into())
                .relative()
                .w_full()
                .min_w_0()
                .gap_2()
                .when(user_bubble, |row| row.justify_end())
                .children(self.avatar.map(|avatar| {
                    let size = px(if self.outside_avatar { 34. } else { 22. });
                    h_flex()
                        .debug_selector(|| "chat-avatar".into())
                        .size(size)
                        .flex_shrink_0()
                        .justify_center()
                        .rounded(avatar_radius)
                        .when(self.outside_avatar, |avatar| {
                            avatar.absolute().top_0().left(px(-46.))
                        })
                        .bg(self
                            .accent
                            .map_or(palette.soft_bg, |tone| tone.opacity(0.16)))
                        .text_color(self.accent.unwrap_or(palette.text_primary))
                        .text_size(px(if self.outside_avatar { 14. } else { 11. }))
                        .font_semibold()
                        .child(avatar)
                }))
                .children(self.header)
                .children(self.header_action)
                .children(self.timestamp.map(|time| {
                    Label::new(time.to_owned())
                        .ml_auto()
                        .font_features(tabular_numbers())
                        .text_xs()
                        .flex_shrink_0()
                        .text_color(palette.text_secondary)
                }))
        });
        let directions = self
            .directions
            .iter()
            .enumerate()
            .map(|(index, direction)| {
                Label::new(direction.clone())
                    .id(("message-direction", index))
                    .text_xs()
                    .truncate()
                    .text_color(palette.text_secondary)
            });
        let shell = v_flex()
            .group("chat-message-body")
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .children(heading)
            .children(directions);
        let tags =
            (!self.tags.is_empty()).then(|| h_flex().flex_wrap().gap_1().children(self.tags));
        let show_images = !self.images.is_empty()
            && (!self.collapsed || (compact && self.role == ChatMessageRole::User));
        let show_files = !self.collapsed && !self.changed_files.is_empty();
        let has_body = self.quote.is_some()
            || (!self.collapsed && !self.processes.is_empty())
            || body.is_some()
            || show_images
            || show_files;
        let status = self.status.or(self
            .streaming_placeholder
            .then_some(("正在思考…", Tone::Muted)));
        let footer = (!self.actions.is_empty()).then(|| {
            h_flex()
                .gap_1()
                .flex_wrap()
                .min_w_0()
                .w_full()
                .when(user_bubble, |row| row.justify_end())
                .when(self.hover_actions, |row| {
                    row.invisible()
                        .group_hover("chat-message-body", |row| row.visible())
                })
                .children(self.actions)
        });
        if !has_body && status.is_none() {
            return shell.children(footer).children(tags);
        }
        let content = v_flex()
            .min_w_0()
            .debug_selector(|| "chat-message-body".into())
            .gap_2()
            .when(
                self.role == ChatMessageRole::Assistant
                    && !compact
                    && alert.is_none()
                    && self.card_tone.is_none(),
                |el| {
                    crate::ui::raised(
                        el.w_full().px(px(14.)).py(px(10.)),
                        palette,
                        14.,
                        crate::ui::palette::Elevation::Card,
                    )
                    .bg(palette.surface_bg)
                    .hover(|style| style.bg(palette.surface_bg.blend(palette.hover())))
                },
            )
            .when(user_bubble, |el| {
                crate::ui::raised(
                    el.max_w(px(620.)),
                    palette,
                    16.,
                    crate::ui::palette::Elevation::Card,
                )
                .bg(palette.selected_bg())
                .px(px(13.))
                .py(px(12.))
                .text_size(px(14.))
                .line_height(px(19.))
                .text_color(palette.text_body)
            })
            .when(
                compact || alert.is_some() || self.card_tone.is_some(),
                |el| {
                    let tone = self.card_tone.or(alert).or(self.accent);
                    el.when(!user_bubble, |el| el.w_full())
                        .rounded(RADIUS_CARD)
                        .bg(tone.map_or(palette.soft_bg, |color| {
                            palette.surface_bg.blend(color.opacity(0.055))
                        }))
                        .px_3()
                        .py_3()
                        .when_some(self.card_tone, |el, color| {
                            el.border_1().border_color(color.opacity(0.22))
                        })
                },
            )
            .children(self.quote.map(|quote| {
                div()
                    .border_1()
                    .border_color(palette.hairline)
                    .rounded(RADIUS_MICRO)
                    .bg(if user_bubble {
                        palette.surface_bg
                    } else {
                        palette.inset_bg
                    })
                    .px_2()
                    .py_1()
                    .child(
                        Label::new(quote.to_owned())
                            .text_xs()
                            .truncate()
                            .text_color(palette.text_secondary),
                    )
            }))
            .when(!self.collapsed, |el| el.children(self.processes))
            .children(body)
            .when(show_images, |el| {
                el.child(h_flex().flex_wrap().gap_2().children(self.images))
            })
            .when(show_files, |el| {
                el.child(changed_files(
                    self.changed_files,
                    self.workspace,
                    &self.file_source,
                    compact,
                    palette,
                    cx,
                ))
            })
            .when_some(status, |el, (text, tone)| {
                let color = super::super::plugin::tone_color(Some(tone.as_str()), cx)
                    .unwrap_or(palette.text_secondary);
                if self.streaming_placeholder {
                    el.child(
                        thinking_indicator(text, color, cx)
                            .debug_selector(|| "chat-message-thinking".into()),
                    )
                } else {
                    el.child(
                        Label::new(text.to_owned())
                            .when(has_body, |label| label.mt_3())
                            .text_sm()
                            .text_color(color),
                    )
                }
            });
        if user_bubble {
            shell
                .items_end()
                .child(
                    h_flex().w_full().justify_end().child(
                        h_flex()
                            .id("local-prompt")
                            .group("local-prompt")
                            .items_end()
                            .min_w_0()
                            .children(self.copy_text.filter(|text| !text.trim().is_empty()).map(
                                |text| {
                                    let text = text.to_owned();
                                    div()
                                        .id("local-prompt-actions")
                                        .flex_shrink_0()
                                        .mr_1()
                                        .invisible()
                                        .group_hover("local-prompt", |style| style.visible())
                                        .child(
                                            icon_button(
                                                "copy-local-prompt",
                                                AppIcon::Copy,
                                                "复制消息",
                                            )
                                            .size(px(22.))
                                            .text_color(palette.text_secondary)
                                            .on_click(
                                                cx.listener(move |view, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(text.clone()),
                                                    );
                                                    view.toast(
                                                        ToastKind::Success,
                                                        "已复制消息",
                                                        cx,
                                                    );
                                                }),
                                            ),
                                        )
                                },
                            ))
                            .child(content),
                    ),
                )
                .children(footer)
                .children(tags)
        } else if self.hover_actions {
            shell.child(content).children(footer).children(tags)
        } else {
            shell.child(content.children(footer)).children(tags)
        }
    }
}

pub(in crate::ui) fn thinking_indicator(text: &str, color: Hsla, cx: &App) -> Div {
    h_flex()
        .items_center()
        .gap_2()
        .child(super::super::motion::running_dot(
            Palette::current(cx).accent,
            cx,
        ))
        .child(super::super::motion::shimmer_text(
            text.to_owned().into(),
            StyleRefinement::default().text_sm().text_color(color),
            color,
            cx,
        ))
}

pub(in crate::ui) fn badge(id: impl Into<ElementId>, label: &str, color: Hsla, dot: bool) -> Div {
    h_flex()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .rounded(RADIUS_MICRO)
        .bg(color.opacity(0.10))
        .text_color(color)
        .when(dot, |el| {
            el.child(div().size(px(5.)).rounded_full().bg(color))
        })
        .child(Label::new(label.to_owned()).id(id).text_xs())
}

pub(in crate::ui) fn sender_header(
    name: &str,
    subtitle: Option<&str>,
    model: Option<&str>,
    badges: &[ChatMessageBadge],
    cx: &App,
) -> Div {
    let palette = Palette::current(cx);
    h_flex()
        .gap_2()
        .min_w_0()
        .flex_1()
        .child(
            Label::new(name.to_owned())
                .text_size(px(12.))
                .font_medium()
                .min_w_0()
                .truncate(),
        )
        .children(subtitle.map(|subtitle| {
            Label::new(subtitle.to_owned())
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(palette.text_secondary)
        }))
        .children(model.map(|model| {
            Label::new(model.to_owned())
                .min_w_0()
                .truncate()
                .text_xs()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(palette.text_secondary)
        }))
        .children(badges.iter().enumerate().map(|(index, item)| {
            let color = super::super::plugin::tone_color(item.tone.map(Tone::as_str), cx)
                .unwrap_or(palette.text_secondary);
            badge(
                ("message-badge", index),
                &item.label,
                color,
                item.dot.unwrap_or(false),
            )
        }))
}

fn changed_files(
    files: &[String],
    workspace: Option<&Path>,
    file_source: &FileSource,
    compact: bool,
    palette: Palette,
    cx: &Context<TetherWindow>,
) -> Div {
    let background = if compact {
        palette.surface_bg
    } else {
        palette.soft_bg
    };
    h_flex()
        .mt(px(14.))
        .gap(px(8.))
        .flex_wrap()
        .children(files.iter().enumerate().map(|(index, path)| {
            let full = SharedString::from(path.clone());
            let context_path = full.clone();
            let click_path = full.clone();
            let click_workspace = workspace.map(PathBuf::from);
            let file_source = file_source.clone();
            let menu_workspace = click_workspace.clone();
            let enabled =
                workspace.is_some() || Path::new(path).is_absolute() || path.starts_with("file:");
            let name = Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(path);
            let file = h_flex()
                .id(("changed-file", index))
                .debug_selector(|| format!("changed-file:{index}"))
                .gap_1p5()
                .max_w_full()
                .rounded(RADIUS_CONTROL)
                .px(px(9.))
                .h(px(25.))
                .bg(background)
                .when(compact, |el| el.border_1().border_color(palette.hairline))
                .when(enabled, |el| el.cursor_pointer())
                .when(!enabled, |el| el.opacity(0.6))
                .hover(|el| {
                    el.bg(background.blend(palette.hover()))
                        .text_color(palette.text_primary)
                })
                .text_color(palette.text_secondary)
                .child(Icon::new(AppIcon::FileText).size(px(12.)))
                .child(
                    Label::new(name.to_owned())
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .font_family(cx.theme().mono_font_family.clone()),
                )
                .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                .when(enabled, |file| {
                    file.on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(path) =
                            changed_file_target(&click_path, click_workspace.as_deref())
                        {
                            view.open_conversation_file(
                                path,
                                None,
                                &file_source,
                                |cx, path| cx.reveal_path(path),
                                cx,
                            );
                        } else {
                            view.toast(ToastKind::Warning, "找不到此文件", cx);
                        }
                    }))
                });
            if enabled {
                file.context_menu(move |menu, _, _| {
                    let path = changed_file_target(&context_path, menu_workspace.as_deref());
                    menu.item(
                        PopupMenuItem::new("在 Finder 中显示")
                            .disabled(path.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(path) = &path {
                                    cx.reveal_path(path);
                                }
                            }),
                    )
                })
                .into_any_element()
            } else {
                file.into_any_element()
            }
        }))
}

pub(in crate::ui) fn attachment_thumbnail(
    cache: &Rc<RefCell<ThumbnailCache>>,
    key: ThumbnailKey,
    fallback: Option<AnyElement>,
    cx: &Context<TetherWindow>,
) -> Div {
    let cache = cache.clone();
    let view = cx.weak_entity();
    div()
        .relative()
        .when(
            fallback.is_none() || key.size == ThumbnailSize::Composer,
            |image| image.size_full().bg(Palette::current(cx).inset_bg),
        )
        .children(fallback)
        .child(
            canvas(
                move |bounds, window, cx| {
                    if !window.content_mask().bounds.intersects(&bounds) {
                        return None;
                    }
                    let mut thumbnails = cache.borrow_mut();
                    if thumbnails.request(&key, Instant::now()) {
                        let renderer = cx.svg_renderer();
                        let source = key.clone();
                        let load = cx
                            .background_executor()
                            .spawn(async move { attachments::load_thumbnail(&source, renderer) });
                        let key = key.clone();
                        let cache = cache.clone();
                        let view = view.clone();
                        window
                            .spawn(cx, async move |cx| {
                                let image = load.await;
                                let failed = image.is_none();
                                let _ = cx.update(|window, cx| {
                                    let mut cache = cache.borrow_mut();
                                    for image in cache.insert(key.clone(), image, Instant::now()) {
                                        image.drop_from_window(window);
                                    }
                                    if cache.is_visible(&key) {
                                        if let Some(view) = view.upgrade() {
                                            cx.notify(view.entity_id());
                                        }
                                    }
                                });
                                if failed {
                                    cx.background_executor()
                                        .timer(attachments::THUMBNAIL_RETRY)
                                        .await;
                                    let _ = cx.update(|_, cx| {
                                        if cache.borrow().is_visible(&key) {
                                            if let Some(view) = view.upgrade() {
                                                cx.notify(view.entity_id());
                                            }
                                        }
                                    });
                                }
                            })
                            .detach();
                    }
                    let image = thumbnails.image(&key)?;
                    let animated = image.animated()
                        && window.is_window_active()
                        && super::super::motion::LoopClock::register(window, cx);
                    Some(image.frame(animated))
                },
                |bounds, frame, window, _| {
                    if let Some((frame, index)) = frame {
                        let fitted = ObjectFit::Cover.get_bounds(bounds, frame.size(index));
                        let _ = window.paint_image(
                            bounds,
                            fitted,
                            Corners::all(px(8.)),
                            frame,
                            index,
                            false,
                        );
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
}

pub(in crate::ui) fn image_thumbnail(
    cache: &Rc<RefCell<ThumbnailCache>>,
    index: usize,
    path: &Path,
    alt: Option<&str>,
    file_source: &FileSource,
    palette: Palette,
    cx: &Context<TetherWindow>,
) -> AnyElement {
    let path = path.to_owned();
    let file_source = file_source.clone();
    let name: SharedString = alt
        .map(str::to_owned)
        .or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "图片".into())
        .into();
    let key = ThumbnailKey {
        path: path.clone(),
        size: ThumbnailSize::Chat,
    };
    let failed = cache.borrow().failed(&key);
    let fallback = failed.then(|| {
        h_flex()
            .max_w(px(190.))
            .gap_2()
            .px_2()
            .py_1()
            .rounded(RADIUS_CONTROL)
            .bg(palette.inset_bg)
            .text_color(palette.text_secondary)
            .text_sm()
            .child(Icon::new(AppIcon::Image).size(px(14.)).flex_shrink_0())
            .child(div().min_w_0().truncate().child(name.clone()))
            .into_any_element()
    });
    let (width, height) = key.size.pixels();
    Button::new(("prompt-image", index))
        .ghost()
        .p_0()
        .when_else(
            failed,
            |button| button.h_auto(),
            |button| button.w(px(width as f32 / 2.)).h(px(height as f32 / 2.)),
        )
        .rounded(RADIUS_CARD)
        .overflow_hidden()
        .accessibility_label(format!("打开图片 {name}"))
        .child(attachment_thumbnail(cache, key, fallback, cx))
        .on_click(cx.listener(move |view, _, _, cx| {
            if path.is_file() {
                view.open_conversation_file(
                    path.clone(),
                    None,
                    &file_source,
                    |cx, path| cx.open_with_system(path),
                    cx,
                );
            }
        }))
        .into_any_element()
}

pub(in crate::ui) fn collapsed_prompt_excerpt(text: &str) -> Option<&str> {
    let text = text.trim_end();
    let char_limit = text
        .char_indices()
        .nth(PROMPT_PREVIEW_CHARS)
        .map_or(text.len(), |(index, _)| index);
    let excerpt = &text[..char_limit];
    let line_limit = excerpt
        .match_indices('\n')
        .nth(PROMPT_PREVIEW_LINES - 1)
        .map_or(excerpt.len(), |(index, _)| index);
    (line_limit < text.len()).then(|| excerpt[..line_limit].trim_end())
}

impl TetherWindow {
    pub(in crate::ui) fn chat_event(
        &self,
        event: &SessionEvent,
        message: Message<'_>,
        has_reply: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let mut message = message;
        let time;
        let preview;
        let detail;
        let mut row = div().id(SharedString::from(event.id.clone()));
        match &event.kind {
            SessionEventKind::Prompt {
                sender,
                text,
                images,
            } => {
                row = row.debug_selector(|| format!("turn-prompt:{}", event.id));
                message.role = ChatMessageRole::User;
                message.content = Some(text);
                message.images = images
                    .iter()
                    .enumerate()
                    .map(|(index, image)| {
                        image_thumbnail(
                            &self.thumbnails,
                            index,
                            &image.path,
                            image.name.as_deref(),
                            &FileSource::Focus,
                            palette,
                            cx,
                        )
                    })
                    .collect();
                if is_local_prompt_sender(sender) {
                    message.copy_text = Some(text);
                    message.text_focus = Some(self.timeline_focus.clone());
                } else {
                    let key = format!("prompt:{}", event.id);
                    let expanded = self.expanded_events.contains_key(&key);
                    let plugin = sender.strip_prefix("plugin:");
                    let source = match plugin {
                        Some(id) => format!("插件 {id}"),
                        None => self.bridge.display_name(sender).map_or_else(
                            || {
                                origin_label(&SessionOrigin::Bot {
                                    bot_id: sender.to_owned(),
                                })
                            },
                            str::to_owned,
                        ),
                    };
                    message.appearance = ChatMessageAppearance::Compact;
                    message.accent = Some(palette.bot_accent);
                    message.format = Some(ChatContentFormat::Markdown);
                    message.avatar = plugin
                        .is_none()
                        .then(|| Self::bot_badge_icon(px(14.), cx).into_any_element());
                    message.header = Some(
                        sender_header(&source, None, None, &[], cx)
                            .text_color(palette.bot_accent)
                            .child(badge("bot-instruction", "指令", palette.bot_accent, false))
                            .into_any_element(),
                    );
                    if let Some(excerpt) = collapsed_prompt_excerpt(text) {
                        preview = format!("{excerpt}…");
                        message.collapsed = !expanded;
                        message.collapsed_preview = Some(&preview);
                        message.preview_lines = PROMPT_PREVIEW_LINES;
                        message.header_action = Some(
                            Button::new("toggle-prompt")
                                .debug_selector(|| key.clone())
                                .ghost()
                                .ml_auto()
                                .h(px(24.))
                                .px_2()
                                .flex_shrink_0()
                                .toggled(expanded)
                                .text_size(px(12.))
                                .text_color(palette.text_secondary)
                                .label(if expanded { "收起" } else { "展开全部" })
                                .on_click(
                                    cx.listener(move |view, _, _, cx| view.toggle_event(&key, cx)),
                                ),
                        );
                    }
                }
            }
            SessionEventKind::AssistantDelta { text } => {
                message.content = Some(text);
            }
            SessionEventKind::Completed {
                summary,
                changed_files,
            } => {
                message.content = (!has_reply && !summary.trim().is_empty()).then_some(summary);
                message.changed_files = changed_files;
            }
            SessionEventKind::Failed { message: error } => {
                detail = format!("执行失败：{error}");
                message.status = Some((&detail, Tone::Danger));
                message.appearance = ChatMessageAppearance::Danger;
            }
            SessionEventKind::Cancelled => message.status = Some(("已停止", Tone::Muted)),
            SessionEventKind::ThoughtDelta { .. } | SessionEventKind::ToolCall { .. } => {}
        }
        if message.role == ChatMessageRole::Assistant {
            if message.header.is_some() {
                #[cfg(target_os = "macos")]
                {
                    use objc2_foundation::{NSDate, NSDateFormatter, NSString};
                    thread_local! {
                        static CLOCK: objc2::rc::Retained<NSDateFormatter> = {
                            let formatter = NSDateFormatter::new();
                            formatter.setDateFormat(Some(&NSString::from_str("HH:mm")));
                            formatter
                        };
                    }
                    time = CLOCK.with(|clock| {
                        clock
                            .stringFromDate(&NSDate::dateWithTimeIntervalSince1970(
                                event.timestamp_ms as f64 / 1000.,
                            ))
                            .to_string()
                    });
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let minutes = event.timestamp_ms.div_euclid(60000).rem_euclid(1440);
                    time = format!("{:02}:{:02} UTC", minutes / 60, minutes % 60);
                }
                message.timestamp = Some(&time);
            }
            if let Some(text) = message.content.filter(|text| !text.trim().is_empty()) {
                message.hover_actions = true;
                let text = text.to_owned();
                message.actions.push(
                    icon_button("copy-reply", AppIcon::Copy, "复制回复")
                        .debug_selector(|| "copy-reply".into())
                        .size(px(24.))
                        .text_color(palette.text_secondary)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            view.toast(ToastKind::Success, "已复制回复", cx);
                        }))
                        .into_any_element(),
                );
                row = row.debug_selector(|| format!("assistant-reply:{}", event.id));
            }
        }
        row.child(message.render(cx))
    }
}
