use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::Map;
use std::path::PathBuf;
use tether_plugins::ui::{ImageRadius, PromptImage};

use super::{
    attachments, icon_button, radius_px, AppIcon, AttachmentSource, Context, Div, EntityId,
    ImageAttachment, Palette, PluginInputKind, PluginRenderer, PluginTextarea, Surface,
    TetherWindow, ToastKind, UiNode, Value, Window,
};
use gpui_kit::{
    base::h_flex,
    component::{label::Label, tooltip::Tooltip, Icon},
    prelude::FluentBuilder as _,
    *,
};

#[derive(Clone)]
pub(super) struct TextareaTarget {
    plugin: String,
    slot: Surface,
    path: SharedString,
    editor: EntityId,
    revision: Option<u64>,
    action: String,
    allow_images: bool,
}

impl TextareaTarget {
    pub(super) fn new(
        plugin: &str,
        slot: Surface,
        path: SharedString,
        field: &PluginTextarea,
    ) -> Self {
        Self {
            plugin: plugin.to_owned(),
            slot,
            path,
            editor: field.state.entity_id(),
            revision: field.revision,
            action: field.action.clone(),
            allow_images: field.allow_images,
        }
    }

    fn field<'a>(&self, view: &'a mut TetherWindow) -> Option<&'a mut PluginTextarea> {
        let widgets = view.plugins.widgets_mut(&self.plugin, self.slot)?;
        if widgets.rendered_inputs.get(&self.path) != Some(&PluginInputKind::Textarea) {
            return None;
        }
        widgets.textareas.get_mut(&self.path).filter(|field| {
            field.allow_images == self.allow_images
                && field.state.entity_id() == self.editor
                && field.revision == self.revision
                && field.action == self.action
        })
    }
}

pub(super) struct TextareaSubmission {
    target: TextareaTarget,
    key: Option<String>,
    images: Vec<ImageAttachment>,
}

impl TextareaSubmission {
    pub(super) fn new(
        plugin: &str,
        slot: Surface,
        path: SharedString,
        field: &PluginTextarea,
        key: Option<String>,
    ) -> Self {
        Self {
            target: TextareaTarget::new(plugin, slot, path, field),
            key,
            images: field.attachments.clone(),
        }
    }
}

pub(super) fn textarea_thumbnails(
    images: &[ImageAttachment],
    target: TextareaTarget,
    palette: Palette,
    cx: &Context<TetherWindow>,
) -> Div {
    h_flex()
        .flex_wrap()
        .gap_2()
        .pt_1()
        .pb_2()
        .children(images.iter().enumerate().map(|(index, image)| {
            let target = target.clone();
            let name = image.name.clone().unwrap_or_else(|| "附件".into());
            let unavailable =
                move || image_placeholder(name.clone().into(), palette).into_any_element();
            let path = image.path.clone();
            div()
                .id(("plugin-attachment", index))
                .relative()
                .size(px(52.))
                .flex_shrink_0()
                .rounded(px(6.))
                .overflow_hidden()
                .bg(palette.inset_bg)
                .debug_selector(move || format!("plugin-attachment:{index}"))
                .child(
                    img(path.clone())
                        .size_full()
                        .rounded(px(6.))
                        .object_fit(ObjectFit::Cover)
                        .with_fallback(unavailable),
                )
                .child(
                    icon_button("remove-image", AppIcon::Close, "移除图片")
                        .absolute()
                        .right(px(1.))
                        .top(px(1.))
                        .size(px(18.))
                        .rounded(px(5.))
                        .bg(palette.surface_bg)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(field) = target.field(view) {
                                field.attachments.retain(|image| image.path != path);
                                cx.notify();
                            }
                        })),
                )
        }))
}

impl TetherWindow {
    pub(super) fn pick_plugin_images(
        &mut self,
        plugin: &str,
        slot: Surface,
        path: &SharedString,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.plugins.widgets_mut(plugin, slot).and_then(|widgets| {
            (widgets.rendered_inputs.get(path) == Some(&PluginInputKind::Textarea))
                .then(|| widgets.textareas.get(path))
                .flatten()
                .filter(|field| field.allow_images)
        }) else {
            return;
        };
        let target = TextareaTarget::new(plugin, slot, path.clone(), field);
        let picker = cx.prompt_for_paths(attachments::picker_options());
        cx.spawn_in(window, async move |view, cx| {
            let result = picker
                .await
                .map_err(|error| error.to_string())
                .and_then(|paths| paths.map_err(|error| error.to_string()));
            let _ = view.update_in(cx, |view, window, cx| match result {
                Ok(Some(paths)) => {
                    if let Some(field) = target.field(view) {
                        field.state.update(cx, |state, cx| state.focus(window, cx));
                    }
                    view.import_plugin_images(
                        target,
                        paths.into_iter().map(AttachmentSource::File).collect(),
                        window,
                        cx,
                    );
                }
                Ok(None) => {}
                Err(error) => view.toast(
                    ToastKind::Warning,
                    format!("无法打开图片选择器：{error}"),
                    cx,
                ),
            });
        })
        .detach();
    }

    pub(super) fn import_plugin_images(
        &mut self,
        target: TextareaTarget,
        sources: Vec<AttachmentSource>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = target.field(self) else {
            return;
        };
        let remaining = attachments::MAX_IMAGES - field.attachments.len();
        if remaining == 0 {
            self.toast(ToastKind::Warning, "每条消息最多添加 6 张图片", cx);
            return;
        }
        let save = cx.background_spawn(async move { attachments::save_images(sources, remaining) });
        cx.spawn_in(window, async move |view, cx| {
            let (mut images, mut warning) = save.await;
            let _ = view.update_in(cx, |view, _, cx| {
                if let Some(field) = target.field(view) {
                    let count = images
                        .len()
                        .min(attachments::MAX_IMAGES - field.attachments.len());
                    field.attachments.extend(images.drain(..count));
                    if !images.is_empty() {
                        warning.get_or_insert("每条消息最多添加 6 张图片".into());
                    }
                    if let Some(warning) = warning {
                        view.toast(ToastKind::Warning, warning, cx);
                    }
                    cx.notify();
                }
            });
            for image in images {
                let _ = std::fs::remove_file(image.path);
            }
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn plugin_submit_with_images(
        &mut self,
        plugin: String,
        action: String,
        mut payload: Value,
        textareas: Vec<TextareaSubmission>,
        slot: Surface,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if textareas.iter().all(|textarea| textarea.images.is_empty()) {
            self.plugin_action(&plugin, &action, payload, slot.origin(), |_| {}, cx);
            return;
        }
        let (targets, images): (Vec<_>, Vec<_>) = textareas
            .into_iter()
            .map(|textarea| (textarea.target, (textarea.key, textarea.images)))
            .unzip();
        let encode = cx.background_spawn(async move {
            let mut input_images = Map::new();
            for (key, images) in images {
                if images.is_empty() {
                    continue;
                }
                let images = images
                    .into_iter()
                    .map(|image| {
                        Ok(PromptImage {
                            media_type: image.mime_type,
                            data_base64: STANDARD.encode(std::fs::read(&image.path)?),
                            filename: image.name,
                            path: Some(image.path),
                            width: None,
                            height: None,
                        })
                    })
                    .collect::<std::io::Result<Vec<_>>>()?;
                let images = serde_json::to_value(images)?;
                if let Some(key) = key {
                    input_images.insert(key, images);
                } else {
                    payload["images"] = images;
                }
            }
            if !input_images.is_empty() {
                payload["input_images"] = Value::Object(input_images);
            }
            Ok::<_, std::io::Error>(payload)
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = encode.await;
            let _ = view.update_in(cx, |view, _, cx| {
                if targets.iter().any(|target| target.field(view).is_none()) {
                    return;
                }
                match result {
                    Ok(payload) => {
                        view.plugin_action(&plugin, &action, payload, slot.origin(), |_| {}, cx);
                    }
                    Err(error) => {
                        view.toast(ToastKind::Warning, format!("无法读取附件：{error}"), cx)
                    }
                }
            });
        })
        .detach();
    }
}

impl PluginRenderer<'_, '_> {
    pub(super) fn render_image(&self, node: &UiNode, id: SharedString) -> AnyElement {
        let UiNode::Image {
            path,
            data_url,
            media_type,
            data_base64,
            alt,
            width,
            height,
            max_width,
            max_height,
            radius,
            ..
        } = node
        else {
            unreachable!();
        };
        let inline = data_url
            .as_deref()
            .and_then(|url| url.strip_prefix("data:")?.split_once(";base64,"))
            .or_else(|| media_type.as_deref().zip(data_base64.as_deref()));
        let path = path.as_ref().map(PathBuf::from);
        let name: SharedString = alt
            .clone()
            .or_else(|| {
                path.as_ref()?
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "图片".into())
            .into();
        let source = path
            .as_ref()
            .filter(|path| path.is_file())
            .cloned()
            .map(ImageSource::from)
            .or_else(|| {
                let (mime, encoded) = inline?;
                let format = ImageFormat::from_mime_type(mime)?;
                let bytes = STANDARD.decode(encoded).ok()?;
                Some(ImageSource::from(std::sync::Arc::new(Image::from_bytes(
                    format, bytes,
                ))))
            });
        let palette = Palette::current(self.cx);
        let radius = match radius {
            Some(ImageRadius::Pixels(value)) => px(value.max(0.)),
            Some(ImageRadius::Named(name)) => radius_px(Some(name), 8.),
            None => px(8.),
        };
        let placeholder = {
            let name = name.clone();
            move || image_placeholder(name.clone(), palette).into_any_element()
        };
        div()
            .id(id)
            .debug_selector(|| "plugin-node:image".into())
            .role(Role::Image)
            .aria_label(name.clone())
            .w(px(width.unwrap_or(160.).max(0.)))
            .h(px(height.unwrap_or(110.).max(0.)))
            .max_w_full()
            .when_some(*max_width, |el, limit| {
                el.w(px(width.unwrap_or(160.).min(limit).max(0.)))
            })
            .when_some(*max_height, |el, limit| el.max_h(px(limit.max(0.))))
            .rounded(radius)
            .overflow_hidden()
            .when_some(path.filter(|path| path.is_file()), |el, path| {
                let tip = name.clone();
                el.cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .role(Role::Button)
                    .aria_label(format!("打开图片 {name}"))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        cx.open_with_system(&path);
                    })
            })
            .child(match source {
                Some(source) => img(source)
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(placeholder)
                    .into_any_element(),
                None => placeholder(),
            })
            .into_any_element()
    }
}

fn image_placeholder(name: SharedString, palette: Palette) -> Div {
    h_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_1()
        .px_2()
        .bg(palette.inset_bg)
        .child(
            Icon::new(AppIcon::Image)
                .size(px(14.))
                .flex_shrink_0()
                .text_color(palette.text_secondary),
        )
        .child(
            Label::new(name)
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(palette.text_secondary),
        )
}
