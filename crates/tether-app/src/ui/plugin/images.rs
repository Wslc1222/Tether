use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::Map;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use tether_plugins::ui::{ImageRadius, PromptImage};

use super::{
    attachments, icon_button, radius_px, AppIcon, AttachmentSource, Context, Div, DraftImage,
    EntityId, Palette, PluginInputKind, PluginRenderer, PluginTextarea, Surface, TetherWindow,
    ToastKind, UiNode, Value, Window, RADIUS_CONTROL,
};
use gpui_kit::{
    base::h_flex,
    component::{label::Label, tooltip::Tooltip, Icon},
    prelude::FluentBuilder as _,
    *,
};

use crate::ui::markdown::{preview_source, PreviewInput, RenderCache};

const INLINE_IMAGE_CACHE_BYTES: usize = 24 * 1024 * 1024;
const INLINE_IMAGE_CACHE_CAPACITY: usize = 128;

struct CachedInlineImage {
    format: ImageFormat,
    encoded: SharedString,
    image: Option<Arc<Image>>,
    bytes: usize,
    used: u64,
}

struct PluginImageCache {
    inline: HashMap<u64, CachedInlineImage>,
    bytes: usize,
    clock: u64,
    paths: RenderCache<PathBuf, (Instant, bool)>,
}

impl Global for PluginImageCache {}

impl Default for PluginImageCache {
    fn default() -> Self {
        Self {
            inline: HashMap::new(),
            bytes: 0,
            clock: 0,
            paths: RenderCache::new(256, usize::MAX),
        }
    }
}

fn inline_image(
    mime: &str,
    encoded: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<(u64, Arc<Image>)> {
    let format = ImageFormat::from_mime_type(mime)?;
    let mut hasher = DefaultHasher::new();
    (format, encoded).hash(&mut hasher);
    let key = hasher.finish();
    // 标准 Base64 每四个字符最多解出三个字节。超过预算时仅由挂载节点持有。
    if encoded.len() + base64::decoded_len_estimate(encoded.len()) > INLINE_IMAGE_CACHE_BYTES {
        let state = window.use_keyed_state(("plugin-large-image", key), cx, |_, _| {
            STANDARD
                .decode(encoded)
                .ok()
                .map(|bytes| Arc::new(Image::from_bytes(format, bytes)))
        });
        return state.read(cx).clone().map(|image| (key, image));
    }
    let cache = cx.default_global::<PluginImageCache>();
    cache.clock += 1;
    let used = cache.clock;
    if let Some(entry) = cache.inline.get_mut(&key) {
        if entry.format == format && entry.encoded.as_ref() == encoded {
            entry.used = used;
            return entry.image.clone().map(|image| (key, image));
        }
    }
    let image = STANDARD
        .decode(encoded)
        .ok()
        .map(|bytes| Arc::new(Image::from_bytes(format, bytes)));
    let bytes = encoded.len() + image.as_ref().map_or(0, |image| image.bytes.len());
    let replaced = cache.inline.insert(
        key,
        CachedInlineImage {
            format,
            encoded: encoded.into(),
            image: image.clone(),
            bytes,
            used,
        },
    );
    cache.bytes = cache.bytes + bytes - replaced.map_or(0, |entry| entry.bytes);
    trim_inline_images(cx);
    image.map(|image| (key, image))
}

fn trim_inline_images(cx: &mut App) {
    let cache = cx.default_global::<PluginImageCache>();
    while cache.inline.len() > INLINE_IMAGE_CACHE_CAPACITY || cache.bytes > INLINE_IMAGE_CACHE_BYTES
    {
        let Some((&oldest, _)) = cache
            .inline
            .iter()
            .filter(|(_, entry)| {
                entry
                    .image
                    .as_ref()
                    .is_none_or(|image| Arc::strong_count(image) == 1)
            })
            .min_by_key(|(_, entry)| entry.used)
        else {
            // 在用图片可暂时超出预算，节点释放引用后再收缩。
            break;
        };
        let entry = cache.inline.remove(&oldest).unwrap();
        cache.bytes -= entry.bytes;
    }
}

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
    images: Vec<DraftImage>,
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

#[derive(IntoElement)]
struct ComposerThumbnail {
    view: WeakEntity<TetherWindow>,
    key: attachments::ThumbnailKey,
    name: SharedString,
    palette: Palette,
}

impl RenderOnce for ComposerThumbnail {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        // 在父视图完成 render 后读取同一份缓存，沿用聊天附件的可见性与重试机制。
        self.view
            .update(cx, |view, cx| {
                let fallback = view
                    .thumbnails
                    .borrow()
                    .failed(&self.key)
                    .then(|| image_placeholder(self.name, self.palette).into_any_element());
                crate::ui::chat::message::attachment_thumbnail(
                    &view.thumbnails,
                    self.key,
                    fallback,
                    cx,
                )
            })
            .unwrap_or_else(|_| div())
    }
}

pub(super) fn textarea_thumbnails(
    images: &[DraftImage],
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
            let path = image.path.clone();
            div()
                .id(("plugin-attachment", index))
                .relative()
                .size(px(52.))
                .flex_shrink_0()
                .rounded(RADIUS_CONTROL)
                .overflow_hidden()
                .bg(palette.inset_bg)
                .debug_selector(move || format!("plugin-attachment:{index}"))
                .child(ComposerThumbnail {
                    view: cx.weak_entity(),
                    key: attachments::ThumbnailKey {
                        path: path.clone(),
                        size: attachments::ThumbnailSize::Composer,
                    },
                    name: name.into(),
                    palette,
                })
                .child(
                    icon_button("remove-image", AppIcon::Close, "移除图片")
                        .absolute()
                        .right(px(1.))
                        .top(px(1.))
                        .size(px(18.))
                        .rounded(RADIUS_CONTROL)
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
                        #[cfg(target_os = "macos")]
                        crate::webview::ensure_gpui_first_responder(window);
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
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let save =
            cx.background_spawn(
                async move { attachments::save_images(&runtime, sources, remaining) },
            );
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
            .map(|textarea| {
                let batch = textarea
                    .images
                    .iter()
                    .map(Arc::downgrade)
                    .collect::<Rc<[_]>>();
                ((textarea.target, batch), (textarea.key, textarea.images))
            })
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
                            media_type: image.mime_type.clone(),
                            data_base64: STANDARD.encode(std::fs::read(&image.path)?),
                            filename: image.name.clone(),
                            path: Some(image.path.clone()),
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
                if targets
                    .iter()
                    .any(|(target, _)| target.field(view).is_none())
                {
                    return;
                }
                match result {
                    Ok(payload) => {
                        // 回显可能先于派发结果抵达。按批次身份撤销，避免旧失败回调清掉新提交。
                        for (target, batch) in &targets {
                            if let Some(field) = target.field(view) {
                                field.submitted_images = batch.clone();
                            }
                        }
                        view.plugin_action_with_result(
                            &plugin,
                            &action,
                            payload,
                            slot.origin(),
                            move |view, sent| {
                                if sent {
                                    return;
                                }
                                for (target, batch) in targets {
                                    if let Some(field) = target.field(view) {
                                        if Rc::ptr_eq(&field.submitted_images, &batch) {
                                            field.submitted_images = Rc::default();
                                        }
                                    }
                                }
                            },
                            cx,
                        );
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
    pub(super) fn render_image(&mut self, node: &UiNode, id: SharedString) -> AnyElement {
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
        let path = path.as_ref().map(PathBuf::from).and_then(|path| {
            if path.is_absolute() {
                Some(path)
            } else {
                self.markdown_workspace.map(|root| root.join(path))
            }
        });
        let name: SharedString = alt
            .clone()
            .or_else(|| {
                path.as_ref()?
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "图片".into())
            .into();
        let path = path.filter(|path| {
            let now = Instant::now();
            let cache = &mut self.cx.default_global::<PluginImageCache>().paths;
            if let Some((checked, exists)) = cache.get_mut::<Path>(path) {
                if now.duration_since(*checked) < Duration::from_secs(1) {
                    return *exists;
                }
            }
            let exists = path.is_file();
            cache.insert(path.clone(), (now, exists), 0);
            exists
        });
        let bounds = (
            (width.unwrap_or(160.).min(max_width.unwrap_or(f32::MAX)) * 2.)
                .ceil()
                .clamp(1., 4096.) as usize,
            (height.unwrap_or(110.).min(max_height.unwrap_or(f32::MAX)) * 2.)
                .ceil()
                .clamp(1., 4096.) as usize,
        );
        let source = path
            .clone()
            .map(|path| PreviewInput::Paths(vec![path]))
            .or_else(|| {
                let (mime, encoded) = inline?;
                let (key, image) = inline_image(mime, encoded, self.window, self.cx)?;
                // GPUI 的 Img 元素可在每帧结束后释放。由仍挂载的状态持有引用，
                // 避免下一帧先渲染的新图片淘汰稍后才会绘制的旧图片。
                self.window
                    .use_keyed_state(("plugin-inline-image", key), self.cx, |_, cx| {
                        cx.on_release(|image: &mut Option<Arc<Image>>, cx| {
                            image.take();
                            cx.defer(trim_inline_images);
                        })
                        .detach();
                        Some(image.clone())
                    });
                Some(PreviewInput::Inline(image))
            })
            .map(|input| preview_source(input, bounds));
        let palette = Palette::current(self.cx);
        let radius = match radius {
            Some(ImageRadius::Pixels(value)) => px(value.max(0.)),
            Some(ImageRadius::Named(name)) => radius_px(Some(name), RADIUS_CONTROL),
            None => RADIUS_CONTROL,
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
            .when_some(path, |el, path| {
                let tip = name.clone();
                let file_source = self.file_source.clone();
                el.cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .role(Role::Button)
                    .aria_label(format!("打开图片 {name}"))
                    .map(|el| self.slot.clickable(el))
                    .on_click(self.cx.listener(move |view, _, _, cx| {
                        cx.stop_propagation();
                        view.open_conversation_file(
                            path.clone(),
                            None,
                            &file_source,
                            |cx, path| cx.open_with_system(path),
                            cx,
                        );
                    }))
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

#[cfg(test)]
mod tests {
    use super::{inline_image, trim_inline_images, Arc, PluginImageCache, STANDARD};
    use base64::Engine as _;
    use gpui_kit::{px, size, App, Context, Empty, IntoElement, Render, TestAppContext, Window};

    struct ImageHost;

    impl Render for ImageHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Empty
        }
    }

    #[gpui_kit::test]
    fn oversized_base64_is_reused_only_while_mounted(cx: &mut TestAppContext) {
        struct LargeImage(String, Option<std::sync::Weak<gpui_kit::Image>>);
        impl Render for LargeImage {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                if !self.0.is_empty() {
                    let (key, image) = inline_image("image/png", &self.0, window, cx).unwrap();
                    assert!(!cx
                        .default_global::<PluginImageCache>()
                        .inline
                        .contains_key(&key));
                    if let Some(previous) = &self.1 {
                        assert!(Arc::ptr_eq(&image, &previous.upgrade().unwrap()));
                    }
                    self.1 = Some(Arc::downgrade(&image));
                }
                Empty
            }
        }
        let window = cx.open_window(size(px(100.), px(100.)), |_, _| {
            LargeImage("AAAA".repeat(super::INLINE_IMAGE_CACHE_BYTES / 7 + 1), None)
        });
        let mut visual = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        for _ in 0..2 {
            visual.update(|window, cx| window.draw(cx).clear(cx));
        }
        window
            .update(&mut visual, |view, _, cx| {
                view.0.clear();
                cx.notify();
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        window
            .read_with(&visual, |view, _| {
                assert!(view.1.as_ref().unwrap().upgrade().is_none())
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn inline_images_survive_cache_pressure_until_their_references_are_released(
        cx: &mut TestAppContext,
    ) {
        let window = cx.open_window(size(px(100.), px(100.)), |_, _| ImageHost);
        window
            .update(cx, |_, window, cx| {
                let cx: &mut App = cx;
                let (key, first) = inline_image("image/png", "YQ==", window, cx).unwrap();
                let retained: Vec<_> = (0..128_u8)
                    .map(|byte| {
                        inline_image("image/png", &STANDARD.encode([byte, 0]), window, cx)
                            .unwrap()
                            .1
                    })
                    .collect();
                let (_, recent) = inline_image("image/png", "YQ==", window, cx).unwrap();
                assert!(Arc::ptr_eq(&first, &recent));
                assert_eq!(cx.global::<PluginImageCache>().inline.len(), 129);

                drop(first);
                drop(recent);
                trim_inline_images(cx);
                let cache = cx.global::<PluginImageCache>();
                assert_eq!(cache.inline.len(), 128);
                assert!(!cache.inline.contains_key(&key));
                assert_eq!(retained.len(), 128);
            })
            .unwrap();
    }
}
