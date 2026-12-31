use gpui_kit::{
    component::{Theme, ThemeMode},
    point, px, rgb, size, Hsla, MouseButton, TestAppContext, VisualTestContext,
};
use std::borrow::Cow;
use tether_bots::BotDescriptor;
use tether_core::FollowUpMode;

use crate::notifications::{NotificationAction, NotificationManager, WebNotificationEvent};
use crate::test_support::painted_bounds;

use super::{
    bridge::BridgeState,
    merge_rail_order, parse_rail_order, reorder_rail, serialize_rail_order,
    settings::{parse_follow_up_mode, serialize_follow_up_mode},
    RailItem, TetherWindow, View, CHROME_TOP,
};

#[test]
fn follow_up_mode_round_trips_and_defaults_to_steer() {
    assert_eq!(serialize_follow_up_mode(FollowUpMode::Steer), "steer");
    assert_eq!(serialize_follow_up_mode(FollowUpMode::Queue), "queue");
    for mode in [FollowUpMode::Steer, FollowUpMode::Queue] {
        assert_eq!(parse_follow_up_mode(serialize_follow_up_mode(mode)), mode);
    }
    assert_eq!(parse_follow_up_mode(""), FollowUpMode::Steer);
    assert_eq!(parse_follow_up_mode("未知"), FollowUpMode::Steer);
}

#[gpui_kit::test]
fn settings_switch_the_default_follow_up_mode(cx: &mut TestAppContext) {
    #[cfg(target_os = "macos")]
    let (defaults, key, previous) = {
        let defaults = super::NSUserDefaults::standardUserDefaults();
        let key = super::NSString::from_str(super::FOLLOW_UP_MODE_KEY);
        let previous = defaults.objectForKey(&key);
        (defaults, key, previous)
    };
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(900.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Settings, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.follow_up_mode, FollowUpMode::Steer);
        })
        .unwrap();
    for (selector, expected) in [
        ("follow-up-mode-queue", FollowUpMode::Queue),
        ("follow-up-mode-steer", FollowUpMode::Steer),
    ] {
        let bounds = visual.debug_bounds(selector).unwrap();
        visual.simulate_click(bounds.center(), Default::default());
        handle
            .update(&mut visual, |view, _, _| {
                assert_eq!(view.follow_up_mode, expected);
            })
            .unwrap();
        #[cfg(target_os = "macos")]
        assert_eq!(
            parse_follow_up_mode(&defaults.stringForKey(&key).unwrap().to_string()),
            expected
        );
    }
    #[cfg(target_os = "macos")]
    // 恢复运行测试前的设置。
    unsafe {
        defaults.setObject_forKey(previous.as_deref(), &key);
    }
}

#[test]
fn initial_view_uses_command_by_default_and_recognizes_navigation_pages() {
    for (value, expected) in [
        (None, View::Command),
        (Some(""), View::Command),
        (Some("unknown"), View::Command),
        (Some("command"), View::Command),
        (Some("bot_web"), View::BotWeb),
        (Some("brain-web"), View::BotWeb),
        (Some("bot-web"), View::BotWeb),
        (Some("web"), View::BotWeb),
        (Some("bridge"), View::Settings),
        (Some("plugins"), View::Plugins),
        (Some("settings"), View::Settings),
    ] {
        assert_eq!(View::initial(value, false), expected);
    }
    assert_eq!(View::initial(None, true), View::BotWeb);
    assert_eq!(View::initial(Some("bridge"), true), View::Settings);
}

#[test]
fn rail_reorder_merges_new_plugins_and_keeps_unavailable_plugins() {
    use super::BuiltInRailView::{Command, Plugins, Settings};

    let mut order = merge_rail_order(
        &parse_rail_order("command,plugin:offline,bot_web,plugins"),
        ["alpha", "zeta"].into_iter(),
    );
    assert_eq!(
        serialize_rail_order(&order),
        "command,plugin:offline,bot_web,plugins,plugin:alpha,plugin:zeta"
    );
    let alpha = RailItem::Plugin("alpha".into());
    let command = RailItem::BuiltIn(Command);
    assert!(reorder_rail(&mut order, &alpha, &command));
    assert_eq!(
        serialize_rail_order(&order),
        "plugin:alpha,command,plugin:offline,bot_web,plugins,plugin:zeta"
    );
    assert!(reorder_rail(
        &mut order,
        &command,
        &RailItem::BuiltIn(Plugins)
    ));
    assert!(!reorder_rail(&mut order, &alpha, &alpha));
    assert!(!reorder_rail(
        &mut order,
        &alpha,
        &RailItem::BuiltIn(Settings)
    ));
    assert_eq!(
        serialize_rail_order(&order),
        "plugin:alpha,plugin:offline,bot_web,plugins,command,plugin:zeta"
    );
    assert_eq!(
        merge_rail_order(&order, ["alpha", "offline", "zeta"].into_iter()),
        order
    );
}

#[test]
fn rail_order_round_trips_and_repairs_saved_slots() {
    for (raw, expected) in [
        ("brain_web,command,bot_web", "bot_web,command,plugins"),
        ("bot_web,command,plugins", "bot_web,command,plugins"),
        ("", "command,bot_web,plugins"),
        ("unknown,settings", "command,bot_web,plugins"),
        ("plugins", "plugins,command,bot_web"),
        (
            " plugins,plugins, ,unknown, bot_web,settings ",
            "plugins,bot_web,command",
        ),
        (
            "plugin:plugins,plugin:,command,plugin:bad id,plugin:plugins,plugin:Group_A",
            "plugin:plugins,command,plugin:Group_A,bot_web,plugins",
        ),
    ] {
        let order = parse_rail_order(raw);
        assert_eq!(serialize_rail_order(&order), expected);
        assert_eq!(parse_rail_order(expected), order);
    }
}

#[gpui_kit::test]
fn chrome_top_bars_share_height_and_alignment(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Command, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let assert_top_bars = |visual: &mut VisualTestContext, selectors: &[&'static str]| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        assert!(visual.debug_bounds("rail-chrome-top").is_none());
        for &selector in selectors {
            let bounds = visual
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("找不到顶栏 {selector}"));
            assert_eq!(bounds.size.height, px(CHROME_TOP), "{selector}");
            assert_eq!(bounds.top(), px(0.), "{selector}");
        }
    };

    assert_top_bars(&mut visual, &["window-chrome", "command-header"]);
    handle
        .update(&mut visual, |view, window, cx| {
            view.load_test_right_panel(window, cx);
            view.set_plugin_panel_open(true, cx);
        })
        .unwrap();
    assert_top_bars(
        &mut visual,
        &["window-chrome", "command-header", "plugin-panel-header"],
    );

    #[cfg(target_os = "macos")]
    {
        let bot_web = visual.debug_bounds("rail-item:bot_web").unwrap();
        visual.simulate_click(bot_web.center(), Default::default());
        assert_top_bars(&mut visual, &["window-chrome", "bot-web-toolbar"]);
    }
}

#[gpui_kit::test]
fn dark_islands_have_rounded_edges_and_reveal_grips_only_on_interaction(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        Theme::change(ThemeMode::Dark, None, cx);
        super::Palette::new(true).apply(cx);
    });
    let handle = cx.open_window(size(px(1500.), px(640.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Command, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    handle
        .update(&mut visual, |view, window, cx| {
            view.load_test_right_panel(window, cx);
            view.set_plugin_panel_open(true, cx);
        })
        .unwrap();
    visual.update(|window, cx| window.draw(cx).clear(cx));
    let chrome = visual.debug_bounds("window-chrome").unwrap();
    let pill = visual.debug_bounds("rail-selection").unwrap();
    let icon = visual.debug_bounds("rail-item:command").unwrap();
    assert_eq!(pill.center(), icon.center());
    assert!(pill.size.width > icon.size.width);
    let p = super::Palette::new(true);
    assert!((0.10..=0.16).contains(&p.island_border.a));
    for (selector, fill) in [
        ("rail-island", p.rail_bg),
        ("sidebar-island", p.sidebar_bg),
        ("main-island", p.island_bg),
        ("plugin-right-panel", p.island_bg),
        ("plugin-tab:session:empty", p.surface_bg),
        ("rail-selection", p.selected_bg()),
    ] {
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector}"));
        visual.update(|window, _| {
            let scale = window.scale_factor();
            let bounds = bounds.scale(scale);
            let quads = window.painted_quads();
            assert!(
                quads
                    .iter()
                    .any(|q| q.bounds == bounds && q.background == fill.into()),
                "{selector}"
            );
            assert!(
                quads.iter().any(|q| q.bounds == bounds
                    && q.border_color == p.island_border
                    && q.corner_radii.top_left > px(0.).scale(scale)),
                "{selector}"
            );
            assert!(
                !quads.iter().any(|q| q.bounds.top() == bounds.top()
                    && bounds.contains(&q.bounds.center())
                    && q.bounds.size.height == px(1.).scale(scale)
                    && !q.background.is_transparent()),
                "{selector}"
            );
        });
    }
    visual.update(|window, _| {
        let bounds = chrome.scale(window.scale_factor());
        assert!(!window
            .painted_quads()
            .iter()
            .any(|q| q.bounds == bounds && !q.background.is_transparent()));
    });
    for selector in ["sidebar-resize", "panel-resize"] {
        let gap = visual.debug_bounds(selector).unwrap();
        let visible = |visual: &mut VisualTestContext| {
            visual.update(|window, cx| {
                window.draw(cx).clear(cx);
                let scale = window.scale_factor();
                window.painted_quads().iter().any(|q| {
                    gap.scale(scale).contains(&q.bounds.center())
                        && q.bounds.size == size(px(3.), px(36.)).scale(scale)
                        && !q.background.is_transparent()
                })
            })
        };
        assert!(!visible(&mut visual), "{selector}");
        visual.simulate_mouse_move(
            point(gap.center().x, gap.top() + px(60.)),
            None,
            Default::default(),
        );
        assert!(visible(&mut visual), "{selector}");
        visual.simulate_mouse_move(chrome.center(), None, Default::default());
        assert!(!visible(&mut visual), "{selector}");
    }
}

#[gpui_kit::test]
fn rail_drag_reorders_fixed_slots_and_preserves_click_navigation(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Command, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    let selectors = ["rail-slot:0", "rail-slot:1", "rail-slot:2"];
    let slots = selectors.map(|selector| visual.debug_bounds(selector).unwrap());
    assert!(slots
        .windows(2)
        .all(|pair| pair[0].bottom() < pair[1].top()));
    let settings = visual.debug_bounds("rail-item:settings").unwrap();
    assert!(slots[2].bottom() < settings.top());
    let assert_slots = |visual: &mut VisualTestContext, items| {
        for ((selector, bounds), item) in selectors.into_iter().zip(slots).zip(items) {
            assert_eq!(bounds.size, size(px(32.), px(32.)));
            assert_eq!(visual.debug_bounds(selector), Some(bounds));
            assert_eq!(visual.debug_bounds(item), Some(bounds));
        }
        assert_eq!(visual.debug_bounds("rail-item:settings"), Some(settings));
    };
    assert_slots(
        &mut visual,
        [
            "rail-item:command",
            "rail-item:bot_web",
            "rail-item:plugins",
        ],
    );

    let drag = |visual: &mut VisualTestContext, from, to| {
        visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(
            from + point(px(0.), px(4.)),
            MouseButton::Left,
            Default::default(),
        );
        assert!(visual.update(|_, cx| cx.has_active_drag()));
        visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
        assert!(!visual.update(|_, cx| cx.has_active_drag()));
    };
    drag(&mut visual, slots[0].center(), slots[2].center());
    let reordered = [
        "rail-item:bot_web",
        "rail-item:plugins",
        "rail-item:command",
    ];
    assert_slots(&mut visual, reordered);

    let from = slots[1].center();
    let gap = point(from.x, (slots[1].bottom() + slots[2].top()) / 2.);
    for target in [settings.center(), gap, from] {
        drag(&mut visual, from, target);
        assert_slots(&mut visual, reordered);
        handle
            .update(&mut visual, |view, _, _| {
                assert_eq!(view.view, View::Command)
            })
            .unwrap();
    }

    visual.simulate_click(slots[1].center(), Default::default());
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.view, View::Plugins)
        })
        .unwrap();
    assert_slots(&mut visual, reordered);
}

#[gpui_kit::test]
fn rail_marks_bot_web_notifications_until_each_bot_is_viewed(cx: &mut TestAppContext) {
    const FIRST: BotDescriptor = BotDescriptor {
        id: Cow::Borrowed("test-bot-a"),
        display_name: Cow::Borrowed("测试 Bot A"),
        web_url: Some(Cow::Borrowed("https://example.invalid/")),
        web_presentation: None,
        web_notification: None,
        fields: Cow::Borrowed(&[]),
    };
    static BOTS: [BotDescriptor; 2] = [
        FIRST,
        BotDescriptor {
            id: Cow::Borrowed("test-bot-b"),
            display_name: Cow::Borrowed("测试 Bot B"),
            ..FIRST
        },
    ];
    const BADGE: &str = "rail-unread:bot_web";
    const BOT_WEB_ITEM: &str = "rail-item:bot_web";

    let [first, second] = BOTS.each_ref();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.bridge = BridgeState::with_test_bots(&[first, second]);
        view.notifications = NotificationManager::disabled_for_test();
        view.subscribe_web_notifications(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let redraw = |visual: &mut VisualTestContext| {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    let sender = handle
        .update(&mut visual, |view, window, _| {
            window.activate_window();
            view.bot_web.notifications.as_ref().unwrap().clone()
        })
        .unwrap();
    let notify = |visual: &mut VisualTestContext, bot: &BotDescriptor| {
        sender
            .try_send(WebNotificationEvent {
                bot_id: bot.id.to_string(),
                title: None,
                body: None,
            })
            .unwrap();
        redraw(visual);
    };
    let assert_unread = |visual: &mut VisualTestContext, ids: &[&str]| {
        assert_eq!(visual.debug_bounds(BADGE).is_some(), !ids.is_empty());
        handle
            .update(visual, |view, _, _| {
                assert_eq!(view.unread_bot_webs.len(), ids.len());
                assert!(ids.iter().all(|id| view.unread_bot_webs.contains(*id)));
            })
            .unwrap();
    };

    redraw(&mut visual);
    assert!(visual.update(|window, _| window.is_window_active()));
    assert_unread(&mut visual, &[]);

    notify(&mut visual, first);
    let badge = visual.debug_bounds(BADGE).unwrap();
    let item = visual.debug_bounds(BOT_WEB_ITEM).unwrap();
    assert_eq!(badge.size, size(px(8.), px(8.)));
    assert_eq!(badge.top() - item.top(), px(4.));
    assert_eq!(item.right() - badge.right(), px(4.));
    for (mode, color) in [(ThemeMode::Light, 0xA8262D), (ThemeMode::Dark, 0xFF8082)] {
        visual.update(|window, cx| {
            Theme::change(mode, None, cx);
            window.draw(cx).clear(cx);
            let bounds = badge.scale(window.scale_factor());
            let color = Hsla::from(rgb(color));
            assert_eq!(
                painted_bounds(
                    window.painted_quads().iter().filter(|quad| {
                        quad.bounds == bounds && quad.background == color.into()
                    })
                ),
                Some(bounds)
            );
        });
    }
    visual.simulate_click(badge.center(), Default::default());
    redraw(&mut visual);
    assert_unread(&mut visual, &[]);

    notify(&mut visual, first);
    assert_unread(&mut visual, &[]);
    notify(&mut visual, second);
    assert_unread(&mut visual, &[second.id.as_ref()]);

    let command = visual.debug_bounds("rail-item:command").unwrap();
    visual.simulate_click(command.center(), Default::default());
    notify(&mut visual, first);
    assert_unread(&mut visual, &[first.id.as_ref(), second.id.as_ref()]);
    let item = visual.debug_bounds(BOT_WEB_ITEM).unwrap();
    visual.simulate_click(item.center(), Default::default());
    redraw(&mut visual);
    assert_unread(&mut visual, &[second.id.as_ref()]);

    handle
        .update(&mut visual, |view, window, cx| {
            view.select_bot_web(second.id.as_ref(), window, cx);
        })
        .unwrap();
    redraw(&mut visual);
    assert_unread(&mut visual, &[]);

    visual.deactivate_window();
    notify(&mut visual, first);
    notify(&mut visual, second);
    assert_unread(&mut visual, &[first.id.as_ref(), second.id.as_ref()]);
    visual.update(|window, _| window.activate_window());
    redraw(&mut visual);
    assert_unread(&mut visual, &[first.id.as_ref()]);

    visual.deactivate_window();
    notify(&mut visual, second);
    handle
        .update(&mut visual, |view, window, cx| {
            view.open_notification(
                NotificationAction::OpenBotWeb(second.id.to_string()),
                window,
                cx,
            );
            assert_eq!(view.view, View::BotWeb);
        })
        .unwrap();
    redraw(&mut visual);
    assert_unread(&mut visual, &[first.id.as_ref()]);
}

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::{mpsc, Arc};

    use gpui_kit::{px, size, TestAppContext};
    use tether_core::{AccessMode, AgentRunner, SessionOrigin, SqliteStore, TetherRuntime};

    use super::View;
    use crate::{
        state::ConsoleState,
        ui::{new_session::tests::TestRunner, TetherWindow},
    };

    #[gpui_kit::test]
    fn web_session_sidebar_collapses_and_session_selection_returns_to_command(
        cx: &mut TestAppContext,
    ) {
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let (sent, _) = mpsc::channel();
        let runner = Arc::new(TestRunner(sent));
        let runner_id = runner.id();
        runtime.register_runner(runner.clone());
        let directory = tempfile::tempdir().unwrap();
        let workspace = runtime
            .add_workspace(directory.path(), AccessMode::ReadOnly)
            .unwrap();
        let initial_session = runtime
            .create_session(
                &workspace.id,
                runner_id,
                SessionOrigin::Local,
                "当前会话",
                None,
                None,
            )
            .unwrap();
        let session = runtime
            .create_session(
                &workspace.id,
                runner_id,
                SessionOrigin::Local,
                "另一个会话",
                None,
                None,
            )
            .unwrap();
        cx.update(gpui_kit::init);
        let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
            let mut view = TetherWindow::loading(window, cx, View::BotWeb, false);
            view.state = ConsoleState::load(&runtime).unwrap();
            view.state.select(&runtime, &initial_session.id).unwrap();
            view.state
                .sessions
                .iter_mut()
                .find(|row| row.session.id == session.id)
                .unwrap()
                .session
                .unread = true;
            view.runtime = Some(runtime);
            view
        });
        handle
            .update(cx, |view, window, cx| {
                assert!(view.session_list_visible());
                view.toggle_web_sessions(cx);
                assert!(!view.session_list_visible());
                view.focus_workspace_path(window, cx);
                assert!(view.session_list_visible());
                assert!(window.focused(cx).is_some());
                view.show_view(View::BotWeb, window, cx);
                assert!(!view.session_list_visible());
                assert!(window.focused(cx).is_none());
                view.toggle_web_sessions(cx);
                assert!(view.session_list_visible());

                view.show_view(View::Plugins, window, cx);
                assert!(!view.session_list_visible());
                assert!(view.locate_active_session(cx));
                assert_eq!(view.view, View::Plugins);
                assert!(view.session_list_visible());
                assert_eq!(view.state.active().unwrap().session.id, initial_session.id);
                view.select_session(&session.id, window, cx);
                assert_eq!(view.view, View::Command);
                assert!(view.conversation_visible());
                let active = &view.state.active().unwrap().session;
                assert_eq!(active.id, session.id);
                assert!(!active.unread);
            })
            .unwrap();
    }
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn bot_web_shortcut_opens_settings_at_the_bot_card(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        TetherWindow::loading(window, cx, View::BotWeb, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let more = visual.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("更多网页操作"))
            .unwrap()
            .bounds()
            .center()
    });
    visual.simulate_click(more, Default::default());
    let shortcut = visual.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("在设置中管理 Bot 桥接"))
            .unwrap()
            .bounds()
            .center()
    });
    visual.simulate_click(shortcut, Default::default());
    visual.update(|window, cx| window.draw(cx).clear(cx));
    handle
        .read_with(&visual, |view, _| {
            assert!(view.view == View::Settings);
            assert_eq!(view.settings_section, super::SettingsSection::Bots);
        })
        .unwrap();
    let viewport = visual.debug_bounds("settings-sections").unwrap();
    assert!(viewport.contains(&visual.debug_bounds("settings-card-bots").unwrap().center()));
}

#[gpui_kit::test]
fn settings_anchors_align_cards_and_permissions_sync_both_ways(cx: &mut TestAppContext) {
    use std::{
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };

    use gpui_kit::{base::test_support::snapshots, ScrollDelta, ScrollEvent, TouchPhase};

    use tether_core::{PermissionMode, SqliteStore, TetherRuntime};

    use super::settings::{parse_permission_mode, serialize_permission_mode, SettingsSection};

    #[cfg(target_os = "macos")]
    let (defaults, key, previous) = {
        let defaults = super::NSUserDefaults::standardUserDefaults();
        let key = super::NSString::from_str(super::PERMISSION_MODE_KEY);
        let previous = defaults.objectForKey(&key);
        (defaults, key, previous)
    };
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime.set_permission_mode(PermissionMode::ReadOnly);
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Settings, true);
        view.subscribe_runtime(runtime.clone(), runtime.subscribe(), window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw =
        |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
    for (selector, reduced) in [("motion-mode-crisp", true), ("motion-mode-lively", false)] {
        draw(&mut visual);
        let target = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_click(target, Default::default());
        handle
            .read_with(&visual, |_, cx| {
                assert_eq!(cx.reduce_motion(), reduced);
            })
            .unwrap();
    }
    assert_eq!(runtime.permission_mode(), PermissionMode::ReadOnly);
    assert_eq!(
        handle
            .read_with(&visual, |view, _| view.permission_mode)
            .unwrap(),
        PermissionMode::ReadOnly
    );
    draw(&mut visual);
    let nav = visual.debug_bounds("settings-nav-general").unwrap();
    let scroll = visual.debug_bounds("settings-sections").unwrap();
    let sidebar = visual.debug_bounds("settings-sidebar").unwrap();
    let island = visual.debug_bounds("sidebar-island").unwrap();
    assert_eq!(island.left(), px(super::RAIL_WIDTH));
    assert_eq!(island.size.width, px(super::SIDEBAR_WIDTH - super::GAP));
    assert_eq!(sidebar.left(), island.left() + px(1.));
    assert_eq!(sidebar.right(), island.right() - px(1.));
    assert_eq!(scroll.left(), island.right() + px(super::GAP + 1.));
    assert!(scroll.size.width > px(350.));
    for (nav_selector, card_selector, expected) in [
        (
            "settings-nav-bots",
            "settings-card-bots",
            SettingsSection::Bots,
        ),
        (
            "settings-nav-plugins",
            "settings-card-plugins",
            SettingsSection::Plugins,
        ),
        (
            "settings-nav-general",
            "settings-card-general",
            SettingsSection::General,
        ),
        (
            "settings-nav-runners",
            "settings-card-runners",
            SettingsSection::Runners,
        ),
    ] {
        let target = visual.debug_bounds(nav_selector).unwrap().center();
        assert!(sidebar.contains(&target));
        visual.simulate_click(target, Default::default());
        draw(&mut visual);
        handle
            .update(&mut visual, |view, _, _| {
                assert_eq!(view.settings_section, expected)
            })
            .unwrap();
        assert_eq!(visual.debug_bounds("settings-nav-general").unwrap(), nav);
        let bounds = visual.debug_bounds(card_selector).unwrap();
        if expected == SettingsSection::Plugins {
            assert!(bounds.size.height < scroll.size.height);
            assert!(scroll.contains(&bounds.center()));
        } else if expected == SettingsSection::Bots {
            assert!(scroll.contains(&bounds.center()));
        } else {
            assert_eq!(bounds.top(), scroll.top());
        }
    }
    for (selector, mode) in [
        ("permission-mode-auto_execute", PermissionMode::AutoExecute),
        ("permission-mode-full_access", PermissionMode::FullAccess),
        ("permission-mode-cli_default", PermissionMode::CliDefault),
        ("permission-mode-read_only", PermissionMode::ReadOnly),
    ] {
        let target = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_click(target, Default::default());
        assert_eq!(runtime.permission_mode(), mode);
        assert_eq!(parse_permission_mode(serialize_permission_mode(mode)), mode);
        #[cfg(target_os = "macos")]
        assert_eq!(
            parse_permission_mode(&defaults.stringForKey(&key).unwrap().to_string()),
            mode
        );
    }
    assert_eq!(parse_permission_mode("unknown"), PermissionMode::CliDefault);
    runtime.set_permission_mode(PermissionMode::FullAccess);
    let deadline = Instant::now() + Duration::from_secs(3);
    while handle
        .read_with(&visual, |view, _| view.permission_mode)
        .unwrap()
        != PermissionMode::FullAccess
    {
        assert!(Instant::now() < deadline, "运行时权限更新未同步到设置页");
        thread::sleep(Duration::from_millis(5));
        visual.run_until_parked();
    }
    draw(&mut visual);
    visual.update(|window, _| {
        let buttons = snapshots(window);
        for (label, selected) in [("完全访问", true), ("只读", false)] {
            let button = buttons
                .iter()
                .find(|button| button.visible() && button.label() == Some(label))
                .unwrap();
            assert_eq!(button.checked(), Some(selected), "{label}");
        }
    });
    #[cfg(target_os = "macos")]
    assert_eq!(
        defaults.stringForKey(&key).unwrap().to_string(),
        "full_access"
    );
    assert!(visual.debug_bounds("settings-system-permissions").is_some());
    assert!(visual
        .debug_bounds("x-apple.systempreferences:com.apple.preference.security?Privacy_AppBundles")
        .is_some());
    let refresh = visual
        .debug_bounds("refresh-system-permissions")
        .unwrap()
        .center();
    visual.simulate_click(refresh, Default::default());
    visual.run_until_parked();
    handle
        .update(&mut visual, |view, _, _| {
            assert!(!view.checking_permissions);
            assert_eq!(
                view.system_permissions
                    .as_ref()
                    .unwrap()
                    .notifications
                    .label(),
                "仅打包应用可用"
            );
        })
        .unwrap();
    visual.simulate_event(ScrollEvent {
        position: scroll.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(10_000.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    visual.update(|window, cx| window.simulate_next_frame(cx));
    draw(&mut visual);
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.settings_section, SettingsSection::General)
        })
        .unwrap();

    // 底部菜单与设置页共用全局权限；选完后继续在原草稿中输入。
    let dir = tempfile::tempdir().unwrap();
    runtime
        .add_workspace(dir.path(), tether_core::AccessMode::ReadOnly)
        .unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            view.state = crate::state::ConsoleState::load(&runtime).unwrap();
            view.begin_session(window, cx);
        })
        .unwrap();
    draw(&mut visual);
    visual.simulate_input("草稿");
    let trigger = visual.debug_bounds("全局权限").unwrap();
    visual.simulate_click(trigger.center(), Default::default());
    draw(&mut visual);
    let read_only = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("只读"))
            .unwrap()
            .bounds()
    });
    visual.simulate_click(read_only.center(), Default::default());
    visual.run_until_parked();
    draw(&mut visual);
    visual.simulate_input("续写");
    assert_eq!(runtime.permission_mode(), PermissionMode::ReadOnly);
    handle
        .read_with(&visual, |view, cx| {
            assert_eq!(view.permission_mode, PermissionMode::ReadOnly);
            assert_eq!(
                view.drafts[view.composer_id().unwrap()].read(cx).value(),
                "草稿续写"
            );
        })
        .unwrap();

    #[cfg(target_os = "macos")]
    // SAFETY: 将测试前的属性列表值写回原键。
    unsafe {
        defaults.setObject_forKey(previous.as_deref(), &key);
    }
}

#[gpui_kit::test]
fn plugin_management_hides_out_of_scope_preview_and_toggles_details(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::texts;
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1000.), px(800.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugins, false);
        view.load_test_right_panel(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for (step, expanded) in [false, true, false].into_iter().enumerate() {
        if step > 0 {
            let toggle = visual.debug_bounds("plugin-details:panel").unwrap();
            visual.simulate_click(toggle.center(), Default::default());
        }
        visual.update(|window, cx| {
            gpui_kit::base::test_support::begin_frame(window);
            window.draw(cx).clear(cx);
            let visible = texts(window);
            let has = |label: &str| {
                visible
                    .iter()
                    .any(|entry| entry.visible() && entry.text() == label)
            };
            assert!(has("测试面板"));
            assert_eq!(has("槽位 · 右侧面板"), expanded);
            assert_eq!(has("最近日志"), expanded);
            assert!(!has("执行器 0 · Bot 0 · MCP 无"));
        });
        assert!(visual.debug_bounds("preview-plugin-panel").is_none());
    }
}

#[gpui_kit::test]
fn settings_sections_render_runner_rows_with_a_matching_accessibility_tree(
    cx: &mut TestAppContext,
) {
    use gpui_kit::base::test_support::texts;
    use tether_core::RunnerInfo;

    cx.update(gpui_kit::init);
    let names = ["可用测试执行器", "离线测试执行器"];
    let handle = cx.open_window(size(px(1100.), px(900.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Settings, false);
        view.state.runners = names
            .into_iter()
            .enumerate()
            .map(|(index, name)| RunnerInfo {
                id: format!("test-runner-{index}"),
                display_name: name.into(),
                available: index == 0,
                binary_path: (index == 0).then(|| "/bin/test-runner".into()),
                detected_models: vec!["test-model".into()],
                ..Default::default()
            })
            .collect();
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    for (nav, card) in [
        ("settings-nav-general", "settings-card-general"),
        ("settings-nav-bots", "settings-card-bots"),
        ("settings-nav-plugins", "settings-card-plugins"),
        ("settings-nav-runners", "settings-card-runners"),
    ] {
        let nav = visual.debug_bounds(nav).unwrap();
        visual.simulate_click(nav.center(), Default::default());
        visual.update(|window, cx| window.draw(cx).clear(cx));
        assert!(visual.debug_bounds(card).is_some());
    }
    visual.update(|window, _| {
        let visible = texts(window);
        for text in
            names
                .into_iter()
                .chain(["可用", "不可用", "/bin/test-runner · 1 个模型", "1 个模型"])
        {
            assert!(
                visible
                    .iter()
                    .any(|entry| entry.visible() && entry.text() == text),
                "{text}"
            );
        }
        if let Some(tree) = window.debug_a11y_tree_json() {
            let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
            let nodes = tree["nodes"].as_object().unwrap();
            for name in names {
                assert_eq!(
                    nodes
                        .values()
                        .filter(|node| node["aria"]["label"] == name)
                        .count(),
                    1,
                    "{name}"
                );
            }
        }
    });
}

#[gpui_kit::test]
fn title_settings_follow_runtime_updates_and_save_picker_choices(cx: &mut TestAppContext) {
    use crate::state::ConsoleState;
    use gpui_kit::base::test_support::texts;
    use std::sync::Arc;
    use tether_core::{RunnerInfo, SqliteStore, TetherRuntime, TitleGenerationConfig};

    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let enabled = TitleGenerationConfig {
        enabled: true,
        ..Default::default()
    };
    runtime
        .set_title_generation_config(enabled.clone())
        .unwrap();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1024.), px(800.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Settings, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        assert_eq!(view.state.title_generation, enabled);
        let mut info = RunnerInfo {
            id: "test".into(),
            display_name: "测试执行器".into(),
            available: true,
            detected_models: vec!["light".into()],
            thinking_levels: vec!["low".into(), "high".into()],
            ..Default::default()
        };
        super::new_session::tests::add_test_speed_tiers(&mut info);
        view.state.runners = vec![info];
        view.runtime = Some(runtime.clone());
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let click = |visual: &mut VisualTestContext, selector| {
        let target = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("找不到 {selector}"));
        visual.simulate_click(target.center(), Default::default());
    };
    visual.update(|window, _| {
        for label in ["自动生成会话标题", "标题生成模型", "跟随当前会话模型"]
        {
            assert!(
                texts(window)
                    .iter()
                    .any(|text| text.visible() && text.text() == label),
                "{label}"
            );
        }
    });
    click(&mut visual, "title-auto");
    assert_eq!(
        runtime.title_generation_config(),
        TitleGenerationConfig::default()
    );
    click(&mut visual, "title-auto");
    click(&mut visual, "model-picker");
    click(&mut visual, "model-picker-model:light");
    click(&mut visual, "model-picker");
    click(&mut visual, "model-picker-speed:priority");
    click(&mut visual, "model-picker-thinking:high");
    let chosen = runtime.title_generation_config();
    assert!(chosen.enabled);
    assert_eq!(chosen.runner_id.as_deref(), Some("test"));
    assert_eq!(chosen.model.as_deref(), Some("light"));
    assert_eq!(chosen.thinking_level.as_deref(), Some("high"));
    assert_eq!(chosen.service_tier.as_deref(), Some("priority"));
    click(&mut visual, "title-model-reset");
    assert_eq!(runtime.title_generation_config(), enabled);
    assert!(visual.debug_bounds("title-model-reset").is_none());

    let events = runtime.subscribe();
    runtime.set_title_generation_config(chosen.clone()).unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(events.try_iter(), window, cx);
            assert_eq!(view.state.title_generation, chosen);
        })
        .unwrap();
    visual.run_until_parked();
    assert!(visual.debug_bounds("title-model-reset").is_some());
}

#[gpui_kit::test]
fn command_shortcuts_preserve_the_draft_and_sidebar_preferences(cx: &mut TestAppContext) {
    use std::sync::Arc;
    use tether_core::{AccessMode, SqliteStore, TetherRuntime};
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime
        .add_workspace(std::env::temp_dir(), AccessMode::ReadOnly)
        .unwrap();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1040.), px(720.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Settings, false);
        view.state = crate::state::ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let press = |visual: &mut VisualTestContext, key: &str, expected: View| {
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_keystrokes(key);
        handle
            .read_with(visual, |view, _| assert!(view.view == expected, "{key}"))
            .unwrap();
    };
    press(&mut visual, "cmd-n", View::Command);
    visual.simulate_input("待发送");
    press(&mut visual, "cmd-\\", View::Command);
    handle
        .read_with(&visual, |v, _| assert!(!v.session_list_visible()))
        .unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            view.load_test_right_panel(window, cx);
            view.set_plugin_panel_open(true, cx);
        })
        .unwrap();
    press(&mut visual, "cmd-,", View::Settings);
    handle
        .read_with(&visual, |v, _| assert!(!v.panel_open()))
        .unwrap();
    press(&mut visual, "cmd-2", View::BotWeb);
    handle
        .read_with(&visual, |v, _| assert!(v.session_list_visible()))
        .unwrap();
    press(&mut visual, "cmd-3", View::Plugins);
    press(&mut visual, "cmd-4", View::Settings);
    press(&mut visual, "cmd-1", View::Command);
    handle
        .read_with(&visual, |v, cx| {
            assert!(v.panel_open());
            assert!(!v.session_list_visible());
            assert_eq!(
                v.drafts[v.composer_id().unwrap()].read(cx).value().as_ref(),
                "待发送"
            );
        })
        .unwrap();
    press(&mut visual, "cmd-\\", View::Command);
    handle
        .read_with(&visual, |v, _| assert!(v.session_list_visible()))
        .unwrap();
}

#[gpui_kit::test]
fn settings_attachment_cleanup_waits_for_confirmation(cx: &mut TestAppContext) {
    use tether_core::{SqliteStore, TetherRuntime};
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("5d1f0a75-e05a-4b41-8a3e-1c1ebf923817.png");
    std::fs::write(&file, b"image").unwrap();
    let runtime =
        TetherRuntime::new(SqliteStore::open_in_memory_with_attachments(root.path()).unwrap())
            .unwrap();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(920.), px(1200.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Settings, false);
        view.runtime = Some(std::sync::Arc::new(runtime));
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    assert!(visual.debug_bounds("cleanup-attachments").is_none());
    for selector in ["scan-attachments", "cleanup-attachments"] {
        assert!(file.exists());
        let button = visual.debug_bounds(selector).unwrap();
        visual.simulate_click(button.center(), Default::default());
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert!(!file.exists());
    handle.read_with(&visual,|view,_|{
        assert!(matches!(&view.attachment_status,super::settings::AttachmentStatus::Done(message) if message.contains("1 个文件") && message.contains("5 B")));
    }).unwrap();
}

#[gpui_kit::test]
fn deletion_confirmation_blocks_reentry_and_releases_after_cancel_or_error(
    cx: &mut TestAppContext,
) {
    use super::workspace::Removal;
    use tether_core::{SqliteStore, TetherRuntime};
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(600.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.runtime = Some(std::sync::Arc::new(
            TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap(),
        ));
        view
    });
    for (target, button) in [
        (Removal::Session("missing".into()), "删除"),
        (Removal::Workspace("missing".into()), "移除"),
    ] {
        for answer in ["取消", button] {
            handle
                .update(cx, |view, window, cx| {
                    view.confirm_removal(target.clone(), "确认？", window, cx);
                    view.confirm_removal(target.clone(), "重复确认？", window, cx);
                    assert!(view.pending_removals.contains(&target));
                })
                .unwrap();
            cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
            assert!(!cx.has_pending_prompt());
            handle
                .read_with(cx, |view, _| assert!(view.pending_removals.is_empty()))
                .unwrap();
        }
    }
}

#[gpui_kit::test]
fn hsb_drag_previews_locally_until_release(cx: &mut TestAppContext) {
    use super::palette::{Palette, DEFAULT_ACCENT};
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(980.), px(900.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Settings, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let pad = visual.debug_bounds("accent-sb").unwrap();
    let target = point(pad.left() + px(1.), pad.bottom() - px(1.));
    visual.simulate_mouse_down(pad.center(), MouseButton::Left, Default::default());
    visual.simulate_mouse_move(target, MouseButton::Left, Default::default());
    assert_eq!(
        visual.update(|_, cx| Palette::current(cx).raw_accent),
        DEFAULT_ACCENT
    );
    visual.simulate_mouse_up(target, MouseButton::Left, Default::default());
    let committed = visual.update(|_, cx| Palette::current(cx).raw_accent);
    assert!(committed < 0x040404, "{committed:06X}");
    let hue = visual.debug_bounds("accent-hue").unwrap();
    visual.simulate_click(hue.center(), Default::default());
    visual.simulate_click(
        point(pad.right() - px(1.), pad.top() + px(1.)),
        Default::default(),
    );
    let cyan = visual.update(|_, cx| rgb(Palette::current(cx).raw_accent));
    assert!(cyan.r < 0.02 && cyan.g > 0.98 && cyan.b > 0.98, "{cyan:?}");
    let reset = visual.debug_bounds("accent-reset").unwrap();
    visual.simulate_click(reset.center(), Default::default());
    assert_eq!(
        visual.update(|_, cx| Palette::current(cx).raw_accent),
        0x111111
    );
}

#[gpui_kit::test]
fn update_rpc_keeps_the_custom_source_private_and_refuses_parallel_checks(cx: &mut TestAppContext) {
    use crate::{plugin_worker::AppCall, updater::Updater};
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("updater.json");
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Settings, false)
    });
    handle
        .update(cx, |view, window, cx| {
            view.updater = Updater::load(path.clone());
            view.updater
                .configure(
                    true,
                    Some("https://private.invalid/update.json?token=secret"),
                )
                .unwrap();
            let _pending = view.updater.begin(false).unwrap();
            let mut call = |method: &str, params| {
                let (reply, mut result) = tokio::sync::oneshot::channel();
                view.handle_plugin_call(
                    AppCall {
                        scope: None,
                        plugin: "test".into(),
                        method: method.into(),
                        params,
                        reply,
                    },
                    window,
                    cx,
                );
                result.try_recv().unwrap()
            };
            assert!(call("app.check_for_updates", json!({})).is_err());
            assert!(call(
                "app.set_auto_check_updates",
                json!({"enabled":true,"custom_url":"x"})
            )
            .is_err());
            let snapshot = call("app.set_auto_check_updates", json!({"enabled":false})).unwrap();
            assert_eq!(snapshot, call("app.get_update_state", json!({})).unwrap());
            assert_eq!(snapshot["source_kind"], "custom");
            assert!(!snapshot.to_string().contains("secret"));
            let saved = Updater::load(path);
            assert!(!saved.auto_check());
            assert_eq!(
                saved.custom_url(),
                Some("https://private.invalid/update.json?token=secret")
            );
        })
        .unwrap();
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn update_close_waits_for_drafts_and_stays_open_on_timeout(cx: &mut TestAppContext) {
    use crate::{
        plugin_webview::{PluginPage, PluginWebViewHost},
        updater::Phase,
    };
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Settings, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    handle
        .update(&mut visual, |view, window, cx| {
            PluginWebViewHost::activate(
                &view.plugin_webview,
                Some(PluginPage {
                    id: "draft".into(),
                    restart_count: 0,
                    directory: std::env::temp_dir(),
                    entry: "index.html".into(),
                }),
            );
            view.plugin_webview
                .borrow_mut()
                .set_deactivation_guard(true);
            view.updater.phase = Phase::Installing;
            assert!(!view.can_close_window(window, cx));
            assert_eq!(view.updater.phase, Phase::Installing);
        })
        .unwrap();
    visual
        .executor()
        .advance_clock(std::time::Duration::from_secs(4));
    visual.run_until_parked();
    handle
        .read_with(&visual, |view, _| {
            assert_eq!(view.updater.phase, Phase::Ready);
            assert_eq!(view.updater.snapshot()["error_code"], "draft");
            assert!(view.plugin_webview.borrow().needs_flush(None));
        })
        .unwrap();
}

#[gpui_kit::test]
fn desktop_batch_keeps_delta_order_and_flushes_on_control_or_terminal(cx: &mut TestAppContext) {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
        time::Duration,
    };
    use tether_core::{RuntimeEvent, SessionEvent, SessionEventKind::*};
    let (send, receive) = super::unbounded();
    let executor = cx.executor();
    let mut task = Context::from_waker(Waker::noop());
    let event = |kind| {
        RuntimeEvent::SessionEventAppended(SessionEvent {
            id: "event".into(),
            request_id: None,
            session_id: "session".into(),
            timestamp_ms: 0,
            kind,
        })
    };
    let first = || event(ThoughtDelta { text: "想".into() });
    let next = || event(AssistantDelta { text: "答".into() });
    let mut batch = pin!(super::desktop_batch(first(), &receive, &executor));
    assert!(batch.as_mut().poll(&mut task).is_pending());
    executor.advance_clock(Duration::from_millis(15));
    send.try_send(next()).unwrap();
    assert!(batch.as_mut().poll(&mut task).is_pending());
    executor.advance_clock(Duration::from_millis(5));
    cx.run_until_parked();
    let Poll::Ready(events) = batch.as_mut().poll(&mut task) else {
        panic!("到期应刷新")
    };
    assert!(matches!(
        events.as_slice(),
        [
            RuntimeEvent::SessionEventAppended(SessionEvent {
                kind: ThoughtDelta { .. },
                ..
            }),
            RuntimeEvent::SessionEventAppended(SessionEvent {
                kind: AssistantDelta { .. },
                ..
            }),
        ]
    ));
    for control in [
        RuntimeEvent::ApprovalUpdated {
            session_id: "session".into(),
            approval: None,
        },
        RuntimeEvent::QuestionUpdated {
            session_id: "session".into(),
            question: None,
        },
        event(Completed {
            summary: String::new(),
            changed_files: vec![],
        }),
        event(Failed {
            message: "失败".into(),
        }),
    ] {
        let mut batch = pin!(super::desktop_batch(first(), &receive, &executor));
        send.try_send(next()).unwrap();
        assert!(batch.as_mut().poll(&mut task).is_pending());
        send.try_send(control).unwrap();
        send.try_send(next()).unwrap();
        let Poll::Ready(events) = batch.as_mut().poll(&mut task) else {
            panic!("控制事件应立即刷新")
        };
        assert_eq!(events.len(), 3);
        assert!(receive.try_recv().is_ok());
    }
}
