//! Tether macOS 原生桌面应用入口。

mod icons;
mod plugin_worker;
mod state;
mod terminal;
mod ui;
#[cfg(target_os = "macos")]
mod webview;

use gpui_kit::{component::Theme, *};
use icons::AppAssets;
#[cfg(target_os = "macos")]
use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};
use ui::TetherWindow;

actions!(tether, [Quit]);

fn main() {
    #[cfg(target_os = "macos")]
    if let Ok(path) = augmented_path(env::var_os("PATH").as_deref(), env::home_dir().as_deref()) {
        // SAFETY: 在初始化 GPUI 或启动工作线程之前设置当前进程的环境。
        unsafe { env::set_var("PATH", path) };
    }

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

#[cfg(target_os = "macos")]
fn augmented_path(
    path: Option<&OsStr>,
    home: Option<&Path>,
) -> Result<OsString, env::JoinPathsError> {
    let mut paths: Vec<_> = path
        .filter(|path| !path.is_empty())
        .into_iter()
        .flat_map(env::split_paths)
        .collect();
    let additions = home
        .map(|home| home.join(".local/bin"))
        .into_iter()
        .chain(["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"].map(PathBuf::from));
    for dir in additions {
        if !paths.contains(&dir) {
            paths.push(dir);
        }
    }
    env::join_paths(paths)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::augmented_path;
    use std::{ffi::OsStr, path::Path};

    #[test]
    fn appends_missing_directories_in_order() {
        let path = OsStr::new("/custom/bin:/opt/homebrew/bin/:/usr/bin:/bin:/usr/sbin:/sbin");
        let home = Path::new("/Users/test with spaces");
        let result = augmented_path(Some(path), Some(home)).unwrap();
        assert_eq!(
            result,
            "/custom/bin:/opt/homebrew/bin/:/usr/bin:/bin:/usr/sbin:/sbin:/Users/test with spaces/.local/bin:/opt/homebrew/sbin:/usr/local/bin"
        );
        assert_eq!(augmented_path(Some(&result), Some(home)).unwrap(), result);
    }

    #[test]
    fn handles_unset_or_empty_path_without_a_home_directory() {
        for path in [None, Some(OsStr::new(""))] {
            assert_eq!(
                augmented_path(path, None).unwrap(),
                "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin"
            );
        }
    }
}
