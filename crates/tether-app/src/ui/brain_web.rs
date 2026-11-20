use std::{collections::HashMap, env, rc::Rc};

use gpui_kit::{
    base::{h_flex, v_flex, Placement},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        ActiveTheme, Disableable, Icon, Sizable,
    },
    *,
};
use objc2_foundation::{NSString, NSUserDefaults};
use tether_brains::BrainDescriptor;

use crate::{icons::AppIcon, webview::WebView};

use super::{bridge::connection_appearance, status_dot, TetherWindow};

const SELECTION_KEY: &str = "SelectedBrainWeb";

pub(super) struct BrainWebState {
    selected: Option<String>,
    preview_url: Option<String>,
    pages: HashMap<&'static str, BrainPage>,
}

struct BrainPage {
    entry_url: String,
    view: Rc<WebView>,
}

impl BrainWebState {
    pub(super) fn new() -> Self {
        Self {
            selected: NSUserDefaults::standardUserDefaults()
                .stringForKey(&NSString::from_str(SELECTION_KEY))
                .map(|id| id.to_string()),
            preview_url: env::var("TETHER_BRAIN_WEB_URL").ok(),
            pages: HashMap::new(),
        }
    }

    pub(super) fn hide(&self) {
        for page in self.pages.values() {
            page.view.hide();
        }
    }

    fn page(
        &mut self,
        brain: &BrainDescriptor,
        entry_url: String,
        window: &Window,
    ) -> Option<Rc<WebView>> {
        let rule = brain.web_presentation;
        if let Some(page) = self.pages.get_mut(brain.id) {
            if page.entry_url != entry_url && page.view.navigate(&entry_url, rule) {
                page.entry_url = entry_url;
            }
            return Some(page.view.clone());
        }

        let view = Rc::new(WebView::new(window)?);
        if !self
            .preview_url
            .take()
            .is_some_and(|url| view.navigate(url.trim(), rule))
            && !view.navigate(&entry_url, rule)
        {
            return None;
        }
        self.pages.insert(
            brain.id,
            BrainPage {
                entry_url,
                view: view.clone(),
            },
        );
        Some(view)
    }
}

impl TetherWindow {
    pub(super) fn brain_web_view(&mut self, window: &Window, cx: &Context<Self>) -> Div {
        let manager = self.bridge.manager();
        let brains: Vec<_> = self.bridge.web_brains().collect();
        let selected = brains
            .iter()
            .map(|&(brain, _)| brain)
            .find(|brain| self.brain_web.selected.as_deref() == Some(brain.id))
            .or_else(|| brains.first().map(|&(brain, _)| brain));
        let page = selected.and_then(|brain| {
            let url = manager?.web_url(brain.id)?;
            self.brain_web.page(brain, url, window)
        });
        let presentation = selected.and_then(|brain| brain.web_presentation).map(|_| {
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
            ("web-reload", AppIcon::RefreshCw, "刷新", WebView::reload),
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
        let toolbar = h_flex()
            .h(px(42.))
            .min_w_0()
            .flex_shrink_0()
            .gap_2()
            .px_2()
            .border_b_1()
            .border_color(cx.theme().sidebar_border)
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
                    .children(brains.into_iter().map(|(brain, state)| {
                        let id = brain.id;
                        let active = selected.is_some_and(|selected| selected.id == id);
                        let (status, color) = connection_appearance(state, cx);
                        Button::new(id)
                            .ghost()
                            .small()
                            .flex_shrink_0()
                            .label(brain.display_name)
                            .child(status_dot(color))
                            .tooltip(status)
                            .tooltip_placement(Placement::Right)
                            .toggled(active)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if !active {
                                    view.brain_web.hide();
                                    view.brain_web.selected = Some(id.into());
                                    // SAFETY: NSString 是 NSUserDefaults 支持的属性列表值。
                                    unsafe {
                                        NSUserDefaults::standardUserDefaults().setObject_forKey(
                                            Some(&NSString::from_str(id)),
                                            &NSString::from_str(SELECTION_KEY),
                                        );
                                    }
                                    cx.notify();
                                }
                            }))
                    })),
            )
            .children(self.feedback.as_ref().map(|text| {
                Label::new(text.clone())
                    .min_w_0()
                    .max_w(px(180.))
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
            }))
            .child(
                h_flex()
                    .gap_1()
                    .flex_shrink_0()
                    .children(presentation)
                    .children(navigation)
                    .child(
                        web_button("web-open-browser", AppIcon::ExternalLink, "在浏览器中打开")
                            .disabled(browser_page.is_none())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                let Some(url) =
                                    browser_page.as_ref().and_then(|page| page.browser_url())
                                else {
                                    view.feedback = Some("当前网页没有可在浏览器打开的地址".into());
                                    cx.notify();
                                    return;
                                };
                                let open =
                                    cx.background_spawn(
                                        async move { WebView::open_in_browser(&url) },
                                    );
                                cx.spawn(async move |view, cx| {
                                    if let Err(error) = open.await {
                                        let _ = view.update(cx, |view, cx| {
                                            view.feedback =
                                                Some(format!("打开浏览器失败（{error}）").into());
                                            cx.notify();
                                        });
                                    }
                                })
                                .detach();
                            })),
                    )
                    .child(
                        web_button("web-bridge", AppIcon::Cable, "大脑桥接")
                            .on_click(cx.listener(|view, _, window, cx| view.show_bridge(window, cx))),
                    ),
            );

        let content = if let Some(page) = page {
            canvas(|_, _, _| (), move |bounds, (), _, _| page.show(bounds))
                .flex_1()
                .min_h_0()
                .w_full()
                .into_any_element()
        } else {
            self.brain_web.hide();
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
                .text_color(cx.theme().muted_foreground)
                .into_any_element()
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().sidebar)
            .child(toolbar)
            .child(content)
    }
}

fn web_button(id: &'static str, icon: AppIcon, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .flex_shrink_0()
        .icon(Icon::new(icon))
        .tooltip(label)
        .tooltip_placement(Placement::Left)
        .accessibility_label(label)
}
