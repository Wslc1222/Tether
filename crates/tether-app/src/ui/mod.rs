#[cfg(target_os = "macos")]
mod brain_web;
mod bridge;
mod new_session;
mod plugin;
mod session;
mod settings;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    env, io, iter,
    sync::{mpsc, Arc},
    thread,
};

use gpui_kit::{
    base::{
        async_util::{unbounded, Receiver},
        h_flex, v_flex, Placement, StyledExt,
    },
    component::{
        button::{Button, ButtonVariants},
        input::{InputEvent, InputState, TextareaState},
        label::Label,
        tooltip::Tooltip,
        ActiveTheme, Icon, Selectable, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{RuntimeError, RuntimeEvent, SqliteStore, TetherRuntime};
use tether_plugins::PluginHost;

use crate::{icons::AppIcon, plugin_worker::PluginWorker, state::ConsoleState};

use self::{bridge::BridgeState, new_session::SessionForm, plugin::PluginsState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Command,
    BrainWeb,
    Bridge,
    Plugins,
    Settings,
}

impl View {
    fn initial(value: Option<&str>, open_brain_web: bool) -> Self {
        match value {
            Some("command") => Self::Command,
            Some("brain_web" | "brain-web" | "web") => Self::BrainWeb,
            Some("bridge") => Self::Bridge,
            Some("plugins") => Self::Plugins,
            Some("settings") => Self::Settings,
            _ if open_brain_web => Self::BrainWeb,
            _ => Self::Command,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Command => "指挥台",
            Self::BrainWeb => "大脑网页",
            Self::Bridge => "大脑桥接",
            Self::Plugins => "插件",
            Self::Settings => "设置",
        }
    }
}

pub(crate) struct TetherWindow {
    runtime: Option<Arc<TetherRuntime>>,
    _runtime_events: Option<Task<()>>,
    startup_error: Option<SharedString>,
    state: ConsoleState,
    bridge: BridgeState,
    view: View,
    session_form: Option<SessionForm>,
    workspace_path: Entity<InputState>,
    drafts: HashMap<String, Entity<TextareaState>>,
    expanded_events: HashSet<String>,
    timeline_scroll: ScrollHandle,
    plugin_panel_open: bool,
    web_sessions_collapsed: bool,
    #[cfg(target_os = "macos")]
    brain_web: brain_web::BrainWebState,
    plugins: PluginsState,
    feedback: Option<SharedString>,
}

impl TetherWindow {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = Self::loading(
            window,
            cx,
            View::initial(
                env::var("TETHER_INITIAL_VIEW").ok().as_deref(),
                env::var("TETHER_OPEN_BRAIN_WEB").as_deref() == Ok("1"),
            ),
            plugin::initial_panel_open(env::var("TETHER_OPEN_PLUGINS").ok().as_deref()),
        );

        let load = cx.background_spawn(async {
            let store = match env::var_os("TETHER_DB_PATH").filter(|path| !path.is_empty()) {
                Some(path) => SqliteStore::open(path),
                None => SqliteStore::open_default(),
            }?;
            let runtime = Arc::new(TetherRuntime::new(store)?);
            runtime.register_default_runners();
            let subscription = runtime.subscribe();
            let state = ConsoleState::load(&runtime)?;
            let bridge = BridgeState::open(runtime.clone());
            let plugins = PluginWorker::start(runtime.clone(), PluginHost::discover);
            Ok::<_, RuntimeError>((runtime, subscription, state, bridge, plugins))
        });
        cx.spawn_in(window, async move |view, cx| {
            let loaded = load.await;
            let _ = view.update_in(cx, |view, window, cx| {
                match loaded {
                    Ok((runtime, subscription, state, bridge, plugins)) => {
                        view.state = state;
                        view.attach_plugins(plugins, window, cx);
                        view.subscribe_runtime(runtime, subscription, window, cx);
                        if view.runtime.is_some() {
                            view.attach_bridge(bridge, window, cx);
                        }
                        if let Some(id) = view.state.active().map(|row| row.session.id.clone()) {
                            view.draft(&id, window, cx);
                            view.timeline_scroll.scroll_to_bottom();
                        }
                        view.detect_runners(cx);
                    }
                    Err(error) => {
                        view.startup_error = Some(format!("打开本地数据失败：{error}").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        view
    }

    fn loading(
        window: &mut Window,
        cx: &mut Context<Self>,
        view: View,
        plugin_panel_open: bool,
    ) -> Self {
        let workspace_path = cx.new(|cx| InputState::new(window, cx).placeholder("输入目录路径"));
        cx.subscribe_in(
            &workspace_path,
            window,
            |view, _, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } if view.view == View::Settings => {
                    view.add_typed_workspace(window, cx);
                }
                _ => {}
            },
        )
        .detach();

        Self {
            runtime: None,
            _runtime_events: None,
            startup_error: None,
            state: ConsoleState::default(),
            bridge: BridgeState::default(),
            view,
            session_form: None,
            workspace_path,
            drafts: HashMap::new(),
            expanded_events: HashSet::new(),
            timeline_scroll: ScrollHandle::new(),
            plugin_panel_open,
            web_sessions_collapsed: false,
            #[cfg(target_os = "macos")]
            brain_web: brain_web::BrainWebState::new(),
            plugins: PluginsState::default(),
            feedback: None,
        }
    }

    fn subscribe_runtime(
        &mut self,
        runtime: Arc<TetherRuntime>,
        subscription: mpsc::Receiver<RuntimeEvent>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let plugins = self
            .plugins
            .worker
            .as_ref()
            .map(PluginWorker::relay_runtime_events);
        let receive = match bridge_runtime_events(subscription, move |event| {
            if let Some(relay) = &plugins {
                relay(event);
            }
        }) {
            Ok(receive) => receive,
            Err(error) => {
                self.startup_error = Some(format!("订阅运行时事件失败：{error}").into());
                return;
            }
        };
        self.runtime = Some(runtime);
        self._runtime_events = Some(cx.spawn_in(window, async move |view, cx| {
            while let Ok(first) = receive.recv().await {
                let events = iter::once(first).chain(iter::from_fn(|| receive.try_recv().ok()));
                if view
                    .update_in(cx, |view, _, cx| view.sync_events(events, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn sync_events(&mut self, events: impl Iterator<Item = RuntimeEvent>, cx: &mut Context<Self>) {
        let runtime = self.runtime.as_ref().expect("已订阅运行时");
        let conversation_visible = self.conversation_visible();
        let follow =
            self.timeline_scroll.max_offset().y + self.timeline_scroll.offset().y <= px(24.);
        let mut timeline_changed = false;
        let mut workspaces_changed = false;
        for event in events {
            workspaces_changed |= matches!(&event, RuntimeEvent::WorkspaceChanged);
            match self.state.apply_event(runtime, event, conversation_visible) {
                Ok(changed) => timeline_changed |= changed,
                Err(error) => self.feedback = Some(format!("更新工作区失败：{error}").into()),
            }
        }
        if workspaces_changed {
            self.drafts
                .retain(|id, _| self.state.sessions.iter().any(|row| row.session.id == *id));
            if self.session_form.as_ref().is_some_and(|form| {
                !self
                    .state
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.id == form.workspace_id)
            }) {
                self.session_form = None;
            }
        }
        if timeline_changed && follow {
            self.timeline_scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    fn detect_runners(&mut self, cx: &mut Context<Self>) {
        if let Some(runtime) = self.runtime.clone().filter(|_| !self.state.detecting) {
            self.state.detecting = true;
            cx.background_spawn(async move {
                runtime.detect_runners();
            })
            .detach();
            cx.notify();
        }
    }

    fn conversation_visible(&self) -> bool {
        self.view == View::Command && self.session_form.is_none()
    }

    fn session_list_visible(&self) -> bool {
        self.view != View::BrainWeb || !self.web_sessions_collapsed
    }

    #[cfg(target_os = "macos")]
    fn toggle_web_sessions(&mut self, cx: &mut Context<Self>) {
        self.web_sessions_collapsed = !self.web_sessions_collapsed;
        cx.notify();
    }

    fn show_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.session_form = None;
        if view == View::Command {
            if let Some(row) = self.state.active_mut() {
                row.session.unread = false;
            }
        }
        self.feedback = None;
        cx.notify();
    }

    fn rail(&self, plugin_rail: Option<Stateful<Div>>, cx: &Context<Self>) -> Div {
        let entries = [
            (View::Command, AppIcon::LayoutDashboard),
            (View::BrainWeb, AppIcon::Globe),
            (View::Bridge, AppIcon::Cable),
            (View::Plugins, AppIcon::Puzzle),
            (View::Settings, AppIcon::Settings),
        ];
        let theme = cx.theme();
        let compact_tooltips = !self.session_list_visible();
        v_flex()
            .w(px(56.))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .py_3()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .children(entries.map(|(view, icon)| {
                let title = view.title();
                let button = Button::new(title)
                    .ghost()
                    .size(px(36.))
                    .icon(Icon::new(icon))
                    .selected(self.view == view)
                    .accessibility_label(title)
                    .when(!compact_tooltips, |button| {
                        button.tooltip(title).tooltip_placement(Placement::Right)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if view == View::Bridge {
                            this.show_bridge(window, cx);
                        } else {
                            this.show_view(view, cx);
                        }
                    }));
                div()
                    .id(title)
                    .when(compact_tooltips, |this| {
                        // WKWebView 位于 GPUI 上方，提示需要完整留在图标条内。
                        this.tooltip(move |window, cx| {
                            let origin = point(px(3.), window.mouse_position().y + px(12.));
                            let tooltip = Tooltip::new(title)
                                .m_0()
                                .w(px(50.))
                                .px_0p5()
                                .text_size(px(11.))
                                .build(window, cx);
                            cx.new(|_| RailTooltip { origin, tooltip }).into()
                        })
                    })
                    .child(button)
            }))
            .children(plugin_rail)
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let session = self.state.active().filter(|_| self.conversation_visible());
        let title = if let Some(row) = session {
            row.session.title.clone()
        } else if self.session_form.is_some() {
            "新建会话".into()
        } else {
            self.view.title().into()
        };
        let plugin_open = self.plugin_panel_open;
        let (plugin_label, plugin_icon) = if plugin_open {
            ("收起插件", AppIcon::PanelRightClose)
        } else {
            ("展开插件", AppIcon::PanelRightOpen)
        };
        let actions = h_flex()
            .gap_2()
            .flex_wrap()
            .children((self.view == View::Plugins).then(|| self.plugin_toolbar(cx)))
            .when(session.is_some(), |this| {
                this.child(
                    Button::new("terminal")
                        .outline()
                        .small()
                        .icon(Icon::new(AppIcon::Terminal))
                        .label("终端打开")
                        .on_click(cx.listener(|view, _, _, cx| view.open_terminal(cx))),
                )
            })
            .child(
                Button::new("toggle-plugin")
                    .outline()
                    .small()
                    .icon(Icon::new(plugin_icon))
                    .label(plugin_label)
                    .toggled(plugin_open)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.plugin_panel_open = !view.plugin_panel_open;
                        cx.notify();
                    })),
            );
        h_flex()
            .flex_wrap()
            .justify_between()
            .gap_3()
            .px_6()
            .py_4()
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .child(Label::new(title).text_size(px(20.)).font_semibold())
                    .children(session.map(|row| self.session_metadata(&row.session, cx)))
                    .when(self.view == View::Plugins, |this| {
                        this.child(
                            Label::new(
                                "插件在独立进程中运行，通过声明式 UI 展示，热重载无需重新编译。",
                            )
                            .text_sm()
                            .text_color(cx.theme().muted_foreground),
                        )
                    }),
            )
            .child(actions)
    }
}

struct RailTooltip {
    origin: Point<Pixels>,
    tooltip: AnyView,
}

impl Render for RailTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        anchored().position(self.origin).child(self.tooltip.clone())
    }
}

impl Render for TetherWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let showing_web = self.view == View::BrainWeb;
        #[cfg(target_os = "macos")]
        if !showing_web {
            self.brain_web.hide();
        }
        let panel = (self.plugin_panel_open && !showing_web).then(|| self.plugin_panel(window, cx));
        let plugin_rail = self.plugin_rail(window, cx);
        let plugin_status = (!showing_web)
            .then(|| self.plugin_status(window, cx))
            .flatten();
        let body = match self.view {
            View::Command => self.conversation(cx).into_any_element(),
            #[cfg(target_os = "macos")]
            View::BrainWeb => self.brain_web_view(window, cx).into_any_element(),
            #[cfg(not(target_os = "macos"))]
            View::BrainWeb => Label::new("大脑网页仅在 macOS 上可用")
                .px_6()
                .py_4()
                .into_any_element(),
            View::Bridge => self.bridge(cx).into_any_element(),
            View::Plugins => self.plugin_management(cx).into_any_element(),
            View::Settings => {
                let plugin_settings = self.plugin_settings(window, cx);
                self.settings(cx)
                    .children(plugin_settings)
                    .into_any_element()
            }
        };
        let theme = cx.theme();

        v_flex()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(self.rail(plugin_rail, cx))
                    .when(self.session_list_visible(), |this| {
                        this.child(self.session_list(cx))
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .when(!showing_web, |this| this.child(self.header(cx)))
                            .child(body),
                    )
                    .children(panel),
            )
            .when(!showing_web, |this| {
                let running = self.state.running_count();
                let status = if self.startup_error.is_some() {
                    "运行时不可用".into()
                } else if self.runtime.is_none() {
                    "正在读取本地数据…".into()
                } else if running > 0 {
                    format!("{running} 个会话运行中")
                } else {
                    "本地运行时就绪".into()
                };
                this.child(
                    h_flex()
                        .h_7()
                        .flex_shrink_0()
                        .gap_3()
                        .px_4()
                        .bg(theme.sidebar)
                        .border_t_1()
                        .border_color(theme.border)
                        .text_xs()
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .gap_3()
                                .child(Label::new(status).text_color(theme.muted_foreground))
                                .children(self.bridge_indicator(cx)),
                        )
                        .children(
                            self.startup_error
                                .as_ref()
                                .or(self.feedback.as_ref())
                                .map(|text| Label::new(text.clone()).min_w_0().flex_1().truncate()),
                        )
                        .children(plugin_status),
                )
            })
    }
}

pub(crate) fn bridge_runtime_events(
    subscription: mpsc::Receiver<RuntimeEvent>,
    relay: impl Fn(&RuntimeEvent) + Send + 'static,
) -> io::Result<Receiver<RuntimeEvent>> {
    let (send, receive) = unbounded();
    thread::Builder::new()
        .name("tether-ui-events".into())
        .spawn(move || {
            for event in subscription {
                relay(&event);
                if send.send_blocking(event).is_err() {
                    break;
                }
            }
        })?;
    Ok(receive)
}

fn details() -> Stateful<Div> {
    v_flex()
        .id("details")
        .flex_1()
        .min_h_0()
        .px_6()
        .py_4()
        .overflow_y_scroll()
}

fn details_row(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    detail: Option<String>,
    trailing: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .justify_between()
        .flex_wrap()
        .gap_3()
        .py_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            v_flex()
                .flex_1()
                .min_w(px(120.))
                .gap_1()
                .child(Label::new(name).font_semibold())
                .children(detail.map(|text| {
                    Label::new(text)
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                })),
        )
        .child(div().flex_shrink_0().text_sm().child(trailing))
}

fn pill(label: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    pill_with_colors(label, theme.muted, theme.muted_foreground)
}

fn pill_with_colors(label: impl Into<SharedString>, background: Hsla, foreground: Hsla) -> Div {
    div()
        .min_w_0()
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .bg(background)
        .text_xs()
        .child(Label::new(label).truncate().text_color(foreground))
}

fn status_dot(color: Hsla) -> Div {
    div().size(px(7.)).flex_shrink_0().rounded_full().bg(color)
}
