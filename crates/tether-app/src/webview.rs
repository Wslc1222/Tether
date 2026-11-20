//! 大脑网页的 macOS 原生视图。所有 AppKit / WebKit 操作都在主线程进行。

use std::{cell::RefCell, io, process::Command};

use gpui_kit::{px, Bounds, Pixels, Window};
use objc2::{
    define_class, msg_send, rc::Retained, runtime::ProtocolObject, sel, DefinedClass,
    MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::NSView;
use objc2_foundation::{
    NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURLRequest, NSURL,
};
use objc2_web_kit::{
    WKContentWorld, WKNavigation, WKNavigationAction, WKNavigationDelegate, WKUIDelegate,
    WKUserScript, WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    WKWindowFeatures,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tether_brains::BrainWebPresentation;

struct PagePresentation {
    expected_url: String,
    rule: BrainWebPresentation,
    enabled: bool,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Option<PagePresentation>>]
    struct TetherWebViewDelegate;

    unsafe impl NSObjectProtocol for TetherWebViewDelegate {}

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
    }

    unsafe impl WKNavigationDelegate for TetherWebViewDelegate {
        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish_navigation(&self, view: &WKWebView, _navigation: Option<&WKNavigation>) {
            // 同步加载期间的切换，以及前进后退时从缓存恢复的文档。
            self.sync_presentation(view);
        }
    }
);

impl TetherWebViewDelegate {
    fn sync_presentation(&self, view: &WKWebView) {
        let state = self.ivars().borrow();
        let Some(presentation) = state.as_ref() else {
            return;
        };
        let expected_url = serde_json::to_string(&presentation.expected_url).unwrap();
        let script = NSString::from_str(&format!(
            "window.__tetherPagePresentation?.setEnabled({}, {expected_url});",
            presentation.enabled
        ));
        // SAFETY: 主线程在与用户脚本相同的内容世界和主框架内执行切换。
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

pub(crate) struct WebView {
    view: Retained<WKWebView>,
    delegate: Retained<TetherWebViewDelegate>,
    gpui_view: Retained<NSView>,
}

impl WebView {
    pub(crate) fn new(window: &Window) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return None;
        };
        // SAFETY: GPUI 的 AppKit 句柄在 window 存活期间指向当前窗口的 NSView。
        let gpui_view = unsafe { Retained::retain(handle.ns_view.cast::<NSView>().as_ptr()) }?;
        let content = gpui_view.window()?.contentView()?;

        // SAFETY: 在主线程初始化 WebKit，配置和委托都是有效的 ObjC 对象。
        let (view, delegate) = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&WKWebsiteDataStore::defaultDataStore(mtm));
            let view = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::ZERO,
                &config,
            );
            let delegate: Retained<TetherWebViewDelegate> = msg_send![
                super(TetherWebViewDelegate::alloc(mtm).set_ivars(RefCell::new(None))),
                init
            ];
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            // 保留系统 WebKit 的默认 User-Agent，由系统随 WebKit 更新。
            if cfg!(debug_assertions) && view.respondsToSelector(sel!(setInspectable:)) {
                view.setInspectable(true);
            }
            (view, delegate)
        };

        view.setHidden(true);
        content.addSubview(&view);
        Some(Self {
            view,
            delegate,
            gpui_view,
        })
    }

    pub(crate) fn show(&self, bounds: Bounds<Pixels>) {
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            self.hide();
            return;
        }
        // SAFETY: 视图只在主线程挂载及布局。
        if let Some(parent) = unsafe { self.view.superview() } {
            let viewport = self
                .gpui_view
                .convertRect_toView(self.gpui_view.bounds(), Some(&parent));
            let frame = appkit_frame(bounds, viewport, parent.isFlipped());
            if self.view.frame() != frame {
                self.view.setFrame(frame);
            }
            if self.view.isHidden() {
                self.view.setHidden(false);
            }
        }
    }

    pub(crate) fn hide(&self) {
        if self.view.isHidden() {
            return;
        }
        self.view.setHidden(true);
        if let Some(window) = self.view.window() {
            if window
                .firstResponder()
                .and_then(|responder| responder.downcast::<NSView>().ok())
                .is_some_and(|view| view.isDescendantOf(&self.view))
            {
                window.makeFirstResponder(Some(&self.gpui_view));
            }
        }
    }

    pub(crate) fn navigate(&self, entry_url: &str, rule: Option<BrainWebPresentation>) -> bool {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(entry_url)) else {
            return false;
        };
        if !url.scheme().is_some_and(|scheme| {
            matches!(
                scheme.to_string().to_ascii_lowercase().as_str(),
                "http" | "https" | "data"
            )
        }) {
            return false;
        }
        let presentation = rule.map(|rule| PagePresentation {
            expected_url: url
                .absoluteString()
                .map_or_else(|| entry_url.to_owned(), |url| url.to_string()),
            rule,
            enabled: self.presentation_enabled().unwrap_or(true),
        });
        let previous = self.delegate.ivars().replace(presentation);
        self.register_presentation_script();
        // SAFETY: WebView 及请求均在主线程使用，URL 由 NSURL 构造。
        let started = unsafe {
            self.view
                .loadRequest(&NSURLRequest::requestWithURL(&url))
                .is_some()
        };
        if !started {
            self.delegate.ivars().replace(previous);
            self.register_presentation_script();
        }
        started
    }

    pub(crate) fn presentation_enabled(&self) -> Option<bool> {
        self.delegate
            .ivars()
            .borrow()
            .as_ref()
            .map(|presentation| presentation.enabled)
    }

    pub(crate) fn toggle_presentation(&self) {
        {
            let mut state = self.delegate.ivars().borrow_mut();
            let Some(presentation) = state.as_mut() else {
                return;
            };
            presentation.enabled = !presentation.enabled;
        }
        self.register_presentation_script();
        self.delegate.sync_presentation(&self.view);
    }

    fn register_presentation_script(&self) {
        let state = self.delegate.ivars().borrow();
        // SAFETY: WebKit 配置和脚本均在 WebView 所属的主线程上操作。
        unsafe {
            let controller = self.view.configuration().userContentController();
            controller.removeAllUserScripts();
            if let Some(presentation) = state.as_ref() {
                let mtm = self.delegate.mtm();
                let source = NSString::from_str(&build_presentation_script(
                    &presentation.expected_url,
                    &presentation.rule,
                    presentation.enabled,
                ));
                let script =
                    WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                        WKUserScript::alloc(mtm),
                        &source,
                        WKUserScriptInjectionTime::AtDocumentEnd,
                        true,
                        &WKContentWorld::defaultClientWorld(mtm),
                    );
                controller.addUserScript(&script);
            }
        }
    }

    pub(crate) fn go_back(&self) {
        unsafe { self.view.goBack() };
    }

    pub(crate) fn go_forward(&self) {
        unsafe { self.view.goForward() };
    }

    pub(crate) fn reload(&self) {
        unsafe { self.view.reload() };
    }

    pub(crate) fn browser_url(&self) -> Option<String> {
        let url = unsafe { self.view.URL() }?;
        if !matches!(
            url.scheme()?.to_string().to_ascii_lowercase().as_str(),
            "http" | "https"
        ) {
            return None;
        }
        url.absoluteString().map(|url| url.to_string())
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

impl Drop for WebView {
    fn drop(&mut self) {
        self.view.removeFromSuperview();
    }
}

fn build_presentation_script(
    expected_url: &str,
    rule: &BrainWebPresentation,
    enabled: bool,
) -> String {
    let expected_url = serde_json::to_string(expected_url).unwrap();
    let rule = serde_json::to_string(rule).unwrap();
    let script = r#"
((expectedUrl, {target, content, required, flushOverlay, collapseVariable}, enabled) => {
    const expected = new URL(expectedUrl);
    if (location.origin !== expected.origin) return;

    const dialog = '[role="dialog"], [role="alertdialog"]';
    const hidden = "data-tether-page-hidden";
    const collapsed = "data-tether-page-collapsed";
    const flushed = "data-tether-page-flushed";
    const style = document.createElement("style");
    style.textContent =
        "[" + hidden + "] { display: none !important; }" +
        "[" + flushed + "] { inset-inline-start: 0 !important; }" +
        (collapseVariable ? "[" + collapsed + "] { " + CSS.escape(collapseVariable) + ": 0px !important; }" : "");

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
        if (!(enabled === true && location.origin === expected.origin && location.pathname === expected.pathname)) {
            restore();
            return;
        }

        const panel = unique(target);
        const main = unique(content);
        if (!panel || !main || !required.every(unique) || panel.contains(main) ||
            panel.closest(dialog) || panel.querySelector(dialog) || !document.head) {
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

        if (!style.isConnected) document.head.append(style);
        mark(flushed, overlay);
        mark(collapsed, collapseVariable ? parent : null);
        mark(hidden, panel);
    }

    window.__tetherPagePresentation = {
        setEnabled(v, entry = expectedUrl) {
            enabled = v === true && entry === expectedUrl;
            apply();
        }
    };
    new MutationObserver(apply).observe(document, {childList: true, subtree: true, attributes: true});
    window.addEventListener("popstate", apply);
    window.addEventListener("hashchange", apply);
    document.addEventListener("visibilitychange", apply);
    window.setInterval(apply, 1000);
    apply();
})"#;
    format!("{script}({expected_url}, {rule}, {enabled});")
}

fn appkit_frame(bounds: Bounds<Pixels>, viewport: NSRect, is_flipped: bool) -> NSRect {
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
mod tests {
    use super::*;
    use gpui_kit::{point, size};

    const PREVIEW_RULE: BrainWebPresentation = BrainWebPresentation {
        target: r#"aside[data-name="a\b"]"#,
        content: "main.preview",
        required: &[r#"main [contenteditable="true"]"#, "#tools > nav"],
        flush_overlay: Some("aside ~ div[aria-hidden='true']"),
        collapse_variable: Some("--preview-rail"),
    };

    #[test]
    fn presentation_script_injects_url_and_selectors_as_json() {
        let url = "http://127.0.0.1:8123/preview?value=\"a\\b\"\n#tools";
        let script = build_presentation_script(url, &PREVIEW_RULE, false);
        let (_, arguments) = script.rsplit_once("\n})(").unwrap();
        let arguments = arguments.strip_suffix(");").unwrap();
        let config: serde_json::Value = serde_json::from_str(&format!("[{arguments}]")).unwrap();
        assert_eq!(
            config,
            serde_json::json!([
                url,
                {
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
    fn presentation_script_checks_route_and_layout_and_can_restore_in_place() {
        let script = build_presentation_script("https://example.com/home", &PREVIEW_RULE, true);
        let (guards, _) = script.split_once("mark(hidden, panel);").unwrap();
        for check in [
            "enabled === true && location.origin === expected.origin && location.pathname === expected.pathname",
            "matches.length === 1",
            "unique(target)",
            "unique(content)",
            "required.every(unique)",
            "panel.contains(main)",
            r#"'[role="dialog"], [role="alertdialog"]'"#,
            "panel.closest(dialog) || panel.querySelector(dialog)",
            "candidate.parentElement === parent",
            r#"candidate.getAttribute("aria-hidden") === "true" && candidate.children.length === 0"#,
            r#"position === "absolute" && pointerEvents === "none""#,
        ] {
            assert!(guards.contains(check), "缺少页面守卫 {check}");
        }
        for hook in [
            "function restore()",
            "element.removeAttribute(attribute)",
            "window.__tetherPagePresentation = {",
            "setEnabled(v, entry = expectedUrl)",
            "enabled = v === true && entry === expectedUrl;",
            "new MutationObserver(apply)",
            r#"addEventListener("popstate", apply)"#,
            r#"addEventListener("hashchange", apply)"#,
            r#"addEventListener("visibilitychange", apply)"#,
            "setInterval(apply, 1000)",
        ] {
            assert!(script.contains(hook), "缺少呈现逻辑 {hook}");
        }
        assert!(script.ends_with(", true);"));
    }

    #[test]
    fn maps_the_full_main_area_after_sidebar_toggles_and_window_resizes() {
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
