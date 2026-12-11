#[cfg(target_os = "macos")]
use std::{collections::HashMap, env, rc::Rc, time::Duration};

use gpui_kit::{
    base::async_util::{unbounded, Sender},
    *,
};
#[cfg(target_os = "macos")]
use gpui_kit::{
    base::{h_flex, v_flex, Placement},
    component::{button::Button, label::Label, Disableable},
};
#[cfg(all(target_os = "macos", not(test)))]
use objc2_foundation::{NSString, NSUserDefaults};
use tether_brains::BrainDescriptor;

use crate::notifications::{
    format_brain_web_notification, should_notify_brain_web, WebNotificationEvent,
};
#[cfg(target_os = "macos")]
use crate::{
    icons::AppIcon,
    webview::{ensure_gpui_first_responder, WebView},
};

#[cfg(target_os = "macos")]
use super::{
    bridge::connection_appearance, icon_button, motion::quiet_button, palette::Palette, status_dot,
    toast::ToastKind, CHROME_TOP,
};
use super::{TetherWindow, View};

#[cfg(all(target_os = "macos", not(test)))]
const SELECTION_KEY: &str = "SelectedBrainWeb";
#[cfg(target_os = "macos")]
const REFRESH_PROBE_TIMEOUT: Duration = Duration::from_millis(1200);

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{BrainDescriptor, BrainWebState};

    #[test]
    fn startup_preloads_only_one_brain_web_page() {
        let mut state = BrainWebState {
            preview_url: None,
            ..BrainWebState::new()
        };
        let candidate = |state: &BrainWebState| {
            let brains =
                ["manual", "first-auto", "second-auto", "last"].map(|id| BrainDescriptor {
                    id: id.into(),
                    display_name: id.into(),
                    web_url: Some("https://example.invalid".into()),
                    web_presentation: None,
                    web_notification: None,
                    fields: (&[][..]).into(),
                });
            state
                .preload_candidate(brains.into_iter(), |id| id.ends_with("-auto"))
                .map(|brain| brain.id)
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
}

pub(super) struct BrainWebState {
    selected: Option<String>,
    #[cfg(target_os = "macos")]
    preview_url: Option<String>,
    #[cfg(target_os = "macos")]
    pages: HashMap<String, BrainPage>,
    #[cfg(target_os = "macos")]
    refresh: Option<Task<()>>,
    pub(super) notifications: Option<Sender<WebNotificationEvent>>,
}

#[cfg(target_os = "macos")]
struct BrainPage {
    entry_url: String,
    view: Rc<WebView>,
}

impl BrainWebState {
    pub(super) fn new() -> Self {
        Self {
            #[cfg(not(test))]
            selected: NSUserDefaults::standardUserDefaults()
                .stringForKey(&NSString::from_str(SELECTION_KEY))
                .map(|id| id.to_string()),
            #[cfg(test)]
            selected: None,
            #[cfg(target_os = "macos")]
            preview_url: env::var("TETHER_BRAIN_WEB_URL").ok(),
            #[cfg(target_os = "macos")]
            pages: HashMap::new(),
            #[cfg(target_os = "macos")]
            refresh: None,
            notifications: None,
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn hide(&mut self, window: &Window, view: View) {
        self.refresh = None;
        for page in self.pages.values() {
            if view == View::BrainWeb {
                page.view.hide_without_restoring_focus();
            } else {
                page.view.hide();
            }
        }
        if view != View::BrainWeb {
            ensure_gpui_first_responder(window);
        }
    }

    #[cfg(target_os = "macos")]
    fn page(
        &mut self,
        brain: &BrainDescriptor,
        entry_url: String,
        window: &Window,
    ) -> Option<Rc<WebView>> {
        let rule = brain.web_presentation.clone();
        if let Some(page) = self.pages.get_mut(brain.id.as_ref()) {
            if page.entry_url != entry_url
                && page.view.navigate(&entry_url, rule.clone(), &entry_url)
            {
                page.entry_url = entry_url;
            }
            return Some(page.view.clone());
        }

        let view = Rc::new(WebView::new(window, brain, self.notifications.clone())?);
        if !self
            .preview_url
            .take()
            .is_some_and(|url| view.navigate(url.trim(), rule.clone(), &entry_url))
            && !view.navigate(&entry_url, rule.clone(), &entry_url)
        {
            return None;
        }
        self.pages.insert(
            brain.id.to_string(),
            BrainPage {
                entry_url,
                view: view.clone(),
            },
        );
        Some(view)
    }

    #[cfg(target_os = "macos")]
    fn preload_candidate(
        &self,
        mut brains: impl Iterator<Item = BrainDescriptor>,
        auto_connect: impl Fn(&str) -> bool,
    ) -> Option<BrainDescriptor> {
        // 开发预览依然由用户最先打开的网页取得。
        if self.preview_url.is_some() {
            return None;
        }
        match self.selected.as_deref() {
            Some(id) => brains.find(|brain| brain.id == id),
            None => brains.find(|brain| auto_connect(&brain.id)),
        }
    }
}

impl TetherWindow {
    pub(super) fn subscribe_web_notifications(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (send, receive) = unbounded::<WebNotificationEvent>();
        self.brain_web.notifications = Some(send);
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(event) = receive.recv().await {
                if view
                    .update_in(cx, |view, window, cx| {
                        view.record_brain_web_notification(&event.brain_id, window, cx);
                        if should_notify_brain_web(
                            view.notifications.enabled(),
                            window.is_window_active(),
                            view.view == View::BrainWeb,
                            view.selected_web_brain()
                                .as_ref()
                                .map(|brain| brain.id.as_ref()),
                            &event.brain_id,
                        ) {
                            if let Some(name) = view.bridge.display_name(&event.brain_id) {
                                view.notifications.send(format_brain_web_notification(
                                    &event.brain_id,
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

    fn active_web_brain_id(&self, window: &Window) -> Option<String> {
        if window.is_window_active() && self.view == View::BrainWeb {
            self.selected_web_brain().map(|brain| brain.id.to_string())
        } else {
            None
        }
    }

    fn record_brain_web_notification(
        &mut self,
        brain_id: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_web_brain_id(window).as_deref() != Some(brain_id)
            && self.unread_brain_webs.insert(brain_id.into())
        {
            cx.notify();
        }
    }

    pub(super) fn clear_active_brain_web_unread(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.active_web_brain_id(window) {
            if self.unread_brain_webs.remove(&id) {
                cx.notify();
            }
        }
    }

    fn selected_web_brain(&self) -> Option<BrainDescriptor> {
        let mut brains = self.bridge.web_brains().map(|(brain, _)| brain);
        let first = brains.next()?;
        if self.brain_web.selected.as_deref() == Some(first.id.as_ref()) {
            Some(first)
        } else {
            brains
                .find(|brain| self.brain_web.selected.as_deref() == Some(brain.id.as_ref()))
                .or(Some(first))
        }
    }

    pub(super) fn select_brain_web(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.bridge.web_brains().any(|(brain, _)| brain.id == id) {
            return;
        }
        #[cfg(target_os = "macos")]
        if self.selected_web_brain().is_none_or(|brain| brain.id != id) {
            self.brain_web.hide(window, self.view.clone());
        }
        self.brain_web.selected = Some(id.into());
        #[cfg(all(target_os = "macos", not(test)))]
        // SAFETY: NSString 是 NSUserDefaults 支持的属性列表值。
        unsafe {
            NSUserDefaults::standardUserDefaults().setObject_forKey(
                Some(&NSString::from_str(id)),
                &NSString::from_str(SELECTION_KEY),
            );
        }
        self.show_view(View::BrainWeb, window, cx);
    }
}

#[cfg(target_os = "macos")]
impl TetherWindow {
    pub(super) fn preload_brain_web(&mut self, window: &Window) {
        let Some(manager) = self.bridge.manager() else {
            return;
        };
        let brains = self.bridge.web_brains().map(|(brain, _)| brain);
        if let Some(brain) = self
            .brain_web
            .preload_candidate(brains, |id| manager.auto_connect(id))
        {
            if let Some(url) = manager.web_url(&brain.id) {
                // page 只创建和导航，布局网页分栏时才调用 show。
                self.brain_web.page(&brain, url, window);
            }
        }
    }

    fn refresh_brain_web(&mut self, cx: &mut Context<Self>) {
        if self.view != View::BrainWeb || self.brain_web.refresh.is_some() {
            return;
        }
        let Some(brain) = self.selected_web_brain() else {
            return;
        };
        let Some(probe) = self
            .brain_web
            .pages
            .get(brain.id.as_ref())
            .and_then(|page| page.view.probe_responsive(REFRESH_PROBE_TIMEOUT))
        else {
            return;
        };
        self.brain_web.refresh = Some(cx.spawn(async move |view, cx| {
            let response = probe.await;
            let _ = view.update(cx, |view, cx| {
                view.brain_web.refresh = None;
                cx.notify();
                match response {
                    Ok(true) => {
                        if let Some(page) = view.brain_web.pages.get(brain.id.as_ref()) {
                            page.view.reload();
                        }
                    }
                    Ok(false) => {
                        let Some(BrainPage {
                            entry_url,
                            view: old,
                        }) = view.brain_web.pages.remove(brain.id.as_ref())
                        else {
                            return;
                        };
                        if let Some(replacement) = old.rebuild(&entry_url) {
                            view.brain_web.pages.insert(
                                brain.id.to_string(),
                                BrainPage {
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

    pub(super) fn brain_web_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let manager = self.bridge.manager();
        let brains: Vec<_> = self.bridge.web_brains().collect();
        let selected = self.selected_web_brain();
        let page = selected.as_ref().and_then(|brain| {
            let url = manager?.web_url(brain.id.as_ref())?;
            self.brain_web.page(brain, url, window)
        });
        let presentation = selected
            .as_ref()
            .and_then(|brain| brain.web_presentation.as_ref())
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
        let navigation = [
            (
                "web-back",
                AppIcon::ArrowLeft,
                "后退",
                WebView::go_back as fn(&WebView),
            ),
            (
                "web-forward",
                AppIcon::ArrowRight,
                "前进",
                WebView::go_forward,
            ),
        ]
        .map(|(id, icon, label, action)| {
            let page = page.clone();
            web_button(id, icon, label)
                .disabled(page.is_none())
                .on_click(move |_, _, _| {
                    if let Some(page) = &page {
                        action(page);
                    }
                })
        });

        let (sessions_icon, sessions_label) = if self.web_sessions_collapsed {
            (AppIcon::PanelLeftOpen, "展开会话栏")
        } else {
            (AppIcon::PanelLeftClose, "收起会话栏")
        };
        let choices = brains
            .into_iter()
            .map(|(brain, state)| {
                let id = brain.id.to_string();
                let choice_id = SharedString::from(format!("web-choice/{id}"));
                let active = selected.as_ref().is_some_and(|selected| selected.id == id);
                let (status, color) = connection_appearance(state, cx);
                let button = Button::new(SharedString::from(id.clone()))
                    .h(px(26.))
                    .px(px(10.))
                    .text_size(px(12.5))
                    .flex_shrink_0()
                    .label(brain.display_name.to_string())
                    .child(status_dot(color))
                    .accessibility_label(format!("{}，{status}", brain.display_name))
                    .tooltip(status)
                    .tooltip_placement(Placement::Left)
                    .toggled(active)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        if !active {
                            view.select_brain_web(&id, window, cx);
                        }
                    }));
                quiet_button(
                    button,
                    choice_id,
                    if active {
                        (palette.soft_bg, palette.text_primary)
                    } else {
                        (transparent_black(), palette.text_secondary)
                    },
                    window,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let toolbar = h_flex()
            .debug_selector(|| "brain-web-toolbar".into())
            .h(px(CHROME_TOP))
            .min_w_0()
            .flex_shrink_0()
            .gap(px(12.))
            .px_2()
            .pl(px(if self.web_sessions_collapsed { 24. } else { 8. }))
            .border_b_1()
            .border_color(palette.hairline)
            .text_color(palette.text_secondary)
            .child(
                web_button("toggle-web-sessions", sessions_icon, sessions_label)
                    .toggled(self.web_sessions_collapsed)
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_web_sessions(cx))),
            )
            .child(
                h_flex()
                    .id("web-brains")
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .overflow_x_scroll()
                    .children(choices),
            )
            // 原生网页位于 GPUI 之上，工具条保留可点击的瞬态反馈。
            .children(self.toast_element(true, window, cx))
            .child(
                h_flex()
                    .gap_1()
                    .flex_shrink_0()
                    .children(presentation)
                    .children(navigation)
                    .child(
                        web_button("web-reload", AppIcon::RefreshCw, "刷新")
                            .disabled(page.is_none() || self.brain_web.refresh.is_some())
                            .on_click(cx.listener(|view, _, _, cx| view.refresh_brain_web(cx))),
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
                    .child(
                        web_button("web-bridge", AppIcon::Cable, "在设置中管理大脑桥接").on_click(
                            cx.listener(|view, _, window, cx| {
                                view.show_view(View::Settings, window, cx)
                            }),
                        ),
                    ),
            );

        let content = if self.plugin_webview_occluded() {
            self.brain_web.hide(window, View::BrainWeb);
            div().flex_1().min_h_0().into_any_element()
        } else if let Some(page) = page {
            canvas(|_, _, _| (), move |bounds, (), _, _| page.show(bounds))
                .flex_1()
                .min_h_0()
                .w_full()
                .into_any_element()
        } else {
            self.brain_web.hide(window, self.view.clone());
            let message =
                if let Some(error) = self.startup_error.as_ref().or(self.bridge.error.as_ref()) {
                    error.clone()
                } else if manager.is_none() {
                    "正在加载大脑入口…".into()
                } else if selected.is_none() {
                    "暂无可用的大脑网页".into()
                } else {
                    "无法打开大脑网页".into()
                };
            Label::new(message)
                .px_3()
                .py_3()
                .text_sm()
                .text_color(palette.text_secondary)
                .into_any_element()
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(palette.canvas_bg)
            .child(toolbar)
            .child(content)
    }
}

#[cfg(target_os = "macos")]
fn web_button(id: &'static str, icon: AppIcon, label: &'static str) -> Button {
    icon_button(id, icon, label)
        .size(px(25.))
        .tooltip_placement(Placement::Left)
}
