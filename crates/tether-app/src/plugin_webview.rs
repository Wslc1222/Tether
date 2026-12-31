//! 插件主视图的单一原生 WebView。所有 WebKit 对象均由主线程持有。

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock,
    },
    time::Duration,
};

use block2::{DynBlock, RcBlock};
use gpui_kit::{Bounds, Pixels};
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
    ui::palette::{AppearanceKey, Palette},
    webview::{detach_webview, install_webview_key_equivalent_guard, layout_webview},
};

#[path = "plugin_webview/files.rs"]
mod files;

const SCHEME: &str = "tether-plugin";
const BRIDGE: &str = "tetherPlugin";
const EXTERNAL_LINK: &str = "tetherPluginExternalLink";
const CSP: &str = concat!(
    "default-src 'self' tether-plugin:; ",
    "script-src 'self' 'unsafe-inline' tether-plugin:; ",
    "style-src 'self' 'unsafe-inline' tether-plugin:; ",
    "img-src 'self' tether-plugin: data: blob:; font-src 'self' tether-plugin: data: blob:; ",
    "connect-src 'self' tether-plugin:; media-src 'self' tether-plugin: blob:; frame-src 'self' tether-plugin: blob:; object-src 'self' tether-plugin: blob:; base-uri 'self'; form-action 'none';"
);
const RELOAD_LIMIT: u8 = 2;
const MAX_LOADING_EVENTS: usize = 128;

#[derive(PartialEq, Eq)]
pub(crate) struct PluginPage {
    pub(crate) id: String,
    pub(crate) restart_count: u64,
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
    Guard {
        enabled: bool,
    },
    Flushed {
        token: u64,
        ok: bool,
    },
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
    files: VecDeque<files::Grant>,
    pdf_cache: Arc<std::sync::Mutex<files::PdfCache>>,
    page: Option<PluginPage>,
    root: Option<PathBuf>,
    generation: u64,
    document: Option<String>,
    document_loaded: bool,
    guarded: bool,
    flush_token: u64,
    flush: Option<tokio::sync::oneshot::Sender<bool>>,
    loading_events: VecDeque<PluginWebViewEvent>,
    native: Option<Native>,
    store: Option<Retained<WKWebsiteDataStore>>,
    idle: Option<Retained<NSTimer>>,
    idle_timeout: Duration,
    reloads: u8,
    failed: bool,
    bounds: Bounds<Pixels>,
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
            files: VecDeque::new(),
            pdf_cache: Default::default(),
            page: None,
            root: None,
            generation: 0,
            document: None,
            document_loaded: false,
            guarded: false,
            flush_token: 0,
            flush: None,
            loading_events: VecDeque::new(),
            native: None,
            store: None,
            idle: None,
            idle_timeout,
            reloads: 0,
            failed: false,
            bounds: Bounds::default(),
            occluded: false,
            dispatch: None,
            redraw: None,
            #[cfg(test)]
            opened_links: Vec::new(),
        }
    }

    pub(crate) fn set_deactivation_guard(&mut self, enabled: bool) {
        self.guarded = enabled;
        if let Some(redraw) = &self.redraw {
            redraw();
        }
    }

    pub(crate) fn needs_flush(&self, target: Option<&PluginPage>) -> bool {
        self.guarded && self.page.as_ref() != target
    }

    pub(crate) fn begin_flush(&mut self) -> Option<(u64, tokio::sync::oneshot::Receiver<bool>)> {
        if !self.guarded || self.flush.is_some() {
            return None;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.flush_token += 1;
        self.flush = Some(tx);
        self.deliver(json!({"flush":self.flush_token}));
        Some((self.flush_token, rx))
    }

    pub(crate) fn finish_flush(&mut self, token: u64, confirmed: bool) -> bool {
        if self.flush_token != token {
            return false;
        }
        self.flush = None;
        if confirmed {
            self.guarded = false;
        }
        confirmed
    }

    fn reset_guard(&mut self) {
        self.flush = None;
        self.flush_token += 1;
        self.guarded = false;
    }

    pub(crate) fn activate(host: &Rc<RefCell<Self>>, page: Option<PluginPage>) -> Option<u64> {
        let mut state = host.borrow_mut();
        if state.page == page || state.needs_flush(page.as_ref()) || state.flush.is_some() {
            return None;
        }
        if let Some(timer) = state.idle.take() {
            timer.invalidate();
        }
        if let Some(native) = &state.native {
            native._delegate.cancel_tasks();
            native.hide();
            // SAFETY: WebKit 在主线程停止旧页面及其资源任务。
            unsafe { native.view.stopLoading() };
        }
        if let Some(previous) = state.page.take() {
            state.revoke_files(&previous.id, None);
        }
        state.reset_guard();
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
                        host.store = None;
                        host.dispatch = None;
                        host.redraw = None;
                        host.pdf_cache.lock().unwrap().clear();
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

    pub(crate) fn occlude(&mut self) {
        self.occluded = true;
        if let Some(native) = &self.native {
            native.hide();
        }
    }

    pub(crate) fn document_ready(&self) -> bool {
        self.document_loaded && self.document.is_some() && !self.failed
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
        state.bounds = bounds;
        state.occluded = occluded;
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
        layout_webview(
            &native.view,
            &native.gpui,
            bounds,
            !occluded && state.document.is_some(),
        );
        if native.generation.get() != Some(generation) {
            let Some(url) = state.page.as_ref().and_then(PluginPage::url) else {
                state.failed = true;
                return;
            };
            native.load(&url, generation, palette);
        } else if state.document.is_some()
            && native.appearance.replace(Some(palette.key())) != Some(palette.key())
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

define_class!(
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    struct TetherPluginWebView;

    impl TetherPluginWebView {
        // 与同窗口的 GPUI 视图一致，窗口激活的第一次点击也要交给 WebKit。
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&objc2_app_kit::NSEvent>) -> bool { true }
    }
);

struct Native {
    view: Retained<WKWebView>,
    gpui: Retained<NSView>,
    controller: Retained<WKUserContentController>,
    _delegate: Retained<Delegate>,
    generation: Cell<Option<u64>>,
    appearance: Cell<Option<AppearanceKey>>,
}

impl Native {
    fn new(
        gpui: Retained<NSView>,
        store: &WKWebsiteDataStore,
        host: Weak<RefCell<PluginWebViewHost>>,
    ) -> Option<Self> {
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
            let view: Retained<TetherPluginWebView> = msg_send![
                super(TetherPluginWebView::alloc(mtm).set_ivars(())),
                initWithFrame: NSRect::ZERO, configuration: &*config
            ];
            let view = view.into_super();
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setHidden(true);
            DELEGATES.with_borrow_mut(|delegates| {
                delegates.insert(
                    Retained::as_ptr(&delegate) as usize,
                    objc2::rc::Weak::new(&*delegate),
                );
            });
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
        self.appearance.set(Some(palette.key()));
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
        detach_webview(&self.view, &self.gpui);
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self._delegate.cancel_tasks();
        DELEGATES.with_borrow_mut(|delegates| {
            delegates.remove(&(Retained::as_ptr(&self._delegate) as usize));
        });
        // SAFETY: 先解绑回调，再停止加载和移除原生视图。
        unsafe {
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
            self.controller.removeAllScriptMessageHandlers();
            self.controller.removeAllUserScripts();
            self.view.stopLoading();
        }
        self.hide();
    }
}

struct DelegateState {
    host: Weak<RefCell<PluginWebViewHost>>,
    tasks: RefCell<HashMap<usize, SchemeTask>>,
}

struct SchemeTask {
    task: Retained<ProtocolObject<dyn WKURLSchemeTask>>,
    cancelled: Arc<AtomicBool>,
}

// 后台只携带数字标识和取消标记。主线程通过弱引用找到仍挂载的代理。
thread_local! {
    static DELEGATES: RefCell<HashMap<usize, objc2::rc::Weak<Delegate>>> = RefCell::default();
}

struct Delivery {
    delegate: usize,
    key: usize,
    cancelled: Arc<AtomicBool>,
}

impl Delivery {
    fn complete(
        self,
        deliver: impl FnOnce(Self, &Delegate, &ProtocolObject<dyn WKURLSchemeTask>) + Send + 'static,
    ) {
        if self.cancelled.load(Ordering::Relaxed) {
            return;
        }
        files::enqueue(
            &objc2_foundation::NSOperationQueue::mainQueue(),
            move || {
                if self.cancelled.load(Ordering::Relaxed) {
                    return;
                }
                let Some(delegate) = DELEGATES.with_borrow(|map| map.get(&self.delegate)?.load())
                else {
                    return;
                };
                // WebKit 可在任意一次回执中同步调用 stop，调用期间不能持有 RefCell 借用。
                let task = delegate
                    .ivars()
                    .tasks
                    .borrow()
                    .get(&self.key)
                    .map(|entry| entry.task.clone());
                if let Some(task) = task {
                    deliver(self, &delegate, &task);
                }
            },
        );
    }
}

impl Delegate {
    fn cancel_tasks(&self) {
        let tasks = std::mem::take(&mut *self.ivars().tasks.borrow_mut());
        for task in tasks.values() {
            task.cancelled.store(true, Ordering::Relaxed);
        }
    }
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
                let cancelled = Arc::new(AtomicBool::new(false));
                self.ivars().tasks.borrow_mut().insert(
                    key,
                    SchemeTask {
                        task: objc2::Message::retain(task),
                        cancelled: cancelled.clone(),
                    },
                );
                let delivery = Delivery {
                    delegate: std::ptr::from_ref(self) as usize,
                    key,
                    cancelled: cancelled.clone(),
                };
                let method = request
                    .HTTPMethod()
                    .map(|m| m.to_string())
                    .unwrap_or_else(|| "GET".into());
                let mut stream = None;
                let mut pdf_page = None;
                let resource = self.ivars().host.upgrade().ok_or(403).and_then(|host| {
                    let state = host.borrow();
                    let page = state.page.as_ref().ok_or(403)?;
                    let root = state.root.as_deref().ok_or(403)?;
                    if !page.owns(&url) {
                        return Err(403);
                    }
                    if !matches!(method.as_str(), "GET" | "HEAD") {
                        return Err(405);
                    }
                    let route = decoded_route(&url)?;
                    if route.starts_with("/_html/") || route == "/_html" {
                        let response = state.html_response(&page.id, &route)?;
                        let mime = response.mime;
                        stream = Some(response);
                        return Ok((mime, Vec::new()));
                    }
                    if route.starts_with("/_file/") {
                        let range = if method == "GET" {
                            request
                                .valueForHTTPHeaderField(&NSString::from_str("Range"))
                                .map(|h| h.to_string())
                        } else {
                            None
                        };
                        let response = state.file_response(&page.id, &route, range.as_deref())?;
                        let mime = response.mime;
                        if mime == "application/pdf" {
                            if let Some(query) = url.query() {
                                pdf_page = files::page_number(&query.to_string())?;
                            }
                        }
                        stream = Some(response);
                        Ok((mime, Vec::new()))
                    } else {
                        local_resource(root, &url)
                    }
                });
                if let (Some(page), "GET") = (pdf_page, method.as_str()) {
                    self.start_pdf(
                        task,
                        delivery,
                        stream.take().expect("页码来自 PDF 响应"),
                        page,
                    );
                    return;
                }
                let (status, mime, data) = match resource {
                    Ok((mime, data)) => (stream.as_ref().map_or(200, |r| r.status), mime, data),
                    Err(status) => (status, "text/plain; charset=utf-8", Vec::new()),
                };
                let mut fields = vec![
                    ("Content-Type", mime.to_owned()),
                    (
                        "Content-Security-Policy",
                        if let Some(response) = &stream {
                            response.csp.as_deref().unwrap_or(files::FILE_CSP)
                        } else {
                            CSP
                        }
                        .to_owned(),
                    ),
                    ("Cache-Control", "no-store".into()),
                    ("X-DNS-Prefetch-Control", "off".into()),
                    ("X-Content-Type-Options", "nosniff".into()),
                ];
                if let Some(r) = &stream {
                    if r.csp.is_none() {
                        fields.push(("Accept-Ranges", "bytes".into()));
                    }
                    fields.push((
                        "Content-Length",
                        (r.region.end - r.region.start).to_string(),
                    ));
                    if let Some(range) = &r.content_range {
                        fields.push(("Content-Range", range.clone()));
                    }
                }
                let keys: Vec<_> = fields.iter().map(|(k, _)| NSString::from_str(k)).collect();
                let values: Vec<_> = fields.iter().map(|(_, v)| NSString::from_str(v)).collect();
                let headers = NSDictionary::from_slices(
                    &keys.iter().map(|k| &**k).collect::<Vec<_>>(),
                    &values.iter().map(|v| &**v).collect::<Vec<_>>(),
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
                    if let Some(stream) = stream.filter(|r| {
                        method == "GET"
                            && !r.region.is_empty()
                            && !cancelled.load(Ordering::Relaxed)
                    }) {
                        stream.read_next(delivery);
                        return;
                    }
                    if method == "GET" && !cancelled.load(Ordering::Relaxed) && !data.is_empty() {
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
            if let Some(entry) = self.ivars().tasks.borrow_mut().remove(&key) {
                entry.cancelled.store(true, Ordering::Relaxed);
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
            let allowed = unsafe { action.targetFrame() }.is_some_and(|frame| {
                url.as_ref().is_some_and(|url| {
                    let Ok(route) = decoded_route(url) else {
                        return false;
                    };
                    if route.starts_with("/_html/") || route == "/_html" {
                        return !unsafe { frame.isMainFrame() }
                            && self.owns(url)
                            && self.ivars().host.upgrade().is_some_and(|host| {
                                let state = host.borrow();
                                state
                                    .page
                                    .as_ref()
                                    .is_some_and(|page| state.html_document(&page.id, &route))
                            });
                    }
                    let resource = route.starts_with("/_file/");
                    if unsafe { frame.isMainFrame() } {
                        self.owns(url) && !resource
                    } else {
                        (resource && self.owns(url))
                            || url.absoluteString().is_some_and(|s| {
                                matches!(s.to_string().as_str(), "about:srcdoc" | "about:blank")
                            })
                    }
                })
            });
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
                    host.reset_guard();
                    host.document = None;
                    host.document_loaded = false;
                    if let Some(redraw) = &host.redraw {
                        redraw();
                    }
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
                    if let Some(redraw) = &host.redraw {
                        redraw();
                    }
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
                    state.reset_guard();
                    state.document = None;
                    state.document_loaded = false;
                    state.loading_events.clear();
                    state.native = None;
                    state.files.clear();
                    state.pdf_cache.lock().unwrap().clear();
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
            if decoded_route(&url).map_or(true, |path| {
                path.starts_with("/_file/") || path.starts_with("/_html/")
            }) {
                return;
            }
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
                    layout_webview(&native.view, &native.gpui, state.bounds, !state.occluded);
                    native.appearance.set(None);
                    state.reset_guard();
                    state.document = Some(message.page);
                    state.flush_loading_events();
                    if let Some(redraw) = &state.redraw {
                        redraw();
                    }
                    return;
                }
                MessageKind::Guard { enabled } => {
                    if state.document.as_ref() == Some(&message.page) {
                        state.set_deactivation_guard(enabled);
                    }
                    return;
                }
                MessageKind::Flushed { token, ok } => {
                    if state.document.as_ref() == Some(&message.page) && token == state.flush_token
                    {
                        if let Some(ack) = state.flush.take() {
                            let _ = ack.send(ok);
                        }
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

fn decoded_route(url: &NSURL) -> Result<String, i32> {
    let parts =
        NSURLComponents::componentsWithURL_resolvingAgainstBaseURL(url, false).ok_or(400)?;
    let decoded = parts
        .percentEncodedPath()
        .and_then(|path| path.stringByRemovingPercentEncoding())
        .ok_or(400)?
        .to_string();
    Ok(decoded)
}

fn local_resource(root: &Path, url: &NSURL) -> Result<(&'static str, Vec<u8>), i32> {
    let decoded = decoded_route(url)?;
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
    let mime = files::mime_type(Path::new(relative));
    let data = fs::read(path).map_err(|_| 404)?;
    if mime.starts_with("text/html") {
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
    let appearance = palette.appearance();
    json!({"appearance": appearance, "css": palette.web_css(&appearance, false)})
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::webview::tests::{
        evaluate_editor_script, native_test_window, wait_on_main_run_loop,
    };
    use gpui_kit::{point, px, size};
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
            restart_count: 0,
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

    #[allow(dead_code)]
    pub(crate) fn bundled_preview_renders_workspace_files_in_webkit(
        pdf_data: &[u8],
        narrow_pdf_data: &[u8],
        check_pdf: fn(&WKWebView),
    ) {
        use std::sync::mpsc;
        use tether_plugins::{BridgeFuture, HostBridge};
        use tokio::sync::oneshot;
        type Call = (String, Value, oneshot::Sender<Result<Value, RpcError>>);
        struct Bridge(mpsc::Sender<Call>);
        impl HostBridge for Bridge {
            fn call_app(&self, id: &str, method: &str, params: Value) -> BridgeFuture {
                assert_eq!(id, "file-preview");
                // WebKit 主线程同步等待页面的 invoke，外层泵无法同时为它消费 calls。
                if method == "app.get_appearance" {
                    assert_eq!(params, json!({}));
                    return Box::pin(async { Ok(json!(Palette::new(false).appearance())) });
                }
                let (send, recv) = oneshot::channel();
                self.0.send((method.into(), params, send)).unwrap();
                Box::pin(async move { recv.await.unwrap() })
            }
        }
        let (window, gpui) = test_window();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success());
        let large = root.join("large.html");
        fs::write(
            &large,
            format!(
                "<!doctype html><!--{}--><script>parent.postMessage('end-of-html','*')</script>",
                "x".repeat(675000)
            ),
        )
        .unwrap();
        let demo = root.join("demo.js");
        fs::write(&demo, "a").unwrap();
        let markdown = root.join("readme.md");
        fs::write(&markdown, "# 本地文件\n![图](pixel.svg)").unwrap();
        fs::write(root.join("pixel.svg"),r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="8"><rect width="12" height="8"/></svg>"#).unwrap();
        let html = root.join("local.html");
        fs::write(
            &html,
            "<script>parent.postMessage(typeof window.tether,'*')</script>",
        )
        .unwrap();
        let pdf = root.join("example.pdf");
        fs::write(&pdf, pdf_data).unwrap();
        let narrow = root.join("narrow.pdf");
        fs::write(&narrow, narrow_pdf_data).unwrap();
        let png = root.join("sample.png");
        use base64::Engine;
        fs::write(&png, base64::engine::general_purpose::STANDARD.decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        ).unwrap()).unwrap();
        let id = "file-preview";
        let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let workspace = runtime
            .add_workspace(&root, tether_core::AccessMode::ReadOnly)
            .unwrap();
        let (send, calls) = mpsc::channel();
        let plugins_host = Rc::new(PluginHost::discover_in_with_settings_and_bridge(
            runtime,
            [&plugins],
            PluginSettingsStore::new(
                root.join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
            Arc::new(Bridge(send)),
        ));
        plugins_host.push_app_state(tether_plugins::PluginAppState {
            active_workspace_id: Some(workspace.id),
            ..Default::default()
        });
        let executor = Rc::new(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
        );
        let mut events = plugins_host.subscribe_webview_events();
        plugins_host.set_active_webview(Some(id)).unwrap();
        assert!(executor.block_on(plugins_host.open_file(&markdown, None)));
        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        let page = || PluginPage {
            id: id.into(),
            directory: plugins.join(id),
            entry: "web/index.html".into(),
            restart_count: 0,
        };
        let generation = Cell::new(PluginWebViewHost::activate(&host, Some(page())).unwrap());
        let granted_png = RefCell::new(Vec::new());
        let revoked = RefCell::new(Vec::new());
        let drafts = Rc::new(RefCell::new(Vec::new()));
        let dispatch: Dispatch = {
            let drafts = drafts.clone();
            let executor = executor.clone();
            let plugins = plugins_host.clone();
            Rc::new(move |plugin, _, request, reply| {
                reply(match request {
                    PluginWebRequest::Init => plugins.webview_init_payload(&plugin),
                    PluginWebRequest::Invoke(method, params) => {
                        if method == "webview.post_message" && params["payload"]["type"] == "draft"
                        {
                            drafts
                                .borrow_mut()
                                .push(params["payload"]["content"].clone());
                        }
                        executor.block_on(plugins.call_webview_rpc(&plugin, &method, params))
                    }
                })
            })
        };
        let mut view = paint(&host, &gpui, false, false, &dispatch);
        wait_title(&view, "文件预览");
        let mut wait = |condition: &str| {
            let active = host.borrow().native.as_ref().unwrap().view.clone();
            wait_on_main_run_loop(condition, || {
                executor.block_on(async { tokio::time::sleep(Duration::from_millis(1)).await });
                while let Ok((method, params, reply)) = calls.try_recv() {
                    let result = match method.as_str() {
                        "webview.grant_html_preview" => host.borrow_mut().grant_html(
                            id,
                            Path::new(params["path"].as_str().unwrap()),
                            params["draft_content"].as_str(),
                            params["workspace"] == true,
                            None,
                        ),
                        "webview.grant_file_url" => {
                            let path = Path::new(params["path"].as_str().unwrap());
                            let grant = host.borrow_mut().grant_file(id, path);
                            if path == png {
                                granted_png.borrow_mut().push(
                                    grant.as_ref().unwrap()["url"].as_str().unwrap().to_owned(),
                                );
                            }
                            grant
                        }
                        "webview.revoke_file_url" => {
                            revoked
                                .borrow_mut()
                                .push(params["url"].as_str().unwrap().to_owned());
                            host.borrow_mut().revoke_files(id, params["url"].as_str());
                            Ok(json!({"ok":true}))
                        }
                        "app.toast" | "ui.set_right_panel" | "ui.set_command_tab" => {
                            Ok(json!({"ok":true}))
                        }
                        _ => panic!("未预期的桌面操作 {method} {params}"),
                    };
                    reply.send(result).unwrap();
                }
                while let Ok(event) = events.try_recv() {
                    host.borrow_mut().event(generation.get(), event);
                }
                (evaluate_editor_script(&active, &format!("String(Boolean({condition}))"))
                    == "true")
                    .then_some(())
            });
        };
        let flush = |pump: &mut dyn FnMut(&str)| {
            let (token, mut ack) = host.borrow_mut().begin_flush().unwrap();
            let confirmed = wait_on_main_run_loop("预览草稿同步", || {
                pump("true");
                ack.try_recv().ok()
            });
            assert!(host.borrow_mut().finish_flush(token, confirmed));
        };
        wait("document.querySelector('article img')?.naturalWidth===12");
        // 持久右栏编辑时，声明式 Inspector 临时接管右栏，不再有底层 canvas 的 paint。
        let link = evaluate_editor_script(&view, "document.querySelector('article img').src");
        evaluate_editor_script(
            &view,
            r#"
            Array.from(document.querySelectorAll('#tools button, #menu button')).find(b=>b.textContent==='源码').click();
            window.field=document.querySelector('textarea');
            window.field.value='已同步';
            window.field.dispatchEvent(new Event('input'));
            'ok'"#,
        );
        wait("draftTimer===null");
        assert_eq!(drafts.borrow().last(), Some(&json!("已同步")));
        evaluate_editor_script(
            &view,
            r#"
            window.field.value+='和未同步';
            window.field.dispatchEvent(new Event('input'));
            window.changedAt=performance.now();
            'ok'"#,
        );
        wait("performance.now()-window.changedAt>=50");
        assert_eq!(drafts.borrow().len(), 1);
        assert!(PluginWebViewHost::activate(&host, Some(page())).is_none());
        host.borrow_mut().occlude();
        assert!(view.isHidden());
        assert!(host.borrow().has_grant(id, &link));
        assert_eq!(paint(&host, &gpui, false, false, &dispatch), view);
        assert!(!view.isHidden());
        assert_eq!(
            evaluate_editor_script(
                &view,
                "window.field===document.querySelector('textarea') ? window.field.value : '已重载'"
            ),
            "已同步和未同步"
        );
        wait("draftTimer===null");
        assert_eq!(drafts.borrow().last(), Some(&json!("已同步和未同步")));
        // 还原真实文件内容，继续验证相对图片及跨槽位迁移。
        evaluate_editor_script(
            &view,
            r#"
            window.field.value=doc.source;
            window.field.dispatchEvent(new Event('input'));
            Array.from(document.querySelectorAll('#tools button, #menu button')).find(b=>b.textContent==='阅读').click();
            'ok'"#,
        );
        wait("document.querySelector('article img')?.naturalWidth===12");
        use tether_plugins::PluginSlot::{CommandTab, RightPanel};
        plugins_host.set_slot_visible(id, RightPanel, true).unwrap();
        evaluate_editor_script(
            &view,
            "window.originalImage=document.querySelector('article img');'ok'",
        );
        plugins_host
            .set_slot_visible(id, RightPanel, false)
            .unwrap();
        plugins_host.set_slot_visible(id, CommandTab, true).unwrap();
        wait("document.body.classList.contains('is-tab') && window.originalImage===document.querySelector('article img')");
        evaluate_editor_script(
            &view,
            "addEventListener('message',e=>window.childBridge=e.data);'ok'",
        );
        assert!(executor.block_on(plugins_host.open_file(&html, None)));
        wait("window.childBridge==='undefined' && document.querySelector('iframe')?.sandbox.value==='allow-scripts'");
        evaluate_editor_script(
            &view,
            r#"
            window.selectMode=label=>Array.from(document.querySelectorAll('#tools button')).find(b=>b.textContent===label).click();
            selectMode('对比');'ok'
        "#,
        );
        wait("document.querySelector('.comparison.dual .add .diff-code')");
        evaluate_editor_script(
            &view,
            r#"
            const line=document.querySelector('.add .diff-code');
            line.innerText="<script>parent.postMessage('draft-ok','*')</script>";
            line.dispatchEvent(new Event('input'));
            'ok'
        "#,
        );
        plugins_host
            .set_slot_visible(id, CommandTab, false)
            .unwrap();
        plugins_host.set_slot_visible(id, RightPanel, true).unwrap();
        wait("document.body.classList.contains('is-panel') && document.querySelector('.comparison:not(.dual) .add')");
        for width in [420, 500] {
            assert_eq!(
                evaluate_editor_script(
                    &view,
                    &format!(
                        r#"
                document.body.style.width='{width}px';
                String(document.querySelectorAll('#primary #actions button').length===5 &&
                    ['header','#toolbar'].every(k=>{{
                        const row=document.querySelector(k);
                        return row.clientWidth>=row.scrollWidth && Array.from(row.querySelectorAll('button'))
                            .every(b=>b.hidden || b.getBoundingClientRect().right<=row.getBoundingClientRect().right+1);
                    }}))
            "#
                    )
                ),
                "true",
                "面板宽度 {width}"
            );
        }
        evaluate_editor_script(
            &view,
            "document.body.style.width='';selectMode('源码');'ok'",
        );
        wait("document.querySelector('textarea')?.value.includes('draft-ok')");
        evaluate_editor_script(&view, "selectMode('预览');'ok'");
        wait("window.childBridge==='draft-ok' && document.querySelector('iframe')?.src.includes('/_html/')");
        plugins_host
            .set_slot_visible(id, RightPanel, false)
            .unwrap();
        plugins_host.set_slot_visible(id, CommandTab, true).unwrap();
        wait("document.body.classList.contains('is-tab')");
        evaluate_editor_script(
            &view,
            r#"
            const originalFetch=window.fetch;
            window.pageRequests=[];
            window.fetch=(url,...args)=>{
                if(String(url).includes('?page=')) window.pageRequests.push(String(url));
                return originalFetch(url,...args);
            };
            'ok'"#,
        );
        plugins_host
            .set_slot_visible(id, CommandTab, false)
            .unwrap();
        plugins_host.set_slot_visible(id, RightPanel, true).unwrap();
        wait("document.body.classList.contains('is-panel')");
        assert!(executor.block_on(plugins_host.open_file(&pdf, None)));
        wait("document.querySelector('img.pdf-page')?.naturalWidth>0");
        check_pdf(&view);
        evaluate_editor_script(
            &view,
            r#"Array.from(document.querySelectorAll('#tools button, #menu button')).find(b=>b.getAttribute('aria-label')==='下一页').click(); 'ok'"#,
        );
        wait("Array.from(document.querySelectorAll('#tools small, #menu small')).some(s=>s.textContent==='2 / 3') && document.querySelector('img.pdf-page')?.naturalWidth>0");
        let url = evaluate_editor_script(
            &view,
            r#"
            window.second=document.querySelector('img.pdf-page');
            window.secondSrc=window.second.src;
            window.pdfUrl=window.pageRequests[1].split('?')[0];
            window.pdfUrl"#,
        );
        assert!(host.borrow().has_grant(id, &url));
        // 直接点击宿主后台标签，不经过插件发出的 slot 消息。
        plugins_host
            .set_slot_visible(id, RightPanel, false)
            .unwrap();
        plugins_host.set_slot_visible(id, CommandTab, true).unwrap();
        wait("document.body.classList.contains('is-tab')");
        assert_eq!(
            evaluate_editor_script(
                &view,
                r#"String(window.second===document.querySelector('img.pdf-page')
            && window.second.src===window.secondSrc && window.pageRequests.length===2
            && Array.from(document.querySelectorAll('#tools small, #menu small')).some(s=>s.textContent==='2 / 3'))"#
            ),
            "true"
        );
        assert!(host.borrow().has_grant(id, &url));
        evaluate_editor_script(
            &view,
            r#"
            Promise.all(['-1','0','abc','9999999999999999999999999999999'].map(async page=>
              (await fetch(window.pdfUrl+'?page='+page)).status)).then(status=>window.badPages=status.join(','));
            'ok'"#,
        );
        wait("window.badPages==='422,422,422,422'");
        // 首页面宽只有 0.01 点，位图宽度取整为零。文档可解析，仍能跳至第二页。
        assert!(executor.block_on(plugins_host.open_file(&narrow, None)));
        wait("document.querySelector('.pdf-status')?.title==='第 1 页无法绘制，共 3 页' && document.querySelector('.pdf-status').textContent==='第 1 页失败'");
        evaluate_editor_script(
            &view,
            r#"Array.from(document.querySelectorAll('#tools button, #menu button')).find(b=>b.getAttribute('aria-label')==='跳过' && !b.hidden).click(); 'ok'"#,
        );
        wait("Array.from(document.querySelectorAll('#tools small, #menu small')).some(s=>s.textContent==='2 / 3') && document.querySelector('img.pdf-page')?.naturalWidth>0");

        // 等 PDF 绘制失败提示消失，后续断言只检查图片重挂载产生的提示。
        wait("document.querySelector('#notice').hidden");
        // 后台标签被短暂隐藏时，宿主收回旧页授权，同一标签重挂载只应申请一次新授权。
        assert!(executor.block_on(plugins_host.open_file(&png, None)));
        wait("document.querySelector('.stage img')?.naturalWidth===1");
        for remount in [false, true] {
            if remount {
                let original =
                    evaluate_editor_script(&view, "document.querySelector('.stage img').src");
                let before = granted_png.borrow().len();
                flush(&mut wait);
                plugins_host
                    .set_slot_visible(id, CommandTab, false)
                    .unwrap();
                plugins_host.set_active_webview(None).unwrap();
                PluginWebViewHost::activate(&host, None);
                executor.block_on(async { tokio::time::sleep(Duration::from_millis(100)).await });
                generation.set(PluginWebViewHost::activate(&host, Some(page())).unwrap());
                plugins_host.set_active_webview(Some(id)).unwrap();
                plugins_host.set_slot_visible(id, CommandTab, true).unwrap();
                let remounted = paint(&host, &gpui, false, false, &dispatch);
                assert_eq!(remounted, view);
                wait(&format!("document.querySelector('.stage img')?.naturalWidth===1 && document.querySelector('.stage img').src!=='{original}'"));
                // 在新页面 ready 之后再往返一次，确保在途消息已处理。
                evaluate_editor_script(&view, "document.querySelector('#hidden').click();'ok'");
                wait("document.querySelector('#hidden').classList.contains('selected')");
                assert_eq!(granted_png.borrow().len(), before + 1);
                assert_eq!(
                    revoked
                        .borrow()
                        .iter()
                        .filter(|url| **url == original)
                        .count(),
                    1
                );
            }

            let current = evaluate_editor_script(&view, "document.querySelector('.stage img').src");
            assert_eq!(granted_png.borrow().last(), Some(&current));
            assert!(!revoked.borrow().contains(&current));
            assert!(host.borrow().has_grant(id, &current));
            assert_eq!(evaluate_editor_script(&view,"String(document.querySelector('#notice').hidden && document.querySelector('.stage img').naturalWidth===1)"),"true");

            // 保持插件进程和槽位不变，在真实 WKWebView 上触发 WebContent 终止回调。
            let before = granted_png.borrow().len();
            let delegate = host.borrow().native.as_ref().unwrap()._delegate.clone();
            let _: () =
                unsafe { msg_send![&delegate, webViewWebContentProcessDidTerminate: &*view] };
            assert!(host.borrow().native.is_none());
            assert!(!host.borrow().has_grant(id, &current));
            let replacement = paint(&host, &gpui, false, false, &dispatch);
            assert_ne!(Retained::as_ptr(&replacement), Retained::as_ptr(&view));
            view = replacement;
            wait_title(&view, "文件预览");
            wait("document.querySelector('.stage img')?.naturalWidth===1");
            let restored =
                evaluate_editor_script(&view, "document.querySelector('.stage img').src");
            assert_ne!(current, restored);
            assert_eq!(granted_png.borrow().len(), before + 1);
            assert_eq!(granted_png.borrow().last(), Some(&restored));
            assert!(host.borrow().has_grant(id, &restored));
            assert_eq!(
                evaluate_editor_script(&view, "String(document.querySelector('#notice').hidden)"),
                "true"
            );
        }
        // 从宿主视图开始，经 NSWindow 命中实际控件，键盘事件沿 AppKit 响应链进入 WebKit。
        use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
        use objc2_foundation::{NSPoint, NSProcessInfo, NSSize};
        window.setContentSize(NSSize::new(520., 360.));
        window.orderFront(None);
        let now = || NSProcessInfo::processInfo().systemUptime();
        let click = |selector: &str| {
            assert!(window.makeFirstResponder(Some(&gpui)));
            let rect = evaluate_editor_script(
                &view,
                &format!(
                    r#"(()=>{{
                const r=document.querySelector('{selector}').getBoundingClientRect();
                return JSON.stringify([r.left+r.width/2,r.top+r.height/2]);
            }})()"#
                ),
            );
            let [x, y]: [f64; 2] = serde_json::from_str(&rect).unwrap();
            let point = view.convertPoint_toView(NSPoint::new(x, y), None);
            for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
                let event=NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    kind,point,NSEventModifierFlags::empty(),now(),window.windowNumber(),None,1,1,1.).unwrap();
                window.sendEvent(&event);
            }
            wait_on_main_run_loop(selector, || {
                (window
                    .firstResponder()?
                    .downcast::<NSView>()
                    .ok()?
                    .isDescendantOf(&view)
                    && evaluate_editor_script(
                        &view,
                        &format!(
                            "String(document.activeElement===document.querySelector('{selector}'))"
                        ),
                    ) == "true")
                    .then_some(())
            });
        };
        let key = |chars: &str, code, modifiers| {
            let text = NSString::from_str(chars);
            for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
                let event=NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                    kind,NSPoint::ZERO,modifiers,now(),window.windowNumber(),None,&text,&text,false,code).unwrap();
                window.sendEvent(&event);
            }
        };
        plugins_host
            .set_slot_visible(id, CommandTab, false)
            .unwrap();
        plugins_host.set_slot_visible(id, RightPanel, true).unwrap();
        wait("panel");
        assert!(executor.block_on(plugins_host.open_file(&demo, None)));
        wait("doc?.name==='demo.js' && document.querySelector('#tools .segment button')");
        evaluate_editor_script(
            &view,
            "document.querySelector('#tools .segment button').click();'ok'",
        );
        for (layout, expected) in [("unified", "aa"), ("split", "aaa")] {
            if layout == "split" {
                evaluate_editor_script(
                    &view,
                    "document.querySelector('.layouts button:last-child').click();'ok'",
                );
            }
            let target = if layout == "split" {
                ".comparison.dual .add .diff-code"
            } else {
                ".comparison:not(.dual) .add .diff-code"
            };
            wait(&format!("document.querySelector('{target}')"));
            click(target);
            key("a", 0, NSEventModifierFlags::empty());
            wait(&format!("dirty && draft==='{expected}'"));
            key("s", 1, NSEventModifierFlags::Command);
            wait(&format!("!dirty && !saves.size && doc.source==='{expected}' && document.querySelector('{target}')"));
            assert_eq!(fs::read_to_string(&demo).unwrap(), expected);
        }
        evaluate_editor_script(
            &view,
            "document.querySelector('#actions button:last-child').click();'ok'",
        );
        click("#find input");
        key("a", 0, NSEventModifierFlags::empty());
        wait("query.value==='a' && hits.length>0");
        evaluate_editor_script(
            &view,
            r#"
            window.onmessage=e=>window.largeSignal=e.data;
            window.chooseHtmlMode=label=>Array.from(document.querySelectorAll('#tools .segment button')).find(b=>b.textContent===label).click();
            'ok'
        "#,
        );
        assert!(executor.block_on(plugins_host.open_file(&large, None)));
        wait("window.largeSignal==='end-of-html' && doc.large && doc.change");
        evaluate_editor_script(&view, "chooseHtmlMode('源码');'ok'");
        wait("document.querySelector('pre.html-source')?.textContent.length===524288 && document.querySelector('#warning').textContent.includes('只读') && !document.querySelector('#canvas [contenteditable],#canvas textarea')");
        evaluate_editor_script(&view, "window.largeSignal=null;chooseHtmlMode('预览');'ok'");
        wait("window.largeSignal==='end-of-html'");
        assert!(executor.block_on(plugins_host.open_file(&markdown, Some("L2C1"))));
        wait("document.querySelector('.row.target b')?.textContent==='2'");
        evaluate_editor_script(
            &view,
            r#"
            Array.from(document.querySelectorAll('#tools button, #menu button')).find(b=>b.textContent==='源码').click();
            window.field=document.querySelector('textarea');
            window.field.value='离开前的最后一次输入';
            window.field.dispatchEvent(new Event('input'));
            window.tether.on("webview.message",({payload})=>{
                if(payload.type==="sync_draft.done") window.confirmed=payload.ok;
            });
            'ok'"#,
        );
        flush(&mut wait);
        assert_eq!(
            evaluate_editor_script(&view, "String(window.confirmed)"),
            "true"
        );
        executor.block_on(plugins_host.stop_all());
        PluginWebViewHost::activate(&host, None);
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在 AppKit 主线程调用。
    pub(crate) fn visible_plugin_textarea_accepts_click_then_returns_focus() {
        use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
        use objc2_foundation::{NSPoint, NSProcessInfo, NSSize};

        define_class!(
            #[unsafe(super(NSView))]
            #[thread_kind = MainThreadOnly]
            struct TetherClickTarget;

            impl TetherClickTarget {
                #[unsafe(method(acceptsFirstMouse:))]
                fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool { true }

                #[unsafe(method(acceptsFirstResponder))]
                fn accepts_first_responder(&self) -> bool { true }

                #[unsafe(method(mouseDown:))]
                fn mouse_down(&self, event: &NSEvent) {
                    let location = event.locationInWindow();
                    let height = self.window().unwrap().contentView().unwrap().frame().size.height;
                    crate::webview::capture_gpui_click(
                        self, point(px(location.x as f32), px((height - location.y) as f32)),
                    );
                }
            }
        );
        let mtm = MainThreadMarker::new().unwrap();
        let window = native_test_window(mtm);
        let content = window.contentView().unwrap();
        // SAFETY: 在主线程创建代替 GPUI 接收 mouseDown: 的 AppKit 视图。
        let gpui: Retained<TetherClickTarget> = unsafe {
            msg_send![
                super(TetherClickTarget::alloc(mtm).set_ivars(())),
                initWithFrame: content.bounds()
            ]
        };
        let gpui = gpui.into_super();
        // 视图与窗口的原点和高度均不同，能检出把窗口坐标误当作视图坐标的问题。
        gpui.setFrame(NSRect::new(NSPoint::new(0., 14.), NSSize::new(320., 158.)));
        content.addSubview(&gpui);
        window.orderFront(None);
        assert!(window.makeFirstResponder(Some(&gpui)));
        let root = tempfile::tempdir().unwrap();
        let page = fixture(
            root.path(),
            "click-test",
            r#"<title>代码</title><textarea style="position:absolute;inset:0;width:100%;height:100%;box-sizing:border-box"></textarea>"#,
        );
        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        PluginWebViewHost::activate(&host, Some(page));
        PluginWebViewHost::paint(
            &host,
            gpui.clone(),
            Bounds::new(point(px(150.), px(32.)), size(px(170.), px(110.))),
            Palette::new(false),
            false,
            Rc::new(|_, _, _, _| panic!("测试页不调用 RPC")),
            Rc::new(|| {}),
        );
        let web = host.borrow().native.as_ref().unwrap().view.clone();
        wait_title(&web, "代码");
        assert!(!web.isHidden());
        let now = || NSProcessInfo::processInfo().systemUptime();
        let click = |x, y| {
            for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
                let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    kind, NSPoint::new(x, y), NSEventModifierFlags::empty(), now(),
                    window.windowNumber(), None, 1, 1, 1.,
                ).unwrap();
                window.sendEvent(&event);
            }
        };
        click(200., 44.);
        wait_on_main_run_loop("直接点击 textarea 获得焦点", || {
            (evaluate_editor_script(&web, "document.activeElement.tagName") == "TEXTAREA")
                .then_some(())
        });
        // 复核根视图的按下捕获路径，即使接到相同按下事件也不得抢走网页焦点。
        crate::webview::capture_gpui_click(&gpui, point(px(200.), px(156.)));
        assert!(window
            .firstResponder()
            .unwrap()
            .downcast::<NSView>()
            .unwrap()
            .isDescendantOf(&web));
        let key = NSString::from_str("a");
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::ZERO, NSEventModifierFlags::empty(), now(),
            window.windowNumber(), None, &key, &key, false, 0,
        ).unwrap();
        window.sendEvent(&event);
        wait_on_main_run_loop("输入键写入 textarea", || {
            (evaluate_editor_script(&web, "document.querySelector('textarea').value") == "a")
                .then_some(())
        });
        click(42., 38.);
        assert!(!web.isHidden());
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        window.close();
    }

    #[allow(dead_code)]
    pub(crate) fn html_preview_sandbox() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap().join("project");
        fs::create_dir(&base).unwrap();
        let page = fixture(
            root.path(),
            "preview",
            r#"<title>ready</title>
        <iframe sandbox="allow-scripts"></iframe>
        <script>onmessage=e=>document.title=JSON.stringify([e.origin,e.data]);</script>"#,
        );
        fs::create_dir_all(page.directory.join("_html/bad")).unwrap();
        fs::write(page.directory.join("_html/bad/index.html"), "fallback").unwrap();
        let file = base.join("demo.html");
        fs::write(base.join("styles.css"), "body{color:rgb(1,2,3)}").unwrap();
        fs::write(base.join("local.js"), "window.localRan=true").unwrap();
        fs::write(
            base.join("pic.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="14"/>"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(
            root.path().join("preview/index.html"),
            base.join("escape.js"),
        )
        .unwrap();
        fs::write(&file,format!(r#"<!DOCTYPE html><style>body{{margin:7px}}</style><link rel="stylesheet" href="styles.css">
        <script src="local.js"></script><img src="pic.svg"><!--{}-->
        <script>onload=()=>{{
            let blocked=false;try{{parent.document.title="bad"}}catch{{blocked=true}}
            const style=getComputedStyle(document.body);
            parent.postMessage([document.compatMode,typeof window.tether,blocked,style.margin,style.color,!!window.localRan,document.images[0].naturalWidth,
            document.querySelector('meta[http-equiv]').content.includes('https://cdn.jsdelivr.net')],"*")
        }}</script>"#,"x".repeat(2*1024*1024))).unwrap();
        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        PluginWebViewHost::activate(&host, Some(page));
        let grant = |draft, workspace| {
            host.borrow_mut()
                .grant_html("preview", &file, draft, workspace, None)
                .unwrap()["url"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let url = grant(None, true);
        let plain = host.borrow_mut().grant_file("preview", &file).unwrap();
        assert_eq!(plain["mime_type"], "text/plain; charset=utf-8");
        let dispatch: Dispatch = Rc::new(|_, _, _, _| panic!("沙箱不应调用 RPC"));
        let view = paint(&host, &gpui, false, false, &dispatch);
        wait_title(&view, "ready");
        let navigate = |url: &str| {
            evaluate_editor_script(
                &view,
                &format!("document.querySelector('iframe').src='{url}';'ok'"),
            );
        };
        navigate(&url);
        wait_on_main_run_loop("HTML 沙箱", || {
            (evaluate_editor_script(&view, "document.title") != "ready").then_some(())
        });
        assert_eq!(
            evaluate_editor_script(&view, "document.title"),
            r#"["null",["CSS1Compat","undefined",true,"7px","rgb(1, 2, 3)",true,12,true]]"#
        );
        // 额外策略兜底拦截所有请求，按 originalPolicy 区分预览策略与测试策略，不访问公网。
        let probe = grant(
            Some(
                r#"<script>
        const violations=[];
        document.addEventListener('securitypolicyviolation',e=>{
            violations.push([e.blockedURI,e.originalPolicy]);
        });
        const guard=document.createElement('meta');
        guard.httpEquiv='Content-Security-Policy';
        guard.content="script-src 'none'";
        document.head.append(guard);
        for(const host of ['cdn.jsdelivr.net','example.invalid']){
            const s=document.createElement('script');
            s.src='https://'+host+'/probe.js';
            document.head.append(s);
        }
        setTimeout(()=>{
            const blocked=(host,guarded)=>violations.some(([url,p])=>url.includes(host)&&p.includes("script-src 'none'")===guarded);
            parent.postMessage([blocked('cdn.jsdelivr.net',true),blocked('cdn.jsdelivr.net',false),blocked('example.invalid',false)],'*');
        },100);
        </script>"#,
            ),
            false,
        );
        navigate(&probe);
        wait_title(&view, r#"["null",[true,false,true]]"#);
        let draft = grant(
            Some("<script>parent.postMessage('draft','*')</script>"),
            false,
        );
        navigate(&draft);
        wait_title(&view, r#"["null","draft"]"#);
        let prefix = url.trim_end_matches("index.html");
        for asset in ["../index.html", "/local.js", "escape.js", "demo.html"] {
            assert!(host
                .borrow()
                .html_response(
                    "preview",
                    &format!(
                        "{}{asset}",
                        prefix.trim_start_matches("tether-plugin://preview")
                    ),
                )
                .is_err());
        }
        host.borrow_mut().revoke_files("preview", Some(&draft));
        let single = grant(None, false);
        evaluate_editor_script(
            &view,
            &format!(
                r#"(async()=>{{
            const statuses=[];
            for(const url of ['{draft}','{single}'.replace('index.html','local.js'),'/_html/bad/index.html','{prefix}escape.js'])statuses.push((await fetch(url)).status);
            const plain=await fetch({});
            statuses.push(plain.headers.get('content-security-policy'));
            document.title=JSON.stringify(statuses);
        }})();'ok'"#,
                plain["url"]
            ),
        );
        wait_title(
            &view,
            &json!([404, 403, 404, 403, files::FILE_CSP]).to_string(),
        );
        for target in [&url, &format!("{prefix}local.js")] {
            evaluate_editor_script(&view, &format!("location.href='{target}';'ok'"));
            navigate(&url);
            wait_title(
                &view,
                r#"["null",["CSS1Compat","undefined",true,"7px","rgb(1, 2, 3)",true,12,true]]"#,
            );
            assert!(evaluate_editor_script(&view, "location.href").ends_with("/preview/index.html"));
            evaluate_editor_script(&view, "document.title='reset'");
        }
        window.orderOut(None);
    }

    #[allow(dead_code)]
    pub(crate) fn preview_reparents_without_reload_and_streams_ranges() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let file = root.path().canonicalize().unwrap().join("sample.mp4");
        fs::write(&file, b"0123456789").unwrap();
        let page = fixture(
            root.path(),
            "preview",
            r#"<title>就绪</title>
<script>window.marker=crypto.randomUUID?.() || Math.random().toString();
window.addEventListener('message', e=>{window.isolated=e.data});</script>
<iframe sandbox="allow-scripts" srcdoc="<script>parent.postMessage(typeof window.tether,'*')</script>"></iframe>"#,
        );
        let host = Rc::new(RefCell::new(PluginWebViewHost::default()));
        let page_again = PluginPage {
            id: page.id.clone(),
            directory: page.directory.clone(),
            entry: page.entry.clone(),
            restart_count: 0,
        };
        let generation = PluginWebViewHost::activate(&host, Some(page)).unwrap();
        let info = host.borrow_mut().grant_file("preview", &file).unwrap();
        let dispatch: Dispatch = Rc::new(|_, _, _, _| panic!("测试页不调用 RPC"));
        let view = paint(&host, &gpui, false, false, &dispatch);
        wait_title(&view, "就绪");
        let marker = evaluate_editor_script(&view, "window.marker");
        let script=r#"(async()=>{
            const link=FILE_URL;
            const r=await fetch(link,{headers:{Range:'Bytes=2-5'}});
            const invalid=await fetch(link,{headers:{Range:'bytes=10-'}});
            const head=await fetch(link,{method:'HEAD',headers:{Range:'bytes=2-5'}});
            document.title=JSON.stringify([r.status,await r.text(),r.headers.get('content-range'),
                invalid.status,head.status,head.headers.get('content-range'),head.headers.get('content-length'),await head.text(),window.isolated]);
        })();'sent'"#.replace("FILE_URL",&info["url"].to_string());
        evaluate_editor_script(&view, &script);
        wait_title(
            &view,
            r#"[206,"2345","bytes 2-5/10",416,200,null,"10","","undefined"]"#,
        );
        let before = view.frame();
        assert_eq!(PluginWebViewHost::activate(&host, Some(page_again)), None);
        PluginWebViewHost::paint(
            &host,
            gpui.clone(),
            Bounds::new(point(px(160.), px(0.)), size(px(160.), px(200.))),
            Palette::new(false),
            false,
            dispatch.clone(),
            Rc::new(|| {}),
        );
        assert_ne!(view.frame(), before);
        assert!(host.borrow().is_current("preview", generation));
        assert_eq!(host.borrow().native.as_ref().unwrap().view, view);
        assert_eq!(evaluate_editor_script(&view, "window.marker"), marker);
        let input = NSTextView::initWithFrame(NSTextView::alloc(gpui.mtm()), NSRect::ZERO);
        view.addSubview(&input);
        assert!(window.makeFirstResponder(Some(&input)));
        crate::webview::capture_gpui_click(&gpui, point(px(210.), px(20.)));
        assert_eq!(window.firstResponder().as_deref(), Some(&****input));
        crate::webview::capture_gpui_click(&gpui, point(px(50.), px(150.)));
        assert!(!view.isHidden());
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        assert!(window.makeFirstResponder(Some(&input)));
        paint(&host, &gpui, false, true, &dispatch);
        assert!(view.isHidden());
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        PluginWebViewHost::activate(&host, None);
        assert!(host.borrow().files.is_empty());
        window.close();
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
        evaluate_editor_script(&view, "window.accents=[]; window.addEventListener('appearancechange', e=>accents.push(e.detail.accent_hex)); 'ready'");
        let custom = Palette::with_accent(false, 0xFF0055);
        for _ in 0..2 {
            PluginWebViewHost::paint(
                &host,
                gpui.clone(),
                Bounds::new(point(px(10.), px(20.)), size(px(400.), px(280.))),
                custom,
                false,
                dispatch.clone(),
                Rc::new(|| {}),
            );
        }
        assert_eq!(evaluate_editor_script(&view, "JSON.stringify([accents,themeChanges,getComputedStyle(document.documentElement).getPropertyValue('--tether-accent')])"),
            json!([["#FF0055"],["light"],custom.appearance().tokens["--tether-accent"]]).to_string());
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
        // 同页换槽无需同步。离开前等待异步钩子，拒绝、抛错和超时都保留旧页和授权。
        let generation = host.borrow().generation;
        let grant = host
            .borrow_mut()
            .grant_file(
                "second",
                &root
                    .path()
                    .join("second/index.html")
                    .canonicalize()
                    .unwrap(),
            )
            .unwrap();
        let url = grant["url"].as_str().unwrap();
        evaluate_editor_script(
            &view,
            r#"window.answer = false;
            window.unsubscribe = tether.onBeforeDeactivate(async () => {
                await Promise.resolve();
                if (answer === 'reject') throw Error('未保存');
                if (answer === 'timeout') return new Promise(() => {});
                return answer;
            }); 'ready'"#,
        );
        wait_on_main_run_loop("预停用钩子注册", || {
            host.borrow().guarded.then_some(())
        });
        {
            let state = host.borrow();
            assert!(!state.needs_flush(state.page.as_ref()));
        }
        for (answer, expected) in [
            ("false", false),
            ("'reject'", false),
            ("'timeout'", false),
            ("true", true),
        ] {
            evaluate_editor_script(&view, &format!("window.answer={answer}; 'ok'"));
            let (token, mut ack) = host.borrow_mut().begin_flush().unwrap();
            assert!(host.borrow_mut().begin_flush().is_none());
            assert!(PluginWebViewHost::activate(&host, None).is_none());
            let ok = if answer == "'timeout'" {
                false
            } else {
                wait_on_main_run_loop("草稿确认", || ack.try_recv().ok())
            };
            assert_eq!(host.borrow_mut().finish_flush(token, ok), expected);
            assert!(host.borrow().is_current("second", generation));
            assert!(host.borrow().has_grant("second", url));
            if !expected {
                assert!(PluginWebViewHost::activate(&host, None).is_none());
            }
        }
        assert!(PluginWebViewHost::activate(&host, None).is_some());
        assert!(!host.borrow().has_grant("second", url));
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn plugin_webview_retains_occluded_state_and_releases_on_idle() {
        let (window, gpui) = test_window();
        let root = tempfile::tempdir().unwrap();
        let page = fixture(
            root.path(),
            "focus",
            "<title>焦点</title><input id='editor' autofocus>",
        );
        let right_after = fixture(root.path(), "quick-return", "<title>重新打开</title>");
        let host = Rc::new(RefCell::new(PluginWebViewHost::with_idle_timeout(
            Duration::from_millis(80),
        )));
        let dispatch: Dispatch = Rc::new(|_, _, _, _| panic!("焦点测试无需调用 RPC"));
        PluginWebViewHost::activate(&host, Some(page)).unwrap();
        assert!(window.makeFirstResponder(Some(&gpui)));
        let view = paint(&host, &gpui, false, true, &dispatch);
        assert!(view.window().is_none());
        wait_title(&view, "焦点");
        wait_on_main_run_loop("遮挡期间插件握手", || {
            host.borrow().document.is_some().then_some(())
        });
        assert!(view.window().is_none());
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        assert_eq!(paint(&host, &gpui, false, false, &dispatch), view);
        assert_eq!(view.window().as_deref(), Some(&*window));
        assert_eq!(view.frame().size, objc2_foundation::NSSize::new(400., 280.));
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
        assert!(view.window().is_none());
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        paint(&host, &gpui, false, false, &dispatch);
        assert!(!view.isHidden());
        assert_eq!(view.window().as_deref(), Some(&*window));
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
        assert!(host.borrow().store.is_none());
        assert!(host.borrow().dispatch.is_none());
        assert!(host.borrow().redraw.is_none());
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
