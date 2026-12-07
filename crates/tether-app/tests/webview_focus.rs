#[cfg(target_os = "macos")]
#[path = "../src/webview.rs"]
#[allow(dead_code)]
mod webview;

#[cfg(target_os = "macos")]
#[path = "../src/notifications.rs"]
#[allow(dead_code, unused_imports)]
mod notifications;

#[cfg(target_os = "macos")]
#[path = "../src/ui/palette.rs"]
#[allow(dead_code, unused_imports)]
mod palette;

#[cfg(target_os = "macos")]
mod ui {
    pub(crate) use crate::palette;
}

#[cfg(target_os = "macos")]
#[path = "../src/embed_webview.rs"]
#[allow(dead_code)]
mod embed_webview;

// AppKit 和 WebKit 要求在进程主线程上创建窗口和视图。
fn main() {
    #[cfg(target_os = "macos")]
    {
        use webview::tests::{
            hidden_webview_notifies_only_for_new_incoming_im_bubbles,
            hiding_webview_restores_gpui_first_responder,
            webview_arrows_move_caret_without_inserting_text,
            webview_focus_bypasses_gpui_key_equivalents, webview_probe_detects_hang_and_rebuilds,
            webview_process_termination_reloads_with_limit,
        };

        let filter = std::env::args()
            .skip(1)
            .find(|argument| !argument.starts_with('-'));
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
            (
                "webview_probe_detects_hang_and_rebuilds",
                webview_probe_detects_hang_and_rebuilds,
            ),
            (
                "webview_process_termination_reloads_with_limit",
                webview_process_termination_reloads_with_limit,
            ),
            (
                "hidden_webview_notifies_only_for_new_incoming_im_bubbles",
                hidden_webview_notifies_only_for_new_incoming_im_bubbles,
            ),
            (
                "presentation_script_collapses_and_restores_the_dot_shell",
                webview::tests::presentation_script_collapses_and_restores_the_dot_shell,
            ),
            (
                "webkit_anchor_fix_paints_after_preload_and_presentation_toggle",
                webview::tests::webkit_anchor_fix_paints_after_preload_and_presentation_toggle,
            ),
            (
                "embedded_html_clips_and_restores_focus",
                embed_webview::tests::embedded_html_clips_and_restores_focus,
            ),
            (
                "embedded_html_preserves_webview_while_occluded",
                embed_webview::tests::embedded_html_preserves_webview_while_occluded,
            ),
            (
                "expanded_html_window_releases_its_webview_on_close",
                embed_webview::tests::expanded_html_window_releases_its_webview_on_close,
            ),
            (
                "embedded_html_sandbox_runs_widgets_and_reports_height",
                embed_webview::tests::embedded_html_sandbox_runs_widgets_and_reports_height,
            ),
        ] {
            if filter.as_ref().is_some_and(|filter| !name.contains(filter)) {
                continue;
            }
            objc2::rc::autoreleasepool(|_| test());
            println!("test {name} ... ok");
        }
    }
}
