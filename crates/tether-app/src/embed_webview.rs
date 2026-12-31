//! 对话中的沙箱 HTML 视图。AppKit 与 WebKit 对象均由主线程持有。

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    rc::{Rc, Weak},
    sync::LazyLock,
    time::Duration,
};

use block2::{DynBlock, RcBlock};
use gpui_kit::{canvas, point, px, Bounds, IntoElement, Pixels, SharedString, Styled, Window};
use objc2::{
    define_class, msg_send, rc::Retained, runtime::ProtocolObject, DefinedClass, MainThreadMarker,
    MainThreadOnly,
};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSEvent, NSView, NSWindow, NSWindowDelegate,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSNotification, NSObject, NSObjectNSKeyValueCoding, NSObjectProtocol, NSPoint, NSRect,
    NSSize, NSString, NSTimer, NSURL,
};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKNavigationType, WKOpenPanelParameters, WKScriptMessage,
    WKScriptMessageHandler, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};
use regex::Regex;

use crate::{
    ui::palette::Palette,
    webview::{
        appkit_frame, ensure_gpui_first_responder, gpui_native_view,
        install_webview_key_equivalent_guard, WebView,
    },
};

const INITIAL_HEIGHT: f32 = 280.;
const MAX_CACHED_VIEWS: usize = 4;
const MAX_POPUPS: usize = 4;
// 打开接口提供标题和原始 HTML。主题变化不影响来源身份。
type PopupSource = (SharedString, SharedString);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const HEIGHT_HANDLER: &str = "tetherEmbedHeight";
const LINK_HANDLER: &str = "tetherEmbedLink";
pub(crate) const CSP: &str = concat!(
    "default-src 'none'; base-uri 'none'; connect-src 'none'; form-action 'none'; ",
    "script-src 'unsafe-inline' https://www.gstatic.com/antigravity/web/dev/tailwindcss.min.js ",
    "https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com ",
    "https://persistent.oaistatic.com/plugins/visualize/; ",
    "style-src 'unsafe-inline' https://fonts.googleapis.com https://fonts.bunny.net ",
    "https://cdnjs.cloudflare.com https://cdn.jsdelivr.net https://unpkg.com; ",
    "font-src data: https://fonts.gstatic.com https://fonts.bunny.net; ",
    "img-src data: blob:"
);

const WIDGET_STATE_SHIM: &str = r#"
(() => {
    let widgetState = null;
    window.openai = {
        get widgetState() { return widgetState; },
        async setWidgetState(state) { widgetState = state; }
    };
})();
"#;

const MEASURE_HEIGHT: &str = r#"
(() => {
    const root = document.documentElement;
    const body = document.body;
    if (!body) return;
    let pending = false;
    let previous;
    function measure() {
        pending = false;
        const scroller = document.scrollingElement || root;
        const maximum = scroller.scrollHeight - scroller.clientHeight;
        // scrollingElement.scrollHeight 至少等于视口高度，因此仅用它计入实际溢出。
        const height = Math.ceil(Math.max(body.offsetHeight, body.scrollHeight,
            maximum > 0 ? scroller.scrollHeight : 0));
        const report = JSON.stringify([height, scroller.scrollTop > 1,
            scroller.scrollTop < maximum - 1]);
        if (report !== previous) {
            previous = report;
            window.webkit.messageHandlers.tetherEmbedHeight.postMessage(report);
        }
    }
    function schedule() {
        if (pending) return;
        pending = true;
        // WebKit 可能暂停后台页面的动画帧，测量不依赖绘制。
        setTimeout(measure, 16);
    }
    const observer = new ResizeObserver(schedule);
    observer.observe(root);
    observer.observe(body);
    window.addEventListener('resize', schedule);
    window.addEventListener('scroll', schedule, {passive: true});
    window.addEventListener('load', schedule, true);
    measure();
})();
"#;

const EXTERNAL_LINKS: &str = r#"
(() => {
    function openLink(event) {
        if (!event.isTrusted || event.defaultPrevented || event.button > 1) return;
        const link = event.composedPath().find(node => node instanceof HTMLAnchorElement);
        if (!link || (link.protocol !== 'http:' && link.protocol !== 'https:')) return;
        event.preventDefault();
        window.webkit.messageHandlers.tetherEmbedLink.postMessage(link.href);
    }
    window.addEventListener('click', openLink);
    window.addEventListener('auxclick', openLink);
})();
"#;

fn widget_document(html: &str, mode: &str, css: &str, motion_mode: &str) -> String {
    static ROOT_TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)^\u{feff}?\s*(?:(?:<!doctype\s+html[^>]*>|<!--.*?-->)\s*)*<html(?:\s+(?:[^"'>]|"[^"]*"|'[^']*')*)?>"#)
            .expect("HTML 根标签语法有效")
    });
    static BODY_TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"(?is)<!--.*?-->|<(?:script|style|title|textarea)\b[^>]*>.*?</(?:script|style|title|textarea)\s*>"#,
            r#"|(<body(?:\s+(?:[^"'>]|"[^"]*"|'[^']*')*)?>)|</?[a-z](?:[^"'>]|"[^"]*"|'[^']*')*>"#,
        ))
        .expect("HTML body 标签语法有效")
    });
    let head = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">\
         <style id=\"tether-embed-theme\">{css}</style><script>{WIDGET_STATE_SHIM}</script>"
    );
    let root = ROOT_TAG.find(html);
    if root.is_none() && !BODY_TAG.captures_iter(html).any(|tag| tag.get(1).is_some()) {
        return format!(
            "<!DOCTYPE html><html class=\"{mode}\" data-motion=\"{motion_mode}\"><head>{head}</head><body>{html}</body></html>"
        );
    }
    let (before_theme, after_theme) = html.split_at(root.map_or(0, |tag| tag.end()));
    // CSP 必须位于任何组件输入之前。重复 doctype 由 HTML 解析器忽略。
    // 在根标签后设置初始主题，让组件原有的根元素 class 保持有效。
    format!(
        "<!DOCTYPE html>{head}{before_theme}\
         <script>document.documentElement.classList.remove('dark','light');\
         document.documentElement.classList.add('{mode}');\
         document.documentElement.dataset.motion='{motion_mode}'</script>{after_theme}"
    )
}

fn theme_script(palette: Palette) -> String {
    let appearance = palette.appearance();
    let css = palette.web_css(&appearance, true);
    let mode = if palette.is_dark { "dark" } else { "light" };
    let motion_mode = appearance.motion_mode.as_str();
    let detail = serde_json::to_string(&appearance).unwrap();
    let css = serde_json::to_string(&css).expect("CSS 可以序列化为 JavaScript 字符串");
    format!(
        r#"(() => {{
            const root = document.documentElement;
            const style = document.getElementById('tether-embed-theme');
            if (!root || !style) return;
            const css = {css};
            const changed = !root.classList.contains('{mode}');
            const motionChanged = root.dataset.motion !== '{motion_mode}';
            root.classList.toggle('dark', '{mode}' === 'dark');
            root.classList.toggle('light', '{mode}' === 'light');
            root.dataset.motion = '{motion_mode}';
            const detail = {detail};
            const key = [detail.theme_preference, detail.theme, detail.accent_hex, detail.motion_mode].join('/');
            const updated = root.dataset.tetherAppearance !== key;
            root.dataset.tetherAppearance = key;
            style.textContent = css;
            if (updated) {{
                window.dispatchEvent(new CustomEvent('appearancechange', {{ detail }}));
            }}
            if (changed) {{
                window.dispatchEvent(new CustomEvent('themechange'));
            }}
            if (motionChanged) {{
                window.dispatchEvent(new CustomEvent('motionchange', {{
                    detail: {{ motion_mode: '{motion_mode}', reduce_motion: '{motion_mode}' === 'crisp' }}
                }}));
            }}
        }})()"#
    )
}

#[derive(Clone, Copy)]
struct ScrollMetrics {
    height: f32,
    above: bool,
    below: bool,
}

struct EmbedViewState {
    gpui_view: Option<Retained<NSView>>,
    metrics: Rc<Cell<ScrollMetrics>>,
}

define_class!(
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = EmbedViewState]
    struct TetherEmbedWebView;

    impl TetherEmbedWebView {
        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let delta = event.scrollingDeltaY();
            let metrics = self.ivars().metrics.get();
            if let Some(gpui_view) = &self.ivars().gpui_view {
                if delta.abs() >= event.scrollingDeltaX().abs()
                    && (delta > 0. && !metrics.above || delta < 0. && !metrics.below)
                {
                    gpui_view.scrollWheel(event);
                    return;
                }
            }
            // SAFETY: 使用 WKWebView 的原生滚轮实现处理组件内滚动。
            unsafe { msg_send![super(self), scrollWheel: event] }
        }
    }
);

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct EmbedClipContainer;

    impl EmbedClipContainer {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // 空白区域仍由下方的 GPUI 处理点击、选择与滚轮。
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            hit.filter(|view| **view != **self)
        }
    }
);

struct EmbedDelegateState {
    initial_navigation: Cell<bool>,
    loaded: Cell<bool>,
    metrics: Rc<Cell<ScrollMetrics>>,
    resized: Option<Box<dyn Fn()>>,
    theme: RefCell<Palette>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = EmbedDelegateState]
    struct EmbedDelegate;

    unsafe impl NSObjectProtocol for EmbedDelegate {}

    unsafe impl WKNavigationDelegate for EmbedDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_navigation(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // SAFETY: WebKit 在主线程借出导航事件和回调。
            let allowed = unsafe {
                action
                    .targetFrame()
                    .is_some_and(|frame| frame.isMainFrame())
                    && action
                        .request()
                        .URL()
                        .and_then(|url| url.absoluteString())
                        .is_some_and(|url| {
                            let url = url.to_string();
                            (url == "about:blank"
                                && action.navigationType() == WKNavigationType::Other
                                && self.ivars().initial_navigation.replace(false))
                                || url.starts_with("about:blank#")
                        })
            };
            decide.call((if allowed {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finish_navigation(&self, view: &WKWebView, _: Option<&WKNavigation>) {
            self.ivars().initial_navigation.set(false);
            self.apply_theme(view);
            self.ivars().loaded.set(true);
        }
    }

    unsafe impl WKUIDelegate for EmbedDelegate {
        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn deny_file_chooser(
            &self,
            _: &WKWebView,
            _: &WKOpenPanelParameters,
            _: &WKFrameInfo,
            complete: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            complete.call((std::ptr::null_mut(),));
        }
    }

    unsafe impl WKScriptMessageHandler for EmbedDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn script_message(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: 两个消息处理器仅注册在主帧的隔离世界中。
            let Ok(body) = (unsafe { message.body() }).downcast::<NSString>() else {
                return;
            };
            match unsafe { message.name() }.to_string().as_str() {
                HEIGHT_HANDLER => {
                    let Ok((height, above, below)) =
                        serde_json::from_str::<(f32, bool, bool)>(&body.to_string())
                    else {
                        return;
                    };
                    if !height.is_finite() {
                        return;
                    }
                    let height = height.clamp(96., 680.);
                    let previous = self.ivars().metrics.replace(ScrollMetrics {
                        height,
                        above,
                        below,
                    });
                    if previous.height != height {
                        if let Some(resized) = &self.ivars().resized {
                            resized();
                        }
                    }
                }
                LINK_HANDLER => {
                    let href = body.to_string();
                    if url::Url::parse(&href)
                        .is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
                    {
                        std::thread::spawn(move || {
                            if let Err(error) = WebView::open_in_browser(&href) {
                                eprintln!("打开组件外链失败：{error}");
                            }
                        });
                    }
                }
                _ => {}
            }
        }
    }
);

impl EmbedDelegate {
    fn apply_theme(&self, view: &WKWebView) {
        let script = NSString::from_str(&theme_script(*self.ivars().theme.borrow()));
        // SAFETY: 页面与隔离世界属于当前主线程 WebView。
        unsafe {
            view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &script,
                None,
                &WKContentWorld::defaultClientWorld(self.mtm()),
                None,
            );
        }
    }
}

struct EmbedWebView {
    view: Retained<TetherEmbedWebView>,
    delegate: Retained<EmbedDelegate>,
    active: Cell<bool>,
}

impl EmbedWebView {
    fn new(
        html: &str,
        palette: Palette,
        gpui_view: Option<Retained<NSView>>,
        resized: Option<Box<dyn Fn()>>,
        initial_height: f32,
        data_store: &WKWebsiteDataStore,
        mtm: MainThreadMarker,
    ) -> Self {
        let (mode, css) = palette.widget_theme();
        let metrics = Rc::new(Cell::new(ScrollMetrics {
            height: initial_height,
            above: false,
            below: false,
        }));
        // SAFETY: 所有实例与委托都在主线程创建。内容以字符串加载，不给 WebKit 本地目录访问权。
        let (view, delegate) = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(data_store);
            let controller = config.userContentController();
            let delegate: Retained<EmbedDelegate> = msg_send![
                super(EmbedDelegate::alloc(mtm).set_ivars(EmbedDelegateState {
                    initial_navigation: Cell::new(true),
                    loaded: Cell::new(false),
                    metrics: metrics.clone(),
                    resized,
                    theme: RefCell::new(palette),
                })),
                init
            ];
            let world = WKContentWorld::defaultClientWorld(mtm);
            for (name, script) in [
                (HEIGHT_HANDLER, MEASURE_HEIGHT),
                (LINK_HANDLER, EXTERNAL_LINKS),
            ] {
                if name == HEIGHT_HANDLER && gpui_view.is_none() {
                    continue;
                }
                controller.addScriptMessageHandler_contentWorld_name(
                    ProtocolObject::from_ref(&*delegate),
                    &world,
                    &NSString::from_str(name),
                );
                controller.addUserScript(
                    &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                        WKUserScript::alloc(mtm),
                        &NSString::from_str(script),
                        WKUserScriptInjectionTime::AtDocumentEnd,
                        true,
                        &world,
                    ),
                );
            }
            let view: Retained<TetherEmbedWebView> = msg_send![
                super(TetherEmbedWebView::alloc(mtm).set_ivars(EmbedViewState { gpui_view, metrics })),
                initWithFrame: NSRect::ZERO,
                configuration: &*config
            ];
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            // macOS WKWebView 的透明背景开关。
            view.setValue_forKey(
                Some(&*objc2_foundation::NSNumber::new_bool(false)),
                &NSString::from_str("drawsBackground"),
            );
            view.setHidden(true);
            let motion_mode =
                tether_plugins::PluginMotionMode::from_reduced(palette.reduce_motion).as_str();
            let document = widget_document(html, mode, &css, motion_mode);
            view.loadHTMLString_baseURL(&NSString::from_str(&document), None);
            (view, delegate)
        };
        Self {
            view,
            delegate,
            active: Cell::new(false),
        }
    }

    fn sync_theme(&self, palette: Palette) {
        let theme = &self.delegate.ivars().theme;
        if theme.borrow().key() != palette.key() {
            theme.replace(palette);
            self.delegate.apply_theme(&self.view);
        }
    }
}

impl Drop for EmbedWebView {
    fn drop(&mut self) {
        // SAFETY: 视图及其配置只在 AppKit 主线程访问。
        unsafe {
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
            self.view.stopLoading();
            let controller = self.view.configuration().userContentController();
            controller.removeAllScriptMessageHandlers();
            controller.removeAllUserScripts();
        }
        self.view.removeFromSuperview();
    }
}

#[derive(Clone, Default)]
pub(crate) struct EmbedSlot(Rc<RefCell<EmbedSlotState>>);

struct EmbedSlotState {
    html: Option<SharedString>,
    last_document: Option<u64>,
    web: Option<Rc<EmbedWebView>>,
    idle: Option<Retained<NSTimer>>,
    last_height: Cell<f32>,
}

impl Default for EmbedSlotState {
    fn default() -> Self {
        Self {
            html: None,
            last_document: None,
            web: None,
            idle: None,
            last_height: Cell::new(INITIAL_HEIGHT),
        }
    }
}

impl EmbedSlotState {
    fn matches(&self, html: &str) -> bool {
        if let Some(current) = &self.html {
            return current.as_ref() == html;
        }
        self.last_document == Some(Self::document_id(html))
    }

    fn document_id(html: &str) -> u64 {
        let mut hasher = DefaultHasher::new();
        html.hash(&mut hasher);
        hasher.finish()
    }

    fn cancel_idle(&mut self) {
        if let Some(timer) = self.idle.take() {
            timer.invalidate();
        }
    }

    fn release_view(&mut self) {
        self.cancel_idle();
        if let Some(web) = self.web.take() {
            self.last_height.set(web.view.ivars().metrics.get().height);
        }
        if let Some(html) = self.html.take() {
            self.last_document = Some(Self::document_id(&html));
        }
    }
}

impl Drop for EmbedSlotState {
    fn drop(&mut self) {
        self.cancel_idle();
    }
}

impl EmbedSlot {
    fn height(&self, html: &str) -> f32 {
        let slot = self.0.borrow();
        if !slot.matches(html) {
            return INITIAL_HEIGHT;
        }
        if let Some(web) = &slot.web {
            slot.last_height.set(web.view.ivars().metrics.get().height);
        }
        slot.last_height.get()
    }

    pub(crate) fn preview(
        &self,
        host: Rc<RefCell<EmbedWebViewHost>>,
        html: SharedString,
        palette: Palette,
    ) -> impl IntoElement {
        let height = self.height(&html);
        let slot = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                let Some(viewport) = host.borrow().viewport else {
                    return;
                };
                if !bounds.intersects(&viewport)
                    || !bounds.intersects(&window.content_mask().bounds)
                {
                    return;
                }
                let mut host = host.borrow_mut();
                if host.is_occluded(bounds) {
                    window.paint_quad(gpui_kit::fill(bounds, palette.inset_bg));
                    return;
                }
                if host.clip.is_none() {
                    let Some(gpui_view) = gpui_native_view(window) else {
                        return;
                    };
                    host.attach(gpui_view);
                }
                if let Some(web) = host.card_view(&slot, html, palette, || {
                    let cx = window.to_async(cx);
                    Some(Box::new(move || {
                        cx.spawn(async |cx| {
                            let _ = cx.update(|window, _| window.refresh());
                        })
                        .detach();
                    }))
                }) {
                    host.show(&web, bounds, viewport, palette);
                }
            },
        )
        .w_full()
        .h(px(height))
    }
}

pub(crate) struct EmbedWebViewHost {
    occluded: bool,
    timeline_preview: Option<Bounds<Pixels>>,
    viewport: Option<Bounds<Pixels>>,
    clip: Option<(Retained<NSView>, Retained<EmbedClipContainer>)>,
    shown: Vec<Rc<EmbedWebView>>,
    painting: Vec<Rc<EmbedWebView>>,
    data_store: Option<Retained<WKWebsiteDataStore>>,
    // 从最久未使用到最近使用，弱引用让 GPUI 自行管理卡片状态的生命周期。
    cached_slots: Vec<Weak<RefCell<EmbedSlotState>>>,
    max_cached_views: usize,
    idle_timeout: Duration,
    popups: HashMap<PopupSource, Popup>,
}

impl Default for EmbedWebViewHost {
    fn default() -> Self {
        Self::with_cache_limit(MAX_CACHED_VIEWS)
    }
}

impl EmbedWebViewHost {
    fn with_cache_limit(max_cached_views: usize) -> Self {
        Self {
            occluded: false,
            timeline_preview: None,
            viewport: None,
            clip: None,
            shown: Vec::new(),
            painting: Vec::new(),
            data_store: None,
            cached_slots: Vec::new(),
            max_cached_views,
            idle_timeout: IDLE_TIMEOUT,
            popups: HashMap::new(),
        }
    }

    fn data_store(&mut self, mtm: MainThreadMarker) -> &WKWebsiteDataStore {
        // SAFETY: WebKit 数据存储在主线程按需创建。
        self.data_store
            .get_or_insert_with(|| unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) })
    }

    fn card_view(
        &mut self,
        slot: &EmbedSlot,
        html: SharedString,
        palette: Palette,
        resized: impl FnOnce() -> Option<Box<dyn Fn()>>,
    ) -> Option<Rc<EmbedWebView>> {
        let mut state = slot.0.borrow_mut();
        if !state.matches(&html) {
            state.release_view();
            state.last_height.set(INITIAL_HEIGHT);
        }
        if state.web.is_none() {
            let gpui = self.clip.as_ref()?.0.clone();
            let mtm = gpui.mtm();
            state.web = Some(Rc::new(EmbedWebView::new(
                &html,
                palette,
                Some(gpui),
                resized(),
                state.last_height.get(),
                self.data_store(mtm),
                mtm,
            )));
            state.html = Some(html);
        }
        self.cached_slots
            .retain(|cached| cached.as_ptr() != Rc::as_ptr(&slot.0));
        self.cached_slots.push(Rc::downgrade(&slot.0));
        state.web.clone()
    }

    pub(crate) fn begin_frame(&mut self, occluded: bool) {
        self.occluded = occluded;
        self.timeline_preview = None;
        self.viewport = None;
        if self.shown.is_empty() {
            return;
        }
        for view in &self.shown {
            view.active.set(false);
        }
    }

    pub(crate) fn set_timeline_viewport(
        &mut self,
        viewport: Bounds<Pixels>,
        preview: Option<Bounds<Pixels>>,
    ) {
        self.timeline_preview = preview;
        self.viewport = Some(viewport);
    }

    fn is_occluded(&self, bounds: Bounds<Pixels>) -> bool {
        self.occluded
            || self
                .timeline_preview
                .is_some_and(|preview| preview.intersects(&bounds))
    }

    fn attach(&mut self, gpui_view: Retained<NSView>) {
        let Some(content) = gpui_view.window().and_then(|window| window.contentView()) else {
            return;
        };
        install_webview_key_equivalent_guard(&gpui_view);
        // SAFETY: 容器是当前 AppKit 窗口的主线程子视图。
        let clip: Retained<EmbedClipContainer> = unsafe {
            msg_send![super(EmbedClipContainer::alloc(gpui_view.mtm()).set_ivars(())), initWithFrame: NSRect::ZERO]
        };
        clip.setClipsToBounds(true);
        clip.setHidden(true);
        content.addSubview(&clip);
        self.clip = Some((gpui_view, clip));
    }

    fn show(
        &mut self,
        web: &Rc<EmbedWebView>,
        bounds: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
        palette: Palette,
    ) {
        let Some((gpui, clip)) = &self.clip else {
            return;
        };
        // SAFETY: 容器和组件均属于同一 AppKit 窗口。
        let Some(parent) = (unsafe { clip.superview() }) else {
            return;
        };
        let gpui_frame = gpui.convertRect_toView(gpui.bounds(), Some(&parent));
        let frame = appkit_frame(viewport, gpui_frame, parent.isFlipped());
        if clip.frame() != frame {
            clip.setFrame(frame);
        }
        let relative = Bounds::new(
            point(
                bounds.origin.x - viewport.origin.x,
                bounds.origin.y - viewport.origin.y,
            ),
            bounds.size,
        );
        let frame = appkit_frame(relative, clip.bounds(), clip.isFlipped());
        if web.view.frame() != frame {
            web.view.setFrame(frame);
        }
        if unsafe { web.view.superview() }.is_none() {
            clip.addSubview(&web.view);
        }
        web.sync_theme(palette);
        if web.view.isHidden() {
            web.view.setHidden(false);
        }
        web.active.set(true);
        self.painting.push(web.clone());
    }

    fn finish_views(&mut self, restore_focus: impl FnOnce()) {
        let mut restore_focus = Some(restore_focus);
        for web in self.shown.drain(..) {
            if web.active.get() {
                continue;
            }
            if web
                .view
                .window()
                .and_then(|window| window.firstResponder())
                .and_then(|responder| responder.downcast::<NSView>().ok())
                .is_some_and(|responder| responder.isDescendantOf(&web.view))
            {
                if let Some(restore) = restore_focus.take() {
                    restore();
                }
            }
            web.view.setHidden(true);
            web.view.removeFromSuperview();
        }
        std::mem::swap(&mut self.shown, &mut self.painting);
        if let Some((_, clip)) = &self.clip {
            let hide = self.shown.is_empty();
            if clip.isHidden() != hide {
                clip.setHidden(hide);
            }
        }
        self.cached_slots.retain(|cached| {
            cached
                .upgrade()
                .is_some_and(|slot| slot.borrow().web.is_some())
        });
        let mut excess = self
            .cached_slots
            .len()
            .saturating_sub(self.max_cached_views);
        self.cached_slots.retain(|cached| {
            let Some(slot) = cached.upgrade() else {
                return false;
            };
            let mut slot = slot.borrow_mut();
            let Some(web) = &slot.web else {
                return false;
            };
            if web.active.get() {
                slot.cancel_idle();
            } else if excess > 0 {
                slot.release_view();
                excess -= 1;
                return false;
            } else if slot.idle.is_none() {
                let weak = cached.clone();
                let callback = RcBlock::new(move |_: std::ptr::NonNull<NSTimer>| {
                    if let Some(slot) = weak.upgrade() {
                        slot.borrow_mut().release_view();
                    }
                });
                // SAFETY: 定时器、回调和 slot 均由主线程管理。
                slot.idle = Some(unsafe {
                    NSTimer::scheduledTimerWithTimeInterval_repeats_block(
                        self.idle_timeout.as_secs_f64(),
                        false,
                        &callback,
                    )
                });
            }
            true
        });
    }

    pub(crate) fn end_frame(&mut self, window: &Window, palette: Palette) {
        // 上次离屏时已安排单次回收，此后空帧无需再扫描缓存。独立窗口仍要同步主题。
        if !self.shown.is_empty() || !self.painting.is_empty() {
            self.finish_views(|| ensure_gpui_first_responder(window));
        }
        for popup in self.popups.values() {
            popup.web.sync_theme(palette);
        }
    }

    pub(crate) fn open_window(
        host: &Rc<RefCell<Self>>,
        title: SharedString,
        html: SharedString,
        palette: Palette,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let key = (title.clone(), html.clone());
        let existing = host
            .borrow()
            .popups
            .get(&key)
            .map(|popup| popup.window.clone());
        if let Some(window) = existing {
            if window.isMiniaturized() {
                window.deminiaturize(None);
            }
            window.makeKeyAndOrderFront(None);
            return;
        }
        if host.borrow().popups.len() >= MAX_POPUPS {
            // 不替用户关闭可能带有未保存交互状态的窗口。
            objc2_app_kit::NSBeep();
            return;
        }
        // SAFETY: 窗口与关闭委托在主线程创建，由宿主持有直到 windowWillClose:。
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::ZERO, NSSize::new(920., 680.)),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        let Some(content) = window.contentView() else {
            return;
        };
        let web = EmbedWebView::new(
            &html,
            palette,
            None,
            None,
            INITIAL_HEIGHT,
            host.borrow_mut().data_store(mtm),
            mtm,
        );
        // SAFETY: 委托弱引用宿主，窗口关闭时移除宿主持有的窗口与 WebView。
        let delegate: Retained<PopupDelegate> = unsafe {
            msg_send![
                super(PopupDelegate::alloc(mtm).set_ivars((Rc::downgrade(host), key.clone()))),
                init
            ]
        };
        window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        window.setTitle(&NSString::from_str(&title));
        web.view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        web.view.setFrame(content.bounds());
        content.addSubview(&web.view);
        web.view.setHidden(false);
        host.borrow_mut().popups.insert(
            key,
            Popup {
                window: window.clone(),
                web,
                _delegate: delegate,
            },
        );
        window.center();
        window.makeKeyAndOrderFront(None);
    }
}

impl Drop for EmbedWebViewHost {
    fn drop(&mut self) {
        for slot in self.cached_slots.iter().filter_map(Weak::upgrade) {
            slot.borrow_mut().release_view();
        }
        if let Some((_, clip)) = &self.clip {
            clip.removeFromSuperview();
        }
        for popup in self.popups.values() {
            popup.window.setDelegate(None);
            popup.window.close();
        }
    }
}

struct Popup {
    window: Retained<NSWindow>,
    web: EmbedWebView,
    _delegate: Retained<PopupDelegate>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = (Weak<RefCell<EmbedWebViewHost>>, PopupSource)]
    struct PopupDelegate;

    unsafe impl NSObjectProtocol for PopupDelegate {}

    unsafe impl NSWindowDelegate for PopupDelegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _: &NSNotification) {
            let (host, key) = self.ivars();
            if let Some(host) = host.upgrade() {
                if let Some(popup) = host.borrow_mut().popups.remove(key) {
                    popup.window.setDelegate(None);
                }
            }
        }
    }
);

#[cfg(test)]
pub(crate) mod tests {
    use gpui_kit::size;
    use objc2_app_kit::{NSApplication, NSTextView};

    use super::*;
    use crate::webview::tests::{
        evaluate_editor_script, native_test_window, wait_on_main_run_loop,
    };

    #[test]
    fn document_wraps_fragments_with_a_theme_and_widget_state() {
        let fragment = r#"<div data-template="<body>"><h2>组件</h2><script>const markup = "<body>"</script></div>"#;
        for palette in [Palette::new(false), Palette::new(true)] {
            let (mode, css) = palette.widget_theme();
            let document = widget_document(fragment, mode, &css, "lively");
            assert!(document.starts_with(&format!(
                "<!DOCTYPE html><html class=\"{mode}\" data-motion=\"lively\"><head>"
            )));
            assert!(document.ends_with(&format!("</head><body>{fragment}</body></html>")));
            let (head, _) = document.split_once("</head>").unwrap();
            assert!(head.contains("Content-Security-Policy"));
            assert!(head.contains(
                "default-src 'none'; base-uri 'none'; connect-src 'none'; form-action 'none';"
            ));
            assert!(head.contains(&format!(":root {{color-scheme: {mode};")));
            assert!(head.contains("async setWidgetState"));
        }

        let (mode, css) = Palette::new(false).widget_theme();
        let body = r#"<body class="widget"><h2>自带 body</h2></body>"#;
        assert!(widget_document(body, mode, &css, "lively").ends_with(&format!("</script>{body}")));
    }

    #[test]
    fn document_installs_csp_before_widget_markup_and_updates_the_live_theme() {
        let (mode, css) = Palette::new(false).widget_theme();
        let html = r#"<html class="demo"><script>window.widget = true</script></html>"#;
        let document = widget_document(html, mode, &css, "lively");
        let csp = document.find("Content-Security-Policy").unwrap();
        let root = document.find("<html class=\"demo\">").unwrap();
        let theme = document.find("classList.add('light')").unwrap();
        let widget = document.find("window.widget = true").unwrap();
        assert!(csp < root && root < theme && theme < widget);

        let light = theme_script(Palette::new(false));
        let mut crisp = Palette::new(true);
        crisp.reduce_motion = true;
        let dark = theme_script(crisp);
        let script = format!(
            r#"const classes = new Set(['demo', 'light']);
            const style = {{textContent: 'initial'}};
            const root = {{dataset: {{motion: 'lively'}}, classList: {{
                contains(name) {{ return classes.has(name); }},
                toggle(name, enabled) {{ enabled ? classes.add(name) : classes.delete(name); }}
            }}}};
            const document = {{documentElement: root, getElementById: () => style}};
            class CustomEvent {{ constructor(type, options) {{ this.type = type; this.detail = options?.detail; }} }}
            const events = [];
            const window = {{dispatchEvent: (event) => events.push(event.detail?.accent_hex || event.detail || event.type)}};
            {dark};
            {dark};
            const darkTheme = [[...classes], style.textContent.includes('color-scheme: dark;'),
                style.textContent.includes('--background:#0d0d0d;'), root.dataset.motion,
                style.textContent.includes('--tether-duration-normal:0ms;')];
            {light};
            JSON.stringify([darkTheme, [...classes], events, style.textContent.includes('color-scheme: light;')])"#
        );
        let result = crate::webview::tests::evaluate_test_script(&NSString::from_str(&script));
        assert_eq!(
            result,
            serde_json::json!([
                [["demo", "dark"], true, true, "crisp", true],
                ["demo", "light"],
                ["#111111","themechange", {"motion_mode":"crisp","reduce_motion":true},
                 "#111111","themechange", {"motion_mode":"lively","reduce_motion":false}],
                true
            ])
        );
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn embedded_html_clips_and_restores_focus() {
        let mtm = MainThreadMarker::new().unwrap();
        let window = native_test_window(mtm);
        let content = window.contentView().unwrap();
        let gpui = NSTextView::initWithFrame(NSTextView::alloc(mtm), content.bounds());
        let gpui = gpui.into_super().into_super();
        content.addSubview(&gpui);
        let mut host = EmbedWebViewHost::default();
        host.attach(gpui.clone());
        let light = Palette::new(false);
        let web = Rc::new(EmbedWebView::new(
            "<title>交互测试</title>",
            light,
            Some(gpui.clone()),
            None,
            INITIAL_HEIGHT,
            host.data_store(mtm),
            mtm,
        ));
        let viewport = Bounds::new(point(px(14.), px(30.)), size(px(290.), px(140.)));
        let widget = Bounds::new(point(px(32.), px(10.)), size(px(240.), px(120.)));
        host.begin_frame(false);
        host.set_timeline_viewport(viewport, None);
        host.show(&web, widget, viewport, light);
        host.finish_views(|| panic!("首帧不需要恢复焦点"));
        let clip = host.clip.as_ref().unwrap().1.clone();
        let parent_viewport = gpui.convertRect_toView(gpui.bounds(), Some(&content));
        assert_eq!(
            clip.frame(),
            appkit_frame(viewport, parent_viewport, content.isFlipped())
        );
        assert!(clip.clipsToBounds());
        assert!(!clip.isHidden());
        assert!(web.view.isDescendantOf(&clip));
        assert_eq!(
            web.view.frame(),
            NSRect::new(NSPoint::new(18., 40.), NSSize::new(240., 120.))
        );
        window.makeKeyAndOrderFront(None);
        // 用原生编辑子视图模拟 WebKit 的焦点后代，使 AppKit 裁剪回归独立于网页进程。
        let editor = NSTextView::initWithFrame(NSTextView::alloc(mtm), NSRect::ZERO);
        web.view.addSubview(&editor);
        assert!(window.makeFirstResponder(Some(&editor)));
        crate::webview::capture_gpui_click(&gpui, point(px(60.), px(60.)));
        assert_eq!(window.firstResponder().as_deref(), Some(&****editor));
        crate::webview::capture_gpui_click(&gpui, point(px(60.), px(16.)));
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        assert!(!web.view.isHidden());
        assert!(window.makeFirstResponder(Some(&editor)));
        host.begin_frame(false);
        host.finish_views(|| {
            window.makeFirstResponder(Some(&gpui));
        });
        assert!(web.view.isHidden());
        assert!(clip.isHidden());
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn embedded_html_preserves_webview_while_occluded() {
        let mtm = MainThreadMarker::new().unwrap();
        let window = native_test_window(mtm);
        let content = window.contentView().unwrap();
        let gpui = NSTextView::initWithFrame(NSTextView::alloc(mtm), content.bounds());
        let gpui = gpui.into_super().into_super();
        content.addSubview(&gpui);
        let mut host = EmbedWebViewHost::default();
        host.attach(gpui.clone());
        let clip = host.clip.as_ref().unwrap().1.clone();
        let palette = Palette::new(false);
        let slot = EmbedSlot::default();
        let web = host
            .card_view(&slot, "<title>浮层测试</title>".into(), palette, || {
                None
            })
            .unwrap();
        let view = Rc::downgrade(&web);
        let native = Retained::as_ptr(&web.view);
        let viewport = Bounds::new(point(px(14.), px(30.)), size(px(290.), px(140.)));
        let bounds = Bounds::new(point(px(32.), px(40.)), size(px(240.), px(120.)));
        let paint = |host: &mut EmbedWebViewHost, web: &Rc<EmbedWebView>, occluded, preview| {
            host.begin_frame(occluded);
            host.set_timeline_viewport(viewport, preview);
            if !host.is_occluded(bounds) {
                host.show(web, bounds, viewport, palette);
            }
            host.finish_views(|| assert!(window.makeFirstResponder(Some(&gpui))));
        };
        paint(&mut host, &web, false, None);
        assert!(!clip.isHidden());
        let frame = web.view.frame();
        window.makeKeyAndOrderFront(None);
        let editor = NSTextView::initWithFrame(NSTextView::alloc(mtm), NSRect::ZERO);
        web.view.addSubview(&editor);
        assert!(window.makeFirstResponder(Some(&editor)));

        let preview = Bounds::new(point(px(220.), px(70.)), size(px(78.), px(32.)));
        paint(&mut host, &web, false, Some(preview));
        drop(web);
        assert!(clip.isHidden());
        assert_eq!(window.firstResponder().as_deref(), Some(&**gpui));
        let web = view.upgrade().expect("遮挡时宿主应保留 WebView");
        assert!(web.view.isHiddenOrHasHiddenAncestor());
        assert!(web.view.window().is_none());
        assert!(unsafe { web.view.superview() }.is_none());
        assert_eq!(Retained::as_ptr(&web.view), native);

        paint(&mut host, &web, false, None);
        assert!(!web.view.isHiddenOrHasHiddenAncestor());
        assert!(web.view.isDescendantOf(&clip));
        assert_eq!(web.view.frame(), frame);
        assert_eq!(Retained::as_ptr(&host.shown[0].view), native);
        paint(&mut host, &web, true, None);
        assert!(clip.isHidden());
        paint(
            &mut host,
            &web,
            false,
            Some(Bounds::new(
                point(px(275.), px(40.)),
                size(px(20.), px(32.)),
            )),
        );
        assert_eq!(Retained::as_ptr(&host.shown[0].view), native);
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn embedded_html_evicts_least_recent_offscreen_webview_and_keeps_height() {
        let mtm = MainThreadMarker::new().unwrap();
        let window = native_test_window(mtm);
        let mut host = EmbedWebViewHost::with_cache_limit(2);
        host.attach(window.contentView().unwrap());
        assert!(host.data_store.is_none());
        let palette = Palette::new(false);
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(500.)));
        let html = SharedString::from(r#"<main style="height:120px">组件</main>"#);
        let [first, second, third] = std::array::from_fn(|_| EmbedSlot::default());
        let paint = |host: &mut EmbedWebViewHost, slots: &[&EmbedSlot]| {
            host.begin_frame(false);
            host.set_timeline_viewport(viewport, None);
            for (index, slot) in slots.iter().enumerate() {
                let bounds = Bounds::new(
                    point(px(0.), px(index as f32 * 150.)),
                    size(px(400.), px(150.)),
                );
                let view = host
                    .card_view(slot, html.clone(), palette, || None)
                    .unwrap();
                host.show(&view, bounds, viewport, palette);
            }
            host.finish_views(|| panic!("卡片未取得焦点"));
        };

        assert_eq!(second.height(&html), INITIAL_HEIGHT);
        paint(&mut host, &[&first, &second]);
        let recent = Rc::downgrade(&host.shown[0]);
        let oldest = Rc::downgrade(&host.shown[1]);
        let store = host.data_store(mtm);
        let (measured, evicted_native) = {
            let state = second.0.borrow();
            let web = state.web.as_ref().unwrap();
            assert!(std::ptr::eq(
                &*unsafe { web.view.configuration().websiteDataStore() },
                store,
            ));
            let height = wait_on_main_run_loop("即将淘汰的卡片完成测高", || {
                let height = web.view.ivars().metrics.get().height;
                (height != INITIAL_HEIGHT).then_some(height)
            });
            (height, objc2::rc::Weak::new(&*web.view))
        };

        // 再次显示第一张后，两张旧卡片同时离屏，第二张应先淘汰。
        paint(&mut host, &[&first]);
        paint(&mut host, &[&third]);
        assert!(recent.upgrade().is_some());
        assert!(oldest.upgrade().is_none());
        let visible = Rc::downgrade(&host.shown[0]);
        assert!(second.0.borrow().web.is_none());
        if let Some(view) = evicted_native.load() {
            assert!(unsafe { view.superview() }.is_none());
        }
        assert_eq!(second.0.borrow().last_height.get(), measured);
        assert_eq!(second.height(&html), measured);

        paint(&mut host, &[&first, &second, &third]);
        assert_eq!(host.shown.len(), 3);
        assert!(second.0.borrow().web.is_some());
        assert_eq!(second.height(&html), measured);
        assert!(visible.upgrade().is_some());

        paint(&mut host, &[&first, &second]);
        assert!(recent.upgrade().is_some());
        assert!(visible.upgrade().is_none());
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn embedded_html_releases_idle_view_and_rebuilds_it() {
        let mtm = MainThreadMarker::new().unwrap();
        let window = native_test_window(mtm);
        let mut host = EmbedWebViewHost::default();
        host.idle_timeout = Duration::from_millis(100);
        host.attach(window.contentView().unwrap());
        let slot = EmbedSlot::default();
        let html = SharedString::from("<main>闲置回收后重新显示</main>");
        let palette = Palette::new(false);
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(500.)));
        let paint = |host: &mut EmbedWebViewHost, occluded| {
            host.begin_frame(occluded);
            host.set_timeline_viewport(viewport, None);
            if !occluded {
                let web = host
                    .card_view(&slot, html.clone(), palette, || None)
                    .unwrap();
                host.show(&web, viewport, viewport, palette);
            }
            host.finish_views(|| panic!("卡片未取得焦点"));
        };
        paint(&mut host, false);
        let (old, native, controller, delegate) = {
            let state = slot.0.borrow();
            let web = state.web.as_ref().unwrap();
            let controller = unsafe { web.view.configuration().userContentController() };
            assert_eq!(unsafe { controller.userScripts() }.count(), 2);
            (
                Rc::downgrade(web),
                web.view.clone(),
                controller,
                objc2::rc::Weak::new(&*web.delegate),
            )
        };

        // 模拟 AppKit 每轮事件结束时释放卸树和导航期间的临时引用。
        objc2::rc::autoreleasepool(|_| {
            paint(&mut host, true);
            assert!(slot.0.borrow().idle.is_some());
            paint(&mut host, false);
            assert!(slot.0.borrow().idle.is_none());
            assert!(old.upgrade().is_some());

            paint(&mut host, true);
            wait_on_main_run_loop("遮挡的 WebView 闲置释放", || {
                (old.upgrade().is_none()).then_some(())
            });
        });
        assert!(slot.0.borrow().html.is_none());
        assert!(unsafe { native.navigationDelegate() }.is_none());
        assert!(unsafe { native.UIDelegate() }.is_none());
        assert!(unsafe { native.superview() }.is_none());
        assert_eq!(unsafe { controller.userScripts() }.count(), 0);
        wait_on_main_run_loop("脚本消息处理器释放委托", || {
            delegate.load().is_none().then_some(())
        });

        paint(&mut host, false);
        let state = slot.0.borrow();
        let rebuilt = state.web.as_ref().unwrap();
        assert!(!std::ptr::eq(&*rebuilt.view, &*native));
        assert_eq!(state.html.as_ref(), Some(&html));
        assert!(!rebuilt.view.isHiddenOrHasHiddenAncestor());
        drop(state);
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn embedded_html_sandbox_runs_widgets_and_reports_height() {
        let mtm = MainThreadMarker::new().unwrap();
        let window = native_test_window(mtm);
        let content = window.contentView().unwrap();
        let light = Palette::new(false);
        let dark = Palette::new(true);
        let html = r##"<title>交互测试</title>
            <main style="height:50px; background-color:light-dark(#fff, #16171b)">
            <input id="editor"><a id="jump" href="#editor">跳转</a>
            <a id="local" href="file:///tmp/other.html">本地文件</a>
            </main>
            <script src="data:text/javascript,window.externalRan=1"></script>
            <script>
                window.themeChanges = 0;
                window.addEventListener('themechange', () => window.themeChanges++);
                document.querySelector('#editor').value = '初始';
                window.openai.setWidgetState({privateContent: {selected: 1}}).catch(() => {});
            </script>"##;
        let mut host = EmbedWebViewHost::default();
        let web = EmbedWebView::new(
            html,
            light,
            Some(content.clone()),
            None,
            INITIAL_HEIGHT,
            host.data_store(mtm),
            mtm,
        );
        web.view.setFrame(content.bounds());
        content.addSubview(&web.view);
        web.view.setHidden(false);
        window.makeKeyAndOrderFront(None);
        wait_on_main_run_loop("组件文档加载", || {
            web.delegate.ivars().loaded.get().then_some(())
        });
        assert!(!unsafe { web.view.configuration().websiteDataStore().isPersistent() });
        assert_eq!(
            evaluate_editor_script(&web.view, "JSON.stringify([document.title,document.querySelector('#editor').value,window.externalRan??null,!!window.webkit?.messageHandlers?.tetherEmbedHeight,document.documentElement.className,getComputedStyle(document.querySelector('main')).backgroundColor,window.openai.widgetState.privateContent.selected])"),
            r#"["交互测试","初始",null,false,"light","rgb(255, 255, 255)",1]"#
        );
        wait_on_main_run_loop("组件内容高度", || {
            (web.view.ivars().metrics.get().height == 96.).then_some(())
        });
        crate::webview::tests::install_motion_style_fixture(&web.view);
        crate::webview::tests::assert_web_motion_style(&web.view, false);
        evaluate_editor_script(&web.view, "window.accents=[]; window.addEventListener('appearancechange', e=>accents.push(e.detail.accent_hex)); 'ready'");
        let custom = Palette::with_accent(false, 0xFF0055);
        web.sync_theme(custom);
        web.sync_theme(custom);
        assert_eq!(evaluate_editor_script(&web.view, "JSON.stringify([accents,themeChanges,getComputedStyle(document.documentElement).getPropertyValue('--tether-accent')])"),
            serde_json::json!([["#FF0055"],0,custom.appearance().tokens["--tether-accent"]]).to_string());
        let mut crisp = light;
        crisp.reduce_motion = true;
        web.sync_theme(crisp);
        crate::webview::tests::assert_web_motion_style(&web.view, true);
        web.sync_theme(dark);
        assert_eq!(
            evaluate_editor_script(&web.view, "JSON.stringify([document.documentElement.className,getComputedStyle(document.querySelector('main')).backgroundColor,window.themeChanges,window.openai.widgetState.privateContent.selected])"),
            r#"["dark","rgb(22, 23, 27)",1,1]"#
        );
        evaluate_editor_script(
            &web.view,
            "document.querySelector('main').style.height = '900px'; 'ok'",
        );
        wait_on_main_run_loop("组件高度上限", || {
            (web.view.ivars().metrics.get().height == 680.).then_some(())
        });
        assert!(web.view.ivars().metrics.get().below);

        evaluate_editor_script(&web.view, "document.querySelector('#jump').click(); 'ok'");
        wait_on_main_run_loop("页内锚点", || {
            (evaluate_editor_script(&web.view, "location.hash") == "#editor").then_some(())
        });
        assert_eq!(
            evaluate_editor_script(
                &web.view,
                "document.querySelector('#local').click(); document.title"
            ),
            "交互测试"
        );
        assert_eq!(
            evaluate_editor_script(&web.view, "location.hash"),
            "#editor"
        );
        window.close();
    }

    #[allow(dead_code)] // 由 webview_focus 在主线程调用。
    pub(crate) fn expanded_html_window_releases_its_webview_on_close() {
        NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        let host = Rc::new(RefCell::new(EmbedWebViewHost::default()));
        EmbedWebViewHost::open_window(
            &host,
            "交互预览".into(),
            "<title>交互预览</title>".into(),
            Palette::new(false),
        );
        let (window, view) = {
            let host = host.borrow();
            let popup = host.popups.values().next().unwrap();
            assert!(std::ptr::eq(
                &*unsafe { popup.web.view.configuration().websiteDataStore() },
                host.data_store.as_deref().unwrap(),
            ));
            assert_eq!(popup.window.title().to_string(), "交互预览");
            assert_eq!(
                popup.web.view.frame().size,
                popup.window.contentView().unwrap().bounds().size,
            );
            (popup.window.clone(), popup.web.view.clone())
        };
        EmbedWebViewHost::open_window(
            &host,
            "交互预览".into(),
            "<title>交互预览</title>".into(),
            Palette::new(true),
        );
        assert_eq!(host.borrow().popups.len(), 1);
        assert_eq!(host.borrow().popups.values().next().unwrap().window, window);
        for n in 1..=MAX_POPUPS {
            EmbedWebViewHost::open_window(
                &host,
                "交互预览".into(),
                format!("<div>{n}</div>").into(),
                Palette::new(false),
            );
        }
        assert_eq!(host.borrow().popups.len(), MAX_POPUPS);
        let windows: Vec<_> = host
            .borrow()
            .popups
            .values()
            .map(|p| p.window.clone())
            .collect();
        for popup in windows {
            popup.close();
        }
        assert!(host.borrow().popups.is_empty());
        assert!(unsafe { view.superview() }.is_none());
    }
}
