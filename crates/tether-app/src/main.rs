//! Tether macOS 原生桌面应用入口。

mod icons;
mod plugin_worker;
mod state;
mod terminal;
mod ui;

use gpui_kit::{component::Theme, *};
use icons::AppAssets;
use ui::TetherWindow;

actions!(tether, [Quit]);

fn main() {
    application()
        .with_assets(AppAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            init(cx);
            component::set_locale("zh-CN");
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            cx.set_menus([Menu::new("Tether").items([MenuItem::action("退出 Tether", Quit)])]);

            let bounds = Bounds::centered(None, size(px(1120.), px(720.)), cx);
            open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(820.), px(540.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Tether".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    Theme::sync_system_appearance(Some(window), cx);
                    window
                        .observe_window_appearance(|window, cx| {
                            Theme::sync_system_appearance(Some(window), cx);
                        })
                        .detach();
                    cx.new(|cx| TetherWindow::new(window, cx))
                },
            )
            .expect("无法打开 Tether 窗口");
            cx.activate(true);
        });
}
