//! Bot 网页的 macOS 原生视图。所有 AppKit / WebKit 操作都在主线程进行。

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    io,
    path::PathBuf,
    process::Command,
    rc::Rc,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use block2::{DynBlock, RcBlock};
use gpui_kit::{base::async_util::Sender, px, Bounds, Pixels, Window};
use objc2::{
    define_class, ffi, msg_send,
    rc::Retained,
    runtime::{AnyClass, Bool, Imp, ProtocolObject, Sel},
    sel, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{NSEvent, NSModalResponseOK, NSOpenPanel, NSView, NSWindow};
use objc2_foundation::{
    NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
    NSString, NSTimer, NSURLRequest, NSURL,
};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKInactiveSchedulingPolicy, WKNavigation, WKNavigationAction,
    WKNavigationDelegate, WKNavigationType, WKOpenPanelParameters, WKScriptMessage,
    WKScriptMessageHandler, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    WKWindowFeatures,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Deserialize;
use tether_bots::{BotDescriptor, BotWebNotification, BotWebPresentation};
use tokio::sync::oneshot;
use url::{Origin, Url};

use crate::notifications::WebNotificationEvent;

const NOTIFICATION_HANDLER: &str = "tetherNotify";
const PROBE_HANDLER: &str = "tetherProbe";
const CLOSE_HANDLER: &str = "tetherClose";
const WEBKIT_ANCHOR_FIX: &str = include_str!("webview/anchor_fix.js");
const NOTIFICATION_DEDUP_WINDOW: Duration = Duration::from_secs(8);
const AUTO_RELOAD_WINDOW: Duration = Duration::from_secs(15);
const AUTO_RELOAD_LIMIT: usize = 2;

#[derive(Default)]
struct AutoReloads(VecDeque<Instant>);

impl AutoReloads {
    fn allow(&mut self, now: Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|at| now.duration_since(*at) >= AUTO_RELOAD_WINDOW)
        {
            self.0.pop_front();
        }
        if self.0.len() >= AUTO_RELOAD_LIMIT {
            return false;
        }
        self.0.push_back(now);
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum NotificationSignal {
    WebNotification,
    TurnCompleted,
}

#[derive(Deserialize)]
struct NotificationMessage {
    kind: NotificationSignal,
    title: Option<String>,
    body: Option<String>,
}

struct WebNotifications {
    bot_id: String,
    rule: Option<BotWebNotification>,
    send: Sender<WebNotificationEvent>,
    page: RefCell<Option<PageNotifications>>,
}

struct PageNotifications {
    origin: Origin,
    last_sent: HashMap<Url, (NotificationSignal, Instant)>,
}

impl PageNotifications {
    fn accept(
        &mut self,
        url: Url,
        signal: NotificationSignal,
        json: &str,
        now: Instant,
    ) -> Option<NotificationMessage> {
        let message: NotificationMessage = serde_json::from_str(json).ok()?;
        if message.kind != signal {
            return None;
        }
        self.last_sent
            .retain(|_, (_, at)| now.duration_since(*at) < NOTIFICATION_DEDUP_WINDOW);
        if self
            .last_sent
            .get(&url)
            .is_some_and(|(kind, _)| *kind != signal)
        {
            return None;
        }
        self.last_sent.insert(url, (signal, now));
        Some(message)
    }
}

fn build_notification_script(
    origin: &Origin,
    signal: NotificationSignal,
    rule: Option<BotWebNotification>,
) -> String {
    let origin = serde_json::json!(origin.ascii_serialization());
    match signal {
        NotificationSignal::WebNotification => {
            let source = include_str!("webview/notification_bridge.js");
            format!("{source}({origin});")
        }
        NotificationSignal::TurnCompleted => {
            let source = include_str!("webview/notification_observer.js");
            let rule = serde_json::json!(rule);
            format!("{source}({origin}, {rule});")
        }
    }
}

fn build_close_bridge_script(origin: &Origin) -> String {
    let origin = serde_json::json!(origin.ascii_serialization());
    format!(
        r#"((expectedOrigin) => {{
    if (location.origin === expectedOrigin || globalThis.__tetherCloseBridge) return;
    const handler = window.webkit?.messageHandlers?.{CLOSE_HANDLER};
    if (!handler) return;
    globalThis.__tetherCloseBridge = true;
    const original = typeof window.close === "function" ? window.close.bind(window) : null;
    window.close = () => {{
        handler.postMessage("close");
        original?.();
    }};
}})({origin});"#
    )
}

fn should_open_new_window_in_browser(
    entry_url: Option<&Url>,
    current_url: Option<&Url>,
    target_url: &Url,
    navigation_type: WKNavigationType,
) -> bool {
    if navigation_type != WKNavigationType::LinkActivated
        || !matches!(target_url.scheme(), "http" | "https")
    {
        return false;
    }
    let target_origin = target_url.origin();
    let same_entry = entry_url.is_some_and(|url| url.origin() == target_origin);
    let same_current = current_url.is_some_and(|url| url.origin() == target_origin);
    !same_entry && !same_current
}

struct PagePresentation {
    expected_url: String,
    rule: BotWebPresentation,
    enabled: bool,
}

impl PagePresentation {
    fn source(&self, diagnostics: bool) -> Retained<NSString> {
        NSString::from_str(&build_presentation_script(
            &self.expected_url,
            &self.rule,
            self.enabled,
            diagnostics,
        ))
    }
}

struct PendingProbe {
    token: String,
    send: oneshot::Sender<bool>,
    timer: Retained<NSTimer>,
}

impl PendingProbe {
    fn finish(self, responsive: Option<bool>) {
        self.timer.invalidate();
        if let Some(responsive) = responsive {
            let _ = self.send.send(responsive);
        }
    }
}

type ExternalOpener = Rc<dyn Fn(&str)>;

struct WebViewDelegateState {
    entry_url: RefCell<Option<Url>>,
    presentation: RefCell<Option<PagePresentation>>,
    notifications: Option<WebNotifications>,
    on_navigation: Option<Sender<()>>,
    open_external: Option<ExternalOpener>,
    diagnostic_path: Option<PathBuf>,
    auto_reloads: RefCell<AutoReloads>,
    probe: RefCell<Option<PendingProbe>>,
    next_probe_id: Cell<u64>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = WebViewDelegateState]
    struct TetherWebViewDelegate;

    unsafe impl NSObjectProtocol for TetherWebViewDelegate {}

    impl TetherWebViewDelegate {
        #[unsafe(method(tetherProbeDidTimeOut:))]
        fn probe_did_time_out(&self, timer: &NSTimer) {
            let probe = self
                .ivars()
                .probe
                .borrow_mut()
                .take_if(|probe| std::ptr::eq(&*probe.timer, timer));
            if let Some(probe) = probe {
                probe.finish(Some(false));
            }
        }
    }

    unsafe impl WKUIDelegate for TetherWebViewDelegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn open_in_current_view(
            &self,
            view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            // WebKit 在主线程调用委托。跨源外链点击交给系统浏览器，避免劫持 Bot 网页。
            let (request, target_url, current_url, navigation_type) = unsafe {
                let request = action.request();
                let target_url = request
                    .URL()
                    .and_then(|url| url.absoluteString())
                    .and_then(|url| Url::parse(&url.to_string()).ok());
                let current_url = view
                    .URL()
                    .and_then(|url| url.absoluteString())
                    .and_then(|url| Url::parse(&url.to_string()).ok());
                (request, target_url, current_url, action.navigationType())
            };
            if let Some(target_url) = target_url.filter(|target| {
                should_open_new_window_in_browser(
                    self.ivars().entry_url.borrow().as_ref(),
                    current_url.as_ref(),
                    target,
                    navigation_type,
                )
            }) {
                if let Some(open_external) = &self.ivars().open_external {
                    open_external(target_url.as_str());
                } else {
                    let _ = WebView::spawn_in_browser(target_url.as_str());
                }
            } else {
                // 同源或脚本发起的新窗口请求保留原始方法和请求头，在当前视图打开。
                unsafe { view.loadRequest(&request) };
            }
            None
        }

        #[unsafe(method(webViewDidClose:))]
        fn web_view_did_close(&self, view: &WKWebView) {
            self.return_from_closed_page(view);
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn run_open_panel(
            &self,
            view: &WKWebView,
            parameters: &WKOpenPanelParameters,
            _frame: &WKFrameInfo,
            completion_handler: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            // SAFETY: WebKit 在主线程传入当前文件输入控件的参数。
            unsafe {
                present_open_panel(
                    view,
                    parameters.allowsMultipleSelection(),
                    parameters.allowsDirectories(),
                    completion_handler,
                );
            }
        }
    }

    unsafe impl WKNavigationDelegate for TetherWebViewDelegate {
        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn web_content_process_did_terminate(&self, view: &WKWebView) {
            if self.ivars().auto_reloads.borrow_mut().allow(Instant::now()) {
                // 安全性：WebKit 在主线程传入当前视图，原有配置和历史仍由该视图持有。
                unsafe { view.reload() };
            }
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit_navigation(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.notify_navigation();
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish_navigation(&self, view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.notify_navigation();
            // 补注入尚未初始化的文档，并同步加载期间或缓存恢复后的开关状态。
            self.sync_presentation(view);
            self.evaluate_script(view, &NSString::from_str(WEBKIT_ANCHOR_FIX));
            if let Some(notifications) = &self.ivars().notifications {
                if let Some(page) = notifications.page.borrow().as_ref() {
                    let script = build_notification_script(
                        &page.origin,
                        NotificationSignal::TurnCompleted,
                        notifications.rule.clone(),
                    );
                    self.evaluate_script(view, &NSString::from_str(&script));
                }
            }
            if self.ivars().diagnostic_path.is_some() {
                let state = self.ivars().presentation.borrow();
                let notification = self.ivars().notifications.as_ref().and_then(|item| item.rule.clone());
                let source =
                    NSString::from_str(&build_diagnostic_script(state.as_ref(), notification));
                self.evaluate_script(view, &source);
            }
        }
    }

    unsafe impl WKScriptMessageHandler for TetherWebViewDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn receive_script_message(
            &self,
            _controller: &WKUserContentController,
            message: &WKScriptMessage,
        ) {
            // SAFETY: 消息由 WebKit 在主线程交付。
            let Ok(body) = (unsafe { message.body() }).downcast::<NSString>() else {
                return;
            };
            match unsafe { message.name() }.to_string().as_str() {
                PROBE_HANDLER => {
                    // SAFETY: 在 WebKit 委托的主线程验证探测回包的来源。
                    let valid_source = unsafe {
                        message.frameInfo().isMainFrame()
                            && message.world() == WKContentWorld::defaultClientWorld(self.mtm())
                    };
                    if !valid_source {
                        return;
                    }
                    let token = body.to_string();
                    let probe = self
                        .ivars()
                        .probe
                        .borrow_mut()
                        .take_if(|probe| probe.token == token);
                    if let Some(probe) = probe {
                        probe.finish(Some(true));
                    }
                }
                NOTIFICATION_HANDLER => self.receive_notification(message, &body),
                CLOSE_HANDLER => self.receive_close_request(message),
                "tetherDiag" => {
                    if let Some(path) = &self.ivars().diagnostic_path {
                        if let Err(error) = std::fs::write(path, body.to_string()) {
                            eprintln!("写入网页结构诊断失败 ({})：{error}", path.display());
                        }
                    }
                }
                _ => {}
            }
        }
    }
);

fn present_open_panel(
    view: &WKWebView,
    multiple: bool,
    directories: bool,
    completion_handler: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
) {
    let Some(window) = view.window().filter(|_| !view.isHiddenOrHasHiddenAncestor()) else {
        completion_handler.call((std::ptr::null_mut(),));
        return;
    };
    let panel = NSOpenPanel::openPanel(view.mtm());
    panel.setAllowsMultipleSelection(multiple);
    panel.setCanChooseDirectories(directories);

    // 面板结束时释放持有的面板和 WebKit 回调，并在调用前取走它们。
    let pending = Cell::new(Some((panel.clone(), completion_handler.copy())));
    let on_close = RcBlock::new(move |response| {
        if let Some((panel, completion_handler)) = pending.take() {
            let urls = (response == NSModalResponseOK).then(|| panel.URLs());
            let urls_ptr = urls.as_ref().map_or(std::ptr::null_mut(), |urls| {
                Retained::as_ptr(urls).cast_mut()
            });
            completion_handler.call((urls_ptr,));
        }
    });
    panel.beginSheetModalForWindow_completionHandler(&window, &on_close);
}

impl TetherWebViewDelegate {
    fn notify_navigation(&self) {
        if let Some(send) = &self.ivars().on_navigation {
            let _ = send.try_send(());
        }
    }

    fn return_from_closed_page(&self, view: &WKWebView) {
        // SAFETY: WebKit 在主线程调用导航回退或重新加载入口页。
        unsafe {
            if view.canGoBack() {
                view.goBack();
                return;
            }
            if let Some(entry_url) = self.ivars().entry_url.borrow().as_ref() {
                if let Some(url) = navigation_url(entry_url.as_str()) {
                    view.loadRequest(&NSURLRequest::requestWithURL(&url));
                }
            }
        }
    }

    fn receive_close_request(&self, message: &WKScriptMessage) {
        let entry_origin = self
            .ivars()
            .entry_url
            .borrow()
            .as_ref()
            .map(Url::origin);
        let Some(entry_origin) = entry_origin else {
            return;
        };
        // SAFETY: 仅响应主框架且当前已离开 Bot 入口同源页面的 window.close() 请求。
        let view = unsafe {
            if !message.frameInfo().isMainFrame()
                || message.world() != WKContentWorld::pageWorld(self.mtm())
            {
                return;
            }
            let Some(view) = message.webView() else {
                return;
            };
            let current_origin = view
                .URL()
                .and_then(|url| url.absoluteString())
                .and_then(|url| Url::parse(&url.to_string()).ok())
                .map(|url| url.origin());
            if current_origin.as_ref() == Some(&entry_origin) {
                return;
            }
            view
        };
        self.return_from_closed_page(&view);
    }

    fn cancel_probe(&self) {
        if let Some(probe) = self.ivars().probe.take() {
            probe.finish(None);
        }
    }

    fn receive_notification(&self, message: &WKScriptMessage, json: &NSString) {
        let Some(notifications) = &self.ivars().notifications else {
            return;
        };
        let mut page = notifications.page.borrow_mut();
        let Some(page) = page.as_mut() else { return };
        // SAFETY: 在 WebKit 委托的主线程检查来源框架、内容世界及当前页面。
        let (url, signal) = unsafe {
            let frame = message.frameInfo();
            if !frame.isMainFrame() {
                return;
            }
            let url = |url: Option<Retained<NSURL>>| {
                let parsed = Url::parse(&url?.absoluteString()?.to_string()).ok()?;
                (matches!(parsed.scheme(), "https" | "http") && parsed.origin() == page.origin)
                    .then_some(parsed)
            };
            if url(frame.request().URL()).is_none() {
                return;
            }
            let Some(url) = message.webView().and_then(|view| url(view.URL())) else {
                return;
            };
            let world = message.world();
            let signal = if world == WKContentWorld::pageWorld(self.mtm()) {
                NotificationSignal::WebNotification
            } else if world == WKContentWorld::defaultClientWorld(self.mtm()) {
                NotificationSignal::TurnCompleted
            } else {
                return;
            };
            (url, signal)
        };
        if let Some(message) = page.accept(url, signal, &json.to_string(), Instant::now()) {
            let _ = notifications.send.try_send(WebNotificationEvent {
                bot_id: notifications.bot_id.clone(),
                title: message.title,
                body: message.body,
            });
        }
    }

    fn sync_presentation(&self, view: &WKWebView) {
        let state = self.ivars().presentation.borrow();
        let Some(presentation) = state.as_ref() else {
            return;
        };
        self.evaluate_script(
            view,
            &presentation.source(self.ivars().diagnostic_path.is_some()),
        );
    }

    fn evaluate_script(&self, view: &WKWebView, source: &NSString) {
        // SAFETY: 主线程在与用户脚本相同的隔离内容世界和主框架内执行。
        unsafe {
            view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                source,
                None,
                &WKContentWorld::defaultClientWorld(self.mtm()),
                None,
            );
        }
    }
}

pub(crate) struct WebView {
    native: RefCell<Option<NativeWebView>>,
}

struct NativeWebView {
    view: Retained<WKWebView>,
    content_controller: Retained<WKUserContentController>,
    delegate: Retained<TetherWebViewDelegate>,
    gpui_view: Retained<NSView>,
}

impl WebView {
    pub(crate) fn new(
        window: &Window,
        bot: &BotDescriptor,
        send: Option<Sender<WebNotificationEvent>>,
        on_navigation: Option<Sender<()>>,
    ) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let view = gpui_native_view(window)?;
        // SAFETY: WebKit 数据存储在主线程获取。
        let data_store = unsafe { WKWebsiteDataStore::defaultDataStore(mtm) };
        let notifications = send.map(|send| WebNotifications {
            bot_id: bot.id.to_string(),
            rule: bot.web_notification.clone(),
            send,
            page: RefCell::new(None),
        });
        Self::from_native_view(view, &data_store, notifications, on_navigation, None)
    }

    fn from_native_view(
        gpui_view: Retained<NSView>,
        data_store: &WKWebsiteDataStore,
        notifications: Option<WebNotifications>,
        on_navigation: Option<Sender<()>>,
        open_external: Option<ExternalOpener>,
    ) -> Option<Self> {
        install_webview_key_equivalent_guard(&gpui_view);
        let mtm = gpui_view.mtm();

        // SAFETY: 在主线程初始化 WebKit，配置和委托都是有效的 ObjC 对象。
        let (view, content_controller, delegate) = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            // Bot 离窗后仍需接收网页通知和 DOM 回复。插件和嵌入页沿用系统调度。
            config
                .preferences()
                .setInactiveSchedulingPolicy(WKInactiveSchedulingPolicy::None);
            let content_controller = WKUserContentController::new(mtm);
            config.setUserContentController(&content_controller);
            config.setWebsiteDataStore(data_store);
            let view = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::ZERO,
                &config,
            );
            let diagnostic_path = std::env::var_os("TETHER_WEB_DIAG_OUT")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from);
            let delegate: Retained<TetherWebViewDelegate> = msg_send![
                super(
                    TetherWebViewDelegate::alloc(mtm).set_ivars(WebViewDelegateState {
                        entry_url: RefCell::new(None),
                        presentation: RefCell::new(None),
                        notifications,
                        on_navigation,
                        open_external,
                        diagnostic_path,
                        auto_reloads: RefCell::default(),
                        probe: RefCell::new(None),
                        next_probe_id: Cell::new(0),
                    })
                ),
                init
            ];
            content_controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*delegate),
                &WKContentWorld::defaultClientWorld(mtm),
                &NSString::from_str(PROBE_HANDLER),
            );
            content_controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*delegate),
                &WKContentWorld::pageWorld(mtm),
                &NSString::from_str(CLOSE_HANDLER),
            );
            if delegate.ivars().notifications.is_some() {
                for world in [
                    WKContentWorld::pageWorld(mtm),
                    WKContentWorld::defaultClientWorld(mtm),
                ] {
                    content_controller.addScriptMessageHandler_contentWorld_name(
                        ProtocolObject::from_ref(&*delegate),
                        &world,
                        &NSString::from_str(NOTIFICATION_HANDLER),
                    );
                }
            }
            if delegate.ivars().diagnostic_path.is_some() {
                content_controller.addScriptMessageHandler_contentWorld_name(
                    ProtocolObject::from_ref(&*delegate),
                    &WKContentWorld::defaultClientWorld(mtm),
                    &NSString::from_str("tetherDiag"),
                );
            }
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setAllowsBackForwardNavigationGestures(true);
            // 保留系统 WebKit 的默认 User-Agent，由系统随 WebKit 更新。
            if cfg!(debug_assertions) && view.respondsToSelector(sel!(setInspectable:)) {
                view.setInspectable(true);
            }
            (view, content_controller, delegate)
        };

        // 已挂载的隐藏网页仍能通过 autofocus 抢占窗口的第一响应者。
        view.setHidden(true);
        Some(Self {
            native: RefCell::new(Some(NativeWebView {
                view,
                content_controller,
                delegate,
                gpui_view,
            })),
        })
    }

    pub(crate) fn close(&self) {
        let Some(native) = self.native.borrow_mut().take() else {
            return;
        };
        native.delegate.cancel_probe();
        native.hide_without_restoring_focus();
        // 安全性：视图和配置都在所属的主线程解除，控制器仅供该视图使用。
        unsafe {
            native.view.stopLoading();
            native.view.setUIDelegate(None);
            native.view.setNavigationDelegate(None);
            native.content_controller.removeAllUserScripts();
            // 同时移除网页内容世界和隔离内容世界的消息处理器。
            native.content_controller.removeAllScriptMessageHandlers();
        }
    }

    pub(crate) fn show(&self, bounds: Bounds<Pixels>) {
        if let Some(native) = self.native.borrow().as_ref() {
            layout_webview(&native.view, &native.gpui_view, bounds, true);
        }
    }

    pub(crate) fn hide(&self) {
        if let Some(native) = self.native.borrow().as_ref() {
            native.hide();
        }
    }

    pub(crate) fn hide_without_restoring_focus(&self) {
        if let Some(native) = self.native.borrow().as_ref() {
            native.hide_without_restoring_focus();
        }
    }

    pub(crate) fn navigate(
        &self,
        entry_url: &str,
        rule: Option<BotWebPresentation>,
        notification_url: &str,
    ) -> bool {
        let native = self.native.borrow();
        let Some(native) = native.as_ref() else {
            return false;
        };
        let Some(url) = navigation_url(entry_url) else {
            return false;
        };
        let presentation = rule.map(|rule| PagePresentation {
            expected_url: url
                .absoluteString()
                .map_or_else(|| entry_url.to_owned(), |url| url.to_string()),
            rule,
            enabled: native.presentation_enabled().unwrap_or(true),
        });
        native.navigate(&url, presentation, notification_url)
    }

    pub(crate) fn presentation_enabled(&self) -> Option<bool> {
        self.native.borrow().as_ref()?.presentation_enabled()
    }

    pub(crate) fn toggle_presentation(&self) {
        let native = self.native.borrow();
        let Some(native) = native.as_ref() else {
            return;
        };
        {
            let mut state = native.delegate.ivars().presentation.borrow_mut();
            let Some(presentation) = state.as_mut() else {
                return;
            };
            presentation.enabled = !presentation.enabled;
        }
        native.register_user_scripts();
        native.delegate.sync_presentation(&native.view);
    }

    pub(crate) fn go_back(&self) {
        if let Some(native) = self.native.borrow().as_ref() {
            unsafe { native.view.goBack() };
        }
    }

    pub(crate) fn go_forward(&self) {
        if let Some(native) = self.native.borrow().as_ref() {
            unsafe { native.view.goForward() };
        }
    }

    pub(crate) fn reload(&self) {
        if let Some(native) = self.native.borrow().as_ref() {
            unsafe { native.view.reload() };
        }
    }

    pub(crate) fn return_home(&self) -> bool {
        let native = self.native.borrow();
        let Some(native) = native.as_ref() else {
            return false;
        };
        let Some(entry_url) = native.delegate.ivars().entry_url.borrow().clone() else {
            return false;
        };
        let Some(url) = navigation_url(entry_url.as_str()) else {
            return false;
        };
        // SAFETY: 主线程重新加载当前 Bot 的入口地址。
        unsafe {
            native
                .view
                .loadRequest(&NSURLRequest::requestWithURL(&url))
                .is_some()
        }
    }

    pub(crate) fn is_off_entry_origin(&self) -> bool {
        let native = self.native.borrow();
        let Some(native) = native.as_ref() else {
            return false;
        };
        let entry_origin = native
            .delegate
            .ivars()
            .entry_url
            .borrow()
            .as_ref()
            .map(Url::origin);
        let Some(entry_origin) = entry_origin else {
            return false;
        };
        let Some(current) = native
            .browser_url()
            .and_then(|url| url.absoluteString())
            .and_then(|url| Url::parse(&url.to_string()).ok())
        else {
            return false;
        };
        current.origin() != entry_origin
    }

    pub(crate) fn browser_url(&self) -> Option<String> {
        self.native
            .borrow()
            .as_ref()?
            .browser_url()?
            .absoluteString()
            .map(|url| url.to_string())
    }

    pub(crate) fn probe_responsive(&self, timeout: Duration) -> Option<oneshot::Receiver<bool>> {
        let native = self.native.borrow();
        let native = native.as_ref()?;
        let delegate = &native.delegate;
        delegate.cancel_probe();
        let state = delegate.ivars();
        let id = state.next_probe_id.get();
        state.next_probe_id.set(id + 1);
        let token = id.to_string();
        let (send, receive) = oneshot::channel();
        // SAFETY: 委托实现了定时器选择器，定时器仅在当前主线程的 RunLoop 执行。
        let timer = unsafe {
            let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                timeout.as_secs_f64(),
                delegate,
                sel!(tetherProbeDidTimeOut:),
                None,
                false,
            );
            NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        };
        let source = NSString::from_str(&format!(
            r#"window.webkit?.messageHandlers?.{PROBE_HANDLER}?.postMessage("{token}")"#,
        ));
        state
            .probe
            .replace(Some(PendingProbe { token, send, timer }));
        // 通过隔离内容世界的消息回包，避免 WebKit 等待 JS 完成时持有视图。
        delegate.evaluate_script(&native.view, &source);
        Some(receive)
    }

    pub(crate) fn rebuild(&self, entry_url: &str) -> Option<Self> {
        let (gpui_view, data_store, url, presentation, notifications, on_navigation, open_external) = {
            let native = self.native.borrow();
            let native = native.as_ref()?;
            let state = native.delegate.ivars();
            let notifications =
                state
                    .notifications
                    .as_ref()
                    .map(|notifications| WebNotifications {
                        bot_id: notifications.bot_id.clone(),
                        rule: notifications.rule.clone(),
                        send: notifications.send.clone(),
                        page: RefCell::new(None),
                    });
            // 安全性：在原视图所属的主线程取得网站数据存储，继续使用已有登录态。
            let data_store = unsafe { native.view.configuration().websiteDataStore() };
            // 保留精简模式开关和原有适用范围，恢复地址可能已经跳转到其他站点。
            (
                native.gpui_view.clone(),
                data_store,
                native.browser_url(),
                state.presentation.take(),
                notifications,
                state.on_navigation.clone(),
                state.open_external.clone(),
            )
        };
        self.close();
        let url = url.or_else(|| navigation_url(entry_url))?;
        let replacement = Self::from_native_view(
            gpui_view,
            &data_store,
            notifications,
            on_navigation,
            open_external,
        )?;
        let started = replacement
            .native
            .borrow()
            .as_ref()?
            .navigate(&url, presentation, entry_url);
        started.then_some(replacement)
    }

    pub(crate) fn open_in_browser(url: &str) -> io::Result<()> {
        let status = Command::new("/usr/bin/open").args(["-u", url]).status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("open 退出状态 {status}")))
        }
    }

    fn spawn_in_browser(url: &str) -> io::Result<()> {
        Command::new("/usr/bin/open").args(["-u", url]).spawn()?;
        Ok(())
    }
}

impl NativeWebView {
    fn hide(&self) {
        if let Some(window) = self.gpui_view.window() {
            ensure_first_responder(&window, &self.gpui_view);
        }
        self.hide_without_restoring_focus();
    }

    fn hide_without_restoring_focus(&self) {
        detach_webview(&self.view, &self.gpui_view);
    }

    fn navigate(
        &self,
        url: &NSURL,
        presentation: Option<PagePresentation>,
        notification_url: &str,
    ) -> bool {
        let next_entry = Url::parse(notification_url)
            .ok()
            .filter(|url| matches!(url.scheme(), "https" | "http"));
        let previous_entry = self.delegate.ivars().entry_url.replace(next_entry.clone());
        let previous = self.delegate.ivars().presentation.replace(presentation);
        let notifications = self.delegate.ivars().notifications.as_ref();
        let previous_notifications = notifications.and_then(|notifications| {
            let next = next_entry.map(|url| PageNotifications {
                origin: url.origin(),
                last_sent: HashMap::new(),
            });
            notifications.page.replace(next)
        });
        self.register_user_scripts();
        // SAFETY: WebView 及请求均在主线程使用，URL 由 NSURL 构造。
        let started = unsafe {
            self.view
                .loadRequest(&NSURLRequest::requestWithURL(url))
                .is_some()
        };
        if !started {
            self.delegate.ivars().entry_url.replace(previous_entry);
            self.delegate.ivars().presentation.replace(previous);
            if let Some(notifications) = notifications {
                notifications.page.replace(previous_notifications);
            }
            self.register_user_scripts();
        }
        started
    }

    fn presentation_enabled(&self) -> Option<bool> {
        self.delegate
            .ivars()
            .presentation
            .borrow()
            .as_ref()
            .map(|presentation| presentation.enabled)
    }

    fn register_user_scripts(&self) {
        let state = self.delegate.ivars().presentation.borrow();
        // SAFETY: WebKit 配置和脚本均在 WebView 所属的主线程上操作。
        unsafe {
            self.content_controller.removeAllUserScripts();
            let mtm = self.delegate.mtm();
            let anchor_fix =
                WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(mtm),
                    &NSString::from_str(WEBKIT_ANCHOR_FIX),
                    WKUserScriptInjectionTime::AtDocumentEnd,
                    true,
                    &WKContentWorld::defaultClientWorld(mtm),
                );
            self.content_controller.addUserScript(&anchor_fix);
            if let Some(presentation) = state.as_ref() {
                let script =
                    WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                        WKUserScript::alloc(mtm),
                        &presentation.source(self.delegate.ivars().diagnostic_path.is_some()),
                        WKUserScriptInjectionTime::AtDocumentStart,
                        true,
                        &WKContentWorld::defaultClientWorld(mtm),
                    );
                self.content_controller.addUserScript(&script);
            }
            if let Some(entry_url) = self.delegate.ivars().entry_url.borrow().as_ref() {
                let close_bridge =
                    WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                        WKUserScript::alloc(mtm),
                        &NSString::from_str(&build_close_bridge_script(&entry_url.origin())),
                        WKUserScriptInjectionTime::AtDocumentStart,
                        true,
                        &WKContentWorld::pageWorld(mtm),
                    );
                self.content_controller.addUserScript(&close_bridge);
            }
            if let Some(notifications) = &self.delegate.ivars().notifications {
                if let Some(page) = notifications.page.borrow().as_ref() {
                    for (signal, injection_time, world) in [
                        (
                            NotificationSignal::WebNotification,
                            WKUserScriptInjectionTime::AtDocumentStart,
                            WKContentWorld::pageWorld(mtm),
                        ),
                        (
                            NotificationSignal::TurnCompleted,
                            WKUserScriptInjectionTime::AtDocumentEnd,
                            WKContentWorld::defaultClientWorld(mtm),
                        ),
                    ] {
                        let source = build_notification_script(
                            &page.origin,
                            signal,
                            notifications.rule.clone(),
                        );
                        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                            WKUserScript::alloc(mtm), &NSString::from_str(&source), injection_time, true, &world,
                        );
                        self.content_controller.addUserScript(&script);
                    }
                }
            }
        }
    }

    fn browser_url(&self) -> Option<Retained<NSURL>> {
        let url = unsafe { self.view.URL() }?;
        if !matches!(
            url.scheme()?.to_string().to_ascii_lowercase().as_str(),
            "http" | "https"
        ) {
            return None;
        }
        Some(url)
    }
}

fn navigation_url(url: &str) -> Option<Retained<NSURL>> {
    let url = NSURL::URLWithString(&NSString::from_str(url))?;
    matches!(
        url.scheme()?.to_string().to_ascii_lowercase().as_str(),
        "http" | "https" | "data"
    )
    .then_some(url)
}

pub(crate) fn detach_webview(view: &WKWebView, gpui: &NSView) {
    // 隐藏会让 AppKit 自行选择下一个响应者。先归还本页持有的焦点，保留其他控件的焦点。
    if let Some(window) = view.window() {
        if window
            .firstResponder()
            .and_then(|responder| responder.downcast::<NSView>().ok())
            .is_some_and(|responder| responder.isDescendantOf(view))
        {
            ensure_first_responder(&window, gpui);
        }
    }
    if !view.isHidden() {
        view.setHidden(true);
    }
    // SAFETY: 在主线程检查视图是否仍挂在宿主上。
    if unsafe { view.superview() }.is_some() {
        view.removeFromSuperview();
    }
}

pub(crate) fn layout_webview(
    view: &WKWebView,
    gpui: &NSView,
    bounds: Bounds<Pixels>,
    visible: bool,
) {
    let Some(parent) = gpui
        .window()
        .and_then(|window| window.contentView())
        .filter(|_| bounds.size.width > px(0.) && bounds.size.height > px(0.))
    else {
        detach_webview(view, gpui);
        return;
    };
    if !visible {
        detach_webview(view, gpui);
    }
    // 插件握手前也要按实际槽位布局，让首屏脚本读到正确尺寸。
    let viewport = gpui.convertRect_toView(gpui.bounds(), Some(&parent));
    let frame = appkit_frame(bounds, viewport, parent.isFlipped());
    // GPUI 的裁剪只作用于自己的绘制层，AppKit 子视图还需要独立的图层蒙版。
    if !view.wantsLayer() {
        view.setWantsLayer(true);
    }
    if !view.clipsToBounds() {
        view.setClipsToBounds(true);
    }
    // SAFETY: 在主线程上访问当前 WKWebView 持有的 CALayer，cornerRadius 为 CGFloat。
    unsafe {
        const CORNER_RADIUS: f64 = 19.0;
        let layer: *mut objc2::runtime::AnyObject = msg_send![view, layer];
        if !layer.is_null() {
            let radius: f64 = msg_send![layer, cornerRadius];
            if radius != CORNER_RADIUS {
                let _: () = msg_send![layer, setCornerRadius: CORNER_RADIUS];
            }
            let masked: Bool = msg_send![layer, masksToBounds];
            if !masked.as_bool() {
                let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
            }
        }
    }
    if view.frame() != frame {
        view.setFrame(frame);
    }
    if visible {
        // SAFETY: 仅在 AppKit 主线程挂载到 GPUI 所属窗口。
        if unsafe { view.superview() }.is_none() {
            parent.addSubview(view);
        }
        if view.isHidden() {
            view.setHidden(false);
        }
    }
}

pub(crate) fn install_webview_key_equivalent_guard(gpui_view: &NSView) {
    static ORIGINAL_IMPS: LazyLock<Mutex<HashMap<usize, Imp>>> = LazyLock::new(Mutex::default);

    let class = gpui_view.class();
    if std::ptr::eq(class, NSView::class()) {
        return;
    }
    let class_key = class as *const AnyClass as usize;
    let mut originals = ORIGINAL_IMPS.lock().unwrap();
    if originals.contains_key(&class_key) {
        return;
    }

    let selector = sel!(performKeyEquivalent:);
    let methods = class.instance_methods();
    let Some(method) = methods.iter().find(|method| method.name() == selector) else {
        return;
    };
    let original = method.implementation();
    // SAFETY: performKeyEquivalent: 的 ObjC 签名是 BOOL (NSView *, SEL, NSEvent *)。
    let forward = unsafe {
        std::mem::transmute::<Imp, unsafe extern "C-unwind" fn(&NSView, Sel, &NSEvent) -> Bool>(
            original,
        )
    };
    // 每个类的 block 捕获自己的原始 IMP，转发 super 调用时也保留正确的实现。
    let guard = RcBlock::new(move |this: &NSView, event: &NSEvent| {
        if focused_visible_webview(this).is_some() {
            // GPUI 会把 Function 键提前送入 inputContext，干扰 WebKit 的原生编辑。
            return Bool::NO;
        }
        // SAFETY: 接收者、selector 和事件与原 AppKit 调用一致。
        unsafe { forward(this, selector, event) }
    });

    // SAFETY: runtime 会持有 block。只替换具体类自己声明的同签名方法。
    unsafe {
        method.set_implementation(ffi::imp_implementationWithBlock(
            RcBlock::as_ptr(&guard).cast(),
        ))
    };
    originals.insert(class_key, original);
}

fn focused_any_webview(gpui: &NSView) -> Option<Retained<NSView>> {
    let mut view = gpui.window()?.firstResponder()?.downcast::<NSView>().ok()?;
    while !std::ptr::eq(&*view, gpui) {
        if view.isKindOfClass(WKWebView::class()) {
            return Some(view);
        }
        // SAFETY: 仅在 AppKit 主线程查询当前响应者的父视图。
        view = unsafe { view.superview() }?;
    }
    None
}

fn focused_visible_webview(gpui: &NSView) -> Option<Retained<NSView>> {
    focused_any_webview(gpui).filter(|web| !web.isHiddenOrHasHiddenAncestor())
}

pub(crate) fn capture_gpui_click(gpui: &NSView, position: gpui_kit::Point<Pixels>) {
    let Some(web) = focused_any_webview(gpui) else {
        return;
    };
    let Some(window) = gpui.window() else { return };
    if web.isHiddenOrHasHiddenAncestor() {
        ensure_first_responder(&window, gpui);
        return;
    }
    let Some(content) = window.contentView() else {
        return;
    };
    // GPUI macOS 以 contentView 的高度翻转 NSEvent.locationInWindow。
    // 先还原窗口坐标，再让 AppKit 处理 WebView 的局部原点及 isFlipped。
    let location = NSPoint::new(
        f64::from(position.x),
        content.frame().size.height - f64::from(position.y),
    );
    let point = web.convertPoint_fromView(location, None);
    // 未裁剪子视图时 visibleRect 可能大于 bounds，嵌入卡片则可能只露出一部分。
    if web.mouse_inRect(point, web.bounds()) && web.mouse_inRect(point, web.visibleRect()) {
        return;
    }
    ensure_first_responder(&window, gpui);
}

pub(crate) fn ensure_gpui_first_responder(window: &Window) {
    if let Some(view) = gpui_native_view(window) {
        if let Some(window) = view.window() {
            ensure_first_responder(&window, &view);
        }
    }
}

pub(crate) fn gpui_native_view(window: &Window) -> Option<Retained<NSView>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI 的 AppKit 句柄在 window 存活期间指向当前窗口的 NSView。
    unsafe { Retained::retain(handle.ns_view.cast::<NSView>().as_ptr()) }
}

fn ensure_first_responder(window: &NSWindow, view: &NSView) {
    if window.attachedSheet().is_none() && window.firstResponder().as_deref() != Some(view) {
        window.makeFirstResponder(Some(view));
    }
}

impl Drop for WebView {
    fn drop(&mut self) {
        self.close();
    }
}

fn build_presentation_script(
    expected_url: &str,
    rule: &BotWebPresentation,
    enabled: bool,
    diagnostics: bool,
) -> String {
    let expected_url = serde_json::to_string(expected_url).unwrap();
    let rule = serde_json::to_string(rule).unwrap();
    let setup = r#"
((expectedUrl, {routePrefix, excludedRoutes, target, content, required, flushOverlay, collapseVariable}, enabled) => {
    const existing = window.__tetherPagePresentation;
    if (existing) {
        existing.setEnabled(enabled, expectedUrl);
        return;
    }

    const expected = new URL(expectedUrl);
    if (location.origin !== expected.origin) return;
    const normalizePath = (path) => path.replace(/\/+$/, "") || "/";
    const entryPath = normalizePath(expected.pathname);
    const allowSubroutes = routePrefix && entryPath.startsWith(routePrefix);

    const dialog = '[role="dialog"], [role="alertdialog"]';
    const hidden = "data-tether-page-hidden";
    const collapsed = "data-tether-page-collapsed";
    const flushed = "data-tether-page-flushed";
    const canCollapse = /^--[A-Za-z0-9][A-Za-z0-9_-]{0,80}$/.test(collapseVariable);
    const style = document.createElement("style");
    style.textContent =
        "[" + hidden + "] { display: none !important; }" +
        "[" + flushed + "] { inset-inline-start: 0 !important; }" +
        (canCollapse ? "[" + collapsed + "] { " + collapseVariable + ": 0px !important; }" : "");

    const markers = new Map();
    const shell = [target, content, ...required];
    if (flushOverlay) shell.push(flushOverlay);
    const structural = [...shell, dialog].join(", ");
    const attributes = new Set(["role", "aria-hidden", "class", "style", "id"]);
    for (const match of structural.matchAll(/\[([\w-]+)/g)) attributes.add(match[1]);
    // 伪类和兄弟选择器可能因目标子树以外的变更而改变匹配结果。
    const localSelectors = !shell.some((selector) => /[:+~]/.test(selector));
    let cache = null;
    function mark(attribute, element) {
        const previous = markers.get(attribute);
        if (previous !== element) previous?.removeAttribute(attribute);
        if (element) {
            element.toggleAttribute(attribute, true);
            markers.set(attribute, element);
        } else {
            markers.delete(attribute);
        }
    }

    function restore() {
        cache = null;
        for (const [attribute, element] of markers) element.removeAttribute(attribute);
        markers.clear();
    }

    function unique(selector) {
        const matches = document.querySelectorAll(selector);
        return matches.length === 1 ? matches[0] : null;
    }

    function apply() {
        const path = normalizePath(location.pathname);
        if (enabled !== true || location.origin !== expected.origin ||
            !(path === entryPath || (allowSubroutes && path.startsWith(routePrefix))) ||
            excludedRoutes.some((route) => path === route || path.startsWith(route + "/"))) {
            restore();
            return;
        }

        const styleParent = document.head || document.documentElement;
        const panel = unique(target);
        const main = unique(content);
        const necessary = required.map(unique);
        if (!panel || !main || necessary.includes(null) || panel.contains(main) ||
            panel.closest(dialog) || panel.querySelector(dialog) || !styleParent) {
            restore();
            return;
        }

        const parent = panel.parentElement;
        const candidate = flushOverlay ? unique(flushOverlay) : null;
        let overlay = null;
        if (candidate && parent && candidate.parentElement === parent &&
            candidate.getAttribute("aria-hidden") === "true" && candidate.children.length === 0) {
            const {position, pointerEvents} = getComputedStyle(candidate);
            if (position === "absolute" && pointerEvents === "none") overlay = candidate;
        }

        if (!style.isConnected) styleParent.append(style);
        mark(flushed, overlay);
        mark(collapsed, canCollapse ? parent : null);
        mark(hidden, panel);
        cache = {panel, main, parent, overlay, necessary};
    }

    function onlyContentChanged(batch) {
        if (!cache || !localSelectors || location.pathname !== lastRoute ||
            location.origin !== expected.origin || !style.isConnected) return false;
        const {panel, main, parent, overlay, necessary} = cache;
        if (!panel.isConnected || !main.isConnected || panel.parentElement !== parent ||
            !panel.hasAttribute(hidden) || panel.contains(main) || main.contains(panel) ||
            (canCollapse && !parent?.hasAttribute(collapsed)) ||
            (overlay && (overlay.parentElement !== parent || !overlay.hasAttribute(flushed) ||
                overlay.getAttribute("aria-hidden") !== "true" || overlay.children.length)) ||
            necessary.some((node, i) => !node.isConnected || !node.matches(required[i]))) return false;

        // 外层变更始终重验。正文内只检查变化的子树是否引入重复壳层节点或对话框。
        const affectsShell = (node) => node.nodeType === 1 &&
            (node.matches(structural) || (node.childElementCount && node.querySelector(structural)));
        return batch.every((record) => {
            const node = record.target;
            if (!main.contains(node) || node.closest(dialog)) return false;
            if (record.type === "attributes") {
                return node !== main && record.attributeName !== "role" && !affectsShell(node);
            }
            for (const child of record.addedNodes) if (affectsShell(child)) return false;
            for (const child of record.removedNodes) if (affectsShell(child)) return false;
            return true;
        });
    }

    let timer = null;
    let routeTimer = null;
    let syncPending = false;
    let lastRoute = location.pathname;
    function sync(force = false) {
        if (!enabled || (document.hidden && !force) || syncPending) return;
        if (timer !== null) clearTimeout(timer);
        timer = null;
        syncPending = true;
        queueMicrotask(() => {
            syncPending = false;
            if (!enabled || (document.hidden && !force)) return;
            lastRoute = location.pathname;
            apply();
        });
    }

    function schedule(batch) {
        if (!enabled || document.hidden || syncPending || timer !== null || onlyContentChanged(batch)) return;
        timer = setTimeout(() => {
            timer = null;
            sync();
        }, 80);
    }

    function pause() {
        observer.disconnect();
        if (timer !== null) clearTimeout(timer);
        if (routeTimer !== null) window.clearInterval(routeTimer);
        timer = routeTimer = null;
    }

    function resume() {
        if (!enabled || document.hidden || routeTimer !== null) return;
        observer.observe(document, {
            childList: true, subtree: true, attributes: true, attributeFilter: [...attributes]
        });
        // pushState 可能不伴随 DOM 变更或 popstate。
        routeTimer = window.setInterval(() => {
            if (location.pathname !== lastRoute) sync();
        }, 1000);
    }

    const observer = new MutationObserver(schedule);
    window.__tetherPagePresentation = {"#;
    let diagnostic_property = if diagnostics {
        "\n        get enabled() { return enabled; },"
    } else {
        ""
    };
    let finish = r#"
        setEnabled(v, entry = expectedUrl) {
            enabled = v === true && entry === expectedUrl;
            if (!enabled) {
                pause();
                restore();
                return;
            }
            if (document.hidden) pause();
            else resume();
            sync(true);
        }
    };
    const onChange = () => sync();
    const onVisibilityChange = () => {
        if (document.hidden) {
            pause();
        } else if (enabled) {
            resume();
            sync();
        }
    };
    window.addEventListener("popstate", onChange);
    window.addEventListener("hashchange", onChange);
    window.addEventListener("resize", onChange);
    document.addEventListener("visibilitychange", onVisibilityChange);
    // 首次注入和显式切换允许预加载网页同步一次，后台 DOM 变更仍暂停扫描。
    window.__tetherPagePresentation.setEnabled(enabled);
})"#;
    format!("{setup}{diagnostic_property}{finish}({expected_url}, {rule}, {enabled});")
}

fn build_diagnostic_script(
    presentation: Option<&PagePresentation>,
    notification: Option<BotWebNotification>,
) -> String {
    let (entry_url, rule, enabled) = presentation.map_or((None, None, false), |presentation| {
        (
            Some(presentation.expected_url.as_str()),
            Some(&presentation.rule),
            presentation.enabled,
        )
    });
    let entry_url = serde_json::to_string(&entry_url).unwrap();
    let rule = serde_json::to_string(&rule).unwrap();
    let notification = serde_json::json!(notification);
    let script = r#"
((entryUrl, rule, enabled, notification) => {
    // data: URL 的 pathname 可能包含整份页面。
    if ((location.protocol !== "http:" && location.protocol !== "https:") ||
        globalThis.__tetherPageDiagnostic) return;
    globalThis.__tetherPageDiagnostic = true;
    const expected = entryUrl ? new URL(entryUrl) : null;
    const normalizePath = (path) => path.replace(/\/+$/, "") || "/";
    const entryPath = expected ? normalizePath(expected.pathname) : null;
    const dialog = '[role="dialog"], [role="alertdialog"]';
    const snapshots = [];
    const messageSelector = [
        ...(notification?.incomingMessageSelectors ?? []),
        ...(notification?.outgoingMessageSelectors ?? []),
        'article', '[role="listitem"]', '[data-message-id]', '[data-message-author-role]',
        '[data-role]', '[data-author-role]', '[data-sender]',
    ].join(", ");
    const excluded = [
        "aside", "nav", "header", "footer", "form", dialog,
        '[role="menu"]', '[role="listbox"]', '[role="tooltip"]', '[role="status"]', '[role="alert"]',
        '[contenteditable="true"]', "textarea", "input", "button", '[role="button"]', "svg",
        "script", "style", "time", '[aria-hidden="true"]', "[data-tether-page-hidden]",
    ].join(", ");

    function describe(element, {left, top, width, height}) {
        const parent = element.parentElement;
        return {
            tag: element.localName,
            id: element.id,
            className: element.getAttribute("class"),
            role: element.getAttribute("role"),
            ariaLabel: element.getAttribute("aria-label"),
            left, top, width, height,
            parentTag: parent?.localName ?? null,
            parentId: parent?.id ?? null,
            parentClass: parent?.getAttribute("class") ?? null
        };
    }

    function sample() {
        const {origin, pathname} = location;
        const path = normalizePath(pathname);
        const panels = rule ? document.querySelectorAll(rule.target) : [];
        const panel = panels.length === 1 ? panels[0] : null;
        const count = (selector) => selector ? document.querySelectorAll(selector).length : 0;
        const leftShellCandidates = [];
        for (const element of document.querySelectorAll("body *")) {
            const rect = element.getBoundingClientRect();
            if (rect.left < 360 && rect.width >= 36 && rect.width <= 420 && rect.height >= 300) {
                leftShellCandidates.push(describe(element, rect));
                if (leftShellCandidates.length === 20) break;
            }
        }

        const main = new Map();
        for (const element of document.querySelectorAll("main, [contenteditable='true']")) {
            let container = element.localName === "main" ? element : element.parentElement;
            while (container && container !== document.body) {
                const rect = container.getBoundingClientRect();
                if (rect.width >= 300 && rect.height >= 300) {
                    main.set(container, describe(container, rect));
                    break;
                }
                if (element.localName === "main") break;
                container = container.parentElement;
            }
        }

        const messageCandidates = [];
        const elements = document.querySelectorAll("main *");
        for (let i = elements.length - 1; i >= 0 && messageCandidates.length < 40; i--) {
            const element = elements[i];
            if (element.closest(excluded) || element.querySelector('[contenteditable="true"], textarea')) continue;
            if (!element.matches(messageSelector) &&
                !Array.from(element.childNodes).some((node) => node.nodeType === 3 && node.nodeValue.trim())) continue;
            const {left, right, top, width, height} = element.getBoundingClientRect();
            if (!width || !height) continue;
            const textLength = element.textContent.trim().length;
            if (!textLength) continue;
            messageCandidates.push({
                tag: element.localName,
                id: element.id,
                className: element.getAttribute("class"),
                role: element.getAttribute("role"),
                testId: element.getAttribute("data-testid"),
                authorRole: element.getAttribute("data-message-author-role") ?? element.getAttribute("data-author-role")
                    ?? element.getAttribute("data-role") ?? element.getAttribute("data-sender"),
                left, right, top, width, height, textLength,
            });
        }

        if (snapshots.length === 2) snapshots.shift();
        snapshots.push({
            origin, pathname,
            enabled: window.__tetherPagePresentation?.enabled ?? enabled,
            routeMatched: origin === expected?.origin && (path === entryPath ||
                Boolean(rule?.routePrefix && entryPath.startsWith(rule.routePrefix) && path.startsWith(rule.routePrefix))),
            excludedMatched: rule?.excludedRoutes.some((route) => path === route || path.startsWith(route + "/")) ?? false,
            counts: {
                target: panels.length,
                content: count(rule?.content),
                required: rule?.required.map((selector) => ({selector, count: count(selector)})) ?? [],
                flushOverlay: count(rule?.flushOverlay),
                panelDialog: panel ? Number(Boolean(panel.closest(dialog))) + panel.querySelectorAll(dialog).length : 0,
                docDialog: count(dialog)
            },
            applied: {
                hidden: panel?.hasAttribute("data-tether-page-hidden") ?? false,
                display: panel ? getComputedStyle(panel).display : null
            },
            leftShellCandidates,
            mainCandidates: Array.from(main.values()),
            messageCandidates: messageCandidates.reverse(),
        });
        window.webkit.messageHandlers.tetherDiag.postMessage(JSON.stringify(snapshots));
    }

    const initialRoute = location.href;
    let route = initialRoute;
    function schedule(url, delay) {
        setTimeout(() => {
            if (location.href === url) sample();
        }, delay);
    }
    schedule(initialRoute, 3000);
    schedule(initialRoute, 6000);
    setInterval(() => {
        if (route === location.href) return;
        route = location.href;
        schedule(route, 3000);
    }, 1000);
})"#;
    format!("{script}({entry_url}, {rule}, {enabled}, {notification});")
}

pub(crate) fn appkit_frame(bounds: Bounds<Pixels>, viewport: NSRect, is_flipped: bool) -> NSRect {
    let x = f64::from(bounds.origin.x);
    let y = f64::from(bounds.origin.y);
    let width = f64::from(bounds.size.width);
    let height = f64::from(bounds.size.height);
    // GPUI Pixels 和 AppKit points 都是逻辑尺寸，Retina 缩放由系统处理。
    let y = if is_flipped {
        y
    } else {
        viewport.size.height - y - height
    };
    NSRect::new(
        NSPoint::new(viewport.origin.x + x, viewport.origin.y + y),
        NSSize::new(width, height),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use objc2::{rc::Weak, runtime::AnyObject};
    use objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSEventModifierFlags, NSEventType, NSTextView,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSError, NSProcessInfo};
    use std::rc::Rc;

    #[link(name = "JavaScriptCore", kind = "framework")]
    unsafe extern "C" {}

    const ARROW_KEYS: [(&str, u16); 2] = [("\u{F702}", 123), ("\u{F703}", 124)];

    define_class!(
        #[unsafe(super(NSTextView, objc2_app_kit::NSText, NSView))]
        #[name = "TetherMockGpuiView"]
        #[thread_kind = MainThreadOnly]
        #[ivars = Cell<usize>]
        struct MockGpuiView;

        impl MockGpuiView {
            #[unsafe(method(performKeyEquivalent:))]
            fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
                self.ivars().set(self.ivars().get() + 1);
                self.inputContext().unwrap().handleEvent(event)
            }
        }
    );

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Cell<Option<Result<(), String>>>]
        struct TetherTestEditorNavigation;

        unsafe impl NSObjectProtocol for TetherTestEditorNavigation {}

        unsafe impl WKNavigationDelegate for TetherTestEditorNavigation {
            #[unsafe(method(webView:didFinishNavigation:))]
            fn did_finish(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>) {
                self.ivars().set(Some(Ok(())));
            }

            #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
            fn did_fail(
                &self,
                _view: &WKWebView,
                _navigation: Option<&WKNavigation>,
                error: &NSError,
            ) {
                self.ivars().set(Some(Err(error.to_string())));
            }

            #[unsafe(method(webViewWebContentProcessDidTerminate:))]
            fn web_content_process_did_terminate(&self, _view: &WKWebView) {
                self.ivars().set(Some(Err("WebKit 网页内容进程已退出".into())));
            }
        }
    );

    pub(crate) fn native_test_window(mtm: MainThreadMarker) -> Retained<NSWindow> {
        NSApplication::sharedApplication(mtm);
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(320., 200.));
        // SAFETY: 窗口在主线程创建，由 Retained 管理生命周期。
        unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        }
    }

    fn mock_gpui_webview(
        notifications: Option<WebNotifications>,
        visible: bool,
    ) -> (Retained<NSWindow>, Retained<MockGpuiView>, WebView) {
        let mtm = MainThreadMarker::new().expect("AppKit 测试必须在主线程运行");
        let window = native_test_window(mtm);
        let content = window.contentView().unwrap();
        let frame = content.bounds();
        // SAFETY: 视图和非持久化数据存储在主线程创建。
        let (gpui_view, data_store) = unsafe {
            let view: Retained<MockGpuiView> = msg_send![
                super(MockGpuiView::alloc(mtm).set_ivars(Cell::new(0))),
                initWithFrame: frame
            ];
            (view, WKWebsiteDataStore::nonPersistentDataStore(mtm))
        };
        content.addSubview(&gpui_view);
        assert!(window.makeFirstResponder(Some(&gpui_view)));
        let web = WebView::from_native_view(
            gpui_view.clone().into_super().into_super().into_super(),
            &data_store,
            notifications,
            None,
            None,
        )
        .unwrap();
        let responder: &objc2_app_kit::NSResponder = &gpui_view;
        assert_eq!(window.firstResponder().as_deref(), Some(responder));
        if visible {
            web.show(Bounds::new(
                gpui_kit::point(px(0.), px(0.)),
                gpui_kit::size(px(frame.size.width as f32), px(frame.size.height as f32)),
            ));
        }
        (window, gpui_view, web)
    }

    fn arrow_event(window: &NSWindow, characters: &str, key_code: u16) -> Retained<NSEvent> {
        let characters = NSString::from_str(characters);
        NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            NSPoint::ZERO,
            NSEventModifierFlags::Function,
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            &characters,
            &characters,
            false,
            key_code,
        )
        .unwrap()
    }

    pub(crate) fn wait_on_main_run_loop<T>(
        description: &str,
        mut ready: impl FnMut() -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        let run_loop = NSRunLoop::currentRunLoop();
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(Instant::now() < deadline, "等待{description}超时");
            // SAFETY: NSDefaultRunLoopMode 是 AppKit 主线程事件循环使用的系统常量。
            run_loop.runMode_beforeDate(
                unsafe { NSDefaultRunLoopMode },
                &NSDate::dateWithTimeIntervalSinceNow(0.01),
            );
        }
    }

    pub(crate) fn evaluate_editor_script(view: &WKWebView, script: &str) -> String {
        let result = Rc::new(Cell::new(None));
        let done = Rc::clone(&result);
        let completion = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
            // SAFETY: WebKit 在完成回调期间借出结果和错误对象。
            let value =
                unsafe { value.as_ref() }.and_then(|value| value.downcast_ref::<NSString>());
            let error = unsafe { error.as_ref() };
            done.set(Some(match (value, error) {
                (_, Some(error)) => Err(error.to_string()),
                (Some(value), None) => Ok(value.to_string()),
                (None, None) => Err("预期 JavaScript 返回字符串".to_string()),
            }));
        });
        // SAFETY: 在 WebView 所属的主线程执行本地测试页面脚本。
        unsafe {
            view.evaluateJavaScript_completionHandler(
                &NSString::from_str(script),
                Some(&completion),
            );
        }
        wait_on_main_run_loop(" JavaScript 完成", || result.take())
            .unwrap_or_else(|error| panic!("执行 {script:?} 失败：{error}"))
    }

    pub(crate) fn install_motion_style_fixture(view: &WKWebView) {
        evaluate_editor_script(
            view,
            r#"
            const style = document.createElement('style');
            style.textContent = [
                '@keyframes tetherTestPulse { from { opacity: .9; } to { opacity: 1; } }',
                'html, html::before, html::after, #tether-motion-fixture, #tether-motion-fixture::before, #tether-motion-fixture::after {',
                '  animation: tetherTestPulse 2s infinite; transition: opacity 1s; scroll-behavior: smooth;',
                '}',
                'html::before, html::after, #tether-motion-fixture::before, #tether-motion-fixture::after {',
                '  content: ""; position: absolute;',
                '}',
            ].join(' ');
            document.head.append(style);
            const child = document.createElement('div');
            child.id = 'tether-motion-fixture';
            child.style.position = 'absolute';
            document.body.append(child);
            'ready';
        "#,
        );
    }

    pub(crate) fn assert_web_motion_style(view: &WKWebView, reduced: bool) {
        let result = evaluate_editor_script(
            view,
            r#"
            JSON.stringify([document.documentElement, document.querySelector('#tether-motion-fixture')]
                .flatMap(node => [null, '::before', '::after'].map(pseudo => {
                    const style = getComputedStyle(node, pseudo);
                    return [style.animationName, style.transitionProperty, style.scrollBehavior];
                })));
        "#,
        );
        let expected = if reduced {
            ["none", "none", "auto"]
        } else {
            ["tetherTestPulse", "opacity", "smooth"]
        };
        assert_eq!(
            serde_json::from_str::<Vec<[String; 3]>>(&result).unwrap(),
            [expected; 6]
        );
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn webview_focus_bypasses_gpui_key_equivalents() {
        let (window, gpui_view, web) = mock_gpui_webview(None, true);
        let native = web.native.borrow();
        let native = native.as_ref().unwrap();
        assert!(window.makeFirstResponder(Some(&native.view)));
        assert!(window
            .firstResponder()
            .unwrap()
            .downcast::<NSView>()
            .unwrap()
            .isDescendantOf(&native.view));
        for (characters, key_code) in ARROW_KEYS {
            window.performKeyEquivalent(&arrow_event(&window, characters, key_code));
            assert_eq!(
                gpui_view.ivars().get(),
                0,
                "网页聚焦时 GPUI 收到了 {key_code}"
            );
        }

        web.hide();
        assert_eq!(
            window.firstResponder().as_deref(),
            Some(&**native.gpui_view)
        );
        for (characters, key_code) in ARROW_KEYS {
            let count = gpui_view.ivars().get();
            window.performKeyEquivalent(&arrow_event(&window, characters, key_code));
            assert_eq!(gpui_view.ivars().get(), count + 1);
        }
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn webview_arrows_move_caret_without_inserting_text() {
        let (window, gpui_view, web) = mock_gpui_webview(None, true);
        let native = web.native.borrow();
        let native = native.as_ref().unwrap();
        window.makeKeyAndOrderFront(None);
        // SAFETY: 在主线程安装导航委托并加载本地测试页面。
        let navigation = unsafe {
            let navigation: Retained<TetherTestEditorNavigation> = msg_send![
                super(
                    TetherTestEditorNavigation::alloc(native.view.mtm()).set_ivars(Cell::new(None))
                ),
                init
            ];
            native
                .view
                .setNavigationDelegate(Some(ProtocolObject::from_ref(&*navigation)));
            native
                .view
                .loadHTMLString_baseURL(
                    &NSString::from_str(r#"<div id="ed" contenteditable="true">abc</div>"#),
                    None,
                )
                .expect("启动本地网页加载");
            navigation
        };
        wait_on_main_run_loop("网页加载完成", || navigation.ivars().take())
            .unwrap_or_else(|error| panic!("加载本地测试页面失败：{error}"));
        assert!(window.makeFirstResponder(Some(&native.view)));
        assert_eq!(
            evaluate_editor_script(
                &native.view,
                "const ed = document.getElementById('ed'); ed.focus(); \
                 getSelection().collapse(ed.firstChild, 2); document.activeElement.id"
            ),
            "ed"
        );
        assert!(window
            .firstResponder()
            .unwrap()
            .downcast::<NSView>()
            .unwrap()
            .isDescendantOf(&native.view));

        for ((characters, key_code), expected_offset) in ARROW_KEYS.into_iter().zip([1, 2]) {
            window.sendEvent(&arrow_event(&window, characters, key_code));
            wait_on_main_run_loop("方向键移动光标", || {
                let state = evaluate_editor_script(
                    &native.view,
                    "JSON.stringify([ed.textContent, getSelection().focusOffset, \
                     getSelection().isCollapsed && getSelection().focusNode === ed.firstChild])",
                );
                let (text, offset, caret_in_editor): (String, u32, bool) =
                    serde_json::from_str(&state).unwrap();
                assert_eq!(text, "abc");
                assert!(caret_in_editor);
                (offset == expected_offset).then_some(())
            });
            assert_eq!(gpui_view.ivars().get(), 0);
        }
        window.close();
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn hiding_webview_restores_gpui_first_responder() {
        define_class!(
            #[unsafe(super(NSView))]
            #[thread_kind = MainThreadOnly]
            struct TetherTestGpuiView;

            impl TetherTestGpuiView {
                #[unsafe(method(acceptsFirstResponder))]
                fn accepts_first_responder(&self) -> bool {
                    true
                }
            }
        );

        let mtm = MainThreadMarker::new().expect("AppKit 测试必须在主线程运行");
        let window = native_test_window(mtm);
        let frame = window.contentView().unwrap().bounds();
        // SAFETY: 视图在主线程创建。
        let gpui_view: Retained<TetherTestGpuiView> = unsafe {
            msg_send![
                super(TetherTestGpuiView::alloc(mtm).set_ivars(())),
                initWithFrame: frame
            ]
        };
        window.contentView().unwrap().addSubview(&gpui_view);

        // SAFETY: WebKit 数据存储在主线程创建。
        let data_store = unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) };
        let web = WebView::from_native_view(gpui_view.into_super(), &data_store, None, None, None)
            .unwrap();
        let native_state = web.native.borrow();
        let native = native_state.as_ref().unwrap();
        let bounds = Bounds::new(
            gpui_kit::point(px(0.), px(0.)),
            gpui_kit::size(px(320.), px(200.)),
        );
        web.show(bounds);
        assert_eq!(native.view.frame(), frame);
        // SAFETY: 与 layout_webview 相同的主线程 CALayer 访问约束。
        unsafe {
            let layer: *mut objc2::runtime::AnyObject = msg_send![&*native.view, layer];
            assert!(!layer.is_null());
            let radius: f64 = msg_send![layer, cornerRadius];
            let clipped: Bool = msg_send![layer, masksToBounds];
            assert_eq!(radius, 19.);
            assert!(clipped.as_bool());
        }
        assert!(window.makeFirstResponder(Some(&native.view)));
        let responder = window
            .firstResponder()
            .unwrap()
            .downcast::<NSView>()
            .unwrap();
        assert!(responder.isDescendantOf(&native.view));
        web.hide();
        assert!(native.view.isHidden());
        assert!(native.view.window().is_none());
        assert_eq!(
            window.firstResponder().as_deref(),
            Some(&**native.gpui_view)
        );

        assert!(window.makeFirstResponder(Some(&window)));
        web.show(bounds);
        web.hide_without_restoring_focus();
        assert_eq!(window.firstResponder().as_deref(), Some(window.as_super()));
        web.hide();
        assert_eq!(
            window.firstResponder().as_deref(),
            Some(&**native.gpui_view)
        );

        let view = native.view.clone();
        let gpui_view = native.gpui_view.clone();
        drop(native_state);
        web.show(bounds);
        assert!(window.makeFirstResponder(Some(&view)));
        web.close();
        assert!(web.native.borrow().is_none());
        assert!(view.isHidden());
        assert_eq!(
            window.firstResponder().as_deref(),
            Some(gpui_view.as_super())
        );
        // 安全性：在主线程检查从宿主移除后保留的原生视图。
        unsafe {
            assert!(view.superview().is_none());
            assert!(view.navigationDelegate().is_none());
            assert!(view.UIDelegate().is_none());
        }
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn detached_webview_preserves_focus_and_dom() {
        let (window, gpui, web) = mock_gpui_webview(None, false);
        let view = web.native.borrow().as_ref().unwrap().view.clone();
        let (url, server) = serve_webview_fixture(
            "/focus",
            r#"<!doctype html>
            <input id="early" autofocus><input id="late">
            <script>
                setTimeout(() => {
                    const before = document.activeElement.id;
                    document.getElementById('late').focus();
                    document.title = before + '-' + document.activeElement.id;
                }, 500);
            </script>"#,
        );
        assert!(web.navigate(&url, None, &url));
        let responder: &objc2_app_kit::NSResponder = &gpui;
        wait_on_main_run_loop("后台网页完成两次聚焦", || {
            assert!(view.window().is_none());
            assert_eq!(window.firstResponder().as_deref(), Some(responder));
            unsafe { view.title() }
                .is_some_and(|s| s.to_string() == "early-late")
                .then_some(())
        });
        server.join().unwrap();

        let bounds = Bounds::new(
            gpui_kit::point(px(0.), px(0.)),
            gpui_kit::size(px(320.), px(200.)),
        );
        web.show(bounds);
        assert_eq!(view.window().as_deref(), Some(&*window));
        assert_eq!(
            evaluate_editor_script(&view, "document.getElementById('late').value = '草稿'"),
            "草稿"
        );
        assert!(window.makeFirstResponder(Some(&view)));
        web.hide_without_restoring_focus();
        assert!(view.window().is_none());
        assert_eq!(window.firstResponder().as_deref(), Some(responder));
        web.show(bounds);
        assert!(!view.isHiddenOrHasHiddenAncestor());
        assert_eq!(view.window().as_deref(), Some(&*window));
        assert_eq!(
            evaluate_editor_script(&view, "document.getElementById('late').value"),
            "草稿"
        );
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn hidden_webview_click_recovers_first_responder() {
        let (window, gpui, web) = mock_gpui_webview(None, true);
        let view = web.native.borrow().as_ref().unwrap().view.clone();
        let container = NSView::initWithFrame(NSView::alloc(gpui.mtm()), view.frame());
        window.contentView().unwrap().addSubview(&container);
        container.addSubview(&view);
        for hidden_parent in [false, true] {
            container.setHidden(hidden_parent);
            view.setHidden(!hidden_parent);
            assert!(window.makeFirstResponder(Some(&view)));
            assert!(focused_any_webview(&gpui).is_some());
            assert!(focused_visible_webview(&gpui).is_none());
            capture_gpui_click(&gpui, gpui_kit::point(px(50.), px(50.)));
            let responder: &objc2_app_kit::NSResponder = &gpui;
            assert_eq!(window.firstResponder().as_deref(), Some(responder));
        }
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn detached_webview_cancels_file_chooser() {
        let (window, _, web) = mock_gpui_webview(None, false);
        let native = web.native.borrow();
        let native = native.as_ref().unwrap();
        let calls = Rc::new(Cell::new(0));
        let count = calls.clone();
        let complete = RcBlock::new(move |urls: *mut NSArray<NSURL>| {
            assert!(urls.is_null());
            count.set(count.get() + 1);
        });
        for expected in 1..=2 {
            if expected == 2 {
                window.contentView().unwrap().addSubview(&native.view);
            }
            present_open_panel(&native.view, false, false, &complete);
            assert_eq!(calls.get(), expected);
            assert!(window.attachedSheet().is_none());
        }
        window.close();
    }

    const RECOVERY_TEST_URL: &str = "data:text/html,%3Ctitle%3Eready%3C/title%3E";

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    fn wait_for_webview_title(view: &WKWebView, title: &str) {
        wait_on_main_run_loop(title, || {
            // 安全性：主线程读取 WebKit 已记录的加载状态和标题。
            unsafe {
                (!view.isLoading() && view.title().is_some_and(|value| value.to_string() == title))
                    .then_some(())
            }
        });
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    fn probe_on_main_run_loop(web: &WebView, timeout: Duration) -> bool {
        let mut probe = web.probe_responsive(timeout).expect("启动网页探测");
        wait_on_main_run_loop("网页探测结果", || match probe.try_recv() {
            Ok(responsive) => Some(responsive),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => panic!("探测通道提前关闭"),
        })
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn webview_probe_detects_hang_and_rebuilds() {
        let mtm = MainThreadMarker::new().expect("AppKit 测试必须在主线程运行");
        let window = native_test_window(mtm);
        let content = window.contentView().unwrap();
        let frame = content.bounds();
        // SAFETY: 视图和非持久化数据存储在主线程创建。
        let (gpui_view, data_store) = unsafe {
            let view: Retained<MockGpuiView> = msg_send![
                super(MockGpuiView::alloc(mtm).set_ivars(Cell::new(0))),
                initWithFrame: frame
            ];
            (
                view.into_super().into_super().into_super(),
                WKWebsiteDataStore::nonPersistentDataStore(mtm),
            )
        };
        content.addSubview(&gpui_view);
        window.makeKeyAndOrderFront(None);
        let (old_frame, replacement, old_view, old_store) = objc2::rc::autoreleasepool(|_| {
            let web = Rc::new(
                WebView::from_native_view(gpui_view.clone(), &data_store, None, None, None)
                    .unwrap(),
            );
            let old_frame = web.clone();
            web.show(Bounds::new(
                gpui_kit::point(px(0.), px(0.)),
                gpui_kit::size(px(frame.size.width as f32), px(frame.size.height as f32)),
            ));
            assert!(web.navigate(RECOVERY_TEST_URL, Some(PREVIEW_RULE), RECOVERY_TEST_URL));
            web.toggle_presentation();
            assert_eq!(web.presentation_enabled(), Some(false));
            let (old_view, old_store) = {
                let native = web.native.borrow();
                let view = &*native.as_ref().unwrap().view;
                wait_for_webview_title(view, "ready");
                assert!(probe_on_main_run_loop(&web, Duration::from_millis(1200)));
                assert!(window.makeFirstResponder(Some(view)));
                assert_eq!(
                    evaluate_editor_script(
                        view,
                        "setTimeout(() => { while (true) {} }, 0); 'scheduled'"
                    ),
                    "scheduled"
                );
                // 首次探测可能早于定时器启动，网页仍有响应时继续探测。
                let deadline = Instant::now() + Duration::from_secs(2);
                while probe_on_main_run_loop(&web, Duration::from_millis(200)) {
                    assert!(Instant::now() < deadline, "等待网页停止响应超时");
                }
                let store = unsafe { view.configuration().websiteDataStore() };
                (Weak::new(view), store)
            };
            let replacement = web.rebuild(RECOVERY_TEST_URL).expect("重建原生网页");
            (old_frame, replacement, old_view, old_store)
        });
        assert!(
            old_frame.native.borrow().is_none(),
            "旧帧仍持有的网页应已关闭"
        );
        assert_eq!(
            window.firstResponder().as_deref(),
            Some(gpui_view.as_super())
        );
        assert_eq!(replacement.presentation_enabled(), Some(false));
        {
            let native = replacement.native.borrow();
            let view = &*native.as_ref().unwrap().view;
            let store = unsafe { view.configuration().websiteDataStore() };
            assert!(std::ptr::eq(&*old_store, &*store));
            wait_for_webview_title(view, "ready");
            assert!(probe_on_main_run_loop(
                &replacement,
                Duration::from_millis(1200)
            ));
            assert_eq!(evaluate_editor_script(view, "document.title"), "ready");
        }
        wait_on_main_run_loop("旧原生视图释放", || {
            old_view.load().is_none().then_some(())
        });
        window.close();
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn webview_process_termination_reloads_with_limit() {
        let (_window, _gpui_view, web) = mock_gpui_webview(None, true);
        assert!(web.navigate(RECOVERY_TEST_URL, None, RECOVERY_TEST_URL));
        let native = web.native.borrow();
        let native = native.as_ref().unwrap();
        let view = &*native.view;
        wait_for_webview_title(view, "ready");
        for (attempt, expected) in [1, 2, 2].into_iter().enumerate() {
            evaluate_editor_script(view, "document.title = 'modified'; document.title");
            wait_for_webview_title(view, "modified");
            // 安全性：在主线程通过 ObjC 分派 WebKit 的进程终止委托入口。
            let _: () =
                unsafe { msg_send![&native.delegate, webViewWebContentProcessDidTerminate: view] };
            assert_eq!(
                native.delegate.ivars().auto_reloads.borrow().0.len(),
                expected
            );
            if attempt < AUTO_RELOAD_LIMIT {
                wait_for_webview_title(view, "ready");
            } else {
                assert!(!unsafe { view.isLoading() });
                assert_eq!(evaluate_editor_script(view, "document.title"), "modified");
            }
        }
    }

    fn serve_webview_fixture(
        path: &'static str,
        page: &'static str,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::{
            io::{BufRead, BufReader, Write},
            net::{Ipv4Addr, TcpListener},
        };

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("监听本地测试页面");
        let url = format!("http://{}{path}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = BufReader::new(&stream).lines();
            assert!(request
                .next()
                .unwrap()
                .unwrap()
                .starts_with(&format!("GET {path} ")));
            for line in request {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                page.len()
            )
            .unwrap();
        });
        (url, server)
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn detached_webview_delivers_idle_notifications() {
        use gpui_kit::base::async_util::unbounded;

        // 分开页面以避开同 URL 跨通道去重。加载后仅运行 AppKit 事件循环，不向网页发送 JS。
        const PAGE: &str = r#"<!doctype html><title>loaded</title>
            <main style="width:280px"><article data-role="assistant">历史</article></main>
            <script>
                addEventListener('load', () => setTimeout(() => {
                    if (location.pathname === '/notification') {
                        new Notification('后台通知', {body: '原生桥'});
                    } else {
                        const reply = document.createElement('article');
                        reply.dataset.role = 'assistant';
                        reply.textContent = '后台回复';
                        document.querySelector('main').append(reply);
                    }
                }, 12000));
            </script>"#;
        let mut cases = Vec::new();
        for visible in [false, true] {
            for (path, body) in [("/notification", "原生桥"), ("/dom", "后台回复")] {
                let (url, server) = serve_webview_fixture(path, PAGE);
                let (send, receive) = unbounded();
                let (window, _, web) = mock_gpui_webview(
                    Some(WebNotifications {
                        bot_id: "idle".into(),
                        rule: None,
                        send,
                        page: RefCell::new(None),
                    }),
                    visible,
                );
                assert!(web.navigate(&url, None, &url));
                let view = web.native.borrow().as_ref().unwrap().view.clone();
                assert_eq!(view.window().is_some(), visible);
                wait_for_webview_title(&view, "loaded");
                server.join().unwrap();
                if visible {
                    web.hide();
                }
                assert!(view.window().is_none());
                assert_eq!(
                    unsafe {
                        view.configuration()
                            .preferences()
                            .inactiveSchedulingPolicy()
                    },
                    WKInactiveSchedulingPolicy::None
                );
                cases.push((window, web, receive, visible, body));
            }
        }
        let idle = Instant::now() + Duration::from_secs(7);
        wait_on_main_run_loop("离窗网页空闲", || {
            (Instant::now() >= idle).then_some(())
        });
        for (window, web, receive, visible, body) in cases {
            let event = wait_on_main_run_loop(
                &format!("离窗通知 {body}，曾显示={visible}"),
                || receive.try_recv().ok(),
            );
            assert_eq!(event.body.as_deref(), Some(body));
            assert!(web
                .native
                .borrow()
                .as_ref()
                .unwrap()
                .view
                .window()
                .is_none());
            window.close();
        }
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn hidden_webview_notifies_only_for_new_incoming_im_bubbles() {
        use gpui_kit::base::async_util::unbounded;

        const PAGE: &str = r#"<!doctype html><title>im-ready</title>
            <style>
                main { width: 280px; }
                .row { display: flex; }
                .right { justify-content: flex-end; }
            </style>
            <main class="thread"><div class="row"><div class="bubble">首屏历史</div></div></main>
            <script>
                function appendBubble(text, side) {
                    const row = document.createElement('div');
                    row.className = 'row ' + side;
                    const bubble = document.createElement('div');
                    bubble.className = 'bubble';
                    bubble.textContent = text;
                    row.append(bubble);
                    document.querySelector('main').append(row);
                    return text;
                }
            </script>"#;
        // 使用回环 HTTP 页面，走生产通知桥的导航和同源校验。
        let (url, server) = serve_webview_fixture("/chat", PAGE);
        let (send, receive) = unbounded();
        let (window, gpui_view, web) = mock_gpui_webview(
            Some(WebNotifications {
                bot_id: "im-test".into(),
                rule: Some(BotWebNotification {
                    busy_selectors: std::borrow::Cow::Borrowed(&[]),
                    latest_message_selectors: std::borrow::Cow::Borrowed(&[]),
                    incoming_message_selectors: std::borrow::Cow::Borrowed(&[]),
                    outgoing_message_selectors: std::borrow::Cow::Borrowed(&[]),
                    message_container_selectors: std::borrow::Cow::Borrowed(&[
                        std::borrow::Cow::Borrowed("main.thread"),
                    ]),
                }),
                send,
                page: RefCell::new(None),
            }),
            false,
        );
        window.makeKeyAndOrderFront(None);
        assert!(web.navigate(&url, None, &url));
        let native = web.native.borrow();
        let native = native.as_ref().unwrap();
        let view = &*native.view;
        assert!(view.isHidden());
        wait_for_webview_title(view, "im-ready");
        let responder: &objc2_app_kit::NSResponder = &gpui_view;
        assert_eq!(window.firstResponder().as_deref(), Some(responder));
        server.join().unwrap();

        let assert_quiet_for = |duration| {
            let deadline = Instant::now() + duration;
            wait_on_main_run_loop("隐藏网页保持静默", || {
                assert!(
                    matches!(receive.try_recv(), Err(error) if error.is_empty()),
                    "首屏历史和右侧用户气泡不应发出通知"
                );
                (Instant::now() >= deadline).then_some(())
            });
        };
        assert_quiet_for(Duration::from_millis(3600));
        assert_eq!(
            evaluate_editor_script(view, "appendBubble('用户自己发出的消息', 'right')"),
            "用户自己发出的消息"
        );
        assert_quiet_for(Duration::from_millis(2300));
        assert_eq!(
            evaluate_editor_script(view, "appendBubble('  对方的新消息  ', 'left')"),
            "  对方的新消息  "
        );
        let mut next_probe = Instant::now() + Duration::from_secs(2);
        let event = wait_on_main_run_loop("隐藏网页的新消息通知", || {
            let event = receive.try_recv().ok();
            if event.is_none() && Instant::now() >= next_probe {
                // CLI 测试宿主的隐藏 WebContent 可能受 App Nap 影响。
                // 只探测页面响应，观察器仍自行采样并通过原生桥发出通知。
                evaluate_editor_script(view, "document.readyState");
                next_probe = Instant::now() + Duration::from_secs(2);
            }
            event
        });
        assert!(view.isHidden());
        assert_eq!(event.bot_id, "im-test");
        assert_eq!(event.title, None);
        assert_eq!(event.body.as_deref(), Some("对方的新消息"));
        window.close();
    }

    #[test]
    fn auto_reload_limit_uses_a_sliding_window() {
        let mut reloads = AutoReloads::default();
        let start = Instant::now();
        let seconds = |seconds| start + Duration::from_secs(seconds);
        assert!(reloads.allow(seconds(0)));
        assert!(reloads.allow(seconds(4)));
        assert!(!reloads.allow(seconds(14)));
        assert!(reloads.allow(seconds(15)));
        assert!(!reloads.allow(seconds(18)));
        assert!(reloads.allow(seconds(19)));
        assert!(reloads.allow(seconds(34)));
        assert!(reloads.allow(seconds(34)));
        assert!(!reloads.allow(seconds(34)));
    }

    #[test]
    fn closed_webview_methods_are_safe() {
        let web = WebView {
            native: RefCell::new(None),
        };
        web.close();
        web.show(Bounds::new(
            gpui_kit::point(px(0.), px(0.)),
            gpui_kit::size(px(1.), px(1.)),
        ));
        web.show(Bounds::default());
        web.hide();
        web.hide_without_restoring_focus();
        web.go_back();
        web.go_forward();
        web.reload();
        web.toggle_presentation();
        assert!(web.presentation_enabled().is_none());
        assert!(web.browser_url().is_none());
        assert!(!web.is_off_entry_origin());
        assert!(!web.return_home());
        assert!(!web.navigate(RECOVERY_TEST_URL, None, RECOVERY_TEST_URL));
        assert!(web.probe_responsive(Duration::ZERO).is_none());
        assert!(web.rebuild(RECOVERY_TEST_URL).is_none());
    }

    #[test]
    fn cross_origin_new_window_policy_separates_external_links_from_same_origin_and_popups() {
        let entry = Url::parse("https://gemini.google.com/agent").unwrap();
        let current_entry = Url::parse("https://gemini.google.com/app/123").unwrap();
        let current_auth = Url::parse("https://accounts.google.com/signin").unwrap();
        let external = Url::parse("https://mail.qq.com/confirm").unwrap();
        let same_entry = Url::parse("https://gemini.google.com/settings").unwrap();
        let same_auth = Url::parse("https://accounts.google.com/help").unwrap();
        let mailto = Url::parse("mailto:test@example.com").unwrap();

        assert!(should_open_new_window_in_browser(
            Some(&entry),
            Some(&current_entry),
            &external,
            WKNavigationType::LinkActivated,
        ));
        assert!(!should_open_new_window_in_browser(
            Some(&entry),
            Some(&current_entry),
            &same_entry,
            WKNavigationType::LinkActivated,
        ));
        assert!(!should_open_new_window_in_browser(
            Some(&entry),
            Some(&current_auth),
            &same_auth,
            WKNavigationType::LinkActivated,
        ));
        assert!(!should_open_new_window_in_browser(
            Some(&entry),
            Some(&current_entry),
            &external,
            WKNavigationType::Other,
        ));
        assert!(!should_open_new_window_in_browser(
            Some(&entry),
            Some(&current_entry),
            &mailto,
            WKNavigationType::LinkActivated,
        ));
    }

    #[test]
    fn close_bridge_script_only_posts_on_cross_origin_pages() {
        let origin = Url::parse("https://gemini.google.com/agent")
            .unwrap()
            .origin();
        let script = build_close_bridge_script(&origin);
        let source = format!(
            r#"
            function visit(origin) {{
                const location = {{origin}};
                const posts = [];
                let nativeClosed = 0;
                const window = {{
                    close() {{ nativeClosed += 1; }},
                    webkit: {{messageHandlers: {{tetherClose: {{
                        postMessage: (value) => posts.push(value),
                    }}}}}},
                }};
                const globalThis = {{}};
                {script}
                window.close();
                return {{posts, nativeClosed}};
            }}
            const sameOrigin = visit("https://gemini.google.com");
            const crossOrigin = visit("https://mail.qq.com");
            ({{toString: () => JSON.stringify({{sameOrigin, crossOrigin}})}})
            "#
        );
        let result = evaluate_test_script(&NSString::from_str(&source));
        assert_eq!(
            result,
            serde_json::json!({
                "sameOrigin": {"posts": [], "nativeClosed": 1},
                "crossOrigin": {"posts": ["close"], "nativeClosed": 1},
            })
        );
    }

    struct TestHttpServer {
        base: String,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for TestHttpServer {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Release);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn serve_multi_request_fixture(routes: Vec<(&'static str, String)>) -> TestHttpServer {
        use std::{
            io::{BufRead, BufReader, Write},
            net::{Ipv4Addr, TcpListener},
            sync::{
                atomic::{AtomicBool, Ordering},
                Arc,
            },
        };

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("监听多请求测试页面");
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = stop.clone();
        let routes = Arc::new(routes);
        let handle = std::thread::spawn(move || {
            while !server_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let routes = routes.clone();
                        std::thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                            let mut reader = BufReader::new(&stream);
                            let mut first = String::new();
                            if reader.read_line(&mut first).unwrap_or(0) == 0 {
                                return;
                            }
                            let path = first.split_whitespace().nth(1).unwrap_or("/");
                            let mut line = String::new();
                            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                                if line == "\r\n" || line == "\n" {
                                    break;
                                }
                                line.clear();
                            }
                            let mut stream = stream;
                            if let Some((_, body)) = routes.iter().find(|(route, _)| *route == path)
                            {
                                let _ = write!(
                                    stream,
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                            } else {
                                let _ = write!(
                                    stream,
                                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                );
                            }
                        });
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        TestHttpServer {
            base,
            stop,
            handle: Some(handle),
        }
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn webview_routes_external_target_blank_and_recovers_on_close() {
        let ext_server = serve_multi_request_fixture(vec![(
            "/confirm",
            r#"<!doctype html><title>mail-confirm</title><button id="close" onclick="window.close()">关闭</button>"#
                .into(),
        )]);
        let ext_url = format!("{}/confirm", ext_server.base);
        let entry_html = format!(
            r#"<!doctype html><title>bot-home</title>
               <a id="ext" target="_blank" href="{ext_url}">外链</a>
               <a id="inframe" href="{ext_url}">同页跳转</a>"#
        );
        let home_server = serve_multi_request_fixture(vec![("/agent", entry_html)]);
        let home_url = format!("{}/agent", home_server.base);

        let opened = Rc::new(RefCell::new(Vec::<String>::new()));
        let opened_capture = opened.clone();
        let mtm = MainThreadMarker::new().expect("AppKit 测试必须在主线程运行");
        let window = native_test_window(mtm);
        let content = window.contentView().unwrap();
        let frame = content.bounds();
        let (gpui_view, data_store) = unsafe {
            let view: Retained<MockGpuiView> = msg_send![
                super(MockGpuiView::alloc(mtm).set_ivars(Cell::new(0))),
                initWithFrame: frame
            ];
            (
                view.into_super().into_super().into_super(),
                WKWebsiteDataStore::nonPersistentDataStore(mtm),
            )
        };
        content.addSubview(&gpui_view);
        let web = WebView::from_native_view(
            gpui_view,
            &data_store,
            None,
            None,
            Some(Rc::new(move |url: &str| {
                opened_capture.borrow_mut().push(url.to_owned());
            })),
        )
        .unwrap();
        web.show(Bounds::new(
            gpui_kit::point(px(0.), px(0.)),
            gpui_kit::size(px(frame.size.width as f32), px(frame.size.height as f32)),
        ));
        assert!(web.navigate(&home_url, None, &home_url));
        let native = web.native.borrow();
        let view = &native.as_ref().unwrap().view;
        wait_for_webview_title(view, "bot-home");
        assert!(!web.is_off_entry_origin());

        // 点击跨源 target="_blank" 外链：交由外部浏览器，不劫持当前 Bot 网页。
        evaluate_editor_script(view, "document.getElementById('ext').click(); 'clicked'");
        wait_on_main_run_loop("捕获跨源外链打开浏览器", || {
            (!opened.borrow().is_empty()).then_some(())
        });
        assert_eq!(opened.borrow().as_slice(), &[ext_url.as_str()]);
        assert!(!web.is_off_entry_origin());
        assert_eq!(evaluate_editor_script(view, "document.title"), "bot-home");

        // 若因同页跳转进入跨源页面，点击页面的 window.close() 应自动返回。
        evaluate_editor_script(view, "document.getElementById('inframe').click(); 'nav'");
        wait_for_webview_title(view, "mail-confirm");
        assert!(web.is_off_entry_origin());
        evaluate_editor_script(view, "document.getElementById('close').click(); 'closing'");
        wait_for_webview_title(view, "bot-home");
        assert!(!web.is_off_entry_origin());

        // 再次进入跨源页面并调用 return_home()，应直接回到入口地址。
        evaluate_editor_script(view, "document.getElementById('inframe').click(); 'nav2'");
        wait_for_webview_title(view, "mail-confirm");
        assert!(web.is_off_entry_origin());
        assert!(web.return_home());
        wait_for_webview_title(view, "bot-home");
        assert!(!web.is_off_entry_origin());

        window.close();
        drop(home_server);
        drop(ext_server);
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn hidden_webview_notifies_for_gemini_agent_proactive_bubbles() {
        use gpui_kit::base::async_util::unbounded;
        use std::sync::Arc;
        use tether_bots::{BotAdapter, GeminiBotAdapter, MemorySecretStore};
        use tether_core::{SqliteStore, TetherRuntime};

        const PAGE: &str = r#"<!doctype html><title>gemini-ready</title>
            <main class="chat-app">
                <aside><div aria-busy="true">侧栏加载中</div></aside>
                <div role="log" data-testid="vega-turn-list">
                    <div data-test-id="user-query"><div data-testid="vega-user-bubble">首屏用户消息</div></div>
                    <div data-test-id="model-response" data-testid="vega-assistant-turn-stack" data-turn-status="settled">
                        <div data-testid="vega-bubble-action-row">
                            <div data-testid="vega-response-bubble"><div aria-busy="false">首屏历史回复</div></div>
                            <div data-testid="vega-bubble-action-slot"><button>reply</button><button>more_horiz</button></div>
                        </div>
                    </div>
                </div>
            </main>
            <script>
                function appendUser(text) {
                    const wrap = document.createElement('div');
                    wrap.setAttribute('data-test-id', 'user-query');
                    const bubble = document.createElement('div');
                    bubble.setAttribute('data-testid', 'vega-user-bubble');
                    bubble.textContent = text;
                    wrap.append(bubble);
                    document.querySelector('[data-testid="vega-turn-list"]').append(wrap);
                    return text;
                }
                function appendProactive(text) {
                    const stack = document.createElement('div');
                    stack.setAttribute('data-test-id', 'model-response');
                    stack.setAttribute('data-testid', 'vega-assistant-turn-stack');
                    stack.setAttribute('data-turn-origin', 'proactive');
                    stack.setAttribute('data-turn-status', 'settled');
                    const row = document.createElement('div');
                    row.setAttribute('data-testid', 'vega-bubble-action-row');
                    const bubble = document.createElement('div');
                    bubble.setAttribute('data-testid', 'vega-response-bubble');
                    const content = document.createElement('div');
                    content.setAttribute('aria-busy', 'false');
                    content.textContent = text;
                    bubble.append(content);
                    const actions = document.createElement('div');
                    actions.setAttribute('data-testid', 'vega-bubble-action-slot');
                    actions.innerHTML = '<button>reply</button><button>more_horiz</button>';
                    row.append(bubble, actions);
                    stack.append(row);
                    document.querySelector('[data-testid="vega-turn-list"]').append(stack);
                    return text;
                }
            </script>"#;

        let runtime =
            Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let rule = GeminiBotAdapter::new(runtime, Arc::new(MemorySecretStore::default()))
            .descriptor()
            .web_notification
            .clone();
        assert!(rule.is_some());

        let (url, server) = serve_webview_fixture("/agent", PAGE);
        let (send, receive) = unbounded();
        let (window, _gpui_view, web) = mock_gpui_webview(
            Some(WebNotifications {
                bot_id: "gemini".into(),
                rule,
                send,
                page: RefCell::new(None),
            }),
            false,
        );
        window.makeKeyAndOrderFront(None);
        assert!(web.navigate(&url, None, &url));
        let native = web.native.borrow();
        let view = &*native.as_ref().unwrap().view;
        wait_for_webview_title(view, "gemini-ready");
        server.join().unwrap();

        let assert_quiet_for = |duration| {
            let deadline = Instant::now() + duration;
            wait_on_main_run_loop("Gemini 隐藏网页保持静默", || {
                assert!(
                    matches!(receive.try_recv(), Err(error) if error.is_empty()),
                    "首屏历史和用户消息不应触发通知"
                );
                (Instant::now() >= deadline).then_some(())
            });
        };
        assert_quiet_for(Duration::from_millis(3200));
        assert_eq!(evaluate_editor_script(view, "appendUser('新的用户提问')"), "新的用户提问");
        assert_quiet_for(Duration::from_millis(1800));
        assert_eq!(
            evaluate_editor_script(view, "appendProactive('Gmail 未读邮件已处理完成')"),
            "Gmail 未读邮件已处理完成"
        );
        let mut next_probe = Instant::now() + Duration::from_secs(2);
        let event = wait_on_main_run_loop("Gemini Agent 主动消息通知", || {
            let event = receive.try_recv().ok();
            if event.is_none() && Instant::now() >= next_probe {
                evaluate_editor_script(view, "document.readyState");
                next_probe = Instant::now() + Duration::from_secs(2);
            }
            event
        });
        assert_eq!(event.bot_id, "gemini");
        assert_eq!(event.title, None);
        assert_eq!(event.body.as_deref(), Some("Gmail 未读邮件已处理完成"));
        window.close();
    }

    const PREVIEW_RULE: BotWebPresentation = BotWebPresentation {
        route_prefix: None,
        excluded_routes: std::borrow::Cow::Borrowed(&[]),
        target: std::borrow::Cow::Borrowed(r#"aside[data-name="a\b"]"#),
        content: std::borrow::Cow::Borrowed("main.preview"),
        required: std::borrow::Cow::Borrowed(&[
            std::borrow::Cow::Borrowed(r#"main [contenteditable="true"]"#),
            std::borrow::Cow::Borrowed("#tools > nav"),
        ]),
        flush_overlay: Some(std::borrow::Cow::Borrowed(
            "aside ~ div[aria-hidden='true']",
        )),
        collapse_variable: Some(std::borrow::Cow::Borrowed("--preview-rail")),
    };

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn webkit_anchor_fix_paints_after_preload_and_presentation_toggle() {
        use objc2_app_kit::{NSBitmapImageRep, NSColorSpace, NSImage};

        const PAGE: &str = r#"<!doctype html><title>anchor-ready</title>
            <style>
                body { display: flex; margin: 0; background: white; }
                aside { width: 80px; }
                main { position: relative; flex: 1; }
                #anchor { position: absolute; inset-inline: 0; top: 0; height: 0; pointer-events: none; }
                .portal { display: contents; visibility: visible; }
                .overlay { position: absolute; left: anchor(left); width: anchor-size(width); }
                #fade { top: 0; height: 18px; background: linear-gradient(blue 70%, transparent); }
                #header { top: 24px; display: flex; justify-content: center; }
                #avatar { width: 24px; height: 24px; border-radius: 50%; background: red; }
            </style>
            <aside></aside><main>
                <div id="anchor" aria-hidden="true" style="anchor-name: --test-header"></div>
            </main>
            <div class="portal">
                <div id="fade" class="overlay" style="position-anchor: --test-header"></div>
                <div id="header" class="overlay" style="position-anchor: --test-header"><div id="avatar"></div></div>
            </div>"#;
        const MARKED: &str = "String(document.querySelector('#anchor').hasAttribute('data-tether-webkit-anchor-fix'))";
        let rule = BotWebPresentation {
            target: "aside".into(),
            content: "main".into(),
            required: std::borrow::Cow::Borrowed(&[]),
            flush_overlay: None,
            collapse_variable: None,
            ..PREVIEW_RULE
        };

        for presentation in [None, Some(rule)] {
            let (url, server) = serve_webview_fixture("/anchor", PAGE);
            let (window, _gpui_view, web) = mock_gpui_webview(None, false);
            let native = web.native.borrow();
            let view = &native.as_ref().unwrap().view;
            assert_eq!(view.frame().size, NSSize::ZERO);
            assert!(web.navigate(&url, presentation, &url));
            wait_for_webview_title(view, "anchor-ready");
            server.join().unwrap();
            if evaluate_editor_script(view, "String(CSS.supports('width', 'anchor-size(width)'))")
                == "false"
            {
                println!("当前系统 WebKit 不支持 CSS Anchor Positioning，跳过像素验证");
                window.close();
                return;
            }
            assert_eq!(evaluate_editor_script(view, MARKED), "false");

            window.makeKeyAndOrderFront(None);
            web.show(Bounds::new(
                gpui_kit::point(px(0.), px(0.)),
                gpui_kit::size(px(320.), px(200.)),
            ));
            let assert_painted = |left: isize| {
                let layout = r#"
                    JSON.stringify(['#anchor', '#fade', '#header'].map((selector) => {
                        const {left, width, height} = document.querySelector(selector).getBoundingClientRect();
                        return [left, width, height];
                    }))
                "#;
                let width = 320 - left;
                let expected =
                    format!("[[{left},{width},1],[{left},{width},18],[{left},{width},24]]");
                wait_on_main_run_loop("锚点与覆盖层布局", || {
                    (evaluate_editor_script(view, layout) == expected).then_some(())
                });
                assert_eq!(evaluate_editor_script(view, MARKED), "true");

                let result = Rc::new(Cell::new(None));
                let done = Rc::clone(&result);
                let completion = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
                    // SAFETY: WebKit 在回调期间借出图像或错误。
                    let bitmap = unsafe { image.as_ref() }
                        .and_then(NSImage::TIFFRepresentation)
                        .and_then(|data| NSBitmapImageRep::imageRepWithData(&data));
                    done.set(Some(bitmap.ok_or_else(|| {
                        format!("截图失败：{:?}", unsafe { error.as_ref() })
                    })));
                });
                // SAFETY: 在主线程为当前 WebView 请求截图。
                unsafe { view.takeSnapshotWithConfiguration_completionHandler(None, &completion) };
                let bitmap = wait_on_main_run_loop("网页快照", || result.take()).unwrap();
                let pixel = |x, y| {
                    bitmap
                        .colorAtX_y(x * bitmap.pixelsWide() / 320, y * bitmap.pixelsHigh() / 200)
                        .unwrap()
                        .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
                        .unwrap()
                };
                let center = left + width / 2;
                let avatar = pixel(center, 36);
                assert!(
                    avatar.redComponent() > 0.9 && avatar.blueComponent() < 0.1,
                    "头像像素为 {avatar:?}"
                );
                let fade = pixel(center, 6);
                assert!(
                    fade.blueComponent() > 0.9 && fade.redComponent() < 0.1,
                    "渐隐层像素为 {fade:?}"
                );
            };

            if web.presentation_enabled() == Some(true) {
                assert_painted(0);
                web.toggle_presentation();
            }
            assert_painted(80);
            window.close();
        }
    }

    #[test]
    fn presentation_script_injects_url_and_selectors_as_json() {
        let url = "http://127.0.0.1:8123/preview?value=\"a\\b\"\n#tools";
        let script = build_presentation_script(url, &PREVIEW_RULE, false, false);
        assert!(!script.contains("get enabled()"));
        let (_, arguments) = script.rsplit_once("\n})(").unwrap();
        let arguments = arguments.strip_suffix(");").unwrap();
        let config: serde_json::Value = serde_json::from_str(&format!("[{arguments}]")).unwrap();
        assert_eq!(
            config,
            serde_json::json!([
                url,
                {
                    "routePrefix": null,
                    "excludedRoutes": [],
                    "target": r#"aside[data-name="a\b"]"#,
                    "content": "main.preview",
                    "required": [r#"main [contenteditable="true"]"#, "#tools > nav"],
                    "flushOverlay": "aside ~ div[aria-hidden='true']",
                    "collapseVariable": "--preview-rail",
                },
                false,
            ])
        );
    }

    const DOM_COUNTERS: &str = r#"
        let counts;
        function takeCounts() {
            const previous = counts;
            counts = {document: 0, subtree: 0, visited: 0, rects: 0, styles: 0, bounds: 0};
            return previous;
        }
        takeCounts();
    "#;

    #[test]
    fn webkit_anchor_fix_marks_only_empty_noninteractive_zero_height_anchors() {
        let source = NSString::from_str(&format!(
            r#"
            function run(protocol) {{
                {DOM_COUNTERS}
                const location = {{protocol}};
                const globalThis = {{}};
                const CSS = {{supports: () => true}};
                const tasks = [];
                const events = {{}};
                const window = {{addEventListener(name, callback) {{ events[name] = callback; }}}};
                function setTimeout(callback, delay) {{ tasks.push({{callback, delay}}); return tasks.at(-1); }}
                function clearTimeout(task) {{ tasks.splice(tasks.indexOf(task), 1); }}
                function queueMicrotask(callback) {{ setTimeout(callback, 0); }}
                let mutate, observers = 0, activeObservers = 0, sheets = 0, wrote = false;
                class MutationObserver {{
                    constructor(callback) {{ mutate = callback; observers++; }}
                    observe() {{ activeObservers++; }}
                    disconnect() {{ if (activeObservers > 0) activeObservers--; }}
                }}
                function anchor(overrides = {{}}) {{
                    return Object.assign({{
                        anchorName: '--header', pointerEvents: 'none', position: 'absolute',
                        display: 'block', visibility: 'visible', children: [], textContent: ' ',
                        width: 100, height: 0, marked: false,
                        hasAttribute() {{ return this.marked; }},
                        isConnected: true,
                        matches() {{ return true; }},
                        querySelectorAll() {{ counts.subtree++; counts.visited += this.children.length; return []; }},
                        setAttribute() {{ wrote = true; this.marked = true; }},
                        removeAttribute() {{ wrote = true; this.marked = false; }},
                        getClientRects() {{ counts.rects++; return []; }},
                        getBoundingClientRect() {{
                            if (wrote) throw new Error("写入后又读取锚点尺寸");
                            counts.bounds++;
                            return {{width: this.width, height: this.marked ? 1 : this.height}};
                        }},
                    }}, overrides);
                }}
                const target = anchor();
                const resized = anchor({{width: 0, position: 'fixed'}});
                const elements = [target, resized, anchor({{height: 5}}), anchor({{textContent: '名称'}}),
                    anchor({{children: [{{}}]}}), anchor({{pointerEvents: 'auto'}}),
                    anchor({{position: 'relative'}}), anchor({{visibility: 'hidden'}}),
                    anchor({{display: 'none'}}), anchor({{anchorName: 'none'}})];
                const document = {{
                    head: {{append(style) {{ wrote = true; style.isConnected = true; sheets++; }}}},
                    createElement() {{ return {{}}; }},
                    querySelectorAll() {{ counts.document++; counts.visited += elements.length; return elements; }},
                    addEventListener: window.addEventListener,
                }};
                const getComputedStyle = element => {{
                    if (!element.isConnected || wrote) throw new Error("读取断连锚点或写入后读取样式");
                    counts.styles++;
                    return element;
                }};
                function flush() {{
                    wrote = false;
                    if (tasks.length !== 1) throw new Error('预期合并为一次扫描');
                    while (tasks.length) tasks.shift().callback();
                    return elements.filter(element => element.marked).length;
                }}
                {WEBKIT_ANCHOR_FIX}
                {WEBKIT_ANCHOR_FIX}
                if (protocol === 'data:') return {{observers, sheets, tasks: tasks.length}};
                const initial = flush();
                takeCounts();
                const unrelated = anchor({{matches: () => false}});
                for (let i = 0; i < 100; i++) mutate([{{type: "attributes", target: unrelated}}]);
                const stable = flush();
                const local = takeCounts();
                resized.width = 100;
                resized.parentElement = unrelated;
                mutate([{{type: "attributes", target: unrelated}}]);
                const revealed = flush();
                target.isConnected = false;
                mutate([{{type: "childList", target: unrelated, addedNodes: []}}]);
                flush();
                target.isConnected = true;
                takeCounts();
                mutate([]);
                flush();
                const retained = takeCounts().styles;
                events.resize();
                const afterResize = flush();
                target.anchorName = 'none';
                resized.textContent = '名称';
                document.hidden = true;
                mutate();
                events.visibilitychange();
                if (tasks.length !== 0 || activeObservers !== 0) throw new Error("隐藏网页不应排队扫描或保持观察器");
                document.hidden = false;
                events.visibilitychange();
                if (activeObservers !== 1) throw new Error("恢复可见后应重连观察器");
                const cleaned = flush();
                return {{initial, stable, local, revealed, retained, afterResize, cleaned, observers, sheets}};
            }}
            JSON.stringify([run('https:'), run('data:')]);
            "#
        ));
        assert_eq!(
            evaluate_test_script(&source),
            serde_json::json!([
                {"initial": 1, "stable": 1, "revealed": 2, "retained": 1, "afterResize": 2,
                 "cleaned": 0, "observers": 1, "sheets": 1,
                 "local": {"document": 0, "subtree": 0, "visited": 0, "rects": 0, "styles": 1, "bounds": 0}},
                {"observers": 0, "sheets": 0, "tasks": 0},
            ])
        );
    }

    #[test]
    fn presentation_script_collapses_the_rail_only_on_matching_routes_and_layouts() {
        let rule = BotWebPresentation {
            route_prefix: Some(std::borrow::Cow::Borrowed("/dots/")),
            excluded_routes: std::borrow::Cow::Borrowed(&[std::borrow::Cow::Borrowed(
                "/dots/settings",
            )]),
            target: std::borrow::Cow::Borrowed("aside"),
            content: std::borrow::Cow::Borrowed("main"),
            required: std::borrow::Cow::Borrowed(&[std::borrow::Cow::Borrowed("nav")]),
            flush_overlay: Some(std::borrow::Cow::Borrowed(".overlay")),
            collapse_variable: Some(std::borrow::Cow::Borrowed(
                "--app-shell-navigation-rail-width",
            )),
        };
        let url = "https://example.com/dots/home/";
        let start = build_presentation_script(url, &rule, true, false);
        let disable = build_presentation_script(url, &rule, false, false);
        let source = NSString::from_str(&format!(
            r#"
            {DOM_COUNTERS}
            const origin = "https://example.com";
            class URL {{
                constructor(url) {{
                    [this.origin, this.pathname] = /^(https:\/\/[^/]+)(\/.*)$/.exec(url).slice(1);
                }}
            }}
            const location = {{origin, pathname: "/dots/home"}};
            const events = {{}};
            let pollRoute;
            const window = {{addEventListener(name, callback) {{ events[name] = callback; }},
                setInterval(callback) {{ pollRoute = callback; return 1; }},
                clearInterval() {{ pollRoute = null; }}}};
            const microtasks = [];
            function setTimeout(callback, delay) {{ microtasks.push({{callback, delay}}); return microtasks.at(-1); }}
            function clearTimeout(task) {{ microtasks.splice(microtasks.indexOf(task), 1); }}
            function queueMicrotask(callback) {{ setTimeout(callback, 0); }}
            let mutate, options, observing = false;
            class MutationObserver {{
                constructor(callback) {{ mutate = callback; }}
                observe(node, settings) {{ options = settings; observing = true; }}
                disconnect() {{ observing = false; }}
            }}
            function element(tag = "div") {{
                return {{
                    nodeType: 1, isConnected: true, childElementCount: 0,
                    markers: new Set(),
                    contains(node) {{ return node === this || node.parentElement === this; }},
                    matches(selector) {{ return selector.split(", ").includes(tag); }},
                    closest() {{ return null; }},
                    querySelector() {{ counts.subtree++; counts.visited += this.childElementCount; return null; }},
                    getClientRects() {{ counts.rects++; return []; }},
                    getBoundingClientRect() {{ counts.bounds++; return {{}}; }},
                    hasAttribute(name) {{ return this.markers.has(name); }},
                    toggleAttribute(name, enabled) {{
                        if (enabled) this.markers.add(name);
                        else this.markers.delete(name);
                    }},
                    removeAttribute(name) {{ this.markers.delete(name); }}
                }};
            }}
            const parent = element();
            const panel = Object.assign(element(), {{
                parentElement: parent,
                closest: (selector) => dialog === selector && dialogLocation === "ancestor" ? {{}} : null,
                querySelector(selector) {{
                    counts.subtree++;
                    counts.visited++;
                    return dialog === selector && dialogLocation === "child" ? {{}} : null;
                }}
            }});
            const overlay = Object.assign(element(), {{
                parentElement: parent, children: [], getAttribute: () => "true"
            }});
            const main = element("main");
            const matches = new Map([["aside", [panel]], ["main", [main]],
                ["nav", [element("nav")]], [".overlay", [overlay]]]);
            let dialog = null, dialogLocation, stylesheet, scans = 0;
            const document = {{
                head: null,
                documentElement: {{append(style) {{ style.isConnected = true; stylesheet = style; }}}},
                createElement() {{ return {{isConnected: false}}; }},
                querySelectorAll(selector) {{
                    scans++; counts.document++;
                    const nodes = matches.get(selector) ?? [];
                    counts.visited += nodes.length;
                    return nodes;
                }},
                querySelector(selector) {{ return dialog === selector ? {{}} : null; }},
                addEventListener: window.addEventListener
            }};
            function getComputedStyle() {{
                counts.styles++;
                return {{position: "absolute", pointerEvents: "none"}};
            }}
            function flush() {{
                if (microtasks.length !== 1) throw new Error("页面变更应合并为一次微任务");
                while (microtasks.length) microtasks.shift().callback();
                return panel.markers.has("data-tether-page-hidden");
            }}
            function update(pathname, currentOrigin = origin) {{
                Object.assign(location, {{pathname, origin: currentOrigin}});
                mutate([{{type: "attributes", target: parent}}]);
                mutate([{{type: "attributes", target: parent}}]);
                return flush();
            }}

            {start}
            const initial = [
                flush(),
                parent.markers.has("data-tether-page-collapsed"),
                overlay.markers.has("data-tether-page-flushed")
            ];
            const stream = Object.assign(element(), {{parentElement: main}});
            const append = (target, node) => mutate([{{
                type: "childList", target, addedNodes: [node], removedNodes: []
            }}]);
            takeCounts();
            for (let i = 0; i < 100; i++) {{
                append(stream, {{nodeType: 3}});
                append(main, stream);
                mutate([{{type: "attributes", target: stream, attributeName: "class"}}]);
            }}
            if (microtasks.length) throw new Error("正文流式更新不应触发侧栏扫描");
            const streaming = takeCounts();
            const extra = element("nav");
            matches.get("nav").push(extra);
            append(main, extra);
            const duplicateInMain = flush();
            matches.get("nav").pop();
            update("/dots/home");
            overlay.children.push(element());
            append(overlay, overlay.children[0]);
            flush();
            const invalidOverlay = overlay.markers.size;
            overlay.children.pop();
            update("/dots/home");
            const routes = ["/dots/home/", "/dots/chat/123", "/login",
                "/dots/settings/profile", "/dots-other/home"].map((path) => update(path));
            const crossOrigin = update("/dots/home", "https://other.example.com");
            matches.get("nav").push(element());
            const duplicate = update("/dots/home");
            matches.get("nav").pop();
            dialog = '[role="dialog"], [role="alertdialog"]';
            dialogLocation = "portal";
            const portal = update("/dots/home");
            dialogLocation = "ancestor";
            const ancestorDialog = update("/dots/home");
            dialogLocation = "child";
            append(panel, element('[role="alertdialog"]'));
            const childDialog = flush();
            dialog = null;
            const recovered = update("/dots/home");
            const beforeIdle = scans;
            pollRoute();
            pollRoute();
            if (microtasks.length !== 0 || scans !== beforeIdle) throw new Error("空闲时不应重扫");
            document.hidden = true;
            location.pathname = "/login";
            events.visibilitychange();
            if (observing || pollRoute || microtasks.length) throw new Error("隐藏网页应断开观察器并暂停路由轮询");
            mutate();
            if (microtasks.length !== 0 || scans !== beforeIdle) throw new Error("隐藏网页不应重扫");
            document.hidden = false;
            events.visibilitychange();
            if (!observing || !pollRoute) throw new Error("恢复可见后应重连观察器并恢复路由轮询");
            const afterVisibility = flush();
            location.pathname = "/dots/home";
            pollRoute();
            const routeWithoutMutation = flush();
            append(parent, element());
            {disable}
            const disabled = panel.markers.has("data-tether-page-hidden");
            const restored = parent.markers.size === 0 && overlay.markers.size === 0;
            if (observing || pollRoute || microtasks.length) throw new Error("关闭精简后仍有观察器或定时器");
            takeCounts();
            append(parent, element());
            events.resize();
            events.visibilitychange();
            if (microtasks.length) throw new Error("关闭精简后不应触发扫描");
            const off = takeCounts();
            {start}
            const reenabled = observing && !!pollRoute && flush();
            JSON.stringify({{initial, routes, crossOrigin, duplicate, portal, ancestorDialog,
                childDialog, recovered, disabled, afterVisibility, routeWithoutMutation,
                attributes: options.attributeFilter, css: stylesheet.textContent,
                streaming, duplicateInMain, invalidOverlay, restored, off, reenabled}});
            "#
        ));

        let json = evaluate_test_script(&source);
        assert_eq!(json["initial"], serde_json::json!([true, true, true]));
        assert_eq!(
            json["routes"],
            serde_json::json!([true, true, false, false, false])
        );
        for check in [
            "crossOrigin",
            "duplicate",
            "duplicateInMain",
            "ancestorDialog",
            "childDialog",
            "disabled",
            "afterVisibility",
        ] {
            assert_eq!(json[check], false, "{check}");
        }
        assert_eq!(json["portal"], true);
        assert_eq!(json["recovered"], true);
        assert_eq!(json["routeWithoutMutation"], true);
        assert_eq!(json["restored"], true);
        assert_eq!(json["reenabled"], true);
        assert_eq!(json["invalidOverlay"], 0);
        for phase in ["streaming", "off"] {
            assert_eq!(
                json[phase],
                serde_json::json!({"document": 0, "subtree": 0, "visited": 0,
                    "rects": 0, "styles": 0, "bounds": 0}),
                "{phase}"
            );
        }
        assert_eq!(
            json["attributes"],
            serde_json::json!(["role", "aria-hidden", "class", "style", "id"])
        );
        let css = json["css"].as_str().unwrap();
        assert!(css.contains("--app-shell-navigation-rail-width: 0px !important;"));
        assert!(!css.contains(r"\-\-"));
    }

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn presentation_script_collapses_and_restores_the_dot_shell() {
        use tether_bots::{BotAdapter, DotBotAdapter};
        use tether_core::{SqliteStore, TetherRuntime};

        const PAGE: &str = r#"<!doctype html><title>dot-shell-ready</title>
            <style>
                [data-app-shell-frame] {
                    --app-shell-animated-left-panel-width: 340px;
                    --app-shell-left-panel-width: var(--app-shell-animated-left-panel-width);
                    width: 900px;
                }
                [data-app-shell-workspace], .shell-header-controls { display: flex; }
                .shell-header-controls { padding-left: 16px; }
                .app-shell-left-panel { width: var(--app-shell-left-panel-width); }
                main { flex: 1; }
            </style>
            <div data-app-shell-frame="true">
                <div data-app-shell-workspace="true">
                    <aside class="app-shell-left-panel">
                        <div id="app-shell-sidebar"><div>
                            <nav data-app-navigation-rail="true"><div class="sidebar-navigation"></div></nav>
                            <div class="flex min-h-0 min-w-0 flex-1">
                                <nav class="sidebar-navigation" role="navigation"></nav>
                            </div>
                        </div></div>
                    </aside>
                    <main data-app-shell-main-surface>
                        <header class="shell-header-controls">
                            <div style="width: var(--app-shell-left-panel-width);"></div>
                            <button>操作</button>
                        </header>
                    </main>
                </div>
            </div>"#;
        const LAYOUT: &str = r#"
            JSON.stringify([
                document.querySelector('aside').getBoundingClientRect().width,
                document.querySelector('main').getBoundingClientRect().width,
                document.querySelector('header > button').getBoundingClientRect().left -
                    document.querySelector('header').getBoundingClientRect().left,
            ])
        "#;

        let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
        let adapter = DotBotAdapter::new(std::sync::Arc::new(runtime));
        let rule = adapter.descriptor().web_presentation.as_ref().unwrap();
        let url = "https://example.com/dots/home";
        let (window, _gpui_view, web) = mock_gpui_webview(None, true);
        let native = web.native.borrow();
        let view = &native.as_ref().unwrap().view;
        // SAFETY: 在主线程向非持久化 WebView 加载测试页面。
        unsafe {
            view.loadHTMLString_baseURL(&NSString::from_str(PAGE), navigation_url(url).as_deref());
        }
        wait_for_webview_title(view, "dot-shell-ready");
        assert_eq!(evaluate_editor_script(view, LAYOUT), "[340,560,356]");

        for (enabled, expected) in [(true, "[0,900,16]"), (false, "[340,560,356]")] {
            let script = build_presentation_script(url, rule, enabled, false);
            evaluate_editor_script(view, &format!("{script}\n'scheduled'"));
            assert_eq!(evaluate_editor_script(view, LAYOUT), expected);
        }

        evaluate_editor_script(
            view,
            "document.querySelector('nav[role]').remove(); 'closed'",
        );
        let script = build_presentation_script(url, rule, true, false);
        evaluate_editor_script(view, &format!("{script}\n'scheduled'"));
        assert_eq!(evaluate_editor_script(view, LAYOUT), "[0,900,16]");
        window.close();
    }

    #[test]
    fn diagnostic_script_reports_structure_without_message_text_and_resamples_after_navigation() {
        let diagnostics = build_diagnostic_script(
            Some(&PagePresentation {
                expected_url: "https://example.com/preview/home".into(),
                rule: BotWebPresentation {
                    route_prefix: Some(std::borrow::Cow::Borrowed("/preview/")),
                    excluded_routes: std::borrow::Cow::Borrowed(&[std::borrow::Cow::Borrowed(
                        "/preview/settings",
                    )]),
                    target: std::borrow::Cow::Borrowed("aside"),
                    content: std::borrow::Cow::Borrowed("main"),
                    required: std::borrow::Cow::Borrowed(&[
                        std::borrow::Cow::Borrowed("nav"),
                        std::borrow::Cow::Borrowed("footer"),
                    ]),
                    flush_overlay: Some(std::borrow::Cow::Borrowed(".overlay")),
                    ..PREVIEW_RULE
                },
                enabled: true,
            }),
            None,
        );
        let source = NSString::from_str(&format!(
            r##"
            const location = {{protocol: "https:", origin: "https://example.com",
                href: "https://example.com/preview/home/?secret#fragment",
                pathname: "/preview/home/", search: "?secret", hash: "#fragment"}};
            class URL {{
                constructor() {{
                    this.origin = location.origin;
                    this.pathname = "/preview/home";
                }}
            }}
            function box(localName, id, left, width, height, parentElement = null) {{
                return {{localName, id, parentElement,
                    getAttribute: (name) => ({{class: id + "-class", role: "region", "aria-label": "导航"}})[name],
                    getBoundingClientRect: () => ({{left, top: 0, width, height}})
                }};
            }}
            const body = box("body", "root", 0, 1000, 600);
            const panel = Object.assign(box("aside", "rail", 0, 64, 600, body), {{
                hasAttribute: () => state.enabled,
                closest: () => null,
                querySelectorAll: () => []
            }});
            const main = box("main", "thread", 64, 900, 600, body);
            const thread = box("div", "composer-container", 500, 400, 400, main);
            const wrapper = box("div", "composer-wrapper", 500, 400, 40, thread);
            const editor = box("div", "composer", 500, 400, 40, wrapper);
            const privateText = "不应出现在诊断报告";
            const message = Object.assign(box("article", "reply", 64, 220, 40, main), {{
                matches: () => true,
                closest: () => null,
                querySelector: () => null,
                textContent: privateText,
                getAttribute: (name) => ({{class: "bubble", role: "listitem",
                    "data-testid": "reply", "data-author-role": "assistant"}})[name] ?? null,
                getBoundingClientRect: () => ({{left: 64, right: 284, top: 30, width: 220, height: 40}})
            }});
            const rails = Array.from({{length: 21}}, (_, i) => box("div", String(i), 0, 36, 300, body));
            const matches = new Map([["aside", [panel]], ["main", [main]], ["nav", [panel]],
                ["body *", [panel, main, thread, wrapper, editor, ...rails]],
                ["main, [contenteditable='true']", [main, editor]],
                ["main *", [message]],
                ['[role="dialog"], [role="alertdialog"]', [{{}}]]]);
            const document = {{body, querySelectorAll: (selector) => matches.get(selector) ?? []}};
            const state = {{enabled: true}};
            const getComputedStyle = () => ({{display: state.enabled ? "none" : "block"}});
            const reports = [], timers = [];
            const window = {{__tetherPagePresentation: state,
                webkit: {{messageHandlers: {{tetherDiag: {{postMessage: (report) => reports.push(JSON.parse(report))}}}}}}}};
            function setTimeout(callback, delay) {{ timers.push({{delay, callback}}); }}
            let checkRoute;
            function setInterval(callback) {{ checkRoute = callback; }}
            {diagnostics}
            timers[0].callback();
            timers[1].callback();
            state.enabled = false;
            location.href = "https://example.com/preview/settings/account?another-secret";
            location.pathname = "/preview/settings/account";
            checkRoute();
            checkRoute();
            timers[2].callback();
            location.protocol = "data:";
            {diagnostics}
            JSON.stringify({{delays: timers.map((timer) => timer.delay), reports,
                leaked: JSON.stringify(reports).includes(privateText) || JSON.stringify(reports).includes("secret")}});
            "##
        ));
        let json = evaluate_test_script(&source);
        assert_eq!(json["delays"], serde_json::json!([3000, 6000, 3000]));
        assert_eq!(json["leaked"], false);
        let reports = json["reports"].as_array().unwrap();
        assert_eq!(reports[0].as_array().unwrap().len(), 1);
        assert_eq!(reports[1].as_array().unwrap().len(), 2);
        let first = &reports[0][0];
        assert_eq!(first, &reports[1][0]);
        assert_eq!(first["origin"], "https://example.com");
        assert_eq!(first["pathname"], "/preview/home/");
        assert_eq!(
            first["counts"],
            serde_json::json!({
                "target": 1, "content": 1, "required": [
                    {"selector": "nav", "count": 1}, {"selector": "footer", "count": 0}
                ], "flushOverlay": 0, "panelDialog": 0, "docDialog": 1
            })
        );
        assert_eq!(first["enabled"], true);
        assert_eq!(first["routeMatched"], true);
        assert_eq!(first["excludedMatched"], false);
        assert_eq!(
            first["applied"],
            serde_json::json!({"hidden": true, "display": "none"})
        );
        assert_eq!(first["leftShellCandidates"].as_array().unwrap().len(), 20);
        assert_eq!(
            first["leftShellCandidates"][0],
            serde_json::json!({
                "tag": "aside", "id": "rail", "className": "rail-class", "role": "region",
                "ariaLabel": "导航", "left": 0, "top": 0, "width": 64, "height": 600,
                "parentTag": "body", "parentId": "root", "parentClass": "root-class"
            })
        );
        assert_eq!(first["mainCandidates"].as_array().unwrap().len(), 2);
        assert_eq!(first["mainCandidates"][0]["id"], "thread");
        assert_eq!(first["mainCandidates"][1]["id"], "composer-container");
        assert_eq!(
            first["messageCandidates"],
            serde_json::json!([{
                "tag": "article", "id": "reply", "className": "bubble", "role": "listitem",
                "testId": "reply", "authorRole": "assistant", "left": 64, "right": 284,
                "top": 30, "width": 220, "height": 40, "textLength": 9
            }])
        );
        assert_eq!(reports[2].as_array().unwrap().len(), 2);
        let second = &reports[2][1];
        assert_eq!(second["pathname"], "/preview/settings/account");
        assert_eq!(second["enabled"], false);
        assert_eq!(second["excludedMatched"], true);
        assert_eq!(
            second["applied"],
            serde_json::json!({"hidden": false, "display": "block"})
        );
    }

    pub(crate) fn evaluate_test_script(source: &NSString) -> serde_json::Value {
        // SAFETY: 使用 JavaScriptCore 的独立上下文执行脚本，不访问 AppKit 或 WebKit 视图。
        unsafe {
            let context: Retained<NSObject> = msg_send![objc2::class!(JSContext), new];
            let value: Retained<NSObject> = msg_send![&context, evaluateScript: source];
            let exception: Option<Retained<NSObject>> = msg_send![&context, exception];
            assert!(exception.is_none(), "{exception:?}");
            let json: Retained<NSString> = msg_send![&value, toString];
            serde_json::from_str(&json.to_string()).unwrap()
        }
    }

    #[test]
    fn web_notification_bridge_grants_and_forwards_only_on_the_expected_origin() {
        let origin = Url::parse("https://example.com/chat").unwrap().origin();
        let script = build_notification_script(&origin, NotificationSignal::WebNotification, None);
        let source = format!(
            r#"
            class EventTarget {{}}
            class NativeNotification {{ static permission = "default"; }}
            function visit(origin) {{
                const location = {{origin}};
                const replies = [];
                const window = {{
                    Notification: NativeNotification,
                    webkit: {{messageHandlers: {{tetherNotify: {{
                        postMessage: (json) => replies.push(JSON.parse(json)),
                    }}}}}},
                }};
                {script}
                const info = {{permission: window.Notification.permission, replies}};
                if (window.Notification !== NativeNotification) {{
                    window.Notification.requestPermission().then(value => info.requested = value);
                }}
                new window.Notification("回复就绪", {{body: "任务已完成"}});
                return info;
            }}
            const sameOrigin = visit("https://example.com");
            const crossOrigin = visit("https://example.com:8080");
            ({{toString: () => JSON.stringify({{sameOrigin, crossOrigin}})}})
        "#
        );
        let result = evaluate_test_script(&NSString::from_str(&source));
        assert_eq!(
            result,
            serde_json::json!({
                "sameOrigin": {
                    "permission": "granted",
                    "requested": "granted",
                    "replies": [{ "kind": "web_notification", "title": "回复就绪", "body": "任务已完成" }],
                },
                "crossOrigin": { "permission": "default", "replies": [] },
            })
        );
    }

    #[test]
    fn observer_waits_for_a_stable_turn_on_the_current_route() {
        let origin = Url::parse("https://example.com/chat").unwrap().origin();
        let script = build_notification_script(
            &origin,
            NotificationSignal::TurnCompleted,
            Some(BotWebNotification {
                busy_selectors: std::borrow::Cow::Borrowed(&[std::borrow::Cow::Borrowed(
                    ".generating",
                )]),
                latest_message_selectors: std::borrow::Cow::Borrowed(&[
                    std::borrow::Cow::Borrowed(".reply"),
                ]),
                incoming_message_selectors: std::borrow::Cow::Borrowed(&[]),
                outgoing_message_selectors: std::borrow::Cow::Borrowed(&[]),
                message_container_selectors: std::borrow::Cow::Borrowed(&[]),
            }),
        );
        let source = format!(
            r#"
            const posts = [];
            const location = {{origin: "https://example.com", href: "https://example.com/chat/1"}};
            const tetherNotify = {{postMessage: (json) => posts.push(JSON.parse(json))}};
            const window = {{webkit: {{messageHandlers: {{tetherNotify}}}}}};
            let time = 0, busy = true, visible = true;
            const performance = {{now: () => time}};
            const busyElement = {{getClientRects: () => visible ? [1] : []}};
            const reply = {{getClientRects: () => [1], innerText: "  已完成\n\n这轮回复  "}};
            const document = {{documentElement: {{}}, querySelectorAll: (selector) => {{
                if (selector.includes(".generating")) return busy ? [busyElement] : [];
                return selector === ".reply" ? [reply] : [];
            }}}};
            const getComputedStyle = () => ({{visibility: "visible", opacity: "1"}});
            let mutations;
            const timers = new Set();
            class MutationObserver {{
                constructor(callback) {{ mutations = callback; }}
                observe() {{}}
            }}
            const setTimeout = (callback) => {{ timers.add(callback); return callback; }};
            const clearTimeout = (callback) => timers.delete(callback);
            {script}
            {script}
            const initialTimers = timers.size;
            function tick(at, generating = busy, shown = true) {{
                time = at;
                busy = generating;
                visible = shown;
                mutations([]);
                const [callback] = timers;
                timers.delete(callback);
                callback();
            }}
            tick(1000);
            tick(1250, false);
            tick(3000);
            tick(3050, true, false);
            tick(4300, true, false);
            tick(4500, true);
            tick(5499, false);
            tick(7100);
            const early = posts.length;
            tick(7200, true);
            tick(8200);
            tick(8250, false);
            tick(9700, true);
            tick(9900, false);
            tick(11399);
            const beforeIdle = posts.length;
            tick(11400);
            tick(12000);
            tick(12500, true);
            tick(13700);
            tick(13800, false);
            location.href = "https://example.com/chat/2";
            tick(14500);
            tick(14750, true);
            tick(16000, false);
            tick(19000);
            JSON.stringify({{early, beforeIdle, posts, initialTimers}})
        "#
        );
        let result = evaluate_test_script(&NSString::from_str(&source));
        assert_eq!(
            result,
            serde_json::json!({
                "early": 0, "beforeIdle": 0, "initialTimers": 1,
                "posts": [{"kind": "turn_completed", "title": null, "body": "已完成 这轮回复"}],
            })
        );
    }

    fn run_im_observer_test(scenario: &str) -> serde_json::Value {
        let fixture = r#"
            const posts = [], listeners = new Map(), scanTimes = [], delays = [];
            const location = {origin: "https://example.com", href: "https://example.com/chat/1"};
            const tetherNotify = {postMessage: (json) => posts.push(JSON.parse(json))};
            const window = {webkit: {messageHandlers: {tetherNotify}}};
            let time = 0, generating = false, timer, mutations;
            const performance = {now: () => time};
            const getComputedStyle = (element) => {
                counts.styles++;
                return {visibility: "visible", opacity: "1", ...element.style};
            };
            const setTimeout = (callback, delay) => {
                if (timer) throw new Error("观察器应共用单个定时器");
                delays.push(delay);
                timer = {callback, at: time + delay};
                return timer;
            };
            const clearTimeout = (handle) => {
                if (timer !== handle) throw new Error("预期取消唯一的待执行定时器");
                timer = null;
            };
            class MutationObserver {
                constructor(callback) { mutations = callback; }
                observe(target, config) {
                    if (target === root) {
                        if (!config.characterData) throw new Error("需要观察正文更新");
                        if (config.attributeFilter?.includes("style")) {
                            throw new Error("全局观察器不应监听高频 style 属性");
                        }
                    } else if (config.subtree) {
                        throw new Error("局部 style 观察器不应开启 subtree");
                    }
                }
                disconnect() {}
            }
            class Element {
                constructor(tag, text = null, left = 0, width = 1000, selectors = []) {
                    this.nodeType = 1;
                    this.childNodes = [];
                    this.parentElement = null;
                    this.selectors = [tag, ...selectors];
                    this.rect = {left, right: left + width, width};
                    if (text !== null) this.childNodes.push({nodeType: 3, nodeValue: text, parentElement: this});
                }
                get children() { return this.childNodes.filter((node) => node.nodeType === 1); }
                get isConnected() { return root.contains(this); }
                add(element, before = false) {
                    element.parentElement = this;
                    if (before) this.childNodes.unshift(element);
                    else this.childNodes.push(element);
                    return element;
                }
                getClientRects() { counts.rects++; return this.hidden ? [] : [this.rect]; }
                getBoundingClientRect() { counts.bounds++; return this.rect; }
                matches(selector) {
                    return selector.split(",").some((part) => this.selectors.includes(part.trim().replace(/'/g, '"')));
                }
                closest(selector) {
                    return this.matches(selector) ? this : (this.parentElement?.closest(selector) ?? null);
                }
                contains(other) {
                    return this === other || (other.parentElement ? this.contains(other.parentElement) : false);
                }
                querySelectorAll(selector) {
                    counts.subtree++;
                    return this.descendants(selector);
                }
                descendants(selector) {
                    counts.visited += this.children.length;
                    return this.children.flatMap((child) => [
                        ...(selector === "*" || child.matches(selector) ? [child] : []),
                        ...child.descendants(selector),
                    ]);
                }
                querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
                compareDocumentPosition(other) {
                    if (this === other) return 0;
                    if (this.contains(other)) return 4 | 16;
                    if (other.contains(this)) return 2 | 8;
                    const order = root.descendants("*");
                    if (!order.includes(this) || !order.includes(other)) return 1;
                    return order.indexOf(this) < order.indexOf(other) ? 4 : 2;
                }
            }
            const root = new Element("html");
            const main = root.add(new Element("main", null, 0, 1000, [".thread"]));
            const stop = new Element("button");
            const document = {
                documentElement: root,
                hidden: true,
                querySelectorAll: (selector) => {
                    counts.document++;
                    if (!selector.includes(".generating")) return root.descendants(selector);
                    scanTimes.push(time);
                    return generating ? [stop] : [];
                },
                addEventListener: (name, callback) => listeners.set(name, callback),
            };
            function tick(at) {
                if (at < time) throw new Error("时钟不能倒退");
                while (timer?.at <= at) {
                    time = timer.at;
                    const {callback} = timer;
                    timer = null;
                    callback();
                }
                time = at;
            }
            function mount(at, element, parent = main, before = false) {
                tick(at);
                parent.add(element, before);
                mutations([{type: "childList", target: parent, addedNodes: [element]}]);
                return element;
            }
            function edit(at, element, text) {
                tick(at);
                const node = element.childNodes[0];
                node.nodeValue = text;
                mutations([{type: "characterData", target: node}]);
            }
            const assistant = (text) => new Element("div", text, 0, 250, ['[data-role="assistant"]', ".reply"]);
            const bubble = (text, left = 0) => new Element("div", text, left, 250, [".bubble"]);
        "#;
        let origin = Url::parse("https://example.com/chat").unwrap().origin();
        let script = build_notification_script(
            &origin,
            NotificationSignal::TurnCompleted,
            Some(BotWebNotification {
                busy_selectors: std::borrow::Cow::Borrowed(&[std::borrow::Cow::Borrowed(
                    ".generating",
                )]),
                latest_message_selectors: std::borrow::Cow::Borrowed(&[
                    std::borrow::Cow::Borrowed(".reply"),
                ]),
                incoming_message_selectors: std::borrow::Cow::Borrowed(&[
                    std::borrow::Cow::Borrowed(".incoming"),
                ]),
                outgoing_message_selectors: std::borrow::Cow::Borrowed(&[
                    std::borrow::Cow::Borrowed(".outgoing"),
                ]),
                message_container_selectors: std::borrow::Cow::Borrowed(&[
                    std::borrow::Cow::Borrowed(".thread"),
                ]),
            }),
        );
        evaluate_test_script(&NSString::from_str(&format!(
            "{DOM_COUNTERS}\n{fixture}\n{script}\n{scenario}"
        )))
    }

    #[test]
    fn observer_limits_scans_during_input_and_unrelated_mutations() {
        let result = run_im_observer_test(
            r#"
            root.childNodes = [];
            main.parentElement = null;
            const other = root.add(new Element("section"));
            function storm(at) {
                takeCounts();
                for (let i = 0; i < 100; i++) {
                    tick(at + i);
                    mutations([{type: "attributes", attributeName: "class", target: other}]);
                }
                tick(at + 160);
                return takeCounts();
            }
            const warm = storm(100);
            tick(2500);
            const missing = storm(2600);
            for (let i = 0; i < 250; i++) main.add(assistant("历史"));
            const editor = main.add(new Element("textarea"));
            mount(3000, main, root);
            takeCounts();
            for (let i = 0; i < 100; i++) {
                listeners.get("keydown")({type: "keydown", key: "a", target: editor});
                listeners.get("keydown")({type: "keydown", key: "Enter", isComposing: true, target: editor});
                listeners.get("click")({type: "click", target: other});
            }
            const input = takeCounts();
            const history = storm(3200);
            JSON.stringify({warm, missing, input, history});
            "#,
        );
        let zero = serde_json::json!({"document": 0, "subtree": 0, "visited": 0,
            "rects": 0, "styles": 0, "bounds": 0});
        assert_eq!(result["warm"], zero);
        assert_eq!(result["input"], zero);
        // .generating 查询由夹具直接返回，visited 只统计实际遍历的 DOM 节点。
        assert_eq!(
            result["missing"],
            serde_json::json!({"document": 4, "subtree": 0, "visited": 3,
                "rects": 0, "styles": 0, "bounds": 0})
        );
        assert_eq!(
            result["history"],
            serde_json::json!({"document": 1, "subtree": 0, "visited": 0,
                "rects": 1, "styles": 1, "bounds": 0})
        );
    }

    #[test]
    fn observer_separates_wrapped_messages_and_tracks_incomplete_bubbles() {
        for messages in [
            r#"
            wrapper.add(assistant("第一条"));
            wrapper.add(new Element("div", "自己", 0, 250, [".outgoing"]));
            wrapper.add(assistant("第二条"));
            "#,
            r#"
            wrapper.add(bubble("第一条"));
            wrapper.add(bubble("自己", 750));
            wrapper.add(bubble("第二条"));
            "#,
        ] {
            let result = run_im_observer_test(&format!(
                r#"
                main.add(bubble("历史"));
                tick(2500);
                const wrapper = new Element("div");
                {messages}
                mount(2600, wrapper);
                tick(4500);
                JSON.stringify(posts.map(post => post.body));
                "#
            ));
            assert_eq!(result, serde_json::json!(["第一条", "第二条"]));
        }
        let result = run_im_observer_test(
            r#"
            main.add(assistant("历史"));
            tick(2500);
            const incomplete = mount(2600, new Element("div", "稍后标记身份"));
            tick(3000);
            incomplete.selectors.push('[data-role="assistant"]');
            mutations([{type: "attributes", attributeName: "data-role", target: incomplete}]);
            const empty = mount(3400, assistant(""));
            edit(3800, empty, "稍后填入正文");
            tick(5500);
            JSON.stringify(posts.map(post => post.body));
            "#,
        );
        assert_eq!(result, serde_json::json!(["稍后标记身份", "稍后填入正文"]));
    }

    #[test]
    fn observer_rebaselines_rebuilt_and_higher_priority_containers() {
        for replace in [true, false] {
            let result = run_im_observer_test(&format!(
                r#"
                if (!{replace}) main.selectors = ["main"];
                main.add(assistant("原容器历史"));
                tick(2500);
                if ({replace}) {{
                    root.childNodes = [];
                    main.parentElement = null;
                }}
                const next = new Element("main", null, 0, 1000, [".thread"]);
                next.add(assistant("新容器历史"));
                mount(3000, next, root);
                mount(3050, assistant("新回复"), next);
                tick(5000);
                JSON.stringify(posts.map(post => post.body));
                "#
            ));
            assert_eq!(result, serde_json::json!(["新回复"]), "replace={replace}");
        }
    }

    #[test]
    fn observer_revealed_container_keeps_the_first_reply() {
        for attribute in ["class", "style", "hidden", "aria-hidden"] {
            let result = run_im_observer_test(&format!(
                r#"
                main.hidden = true;
                main.add(assistant("隐藏的历史"));
                tick(3000);
                main.hidden = false;
                mutations([{{type: "attributes", attributeName: "{attribute}", target: main}}]);
                mount(3050, assistant("显露后的新回复"));
                tick(5000);
                JSON.stringify(posts.map(post => post.body));
                "#
            ));
            assert_eq!(result, serde_json::json!(["显露后的新回复"]), "{attribute}");
        }
    }

    #[test]
    fn observer_batches_dom_changes_and_backs_off_when_idle() {
        let result = run_im_observer_test(
            r#"
            main.add(bubble("历史气泡"));
            tick(2500);
            tick(4000);
            mount(4100, bubble("第一条"));
            const next = mount(4160, bubble("第二条的空壳"));
            edit(4200, next, "第二条");
            tick(4249);
            const beforeBatch = scanTimes.slice();
            tick(4250);
            const afterBatch = scanTimes.slice();
            tick(5250);
            const delayAfterSettling = delays.at(-1);
            tick(6749);
            const beforeIdlePoll = scanTimes.at(-1);
            tick(6750);
            JSON.stringify({beforeBatch, afterBatch, posts, delayAfterSettling,
                beforeIdlePoll, idlePoll: scanTimes.at(-1), warmupDelay: delays[0]});
            "#,
        );
        assert_eq!(
            result,
            serde_json::json!({
                "beforeBatch": [2500, 4000], "afterBatch": [2500, 4000, 4250],
                "warmupDelay": 250, "delayAfterSettling": 1500,
                "beforeIdlePoll": 5250, "idlePoll": 6750,
                "posts": [
                    {"kind": "turn_completed", "title": null, "body": "第一条"},
                    {"kind": "turn_completed", "title": null, "body": "第二条"}
                ]
            })
        );
    }

    #[test]
    fn observer_notifies_stable_semantic_im_replies_after_warmup() {
        let result = run_im_observer_test(
            r#"
            main.add(new Element("div", "首屏历史", 0, 250, [".incoming"]));
            tick(2499);
            tick(2500);
            const reply = assistant("  五秒后\n收到回复  ");
            reply.add(new Element("button", "复制"));
            reply.add(new Element("span", "图标", 0, 20, ['[aria-hidden="true"]']));
            reply.add(new Element("time", "14:05"));
            reply.add(assistant(""));
            const outgoing = new Element("div", "语义标记的自发消息", 0, 250, [".outgoing"]);
            outgoing.add(assistant("用户消息中的嵌套标记"));
            mount(7200, outgoing);
            mount(7300, bubble("存在语义选择器时不使用几何兜底"));
            mount(7500, reply);
            tick(8599);
            const beforeStable = posts.length;
            tick(8650);
            mount(9000, assistant("旧路由尚未稳定的回复"));
            location.href = "https://example.com/chat/2";
            tick(9500);
            main.childNodes = [];
            main.add(assistant("新路由的历史"));
            tick(12000);
            tick(13000);
            JSON.stringify({beforeStable, posts});
            "#,
        );
        assert_eq!(
            result,
            serde_json::json!({
                "beforeStable": 0,
                "posts": [{"kind": "turn_completed", "title": null, "body": "五秒后 收到回复"}]
            })
        );
    }

    #[test]
    fn observer_notifies_reply_50ms_after_hidden_message_container_mounts() {
        let result = run_im_observer_test(
            r#"
            root.childNodes = [];
            main.parentElement = null;
            tick(3000);
            main.add(assistant("冷启动历史"));
            mount(4100, main, root);
            const afterHistory = posts.length;
            mount(4150, assistant("对方的新消息"));
            tick(7000);
            JSON.stringify({afterHistory, posts});
            "#,
        );
        assert_eq!(
            result,
            serde_json::json!({
                "afterHistory": 0,
                "posts": [{"kind": "turn_completed", "title": null, "body": "对方的新消息"}],
            })
        );
    }

    #[test]
    fn observer_notifies_new_left_im_bubbles_and_ignores_history_controls_and_echoes() {
        let result = run_im_observer_test(
            r#"
            const list = main.add(new Element("div", null, 0, 760));
            const history = list.add(bubble("首屏历史"));
            const editor = main.add(new Element("textarea"));
            const submit = main.add(new Element("button", "发送", 0, 50, ['button[type="submit"]']));
            tick(2500);
            mount(3500, bubble("右侧自发气泡", 750), list);
            const aligned = bubble("使用 CSS 对齐的自发气泡");
            aligned.style = {justifyContent: "flex-end"};
            mount(3600, aligned, list);
            editor.value = "  自己发送\n的消息 ";
            time = 3700;
            listeners.get("keydown")({type: "keydown", key: "Enter", target: editor});
            const echo = mount(3800, bubble("自己发送 的消息"), list);
            mount(3900, bubble("翻页历史"), list, true);
            mount(3950, new Element("div", "复制", 0, 25), echo);
            mount(4000, new Element("button", "点赞"), history);
            for (const text of ["14:05", "上午11:30", "刚刚", "昨天", "……"]) {
                mount(4100, bubble(text), list);
            }
            editor.value = "点击按钮发送";
            listeners.get("click")({type: "click", target: submit});
            mount(4200, bubble("点击按钮发送"), list);
            tick(5200);
            const ignored = posts.length;
            const first = mount(5500, bubble("对方"), list);
            edit(5800, first, "  对方的\n第一条  ");
            mount(6000, bubble("对方的第二条"), list);
            tick(6799);
            const beforeStable = posts.length;
            tick(6950);
            const afterFirst = posts.length;
            tick(7150);
            mount(15000, bubble("点击按钮发送"), list);
            tick(16150);
            JSON.stringify({ignored, beforeStable, afterFirst, posts});
            "#,
        );
        assert_eq!(
            result,
            serde_json::json!({
                "ignored": 0, "beforeStable": 0, "afterFirst": 1,
                "posts": [
                    {"kind": "turn_completed", "title": null, "body": "对方的 第一条"},
                    {"kind": "turn_completed", "title": null, "body": "对方的第二条"},
                    {"kind": "turn_completed", "title": null, "body": "点击按钮发送"}
                ]
            })
        );
    }

    #[test]
    fn observer_reports_a_streamed_reply_once_at_turn_completion() {
        let result = run_im_observer_test(
            r#"
            tick(2500);
            generating = true;
            mutations([]);
            tick(3000);
            const reply = mount(3300, assistant("流式"));
            tick(4400);
            edit(4500, reply, "流式回复");
            generating = false;
            tick(4600);
            tick(5999);
            const beforeIdle = posts.length;
            tick(6300);
            tick(8000);
            const afterTurn = posts.length;
            // 文本相同的独立新气泡仍应各自通知。
            mount(8500, assistant("流式回复"));
            tick(9650);
            JSON.stringify({beforeIdle, afterTurn, posts});
            "#,
        );
        assert_eq!(
            result,
            serde_json::json!({
                "beforeIdle": 0, "afterTurn": 1,
                "posts": [
                    {"kind": "turn_completed", "title": null, "body": "流式回复"},
                    {"kind": "turn_completed", "title": null, "body": "流式回复"}
                ]
            })
        );
    }

    #[test]
    fn web_and_dom_signals_share_a_dedup_window_per_route() {
        use NotificationSignal::{TurnCompleted, WebNotification};

        let url = Url::parse("https://example.com/chat/1").unwrap();
        let other_url = Url::parse("https://example.com/chat/2").unwrap();
        let now = Instant::now();
        let web = r#"{"kind":"web_notification","title":"回复就绪","body":"完成"}"#;
        let dom = r#"{"kind":"turn_completed","title":null,"body":"完成"}"#;
        for ((first, first_json), (second, second_json)) in [
            ((WebNotification, web), (TurnCompleted, dom)),
            ((TurnCompleted, dom), (WebNotification, web)),
        ] {
            let mut page = PageNotifications {
                origin: url.origin(),
                last_sent: HashMap::new(),
            };
            assert!(page.accept(url.clone(), first, "[]", now).is_none());
            assert!(page.accept(url.clone(), first, second_json, now).is_none());
            assert!(page.accept(url.clone(), first, first_json, now).is_some());
            assert!(page
                .accept(
                    url.clone(),
                    second,
                    second_json,
                    now + Duration::from_millis(7999)
                )
                .is_none());
            assert!(page
                .accept(
                    other_url.clone(),
                    second,
                    second_json,
                    now + Duration::from_millis(7999)
                )
                .is_some());
            assert!(page
                .accept(
                    url.clone(),
                    second,
                    second_json,
                    now + Duration::from_millis(7999)
                )
                .is_none());
            assert!(page
                .accept(
                    url.clone(),
                    second,
                    second_json,
                    now + Duration::from_secs(8)
                )
                .is_some());
        }
    }

    #[test]
    fn maps_the_full_main_area_after_sidebar_toggles_and_window_resizes() {
        use gpui_kit::{point, size};

        for (window_size, bounds, expected_size, expected_x) in [
            (
                NSSize::new(1120., 720.),
                Bounds::new(point(px(280.), px(42.)), size(px(840.), px(678.))),
                NSSize::new(840., 678.),
                287.,
            ),
            (
                NSSize::new(1120., 720.),
                Bounds::new(point(px(56.), px(42.)), size(px(1064.), px(678.))),
                NSSize::new(1064., 678.),
                63.,
            ),
            (
                NSSize::new(820., 540.),
                Bounds::new(point(px(56.), px(42.)), size(px(764.), px(498.))),
                NSSize::new(764., 498.),
                63.,
            ),
        ] {
            let viewport = NSRect::new(NSPoint::new(7., 11.), window_size);
            assert_eq!(
                appkit_frame(bounds, viewport, true),
                NSRect::new(NSPoint::new(expected_x, 53.), expected_size)
            );
            assert_eq!(
                appkit_frame(bounds, viewport, false),
                NSRect::new(NSPoint::new(expected_x, 11.), expected_size)
            );
        }
    }

    #[test]
    fn preserves_zero_width_and_height() {
        use gpui_kit::{point, size};

        let viewport = NSRect::new(NSPoint::ZERO, NSSize::new(820., 540.));
        for (width, height) in [(0., 0.), (0., 120.), (260., 0.)] {
            let bounds = Bounds::new(point(px(560.), px(50.)), size(px(width), px(height)));
            assert_eq!(
                appkit_frame(bounds, viewport, true),
                NSRect::new(
                    NSPoint::new(560., 50.),
                    NSSize::new(width.into(), height.into())
                )
            );
            assert_eq!(
                appkit_frame(bounds, viewport, false),
                NSRect::new(
                    NSPoint::new(560., 490. - f64::from(height)),
                    NSSize::new(width.into(), height.into())
                )
            );
        }
    }
}
