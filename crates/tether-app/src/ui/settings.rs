use std::{
    env,
    path::{Path, PathBuf},
};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        label::Label,
        switch::Switch,
        Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{FollowUpMode, PermissionMode, TitleGenerationConfig};

use crate::{
    icons::AppIcon,
    permissions::{DiskAccess, SystemPermissions},
};

use super::{
    model_picker::ModelPicker,
    motion::quiet_button,
    new_session::DraftOptions,
    palette::{self, Elevation, Palette, RADIUS_CONTROL},
    settings_card, status_dot,
    toast::ToastKind,
    TetherWindow, CHROME_TOP, READING_WIDTH,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SettingsSection {
    #[default]
    General,
    Runners,
    Bots,
    Plugins,
}

#[derive(Default)]
pub(super) enum AttachmentStatus {
    #[default]
    Idle,
    Busy,
    Scanned(tether_core::AttachmentScan),
    Done(String),
}

impl SettingsSection {
    const ALL: [Self; 4] = [Self::General, Self::Runners, Self::Bots, Self::Plugins];

    fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Runners => "runners",
            Self::Bots => "bots",
            Self::Plugins => "plugins",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::General => "通用与对话",
            Self::Runners => "执行器与权限",
            Self::Bots => "Bot 桥接",
            Self::Plugins => "插件设置",
        }
    }
}

pub(super) const PERMISSION_MODES: [PermissionMode; 4] = [
    PermissionMode::CliDefault,
    PermissionMode::ReadOnly,
    PermissionMode::AutoExecute,
    PermissionMode::FullAccess,
];

#[derive(Clone, Copy)]
struct Hsb {
    hue: f32,
    saturation: f32,
    brightness: f32,
}

impl Hsb {
    fn from_hex(hex: u32) -> Self {
        let c = rgb(hex);
        let brightness = c.r.max(c.g).max(c.b);
        let min = c.r.min(c.g).min(c.b);
        Self {
            hue: Hsla::from(c).h,
            saturation: if brightness == 0. {
                0.
            } else {
                1. - min / brightness
            },
            brightness,
        }
    }

    fn hex(self) -> u32 {
        let lightness = self.brightness * (1. - self.saturation / 2.);
        let span = lightness.min(1. - lightness);
        let saturation = if span == 0. {
            0.
        } else {
            (self.brightness - lightness) / span
        };
        palette::hex_value(hsla(self.hue % 1., saturation.clamp(0., 1.), lightness, 1.))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Channel {
    Hue,
    SaturationBrightness,
}

pub(super) struct AccentPicker {
    input: Entity<InputState>,
    hsb: Hsb,
    dragging: Option<Channel>,
    invalid: usize,
}

impl AccentPicker {
    pub(super) fn new(window: &mut Window, cx: &mut Context<TetherWindow>) -> Self {
        let hex = Palette::current(cx).raw_accent;
        let input = cx.new(|cx| InputState::new(window, cx).default_value(format!("#{hex:06X}")));
        cx.subscribe_in(&input, window, |view, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let value = input.read(cx).value();
                if let Some(hex) = palette::parse_hex(value.trim()) {
                    view.set_accent(hex, window, cx);
                } else {
                    view.accent_picker.invalid += 1;
                    cx.notify();
                }
            }
        })
        .detach();
        Self {
            input,
            hsb: Hsb::from_hex(hex),
            dragging: None,
            invalid: 0,
        }
    }

    fn preview(
        &mut self,
        channel: Channel,
        bounds: Bounds<Pixels>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) {
        let x = ((at.x - bounds.left()) / bounds.size.width).clamp(0., 1.);
        match channel {
            Channel::Hue => self.hsb.hue = x,
            Channel::SaturationBrightness => {
                self.hsb.saturation = x;
                self.hsb.brightness =
                    1. - ((at.y - bounds.top()) / bounds.size.height).clamp(0., 1.);
            }
        }
        self.invalid = 0;
        let hex = self.hsb.hex();
        self.input.update(cx, |input, cx| {
            input.set_value(format!("#{hex:06X}"), window, cx)
        });
        cx.notify();
    }

    fn track(&self, channel: Channel, cx: &mut Context<TetherWindow>) -> impl IntoElement {
        use std::{cell::Cell, rc::Rc};
        let hue = channel == Channel::Hue;
        let selector = if hue { "accent-hue" } else { "accent-sb" };
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let frame = bounds.clone();
        let release = move |view: &mut TetherWindow,
                            event: &MouseUpEvent,
                            window: &mut Window,
                            cx: &mut Context<TetherWindow>| {
            if view.accent_picker.dragging == Some(channel) {
                view.accent_picker
                    .preview(channel, frame.get(), event.position, window, cx);
                view.set_accent(view.accent_picker.hsb.hex(), window, cx);
            }
        };
        let mut track = h_flex()
            .id(selector)
            .debug_selector(move || selector.into())
            .relative()
            .w_full()
            .h(px(if hue { 16. } else { 112. }))
            .flex_shrink_0()
            .rounded(RADIUS_CONTROL)
            .cursor_crosshair()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let frame = bounds.clone();
                    move |view, event: &MouseDownEvent, window, cx| {
                        view.accent_picker.dragging = Some(channel);
                        view.accent_picker.preview(
                            channel,
                            frame.get(),
                            event.position,
                            window,
                            cx,
                        );
                    }
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(release.clone()))
            .on_mouse_up_out(MouseButton::Left, cx.listener(release));
        let gradient = |angle, from: Hsla, to: Hsla| {
            linear_gradient(
                angle,
                linear_color_stop(from, 0.),
                linear_color_stop(to, 1.),
            )
        };
        let mut background = h_flex()
            .absolute()
            .inset_0()
            .rounded(RADIUS_CONTROL)
            .overflow_hidden();
        let (x, y) = if hue {
            let stop = |i| hsla((i % 6) as f32 / 6., 1., 0.5, 1.);
            background = background.children((0..6).map(|i| {
                div()
                    .flex_1()
                    .h_full()
                    .bg(gradient(90., stop(i), stop(i + 1)))
            }));
            (self.hsb.hue, 0.5)
        } else {
            background = background
                .bg(gradient(90., white(), hsla(self.hsb.hue % 1., 1., 0.5, 1.)))
                .child(
                    div()
                        .size_full()
                        .bg(gradient(180., transparent_black(), black())),
                );
            (self.hsb.saturation, 1. - self.hsb.brightness)
        };
        if self.dragging == Some(channel) {
            let frame = bounds.clone();
            let update = cx.listener(move |view, event: &MouseMoveEvent, window, cx| {
                if view.accent_picker.dragging == Some(channel)
                    && event.pressed_button == Some(MouseButton::Left)
                {
                    view.accent_picker
                        .preview(channel, frame.get(), event.position, window, cx);
                }
            });
            track = track.child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        window.on_mouse_event(move |event, phase, window, cx| {
                            if phase.capture() {
                                update(event, window, cx);
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        track
            .child(background)
            .child(
                canvas(move |rect, _, _| bounds.set(rect), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(x))
                    .top(relative(y))
                    .ml(px(-7.))
                    .mt(px(-7.))
                    .size(px(14.))
                    .rounded_full()
                    .border_2()
                    .border_color(white())
                    .shadow(vec![
                        BoxShadow::new(px(0.), px(0.), black().opacity(0.7)).blur_radius(px(3.))
                    ]),
            )
    }
}

impl TetherWindow {
    pub(super) fn set_accent(&mut self, hex: u32, window: &mut Window, cx: &mut Context<Self>) {
        let picker = &mut self.accent_picker;
        // 拖动到灰阶或纯黑时保留色相，下一次提高饱和度或明度仍能还原。
        if picker.dragging.take().is_none() {
            picker.hsb = Hsb::from_hex(hex);
        }
        picker.invalid = 0;
        let value = format!("#{hex:06X}");
        picker
            .input
            .update(cx, |input, cx| input.set_value(value.clone(), window, cx));
        let current = Palette::current(cx);
        if current.raw_accent != hex {
            palette::save_pref("AccentHex", &value, cx);
            let mut palette = Palette::with_accent(current.is_dark, hex);
            palette.preference = current.preference;
            palette.reading_width = current.reading_width;
            palette.apply(cx);
        }
        cx.notify();
    }

    fn appearance_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        use tether_plugins::ThemePreference::{Dark, Light, System};
        let palette = Palette::current(cx);
        let slider = super::motion::SegmentSlider::new("appearance-mode", true, window, cx);
        let modes = [
            (System, "跟随系统", "theme-system"),
            (Light, "浅色", "theme-light"),
            (Dark, "深色", "theme-dark"),
        ]
        .map(|(mode, label, id)| {
            let button = Button::new(id)
                .label(label)
                .accessibility_label(format!("主题模式：{label}"))
                .on_click(
                    cx.listener(move |_, _, window, cx| palette::set_theme(mode, window, cx)),
                );
            segment_button(
                button,
                id,
                palette.preference == mode,
                &slider,
                palette,
                window,
                cx,
            )
            .debug_selector(move || id.into())
        });
        let picker = &self.accent_picker;
        let hex = picker.hsb.hex();
        let preview = if picker.dragging.is_some() {
            Palette::with_accent(palette.is_dark, hex)
        } else {
            palette
        };
        let swatches = palette::ACCENTS.map(|(name, value)| {
            let selected = hex == value;
            let color = Hsla::from(rgb(value));
            let check = if palette::luminance(color) > 0.179 {
                black()
            } else {
                white()
            };
            let key = ElementId::from(("accent-swatch", value as usize));
            let pressed = super::motion::pointer_state(key.clone(), window, cx)
                .read(cx)
                .1;
            let offset =
                super::motion::press_offset(("swatch-press", value as usize), pressed, window, cx);
            let ring = if selected {
                palette.text_primary
            } else {
                transparent_black()
            };
            let button = h_flex()
                .id(key.clone())
                .size(px(31.))
                .justify_center()
                .rounded_full()
                .relative()
                .top(offset)
                .border_1()
                .border_color(ring)
                .debug_selector(move || format!("accent-{value:06X}"))
                .child(
                    h_flex()
                        .size(px(23.))
                        .justify_center()
                        .rounded_full()
                        .bg(color)
                        .when(selected, |dot| {
                            dot.child(Icon::new(AppIcon::Check).size(px(15.)).text_color(check))
                        }),
                )
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(name).build(window, cx)
                })
                .on_click(
                    cx.listener(move |view, _, window, cx| view.set_accent(value, window, cx)),
                );
            super::motion::interactive_surface(
                button,
                key,
                transparent_black(),
                palette.hover(),
                window,
                cx,
            )
        });
        let input = div()
            .w(px(116.))
            .child(Input::new(&picker.input).small().aria_label("重点色 Hex"));
        let input = if picker.invalid == 0 {
            input.into_any_element()
        } else {
            super::motion::shake(input, ("accent-error", picker.invalid), cx)
        };
        let elevation = if picker.dragging.is_some() {
            Elevation::Raised
        } else {
            Elevation::None
        };
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .justify_between()
                    .child(Label::new("外观与重点色").text_sm().font_semibold())
                    .child(segmented_control(palette, &slider, modes)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .children(swatches)
                    .child(div().flex_1())
                    .child(
                        Button::new("accent-reset")
                            .debug_selector(|| "accent-reset".into())
                            .small()
                            .ghost()
                            .label("恢复默认")
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.set_accent(palette::DEFAULT_ACCENT, window, cx)
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_4()
                    .p_3()
                    .rounded(RADIUS_CONTROL)
                    .bg(preview.island_bg)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(100.))
                            .gap_3()
                            .child(picker.track(Channel::SaturationBrightness, cx))
                            .child(picker.track(Channel::Hue, cx)),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .w(px(116.))
                            .child(
                                h_flex()
                                    .justify_center()
                                    .h(px(36.))
                                    .rounded(RADIUS_CONTROL)
                                    .shadow(elevation.shadows(preview.is_dark))
                                    .bg(preview.accent)
                                    .child(
                                        Label::new("按钮预览")
                                            .text_sm()
                                            .text_color(preview.accent_foreground),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .size(px(14.))
                                            .rounded_full()
                                            .bg(rgb(hex))
                                            .border_1()
                                            .border_color(palette.control_border),
                                    )
                                    .child(
                                        Label::new("重点色")
                                            .text_xs()
                                            .text_color(preview.accent_text),
                                    ),
                            )
                            .child(input)
                            .child(
                                if picker.invalid > 0 {
                                    Label::new("请输入 #RRGGBB").text_color(palette.status_error)
                                } else {
                                    Label::new("回车应用").text_color(palette.text_secondary)
                                }
                                .text_xs(),
                            ),
                    ),
            )
    }
}

impl TetherWindow {
    pub(super) fn select_settings_section(
        &mut self,
        section: SettingsSection,
        cx: &mut Context<Self>,
    ) {
        let index = SettingsSection::ALL
            .iter()
            .position(|item| *item == section)
            .unwrap();
        self.settings_plugin_target = None;
        self.settings_scroll.scroll_to_top_of_item(index);
        self.settings_section = section;
        cx.notify();
    }

    pub(super) fn settings_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        v_flex()
            .size_full()
            .debug_selector(|| "settings-sidebar".into())
            .pt(px(18.))
            .child(
                Label::new("设置")
                    .px_2()
                    .mb_2()
                    .text_size(px(19.))
                    .font_semibold(),
            )
            .flex_shrink_0()
            .px_3()
            .gap_1()
            .children(
                SettingsSection::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, section)| {
                        let id = section.id();
                        let selected = self.settings_section == section;
                        let button = Button::new(("settings-nav-button", index))
                            .w_full()
                            .h(px(32.))
                            .px_3()
                            .toggled(selected)
                            .icon(
                                Icon::new(match section {
                                    SettingsSection::General => AppIcon::Settings,
                                    SettingsSection::Runners => AppIcon::SquareTerminal,
                                    SettingsSection::Bots => AppIcon::Cable,
                                    SettingsSection::Plugins => AppIcon::Blocks,
                                })
                                .size(px(14.)),
                            )
                            .accessibility_label(section.title())
                            .child(
                                Label::new(section.title())
                                    .w_full()
                                    .text_left()
                                    .text_size(px(12.5))
                                    .font_medium(),
                            )
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.select_settings_section(section, cx);
                            }));
                        quiet_button(
                            button,
                            ("settings-nav", index),
                            if selected {
                                (palette.selected_bg(), palette.accent)
                            } else {
                                (transparent_black(), palette.text_secondary)
                            },
                            window,
                            cx,
                        )
                        .debug_selector(move || format!("settings-nav-{id}"))
                    }),
            )
    }
    pub(super) fn settings(
        &self,
        plugin_settings: Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = Palette::current(cx);
        let divider = || div().w_full().h(px(1.)).bg(palette.hairline);
        let general = settings_card(palette)
            .child(
                Label::new(SettingsSection::General.title())
                    .text_size(px(20.))
                    .font_semibold(),
            )
            .child(self.follow_up_settings(window, cx))
            .child(divider())
            .child(self.motion_settings(window, cx))
            .child(divider())
            .child(self.appearance_settings(window, cx))
            .child(divider())
            .child(self.notification_settings(cx))
            .child(divider())
            .child(self.title_generation_settings(window, cx))
            .child(divider())
            .child(self.reading_settings(window, cx))
            .child(divider())
            .child(self.attachment_settings(cx))
            .child(divider())
            .child(self.update_settings(cx));
        let runners = settings_card(palette)
            .child(
                Label::new(SettingsSection::Runners.title())
                    .text_size(px(20.))
                    .font_semibold(),
            )
            .child(self.permission_settings(window, cx))
            .child(divider())
            .child(self.local_runners(cx))
            .child(divider())
            .child(self.system_permission_settings(cx));
        let plugins = plugin_settings.unwrap_or_else(|| {
            settings_card(palette)
                .child(
                    Label::new(SettingsSection::Plugins.title())
                        .text_size(px(20.))
                        .font_semibold(),
                )
                .child(
                    Label::new("暂无插件设置")
                        .text_sm()
                        .text_color(palette.text_secondary),
                )
        });

        let sections = v_flex()
            .id("settings-sections")
            .debug_selector(|| "settings-sections".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .pr_6()
            .pl_6()
            .gap_5()
            .overflow_y_scroll()
            .track_scroll(&self.settings_scroll)
            .on_scroll(cx.listener(|_, _, window, cx| {
                let view = cx.weak_entity();
                window.on_next_frame(move |_, cx| {
                    let _ = view.update(cx, |view, cx| {
                        let scroll = &view.settings_scroll;
                        let section = if scroll.max_offset().y > px(0.)
                            && -scroll.offset().y >= scroll.max_offset().y - px(1.)
                        {
                            SettingsSection::Plugins
                        } else {
                            SettingsSection::ALL[scroll.top_item()]
                        };
                        if view.settings_section != section {
                            view.settings_section = section;
                            cx.notify();
                        }
                    });
                });
            }))
            .children(
                SettingsSection::ALL
                    .into_iter()
                    .zip([general, runners, self.bridge_section(cx), plugins])
                    .map(|(section, card)| {
                        let id = section.id();
                        v_flex()
                            .w_full()
                            .max_w(px(READING_WIDTH))
                            .mx_auto()
                            .flex_shrink_0()
                            .child(
                                card.id(SharedString::from(format!("settings-section-{id}")))
                                    .debug_selector(move || format!("settings-card-{id}")),
                            )
                    }),
            );
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                h_flex()
                    .h(px(CHROME_TOP))
                    .flex_shrink_0()
                    .px_5()
                    .debug_selector(|| "settings-chrome".into())
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        Label::new(self.settings_section.title())
                            .text_sm()
                            .font_medium(),
                    ),
            )
            .child(div().h(px(20.)).flex_shrink_0())
            .child(sections)
    }

    pub(super) fn apply_permission_mode(&mut self, mode: PermissionMode) {
        self.permission_mode = mode;
        #[cfg(target_os = "macos")]
        // SAFETY: NSString 是 NSUserDefaults 支持的属性列表值。
        unsafe {
            super::NSUserDefaults::standardUserDefaults().setObject_forKey(
                Some(&super::NSString::from_str(serialize_permission_mode(mode))),
                &super::NSString::from_str(super::PERMISSION_MODE_KEY),
            );
        }
    }

    pub(super) fn set_global_permission(&mut self, mode: PermissionMode, cx: &mut Context<Self>) {
        if let Some(runtime) = &self.runtime {
            runtime.set_permission_mode(mode);
        }
        self.apply_permission_mode(mode);
        cx.notify();
    }

    fn permission_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let slider = super::motion::SegmentSlider::new("permissions", true, window, cx);
        let segments = PERMISSION_MODES.map(|mode| {
            let label = permission_label(mode);
            let selected = mode == self.permission_mode;
            let id = serialize_permission_mode(mode);
            segment_button(
                Button::new(id)
                    .label(label)
                    .accessibility_label(label)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.set_global_permission(mode, cx);
                    })),
                SharedString::from(format!("permission-mode-{id}")),
                selected,
                &slider,
                palette,
                window,
                cx,
            )
            .debug_selector(move || format!("permission-mode-{id}"))
        });
        let description = match self.permission_mode {
            PermissionMode::CliDefault => "沿用执行器配置。CLI 请求审批时可在会话中确认。",
            PermissionMode::ReadOnly => "限制文件写入和出站网络，自动拒绝权限请求。",
            PermissionMode::AutoExecute => "可在工作区写入和访问网络，执行时免审批。",
            PermissionMode::FullAccess => {
                "允许读写工作区外目录（如 /Applications/）和访问网络，执行时免审批。"
            }
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(Label::new("全局默认权限").text_sm().font_semibold())
                    .child(segmented_control(palette, &slider, segments)),
            )
            .child(
                Label::new(description)
                    .text_xs()
                    .text_color(palette.text_secondary),
            )
    }

    fn local_runners(&self, cx: &Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let ready = self.runtime.is_some();
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(Label::new("本机执行器").text_sm().font_semibold())
                    .child(
                        Button::new("detect-runners")
                            .ghost()
                            .small()
                            .icon(Icon::new(AppIcon::RefreshCw))
                            .label(if self.state.detecting {
                                "正在探测…"
                            } else {
                                "重新探测"
                            })
                            .disabled(!ready || self.state.detecting)
                            .on_click(cx.listener(|view, _, _, cx| view.detect_runners(cx))),
                    ),
            )
            .children(self.state.runners.iter().map(|runner| {
                let row_id = format!("settings-runner:{}", runner.id);
                let (status, color) = if runner.available {
                    ("可用", palette.status_ok)
                } else {
                    ("不可用", palette.text_secondary)
                };
                let path = runner
                    .binary_path
                    .as_deref()
                    .map(display_path)
                    .filter(|path| !path.is_empty());
                let subtitle = match (path, runner.detected_models.len()) {
                    (path, 0) => path,
                    (Some(path), count) => Some(format!("{path} · {count} 个模型")),
                    (None, count) => Some(format!("{count} 个模型")),
                };
                v_flex()
                    .id(SharedString::from(row_id.clone()))
                    .debug_selector(move || row_id.clone())
                    .gap_1p5()
                    .border_t_1()
                    .border_color(palette.hairline)
                    .pt_3()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap(px(6.))
                                    .child(self.runner_icon(&runner.id, px(15.), cx))
                                    .child(
                                        Label::new(runner.display_name.clone())
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_medium(),
                                    ),
                            )
                            .child(
                                h_flex().gap_1p5().child(status_dot(color)).child(
                                    Label::new(status)
                                        .text_xs()
                                        .text_color(palette.text_secondary),
                                ),
                            ),
                    )
                    .children(subtitle.map(|text| {
                        Label::new(text)
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_secondary)
                    }))
            }))
    }

    fn system_permission_settings(&self, cx: &Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let permissions = self
            .system_permissions
            .as_ref()
            .filter(|_| !self.checking_permissions);
        let status_placeholder = if self.checking_permissions {
            "检测中…"
        } else {
            "等待检测"
        };
        let rows = [
            (
                "完全磁盘访问权限",
                permissions.map(|permissions| permissions.disk.label()),
                permissions.is_some_and(|p| p.disk == DiskAccess::Authorized),
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles",
            ),
            (
                "系统通知权限",
                permissions.map(|permissions| permissions.notifications.label()),
                #[cfg(target_os = "macos")]
                permissions.is_some_and(|p| {
                    p.notifications == crate::notifications::NotificationAccess::Authorized
                }),
                #[cfg(not(target_os = "macos"))]
                false,
                "x-apple.systempreferences:com.apple.preference.notifications",
            ),
            (
                "App 管理",
                Some("允许更新或安装 /Applications/ 中的应用（请在系统设置中确认开启）"),
                false,
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AppBundles",
            ),
        ];
        v_flex()
            .debug_selector(|| "settings-system-permissions".into())
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(Label::new("macOS 系统权限").text_sm().font_semibold())
                    .child(
                        Button::new("refresh-system-permissions")
                            .debug_selector(|| "refresh-system-permissions".into())
                            .ghost()
                            .small()
                            .icon(Icon::new(AppIcon::RefreshCw))
                            .label(if self.checking_permissions {
                                "正在检测…"
                            } else {
                                "重新检测"
                            })
                            .disabled(self.checking_permissions)
                            .on_click(
                                cx.listener(|view, _, _, cx| view.refresh_system_permissions(cx)),
                            ),
                    ),
            )
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(index, (label, detail, granted, url))| {
                        h_flex()
                            .id(("settings-system-permission-row", index))
                            .justify_between()
                            .gap_2()
                            .child(
                                v_flex().min_w_0().child(Label::new(label).text_sm()).child(
                                    Label::new(detail.unwrap_or(status_placeholder))
                                        .text_xs()
                                        .text_color(palette.text_secondary),
                                ),
                            )
                            .child(
                                Button::new(url)
                                    .debug_selector(move || url.into())
                                    .when_else(
                                        granted,
                                        |button| button.ghost().xsmall(),
                                        |button| button.outline().small(),
                                    )
                                    .label("前往设置")
                                    .accessibility_label(format!("前往系统设置管理{label}"))
                                    .disabled(!cfg!(target_os = "macos"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        Self::open_macos_location(url.into(), cx)
                                    })),
                            )
                    }),
            )
    }

    pub(super) fn open_macos_location(location: PathBuf, cx: &mut Context<Self>) {
        let opened = cx.background_spawn(async move {
            let status = std::process::Command::new("/usr/bin/open")
                .arg(location)
                .status()?;
            if status.success() {
                Ok(())
            } else {
                Err(std::io::Error::other(status.to_string()))
            }
        });
        cx.spawn(async move |view, cx| {
            if let Err(error) = opened.await {
                let _ = view.update(cx, |view, cx| {
                    view.toast(ToastKind::Warning, format!("无法打开：{error}"), cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn refresh_system_permissions(&mut self, cx: &mut Context<Self>) {
        if self.checking_permissions {
            return;
        }
        self.checking_permissions = true;
        let disk = cx.background_spawn(async { DiskAccess::detect() });
        let notifications = self.notifications.permission_status();
        cx.spawn(async move |view, cx| {
            let permissions = SystemPermissions {
                disk: disk.await,
                notifications: notifications.await,
            };
            let _ = view.update(cx, |view, cx| {
                view.system_permissions = Some(permissions);
                view.checking_permissions = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn follow_up_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let slider = super::motion::SegmentSlider::new("follow-up", true, window, cx);
        let segments = [
            (FollowUpMode::Steer, "插话", "follow-up-mode-steer"),
            (FollowUpMode::Queue, "排队", "follow-up-mode-queue"),
        ]
        .map(|(mode, label, selector)| {
            let selected = self.follow_up_mode == mode;
            let button = Button::new(label)
                .label(label)
                .accessibility_label(format!("运行中发消息默认{label}"))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.follow_up_mode = mode;
                    #[cfg(target_os = "macos")]
                    // NSString 是用户偏好设置支持的属性列表值。
                    unsafe {
                        super::NSUserDefaults::standardUserDefaults().setObject_forKey(
                            Some(&super::NSString::from_str(serialize_follow_up_mode(mode))),
                            &super::NSString::from_str(super::FOLLOW_UP_MODE_KEY),
                        );
                    }
                    cx.notify();
                }));
            segment_button(button, selector, selected, &slider, palette, window, cx)
                .debug_selector(move || selector.into())
        });
        h_flex()
            .items_center()
            .flex_wrap()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(160.))
                    .gap(px(3.))
                    .child(Label::new("运行中发消息").text_sm().font_semibold())
                    .child(
                        Label::new("插话会即时发送，排队会等待本轮结束。执行器不支持实时插话时，会中断后续聊。")
                            .text_xs()
                            .text_color(palette.text_secondary),
                    ),
            )
            .child(segmented_control(palette, &slider, segments).flex_shrink_0())
    }

    pub(super) fn set_motion_mode(
        &mut self,
        mode: tether_plugins::PluginMotionMode,
        cx: &mut Context<Self>,
    ) {
        super::motion::apply_preference(mode == tether_plugins::PluginMotionMode::Crisp, cx);
        self.clear_closing_toast_if_reduced(cx);
        super::palette::save_pref(super::MOTION_MODE_KEY, mode.as_str(), cx);
        cx.notify();
    }

    fn reading_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        use tether_plugins::ReadingWidth::{Standard, Wide};

        let palette = Palette::current(cx);
        let slider = super::motion::SegmentSlider::new("reading-width", true, window, cx);
        let segments = [
            (Standard, "标准", "reading-standard"),
            (Wide, "宽屏", "reading-wide"),
        ]
        .map(|(mode, label, id)| {
            segment_button(
                Button::new(id)
                    .label(label)
                    .accessibility_label(format!("阅读宽度：{label}"))
                    .on_click(cx.listener(move |_, _, _, cx| palette::set_reading_width(mode, cx))),
                id,
                palette.reading_width == mode,
                &slider,
                palette,
                window,
                cx,
            )
            .debug_selector(move || id.into())
        });
        h_flex()
            .flex_wrap()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new("阅读宽度").text_sm().font_semibold())
                    .child(
                        Label::new("标准（弹性居中） · 宽屏（铺满主岛，最宽 1180px）")
                            .text_xs()
                            .text_color(palette.text_secondary),
                    ),
            )
            .child(segmented_control(palette, &slider, segments).flex_shrink_0())
    }

    fn motion_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let slider = super::motion::SegmentSlider::new("motion-mode", true, window, cx);
        let segments = [(true, "简洁"), (false, "灵动")].map(|(reduced, label)| {
            let mode = tether_plugins::PluginMotionMode::from_reduced(reduced);
            let id = mode.as_str();
            let selected = cx.reduce_motion() == reduced;
            segment_button(
                Button::new(id)
                    .label(label)
                    .accessibility_label(format!("动画效果：{label}"))
                    .on_click(cx.listener(move |view, _, _, cx| view.set_motion_mode(mode, cx))),
                SharedString::from(format!("motion-mode-{id}")),
                selected,
                &slider,
                palette,
                window,
                cx,
            )
            .debug_selector(move || format!("motion-mode-{id}"))
        });
        h_flex()
            .flex_wrap()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(160.))
                    .gap(px(3.))
                    .child(Label::new("动画效果").text_sm().font_semibold())
                    .child(
                        Label::new("简洁（0ms 无动画） · 灵动（物理弹簧动效）")
                            .text_xs()
                            .text_color(palette.text_secondary),
                    ),
            )
            .child(segmented_control(palette, &slider, segments).flex_shrink_0())
    }

    fn save_title_generation(&mut self, config: TitleGenerationConfig, cx: &mut Context<Self>) {
        let Some(runtime) = &self.runtime else { return };
        match runtime.set_title_generation_config(config) {
            Ok(config) => {
                self.state.title_generation = config;
                cx.notify();
            }
            Err(error) => self.toast(ToastKind::Warning, format!("保存标题设置失败：{error}"), cx),
        }
    }

    fn title_generation_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let config = &self.state.title_generation;
        let toggle = Switch::new("title-auto")
            .small()
            .checked(config.enabled)
            .disabled(self.runtime.is_none())
            .accessibility_label("自动生成会话标题")
            .on_change(cx.listener(|view, enabled: &bool, _, cx| {
                view.save_title_generation(
                    TitleGenerationConfig {
                        enabled: *enabled,
                        ..view.state.title_generation.clone()
                    },
                    cx,
                );
            }));
        let selection = DraftOptions {
            runner_id: config.runner_id.clone(),
            model: config.model.clone(),
            thinking_level: config.thinking_level.clone(),
            service_tier: config.service_tier.clone(),
        };
        let follows_session = selection == DraftOptions::default();
        let picker = ModelPicker {
            key: "title-model-picker".into(),
            selection,
            state: self.title_picker.clone(),
            console: &self.state,
            allow_runner_switch: true,
            allow_default: true,
            disabled: self.runtime.is_none(),
            full_width: false,
            placeholder: if config.runner_id.is_some() {
                "执行器默认模型"
            } else {
                "跟随当前会话模型"
            },
            composer: None,
            right_panel_triggers: None,
            popover_triggers: None,
        }
        .render(
            |view, selection, cx| {
                view.save_title_generation(
                    TitleGenerationConfig {
                        enabled: view.state.title_generation.enabled,
                        runner_id: selection.runner_id,
                        model: selection.model,
                        thinking_level: selection.thinking_level,
                        service_tier: selection.service_tier,
                    },
                    cx,
                );
            },
            window,
            cx,
        );
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(160.))
                            .gap(px(3.))
                            .child(Label::new("自动生成会话标题").text_sm().font_semibold())
                            .child(
                                Label::new(
                                    "新会话发送首条消息时自动生成标题，不覆盖手动重命名的标题。",
                                )
                                .text_xs()
                                .text_color(palette.text_secondary),
                            ),
                    )
                    .child(div().debug_selector(|| "title-auto".into()).child(toggle)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Label::new("标题生成模型")
                            .text_sm()
                            .font_semibold()
                            .flex_1()
                            .min_w(px(96.)),
                    )
                    .when(!follows_session, |row| {
                        row.child(
                            Button::new("title-model-reset")
                                .ghost()
                                .small()
                                .debug_selector(|| "title-model-reset".into())
                                .label("跟随当前会话")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.save_title_generation(
                                        TitleGenerationConfig {
                                            enabled: view.state.title_generation.enabled,
                                            ..Default::default()
                                        },
                                        cx,
                                    );
                                })),
                        )
                    })
                    .child(picker),
            )
    }

    fn attachment_settings(&self, cx: &Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let mut token = None;
        let status = match &self.attachment_status {
            AttachmentStatus::Idle => None,
            AttachmentStatus::Busy => Some("正在核对附件…".to_owned()),
            AttachmentStatus::Scanned(scan) => {
                if scan.count > 0 {
                    token = Some(scan.token.clone());
                }
                Some(format!(
                    "可清理 {} 个文件，预计释放 {}。{}",
                    scan.count,
                    attachment_size(scan.bytes),
                    scan.note
                ))
            }
            AttachmentStatus::Done(message) => Some(message.clone()),
        };
        let buttons = h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                Button::new("scan-attachments")
                    .small()
                    .label("扫描可清理附件")
                    .debug_selector(|| "scan-attachments".into())
                    .disabled(
                        self.runtime.is_none()
                            || matches!(self.attachment_status, AttachmentStatus::Busy),
                    )
                    .on_click(cx.listener(|view, _, _, cx| view.manage_attachments(None, cx))),
            )
            .when_some(token, |row, token| {
                row.child(
                    Button::new("cleanup-attachments")
                        .small()
                        .label("移入废纸篓清理")
                        .debug_selector(|| "cleanup-attachments".into())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.manage_attachments(Some(token.clone()), cx)
                        })),
                )
            });
        let hint =
            "仅清理未被引用的历史附件，不影响群聊历史图片。移入废纸篓后可恢复，清空后释放空间。";
        v_flex()
            .gap_2()
            .child(Label::new("附件存储").text_sm().font_semibold())
            .child(
                Label::new(hint)
                    .text_xs()
                    .text_color(palette.text_secondary),
            )
            .when_some(status, |card, message| {
                card.child(Label::new(message).text_sm())
            })
            .child(buttons)
    }

    fn manage_attachments(&mut self, token: Option<String>, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        if matches!(self.attachment_status, AttachmentStatus::Busy) {
            return;
        }
        self.attachment_status = AttachmentStatus::Busy;
        cx.notify();
        let work = cx.background_spawn(async move {
            if let Some(token) = token {
                runtime.cleanup_orphan_attachments(&token).map(|result| {
                    AttachmentStatus::Done(format!(
                        "已移入废纸篓 {} 个文件（{}），跳过 {} 个",
                        result.count,
                        attachment_size(result.bytes),
                        result.skipped
                    ))
                })
            } else {
                runtime
                    .scan_orphan_attachments()
                    .map(AttachmentStatus::Scanned)
            }
        });
        cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.attachment_status = result
                    .unwrap_or_else(|err| AttachmentStatus::Done(format!("附件操作失败：{err}")));
                cx.notify();
            });
        })
        .detach();
    }

    fn notification_settings(&self, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let toggle = Switch::new("system-notifications")
            .small()
            .checked(self.notifications.enabled())
            .accessibility_label("系统提醒")
            .on_change(cx.listener(|view, enabled: &bool, _, cx| {
                view.notifications.set_enabled(*enabled);
                cx.notify();
            }));
        h_flex()
            .items_center()
            .flex_wrap()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(160.))
                    .gap(px(3.))
                    .child(Label::new("系统提醒").text_sm().font_semibold())
                    .child(
                        Label::new("在等待回答或确认、执行结束或网页回复完成时提醒。")
                            .text_xs()
                            .text_color(palette.text_secondary),
                    ),
            )
            .child(
                h_flex().gap_2().flex_shrink_0().child(toggle).child(
                    Button::new("test-system-notification")
                        .ghost()
                        .small()
                        .label("测试提醒")
                        .on_click(cx.listener(|view, _, _, cx| {
                            let test = view.notifications.test();
                            cx.spawn(async move |view, cx| {
                                if let Err(error) = test.await {
                                    let _ = view.update(cx, |view, cx| {
                                        view.toast(ToastKind::Warning, error.message(), cx);
                                    });
                                }
                            })
                            .detach();
                        })),
                ),
            )
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_permission_mode(raw: &str) -> PermissionMode {
    match raw {
        "read_only" => PermissionMode::ReadOnly,
        "auto_execute" => PermissionMode::AutoExecute,
        "full_access" => PermissionMode::FullAccess,
        _ => PermissionMode::CliDefault,
    }
}

pub(super) fn serialize_permission_mode(mode: PermissionMode) -> &'static str {
    mode.as_str()
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_follow_up_mode(raw: &str) -> FollowUpMode {
    match raw {
        "queue" => FollowUpMode::Queue,
        _ => FollowUpMode::default(),
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn serialize_follow_up_mode(mode: FollowUpMode) -> &'static str {
    match mode {
        FollowUpMode::Steer => "steer",
        FollowUpMode::Queue => "queue",
    }
}

fn segmented_control(
    palette: Palette,
    slider: &super::motion::SegmentSlider,
    buttons: impl IntoIterator<Item = Stateful<Div>>,
) -> Div {
    palette
        .segmented_track(slider.track(h_flex(), palette))
        .gap(px(2.))
        .children(buttons)
}

fn segment_button(
    button: Button,
    id: impl Into<ElementId>,
    selected: bool,
    slider: &super::motion::SegmentSlider,
    palette: Palette,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let static_selection = selected && !slider.paints_selection();
    let button = quiet_button(
        button
            .small()
            .h_6()
            .rounded(RADIUS_CONTROL)
            .toggled(selected)
            .border_1()
            .border_color(if static_selection {
                palette.segment_border()
            } else {
                transparent_black()
            }),
        id,
        if selected {
            (
                if static_selection {
                    palette.surface_bg
                } else {
                    transparent_black()
                },
                palette.text_primary,
            )
        } else {
            (transparent_black(), palette.text_secondary)
        },
        window,
        cx,
    );
    slider.segment(button, selected)
}

pub(super) fn permission_label(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::CliDefault => "跟随 CLI 原生",
        PermissionMode::ReadOnly => "只读",
        PermissionMode::AutoExecute => "自动执行",
        PermissionMode::FullAccess => "完全访问",
    }
}

fn display_path(path: &Path) -> String {
    env::home_dir()
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(
            || path.display().to_string(),
            |relative| Path::new("~").join(relative).display().to_string(),
        )
}

fn attachment_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    }
}

impl TetherWindow {
    pub(super) fn update_changed(&self, cx: &mut Context<Self>) {
        if let Some(events) = &self.update_events {
            let _ = events.send(self.updater.snapshot());
        }
        cx.notify();
    }

    pub(super) fn start_update(&mut self, download: bool, cx: &mut Context<Self>) -> bool {
        let Some(job) = self.updater.begin(download) else {
            if self.updater.busy() || download {
                return false;
            }
            // 未配置更新源时检查已同步完成，RPC 直接返回带 invalid_source 的快照。
            self.update_changed(cx);
            return true;
        };
        let id = job.id.clone();
        self.update_changed(cx);
        let (tx, mut progress) = tokio::sync::mpsc::unbounded_channel();
        let task = cx.background_spawn(async move { job.run(tx) });
        cx.spawn(async move |view, cx| {
            while let Some(received) = progress.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.updater.active(&id) {
                        view.updater.received = received;
                        view.update_changed(cx);
                    }
                });
            }
            let result = task.await;
            let _ = view.update(cx, |view, cx| {
                if view.updater.active(&id) {
                    view.updater.finish(&id, result);
                    view.update_changed(cx);
                }
            });
        })
        .detach();
        true
    }

    pub(super) fn set_auto_check(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), crate::updater::Error> {
        let source = self.updater.custom_url().map(str::to_owned);
        self.updater.configure(enabled, source.as_deref())?;
        self.update_changed(cx);
        Ok(())
    }

    fn save_update_source(&mut self, reset: bool, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.update_source.read(cx).value();
        match self.updater.configure(
            self.updater.auto_check(),
            (!reset).then_some(value.as_str()),
        ) {
            Ok(()) => {
                let source = self.updater.custom_url().unwrap_or_default().to_owned();
                self.update_source
                    .update(cx, |input, cx| input.set_value(source, window, cx));
                self.update_source_open = false;
                self.update_changed(cx);
            }
            Err(e) => self.toast(ToastKind::Warning, e.message(), cx),
        }
    }

    fn update_settings(&self, cx: &mut Context<Self>) -> Div {
        use crate::updater::Phase;
        let p = Palette::current(cx);
        let u = &self.updater;
        let phase = u.phase;
        let mut section = v_flex()
            .gap_2()
            .debug_selector(|| "settings-updates".into())
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex()
                            .gap_1()
                            .min_w_0()
                            .child(Label::new("应用更新").text_sm().font_semibold())
                            .child(
                                Label::new(format!(
                                    "当前版本 {}（{}） · {}",
                                    u.local.name,
                                    u.local.code,
                                    u.summary()
                                ))
                                .text_xs()
                                .text_color(p.text_secondary),
                            ),
                    )
                    .child(
                        Button::new("check-updates")
                            .outline()
                            .small()
                            .label("检查更新")
                            .disabled(u.busy())
                            .on_click(cx.listener(|view, _, _, cx| {
                                if view.updater.source().is_none() {
                                    view.update_source_open = true;
                                }
                                view.start_update(false, cx);
                            })),
                    ),
            );
        if let Some(m) = &u.available {
            let mut card = v_flex()
                .gap_2()
                .rounded(RADIUS_CONTROL)
                .p_3()
                .bg(p.selection())
                .child(
                    Label::new(format!(
                        "{}（{}） · {}",
                        m.version_name,
                        m.version_code,
                        attachment_size(m.file_size)
                    ))
                    .text_sm()
                    .font_semibold(),
                )
                .children(m.published_at.as_ref().map(|at| {
                    Label::new(format!("发布于 {at}"))
                        .text_xs()
                        .text_color(p.text_secondary)
                }))
                .when(!m.notes.is_empty(), |card| {
                    card.child(
                        div()
                            .id("update-notes")
                            .max_h(px(132.))
                            .overflow_y_scroll()
                            .text_sm()
                            .child(m.notes.clone()),
                    )
                });
            match phase {
                Phase::Available => {
                    card = card.child(
                        h_flex().child(
                            Button::new("download-update")
                                .primary()
                                .small()
                                .label("下载更新")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.start_update(true, cx);
                                })),
                        ),
                    )
                }
                Phase::Downloading => {
                    let fraction = u.received as f32 / m.file_size as f32;
                    card = card.child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(5.))
                                    .rounded_full()
                                    .bg(p.hairline)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(fraction))
                                            .rounded_full()
                                            .bg(p.accent),
                                    ),
                            )
                            .child(Label::new(format!("{:.0}%", fraction * 100.)).text_xs())
                            .child(
                                Button::new("cancel-update")
                                    .small()
                                    .ghost()
                                    .label("取消")
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.updater.cancel();
                                        view.update_changed(cx);
                                    })),
                            ),
                    );
                }
                Phase::Ready => {
                    let mut actions = h_flex().flex_wrap().gap_2();
                    #[cfg(target_os = "macos")]
                    if u.can_install() {
                        actions = actions.child(
                            Button::new("install-update")
                                .small()
                                .primary()
                                .label("重启并安装更新")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.request_install(window, cx)
                                })),
                        );
                    }
                    card = card.child(
                        actions.child(
                            Button::new("reveal-update")
                                .small()
                                .outline()
                                .label("在 Finder 中显示")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    if let Some(archive) = view.updater.archive() {
                                        cx.reveal_path(&archive);
                                    }
                                })),
                        ),
                    );
                }
                _ => {}
            }
            section = section.child(card);
        }
        section
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(Label::new("启动时自动检查更新").text_sm())
                    .child(
                        Switch::new("auto-check-updates")
                            .small()
                            .checked(u.auto_check())
                            .accessibility_label("启动时自动检查更新")
                            .on_change(cx.listener(|view, enabled: &bool, _, cx| {
                                if let Err(e) = view.set_auto_check(*enabled, cx) {
                                    view.toast(ToastKind::Warning, e.message(), cx);
                                }
                            })),
                    ),
            )
            .child(
                h_flex().child(
                    Button::new("update-source-toggle")
                        .ghost()
                        .small()
                        .debug_selector(|| "update-source-toggle".into())
                        .label(if self.update_source_open {
                            "收起自定义更新源"
                        } else if u.custom_url().is_some() {
                            "自定义更新源 · 使用中"
                        } else {
                            "自定义更新源"
                        })
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.update_source_open = !view.update_source_open;
                            cx.notify();
                        })),
                ),
            )
            .when(self.update_source_open, |s| {
                s.child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(Input::new(&self.update_source).small()),
                        )
                        .child(
                            Button::new("save-update-source")
                                .small()
                                .outline()
                                .label("保存")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.save_update_source(false, window, cx)
                                })),
                        )
                        .child(
                            Button::new("reset-update-source")
                                .small()
                                .ghost()
                                .label(if crate::updater::DEFAULT_SOURCE.is_some() {
                                    "恢复默认"
                                } else {
                                    "清除"
                                })
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.save_update_source(true, window, cx)
                                })),
                        ),
                )
            })
    }
}
