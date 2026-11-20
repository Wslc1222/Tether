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

use super::{RightPanel, TetherWindow};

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
    pub(super) fn brain_web_toggle(&self, cx: &Context<Self>) -> Button {
        let open = self.right_panel == Some(RightPanel::BrainWeb);
        Button::new("toggle-brain-web")
            .outline()
            .small()
            .icon(Icon::new(AppIcon::Globe))
            .label(if open { "收起网页" } else { "大脑网页" })
            .toggled(open)
            .on_click(cx.listener(|view, _, _, cx| {
                view.toggle_right_panel(RightPanel::BrainWeb, cx);
            }))
    }

    pub(super) fn brain_web_panel(&mut self, window: &Window, cx: &Context<Self>) -> Div {
        let manager = self.bridge.manager();
        let brains: Vec<_> = manager
            .into_iter()
            .flat_map(|manager| manager.descriptors())
            .filter(|brain| brain.web_url.is_some())
            .collect();
        let selected = brains
            .iter()
            .copied()
            .find(|brain| self.brain_web.selected.as_deref() == Some(brain.id))
            .or_else(|| brains.first().copied());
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
                (AppIcon::PanelLeftOpen, "显示原侧栏")
            } else {
                (AppIcon::PanelLeftClose, "开启精简模式")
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

        let toolbar = h_flex()
            .flex_wrap()
            .justify_between()
            .flex_shrink_0()
            .gap_1()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().sidebar_border)
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .max_w_full()
                    .children(brains.into_iter().map(|brain| {
                        let id = brain.id;
                        let active = selected.is_some_and(|selected| selected.id == id);
                        Button::new(id)
                            .ghost()
                            .small()
                            .label(brain.display_name)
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
            .child(
                h_flex()
                    .gap_1()
                    .ml_auto()
                    .flex_shrink_0()
                    .children(navigation)
                    .children(presentation)
                    .child(
                        web_button(
                            "web-open-browser",
                            AppIcon::ExternalLink,
                            "在默认浏览器中打开",
                        )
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
                                cx.background_spawn(async move { WebView::open_in_browser(&url) });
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
                        web_button("web-close", AppIcon::X, "收起网页").on_click(cx.listener(
                            |view, _, _, cx| {
                                view.toggle_right_panel(RightPanel::BrainWeb, cx);
                            },
                        )),
                    ),
            );

        // 给左侧的图标条、会话列表和主会话区预留至少 560 个逻辑像素。
        let width = px(440.).min((window.viewport_size().width - px(560.)).max(px(0.)));
        let content = if let Some(page) = page {
            canvas(|_, _, _| (), move |bounds, (), _, _| page.show(bounds))
                .flex_1()
                .min_h_0()
                .w_full()
                .into_any_element()
        } else {
            let message = if self.startup_error.is_some() || self.bridge.error.is_some() {
                "大脑网页不可用"
            } else if manager.is_none() {
                "正在加载大脑入口…"
            } else if selected.is_none() {
                "暂无可用的大脑网页"
            } else {
                "无法打开大脑网页"
            };
            Label::new(message)
                .px_3()
                .py_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .into_any_element()
        };

        v_flex()
            .w(width)
            .flex_shrink_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().sidebar)
            .border_l_1()
            .border_color(cx.theme().sidebar_border)
            .child(toolbar)
            .child(content)
    }
}

fn web_button(id: &'static str, icon: AppIcon, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(Icon::new(icon))
        .tooltip(label)
        .tooltip_placement(Placement::Left)
        .accessibility_label(label)
}
