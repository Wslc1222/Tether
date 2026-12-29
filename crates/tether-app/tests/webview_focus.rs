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

#[cfg(target_os = "macos")]
#[path = "../src/plugin_webview.rs"]
#[allow(dead_code)]
mod plugin_webview;

#[cfg(target_os = "macos")]
#[path = "../src/quick_look.rs"]
mod quick_look;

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
                "detached_webview_preserves_focus_and_dom",
                webview::tests::detached_webview_preserves_focus_and_dom,
            ),
            (
                "hidden_webview_click_recovers_first_responder",
                webview::tests::hidden_webview_click_recovers_first_responder,
            ),
            (
                "detached_webview_cancels_file_chooser",
                webview::tests::detached_webview_cancels_file_chooser,
            ),
            (
                "detached_webview_delivers_idle_notifications",
                webview::tests::detached_webview_delivers_idle_notifications,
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
                "hidden_webview_notifies_for_gemini_agent_proactive_bubbles",
                webview::tests::hidden_webview_notifies_for_gemini_agent_proactive_bubbles,
            ),
            (
                "webview_routes_external_target_blank_and_recovers_on_close",
                webview::tests::webview_routes_external_target_blank_and_recovers_on_close,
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
                "embedded_html_evicts_least_recent_offscreen_webview_and_keeps_height",
                embed_webview::tests::embedded_html_evicts_least_recent_offscreen_webview_and_keeps_height,
            ),
            (
                "embedded_html_releases_idle_view_and_rebuilds_it",
                embed_webview::tests::embedded_html_releases_idle_view_and_rebuilds_it,
            ),
            (
                "plugin_webview_loads_local_resources_with_csp",
                plugin_webview::tests::plugin_webview_loads_local_resources_with_csp,
            ),
            (
                "plugin_webview_does_not_open_scripted_links",
                plugin_webview::tests::plugin_webview_does_not_open_scripted_links,
            ),
            (
                "plugin_webview_network_hints_make_no_loopback_connections",
                plugin_webview::tests::plugin_webview_network_hints_make_no_loopback_connections,
            ),
            (
                "plugin_webview_disables_webrtc",
                plugin_webview::tests::plugin_webview_disables_webrtc,
            ),
            (
                "plugin_webview_bridges_requests_events_and_filters_old_pages",
                plugin_webview::tests::plugin_webview_bridges_requests_events_and_filters_old_pages,
            ),
            (
                "quick_look_panel_data_source_tracks_selected_file",
                quick_look::panel_data_source_tracks_selected_file,
            ),
            (
                "bundled_preview_renders_workspace_files_in_webkit",
                bundled_preview_renders_workspace_files_in_webkit,
            ),
            (
                "visible_plugin_textarea_accepts_click_then_returns_focus",
                plugin_webview::tests::visible_plugin_textarea_accepts_click_then_returns_focus,
            ),
            (
                "html_preview_sandbox",
                plugin_webview::tests::html_preview_sandbox,
            ),
            (
                "preview_reparents_without_reload_and_streams_ranges",
                plugin_webview::tests::preview_reparents_without_reload_and_streams_ranges,
            ),
            (
                "plugin_webview_retains_occluded_state_and_releases_on_idle",
                plugin_webview::tests::plugin_webview_retains_occluded_state_and_releases_on_idle,
            ),
            (
                "plugin_webview_rebuilds_after_termination_with_a_limit",
                plugin_webview::tests::plugin_webview_rebuilds_after_termination_with_a_limit,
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

#[cfg(target_os = "macos")]
fn bundled_preview_renders_workspace_files_in_webkit() {
    use objc2_app_kit::{NSBitmapImageRep, NSColorSpace, NSImage};
    use objc2_foundation::NSError;
    use std::{cell::Cell, fmt::Write, rc::Rc};
    use webview::tests::wait_on_main_run_loop;

    // 三页使用不同填色。首屏用快照验红色，第二页用于跨槽位迁移。
    let three_pages = |first_width: &str| {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] >>".to_owned(),
        ];
        for stream in 6..=8 {
            let width = if stream == 6 { first_width } else { "200" };
            objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} 200] /Resources << >> /Contents {stream} 0 R >>"));
        }
        for color in ["1 0 0", "0 1 0", "0 0 1"] {
            let content = format!("{color} rg 0 0 200 200 re f\n");
            objects.push(format!(
                "<< /Length {} >>\nstream\n{content}endstream",
                content.len()
            ));
        }
        let size = objects.len() + 1;
        let mut pdf = String::from("%PDF-1.4\n");
        let mut xref = format!("xref\n0 {size}\n0000000000 65535 f \n");
        for (index, object) in objects.iter().enumerate() {
            writeln!(xref, "{:010} 00000 n ", pdf.len()).unwrap();
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1).unwrap();
        }
        let offset = pdf.len();
        writeln!(
            pdf,
            "{xref}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF"
        )
        .unwrap();
        pdf.into_bytes()
    };
    plugin_webview::tests::bundled_preview_renders_workspace_files_in_webkit(
        &three_pages("200"),
        &three_pages("0.01"),
        |view| {
            wait_on_main_run_loop("PDF 内嵌页面绘制红色像素", || {
                let captured = Rc::new(Cell::new(None));
                let done = captured.clone();
                let completion =
                    block2::RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
                        // SAFETY: WebKit 在回调期间借出快照。
                        let bitmap = unsafe { image.as_ref() }
                            .and_then(NSImage::TIFFRepresentation)
                            .and_then(|data| NSBitmapImageRep::imageRepWithData(&data));
                        done.set(Some(bitmap));
                    });
                unsafe { view.takeSnapshotWithConfiguration_completionHandler(None, &completion) };
                let bitmap =
                    wait_on_main_run_loop("PDF 网页快照", || captured.take()).expect("快照失败");
                // AppKit 的设备色彩转换后纯红样本在 sRGB 下约为 (1, 0.15, 0)。
                // 要求网格内大面积高饱和红色，避免界面图标或文字触发假阳性。
                let mut red = 0;
                for y in 10..19 {
                    for x in 3..17 {
                        let color = bitmap
                            .colorAtX_y(x * bitmap.pixelsWide() / 20, y * bitmap.pixelsHigh() / 20)
                            .unwrap()
                            .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
                            .unwrap();
                        if color.redComponent() > 0.9
                            && color.greenComponent() < 0.2
                            && color.blueComponent() < 0.2
                        {
                            red += 1;
                        }
                    }
                }
                (red >= 60).then_some(())
            });
        },
    );
}
