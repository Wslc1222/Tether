//! Tether macOS 原生桌面应用入口。

mod attachments;
#[cfg(target_os = "macos")]
mod embed_webview;
mod icons;
mod notifications;
mod permissions;
#[cfg(target_os = "macos")]
mod plugin_webview;
mod plugin_worker;
#[cfg(target_os = "macos")]
mod quick_look;
mod runner_mcp;
mod state;
mod terminal;
#[cfg(test)]
mod test_support;
mod ui;
mod updater;
#[cfg(target_os = "macos")]
mod webview;

use gpui_kit::{
    base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo},
    *,
};
use icons::AppAssets;
#[cfg(target_os = "macos")]
use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};
use ui::{palette, TetherWindow};

actions!(tether, [Quit]);

/// 启动 Tether 桌面应用。
pub fn run() {
    #[cfg(target_os = "macos")]
    if updater::run_helper() {
        return;
    }
    #[cfg(target_os = "macos")]
    if let Ok(path) = augmented_path(env::var_os("PATH").as_deref(), env::home_dir().as_deref()) {
        // SAFETY: 在初始化 GPUI 或启动工作线程之前设置当前进程的环境。
        unsafe { env::set_var("PATH", path) };
    }

    // 在 AppKit 完成启动前注册代理，接收从通知启动应用时的点击动作。
    let (notifications, notification_actions) = notifications::NotificationManager::new();
    application()
        .with_assets(AppAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            init(cx);
            component::set_locale("zh-CN");
            #[cfg(not(target_os = "macos"))]
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            ui::bind_diff_keys(cx);
            set_app_menus(cx);

            let bounds = Bounds::centered(None, size(px(1120.), px(720.)), cx);
            let opening = open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(820.), px(540.))),
                    // 透明标题栏中的控件需要先于 AppKit 收到完整的鼠标连击序列。
                    app_owns_titlebar_drag: cfg!(target_os = "macos"),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Tether".into()),
                        appears_transparent: cfg!(target_os = "macos"),
                        traffic_light_position: cfg!(target_os = "macos").then(|| {
                            point(px(19.), px(ui::TOP_INSET + (ui::CHROME_TOP - 12.) * 0.5))
                        }),
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    palette::sync(window, cx);
                    window.observe_window_appearance(palette::sync).detach();
                    let content = cx.new(|cx| {
                        TetherWindow::new(window, cx, notifications, notification_actions)
                    });
                    #[cfg(target_os = "macos")]
                    {
                        let view = content.downgrade();
                        window.on_window_should_close(cx, move |window, cx| {
                            view.update(cx, |view, cx| view.can_close_window(window, cx))
                                .unwrap_or(true)
                        });
                        let view = content.downgrade();
                        let handle = window.window_handle();
                        cx.on_action(move |_: &Quit, cx| {
                            let view = view.clone();
                            cx.defer(move |cx| {
                                let close = handle
                                    .update(cx, |_, window, cx| {
                                        view.update(cx, |view, cx| {
                                            view.can_close_window(window, cx)
                                        })
                                        .unwrap_or(true)
                                    })
                                    .unwrap_or(true);
                                if close {
                                    cx.quit();
                                }
                            });
                        });
                    }
                    #[cfg(target_os = "macos")]
                    let content = cx.new(|_| MacWindowChrome {
                        content,
                        gesture: TitlebarGesture::default(),
                    });
                    content
                },
            );
            cx.spawn(async move |cx| {
                opening.await.expect("无法打开 Tether 窗口");
                cx.update(|cx| cx.activate(true));
            })
            .detach();
        });
}

#[cfg(target_os = "macos")]
struct MacWindowChrome {
    content: Entity<TetherWindow>,
    gesture: TitlebarGesture,
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct TitlebarGesture {
    draggable: bool,
    first_press_blank: bool,
}

#[cfg(target_os = "macos")]
impl TitlebarGesture {
    fn press(&mut self, event: &MouseDownEvent, default_prevented: bool) -> bool {
        // 控件可能在首击后移动，只有两次都按在顶栏空白区才执行系统双击动作。
        let blank = event.position.y >= px(0.)
            && event.position.y < px(ui::TOP_INSET + ui::CHROME_TOP)
            && event.position.x >= px(78.)
            && !default_prevented;
        let double_click = event.click_count == 2 && self.first_press_blank && blank;
        self.first_press_blank = event.click_count == 1 && blank;
        self.draggable = self.first_press_blank;
        double_click
    }
}

#[cfg(target_os = "macos")]
impl Render for MacWindowChrome {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|chrome, event: &MouseDownEvent, window, _| {
                    if chrome.gesture.press(event, window.default_prevented()) {
                        window.titlebar_double_click();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|chrome, _, _, _| chrome.gesture.draggable = false),
            )
            .on_mouse_move(cx.listener(|chrome, event: &MouseMoveEvent, window, cx| {
                if std::mem::take(&mut chrome.gesture.draggable)
                    && event.pressed_button == Some(MouseButton::Left)
                {
                    chrome.gesture.first_press_blank = false;
                    base::TextSelection::end(window, cx);
                    cx.stop_active_drag(window);
                    window.start_window_move();
                }
            }))
            .child(self.content.clone())
    }
}

fn set_app_menus(cx: &App) {
    cx.set_menus([
        Menu::new("Tether").items([MenuItem::action("退出 Tether", Quit)]),
        Menu::new("编辑").items([
            MenuItem::os_action("撤销", Undo, OsAction::Undo),
            MenuItem::os_action("重做", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("剪切", Cut, OsAction::Cut),
            MenuItem::os_action("复制", Copy, OsAction::Copy),
            MenuItem::os_action("粘贴", Paste, OsAction::Paste),
            MenuItem::os_action("全选", SelectAll, OsAction::SelectAll),
        ]),
    ]);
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
    use super::{augmented_path, set_app_menus};
    use gpui_kit::{
        component::input::{Textarea, TextareaState},
        px, size, AppContext, ClipboardItem, Context, Entity, IntoElement, KeyDownEvent, Keystroke,
        OsAction, OwnedMenuItem, PlatformInput, Render, TestAppContext, Window,
    };
    use std::{ffi::OsStr, path::Path};

    #[test]
    fn titlebar_double_click_requires_two_blank_presses() {
        let mut gesture = super::TitlebarGesture::default();
        let press = |click_count| gpui_kit::MouseDownEvent {
            position: gpui_kit::point(px(640.), px(20.)),
            button: gpui_kit::MouseButton::Left,
            click_count,
            ..Default::default()
        };
        // 首击关闭停靠面板后，同一坐标变成空白区。
        assert!(!gesture.press(&press(1), true));
        assert!(!gesture.draggable);
        assert!(!gesture.press(&press(2), false));
        assert!(!gesture.press(&press(1), false));
        assert!(gesture.draggable);
        assert!(!gesture.press(&press(2), true));
        assert!(!gesture.press(&press(1), false));
        assert!(gesture.press(&press(2), false));
        assert!(!gesture.press(&press(3), false));
        let mut edge = press(1);
        edge.position.y = px(crate::ui::TOP_INSET + crate::ui::CHROME_TOP);
        gesture.press(&edge, false);
        assert!(!gesture.draggable);
        edge.position.y -= px(1.);
        gesture.press(&edge, false);
        assert!(gesture.draggable);
        edge.position.x = px(32.);
        gesture.press(&edge, false);
        assert!(!gesture.draggable);
    }

    #[gpui_kit::test]
    fn edit_menu_keeps_textarea_paste_single_and_consumed(cx: &mut TestAppContext) {
        struct Composer(Entity<TextareaState>);

        impl Render for Composer {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                Textarea::new(&self.0)
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            set_app_menus(cx);
            let menus = cx.get_menus().unwrap();
            let edit_menu = menus.iter().find(|menu| menu.name == "编辑").unwrap();
            assert!(edit_menu.items.iter().any(|item| matches!(
                item,
                OwnedMenuItem::Action {
                    os_action: Some(OsAction::Paste),
                    ..
                }
            )));
        });

        let handle = cx.open_window(size(px(400.), px(200.)), |window, cx| {
            let input = cx.new(|cx| {
                let input = TextareaState::new(window, cx);
                input.focus(window, cx);
                input
            });
            Composer(input)
        });
        cx.write_to_clipboard(ClipboardItem::new_string("粘贴一次".into()));
        cx.update_window(handle.into(), |root, window, cx| {
            let result = window.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse("cmd-v").unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            assert!(!result.propagate);
            let composer = root.downcast::<Composer>().unwrap();
            assert_eq!(composer.read(cx).0.read(cx).value(), "粘贴一次");
        })
        .unwrap();
    }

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
