#[cfg(target_os = "macos")]
use std::{collections::HashMap, env, rc::Rc, time::Duration};

use gpui_kit::{
    base::async_util::{unbounded, Sender},
    *,
};
#[cfg(target_os = "macos")]
use gpui_kit::{
    base::{h_flex, v_flex, Placement},
    component::{
        button::Button,
        label::Label,
        menu::{DropdownMenu, PopupMenuItem},
        Disableable, Icon,
    },
};
#[cfg(all(target_os = "macos", not(test)))]
use objc2_foundation::{NSString, NSUserDefaults};
#[cfg(target_os = "macos")]
use tether_bots::BotConnectionState;
use tether_bots::BotDescriptor;

use crate::notifications::{
    format_bot_web_notification, should_notify_bot_web, WebNotificationEvent,
};
#[cfg(target_os = "macos")]
use crate::{
    icons::AppIcon,
    webview::{ensure_gpui_first_responder, WebView},
};

#[cfg(target_os = "macos")]
use super::{
    bridge::connection_appearance, icon_button, motion::quiet_button, palette::Palette,
    toast::ToastKind, CHROME_TOP,
};
use super::{TetherWindow, View};

#[cfg(all(target_os = "macos", not(test)))]
const SELECTION_KEY: &str = "SelectedBotWeb";
#[cfg(target_os = "macos")]
const REFRESH_PROBE_TIMEOUT: Duration = Duration::from_millis(1200);

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{BotDescriptor, BotWebState};

    #[test]
    fn startup_preloads_only_one_bot_web_page() {
        let mut state = BotWebState {
            preview_url: None,
            ..BotWebState::new()
        };
        let candidate = |state: &BotWebState| {
            let bots = ["manual", "first-auto", "second-auto", "last"].map(|id| BotDescriptor {
                id: id.into(),
                display_name: id.into(),
                web_url: Some("https://example.invalid".into()),
                web_presentation: None,
                web_notification: None,
                fields: (&[][..]).into(),
            });
            state
                .preload_candidate(bots.into_iter(), |id| id.ends_with("-auto"))
                .map(|bot| bot.id)
        };
        assert_eq!(candidate(&state).as_deref(), Some("first-auto"));
        state.selected = Some("last".into());
        assert_eq!(candidate(&state).as_deref(), Some("last"));
        state.selected = Some("removed".into());
        assert_eq!(candidate(&state), None);
        state.selected = Some("second-auto".into());
        state.preview_url = Some("https://example.com".into());
        assert_eq!(candidate(&state), None);
        state.selected = None;
        assert_eq!(candidate(&state), None);
    }

    #[test]
    fn bot_web_tooltips_distinguish_mcp_bridge_from_web_login() {
        use super::{bot_web_bridge_tooltip, BotConnectionState};

        assert!(bot_web_bridge_tooltip(BotConnectionState::Disconnected).contains("MCP 桥接"));
        assert!(bot_web_bridge_tooltip(BotConnectionState::Disconnected).contains("网页可独立使用"));
        assert!(bot_web_bridge_tooltip(BotConnectionState::LocalReady).contains("本地就绪"));
        assert!(bot_web_bridge_tooltip(BotConnectionState::Connected).contains("已连接"));
        assert!(bot_web_bridge_tooltip(BotConnectionState::Error).contains("异常"));
    }
}

pub(super) struct BotWebState {
    selected: Option<String>,
    order: Vec<String>,
    #[cfg(target_os = "macos")]
    preview_url: Option<String>,
    #[cfg(target_os = "macos")]
    pages: HashMap<String, BotPage>,
    #[cfg(target_os = "macos")]
    registry: Option<tokio::sync::watch::Receiver<()>>,
    #[cfg(target_os = "macos")]
    refresh: Option<Task<()>>,
    #[cfg(target_os = "macos")]
    navigations: Option<Sender<()>>,
    pub(super) notifications: Option<Sender<WebNotificationEvent>>,
}

#[cfg(target_os = "macos")]
struct BotPage {
    entry_url: String,
    view: Rc<WebView>,
}

impl BotWebState {
    pub(super) fn new() -> Self {
        Self {
            order: Vec::new(),
            #[cfg(not(test))]
            selected: {
                let defaults = NSUserDefaults::standardUserDefaults();
                defaults
                    .stringForKey(&NSString::from_str(SELECTION_KEY))
                    .or_else(|| defaults.stringForKey(&NSString::from_str("SelectedBrainWeb")))
                    .map(|id| id.to_string())
            },
            #[cfg(test)]
            selected: None,
            #[cfg(target_os = "macos")]
            preview_url: env::var("TETHER_BOT_WEB_URL")
                .or_else(|_| env::var("TETHER_BRAIN_WEB_URL"))
                .ok(),
            #[cfg(target_os = "macos")]
            pages: HashMap::new(),
            #[cfg(target_os = "macos")]
            registry: None,
            #[cfg(target_os = "macos")]
            refresh: None,
            #[cfg(target_os = "macos")]
            navigations: None,
            notifications: None,
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn hide(&mut self, window: &Window, view: View) {
        self.refresh = None;
        for page in self.pages.values() {
            if view == View::BotWeb {
                page.view.hide_without_restoring_focus();
            } else {
                page.view.hide();
            }
        }
        if view != View::BotWeb {
            ensure_gpui_first_responder(window);
        }
    }

    #[cfg(target_os = "macos")]
    fn page(
        &mut self,
        bot: &BotDescriptor,
        entry_url: String,
        window: &Window,
    ) -> Option<Rc<WebView>> {
        let rule = bot.web_presentation.clone();
        if let Some(page) = self.pages.get_mut(bot.id.as_ref()) {
            if page.entry_url != entry_url
                && page.view.navigate(&entry_url, rule.clone(), &entry_url)
            {
                page.entry_url = entry_url;
            }
            return Some(page.view.clone());
        }

        let view = Rc::new(WebView::new(
            window,
            bot,
            self.notifications.clone(),
            self.navigations.clone(),
        )?);
        if !self
            .preview_url
            .take()
            .is_some_and(|url| view.navigate(url.trim(), rule.clone(), &entry_url))
            && !view.navigate(&entry_url, rule.clone(), &entry_url)
        {
            return None;
        }
        self.pages.insert(
            bot.id.to_string(),
            BotPage {
                entry_url,
                view: view.clone(),
            },
        );
        Some(view)
    }

    #[cfg(target_os = "macos")]
    fn preload_candidate(
        &self,
        mut bots: impl Iterator<Item = BotDescriptor>,
        auto_connect: impl Fn(&str) -> bool,
    ) -> Option<BotDescriptor> {
        // 开发预览依然由用户最先打开的网页取得。
        if self.preview_url.is_some() {
            return None;
        }
        match self.selected.as_deref() {
            Some(id) => bots.find(|bot| bot.id == id),
            None => bots.find(|bot| auto_connect(&bot.id)),
        }
    }
}

impl TetherWindow {
    pub(super) fn subscribe_web_notifications(&mut self, window: &Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        {
            let (nav_send, nav_receive) = unbounded::<()>();
            self.bot_web.navigations = Some(nav_send);
            cx.spawn_in(window, async move |view, cx| {
                while nav_receive.recv().await.is_ok() {
                    if view.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let (send, receive) = unbounded::<WebNotificationEvent>();
        self.bot_web.notifications = Some(send);
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(event) = receive.recv().await {
                if view
                    .update_in(cx, |view, window, cx| {
                        view.record_bot_web_notification(&event.bot_id, window, cx);
                        if should_notify_bot_web(
                            view.notifications.enabled(),
                            window.is_window_active(),
                            view.view == View::BotWeb,
                            view.selected_web_bot().as_ref().map(|bot| bot.id.as_ref()),
                            &event.bot_id,
                        ) {
                            if let Some(name) = view.bridge.display_name(&event.bot_id) {
                                view.notifications.send(format_bot_web_notification(
                                    &event.bot_id,
                                    name,
                                    event.title.as_deref(),
                                    event.body.as_deref(),
                                ));
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn active_web_bot_id(&self, window: &Window) -> Option<String> {
        if window.is_window_active() && self.view == View::BotWeb {
            self.selected_web_bot().map(|bot| bot.id.to_string())
        } else {
            None
        }
    }

    fn record_bot_web_notification(
        &mut self,
        bot_id: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_web_bot_id(window).as_deref() != Some(bot_id)
            && self.unread_bot_webs.insert(bot_id.into())
        {
            cx.notify();
        }
    }

    pub(super) fn clear_active_bot_web_unread(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_web_bot_id(window) {
            if self.unread_bot_webs.remove(&id) {
                cx.notify();
            }
        }
    }

    pub(super) fn selected_web_bot(&self) -> Option<BotDescriptor> {
        let mut bots = self.bridge.web_bots().map(|(bot, _)| bot);
        let first = bots.next()?;
        if self.bot_web.selected.as_deref() == Some(first.id.as_ref()) {
            Some(first)
        } else {
            bots.find(|bot| self.bot_web.selected.as_deref() == Some(bot.id.as_ref()))
                .or(Some(first))
        }
    }

    pub(super) fn select_bot_web(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.bridge.web_bots().any(|(bot, _)| bot.id == id) {
            return;
        }
        #[cfg(target_os = "macos")]
        if self.selected_web_bot().is_none_or(|bot| bot.id != id) {
            self.bot_web.hide(window, self.view.clone());
        }
        self.bot_web.selected = Some(id.into());
        #[cfg(all(target_os = "macos", not(test)))]
        // SAFETY: NSString 是 NSUserDefaults 支持的属性列表值。
        unsafe {
            NSUserDefaults::standardUserDefaults().setObject_forKey(
                Some(&NSString::from_str(id)),
                &NSString::from_str(SELECTION_KEY),
            );
        }
        self.show_view(View::BotWeb, window, cx);
    }
}

#[cfg(target_os = "macos")]
impl TetherWindow {
    pub(super) fn prune_removed_bot_pages(&mut self) {
        let Some(manager) = self.bridge.manager() else {
            return;
        };
        if let Some(registry) = &mut self.bot_web.registry {
            if !registry.has_changed().unwrap_or(false) {
                return;
            }
            registry.borrow_and_update();
        } else {
            self.bot_web.registry = Some(manager.subscribe_adapters());
        }
        self.bot_web.pages.retain(|id, page| {
            if manager.descriptor(id).is_some() {
                return true;
            }
            page.view.close();
            false
        });
    }

    pub(super) fn preload_bot_web(&mut self, window: &Window) {
        let Some(manager) = self.bridge.manager() else {
            return;
        };
        let bots = self.bridge.web_bots().map(|(bot, _)| bot);
        if let Some(bot) = self
            .bot_web
            .preload_candidate(bots, |id| manager.auto_connect(id))
        {
            if let Some(url) = manager.web_url(&bot.id) {
                // page 只创建和导航，布局网页分栏时才调用 show。
                self.bot_web.page(&bot, url, window);
            }
        }
    }

    fn refresh_bot_web(&mut self, cx: &mut Context<Self>) {
        if self.view != View::BotWeb || self.bot_web.refresh.is_some() {
            return;
        }
        let Some(bot) = self.selected_web_bot() else {
            return;
        };
        let Some(probe) = self
            .bot_web
            .pages
            .get(bot.id.as_ref())
            .and_then(|page| page.view.probe_responsive(REFRESH_PROBE_TIMEOUT))
        else {
            return;
        };
        self.bot_web.refresh = Some(cx.spawn(async move |view, cx| {
            let response = probe.await;
            let _ = view.update(cx, |view, cx| {
                view.bot_web.refresh = None;
                cx.notify();
                match response {
                    Ok(true) => {
                        if let Some(page) = view.bot_web.pages.get(bot.id.as_ref()) {
                            page.view.reload();
                        }
                    }
                    Ok(false) => {
                        let Some(BotPage {
                            entry_url,
                            view: old,
                        }) = view.bot_web.pages.remove(bot.id.as_ref())
                        else {
                            return;
                        };
                        if let Some(replacement) = old.rebuild(&entry_url) {
                            view.bot_web.pages.insert(
                                bot.id.to_string(),
                                BotPage {
                                    entry_url,
                                    view: Rc::new(replacement),
                                },
                            );
                            view.toast(ToastKind::Success, "网页无响应，已自动重建", cx);
                        } else {
                            view.toast(ToastKind::Warning, "网页无响应，重建失败", cx);
                        }
                    }
                    Err(_) => {}
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn bot_web_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Div) {
        let palette = Palette::current(cx);
        let manager = self.bridge.manager();
        let mut bots: Vec<_> = self.bridge.web_bots().collect();
        self.bot_web
            .order
            .retain(|id| bots.iter().any(|(bot, _)| bot.id == *id));
        for (bot, _) in &bots {
            if !self.bot_web.order.iter().any(|id| bot.id == *id) {
                self.bot_web.order.push(bot.id.to_string());
            }
        }
        bots.sort_by_key(|(bot, _)| self.bot_web.order.iter().position(|id| bot.id == *id));
        let selected = self.selected_web_bot();
        let page = selected.as_ref().and_then(|bot| {
            let url = manager?.web_url(bot.id.as_ref())?;
            self.bot_web.page(bot, url, window)
        });
        let presentation = selected
            .as_ref()
            .and_then(|bot| bot.web_presentation.as_ref())
            .map(|_| {
                let page = page.clone();
                let enabled = page
                    .as_ref()
                    .and_then(|page| page.presentation_enabled())
                    .unwrap_or(true);
                let (icon, label) = if enabled {
                    (AppIcon::PanelLeft, "显示网页原侧栏")
                } else {
                    (AppIcon::PanelLeftDashed, "开启网页精简模式")
                };
                web_button("web-presentation", icon, label)
                    .toggled(enabled)
                    .disabled(page.is_none())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(page) = &page {
                            page.toggle_presentation();
                            cx.notify();
                        }
                    }))
            });
        let browser_page = page.clone();
        let home_page = page.clone();
        let off_entry = page.as_ref().is_some_and(|page| page.is_off_entry_origin());
        let navigation = page.clone();
        let selected_bot_id = selected.as_ref().map(|bot| bot.id.to_string());
        let owner = cx.weak_entity();
        let overlay = owner.clone();
        let more = web_button("web-more", AppIcon::Ellipsis, "更多网页操作")
            .dropdown_menu(move |mut menu, _, cx| {
                Self::clear_overlay_on_menu_release(owner.clone(), "web-more", cx);
                for (icon, label, go) in [
                    (AppIcon::ArrowLeft, "后退", WebView::go_back as fn(&WebView)),
                    (AppIcon::ArrowRight, "前进", WebView::go_forward),
                ] {
                    let page = navigation.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .icon(Icon::new(icon))
                            .disabled(page.is_none())
                            .on_click(move |_, _, _| {
                                if let Some(page) = &page {
                                    go(page);
                                }
                            }),
                    );
                }
                let home = navigation.clone();
                menu = menu.item(
                    PopupMenuItem::new("回到入口")
                        .icon(Icon::new(AppIcon::House))
                        .disabled(home.is_none())
                        .on_click(move |_, _, _| {
                            if let Some(page) = &home {
                                page.return_home();
                            }
                        }),
                );
                let owner = owner.clone();
                let selected_bot_id = selected_bot_id.clone();
                menu.item(
                    PopupMenuItem::new("在设置中管理 Bot 桥接")
                        .icon(Icon::new(AppIcon::Cable))
                        .on_click(move |_, window, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                view.show_view(View::Settings, window, cx);
                                view.select_settings_section(super::SettingsSection::Bots, cx);
                                if let Some(id) = selected_bot_id.as_deref() {
                                    view.select_bridge_bot(id, window, cx);
                                }
                            });
                        }),
                )
            })
            .on_open_change(move |open, _, cx| {
                let _ = overlay.update(cx, |v, cx| v.set_overlay_open("web-more", *open, cx));
            });

        let choices = super::tab_strip::TabStrip {
            items: bots
                .iter()
                .map(|(bot, state)| {
                    let (_, color) = connection_appearance(*state, cx);
                    super::tab_strip::Tab {
                        id: bot.id.as_ref(),
                        label: bot.display_name.as_ref(),
                        tooltip: format!(
                            "{} · {}",
                            bot.display_name,
                            bot_web_bridge_tooltip(*state)
                        ),
                        dot: Some((color, false)),
                        icon: None,
                        badge: self
                            .unread_bot_webs
                            .contains(bot.id.as_ref())
                            .then_some(("", palette.unread_dot)),
                        close: None,
                    }
                })
                .collect(),
            active_id: selected.as_ref().map(|bot| bot.id.as_ref()),
            add_tooltip: None,
            grow: true,
            max_width: 210.,
            reorder_from: Some(0),
        }
        .render("web-bots".into(), window, cx, |view, action, window, cx| {
            use super::tab_strip::TabAction;
            match action {
                TabAction::Select(id) => view.select_bot_web(id, window, cx),
                TabAction::Reorder { from, to } => {
                    super::tab_strip::reorder(&mut view.bot_web.order, from, to, String::as_str);
                    cx.notify();
                }
                _ => {}
            }
        });
        let return_home = off_entry.then(|| {
            let button = Button::new("web-return-home")
                .h(px(26.))
                .px(px(8.))
                .text_size(px(12.))
                .flex_shrink_0()
                .icon(Icon::new(AppIcon::House))
                .label("回到入口")
                .tooltip("返回当前 Bot 的默认网页入口")
                .tooltip_placement(Placement::Left)
                .on_click(move |_, _, _| {
                    if let Some(page) = &home_page {
                        page.return_home();
                    }
                });
            quiet_button(
                button,
                "web-return-home",
                (palette.soft_bg, palette.text_primary),
                window,
                cx,
            )
        });
        let toolbar = h_flex()
            .debug_selector(|| "bot-web-toolbar".into())
            .h(px(CHROME_TOP))
            .min_w_0()
            .flex_shrink_0()
            .gap_2()
            .text_color(palette.text_secondary)
            // 原生网页位于 GPUI 之上，工具条保留可点击的瞬态反馈。
            .children(self.toast_element(true, window, cx))
            .child(
                h_flex()
                    .gap_1()
                    .flex_shrink_0()
                    .children(return_home)
                    .children(presentation)
                    .child(
                        web_button("web-reload", AppIcon::RefreshCw, "刷新")
                            .disabled(page.is_none() || self.bot_web.refresh.is_some())
                            .on_click(cx.listener(|view, _, _, cx| view.refresh_bot_web(cx))),
                    )
                    .child(
                        web_button("web-open-browser", AppIcon::ExternalLink, "在浏览器中打开")
                            .disabled(browser_page.is_none())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                let Some(url) =
                                    browser_page.as_ref().and_then(|page| page.browser_url())
                                else {
                                    view.toast(ToastKind::Warning, "当前网页没有可打开的地址", cx);
                                    return;
                                };
                                let open =
                                    cx.background_spawn(
                                        async move { WebView::open_in_browser(&url) },
                                    );
                                cx.spawn(async move |view, cx| {
                                    if let Err(error) = open.await {
                                        let _ = view.update(cx, |view, cx| {
                                            view.toast(
                                                ToastKind::Warning,
                                                format!("打开浏览器失败：{error}"),
                                                cx,
                                            );
                                        });
                                    }
                                })
                                .detach();
                            })),
                    )
                    .child(more),
            );

        let content = if self.plugin_webview_occluded() {
            self.bot_web.hide(window, View::BotWeb);
            div().flex_1().min_h_0().into_any_element()
        } else if let Some(page) = page {
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    page.show(bounds.intersect(&window.content_mask().bounds))
                },
            )
            .flex_1()
            .min_h_0()
            .w_full()
            .into_any_element()
        } else {
            self.bot_web.hide(window, self.view.clone());
            let message =
                if let Some(error) = self.startup_error.as_ref().or(self.bridge.error.as_ref()) {
                    error.clone()
                } else if manager.is_none() {
                    "正在加载 Bot 入口…".into()
                } else if selected.is_none() {
                    "暂无可用的 Bot 网页".into()
                } else {
                    "无法打开 Bot 网页".into()
                };
            Label::new(message)
                .px_3()
                .py_3()
                .text_sm()
                .text_color(palette.text_secondary)
                .into_any_element()
        };

        (
            toolbar,
            v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .bg(palette.island_bg)
                .child(
                    super::browser_header(palette)
                        .debug_selector(|| "bot-tabs".into())
                        .child(choices),
                )
                .child(content),
        )
    }
}

#[cfg(target_os = "macos")]
fn web_button(id: &'static str, icon: AppIcon, label: &'static str) -> Button {
    icon_button(id, icon, label)
        .size(px(28.))
        .tooltip_placement(Placement::Left)
}

#[cfg(target_os = "macos")]
fn bot_web_bridge_tooltip(state: BotConnectionState) -> &'static str {
    match state {
        BotConnectionState::Disconnected => "未启用 MCP 桥接（网页可独立使用，可在设置中配置）",
        BotConnectionState::LocalReady => "MCP 桥接本地就绪（等待云端请求）",
        BotConnectionState::Connected => "MCP 桥接已连接",
        BotConnectionState::Error => "MCP 桥接连接异常",
    }
}
