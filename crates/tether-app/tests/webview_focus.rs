#[cfg(target_os = "macos")]
#[path = "../src/webview.rs"]
#[allow(dead_code)]
mod webview;

// AppKit 和 WebKit 要求在进程主线程上创建窗口和视图。
fn main() {
    #[cfg(target_os = "macos")]
    {
        objc2::rc::autoreleasepool(|_| webview::tests::hiding_webview_restores_gpui_first_responder());
        println!("test hiding_webview_restores_gpui_first_responder ... ok");
    }
}
