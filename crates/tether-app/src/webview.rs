//! 大脑网页的 macOS 原生视图。所有 AppKit / WebKit 操作都在主线程进行。

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    io,
    path::PathBuf,
    process::Command,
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
    WKContentWorld, WKFrameInfo, WKNavigation, WKNavigationAction, WKNavigationDelegate,
    WKOpenPanelParameters, WKScriptMessage, WKScriptMessageHandler, WKUIDelegate,
    WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Deserialize;
use tether_brains::{BrainDescriptor, BrainWebNotification, BrainWebPresentation};
use tokio::sync::oneshot;
use url::{Origin, Url};

const NOTIFICATION_HANDLER: &str = "tetherNotify";
const PROBE_HANDLER: &str = "tetherProbe";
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

pub(crate) struct WebNotificationEvent {
    pub brain_id: String,
    pub title: Option<String>,
    pub body: Option<String>,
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
    brain_id: &'static str,
    rule: Option<BrainWebNotification>,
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
    rule: Option<BrainWebNotification>,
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

struct PagePresentation {
    expected_url: String,
    rule: BrainWebPresentation,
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

struct WebViewDelegateState {
    presentation: RefCell<Option<PagePresentation>>,
    notifications: Option<WebNotifications>,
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
            // WebKit 在主线程调用委托。保留新窗口请求的原始方法和请求头。
            unsafe { view.loadRequest(&action.request()) };
            None
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn run_open_panel(
            &self,
            view: &WKWebView,
            parameters: &WKOpenPanelParameters,
            _frame: &WKFrameInfo,
            completion_handler: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            let panel = NSOpenPanel::openPanel(self.mtm());
            // SAFETY: WebKit 在主线程传入当前文件输入控件的参数。
            unsafe {
                panel.setAllowsMultipleSelection(parameters.allowsMultipleSelection());
                panel.setCanChooseDirectories(parameters.allowsDirectories());
            }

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
            if let Some(window) = view.window() {
                panel.beginSheetModalForWindow_completionHandler(&window, &on_close);
            } else {
                panel.beginWithCompletionHandler(&on_close);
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

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish_navigation(&self, view: &WKWebView, _navigation: Option<&WKNavigation>) {
            // 补注入尚未初始化的文档，并同步加载期间或缓存恢复后的开关状态。
            self.sync_presentation(view);
            if let Some(notifications) = &self.ivars().notifications {
                if let Some(page) = notifications.page.borrow().as_ref() {
                    let script = build_notification_script(
                        &page.origin,
                        NotificationSignal::TurnCompleted,
                        notifications.rule,
                    );
                    self.evaluate_script(view, &NSString::from_str(&script));
                }
            }
            if self.ivars().diagnostic_path.is_some() {
                let state = self.ivars().presentation.borrow();
                let source = NSString::from_str(&build_diagnostic_script(state.as_ref()));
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

impl TetherWebViewDelegate {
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
                brain_id: notifications.brain_id.into(),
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
        brain: &BrainDescriptor,
        send: Option<Sender<WebNotificationEvent>>,
    ) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let view = gpui_native_view(window)?;
        // SAFETY: WebKit 数据存储在主线程获取。
        let data_store = unsafe { WKWebsiteDataStore::defaultDataStore(mtm) };
        let notifications = send.map(|send| WebNotifications {
            brain_id: brain.id,
            rule: brain.web_notification,
            send,
            page: RefCell::new(None),
        });
        Self::from_native_view(view, &data_store, notifications)
    }

    fn from_native_view(
        gpui_view: Retained<NSView>,
        data_store: &WKWebsiteDataStore,
        notifications: Option<WebNotifications>,
    ) -> Option<Self> {
        let content = gpui_view.window()?.contentView()?;
        install_webview_key_equivalent_guard(&gpui_view);
        let mtm = gpui_view.mtm();

        // SAFETY: 在主线程初始化 WebKit，配置和委托都是有效的 ObjC 对象。
        let (view, content_controller, delegate) = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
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
                        presentation: RefCell::new(None),
                        notifications,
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

        view.setHidden(true);
        content.addSubview(&view);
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
        if !native.view.isHidden() {
            native.hide();
        }
        // 安全性：视图和配置都在所属的主线程解除，控制器仅供该视图使用。
        unsafe {
            native.view.stopLoading();
            native.view.setUIDelegate(None);
            native.view.setNavigationDelegate(None);
            native.content_controller.removeAllUserScripts();
            // 同时移除网页内容世界和隔离内容世界的消息处理器。
            native.content_controller.removeAllScriptMessageHandlers();
        }
        native.view.removeFromSuperview();
    }

    pub(crate) fn show(&self, bounds: Bounds<Pixels>) {
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            self.hide_without_restoring_focus();
            return;
        }
        let native = self.native.borrow();
        let Some(native) = native.as_ref() else {
            return;
        };
        // 安全性：视图只在主线程挂载及布局。
        if let Some(parent) = unsafe { native.view.superview() } {
            let viewport = native
                .gpui_view
                .convertRect_toView(native.gpui_view.bounds(), Some(&parent));
            let frame = appkit_frame(bounds, viewport, parent.isFlipped());
            if native.view.frame() != frame {
                native.view.setFrame(frame);
            }
            if native.view.isHidden() {
                native.view.setHidden(false);
            }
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
        rule: Option<BrainWebPresentation>,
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
        let (gpui_view, data_store, url, presentation, notifications) = {
            let native = self.native.borrow();
            let native = native.as_ref()?;
            let state = native.delegate.ivars();
            let notifications =
                state
                    .notifications
                    .as_ref()
                    .map(|notifications| WebNotifications {
                        brain_id: notifications.brain_id,
                        rule: notifications.rule,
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
            )
        };
        self.close();
        let url = url.or_else(|| navigation_url(entry_url))?;
        let replacement = Self::from_native_view(gpui_view, &data_store, notifications)?;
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
}

impl NativeWebView {
    fn hide(&self) {
        let window = self.view.window();
        if let Some(window) = &window {
            // 隐藏网页时，AppKit 会立即清除网页子视图的 firstResponder。
            if window.attachedSheet().is_none()
                && window
                    .firstResponder()
                    .and_then(|responder| responder.downcast::<NSView>().ok())
                    .is_some_and(|view| view.isDescendantOf(&self.view))
            {
                window.makeFirstResponder(Some(&self.gpui_view));
            }
        }
        self.hide_without_restoring_focus();
        if let Some(window) = &window {
            ensure_first_responder(window, &self.gpui_view);
        }
    }

    fn hide_without_restoring_focus(&self) {
        if !self.view.isHidden() {
            self.view.setHidden(true);
        }
    }

    fn navigate(
        &self,
        url: &NSURL,
        presentation: Option<PagePresentation>,
        notification_url: &str,
    ) -> bool {
        let previous = self.delegate.ivars().presentation.replace(presentation);
        let notifications = self.delegate.ivars().notifications.as_ref();
        let previous_notifications = notifications.and_then(|notifications| {
            let next = Url::parse(notification_url)
                .ok()
                .filter(|url| matches!(url.scheme(), "https" | "http"))
                .map(|url| PageNotifications {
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
                        let source =
                            build_notification_script(&page.origin, signal, notifications.rule);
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
        let mut ancestor = this
            .window()
            .and_then(|window| window.firstResponder())
            .and_then(|responder| responder.downcast::<NSView>().ok())
            .filter(|responder| !std::ptr::eq(&**responder, this));
        while let Some(view) = ancestor {
            if view.isKindOfClass(WKWebView::class()) && !view.isHiddenOrHasHiddenAncestor() {
                // GPUI 会把 Function 键提前送入 inputContext，干扰 WebKit 的原生编辑。
                return Bool::NO;
            }
            // SAFETY: AppKit 在主线程调用 performKeyEquivalent:。
            ancestor = unsafe { view.superview() };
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
    rule: &BrainWebPresentation,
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
        if (!panel || !main || !required.every(unique) || panel.contains(main) ||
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
    }

    let scheduled = false;
    function schedule() {
        if (scheduled) return;
        scheduled = true;
        queueMicrotask(() => {
            scheduled = false;
            apply();
        });
    }

    window.__tetherPagePresentation = {"#;
    let diagnostic_property = if diagnostics {
        "\n        get enabled() { return enabled; },"
    } else {
        ""
    };
    let finish = r#"
        setEnabled(v, entry = expectedUrl) {
            enabled = v === true && entry === expectedUrl;
            schedule();
        }
    };
    new MutationObserver(schedule).observe(document, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["role", "aria-hidden"]
    });
    window.addEventListener("popstate", schedule);
    window.addEventListener("hashchange", schedule);
    document.addEventListener("visibilitychange", schedule);
    window.setInterval(schedule, 1000);
    schedule();
})"#;
    format!("{setup}{diagnostic_property}{finish}({expected_url}, {rule}, {enabled});")
}

fn build_diagnostic_script(presentation: Option<&PagePresentation>) -> String {
    let (entry_url, rule, enabled) = presentation.map_or((None, None, false), |presentation| {
        (
            Some(presentation.expected_url.as_str()),
            Some(&presentation.rule),
            presentation.enabled,
        )
    });
    let entry_url = serde_json::to_string(&entry_url).unwrap();
    let rule = serde_json::to_string(&rule).unwrap();
    let script = r#"
((entryUrl, rule, enabled) => {
    // data: URL 的 pathname 可能包含整份页面。
    if (location.protocol !== "http:" && location.protocol !== "https:") return;
    const expected = entryUrl ? new URL(entryUrl) : null;
    const normalizePath = (path) => path.replace(/\/+$/, "") || "/";
    const entryPath = expected ? normalizePath(expected.pathname) : null;
    const dialog = '[role="dialog"], [role="alertdialog"]';
    const snapshots = [];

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
            mainCandidates: Array.from(main.values())
        });
        window.webkit.messageHandlers.tetherDiag.postMessage(JSON.stringify(snapshots));
    }

    setTimeout(sample, 3000);
    setTimeout(sample, 6000);
})"#;
    format!("{script}({entry_url}, {rule}, {enabled});")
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

    fn mock_gpui_webview() -> (Retained<NSWindow>, Retained<MockGpuiView>, WebView) {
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
        let web = WebView::from_native_view(
            gpui_view.clone().into_super().into_super().into_super(),
            &data_store,
            None,
        )
        .unwrap();
        web.show(Bounds::new(
            gpui_kit::point(px(0.), px(0.)),
            gpui_kit::size(px(frame.size.width as f32), px(frame.size.height as f32)),
        ));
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

    #[allow(dead_code)] // 由在 macOS 主线程运行的 webview_focus 测试入口调用。
    pub(crate) fn webview_focus_bypasses_gpui_key_equivalents() {
        let (window, gpui_view, web) = mock_gpui_webview();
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
        let (window, gpui_view, web) = mock_gpui_webview();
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
        let web = WebView::from_native_view(gpui_view.into_super(), &data_store, None).unwrap();
        let native_state = web.native.borrow();
        let native = native_state.as_ref().unwrap();
        native.view.setFrame(frame);
        native.view.setHidden(false);
        assert!(window.makeFirstResponder(Some(&native.view)));
        let responder = window
            .firstResponder()
            .unwrap()
            .downcast::<NSView>()
            .unwrap();
        assert!(responder.isDescendantOf(&native.view));
        web.hide();
        assert!(native.view.isHidden());
        assert_eq!(
            window.firstResponder().as_deref(),
            Some(&**native.gpui_view)
        );

        assert!(window.makeFirstResponder(Some(&window)));
        web.hide();
        assert_eq!(
            window.firstResponder().as_deref(),
            Some(&**native.gpui_view)
        );

        let view = native.view.clone();
        let gpui_view = native.gpui_view.clone();
        drop(native_state);
        view.setHidden(false);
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
            let web =
                Rc::new(WebView::from_native_view(gpui_view.clone(), &data_store, None).unwrap());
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
        let (_window, _gpui_view, web) = mock_gpui_webview();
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
        assert!(!web.navigate(RECOVERY_TEST_URL, None, RECOVERY_TEST_URL));
        assert!(web.probe_responsive(Duration::ZERO).is_none());
        assert!(web.rebuild(RECOVERY_TEST_URL).is_none());
    }

    const PREVIEW_RULE: BrainWebPresentation = BrainWebPresentation {
        route_prefix: None,
        excluded_routes: &[],
        target: r#"aside[data-name="a\b"]"#,
        content: "main.preview",
        required: &[r#"main [contenteditable="true"]"#, "#tools > nav"],
        flush_overlay: Some("aside ~ div[aria-hidden='true']"),
        collapse_variable: Some("--preview-rail"),
    };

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

    #[test]
    fn presentation_script_collapses_the_rail_only_on_matching_routes_and_layouts() {
        let rule = BrainWebPresentation {
            route_prefix: Some("/dots/"),
            excluded_routes: &["/dots/settings"],
            target: "aside",
            content: "main",
            required: &["nav"],
            flush_overlay: Some(".overlay"),
            collapse_variable: Some("--app-shell-navigation-rail-width"),
        };
        let url = "https://example.com/dots/home/";
        let start = build_presentation_script(url, &rule, true, false);
        let disable = build_presentation_script(url, &rule, false, false);
        let source = NSString::from_str(&format!(
            r#"
            const origin = "https://example.com";
            class URL {{
                constructor(url) {{
                    [this.origin, this.pathname] = /^(https:\/\/[^/]+)(\/.*)$/.exec(url).slice(1);
                }}
            }}
            const location = {{origin, pathname: "/dots/home"}};
            const window = {{addEventListener() {{}}, setInterval() {{}}}};
            const microtasks = [];
            function queueMicrotask(callback) {{ microtasks.push(callback); }}
            let mutate, options;
            class MutationObserver {{
                constructor(callback) {{ mutate = callback; }}
                observe(node, settings) {{ options = settings; }}
            }}
            function element() {{
                return {{
                    markers: new Set(),
                    contains() {{ return false; }},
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
                querySelector: (selector) => dialog === selector && dialogLocation === "child" ? {{}} : null
            }});
            const overlay = Object.assign(element(), {{
                parentElement: parent, children: [], getAttribute: () => "true"
            }});
            const matches = new Map([["aside", [panel]], ["main", [element()]],
                ["nav", [element()]], [".overlay", [overlay]]]);
            let dialog = null, dialogLocation, stylesheet;
            const document = {{
                head: null,
                documentElement: {{append(style) {{ style.isConnected = true; stylesheet = style; }}}},
                createElement() {{ return {{isConnected: false}}; }},
                querySelectorAll(selector) {{ return matches.get(selector) ?? []; }},
                querySelector(selector) {{ return dialog === selector ? {{}} : null; }},
                addEventListener() {{}}
            }};
            function getComputedStyle() {{ return {{position: "absolute", pointerEvents: "none"}}; }}
            function flush() {{
                if (microtasks.length !== 1) throw new Error("页面变更应合并为一次微任务");
                microtasks.shift()();
                return panel.markers.has("data-tether-page-hidden");
            }}
            function update(pathname, currentOrigin = origin) {{
                Object.assign(location, {{pathname, origin: currentOrigin}});
                mutate();
                mutate();
                return flush();
            }}

            {start}
            const initial = [
                flush(),
                parent.markers.has("data-tether-page-collapsed"),
                overlay.markers.has("data-tether-page-flushed")
            ];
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
            const childDialog = update("/dots/home");
            dialog = null;
            const recovered = update("/dots/home");
            {disable}
            const disabled = flush();
            JSON.stringify({{initial, routes, crossOrigin, duplicate, portal, ancestorDialog,
                childDialog, recovered, disabled,
                attributes: options.attributeFilter, css: stylesheet.textContent,
                restored: parent.markers.size === 0 && overlay.markers.size === 0}});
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
            "ancestorDialog",
            "childDialog",
            "disabled",
        ] {
            assert_eq!(json[check], false, "{check}");
        }
        assert_eq!(json["portal"], true);
        assert_eq!(json["recovered"], true);
        assert_eq!(json["restored"], true);
        assert_eq!(
            json["attributes"],
            serde_json::json!(["role", "aria-hidden"])
        );
        let css = json["css"].as_str().unwrap();
        assert!(css.contains("--app-shell-navigation-rail-width: 0px !important;"));
        assert!(!css.contains(r"\-\-"));
    }

    #[test]
    fn diagnostic_script_reports_two_structural_snapshots() {
        let diagnostics = build_diagnostic_script(Some(&PagePresentation {
            expected_url: "https://example.com/preview/home".into(),
            rule: BrainWebPresentation {
                route_prefix: Some("/preview/"),
                excluded_routes: &["/preview/settings"],
                target: "aside",
                content: "main",
                required: &["nav", "footer"],
                flush_overlay: Some(".overlay"),
                ..PREVIEW_RULE
            },
            enabled: true,
        }));
        let source = NSString::from_str(&format!(
            r##"
            const location = {{protocol: "https:", origin: "https://example.com",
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
            const rails = Array.from({{length: 21}}, (_, i) => box("div", String(i), 0, 36, 300, body));
            const matches = new Map([["aside", [panel]], ["main", [main]], ["nav", [panel]],
                ["body *", [panel, main, thread, wrapper, editor, ...rails]],
                ["main, [contenteditable='true']", [main, editor]],
                ['[role="dialog"], [role="alertdialog"]', [{{}}]]]);
            const document = {{body, querySelectorAll: (selector) => matches.get(selector) ?? []}};
            const state = {{enabled: true}};
            const getComputedStyle = () => ({{display: state.enabled ? "none" : "block"}});
            const reports = [], timers = [];
            const window = {{__tetherPagePresentation: state,
                webkit: {{messageHandlers: {{tetherDiag: {{postMessage: (report) => reports.push(JSON.parse(report))}}}}}}}};
            function setTimeout(callback, delay) {{ timers.push({{delay, callback}}); }}
            {diagnostics}
            timers[0].callback();
            state.enabled = false;
            location.pathname = "/preview/settings/account";
            timers[1].callback();
            location.protocol = "data:";
            {diagnostics}
            JSON.stringify({{delays: timers.map((timer) => timer.delay), reports}});
            "##
        ));
        let json = evaluate_test_script(&source);
        assert_eq!(json["delays"], serde_json::json!([3000, 6000]));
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
        let second = &reports[1][1];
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
            Some(BrainWebNotification {
                busy_selectors: &[".generating"],
                latest_message_selectors: &[".reply"],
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
            let mutations, timer;
            let intervals = 0;
            class MutationObserver {{
                constructor(callback) {{ mutations = callback; }}
                observe() {{}}
            }}
            const setInterval = (callback) => {{ timer = callback; intervals++; }};
            {script}
            {script}
            function tick(at, generating = busy, shown = true) {{
                time = at;
                busy = generating;
                visible = shown;
                mutations();
                timer();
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
            JSON.stringify({{early, beforeIdle, posts, intervals}})
        "#
        );
        let result = evaluate_test_script(&NSString::from_str(&source));
        assert_eq!(
            result,
            serde_json::json!({
                "early": 0, "beforeIdle": 0, "intervals": 1,
                "posts": [{"kind": "turn_completed", "title": null, "body": "已完成 这轮回复"}],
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
