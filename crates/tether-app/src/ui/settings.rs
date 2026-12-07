use std::{
    env,
    path::{Path, PathBuf},
};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{FollowUpMode, PermissionMode};

use crate::{
    icons::AppIcon,
    permissions::{DiskAccess, SystemPermissions},
};

use super::{
    motion::quiet_button, palette::Palette, settings_card, status_dot, toast::ToastKind,
    TetherWindow, CHROME_TOP, READING_WIDTH,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SettingsSection {
    #[default]
    General,
    Runners,
    Brains,
    Plugins,
}

impl SettingsSection {
    const ALL: [Self; 4] = [Self::General, Self::Runners, Self::Brains, Self::Plugins];

    fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Runners => "runners",
            Self::Brains => "brains",
            Self::Plugins => "plugins",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::General => "通用与对话",
            Self::Runners => "执行器与权限",
            Self::Brains => "大脑桥接",
            Self::Plugins => "插件设置",
        }
    }
}

impl TetherWindow {
    pub(super) fn settings_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        v_flex()
            .w(px(super::SIDEBAR_WIDTH))
            .debug_selector(|| "settings-sidebar".into())
            .bg(palette.sidebar_bg)
            .border_r_1()
            .border_color(palette.hairline)
            .pt(px(CHROME_TOP + 28.))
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
                            .accessibility_label(section.title())
                            .child(
                                Label::new(section.title())
                                    .w_full()
                                    .text_left()
                                    .text_size(px(12.5))
                                    .font_medium(),
                            )
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.settings_scroll.scroll_to_top_of_item(index);
                                view.settings_section = section;
                                cx.notify();
                            }));
                        quiet_button(
                            button,
                            ("settings-nav", index),
                            if selected {
                                (palette.selection(), palette.accent)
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
        let top = px(CHROME_TOP + 28.);
        let viewport_height = window.viewport_size().height - top;
        let divider = || div().w_full().h(px(1.)).bg(palette.hairline);
        let general = settings_card(palette)
            .child(
                Label::new(SettingsSection::General.title())
                    .text_size(px(18.))
                    .font_semibold(),
            )
            .child(self.follow_up_settings(window, cx))
            .child(divider())
            .child(self.notification_settings(window, cx));
        let runners = settings_card(palette)
            .child(
                Label::new(SettingsSection::Runners.title())
                    .text_size(px(18.))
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
                        .text_size(px(18.))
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
                        let section = SettingsSection::ALL[view.settings_scroll.top_item()];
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
                            .when(section == SettingsSection::Plugins, |section| {
                                section.min_h(viewport_height)
                            })
                            .child(
                                card.id(SharedString::from(format!("settings-section-{id}")))
                                    .debug_selector(move || format!("settings-card-{id}")),
                            )
                    }),
            );
        h_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .pt(top)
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

    fn permission_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let segments = [
            (PermissionMode::CliDefault, "跟随 CLI 原生"),
            (PermissionMode::ReadOnly, "只读"),
            (PermissionMode::AutoExecute, "自动执行"),
            (PermissionMode::FullAccess, "完全访问"),
        ]
        .map(|(mode, label)| {
            let selected = mode == self.permission_mode;
            let id = serialize_permission_mode(mode);
            quiet_button(
                Button::new(id)
                    .small()
                    .h(px(22.))
                    .rounded(px(11.))
                    .label(label)
                    .toggled(selected)
                    .accessibility_label(label)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(runtime) = &view.runtime {
                            runtime.set_permission_mode(mode);
                        }
                        view.apply_permission_mode(mode);
                        cx.notify();
                    })),
                SharedString::from(format!("permission-mode-{id}")),
                if selected {
                    (palette.selection(), palette.accent)
                } else {
                    (transparent_black(), palette.text_primary)
                },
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
                    .child(segmented_control(palette, segments)),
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
                    .children(runner.binary_path.as_ref().map(|path| {
                        Label::new(display_path(path))
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_secondary)
                    }))
                    .when(runner.available, |el| {
                        el.child(
                            Label::new(format!("{} 个模型", runner.detected_models.len()))
                                .text_xs()
                                .text_color(palette.text_secondary),
                        )
                    })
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
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles",
            ),
            (
                "系统通知权限",
                permissions.map(|permissions| permissions.notifications.label()),
                "x-apple.systempreferences:com.apple.preference.notifications",
            ),
            (
                "App 管理",
                Some("允许更新或安装 /Applications/ 中的应用（请在系统设置中确认开启）"),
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
                    .map(|(index, (label, detail, url))| {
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
                                    .ghost()
                                    .small()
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
        let segments = [
            (FollowUpMode::Steer, "插话", "follow-up-mode-steer"),
            (FollowUpMode::Queue, "排队", "follow-up-mode-queue"),
        ]
        .map(|(mode, label, selector)| {
            let selected = self.follow_up_mode == mode;
            let button = Button::new(label)
                .small()
                .h(px(22.))
                .rounded(px(11.))
                .label(label)
                .toggled(selected)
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
            quiet_button(
                button,
                selector,
                if selected {
                    (palette.selection(), palette.accent)
                } else {
                    (transparent_black(), palette.text_primary)
                },
                window,
                cx,
            )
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
            .child(segmented_control(palette, segments).flex_shrink_0())
    }

    fn notification_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let segments = [(true, "开启"), (false, "关闭")].map(|(enabled, label)| {
            let selected = enabled == self.notifications.enabled();
            let button = Button::new(label)
                .small()
                .h(px(22.))
                .rounded(px(11.))
                .label(label)
                .toggled(selected)
                .accessibility_label(format!("{label}系统提醒"))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.notifications.set_enabled(enabled);
                    cx.notify();
                }));
            quiet_button(
                button,
                ("notification-mode", enabled as usize),
                if selected {
                    (palette.selection(), palette.accent)
                } else {
                    (transparent_black(), palette.text_primary)
                },
                window,
                cx,
            )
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
                    .child(Label::new("系统提醒").text_sm().font_semibold())
                    .child(
                        Label::new("在等待回答或确认、执行结束或网页回复完成时提醒。")
                            .text_xs()
                            .text_color(palette.text_secondary),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_shrink_0()
                    .child(segmented_control(palette, segments))
                    .child(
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

fn segmented_control(palette: Palette, buttons: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    h_flex()
        .gap_0p5()
        .p(px(1.))
        .rounded_full()
        .border_1()
        .border_color(palette.control_border)
        .bg(palette.canvas_bg)
        .children(buttons)
}

fn display_path(path: &Path) -> String {
    env::home_dir()
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(
            || path.display().to_string(),
            |relative| Path::new("~").join(relative).display().to_string(),
        )
}
