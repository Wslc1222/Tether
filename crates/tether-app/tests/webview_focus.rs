#[cfg(target_os = "macos")]
#[path = "../src/webview.rs"]
#[allow(dead_code)]
mod webview;

// AppKit 和 WebKit 要求在进程主线程上创建窗口和视图。
fn main() {
    #[cfg(target_os = "macos")]
    {
        use webview::tests::{
            hiding_webview_restores_gpui_first_responder,
            webview_arrows_move_caret_without_inserting_text,
            webview_focus_bypasses_gpui_key_equivalents,
        };

        for (name, test) in [
            (
                "hiding_webview_restores_gpui_first_responder",
                hiding_webview_restores_gpui_first_responder as fn(),
            ),
            (
                "webview_focus_bypasses_gpui_key_equivalents",
                webview_focus_bypasses_gpui_key_equivalents,
            ),
            (
                "webview_arrows_move_caret_without_inserting_text",
                webview_arrows_move_caret_without_inserting_text,
            ),
        ] {
            objc2::rc::autoreleasepool(|_| test());
            println!("test {name} ... ok");
        }
    }
}
