//! 插件主视图的单一原生 WebView。所有 WebKit 对象均由主线程持有。

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::LazyLock,
    time::Duration,
};

use block2::{DynBlock, RcBlock};
use gpui_kit::{px, Bounds, Pixels};
use objc2::{
    define_class, msg_send, rc::Retained, runtime::ProtocolObject, sel, AnyThread, DefinedClass,
    MainThreadOnly,
};
use objc2_app_kit::NSView;
use objc2_foundation::{
    NSData, NSDictionary, NSError, NSHTTPURLResponse, NSObject, NSObjectProtocol, NSRect, NSSet,
    NSString, NSTimer, NSURLComponents, NSURLRequest, NSURL,
};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKOpenPanelParameters, WKScriptMessage, WKScriptMessageHandler,
    WKUIDelegate, WKURLSchemeHandler, WKURLSchemeTask, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    WKWindowFeatures,
};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use tether_plugins::{PluginWebViewEvent, RpcError};

#[cfg(not(test))]
use crate::webview::WebView;
use crate::{
    ui::palette::{Palette, CRISP_WEB_CSS},
    webview::{appkit_frame, install_webview_key_equivalent_guard},
};

const SCHEME: &str = "tether-plugin";
const BRIDGE: &str = "tetherPlugin";
const EXTERNAL_LINK: &str = "tetherPluginExternalLink";
const CSP: &str = concat!(
    "default-src 'self' tether-plugin:; ",
    "script-src 'self' 'unsafe-inline' tether-plugin:; ",
    "style-src 'self' 'unsafe-inline' tether-plugin:; ",
    "img-src 'self' tether-plugin: data: blob:; font-src 'self' tether-plugin: data:; ",
    "connect-src 'self' tether-plugin:; object-src 'none'; base-uri 'self'; form-action 'none';"
);
const RELOAD_LIMIT: u8 = 2;
const MAX_LOADING_EVENTS: usize = 128;

#[derive(PartialEq, Eq)]
pub(crate) struct PluginPage {
    pub(crate) id: String,
    pub(crate) directory: PathBuf,
    pub(crate) entry: String,
}

impl PluginPage {
    fn url(&self) -> Option<Retained<NSURL>> {
        let url = NSURLComponents::new();
        url.setScheme(Some(&NSString::from_str(SCHEME)));
        url.setHost(Some(&NSString::from_str(&self.id)));
        url.setPath(Some(&NSString::from_str(&format!("/{}", self.entry))));
        url.URL()
    }

    fn owns(&self, url: &NSURL) -> bool {
        url.scheme()
            .is_some_and(|scheme| scheme.to_string() == SCHEME)
            && url.host().is_some_and(|host| host.to_string() == self.id)
            && url.user().is_none()
            && url.password().is_none()
            && url.port().is_none()
    }
}

#[derive(Deserialize)]
struct BridgeMessage {
    generation: String,
    page: String,
    #[serde(flatten)]
    request: MessageKind,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum MessageKind {
    Hello,
    Init {
        id: u64,
    },
    Invoke {
        id: u64,
        #[serde(default)]
        method: Value,
        #[serde(default)]
        params: Value,
    },
}

#[derive(Deserialize)]
struct ExternalLink {
    generation: String,
    url: String,
}

pub(crate) enum PluginWebRequest {
    Init,
    Invoke(String, Value),
}

pub(crate) type PluginWebReply = Box<dyn FnOnce(Result<Value, RpcError>)>;
type Dispatch = Rc<dyn Fn(String, u64, PluginWebRequest, PluginWebReply)>;

pub(crate) struct PluginWebViewHost {
    page: Option<PluginPage>,
    root: Option<PathBuf>,
    generation: u64,
    document: Option<String>,
    document_loaded: bool,
    loading_events: VecDeque<PluginWebViewEvent>,
    native: Option<Native>,
    store: Option<Retained<WKWebsiteDataStore>>,
    idle: Option<Retained<NSTimer>>,
    idle_timeout: Duration,
    reloads: u8,
    failed: bool,
    occluded: bool,
    dispatch: Option<Dispatch>,
    redraw: Option<Rc<dyn Fn()>>,
    #[cfg(test)]
    opened_links: Vec<String>,
}

impl Default for PluginWebViewHost {
    fn default() -> Self {
        Self::with_idle_timeout(Duration::from_secs(30))
    }
}

impl PluginWebViewHost {
    fn with_idle_timeout(idle_timeout: Duration) -> Self {
        Self {
            page: None,
            root: None,
            generation: 0,
            document: None,
            document_loaded: false,
            loading_events: VecDeque::new(),
            native: None,
            store: None,
            idle: None,
            idle_timeout,
            reloads: 0,
            failed: false,
            occluded: false,
            dispatch: None,
            redraw: None,
            #[cfg(test)]
            opened_links: Vec::new(),
        }
    }

    pub(crate) fn activate(host: &Rc<RefCell<Self>>, page: Option<PluginPage>) -> Option<u64> {
        let mut state = host.borrow_mut();
        if state.page == page {
            return None;
        }
        if let Some(timer) = state.idle.take() {
            timer.invalidate();
        }
        if let Some(native) = &state.native {
            native.hide();
            // SAFETY: WebKit 在主线程停止旧页面及其资源任务。
            unsafe { native.view.stopLoading() };
        }
        state.generation += 1;
        state.document = None;
        state.document_loaded = false;
        state.loading_events.clear();
        state.reloads = 0;
        state.root = page
            .as_ref()
            .and_then(|page| page.directory.canonicalize().ok());
        state.failed = page.is_some() && state.root.is_none();
        state.page = page;
        if state.page.is_none() && state.native.is_some() {
            let weak = Rc::downgrade(host);
            let generation = state.generation;
            let callback = RcBlock::new(move |_: std::ptr::NonNull<NSTimer>| {
                if let Some(host) = weak.upgrade() {
                    let mut host = host.borrow_mut();
                    if host.generation == generation && host.page.is_none() {
                        host.idle = None;
                        host.native = None;
                    }
                }
            });
            // SAFETY: 定时器、回调和 WebView 都由主线程管理。
            state.idle = Some(unsafe {
                NSTimer::scheduledTimerWithTimeInterval_repeats_block(
                    state.idle_timeout.as_secs_f64(),
                    false,
                    &callback,
                )
            });
        }
        Some(state.generation)
    }

    pub(crate) fn is_current(&self, plugin: &str, generation: u64) -> bool {
        self.generation == generation && self.page.as_ref().is_some_and(|page| page.id == plugin)
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    pub(crate) fn paint(
        host: &Rc<RefCell<Self>>,
        gpui: Retained<NSView>,
        bounds: Bounds<Pixels>,
        palette: Palette,
        occluded: bool,
        dispatch: Dispatch,
        redraw: Rc<dyn Fn()>,
    ) {
        let mut state = host.borrow_mut();
        if state.failed || state.page.is_none() {
            return;
        }
        state.dispatch = Some(dispatch);
        state.redraw = Some(redraw);
        state.occluded = occluded || bounds.size.width <= px(0.) || bounds.size.height <= px(0.);
        if state.native.is_none() {
            let mtm = gpui.mtm();
            let store = state.store.get_or_insert_with(|| {
                // SAFETY: 非持久化网站数据存储由主线程创建。
                unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) }
            });
            state.native = Native::new(gpui, store, Rc::downgrade(host));
            if state.native.is_none() {
                state.failed = true;
                if let Some(redraw) = &state.redraw {
                    redraw();
                }
                return;
            }
        }
        let generation = state.generation;
        let Some(native) = state.native.as_ref() else {
            return;
        };
        // SAFETY: 视图和布局都属于同一 AppKit 主线程窗口。
        if let Some(parent) = unsafe { native.view.superview() } {
            let viewport = native
                .gpui
                .convertRect_toView(native.gpui.bounds(), Some(&parent));
            let frame = appkit_frame(bounds, viewport, parent.isFlipped());
            if native.view.frame() != frame {
                native.view.setFrame(frame);
            }
        }
        let hidden = state.occluded || state.document.is_none();
        if hidden {
            native.hide();
        } else if native.view.isHidden() {
            native.view.setHidden(false);
        }
        if native.generation.get() != Some(generation) {
            let Some(url) = state.page.as_ref().and_then(PluginPage::url) else {
                state.failed = true;
                return;
            };
            native.load(&url, generation, palette);
        } else if state.document.is_some()
            && native
                .appearance
                .replace(Some((palette.is_dark, palette.reduce_motion)))
                != Some((palette.is_dark, palette.reduce_motion))
        {
            state.deliver(json!({ "theme": theme(palette) }));
        }
    }

    pub(crate) fn event(&mut self, generation: u64, event: PluginWebViewEvent) {
        if !self.is_current(&event.plugin_id, generation) || self.failed {
            return;
        }
        if self.document_loaded && self.document.is_some() {
            self.deliver(json!({ "event": event.event, "params": event.params }));
        } else {
            if self.loading_events.len() == MAX_LOADING_EVENTS {
                self.loading_events.pop_front();
            }
            self.loading_events.push_back(event);
        }
    }

    fn flush_loading_events(&mut self) {
        if self.document_loaded && self.document.is_some() {
            while let Some(event) = self.loading_events.pop_front() {
                self.deliver(json!({ "event": event.event, "params": event.params }));
            }
        }
    }

    fn deliver(&self, mut payload: Value) {
        let (Some(native), Some(document)) = (&self.native, &self.document) else {
            return;
        };
        payload["generation"] = json!(self.generation.to_string());
        payload["page"] = json!(document);
        let js = NSString::from_str(&format!(
            "window.__tetherHostDeliver?.(JSON.parse({}))",
            script_json(&json!(payload.to_string())),
        ));
        // SAFETY: evaluateJavaScript 默认在当前主框架的页面世界执行。
        unsafe { native.view.evaluateJavaScript_completionHandler(&js, None) };
    }
}

impl Drop for PluginWebViewHost {
    fn drop(&mut self) {
        if let Some(timer) = self.idle.take() {
            timer.invalidate();
        }
    }
}

struct Native {
    view: Retained<WKWebView>,
    gpui: Retained<NSView>,
    controller: Retained<WKUserContentController>,
    _delegate: Retained<Delegate>,
    generation: Cell<Option<u64>>,
    appearance: Cell<Option<(bool, bool)>>,
}

impl Native {
    fn new(
        gpui: Retained<NSView>,
        store: &WKWebsiteDataStore,
        host: Weak<RefCell<PluginWebViewHost>>,
    ) -> Option<Self> {
        let parent = gpui.window()?.contentView()?;
        let mtm = gpui.mtm();
        install_webview_key_equivalent_guard(&gpui);
        // SAFETY: 配置、消息处理器和原生视图均在其 AppKit 窗口主线程创建。
        unsafe {
            let delegate: Retained<Delegate> = msg_send![
                super(Delegate::alloc(mtm).set_ivars(DelegateState {
                    host,
                    tasks: RefCell::new(HashMap::new()),
                })),
                init
            ];
            let config = WKWebViewConfiguration::new(mtm);
            let preferences = config.preferences();
            // 页面加载白名单涵盖预连接。WebRTC 使用独立的网络路径，必须在引擎层关闭。
            if !config.respondsToSelector(sel!(_setAllowedNetworkHosts:))
                || !config.respondsToSelector(sel!(_setMediaCaptureEnabled:))
                || !preferences.respondsToSelector(sel!(_setPeerConnectionEnabled:))
                || !preferences.respondsToSelector(sel!(_setMediaDevicesEnabled:))
                || !preferences.respondsToSelector(sel!(_setScreenCaptureEnabled:))
            {
                return None;
            }
            let _: () = msg_send![&config, _setAllowedNetworkHosts: &*NSSet::<NSString>::new()];
            // WebKit 创建页面时可由配置重新启用 MediaDevices，因此配置和偏好都要关闭。
            let _: () = msg_send![&config, _setMediaCaptureEnabled: false];
            let _: () = msg_send![&preferences, _setPeerConnectionEnabled: false];
            let _: () = msg_send![&preferences, _setMediaDevicesEnabled: false];
            let _: () = msg_send![&preferences, _setScreenCaptureEnabled: false];
            if preferences.respondsToSelector(sel!(_setDNSPrefetchingEnabled:)) {
                let _: () = msg_send![&preferences, _setDNSPrefetchingEnabled: false];
            }
            config.setWebsiteDataStore(store);
            config.setURLSchemeHandler_forURLScheme(
                Some(ProtocolObject::from_ref(&*delegate)),
                &NSString::from_str(SCHEME),
            );
            let controller = config.userContentController();
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*delegate),
                &WKContentWorld::pageWorld(mtm),
                &NSString::from_str(BRIDGE),
            );
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*delegate),
                &WKContentWorld::defaultClientWorld(mtm),
                &NSString::from_str(EXTERNAL_LINK),
            );
            let view = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::ZERO,
                &config,
            );
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setHidden(true);
            parent.addSubview(&view);
            Some(Self {
                view,
                gpui,
                controller,
                _delegate: delegate,
                generation: Cell::new(None),
                appearance: Cell::new(None),
            })
        }
    }

    fn load(&self, url: &NSURL, generation: u64, palette: Palette) {
        self.generation.set(Some(generation));
        self.appearance
            .set(Some((palette.is_dark, palette.reduce_motion)));
        let source = NSString::from_str(&format!(
            "(() => {{ const generation = '{generation}'; const initialTheme = {}; {}\n }})();",
            script_json(&theme(palette)),
            include_str!("plugin_webview/bridge.js"),
        ));
        let isolated = NSString::from_str(&format!(
            "(() => {{ const generation = '{generation}'; {}\n }})();",
            include_str!("plugin_webview/isolated.js"),
        ));
        let mtm = self.gpui.mtm();
        // SAFETY: 用户脚本仅在此 WebView 的主框架页面世界注入。
        unsafe {
            self.controller.removeAllUserScripts();
            self.controller.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(mtm),
                    &source,
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                    &WKContentWorld::pageWorld(mtm),
                ),
            );
            self.controller.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(mtm),
                    &isolated,
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                    &WKContentWorld::defaultClientWorld(mtm),
                ),
            );
            self.view.loadRequest(&NSURLRequest::requestWithURL(url));
        }
    }

    fn hide(&self) {
        if !self.view.isHidden() {
            if let Some(window) = self.view.window() {
                if window.attachedSheet().is_none()
                    && window
                        .firstResponder()
                        .and_then(|responder| responder.downcast::<NSView>().ok())
                        .is_some_and(|responder| responder.isDescendantOf(&self.view))
                {
                    window.makeFirstResponder(Some(&self.gpui));
                }
            }
            self.view.setHidden(true);
        }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: 先解绑回调，再停止加载和移除原生视图。
        unsafe {
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
            self.controller.removeAllScriptMessageHandlers();
            self.controller.removeAllUserScripts();
            self.view.stopLoading();
        }
        self.view.removeFromSuperview();
    }
}

struct DelegateState {
    host: Weak<RefCell<PluginWebViewHost>>,
    tasks: RefCell<HashMap<usize, Rc<Cell<bool>>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateState]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl WKURLSchemeHandler for Delegate {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, _: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            // SAFETY: WebKit 将 AppKit 的 scheme task 回调交付给主线程。
            unsafe {
                let request = task.request();
                let Some(url) = request.URL() else {
                    task.didFailWithError(&NSError::errorWithDomain_code_userInfo(
                        &NSString::from_str("NSURLErrorDomain"),
                        -1000,
                        None,
                    ));
                    return;
                };
                let key = std::ptr::from_ref(task) as usize;
                let cancelled = Rc::new(Cell::new(false));
                self.ivars()
                    .tasks
                    .borrow_mut()
                    .insert(key, cancelled.clone());
                let resource = self.ivars().host.upgrade().ok_or(403).and_then(|host| {
                    let state = host.borrow();
                    let page = state.page.as_ref().ok_or(403)?;
                    let root = state.root.as_deref().ok_or(403)?;
                    if !page.owns(&url) {
                        return Err(403);
                    }
                    if request
                        .HTTPMethod()
                        .is_some_and(|method| method.to_string() != "GET")
                    {
                        return Err(405);
                    }
                    local_resource(root, &url)
                });
                let (status, mime, data) = match resource {
                    Ok((mime, data)) => (200, mime, data),
                    Err(status) => (status, "text/plain; charset=utf-8", Vec::new()),
                };
                let headers = NSDictionary::from_slices(
                    &[
                        &*NSString::from_str("Content-Type"),
                        &*NSString::from_str("Content-Security-Policy"),
                        &*NSString::from_str("Cache-Control"),
                        &*NSString::from_str("X-DNS-Prefetch-Control"),
                    ],
                    &[
                        &*NSString::from_str(mime),
                        &*NSString::from_str(CSP),
                        &*NSString::from_str("no-store"),
                        &*NSString::from_str("off"),
                    ],
                );
                if let Some(response) =
                    NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
                        NSHTTPURLResponse::alloc(),
                        &url,
                        status as isize,
                        Some(&NSString::from_str("HTTP/1.1")),
                        Some(&headers),
                    )
                {
                    task.didReceiveResponse(&response);
                    if !cancelled.get() && !data.is_empty() {
                        task.didReceiveData(&NSData::from_vec(data));
                    }
                    let active = self.ivars().tasks.borrow_mut().remove(&key).is_some();
                    if active {
                        task.didFinish();
                    }
                } else {
                    self.ivars().tasks.borrow_mut().remove(&key);
                    task.didFailWithError(&NSError::errorWithDomain_code_userInfo(
                        &NSString::from_str("NSURLErrorDomain"),
                        -1011,
                        None,
                    ));
                }
            }
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            let key = std::ptr::from_ref(task) as usize;
            if let Some(cancelled) = self.ivars().tasks.borrow_mut().remove(&key) {
                cancelled.set(true);
            }
        }
    }

    unsafe impl WKNavigationDelegate for Delegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn navigation(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let url = unsafe { action.request().URL() };
            let allowed = url.as_ref().is_some_and(|url| self.owns(url))
                && unsafe {
                    action
                        .targetFrame()
                        .is_some_and(|frame| frame.isMainFrame())
                };
            decide.call((if allowed {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn started(&self, view: &WKWebView, _: Option<&WKNavigation>) {
            if let Some(host) = self.ivars().host.upgrade() {
                let mut host = host.borrow_mut();
                if let Some(native) = host.native.as_ref().filter(|native| &*native.view == view) {
                    native.hide();
                    host.document = None;
                    host.document_loaded = false;
                }
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, view: &WKWebView, _: Option<&WKNavigation>) {
            if let Some(host) = self.ivars().host.upgrade() {
                let mut host = host.borrow_mut();
                if host
                    .native
                    .as_ref()
                    .is_some_and(|native| &*native.view == view)
                    && unsafe { view.URL() }
                        .is_some_and(|url| host.page.as_ref().is_some_and(|page| page.owns(&url)))
                {
                    host.document_loaded = true;
                    host.flush_loading_events();
                }
            }
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn terminated(&self, view: &WKWebView) {
            if let Some(host) = self.ivars().host.upgrade() {
                let mut state = host.borrow_mut();
                if state
                    .native
                    .as_ref()
                    .is_some_and(|native| &*native.view == view)
                {
                    state.document = None;
                    state.document_loaded = false;
                    state.loading_events.clear();
                    state.native = None;
                    if state.page.is_some() {
                        state.reloads += 1;
                        state.failed = state.reloads > RELOAD_LIMIT;
                        if let Some(redraw) = &state.redraw {
                            redraw();
                        }
                    }
                }
            }
        }
    }

    unsafe impl WKUIDelegate for Delegate {
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn new_window(
            &self,
            _: &WKWebView,
            _: &WKWebViewConfiguration,
            _: &WKNavigationAction,
            _: &WKWindowFeatures,
        ) -> *mut WKWebView {
            std::ptr::null_mut()
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn deny_file_chooser(
            &self,
            _: &WKWebView,
            _: &WKOpenPanelParameters,
            _: &WKFrameInfo,
            complete: &DynBlock<dyn Fn(*mut objc2_foundation::NSArray<NSURL>)>,
        ) {
            complete.call((std::ptr::null_mut(),));
        }
    }

    unsafe impl WKScriptMessageHandler for Delegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn script_message(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            let frame = unsafe { message.frameInfo() };
            if !unsafe { frame.isMainFrame() } {
                return;
            }
            let Some(url) = (unsafe { frame.request().URL() }) else {
                return;
            };
            let Some(host) = self.ivars().host.upgrade() else {
                return;
            };
            let mut state = host.borrow_mut();
            let Some(page) = state.page.as_ref().filter(|page| page.owns(&url)) else {
                return;
            };
            let Some(native) = &state.native else {
                return;
            };
            if !unsafe { message.webView() }.is_some_and(|view| view == native.view) {
                return;
            }
            let Ok(body) = (unsafe { message.body() }).downcast::<NSString>() else {
                return;
            };
            let name = unsafe { message.name() }.to_string();
            let world = unsafe { message.world() };
            if name == EXTERNAL_LINK
                && world == unsafe { WKContentWorld::defaultClientWorld(self.mtm()) }
            {
                let Ok(link) = serde_json::from_str::<ExternalLink>(&body.to_string()) else {
                    return;
                };
                if link.generation == state.generation.to_string()
                    && state.document.is_some()
                    && url::Url::parse(&link.url)
                        .is_ok_and(|url| matches!(url.scheme(), "http" | "https" | "mailto"))
                {
                    #[cfg(test)]
                    state.opened_links.push(link.url);
                    #[cfg(not(test))]
                    std::thread::spawn(move || {
                        if let Err(error) = WebView::open_in_browser(&link.url) {
                            eprintln!("打开插件外链失败：{error}");
                        }
                    });
                }
                return;
            }
            if name != BRIDGE || world != unsafe { WKContentWorld::pageWorld(self.mtm()) } {
                return;
            }
            let Ok(message) = serde_json::from_str::<BridgeMessage>(&body.to_string()) else {
                return;
            };
            let generation = state.generation;
            if message.generation != generation.to_string() {
                return;
            }
            let (id, request) = match message.request {
                MessageKind::Hello => {
                    native.view.setHidden(state.occluded);
                    native.appearance.set(None);
                    state.document = Some(message.page);
                    state.flush_loading_events();
                    if let Some(redraw) = &state.redraw {
                        redraw();
                    }
                    return;
                }
                MessageKind::Init { id } => (id, Ok(PluginWebRequest::Init)),
                MessageKind::Invoke { id, method, params } => {
                    let method = method.as_str().filter(|method| {
                        method.contains('.')
                            && method.split('.').all(|part| {
                                !part.is_empty()
                                    && part
                                        .bytes()
                                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                            })
                    });
                    let request = match method {
                        Some(method) if params.is_object() => {
                            Ok(PluginWebRequest::Invoke(method.into(), params))
                        }
                        _ => Err(RpcError::invalid_params(
                            "RPC 方法须为限定名称，参数须为 JSON 对象",
                        )),
                    };
                    (id, request)
                }
            };
            if state.document.as_deref() != Some(&message.page) {
                return;
            }
            let request = match request {
                Ok(request) => request,
                Err(error) => {
                    state.deliver(json!({ "id": id, "error": error }));
                    return;
                }
            };
            let plugin = page.id.clone();
            let dispatch = state.dispatch.clone();
            drop(state);
            if let Some(dispatch) = dispatch {
                let weak = Rc::downgrade(&host);
                let document = message.page;
                dispatch(
                    plugin.clone(),
                    generation,
                    request,
                    Box::new(move |result| {
                        if let Some(host) = weak.upgrade() {
                            let host = host.borrow();
                            if host.is_current(&plugin, generation)
                                && host.document.as_ref() == Some(&document)
                            {
                                host.deliver(match result {
                                    Ok(result) => json!({ "id": id, "result": result }),
                                    Err(error) => json!({ "id": id, "error": error }),
                                });
                            }
                        }
                    }),
                );
            }
        }
    }
);

impl Delegate {
    fn owns(&self, url: &NSURL) -> bool {
        self.ivars().host.upgrade().is_some_and(|host| {
            host.borrow()
                .page
                .as_ref()
                .is_some_and(|page| page.owns(url))
        })
    }
}

fn local_resource(root: &Path, url: &NSURL) -> Result<(&'static str, Vec<u8>), i32> {
    let parts =
        NSURLComponents::componentsWithURL_resolvingAgainstBaseURL(url, false).ok_or(400)?;
    let decoded = parts
        .percentEncodedPath()
        .and_then(|path| path.stringByRemovingPercentEncoding())
        .ok_or(400)?
        .to_string();
    let relative = decoded.strip_prefix('/').ok_or(400)?;
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains(['\\', '\0'])
        || relative.split('/').any(|part| part == "..")
    {
        return Err(403);
    }
    let path = root.join(relative).canonicalize().map_err(|_| 404)?;
    if path == root || !path.starts_with(root) {
        return Err(403);
    }
    if !path.is_file() {
        return Err(404);
    }
    let extension = Path::new(relative)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mime = match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "avif" => "image/avif",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    };
    let data = fs::read(path).map_err(|_| 404)?;
    if extension == "html" || extension == "htm" {
        let html = std::str::from_utf8(&data).map_err(|_| 415)?;
        let html = html.trim_start_matches('\u{feff}');
        // 在任何插件标记之前安装 CSP，同时保留有效的 doctype 和标准布局模式。
        let insertion = html
            .trim_start()
            .get(..9)
            .filter(|prefix| prefix.eq_ignore_ascii_case("<!doctype"))
            .and_then(|_| html.find('>'))
            .map_or(0, |end| end + 1);
        let (before, after) = html.split_at(insertion);
        let after = remove_static_network_hints(after);
        return Ok((
            mime,
            format!(
                "{before}<meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">{after}"
            )
            .into_bytes(),
        ));
    }
    Ok((mime, data))
}

fn remove_static_network_hints(html: &str) -> std::borrow::Cow<'_, str> {
    static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
        let attrs = r#"(?:[^"'<>]|"[^"]*"|'[^']*')*"#;
        let raw = [
            "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes",
            "noscript",
        ]
        .map(|name| format!(r"<{name}\b{attrs}>.*?(?:</{name}\s*>|$)"))
        .join("|");
        Regex::new(&format!(r"(?is)<!--.*?(?:-->|$)|{raw}|<plaintext\b.*|<link(?P<link>[\t\n\x0c\r /]{attrs})>|</?[a-z]{attrs}>")).unwrap()
    });
    static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)([^\s/="'<>]+)(?:[\t\n\x0c\r ]*=[\t\n\x0c\r ]*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?"#).unwrap()
    });
    MARKUP.replace_all(html, |tag: &regex::Captures<'_>| {
        let matched = tag.get(0).unwrap().as_str();
        let Some(link) = tag.name("link") else {
            return matched.to_owned();
        };
        let mut rel = None;
        let mut href = None;
        for attribute in ATTRIBUTE.captures_iter(link.as_str()) {
            let value = (2..=4)
                .find_map(|index| attribute.get(index))
                .map_or("", |value| value.as_str());
            if attribute[1].eq_ignore_ascii_case("rel") {
                rel.get_or_insert(value);
            } else if attribute[1].eq_ignore_ascii_case("href") {
                href.get_or_insert(value);
            }
        }
        if href.is_some_and(|href| {
            let href = href.trim();
            href.starts_with("//") || url::Url::parse(href).is_ok_and(|url| url.scheme() != SCHEME)
        }) && rel.is_some_and(|rel| {
            rel.split_ascii_whitespace().any(|rel| {
                ["preconnect", "dns-prefetch", "prefetch", "prerender"]
                    .iter()
                    .any(|hint| rel.eq_ignore_ascii_case(hint))
            })
        }) {
            String::new()
        } else {
            matched.to_owned()
        }
    })
}

fn script_json(value: &Value) -> String {
    value
        .to_string()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn theme(palette: Palette) -> Value {
    let (mode, css) = palette.widget_theme();
    let tokens = css
        .split_once('}')
        .map_or(css.as_str(), |(tokens, _)| tokens);
    let css = format!(
        "{}}}{CRISP_WEB_CSS}",
        tokens
            .replace("--", "--tether-")
            .replace("--tether-tether-", "--tether-")
    );
    json!({
        "theme": mode,
        "css": css,
        "motion_mode": tether_plugins::PluginMotionMode::from_reduced(palette.reduce_motion),
        "reduce_motion": palette.reduce_motion,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::webview::tests::{
        evaluate_editor_script, native_test_window, wait_on_main_run_loop,
    };
    use gpui_kit::{point, size};
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSTextView, NSWindow};
    use std::sync::Arc;
    use tether_core::{SqliteStore, TetherRuntime};
    use tether_plugins::{
        settings::{MemorySecretStore, PluginSettingsStore},
        PluginHost,
    };

    fn fixture(root: &Path, id: &str, html: &str) -> PluginPage {
        let directory = root.join(id);
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("index.html"), html).unwrap();
        fs::write(
            directory.join("plugin.toml"),
            format!(
                r#"
protocol_version = 3
id = "{id}"
version = "1"
name = "{id}"
slots = ["main_view"]
[entries.rail]
icon = "blocks"
label = "{id}"
target = "main_view"
[webview]
entry = "index.html"
"#
            ),
        )
        .unwrap();
        PluginPage {
            id: id.into(),
            directory,
            entry: "index.html".into(),
        }
    }

    fn paint(
        host: &Rc<RefCell<PluginWebViewHost>>,
        gpui: &Retained<NSView>,
        dark: bool,
        occluded: bool,
        dispatch: &Dispatch,
    ) -> Retained<WKWebView> {
        PluginWebViewHost::paint(
            host,
            gpui.clone(),
            Bounds::new(point(px(10.), px(20.)), size(px(400.), px(280.))),
            Palette::new(dark),
            occluded,
            dispatch.clone(),
            Rc::new(|| {}),
        );
        host.borrow().native.as_ref().unwrap().view.clone()
    }

    fn wait_title(view: &WKWebView, expected: &str) {
        wait_on_main_run_loop(expected, || {
            // SAFETY: 测试在 AppKit 主线程观察 WebKit 页面标题。
            unsafe { view.title() }
                .is_some_and(|title| title.to_string() == expected)
                .then_some(())
        });
    }

    fn test_window() -> (Retained<NSWindow>, Retained<NSView>) {
        let mtm = MainThreadMarker::new().unwrap();
        let window = native_test_window(mtm);
        let content = window.contentView().unwrap();
        let gpui = NSTextView::initWithFrame(NSTextView::alloc(mtm), content.bounds())
            .into_super()
            .into_super();
        content.addSubview(&gpui);
        (window, gpui)
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn plugin_webview_loads_local_resources_with_csp() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let remote = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        remote.set_nonblocking(true).unwrap();
        let remote_url = format!("http://{}/remote", remote.local_addr().unwrap());
        let html = r#"<!doctype html><title>加载中</title>
<link rel="stylesheet" href="local.css">
<script>
const blocked = [];
document.addEventListener("securitypolicyviolation", (e) => blocked.push(e.effectiveDirective));
</script>
<script src="local.js"></script>
<script src="tether-plugin://other/cross.js"></script>
<script src="%2e%2e%2foutside.js"></script>
<script src="symlink.js"></script>
<script src="REMOTE_URL"></script>
<div id="target">本地资源</div>
<script type="module">
import { marker } from "./module.js";
window.moduleMarker = marker;
try {
  window.dataMarker = (await (await fetch("./data.json")).json()).marker;
} catch (e) { window.dataMarker = String(e); }
try { await fetch("REMOTE_URL"); } catch {}
document.title = "资源检查完成";
</script>"#
            .replace("REMOTE_URL", &remote_url);
        let page = fixture(root.path(), "local", &html);
        let other = fixture(root.path(), "other", "<title>其他插件</title>");
        fs::write(
            page.directory.join("local.css"),
            "#target{color:rgb(1, 2, 3)}",
        )
        .unwrap();
        fs::write(page.directory.join("local.js"), "window.localMarker = 7").unwrap();
        fs::write(page.directory.join("module.js"), "export const marker = 8").unwrap();
        fs::write(page.directory.join("data.json"), r#"{"marker":9}"#).unwrap();
        fs::write(page.directory.join("cross.js"), "window.crossMarker = 1").unwrap();
        fs::write(other.directory.join("cross.js"), "window.crossMarker = 2").unwrap();
        fs::write(root.path().join("outside.js"), "window.outsideMarker = 3").unwrap();
        std::os::unix::fs::symlink(
            root.path().join("outside.js"),
            page.directory.join("symlink.js"),
        )
        .unwrap();

        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        PluginWebViewHost::activate(&host, Some(page)).unwrap();
        let dispatch: Dispatch = Rc::new(|_, _, _, _| panic!("资源测试无需调用 RPC"));
        let view = paint(&host, &gpui, false, false, &dispatch);
        wait_title(&view, "资源检查完成");
        assert_eq!(
            evaluate_editor_script(
                &view,
                r#"JSON.stringify([
                window.localMarker, window.crossMarker, window.outsideMarker,
                getComputedStyle(document.querySelector('#target')).color, window.moduleMarker,
                window.dataMarker, blocked.includes('script-src-elem'), blocked.includes('connect-src')
            ])"#
            ),
            r#"[7,null,null,"rgb(1, 2, 3)",8,9,true,true]"#,
        );
        assert_eq!(
            remote.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn plugin_webview_does_not_open_scripted_links() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let page = fixture(
            root.path(),
            "external",
            r#"<!doctype html><title>外链</title>
<a id="external" href="https://example.invalid/" target="_blank">外链</a>
<a id="same-window" href="mailto:test@example.invalid">邮件</a>
<a id="http" href="http://example.invalid/">HTTP</a>"#,
        );
        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        PluginWebViewHost::activate(&host, Some(page)).unwrap();
        let dispatch: Dispatch = Rc::new(|_, _, _, _| panic!("外链测试无需调用 RPC"));
        let view = paint(&host, &gpui, false, false, &dispatch);
        wait_title(&view, "外链");
        evaluate_editor_script(
            &view,
            r#"
            if (window.webkit.messageHandlers.tetherPluginExternalLink) {
                throw new Error("页面世界不能访问外链消息处理器");
            }
            for (const link of document.links) {
                link.click();
                link.dispatchEvent(new MouseEvent('auxclick', { button: 1, bubbles: true, composed: true }));
            }
            setTimeout(() => document.title = "脚本点击完成", 200);
            'started'
        "#,
        );
        wait_title(&view, "脚本点击完成");
        assert!(host.borrow().opened_links.is_empty());
        assert_eq!(
            evaluate_editor_script(&view, "location.protocol"),
            "tether-plugin:"
        );
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn plugin_webview_network_hints_make_no_loopback_connections() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let html = r#"<!doctype html><title>预连接检查</title>
<link id="static-preconnect" REL="PRECONNECT" href="LOOPBACK">
<link id="static-dns" href='LOOPBACK' rel=dns-prefetch>
<link id="static-prefetch" rel="alternate prefetch" href="LOOPBACK">
<link id="static-prerender" rel="prerender" href="LOOPBACK">
<script>
setTimeout(() => {
    for (const rel of ['preconnect', 'dns-prefetch', 'prefetch', 'prerender']) {
        const link = document.createElement("link");
        link.rel = rel;
        link.href = "LOOPBACK";
        document.head.append(link);
        // 在 DOM 观察器运行前触发的属性变更也必须留在沙箱内。
        link.href = "LOOPBACK" + rel;
    }
    setTimeout(() => document.title = "动态插入完成", 0);
}, 0);
</script>"#
            .replace("LOOPBACK", &address);
        let page = fixture(root.path(), "network-hints", &html);
        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        PluginWebViewHost::activate(&host, Some(page)).unwrap();
        let dispatch: Dispatch = Rc::new(|_, _, _, _| panic!("预连接测试无需调用 RPC"));
        let view = paint(&host, &gpui, false, false, &dispatch);
        wait_title(&view, "动态插入完成");
        assert_eq!(
            evaluate_editor_script(
                &view,
                "String(document.querySelectorAll('link[rel]').length)"
            ),
            "0"
        );

        let until = std::time::Instant::now() + Duration::from_secs(1);
        let mut connections = 0;
        wait_on_main_run_loop("回环端口预连接观察", || {
            loop {
                match listener.accept() {
                    Ok(_) => connections += 1,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(error) => panic!("无法读取回环连接：{error}"),
                }
            }
            (std::time::Instant::now() >= until).then_some(())
        });
        assert_eq!(connections, 0);
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn plugin_webview_disables_webrtc() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let page = fixture(
            root.path(),
            "webrtc-disabled",
            "<!doctype html><title>WebRTC</title>",
        );
        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        PluginWebViewHost::activate(&host, Some(page)).unwrap();
        let dispatch: Dispatch = Rc::new(|_, _, _, _| panic!("WebRTC 测试无需调用 RPC"));
        let view = paint(&host, &gpui, false, false, &dispatch);
        wait_on_main_run_loop("插件页面加载完成", || {
            host.borrow().document_loaded.then_some(())
        });

        assert_eq!(
            evaluate_editor_script(
                &view,
                r#"JSON.stringify([
                location.protocol,
                typeof window.RTCPeerConnection,
                typeof window.webkitRTCPeerConnection,
                typeof window.RTCDataChannel,
                typeof navigator.mediaDevices
            ])"#
            ),
            r#"["tether-plugin:","undefined","undefined","undefined","undefined"]"#,
        );
        assert_eq!(
            evaluate_editor_script(
                &view,
                r#"(() => {
            try { new window.RTCPeerConnection(); return 'constructed'; }
            catch (error) { return error.name; }
        })()"#
            ),
            "TypeError"
        );
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn plugin_webview_bridges_requests_events_and_filters_old_pages() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let html = r#"<!doctype html><title>加载中</title><script>
const tether = window.tether;
window.received = null;
tether.on("ui.slot_state", (params) => window.slotState = params);
const off = tether.on("app.changed", (params) => {
  window.received = params;
  off();
});
window.themeChanges = [];
window.addEventListener("themechange", ({detail}) => window.themeChanges.push(detail.theme));
(async () => {
  const first = tether.ready();
  const init = await first;
  const topics = await tether.subscribe(["sessions"]);
  const list = await tether.invoke("core.list_workspaces");
  const error = await tether.postMessage(null).catch(e => [e.code, e.message]);
  const invalid = await Promise.all([
      tether.invoke(null), tether.invoke(""), tether.invoke("core.list_workspaces", []),
      tether.invoke("core.list_workspaces", null),
      tether.invoke("core.list_workspaces", {toJSON: () => "scalar"}),
  ].map(promise => promise.catch(e => e.code)));
  const stringify = JSON.stringify;
  JSON.stringify = msg => stringify({...msg, method: 3});
  const invalidWire = tether.invoke("core.list_workspaces").catch(e => e.code);
  JSON.stringify = stringify;
  invalid.push(await invalidWire);
  window.result = [init.plugin_id, init.protocol_version, first === tether.ready(), topics.topics, list, error, invalid];
  window.outcome = null;
  tether.invoke("test.pending").then(value => window.outcome = value);
  document.title = init.plugin_id;
})();
</script>"#;
        let first = fixture(root.path(), "first", html);
        let second = fixture(root.path(), "second", html);
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let plugins = PluginHost::discover_in_with_settings(
            runtime,
            [root.path()],
            PluginSettingsStore::new(
                root.path().join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
        );
        assert!(plugins.discovery_issues().is_empty());
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let pending = Rc::new(RefCell::new(Vec::<PluginWebReply>::new()));
        let replies = pending.clone();
        let dispatch: Dispatch = Rc::new(move |id, _, request, reply| match request {
            PluginWebRequest::Init => {
                plugins.set_active_webview(Some(&id)).unwrap();
                reply(plugins.webview_init_payload(&id));
            }
            PluginWebRequest::Invoke(method, _) if method == "test.pending" => {
                replies.borrow_mut().push(reply);
            }
            PluginWebRequest::Invoke(method, params) => {
                reply(executor.block_on(plugins.call_webview_rpc(&id, &method, params)));
            }
        });
        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        let old_generation = PluginWebViewHost::activate(&host, Some(first)).unwrap();
        host.borrow_mut().event(
            old_generation,
            PluginWebViewEvent {
                plugin_id: "first".into(),
                event: "ui.slot_state".into(),
                params: json!({"slot": "main_view", "visible": true}),
            },
        );
        let view = paint(&host, &gpui, false, false, &dispatch);
        wait_title(&view, "first");
        let result: Value = serde_json::from_str(&evaluate_editor_script(
            &view,
            "JSON.stringify(window.result)",
        ))
        .unwrap();
        assert_eq!(result[0], "first");
        assert_eq!(result[1], 3);
        assert_eq!(result[2], true);
        assert_eq!(result[3], json!(["sessions"]));
        assert_eq!(result[4], json!([]));
        assert_eq!(
            evaluate_editor_script(&view, "String(window.slotState.visible)"),
            "true"
        );
        assert_eq!(result[5][0], "unavailable");
        assert_eq!(result[5][1], "插件没有子进程");
        assert_eq!(result[6], json!(vec!["invalid_params"; 6]));

        let generation = PluginWebViewHost::activate(&host, Some(second)).unwrap();
        let second = paint(&host, &gpui, true, false, &dispatch);
        assert_eq!(Retained::as_ptr(&view), Retained::as_ptr(&second));
        wait_title(&view, "second");
        wait_on_main_run_loop("两页均提交 RPC", || {
            (pending.borrow().len() == 2).then_some(())
        });
        let old = pending.borrow_mut().remove(0);
        old(Ok(json!("旧页面")));
        host.borrow_mut().event(
            old_generation,
            PluginWebViewEvent {
                plugin_id: "second".into(),
                event: "app.changed".into(),
                params: json!("旧事件"),
            },
        );
        assert_eq!(
            evaluate_editor_script(&view, "JSON.stringify([window.outcome, window.received])"),
            "[null,null]"
        );

        let reply = pending.borrow_mut().remove(0);
        reply(Ok(
            json!({"__proto__": "有效的 JSON 键", "text": "新页面\u{2028}\u{2029}"}),
        ));
        for params in [json!("当前事件"), json!("已取消订阅")] {
            host.borrow_mut().event(
                generation,
                PluginWebViewEvent {
                    plugin_id: "second".into(),
                    event: "app.changed".into(),
                    params,
                },
            );
        }
        let result = evaluate_editor_script(
            &view,
            r#"JSON.stringify([
            outcome.text, received, document.documentElement.classList.contains("dark"),
            Object.hasOwn(outcome, "__proto__"), outcome.__proto__,
            !!getComputedStyle(document.documentElement).getPropertyValue("--tether-background")
        ])"#,
        );
        assert_eq!(
            serde_json::from_str::<Value>(&result).unwrap(),
            json!([
                "新页面\u{2028}\u{2029}",
                "当前事件",
                true,
                true,
                "有效的 JSON 键",
                true
            ])
        );
        paint(&host, &gpui, false, false, &dispatch);
        assert_eq!(
            evaluate_editor_script(&view, "JSON.stringify(window.themeChanges)"),
            r#"["light"]"#
        );
        evaluate_editor_script(&view,
            "window.motionChanges = []; window.addEventListener('motionchange', event => motionChanges.push(event.detail)); 'ready';");
        crate::webview::tests::install_motion_style_fixture(&view);
        crate::webview::tests::assert_web_motion_style(&view, false);
        let mut crisp = Palette::new(false);
        crisp.reduce_motion = true;
        PluginWebViewHost::paint(
            &host,
            gpui.clone(),
            Bounds::new(point(px(10.), px(20.)), size(px(400.), px(280.))),
            crisp,
            false,
            dispatch.clone(),
            Rc::new(|| {}),
        );
        crate::webview::tests::assert_web_motion_style(&view, true);
        let motion = evaluate_editor_script(
            &view,
            r#"JSON.stringify([
            document.documentElement.dataset.motion,
            getComputedStyle(document.documentElement).getPropertyValue("--tether-duration-normal"),
            motionChanges
        ])"#,
        );
        assert_eq!(
            serde_json::from_str::<Value>(&motion).unwrap(),
            json!(["crisp", "0ms", [{"motion_mode":"crisp","reduce_motion":true}]]),
        );
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn plugin_webview_retains_occluded_state_and_releases_on_idle() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let page = fixture(
            root.path(),
            "focus",
            "<title>焦点</title><input id='editor'>",
        );
        let right_after = fixture(root.path(), "quick-return", "<title>重新打开</title>");
        let host = Rc::new(RefCell::new(PluginWebViewHost::with_idle_timeout(
            Duration::from_millis(80),
        )));
        let dispatch: Dispatch = Rc::new(|_, _, _, _| panic!("焦点测试无需调用 RPC"));
        PluginWebViewHost::activate(&host, Some(page)).unwrap();
        let view = paint(&host, &gpui, false, false, &dispatch);
        wait_title(&view, "焦点");
        assert!(!view.isHidden());
        assert_eq!(
            evaluate_editor_script(&view, "document.querySelector('input').value = '保留'"),
            "保留"
        );
        let editor = NSTextView::initWithFrame(NSTextView::alloc(gpui.mtm()), NSRect::ZERO);
        view.addSubview(&editor);
        assert!(window.makeFirstResponder(Some(&editor)));
        paint(&host, &gpui, false, true, &dispatch);
        assert!(view.isHidden());
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        paint(&host, &gpui, false, false, &dispatch);
        assert!(!view.isHidden());
        assert_eq!(
            evaluate_editor_script(&view, "document.querySelector('input').value"),
            "保留"
        );

        assert!(window.makeFirstResponder(Some(&editor)));
        PluginWebViewHost::activate(&host, None).unwrap();
        assert!(view.isHidden());
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        PluginWebViewHost::activate(&host, Some(right_after)).unwrap();
        assert_eq!(paint(&host, &gpui, false, false, &dispatch), view);
        wait_title(&view, "重新打开");

        PluginWebViewHost::activate(&host, None).unwrap();
        wait_on_main_run_loop("闲置释放插件网页", || {
            host.borrow().native.is_none().then_some(())
        });
        assert!(unsafe { view.superview() }.is_none());
        assert!(unsafe { view.navigationDelegate() }.is_none());
        assert!(unsafe { view.UIDelegate() }.is_none());
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn plugin_webview_rebuilds_after_termination_with_a_limit() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let page = fixture(root.path(), "Recovery_Plugin", "<title>重新加载</title>");
        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        let dispatch: Dispatch = Rc::new(|_, _, _, _| panic!("重载测试无需调用 RPC"));
        PluginWebViewHost::activate(&host, Some(page)).unwrap();
        let mut view = paint(&host, &gpui, false, false, &dispatch);
        for attempt in 0..=RELOAD_LIMIT {
            wait_title(&view, "重新加载");
            let delegate = host.borrow().native.as_ref().unwrap()._delegate.clone();
            // SAFETY: 在真实 WebView 上模拟 WebKit 给主线程代理的进程终止回调。
            let _: () =
                unsafe { msg_send![&delegate, webViewWebContentProcessDidTerminate: &*view] };
            assert!(host.borrow().native.is_none());
            assert!(unsafe { view.superview() }.is_none());
            if attempt < RELOAD_LIMIT {
                let replacement = paint(&host, &gpui, false, false, &dispatch);
                assert_ne!(Retained::as_ptr(&view), Retained::as_ptr(&replacement));
                view = replacement;
            }
        }
        assert!(host.borrow().failed());
        window.close();
    }
}
