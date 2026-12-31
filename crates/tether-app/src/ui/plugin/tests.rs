use serde_json::{json, Value};
use tether_plugins::{SelectOption, SessionNotificationEvent, TabItem};

use super::{
    active_tab_index, initial_panel_open, selected_option, selection_payload, SelectChoice,
};
use crate::test_support::painted_bounds;
use crate::ui::chat::timeline::{hover_minimap, painted_thumb};

#[test]
fn minimap_infers_loaded_message_metadata_after_paging() {
    use tether_plugins::ui::{ChatMessageRole, ChatMinimapItem, UiNode};
    let mut item: ChatMinimapItem = serde_json::from_value(json!({
        "id":"past","preview":"历史","substantial":true,"loaded":false
    }))
    .unwrap();
    let message: UiNode = serde_json::from_value(json!({
        "kind":"chat_message","key":"past","role":"user","blocks":[
            {"kind":"text","text":" 你好 "},
            {"kind":"turn_stream","session_id":"s","request_id":"r"},
            {"kind":"quote","label":"不计入正文"},
            {"kind":"markdown","text":" 世界！"}
        ]
    }))
    .unwrap();
    let mut index = super::timeline::TimelineIndex::default();
    let past = index.entry(&item);
    assert!(!past.loaded && !past.is_user && past.substantial);
    assert_eq!(past.length, None);
    index.record(&message, 0, true);
    item.loaded = None;
    let loaded = index.entry(&item);
    assert!(loaded.loaded && loaded.is_user);
    assert_eq!(loaded.length, Some(5));
    item.role = Some(ChatMessageRole::Assistant);
    item.length = Some(0);
    assert!(!index.entry(&item).is_user);
    assert_eq!(index.entry(&item).length, Some(0));
}

#[test]
fn plugin_icon_resolves_bundled_rail_icons() {
    use crate::icons::AppIcon;

    for (name, icon) in [
        ("globe", AppIcon::Globe),
        ("wifi", AppIcon::Wifi),
        ("network", AppIcon::Network),
        ("folder", AppIcon::Folder),
        ("file-code", AppIcon::FileCode),
        ("file-code-corner", AppIcon::FileCodeCorner),
        ("database", AppIcon::Database),
        ("eye", AppIcon::Eye),
        ("chevron-left", AppIcon::ChevronLeft),
        ("search", AppIcon::Search),
        ("chevron-up", AppIcon::ChevronUp),
        ("undo-2", AppIcon::Undo2),
        ("triangle-alert", AppIcon::TriangleAlert),
        ("bot", AppIcon::Bot),
        ("brain", AppIcon::Bot),
        ("file-diff", AppIcon::FileDiff),
        ("maximize-2", AppIcon::Maximize2),
        ("panel-right", AppIcon::PanelRight),
        ("columns-2", AppIcon::Columns2),
        ("rows-2", AppIcon::Rows2),
        ("wrap-text", AppIcon::WrapText),
        ("text-wrap", AppIcon::WrapText),
        ("messages-square", AppIcon::MessagesSquare),
        ("smartphone", AppIcon::Smartphone),
        ("square-kanban", AppIcon::SquareKanban),
        ("pencil", AppIcon::Pencil),
        ("archive", AppIcon::Archive),
        ("clock", AppIcon::Clock),
        ("pin", AppIcon::Pin),
        ("pin-off", AppIcon::PinOff),
        ("reply", AppIcon::Reply),
        ("grip-vertical", AppIcon::GripVertical),
    ] {
        assert!(super::plugin_icon(name) == Some(icon), "{name}");
    }
}

#[test]
fn right_panel_opens_at_startup_only_with_explicit_opt_in() {
    assert!(initial_panel_open(Some("1")));
    for value in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
        assert!(!initial_panel_open(value));
    }
}

#[test]
fn tabs_prefer_the_user_choice_then_the_declared_default() {
    let tabs = ["overview", "activity"].map(|id| TabItem {
        id: id.into(),
        label: id.into(),
        children: vec![],
    });

    assert_eq!(active_tab_index(&tabs, Some("activity"), None), Some(1));
    assert_eq!(
        active_tab_index(&tabs, Some("activity"), Some("overview")),
        Some(0)
    );
    assert_eq!(
        active_tab_index(&tabs, Some("activity"), Some("removed")),
        Some(1)
    );
    assert_eq!(active_tab_index(&tabs, Some("removed"), None), Some(0));
    assert_eq!(active_tab_index(&[], Some("activity"), None), None);
}

#[test]
fn select_tracks_successful_choices_and_accepts_new_plugin_defaults() {
    let options = ["quiet", "verbose"].map(|value| SelectOption {
        value: value.into(),
        label: value.into(),
    });
    let selected = |options: &[SelectOption], action, declared, choice| {
        selected_option(options, action, declared, choice)
            .0
            .map(|option| option.value.clone())
    };
    let choice = SelectChoice {
        action_id: "set-mode".into(),
        declared: Some("quiet".into()),
        value: "verbose".into(),
    };

    assert_eq!(
        selected(&options, "set-mode", Some("quiet"), None).as_deref(),
        Some("quiet")
    );
    assert_eq!(selection_payload(Some("quiet"), "quiet"), None);
    assert_eq!(
        selection_payload(Some("quiet"), "verbose"),
        Some(json!({ "value": "verbose" }))
    );
    assert_eq!(
        selected(&options, "set-mode", Some("quiet"), Some(&choice)).as_deref(),
        Some("verbose")
    );
    assert_eq!(selected(&options, "set-mode", None, Some(&choice)), None);
    assert!(!selected_option(&options, "set-mode", Some("verbose"), Some(&choice)).1);
    assert_eq!(
        selected(&options[..1], "set-mode", Some("quiet"), Some(&choice)).as_deref(),
        Some("quiet")
    );
    assert_eq!(
        selected(&options, "new-action", Some("quiet"), Some(&choice)).as_deref(),
        Some("quiet")
    );
    assert_eq!(selected(&options, "set-mode", Some("removed"), None), None);
}

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::test_support::{find, snapshots, texts},
    point, px, size, MouseButton, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase,
    VisualTestContext, WindowHandle,
};
use tether_core::{
    AccessMode, AgentRunner, CancellationToken, RunnerError, RunnerEvent, RunnerInfo,
    RunnerOutcome, RunnerRequest, SqliteStore, TetherRuntime,
};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSecretStore, PluginSettingsStore},
    PluginHost, PluginSlot, PluginState, RightPanelMode, RpcError,
};
use tokio::sync::oneshot;

use super::{settings::SettingsInput, PluginCatalog, PluginWorker, TetherWindow};
use crate::{plugin_worker::AppCall, state::ConsoleState, ui::View};

const TEST_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a0i0AAAAASUVORK5CYII=";

fn draw(visual: &mut VisualTestContext) {
    visual.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    draw(visual);
    let bounds = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("找不到 {selector}"));
    visual.simulate_click(bounds.center(), Default::default());
}

fn plugin_call(
    window: WindowHandle<TetherWindow>,
    visual: &mut VisualTestContext,
    plugin: &str,
    method: &str,
    params: serde_json::Value,
) -> oneshot::Receiver<Result<serde_json::Value, RpcError>> {
    let (reply, receive) = oneshot::channel();
    window
        .update(visual, |view, window, cx| {
            view.handle_plugin_call(
                AppCall {
                    scope: None,
                    plugin: plugin.into(),
                    method: method.into(),
                    params,
                    reply,
                },
                window,
                cx,
            )
        })
        .unwrap();
    receive
}

fn review_fixture(root: &Path) {
    let path = root.join("review-fixture");
    fs::create_dir(&path).unwrap();
    fs::write(
        path.join("plugin.toml"),
        r#"
protocol_version=3
id="review-fixture"
name="变更测试"
version="1"
entry="python3 -B main.py"
slots=["popover","right_panel","command_tab","modal"]
panel_header=false
right_panel_width=480
[[entries.header_actions]]
id="toggle_diff"
scope="context"
requires=["workspace"]
surfaces=["card","panel","tab"]
icon="file-diff"
label="变更"
mode="popover"
"#,
    )
    .unwrap();
    fs::write(path.join("main.py"),r#"
import json,sys
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.shutdown": break
    if f.get("event")=="host.init":
        for slot in ["popover","right_panel","command_tab"]:
            print(json.dumps({"event":"ui.render","params":{"slot":slot,"root":{"kind":"text","value":"变更测试"}}}),flush=True)
"#).unwrap();
}

fn start_panel_fixture(
    cx: &mut TestAppContext,
    root: &Path,
    initial_view: View,
    width: gpui_kit::Pixels,
) -> WindowHandle<TetherWindow> {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime.add_workspace(root, AccessMode::ReadOnly).unwrap();
    let root = root.to_owned();
    cx.executor().allow_parking();
    let startup = PluginWorker::start(runtime.clone(), None, move |runtime, bridge| {
        Ok(PluginHost::discover_in_with_settings_and_bridge(
            runtime,
            [&root],
            PluginSettingsStore::new(
                root.join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
            bridge,
        ))
    });
    cx.update(gpui_kit::init);
    cx.open_window(size(width, px(600.)), |window, cx| {
        let command = initial_view == View::Command;
        let mut view = TetherWindow::loading(window, cx, initial_view, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        if command {
            view.begin_session(window, cx);
        }
        view.attach_plugins(startup, window, cx);
        view
    })
}

fn wait_for_plugin_element(visual: &mut VisualTestContext, selector: &'static str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        visual.run_until_parked();
        draw(visual);
        if visual.debug_bounds(selector).is_some() {
            return;
        }
        assert!(Instant::now() < deadline, "等待插件控件 {selector} 超时");
        thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_plugin_text(visual: &mut VisualTestContext, label: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        visual.run_until_parked();
        draw(visual);
        if visual.update(|window, _| {
            texts(window)
                .iter()
                .any(|text| text.visible() && text.text() == label)
        }) {
            return;
        }
        assert!(Instant::now() < deadline, "插件未显示「{label}」");
        thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn tab_strip_routes_actions_and_keeps_add_next_to_the_scroll_view(cx: &mut TestAppContext) {
    use gpui_kit::{MouseDownEvent, MouseUpEvent};

    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("docs");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "docs"
name = "文档"
version = "1"
entry = "python3 main.py"
slots = ["main_view", "main_header"]
[entries.rail]
icon = "blocks"
label = "文档"
target = "main_view"
sidebar_mode = "none"
"#,
    )
    .unwrap();
    fs::write(plugin.join("main.py"), r#"
import json, sys
def render(slot, root):
    print(json.dumps({"event":"ui.render","params":{"slot":slot,"root":root}}), flush=True)
items = [{"id":"a","label":"文档 A","closable":True,"payload":{"id":"stale","folder":1}},
         {"id":"b","label":"文档 B","closable":True,"payload":[2]}]
strip = dict(kind="tab_strip",key="docs",items=items,active_id="a",select_action_id="select",
             rename_action_id="rename",close_action_id="close",add_action_id="add",add_payload=[3],
             tab_max_width=135,reorder_action_id="reorder")
actions = []
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "ui.action":
        p = frame["params"]
        action, payload = p["action_id"], p["payload"]
        assert p["slot"] == "main_header" and p["source"] == "slot"
        assert payload == {"select":{"id":"b"},"rename":{"id":"b"},"close":{"id":"a","folder":1},"add":[3],
                           "reorder":{"id":"a","target_id":"b","ids":["b","a"]}}[action]
        if action=="reorder":
            items.reverse()
        actions.append(action)
        if action == "select":
            strip["active_id"] = payload["id"]
        if action == "add":
            items.extend(dict(id=str(i),label="这是一个很长的文档标题"*3,closable=True) for i in range(20))
            strip["active_id"] = "19"
    elif frame.get("event") != "host.init":
        continue
    tools = "工具与文档操作" if len(items) > 2 else "工具"
    render("main_header",dict(kind="box",direction="row",children=[strip,dict(kind="text",value=tools)]))
    render("main_view",dict(kind="text",value=",".join(actions) or "就绪"))
"#).unwrap();
    let window = start_panel_fixture(cx, dir.path(), View::Plugin("docs".into()), px(980.));
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    wait_for_plugin_text(&mut visual, "就绪");
    let b = visual.debug_bounds("plugin-tab:b").unwrap();
    let add = visual.debug_bounds("plugin-tab-strip:add").unwrap();
    let header = visual.debug_bounds("plugin-main-header").unwrap();
    assert_eq!(b.size.height, px(28.));
    assert!((b.center().y - header.center().y).abs() <= px(1.));
    assert!((0.0..=8.0).contains(&f32::from(add.left() - b.right())));
    assert!(add.right() + px(100.) < header.right());
    let click_b = |visual: &mut VisualTestContext, click_count| {
        let position = visual.debug_bounds("plugin-tab:b").unwrap().center();
        visual.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        visual.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
    };
    // 首击立即切换，刻意等到已重绘为激活项才发送同一连击的第二击。
    click_b(&mut visual, 1);
    wait_for_plugin_text(&mut visual, "select");
    click_b(&mut visual, 2);
    // 新一轮双击才应重命名。第三击及上轮第二击都不应进入动作序列。
    click_b(&mut visual, 1);
    click_b(&mut visual, 2);
    wait_for_plugin_text(&mut visual, "select,rename");
    click_b(&mut visual, 3);
    let a = visual.debug_bounds("plugin-tab:a").unwrap();
    visual.simulate_mouse_move(a.center(), None, Default::default());
    draw(&mut visual);
    let close = visual.debug_bounds("plugin-tab-close:a").unwrap();
    visual.simulate_mouse_move(close.center(), None, Default::default());
    click(&mut visual, "plugin-tab-close:a");
    wait_for_plugin_text(&mut visual, "select,rename,close");
    let start = visual.debug_bounds("plugin-tab:a").unwrap().center();
    let end = visual.debug_bounds("plugin-tab:b").unwrap().center();
    visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(
        start + point(px(10.), px(0.)),
        MouseButton::Left,
        Default::default(),
    );
    visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
    visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
    wait_for_plugin_text(&mut visual, "select,rename,close,reorder");
    assert!(
        visual.debug_bounds("plugin-tab:a").unwrap().left()
            > visual.debug_bounds("plugin-tab:b").unwrap().left()
    );
    click(&mut visual, "plugin-tab-strip:add");
    wait_for_plugin_text(&mut visual, "select,rename,close,reorder,add");
    // 切换激活项时，右侧控件同时变宽；标签应按新视口重新定位。
    visual.update(|window, cx| window.simulate_next_frame(cx));
    draw(&mut visual);
    let viewport = visual.debug_bounds("plugin-tab-strip:viewport").unwrap();
    let pinned = visual.debug_bounds("plugin-tab-strip:add").unwrap();
    let last = visual.debug_bounds("plugin-tab:19").unwrap();
    assert_eq!(last.size.width, px(84.));
    assert!(last.right() <= viewport.right() + px(1.));
    assert!(viewport.right() <= pinned.left() && pinned.right() <= header.right());
    assert!(pinned.left() > add.left() + px(100.));
    visual.simulate_event(ScrollEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(220.), px(0.))),
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    });
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-tab:19").unwrap().left() > last.left());
    assert_eq!(visual.debug_bounds("plugin-tab-strip:add").unwrap(), pinned);
}

#[gpui_kit::test]
fn plugin_segments_with_the_same_key_settle_independently_across_slots(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("segment-scope");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "segment-scope"
name = "分段隔离"
version = "1"
entry = "python3 main.py"
slots = ["main_view", "right_panel"]
[entries.rail]
icon = "blocks"
label = "分段隔离"
target = "main_view"
sidebar_mode = "none"
"#,
    )
    .unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json, sys
for line in sys.stdin:
    event = json.loads(line).get("event")
    if event == "host.init":
        for slot, width, selected, labels in (
            ("main_view", 300, "one", ["主区左", "主区右"]),
            ("right_panel", 200, "two", ["面板左", "面板右"]),
        ):
            root = {"kind":"box", "width":width, "children":[
                {"kind":"segmented","key":"mode","action_id":"choose","selected":selected,
                 "full_width":True, "options":[{"value":"one","label":labels[0]},
                                               {"value":"two","label":labels[1]}]},
                {"kind":"text","value":"主区就绪" if slot == "main_view" else "面板就绪"}
            ]}
            print(json.dumps({"event":"ui.render","params":{"slot":slot,"root":root}}), flush=True)
    elif event == "host.shutdown":
        break
"#,
    )
    .unwrap();
    let handle = start_panel_fixture(
        cx,
        dir.path(),
        View::Plugin("segment-scope".into()),
        px(1280.),
    );
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "主区就绪");
    handle
        .update(&mut visual, |view, _, cx| {
            view.set_plugin_panel_open(true, cx)
        })
        .unwrap();
    draw(&mut visual);
    visual.executor().advance_clock(Duration::from_millis(650));
    draw(&mut visual);
    wait_for_plugin_text(&mut visual, "面板就绪");
    let indicators = |visual: &mut VisualTestContext, selected: &[&str], unselected: &[&str]| {
        visual.update(|window, cx| {
            let edge = super::Palette::current(cx).segment_border();
            let scale = window.scale_factor();
            let tabs = snapshots(window);
            let quads = window.painted_quads();
            let mut indicators: Vec<_> = quads
                .iter()
                .filter(|quad| quad.border_color == edge)
                .map(|quad| quad.bounds)
                .collect();
            // GPUI 为描边的每一边提交一个 quad，四边共享同一个外框。
            indicators.dedup();
            assert_eq!(indicators.len(), selected.len(), "{indicators:?}");
            for (label, expected) in selected
                .iter()
                .map(|label| (label, true))
                .chain(unselected.iter().map(|label| (label, false)))
            {
                let center = tabs
                    .iter()
                    .find(|tab| tab.label() == Some(*label))
                    .unwrap()
                    .bounds()
                    .center()
                    .scale(scale);
                assert_eq!(
                    indicators.iter().any(|bounds| bounds.contains(&center)),
                    expected,
                    "{label}"
                );
            }
        });
    };
    for _ in 0..5 {
        visual.executor().advance_clock(Duration::from_millis(160));
        visual.update(|window, cx| window.simulate_next_frame(cx));
        draw(&mut visual);
    }
    for _ in 0..2 {
        indicators(&mut visual, &["主区左", "面板右"], &["主区右", "面板左"]);
        assert_eq!(
            visual.update(|window, cx| window.simulate_next_frame(cx)),
            0
        );
        draw(&mut visual);
    }
    // 删除已选项后，只清掉它所在槽位的滑块。
    handle
        .update(&mut visual, |view, _, cx| {
            let card = view.plugins.cards.get_mut("segment-scope").unwrap();
            let snapshot = Arc::make_mut(&mut card.snapshot);
            let root = snapshot.views.get_mut(&PluginSlot::MainView).unwrap();
            let mut wire = serde_json::to_value(&*root).unwrap();
            wire["children"][0]["options"]
                .as_array_mut()
                .unwrap()
                .remove(0);
            *root = serde_json::from_value(wire).unwrap();
            cx.notify();
        })
        .unwrap();
    draw(&mut visual);
    indicators(&mut visual, &["面板右"], &["主区右", "面板左"]);
}

#[gpui_kit::test]
fn exiting_modal_and_dialog_block_draft_submit_and_preserve_reopened_focus(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{component::input::InputEvent, Focusable, KeyBinding};
    use std::{cell::Cell, rc::Rc};

    gpui_kit::actions!(plugin_exit_test, [GlobalShortcut]);

    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("exit-test");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "exit-test"
name = "退场测试"
version = "1"
entry = "python3 main.py"
slots = ["modal", "right_panel"]
"#,
    )
    .unwrap();
    fs::write(plugin.join("main.py"), r#"
import json, sys
for line in sys.stdin:
    if json.loads(line).get("event") == "host.init":
        print(json.dumps({"event":"ui.render","params":{"slot":"modal","root":{"kind":"text","value":"弹窗测试"}}}), flush=True)
        root = {"kind":"textarea","key":"mentions","label":"补全测试","value":"",
                "action_id":"edit","completions":[{"trigger":"@","items":[{"value":"alice","label":"Alice"}]}]}
        print(json.dumps({"event":"ui.render","params":{"slot":"right_panel","root":root}}), flush=True)
"#).unwrap();
    let shortcuts = Rc::new(Cell::new(0));
    cx.update({
        let shortcuts = shortcuts.clone();
        move |cx| {
            cx.bind_keys([KeyBinding::new("cmd-q", GlobalShortcut, None)]);
            cx.on_action(move |_: &GlobalShortcut, _| shortcuts.set(shortcuts.get() + 1));
        }
    });
    let handle = start_panel_fixture(cx, dir.path(), View::Command, px(1280.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !handle
        .read_with(&visual, |view, _| {
            view.plugins.cards.contains_key("exit-test")
        })
        .unwrap()
    {
        assert!(Instant::now() < deadline);
        visual.run_until_parked();
        thread::sleep(Duration::from_millis(5));
    }
    handle
        .update(&mut visual, |view, _, cx| {
            view.set_plugin_panel_open(true, cx)
        })
        .unwrap();
    draw(&mut visual);
    visual.executor().advance_clock(Duration::from_millis(650));
    wait_for_plugin_text(&mut visual, "补全测试");
    visual.run_until_parked();
    handle
        .read_with(&visual, |view, _| {
            let widgets = &view.plugins.cards["exit-test"].widgets
                [&super::Surface::Slot(PluginSlot::RightPanel)];
            assert!(widgets.textareas["key/mentions"].completions.is_some());
        })
        .unwrap();
    let presses = Rc::new(Cell::new(0));
    let focus = handle
        .update(&mut visual, |view, window, cx| {
            let id = view.composer_id().unwrap().to_owned();
            let input = view.draft(&id, window, cx);
            input.update(cx, |input, cx| {
                input.set_value("保留的草稿", window, cx);
                input.focus(window, cx);
            });
            let presses = presses.clone();
            cx.subscribe(&input, move |_, _, event, _| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    presses.set(presses.get() + 1);
                }
            })
            .detach();
            input.read(cx).focus_handle(cx)
        })
        .unwrap();
    draw(&mut visual);
    visual.simulate_keystrokes("cmd-q");
    assert_eq!(shortcuts.get(), 1, "打开浮层前，全局绑定能够触发");
    for (method, params, overlay) in [
        ("ui.show_dialog", json!({"title":"表单"}), "plugin-dialog"),
        ("ui.set_modal", json!({"open":true}), "plugin-modal"),
    ] {
        let open = |visual: &mut VisualTestContext| {
            drop(plugin_call(
                handle,
                visual,
                "exit-test",
                method,
                params.clone(),
            ));
            draw(visual);
        };
        let advance = |visual: &mut VisualTestContext, millis| {
            visual
                .executor()
                .advance_clock(Duration::from_millis(millis));
            draw(visual);
        };
        open(&mut visual);
        advance(&mut visual, 210);
        visual.simulate_keystrokes("escape cmd-q enter");
        draw(&mut visual);
        assert_eq!(presses.get(), 0, "{overlay} 的退场期不得向草稿发送 Enter");
        assert_eq!(shortcuts.get(), 1, "{overlay} 的退场期不得触发全局快捷键");
        assert!(visual.debug_bounds(overlay).is_some());
        assert!(handle
            .read_with(&visual, |view, _| view.open_overlays.contains(overlay))
            .unwrap());
        advance(&mut visual, 40);
        open(&mut visual);
        advance(&mut visual, 210);
        handle
            .update(&mut visual, |view, window, cx| {
                let opened = if overlay == "plugin-dialog" {
                    &view.plugins.dialog.as_ref().unwrap().focus
                } else {
                    &view.plugins.modal.as_ref().unwrap().focus
                };
                assert!(opened.contains_focused(window, cx));
                assert!(view.open_overlays.contains(overlay));
            })
            .unwrap();
        visual.simulate_keystrokes("escape cmd-q enter");
        draw(&mut visual);
        assert_eq!(presses.get(), 0);
        assert_eq!(shortcuts.get(), 1);
        advance(&mut visual, 210);
        assert!(visual.debug_bounds(overlay).is_none());
        assert!(visual.update(|window, _| focus.is_focused(window)));
    }
    visual.simulate_keystrokes("cmd-q enter");
    assert_eq!(shortcuts.get(), 2, "退场结束后恢复全局绑定");
    assert_eq!(presses.get(), 1, "退场结束后恢复草稿键盘输入");
}

#[gpui_kit::test]
fn desktop_appearance_rpc_reads_and_changes_the_actual_preference(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Settings, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let call = |visual: &mut VisualTestContext, method, params| {
        plugin_call(handle, visual, "test", method, params)
            .try_recv()
            .unwrap()
    };
    for (method, params) in [
        ("app.get_appearance", json!({"x":0})),
        ("app.set_reading_width", json!({"mode":"auto"})),
        ("app.set_reading_width", json!({"other":"wide"})),
        ("app.set_reading_width", json!({"mode":"wide","extra":0})),
        ("app.set_theme", json!({"mode":"auto"})),
        ("app.set_theme", json!(["dark"])),
        ("app.set_accent", json!({})),
        ("app.set_accent", json!({"hex":false})),
        ("app.set_accent", json!({"hex":"#000"})),
        ("app.set_accent", json!({"hex":"#+12345"})),
        ("app.set_accent", json!({"hex":"#AAaaAA","other":0})),
    ] {
        assert_eq!(
            call(&mut visual, method, params).unwrap_err().code,
            "invalid_params"
        );
    }
    assert_eq!(
        call(&mut visual, "app.get_appearance", json!({})).unwrap()["reading_width"],
        "standard"
    );
    call(&mut visual, "app.set_reading_width", json!({"mode":"wide"})).unwrap();
    for mode in ["dark", "light", "system"] {
        call(&mut visual, "app.set_theme", json!({"mode":mode})).unwrap();
        visual.update(crate::ui::palette::sync);
        let state = call(&mut visual, "app.get_appearance", json!({})).unwrap();
        assert_eq!(state["theme_preference"], mode);
        if mode != "system" {
            assert_eq!(state["theme"], mode);
        }
    }
    let before = call(&mut visual, "app.get_appearance", json!({})).unwrap();
    assert_eq!(before["accent_hex"], "#111111");
    call(&mut visual, "app.set_accent", json!({"hex":"#ff00bb"})).unwrap();
    let after = call(&mut visual, "app.get_appearance", json!({})).unwrap();
    assert_eq!(after["reading_width"], "wide");
    assert_eq!(after["accent_hex"], "#FF00BB");
    assert_eq!(before["theme"], after["theme"]);
    assert_ne!(
        before["tokens"]["--tether-tint-canvas"],
        after["tokens"]["--tether-tint-canvas"]
    );
    call(&mut visual, "app.set_accent", json!({"hex":null})).unwrap();
    assert_eq!(
        call(&mut visual, "app.get_appearance", json!({})).unwrap(),
        before
    );
    for (mode, reduced) in [("crisp", true), ("lively", false)] {
        call(&mut visual, "app.set_motion_mode", json!({"mode":mode})).unwrap();
        let state = call(&mut visual, "app.get_state", json!({})).unwrap();
        assert_eq!(state["motion_mode"], mode);
        assert_eq!(state["reduce_motion"], reduced);
        assert_eq!(visual.update(|_, cx| cx.reduce_motion()), reduced);
    }
    assert_eq!(
        call(
            &mut visual,
            "app.set_motion_mode",
            json!({"mode":"unknown"})
        )
        .unwrap_err()
        .code,
        "invalid_params"
    );
}

#[gpui_kit::test]
fn plugin_button_includes_live_input_values_in_each_payload_shape(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("button-inputs");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "button-inputs"
name = "按钮输入测试"
version = "1"
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
icon = "blocks"
label = "按钮输入测试"
target = "main_view"
sidebar_mode = "none"
"#,
    )
    .unwrap();
    let keys = ["note", "title", "unknown"];
    let tree = json!({"kind":"column", "children":[
        {"kind":"textarea", "key":"note", "action_id":"edit-note", "value":"", "emit_on_change":false},
        {"kind":"input", "key":"title", "action_id":"edit-title", "value":"旧标题"},
        {"kind":"button", "label":"合并对象", "action_id":"object", "payload":{"id":42,"inputs":"old"}, "include_input_keys":keys},
        {"kind":"button", "label":"缺省载荷", "action_id":"absent", "include_input_keys":keys},
        {"kind":"button", "label":"空载荷", "action_id":"null", "payload":null, "include_input_keys":keys},
        {"kind":"button", "label":"包装数组", "action_id":"array", "payload":[1,2], "include_input_keys":keys},
        {"kind":"button", "label":"空键列表", "action_id":"empty-keys", "payload":true, "include_input_keys":[]},
        {"kind":"button", "label":"旧版按钮", "action_id":"legacy", "payload":"原始值"}
    ]});
    fs::write(plugin.join("tree.json"), tree.to_string()).unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json, sys
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "host.init":
        with open("tree.json") as tree:
            print(json.dumps({"event":"ui.render","params":{"slot":"main_view","root":json.load(tree)}}),flush=True)
    elif frame.get("event") == "ui.action":
        with open("actions.jsonl", "a") as log:
            print(json.dumps(frame["params"]),file=log)
        action = frame["params"]["action_id"]
        if action in ("object", "absent"):
            node = ({"kind":"input","key":"note","action_id":"edit-note","value":"替换值"}
                    if action == "object" else {"kind":"text","key":"note","value":"已移除输入框"})
            print(json.dumps({"event":"ui.render_patch","params":{"slot":"main_view","key":"note","node":node}}),flush=True)
    elif frame.get("event") == "host.shutdown":
        break
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let root = dir.path().to_owned();
    cx.executor().allow_parking();
    let startup = PluginWorker::start(runtime.clone(), None, move |runtime, bridge| {
        Ok(PluginHost::discover_in_with_settings_and_bridge(
            runtime,
            [&root],
            PluginSettingsStore::new(
                root.join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
            bridge,
        ))
    });
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(620.)), |window, cx| {
        let mut view =
            TetherWindow::loading(window, cx, View::Plugin("button-inputs".into()), false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.attach_plugins(startup, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        visual.run_until_parked();
        draw(&mut visual);
        if visual.debug_bounds("plugin-node:textarea").is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "插件输入框未渲染");
        thread::sleep(Duration::from_millis(5));
    }
    handle
        .update(&mut visual, |view, window, cx| {
            let widgets = &view.plugins.cards["button-inputs"].widgets
                [&super::Surface::Slot(PluginSlot::MainView)];
            widgets.textareas["key/note"].state.update(cx, |input, cx| {
                input.set_value("第一行\n第二行", window, cx)
            });
            widgets.inputs["key/title"]
                .state
                .update(cx, |input, cx| input.set_value("新标题", window, cx));
        })
        .unwrap();

    let inputs = json!({"note":"第一行\n第二行","title":"新标题"});
    let replaced = json!({"note":"替换值","title":"新标题"});
    let remaining = json!({"title":"新标题"});
    let deadline = Instant::now() + Duration::from_secs(5);
    for (index, (label, action, payload)) in [
        ("合并对象", "object", json!({"id":42,"inputs":inputs})),
        ("缺省载荷", "absent", json!({"inputs":replaced})),
        ("空载荷", "null", json!({"inputs":remaining})),
        (
            "包装数组",
            "array",
            json!({"value":[1,2],"inputs":remaining}),
        ),
        ("空键列表", "empty-keys", json!(true)),
        ("旧版按钮", "legacy", json!("原始值")),
    ]
    .into_iter()
    .enumerate()
    {
        draw(&mut visual);
        let target = visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some(label))
                .unwrap_or_else(|| panic!("找不到按钮 {label}"))
                .bounds()
                .center()
        });
        visual.simulate_click(target, Default::default());
        let received: serde_json::Value = loop {
            visual.run_until_parked();
            if let Some(received) = fs::read_to_string(plugin.join("actions.jsonl"))
                .ok()
                .and_then(|log| serde_json::from_str(log.lines().nth(index)?).ok())
            {
                break received;
            }
            assert!(Instant::now() < deadline, "插件未收到按钮操作 {action}");
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(received["action_id"], action);
        assert_eq!(received["slot"], "main_view");
        assert_eq!(received["payload"], payload);
        if matches!(action, "object" | "absent") {
            loop {
                visual.run_until_parked();
                draw(&mut visual);
                let note_kind = handle
                    .update(&mut visual, |view, _, _| {
                        view.plugins.cards["button-inputs"].widgets
                            [&super::Surface::Slot(PluginSlot::MainView)]
                            .rendered_inputs
                            .get("key/note")
                            .copied()
                    })
                    .unwrap();
                if (action == "object" && note_kind == Some(super::PluginInputKind::Input))
                    || (action == "absent" && note_kind.is_none())
                {
                    break;
                }
                assert!(Instant::now() < deadline, "未应用按钮操作后的输入框补丁");
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[gpui_kit::test]
fn empty_plugin_page_imports_a_zip_after_cancelling_the_picker(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let archive = directory.path().join("示例插件.zip");
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/hello-status");
    assert!(std::process::Command::new("python3")
        .args(["-m", "zipfile", "-c"])
        .arg(&archive)
        .arg(source)
        .status()
        .unwrap()
        .success());

    let root = directory.path().join("plugins");
    fs::create_dir(&root).unwrap();
    let settings = directory.path().join("settings.json");
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    cx.executor().allow_parking();
    let startup = PluginWorker::start(runtime, None, move |runtime, _| {
        Ok(PluginHost::discover_in_with_settings(
            runtime,
            [&root],
            PluginSettingsStore::new(&settings, Arc::new(MemorySecretStore::default())),
        ))
    });
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugins, false);
        view.attach_plugins(startup, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let wait_for_label = |visual: &mut VisualTestContext, label: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            visual.run_until_parked();
            draw(visual);
            if visual.update(|window, _| texts(window).iter().any(|text| text.text() == label)) {
                return;
            }
            assert!(Instant::now() < deadline, "插件页面未显示「{label}」");
            thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for_label(&mut visual, "尚未发现插件");
    click(&mut visual, "import-plugin");
    visual.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && !options.multiple);
        None
    });
    visual.run_until_parked();
    handle
        .update(&mut visual, |view, _, _| {
            assert!(view.plugins.cards.is_empty());
            assert!(view.plugins.pending.is_none());
        })
        .unwrap();

    click(&mut visual, "import-plugin");
    visual.simulate_path_prompt_response(|_| Some(vec![archive]));
    wait_for_label(&mut visual, "示例状态面板");
    wait_for_label(&mut visual, "已停止");
    let labels = visual.update(|window, _| {
        texts(window)
            .iter()
            .map(|t| t.text().to_string())
            .collect::<Vec<_>>()
    });
    assert!(!labels
        .iter()
        .any(|label| label.contains("热重载") || label == "重新发现" || label == "权限"));
    click(&mut visual, "plugin-enabled:hello-status");
    wait_for_label(&mut visual, "运行中");
    wait_for_label(&mut visual, "插件已启用");
    handle
        .update(&mut visual, |view, _, _| {
            let snapshot = &view.plugins.cards["hello-status"].snapshot;
            assert!(snapshot.enabled);
            assert_eq!(snapshot.state, PluginState::Running);
        })
        .unwrap();
    assert!(directory
        .path()
        .join("plugins/hello-status/main.py")
        .is_file());
}

#[gpui_kit::test]
fn removable_plugin_requires_confirmation_and_disappears_from_catalog(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("plugins");
    let installed = root.join("hello-status");
    fs::create_dir_all(&installed).unwrap();
    fs::write(
        installed.join("plugin.toml"),
        include_str!("../../../../../plugins/hello-status/plugin.toml"),
    )
    .unwrap();
    let settings = directory.path().join("settings.json");
    fs::write(&settings, r#"{"hello-status":{"$disabled":true}}"#).unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    cx.executor().allow_parking();
    let startup = PluginWorker::start(runtime, None, move |runtime, bridge| {
        Ok(PluginHost::discover_with_trusted_root(
            runtime,
            [root.clone()],
            PluginSettingsStore::new(settings.clone(), Arc::new(MemorySecretStore::default())),
            bridge,
            Some(root.clone()),
        ))
    });
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugins, false);
        view.attach_plugins(startup, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "示例状态面板");
    click(&mut visual, "plugin-uninstall:hello-status");
    visual.simulate_prompt_answer("取消");
    visual.run_until_parked();
    assert!(directory.path().join("plugins/hello-status").exists());
    click(&mut visual, "plugin-uninstall:hello-status");
    visual.simulate_prompt_answer("卸载");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        visual.run_until_parked();
        if handle
            .read_with(&visual, |view, _| {
                view.plugins.pending.is_none() && view.plugins.cards.is_empty()
            })
            .unwrap()
        {
            break;
        }
        assert!(Instant::now() < deadline, "卸载后未刷新目录");
        thread::sleep(Duration::from_millis(5));
    }
    wait_for_plugin_text(&mut visual, "尚未发现插件");
    assert!(!directory.path().join("plugins/hello-status").exists());
}

#[gpui_kit::test]
fn right_panel_resizes_and_external_calls_preserve_owner(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let directory = tempfile::tempdir().unwrap();
    for (id, name, activation, slots, target) in [
        (
            "alpha",
            "条目面板",
            "on_demand",
            "\"right_panel\"",
            "right_panel",
        ),
        (
            "zeta",
            "参考面板",
            "startup",
            "\"main_view\", \"right_panel\"",
            "main_view",
        ),
    ] {
        let plugin = directory.path().join(id);
        fs::create_dir(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            format!(
                r#"
protocol_version = 3
id = "{id}"
name = "{name}"
version = "1"
entry = "python3 main.py"
activation = "{activation}"
slots = [{slots}]
[entries.rail]
icon = "blocks"
label = "{name}"
target = "{target}"
sidebar_mode = "none"
"#
            ),
        )
        .unwrap();
        fs::write(
            plugin.join("main.py"),
            r#"
import json, sys

right_panel_visible = False
panel_revision = 0

def render(slot, value, show_menu=False):
    node = {"kind":"text", "value":value}
    if slot == "main_view":
        visibility = "打开" if right_panel_visible else "关闭"
        node = {"kind":"column", "children":[node,
            {"kind":"text", "value":f"面板状态 {panel_revision} · {visibility}"},
            {"kind":"button", "label":"切换面板", "action_id":"toggle-panel", "right_panel_trigger":True},
            {"kind":"box", "width":140, "action_id":"open-members", "right_panel_trigger":True,
             "children":[{"kind":"text", "value":"打开成员"}]},
            {"kind":"button", "label":"禁用面板入口", "action_id":"toggle-panel", "disabled":True,
             "right_panel_trigger":True},
            {"kind":"box", "width":140, "right_panel_trigger":True,
             "children":[{"kind":"text", "value":"无动作容器"}]},
        ]}
    elif show_menu:
        node = {"kind":"column", "children":[node, {
            "kind":"select", "key":"wide", "placeholder":"面板菜单", "action_id":"choose",
            "options":[{"value":"wide", "label":"W" * 48}],
        }]}
    print(json.dumps({"event":"ui.render", "params":{"slot":slot, "root":node}}), flush=True)

for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    params = frame.get("params", {})
    if event == "host.init":
        plugin = params["plugin_id"]
        if plugin == "zeta":
            render("main_view", "参考正文")
    elif event == "ui.slot_state" and params["slot"] == "right_panel":
        right_panel_visible = params["visible"]
        panel_revision += 1
        if right_panel_visible:
            render("right_panel", f"{plugin} 内容已可见", show_menu=plugin == "alpha")
        if plugin == "zeta":
            render("main_view", "参考正文")
    elif event == "ui.action":
        action = params["action_id"]
        if action == "choose":
            render("right_panel", "已选择宽菜单选项")
        elif action in ("toggle-panel", "open-members"):
            if action == "open-members":
                members_were_visible = right_panel_visible
            print(json.dumps({"id":action, "method":"ui.set_right_panel",
                              "params":{"open":action == "open-members" or not right_panel_visible}}), flush=True)
    elif frame.get("id") == "open-members" and frame["ok"] and members_were_visible:
        render("right_panel", "成员面板持续可见")
    elif event == "host.shutdown":
        break
"#,
        )
        .unwrap();
    }
    let handle = start_panel_fixture(cx, directory.path(), View::Plugin("zeta".into()), px(1000.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let threshold =
        px(crate::ui::RAIL_WIDTH + 2. * crate::ui::GAP + crate::ui::PLUGIN_PANEL_WIDTH + 640. + 2.);
    let resize = |visual: &mut VisualTestContext, width| {
        visual.simulate_resize(size(width, px(600.)));
        draw(visual);
    };
    resize(&mut visual, threshold - px(1.));
    wait_for_plugin_text(&mut visual, "参考正文");
    let main = visual.debug_bounds("plugin-main-view").unwrap();
    assert!(visual.debug_bounds("plugin-right-panel").is_none());
    handle
        .update(&mut visual, |view, window, cx| {
            assert_eq!(
                view.effective_right_panel_mode(window),
                RightPanelMode::Overlay
            );
            assert_eq!(
                view.plugins.cards["alpha"].snapshot.state,
                PluginState::Stopped
            );
            view.set_plugin_panel_open(true, cx);
        })
        .unwrap();

    let call = |visual: &mut VisualTestContext, plugin: &str, method, params| {
        plugin_call(handle, visual, plugin, method, params)
            .try_recv()
            .unwrap()
    };
    let assert_panel = |visual: &mut VisualTestContext, open, mode, plugin_id: Option<&str>| {
        draw(visual);
        let app = call(visual, "zeta", "app.get_state", json!({})).unwrap();
        assert_eq!(
            app["right_panel"],
            json!({"open":open,"mode":mode,"plugin_id":plugin_id})
        );
        assert_eq!(
            handle
                .read_with(visual, |view, _| view
                    .open_overlays
                    .contains("plugin-right-panel"))
                .unwrap(),
            open && mode == "overlay"
        );
    };
    let wait_for_panel_change = |visual: &mut VisualTestContext, revision, open| {
        let visibility = if open { "打开" } else { "关闭" };
        wait_for_plugin_text(visual, &format!("面板状态 {revision} · {visibility}"));
        assert_panel(visual, open, "overlay", Some("zeta"));
    };
    wait_for_plugin_text(&mut visual, "zeta 内容已可见");
    wait_for_panel_change(&mut visual, 1, true);
    let overlay = visual.debug_bounds("plugin-right-panel").unwrap();
    let overlay_header = visual.debug_bounds("plugin-panel-header").unwrap();
    let viewport = visual.update(|window, _| window.viewport_size());
    assert_eq!(visual.debug_bounds("plugin-main-view"), Some(main));
    assert_eq!(overlay.size.width, px(280.));
    assert_eq!(overlay.top(), px(0.));
    assert_eq!(overlay.right(), viewport.width - px(crate::ui::GAP));
    assert_eq!(overlay.bottom(), viewport.height - px(crate::ui::GAP));
    assert_eq!(overlay_header.top(), overlay.top());
    assert_eq!(overlay_header.size.height, px(crate::ui::CHROME_TOP));

    let press_in_main = |visual: &mut VisualTestContext, label: &str| {
        draw(visual);
        let position = visual.update(|window, _| {
            texts(window)
                .into_iter()
                .find(|text| text.visible() && text.text() == label)
                .unwrap()
                .bounds()
                .center()
        });
        assert!(main.contains(&position) && !overlay.contains(&position));
        visual.simulate_mouse_down(position, MouseButton::Left, Default::default());
        position
    };
    let press = press_in_main(&mut visual, "打开成员");
    assert_panel(&mut visual, true, "overlay", Some("zeta"));
    visual.simulate_mouse_up(press, MouseButton::Left, Default::default());
    wait_for_plugin_text(&mut visual, "成员面板持续可见");
    assert_panel(&mut visual, true, "overlay", Some("zeta"));

    let press = press_in_main(&mut visual, "切换面板");
    assert_panel(&mut visual, true, "overlay", Some("zeta"));
    visual.simulate_mouse_up(press, MouseButton::Left, Default::default());
    wait_for_panel_change(&mut visual, 2, false);

    for (revision, label) in [(3, "禁用面板入口"), (5, "无动作容器")] {
        let press = press_in_main(&mut visual, "切换面板");
        visual.simulate_mouse_up(press, MouseButton::Left, Default::default());
        wait_for_panel_change(&mut visual, revision, true);
        let press = press_in_main(&mut visual, label);
        assert_panel(&mut visual, false, "overlay", Some("zeta"));
        visual.simulate_mouse_up(press, MouseButton::Left, Default::default());
        wait_for_panel_change(&mut visual, revision + 1, false);
    }
    let press = press_in_main(&mut visual, "打开成员");
    visual.simulate_mouse_up(press, MouseButton::Left, Default::default());
    wait_for_panel_change(&mut visual, 7, true);

    resize(&mut visual, threshold);
    assert_panel(&mut visual, true, "docked", Some("zeta"));
    let docked = visual.debug_bounds("plugin-right-panel").unwrap();
    assert_eq!(docked.size.width, overlay.size.width);
    assert_eq!(docked.top(), px(crate::ui::ISLAND_TOP));
    assert_eq!(docked.bottom(), overlay.bottom());
    let body = visual.debug_bounds("plugin-main-view").unwrap();
    assert_eq!(body.size.width, px(640.));
    assert_eq!(body.right() + px(1. + crate::ui::GAP), docked.left());
    for removed in [
        "plugin-panel-mode",
        "plugin-panel-prev",
        "plugin-panel-next",
        "plugin-panel-position",
    ] {
        assert!(visual.debug_bounds(removed).is_none(), "{removed}");
    }
    visual.simulate_click(main.center(), Default::default());
    visual.simulate_keystrokes("escape");
    assert_panel(&mut visual, true, "docked", Some("zeta"));

    let set = "ui.set_right_panel";
    call(
        &mut visual,
        "zeta",
        set,
        json!({"open":true,"mode":"overlay"}),
    )
    .unwrap();
    assert_panel(&mut visual, true, "docked", Some("zeta"));
    call(&mut visual, "alpha", set, json!({"open":true})).unwrap();
    assert_eq!(
        call(&mut visual, "zeta", "app.get_state", json!({})).unwrap()["right_panel"]["role"],
        "inspector"
    );
    call(&mut visual, "alpha", set, json!({"open":false})).unwrap();
    assert_panel(&mut visual, true, "docked", Some("zeta"));
    assert_eq!(
        call(
            &mut visual,
            "alpha",
            set,
            json!({"open":true,"mode":"other"})
        )
        .unwrap_err()
        .code,
        "invalid_params"
    );
    resize(&mut visual, threshold - px(1.));
    assert_panel(&mut visual, true, "overlay", Some("zeta"));
    for has_stale_focus in [false, true] {
        call(&mut visual, "zeta", set, json!({"open":true})).unwrap();
        handle
            .update(&mut visual, |view, window, cx| {
                if has_stale_focus {
                    view.timeline_focus.focus(window, cx);
                } else {
                    window.blur(cx);
                }
            })
            .unwrap();
        draw(&mut visual);
        visual.simulate_keystrokes("escape");
        assert_panel(&mut visual, false, "overlay", Some("zeta"));
    }
    call(&mut visual, "zeta", set, json!({"open":true})).unwrap();
    click(&mut visual, "rail-item:settings");
    assert_panel(&mut visual, false, "overlay", None);
    assert_eq!(
        call(&mut visual, "zeta", set, json!({"open":true}))
            .unwrap_err()
            .code,
        "unavailable"
    );
    click(&mut visual, "plugin-rail:zeta");
    assert_panel(&mut visual, false, "overlay", None);

    click(&mut visual, "plugin-rail:alpha");
    wait_for_plugin_text(&mut visual, "alpha 内容已可见");
    let state = call(&mut visual, "zeta", "app.get_state", json!({})).unwrap();
    assert_eq!(state["active_view"], "plugin:zeta");
    assert_eq!(state["right_panel"]["role"], "inspector");
    click(&mut visual, "close-plugin-panel");
    handle
        .update(&mut visual, |view, window, cx| {
            view.show_view(View::Command, window, cx)
        })
        .unwrap();
    click(&mut visual, "plugin-rail:alpha");
    wait_for_plugin_text(&mut visual, "alpha 内容已可见");
    assert_panel(&mut visual, true, "overlay", Some("alpha"));
    call(&mut visual, "zeta", set, json!({"open":false})).unwrap();
    assert_panel(&mut visual, true, "overlay", Some("alpha"));
    let select = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("面板菜单"))
            .unwrap()
            .bounds()
            .center()
    });
    visual.simulate_click(select, Default::default());
    draw(&mut visual);
    assert!(handle
        .read_with(&visual, |view, _| view.right_panel_menu_open())
        .unwrap());
    let menu = visual.update(|window, _| find(window, &[], &"popup-menu".into()).unwrap().bounds());
    let overlay = visual.debug_bounds("plugin-right-panel").unwrap();
    let menu_item = point(menu.left() + px(8.), menu.center().y);
    assert!(menu.contains(&menu_item) && !overlay.contains(&menu_item));
    visual.simulate_click(menu_item, Default::default());
    wait_for_plugin_text(&mut visual, "已选择宽菜单选项");
    assert_panel(&mut visual, true, "overlay", Some("alpha"));
    assert!(!handle
        .read_with(&visual, |view, _| view.right_panel_menu_open())
        .unwrap());
    visual.simulate_click(main.center(), Default::default());
    assert_panel(&mut visual, false, "overlay", Some("alpha"));
    call(
        &mut visual,
        "alpha",
        set,
        json!({"open":true,"mode":"docked"}),
    )
    .unwrap();
    assert_panel(&mut visual, true, "overlay", Some("alpha"));
    click(&mut visual, "close-plugin-panel");
    assert_panel(&mut visual, false, "overlay", Some("alpha"));
}

#[gpui_kit::test]
fn composer_status_and_header_toggle_one_scrollable_popover(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("sample");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
id = "sample"
name = "界面测试"
version = "1.0"
protocol_version = 3
entry = "python3 main.py"
slots = ["popover", "right_panel"]
panel_header = false
[entries]
composer_footer = true
[[entries.header_actions]]
id = "open"
mode = "popover"
icon = "gauge"
label = "打开"
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [directory.path()],
        PluginSettingsStore::new(
            directory.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    assert!(host.discovery_issues().is_empty());
    let mut snapshot = host.snapshot("sample").unwrap();
    snapshot.state = PluginState::Running;
    let mut tree = json!({
        "kind": "column", "children": [
            {"kind": "textarea", "key": "mention", "action_id": "mention", "rows": 1,
             "emit_on_change": false, "value": "", "completions": [{"trigger": "@", "items": [
                 {"value": "alpha", "label": "甲"}, {"value": "beta", "label": "乙"},
                 {"value": "gamma", "label": "丙"}, {"value": "delta", "label": "丁"}
             ]}]},
            {"kind": "grid", "columns": 2, "children": [
                {"kind": "stat", "label": "指标", "value": "42", "unit": "%"},
                {"kind": "text", "value": "另一列"}
            ]},
            {"kind": "progress", "label": "进度", "value": 0.42, "value_label": "42%"},
            {"kind": "key_value", "items": [{"key": "阶段", "value": "进行中"}]},
            {"kind": "switch", "label": "显示详情", "checked": true, "action_id": "toggle"},
            {"kind": "segmented", "selected": "one", "action_id": "choose",
             "options": [{"label": "第一项", "value": "one"}, {"label": "第二项", "value": "two"}]}
        ]
    });
    tree["children"]
        .as_array_mut()
        .unwrap()
        .extend((0..25).map(|_| json!({"kind": "spacer", "size": "lg"})));
    snapshot
        .views
        .insert(PluginSlot::Popover, serde_json::from_value(tree).unwrap());
    let mut stopped = snapshot.clone();
    stopped.state = PluginState::Stopped;
    snapshot.status_items.push(
        serde_json::from_value(json!({
            "id": "context", "label": "上下文 42%", "icon": "gauge", "tone": "info",
            "tooltip": "上下文占用", "action_id": "open"
        }))
        .unwrap(),
    );
    snapshot.status_items.push(
        serde_json::from_value(json!({
            "id": "display", "label": "只读", "popover_trigger": true
        }))
        .unwrap(),
    );
    let catalog = |snapshot| PluginCatalog {
        scan: 1,
        plugins: BTreeMap::from([("sample".into(), Arc::new(snapshot))]),
        ..Default::default()
    };
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1000.), px(570.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, true);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.begin_session(window, cx);
        view.sync_plugin_catalog(catalog(snapshot), window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(size(px(1350.), px(570.)));
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-right-panel").is_some());
    assert!(visual.debug_bounds("plugin-popover").is_none());

    visual.simulate_resize(size(px(1000.), px(570.)));
    draw(&mut visual);
    let footer = visual.debug_bounds("composer-footer").unwrap();
    let composer = visual.debug_bounds("composer").unwrap();
    assert!(footer.top() >= composer.bottom());
    assert!(visual.debug_bounds("composer-send-hint").is_none());
    assert_eq!(footer.size.height, px(22.));
    assert!(visual.debug_bounds("plugin-panel-header").is_some());

    assert!(visual.debug_bounds("close-plugin-panel").is_some());
    // panel_header=false 仅在有可用内容时将整块高度交给插件。
    for (state, fallback) in [
        (PluginState::Running, false),
        (
            PluginState::Crashed {
                message: "退出".into(),
            },
            true,
        ),
        (PluginState::Running, false),
    ] {
        handle
            .update(&mut visual, |view, _, cx| {
                let snapshot =
                    Arc::make_mut(&mut view.plugins.cards.get_mut("sample").unwrap().snapshot);
                snapshot.state = state;
                snapshot.views.insert(PluginSlot::RightPanel, serde_json::from_value(json!({
                "kind":"column", "grow":true, "children":[
                    {"kind":"text","value":"自绘标题"},
                    {"kind":"scroll","grow":true,"children":[{"kind":"text","value":"面板内容"}]}
                ]
            })).unwrap());
                cx.notify();
            })
            .unwrap();
        draw(&mut visual);
        assert_eq!(
            visual.debug_bounds("plugin-panel-header").is_some(),
            fallback
        );
        assert_eq!(
            visual.debug_bounds("close-plugin-panel").is_some(),
            fallback
        );
        assert!(visual.debug_bounds("panel-resize").is_some());
        if !fallback {
            let panel = visual.debug_bounds("plugin-right-panel").unwrap();
            let scroll = visual.debug_bounds("plugin-node:scroll").unwrap();
            assert!((scroll.bottom() - panel.bottom()).abs() <= px(1.));
            assert!((scroll.left() - panel.left()).abs() <= px(1.));
        }
    }

    click(&mut visual, "plugin-status-item:sample:context");
    draw(&mut visual);
    visual.executor().advance_clock(Duration::from_millis(200));
    draw(&mut visual);
    let popover = visual.debug_bounds("plugin-popover").unwrap();
    assert_eq!(popover.size.width, px(340.));
    let main = visual.debug_bounds("main-island").unwrap();
    assert_eq!(popover.bottom(), main.bottom() - px(1. + crate::ui::GAP));
    assert_eq!(popover.right(), main.right() - px(1. + crate::ui::GAP));
    assert!(visual.debug_bounds("plugin-panel-header").is_none());
    for selector in [
        "plugin-node:grid",
        "plugin-node:stat",
        "plugin-node:progress",
        "plugin-node:key-value",
        "plugin-node:switch",
        "plugin-node:segmented",
    ] {
        assert!(visual.debug_bounds(selector).is_some(), "{selector}");
    }
    let overlay = |visual: &mut VisualTestContext| {
        handle
            .update(visual, |view, _, _| {
                assert_eq!(
                    view.plugins.right.popover.is_some(),
                    view.open_overlays.contains("plugin-popover")
                );
                view.open_overlays.contains("plugin-popover")
            })
            .unwrap()
    };
    assert!(overlay(&mut visual));
    click(&mut visual, "plugin-node:textarea");
    visual.simulate_input("@");
    draw(&mut visual);
    let suggestion = visual
        .debug_bounds("plugin-completion:alpha")
        .unwrap()
        .center();
    assert!(!popover.contains(&suggestion));
    visual.simulate_click(suggestion, Default::default());
    draw(&mut visual);
    assert!(overlay(&mut visual));
    assert_eq!(
        handle
            .read_with(&visual, |view, cx| {
                view.plugins.cards["sample"].widgets[&super::Surface::Slot(PluginSlot::Popover)]
                    .textareas["key/mention"]
                    .state
                    .read(cx)
                    .value()
            })
            .unwrap(),
        "@alpha "
    );
    let progress_top = visual.debug_bounds("plugin-node:progress").unwrap().top();
    visual.simulate_event(ScrollEvent {
        position: popover.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-140.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-node:progress").unwrap().top() < progress_top);
    click(&mut visual, "plugin-status-item:sample:context");
    assert!(!overlay(&mut visual));

    click(&mut visual, "plugin-header-action:sample:open");
    assert!(overlay(&mut visual));
    click(&mut visual, "plugin-header-action:sample:open");
    assert!(!overlay(&mut visual));
    click(&mut visual, "plugin-header-action:sample:open");
    assert!(overlay(&mut visual));
    visual.simulate_keystrokes("escape");
    assert!(!overlay(&mut visual));
    click(&mut visual, "plugin-header-action:sample:open");
    click(&mut visual, "plugin-status-item:sample:display");
    assert!(!overlay(&mut visual));
    click(&mut visual, "plugin-header-action:sample:open");
    visual.simulate_click(point(px(400.), px(100.)), Default::default());
    assert!(!overlay(&mut visual));

    for open_panel_with_rpc in [false, true] {
        click(&mut visual, "plugin-header-action:sample:open");
        if open_panel_with_rpc {
            plugin_call(
                handle,
                &mut visual,
                "sample",
                "ui.set_right_panel",
                json!({"open": true}),
            )
            .try_recv()
            .unwrap()
            .unwrap();
        } else {
            handle
                .update(&mut visual, |view, _, cx| {
                    assert!(view.set_plugin_panel_open(true, cx));
                })
                .unwrap();
        }
        assert!(!overlay(&mut visual));
        draw(&mut visual);
        assert!(visual.debug_bounds("plugin-right-panel").is_some());
    }
    handle
        .update(&mut visual, |view, window, cx| {
            view.set_view(View::BotWeb, window, cx)
        })
        .unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            assert!(!view.plugin_panel_open);
            view.set_view(View::Command, window, cx);
        })
        .unwrap();
    click(&mut visual, "plugin-header-action:sample:open");
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_plugin_catalog(catalog(stopped), window, cx)
        })
        .unwrap();
    assert!(!overlay(&mut visual));
    draw(&mut visual);
    assert!(visual
        .debug_bounds("plugin-status-item:sample:context")
        .is_none());
    assert!(visual.debug_bounds("composer-send-hint").is_some());
    assert!(visual
        .debug_bounds("plugin-header-action:sample:open")
        .is_none());
}

#[gpui_kit::test]
fn popover_docks_responsively_and_switches_only_by_explicit_actions(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let directory = tempfile::tempdir().unwrap();
    for (id, activation, title, action) in [
        ("first", "startup", "最近活动", "activity"),
        ("last", "on_demand", "快速笔记", "notes"),
    ] {
        let plugin = directory.path().join(id);
        fs::create_dir(&plugin).unwrap();
        let composer_footer = id == "first";
        let header = if id == "last" {
            "popover_header = false\npopover_size = 'lg'"
        } else {
            ""
        };
        let slots = if composer_footer {
            r#"["popover", "right_panel", "modal"]"#
        } else {
            r#"["popover"]"#
        };
        let additional_action = if id == "first" {
            r#"
[[entries.header_actions]]
id = "archive"
mode = "popover"
requires = ["workspace"]
icon = "file"
label = "归档"
"#
        } else {
            ""
        };
        fs::write(
            plugin.join("plugin.toml"),
            format!(
                r#"
protocol_version = 3
id = "{id}"
name = "{id}"
version = "1"
entry = "python3 main.py"
activation = "{activation}"
slots = {slots}
{header}
[entries]
composer_footer = {composer_footer}
[[entries.header_actions]]
id = "{action}"
mode = "popover"
icon = "gauge"
label = "{title}"
{additional_action}
"#
            ),
        )
        .unwrap();
        fs::write(
            plugin.join("main.py"),
            r#"
import json, sys

counts = {}
for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    if event == "host.init":
        print(json.dumps({"event": "ui.set_status_items", "params": {"items": [
            {"id": "custom", "label": "自定义动作", "action_id": "capsule", "popover_trigger": True}
        ]}}), flush=True)
    elif frame.get("id") == "state":
        popover = frame["result"]["popover"]
        print(json.dumps({"id": "toggle", "method": "ui.set_popover",
                          "params": {"open": popover is None}}), flush=True)
    elif event == "ui.action":
        params = frame["params"]
        if params["action_id"] == "capsule":
            assert params["source"] == "status_item" and params["slot"] is None
            print(json.dumps({"id": "state", "method": "app.get_state", "params": {}}), flush=True)
            continue
        action = params["action_id"]
        counts[action] = counts.get(action, 0) + 1
        value = " / ".join([action, params["source"], params["slot"], str(counts[action])])
        print(json.dumps({"event":"ui.render", "params":{"slot":"popover", "root":{"kind":"text", "value":value}}}), flush=True)
    elif event == "host.shutdown":
        break
"#,
        )
        .unwrap();
    }
    let threshold = px(crate::ui::RAIL_WIDTH
        + crate::ui::SIDEBAR_WIDTH
        + 340.
        + 3. * crate::ui::GAP
        + 640.
        + 2.);
    let handle = start_panel_fixture(cx, directory.path(), View::Command, threshold);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "activity / header_action / popover / 1");

    let first = "plugin-header-action:first:activity";
    let closed = |visual: &mut VisualTestContext| {
        draw(visual);
        assert!(visual.debug_bounds("plugin-popover").is_none());
        handle
            .read_with(visual, |view, _| {
                assert!(view.plugins.right.popover.is_none());
                assert!(!view.open_overlays.contains("plugin-popover"));
            })
            .unwrap();
    };
    let state = |visual: &mut VisualTestContext| {
        plugin_call(handle, visual, "first", "app.get_state", json!({}))
            .try_recv()
            .unwrap()
            .unwrap()["popover"]
            .clone()
    };
    let assert_docked = |visual: &mut VisualTestContext, plugin, action| {
        assert_eq!(
            state(visual),
            json!({"plugin_id":plugin,"action_id":action,"mode":"docked","pinned":true})
        );
        handle
            .read_with(visual, |view, _| {
                assert!(!view.open_overlays.contains("plugin-popover"));
            })
            .unwrap();
    };
    let resize = |visual: &mut VisualTestContext, width| {
        visual.simulate_resize(size(width, px(600.)));
        draw(visual);
    };
    assert_docked(&mut visual, "first", "activity");
    let initial_trigger = visual.debug_bounds(first).unwrap();
    let composer = visual.debug_bounds("composer").unwrap();
    click(&mut visual, "close-plugin-popover");
    closed(&mut visual);
    let initial_composer = visual.debug_bounds("composer").unwrap();
    resize(&mut visual, threshold - px(1.));
    closed(&mut visual);
    resize(&mut visual, threshold);
    wait_for_plugin_text(&mut visual, "activity / header_action / popover / 2");
    assert_eq!(
        visual
            .debug_bounds("plugin-popover-header")
            .unwrap()
            .size
            .height,
        px(32.)
    );
    wait_for_plugin_text(&mut visual, "最近活动");
    assert_docked(&mut visual, "first", "activity");
    assert_eq!(visual.debug_bounds("composer").unwrap(), composer);
    let dock = visual.debug_bounds("plugin-popover").unwrap();
    assert!(composer.right() < initial_composer.right());
    assert!(composer.right() <= dock.left());
    assert_eq!(visual.debug_bounds(first).unwrap(), initial_trigger);
    assert_eq!(
        dock.top(),
        visual.debug_bounds("command-tabs").unwrap().bottom() + px(crate::ui::GAP)
    );
    let main = visual.debug_bounds("main-island").unwrap();
    assert_eq!(dock.right() + px(1. + crate::ui::GAP), main.right());
    assert_eq!(
        dock.left() - main.left() - px(1. + crate::ui::GAP),
        px(640.)
    );
    assert!(dock.size.height < px(100.));
    visual.simulate_click(
        point(composer.left() + px(90.), composer.top() + px(18.)),
        Default::default(),
    );
    visual.simulate_input("仍可编辑");
    handle
        .update(&mut visual, |view, window, cx| {
            let id = view.composer_id().unwrap().to_owned();
            assert_eq!(view.draft(&id, window, cx).read(cx).value(), "仍可编辑");
        })
        .unwrap();
    visual.simulate_keystrokes("escape");
    assert_docked(&mut visual, "first", "activity");

    assert!(visual.debug_bounds("plugin-popover-previous").is_none());
    assert!(visual.debug_bounds("plugin-popover-next").is_none());
    click(&mut visual, "plugin-header-action:last:notes");
    wait_for_plugin_text(&mut visual, "notes / header_action / popover / 1");
    assert!(visual.debug_bounds("plugin-popover-header").is_none());
    assert!(visual.debug_bounds("close-plugin-popover").is_none());
    assert_docked(&mut visual, "last", "notes");
    // 临界宽度下从默认 md 切换至 lg，主列与浮卡左沿必须保持原位。
    assert_eq!(visual.debug_bounds("composer").unwrap(), composer);
    let notes = visual.debug_bounds("plugin-popover").unwrap();
    assert_eq!(notes.left(), dock.left());
    assert_eq!(notes.size.width, px(340.));
    let close_notes = |visual: &mut VisualTestContext| {
        plugin_call(
            handle,
            visual,
            "last",
            "ui.set_popover",
            json!({"open": false}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        closed(visual);
    };
    close_notes(&mut visual);
    click(&mut visual, first);
    wait_for_plugin_text(&mut visual, "activity / header_action / popover / 3");
    assert_docked(&mut visual, "first", "activity");
    click(&mut visual, "plugin-header-action:first:archive");
    wait_for_plugin_text(&mut visual, "archive / header_action / popover / 1");
    assert_docked(&mut visual, "first", "archive");

    handle
        .update(&mut visual, |view, window, cx| {
            view.set_view(View::Settings, window, cx);
        })
        .unwrap();
    draw(&mut visual);
    closed(&mut visual);
    assert!(visual.debug_bounds(first).is_none());
    handle
        .update(&mut visual, |view, window, cx| {
            view.set_view(View::Command, window, cx)
        })
        .unwrap();

    wait_for_plugin_text(&mut visual, "archive / header_action / popover / 2");
    assert_docked(&mut visual, "first", "archive");
    resize(&mut visual, threshold - px(1.));
    assert_eq!(state(&mut visual)["mode"], "overlay");
    assert_eq!(state(&mut visual)["action_id"], "archive");
    resize(&mut visual, threshold);
    assert_docked(&mut visual, "first", "archive");
    resize(&mut visual, threshold - px(1.));
    visual.simulate_keystrokes("escape");
    closed(&mut visual);

    click(&mut visual, "plugin-header-action:last:notes");
    wait_for_plugin_text(&mut visual, "notes / header_action / popover / 2");
    assert_eq!(state(&mut visual)["mode"], "overlay");
    assert!(visual.debug_bounds("plugin-popover-header").is_none());
    assert!(visual.debug_bounds("close-plugin-popover").is_none());
    close_notes(&mut visual);

    let custom = "plugin-status-item:first:custom";
    let overlay_state =
        json!({"plugin_id":"first","action_id":"activity","mode":"overlay","pinned":false});
    for expected in [&overlay_state, &Value::Null, &overlay_state] {
        click(&mut visual, custom);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            visual.run_until_parked();
            draw(&mut visual);
            if &state(&mut visual) == expected {
                break;
            }
            assert!(Instant::now() < deadline, "胶囊未切换浮卡到 {expected}");
            thread::sleep(Duration::from_millis(5));
        }
    }
    for (plugin, params, expected) in [
        ("last", json!({"open": false}), overlay_state.clone()),
        (
            "first",
            json!({"open": true, "action_id": "activity"}),
            overlay_state.clone(),
        ),
        (
            "first",
            json!({"open": true, "action_id": "archive"}),
            json!({"plugin_id":"first","action_id":"archive","mode":"overlay","pinned":false}),
        ),
    ] {
        plugin_call(handle, &mut visual, plugin, "ui.set_popover", params)
            .try_recv()
            .unwrap()
            .unwrap();
        assert_eq!(state(&mut visual), expected);
    }
    handle
        .update(&mut visual, |view, window, cx| {
            view.set_view(View::Settings, window, cx)
        })
        .unwrap();
    closed(&mut visual);
    handle
        .update(&mut visual, |view, window, cx| {
            view.set_view(View::Command, window, cx)
        })
        .unwrap();
    click(&mut visual, first);
    assert_eq!(state(&mut visual), overlay_state);
    resize(&mut visual, threshold);
    assert_docked(&mut visual, "first", "activity");
    click(&mut visual, "close-plugin-popover");
    closed(&mut visual);
    for close in ["close-plugin-popover", first] {
        click(&mut visual, first);
        click(&mut visual, close);
        closed(&mut visual);
    }

    for (method, params) in [
        ("ui.set_popover", json!({"open": false})),
        ("app.dismiss_popover", json!({})),
        ("ui.set_right_panel", json!({"open": true})),
    ] {
        click(&mut visual, first);
        assert_docked(&mut visual, "first", "activity");
        plugin_call(handle, &mut visual, "first", method, params)
            .try_recv()
            .unwrap()
            .unwrap();
        closed(&mut visual);
        if method == "ui.set_right_panel" {
            assert!(visual.debug_bounds("plugin-right-panel").is_some());
            plugin_call(handle, &mut visual, "first", method, json!({"open": false}))
                .try_recv()
                .unwrap()
                .unwrap();
            closed(&mut visual);
        }
    }

    for dialog in [true, false] {
        click(&mut visual, first);
        assert_docked(&mut visual, "first", "activity");
        if dialog {
            let mut reply = plugin_call(
                handle,
                &mut visual,
                "first",
                "ui.show_dialog",
                json!({"title":"确认操作","fields":[]}),
            );
            closed(&mut visual);
            click(&mut visual, "plugin-dialog-cancel");
            assert_eq!(reply.try_recv().unwrap().unwrap()["submitted"], false);
        } else {
            plugin_call(
                handle,
                &mut visual,
                "first",
                "ui.set_modal",
                json!({"open":true}),
            )
            .try_recv()
            .unwrap()
            .unwrap();
            closed(&mut visual);
            assert!(visual.debug_bounds("plugin-modal").is_some());
            plugin_call(
                handle,
                &mut visual,
                "first",
                "ui.set_modal",
                json!({"open":false}),
            )
            .try_recv()
            .unwrap()
            .unwrap();
        }
        closed(&mut visual);
    }

    click(&mut visual, first);
    assert_docked(&mut visual, "first", "activity");
    handle
        .update(&mut visual, |view, window, cx| {
            view.set_view(View::BotWeb, window, cx)
        })
        .unwrap();
    closed(&mut visual);
}

#[gpui_kit::test]
fn private_popover_remembers_each_view_and_slot_triggers_toggle_overlays(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let directory = tempfile::tempdir().unwrap();
    for (id, slots, rail) in [
        ("command-card", r#"["popover"]"#, ""),
        (
            "plugin-card",
            r#"["main_view", "main_header", "popover", "right_panel"]"#,
            r#"
[entries.rail]
icon = "blocks"
label = "插件主视图"
target = "main_view"
sidebar_mode = "none"
main_layout = "fixed"
hide_host_header = true
"#,
        ),
        (
            "default-header",
            r#"["main_view", "popover"]"#,
            r#"
[entries.rail]
icon = "blocks"
label = "默认顶栏"
target = "main_view"
sidebar_mode = "none"
context_actions = true
"#,
        ),
        (
            "hidden-header",
            r#"["main_view", "popover"]"#,
            r#"
[entries.rail]
icon = "blocks"
label = "隐藏顶栏"
target = "main_view"
sidebar_mode = "none"
hide_host_header = true
"#,
        ),
    ] {
        let plugin = directory.path().join(id);
        fs::create_dir(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            format!(
                r#"
protocol_version = 3
id = "{id}"
name = "{id}"
version = "1"
entry = "python3 main.py"
slots = {slots}
{rail}
[[entries.header_actions]]
id = "summary"
mode = "popover"
icon = "blocks"
label = "摘要"

[[entries.header_actions]]
id = "detail"
mode = "popover"
icon = "file"
label = "详情"
"#
            ),
        )
        .unwrap();
        fs::write(
            plugin.join("main.py"),
            r#"
import json, sys

def send(frame):
    print(json.dumps(frame), flush=True)

def render(slot, root):
    send({"event":"ui.render", "params":{"slot":slot, "root":root}})

panel_visible = False
for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    params = frame.get("params", {})
    if event == "ui.slot_state" and params["slot"] == "main_header" and params["visible"]:
        render("main_header", {"kind":"box", "direction":"row", "align":"center", "justify":"end", "padding_x":"sm", "children":[
            {"kind":"button", "label":"额度面板", "tooltip":"额度面板", "action_id":"button",
             "icon":"gauge", "icon_only":True, "size":"xs", "tone":"ghost", "popover_trigger":True},
            {"kind":"box", "width":120, "action_id":"box", "popover_trigger":True,
             "children":[{"kind":"text", "value":"浮卡容器"}]},
            {"kind":"button", "label":"普通操作", "tooltip":"执行普通动作", "action_id":"ordinary"},
            {"kind":"button", "label":"成员面板", "action_id":"panel", "right_panel_trigger":True},
        ]})
    elif event == "ui.slot_state" and params["slot"] == "right_panel":
        panel_visible = params["visible"]
        if panel_visible:
            render("right_panel", {"kind":"text", "value":"成员面板已打开"})
    elif event == "ui.action":
        action = params["action_id"]
        if action in ("button", "box"):
            if params["slot"] == "main_header":
                send({"id":action, "method":"app.get_state", "params":{}})
        elif action == "panel" and params["slot"] == "main_header":
            send({"id":"panel", "method":"ui.set_right_panel", "params":{"open":not panel_visible}})
        elif action == "ordinary" and params["slot"] == "main_header":
            render("main_view", {"kind":"text", "value":"普通顶栏动作已触发"})
        else:
            render("popover", {"kind":"text", "value":action})
    elif frame.get("id") in ("button", "box"):
        source = frame["id"]
        opened = frame["result"]["popover"] is None
        send({"id":f"{source}:{opened}", "method":"ui.set_popover", "params":{"open":opened}})
    elif frame.get("id", "").endswith((":True", ":False")) and frame["ok"]:
        render("popover", {"kind":"text", "value":frame["id"]})
    elif event == "host.shutdown":
        break
"#,
        )
        .unwrap();
    }
    let threshold = px(crate::ui::RAIL_WIDTH
        + crate::ui::SIDEBAR_WIDTH
        + 340.
        + 3. * crate::ui::GAP
        + 640.
        + 2.);
    let handle = start_panel_fixture(cx, directory.path(), View::Command, threshold);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "summary");
    let navigate = |visual: &mut VisualTestContext, destination| {
        handle
            .update(visual, |view, window, cx| {
                view.set_view(destination, window, cx)
            })
            .unwrap();
        draw(visual);
    };
    let resize = |visual: &mut VisualTestContext, width| {
        visual.simulate_resize(size(width, px(600.)));
        draw(visual);
    };
    let set_popover = |visual: &mut VisualTestContext, plugin, action_id| {
        plugin_call(
            handle,
            visual,
            plugin,
            "ui.set_popover",
            json!({"open":true,"action_id":action_id}),
        )
        .try_recv()
        .unwrap()
    };
    let active = |visual: &mut VisualTestContext| {
        handle
            .read_with(visual, |view, _| {
                view.plugins.right.popover.as_ref().map(|popover| {
                    (
                        popover.plugin_id.clone(),
                        popover.action_id.clone(),
                        popover.docked,
                    )
                })
            })
            .unwrap()
    };
    let assert_active = |visual: &mut VisualTestContext, plugin: &str, action: &str, docked| {
        assert_eq!(active(visual), Some((plugin.into(), action.into(), docked)));
    };
    let own_view = || View::Plugin("plugin-card".into());

    assert!(visual
        .debug_bounds("plugin-header-action:plugin-card:summary")
        .is_none());
    assert_eq!(
        set_popover(&mut visual, "plugin-card", "summary")
            .unwrap_err()
            .code,
        "unavailable"
    );
    click(&mut visual, "plugin-header-action:command-card:detail");
    navigate(&mut visual, own_view());
    wait_for_plugin_text(&mut visual, "浮卡容器");
    assert_active(&mut visual, "plugin-card", "summary", true);
    let assert_dock_alignment = |visual: &mut VisualTestContext, has_header| {
        let dock = visual.debug_bounds("plugin-popover").unwrap();
        assert_eq!(
            dock.top(),
            px(crate::ui::ISLAND_TOP + 1. + crate::ui::CHROME_TOP + crate::ui::GAP)
        );
        let header = visual.debug_bounds("plugin-main-header");
        if has_header {
            let header = header.unwrap();
            assert_eq!(header.size.height, px(crate::ui::CHROME_TOP));
            assert_eq!(dock.top(), header.bottom() + px(crate::ui::GAP));
            assert_eq!(header.right(), threshold - px(crate::ui::GAP + 1.));
            assert_eq!(dock.right() + px(crate::ui::GAP), header.right());
            let main = visual.debug_bounds("plugin-main-view").unwrap();
            assert!(main.right() <= dock.left());
            assert_eq!(header.left(), main.left());
        } else {
            assert!(header.is_none());
        }
    };
    assert_dock_alignment(&mut visual, true);
    assert!(visual
        .debug_bounds("plugin-header-action:command-card:detail")
        .is_none());
    assert_eq!(
        set_popover(&mut visual, "command-card", "detail")
            .unwrap_err()
            .code,
        "unavailable"
    );
    assert!(visual.debug_bounds("plugin-popover-next").is_none());
    set_popover(&mut visual, "plugin-card", "detail").unwrap();
    draw(&mut visual);
    assert_active(&mut visual, "plugin-card", "detail", true);
    navigate(&mut visual, View::Command);
    assert_active(&mut visual, "command-card", "detail", true);
    navigate(&mut visual, own_view());
    assert_active(&mut visual, "plugin-card", "detail", true);
    click(&mut visual, "close-plugin-popover");
    draw(&mut visual);
    assert_eq!(active(&mut visual), None);
    navigate(&mut visual, View::Command);
    assert_active(&mut visual, "command-card", "detail", true);
    navigate(&mut visual, own_view());
    assert_eq!(active(&mut visual), None);

    navigate(&mut visual, View::Settings);
    resize(&mut visual, threshold - px(1.));
    resize(&mut visual, threshold);
    assert_eq!(active(&mut visual), None);
    navigate(&mut visual, own_view());
    assert_active(&mut visual, "plugin-card", "detail", true);

    for (plugin, has_header) in [("default-header", true), ("hidden-header", false)] {
        navigate(&mut visual, View::Plugin(plugin.into()));
        assert_active(&mut visual, plugin, "summary", true);
        assert_dock_alignment(&mut visual, has_header);
    }
    // command-card 排在 default-header 之前，首屏仍应优先私有浮卡。
    navigate(&mut visual, View::Plugin("default-header".into()));
    assert_active(&mut visual, "default-header", "summary", true);
    click(&mut visual, "plugin-header-action:command-card:summary");
    draw(&mut visual);
    assert_active(&mut visual, "command-card", "summary", true);
    navigate(&mut visual, View::Command);
    assert_active(&mut visual, "command-card", "detail", true);
    navigate(&mut visual, View::Plugin("default-header".into()));
    assert_active(&mut visual, "command-card", "summary", true);
    navigate(&mut visual, own_view());
    let button_bounds = |visual: &mut VisualTestContext, label| {
        visual.update(|window, _| {
            texts(window)
                .into_iter()
                .rev()
                .find(|text| text.visible() && text.text() == label)
                .unwrap()
                .bounds()
        })
    };
    let wait_for_popover = |visual: &mut VisualTestContext, docked: Option<bool>| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while active(visual).map(|(_, _, docked)| docked) != docked {
            visual.run_until_parked();
            draw(visual);
            assert!(Instant::now() < deadline, "浮卡未切换到 {docked:?}");
            thread::sleep(Duration::from_millis(5));
        }
    };
    let wait_for_panel = |visual: &mut VisualTestContext, open, mode| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            visual.run_until_parked();
            draw(visual);
            let state = plugin_call(handle, visual, "plugin-card", "app.get_state", json!({}))
                .try_recv()
                .unwrap()
                .unwrap();
            let panel = &state["right_panel"];
            if panel["open"] == open {
                if open {
                    assert_eq!(panel["mode"], mode);
                }
                break;
            }
            assert!(Instant::now() < deadline, "成员面板未切换到 {open}");
            thread::sleep(Duration::from_millis(5));
        }
    };
    let panel_trigger = |visual: &mut VisualTestContext| {
        handle
            .read_with(visual, |view, _| {
                view.plugins.right_panel_triggers.borrow()[0]
            })
            .unwrap()
    };
    let quota_trigger = |visual: &mut VisualTestContext| {
        handle
            .read_with(visual, |view, _| view.plugins.popover_triggers.borrow()[0])
            .unwrap()
    };
    let quota = quota_trigger(&mut visual).center();
    if active(&mut visual).is_some() {
        visual.simulate_click(quota, Default::default());
        wait_for_popover(&mut visual, None);
    }
    visual.simulate_click(quota, Default::default());
    wait_for_popover(&mut visual, Some(true));
    assert_active(&mut visual, "plugin-card", "summary", true);
    for (width, mode) in [(threshold, "docked"), (px(900.), "overlay")] {
        resize(&mut visual, width);
        let trigger = panel_trigger(&mut visual);
        visual.simulate_click(trigger.center(), Default::default());
        wait_for_panel(&mut visual, true, mode);
        assert_eq!(active(&mut visual), None);
        let panel = visual.debug_bounds("plugin-right-panel").unwrap();
        let inset_trigger = panel_trigger(&mut visual);
        assert!(trigger.right() > panel.left());
        assert!(inset_trigger.right() <= panel.left());
        let header = visual.debug_bounds("plugin-main-header").unwrap();
        assert!(header.contains(&inset_trigger.center()));
        if mode == "docked" {
            assert_eq!(header.right() + px(1. + crate::ui::GAP), panel.left());
        }
        visual.simulate_click(inset_trigger.center(), Default::default());
        wait_for_panel(&mut visual, false, mode);
        assert_eq!(active(&mut visual), None);
    }

    let outside_window = point(px(-1.), px(-1.));
    for opens_popover in [true, false] {
        let trigger = panel_trigger(&mut visual);
        visual.simulate_click(trigger.center(), Default::default());
        wait_for_panel(&mut visual, true, "overlay");
        let panel = visual.debug_bounds("plugin-right-panel").unwrap();
        let button_bounds = |visual: &mut VisualTestContext| {
            if opens_popover {
                quota_trigger(visual)
            } else {
                button_bounds(visual, "普通操作")
            }
        };
        let button = button_bounds(&mut visual);
        assert!(button.right() <= panel.left());
        // macOS 的窗口激活可以在实际点击前后投递窗口之外的鼠标事件。
        visual.simulate_click(outside_window, Default::default());
        draw(&mut visual);
        assert_eq!(visual.debug_bounds("plugin-right-panel"), Some(panel));
        assert_eq!(button_bounds(&mut visual), button);
        visual.simulate_mouse_down(button.center(), MouseButton::Left, Default::default());
        draw(&mut visual);
        assert_eq!(visual.debug_bounds("plugin-right-panel"), Some(panel));
        assert_eq!(button_bounds(&mut visual), button);
        visual.simulate_mouse_up(button.center(), MouseButton::Left, Default::default());
        wait_for_panel(&mut visual, false, "overlay");
        if opens_popover {
            wait_for_popover(&mut visual, Some(false));
            draw(&mut visual);
            visual.simulate_click(outside_window, Default::default());
            draw(&mut visual);
            assert_active(&mut visual, "plugin-card", "summary", false);
            click(&mut visual, "close-plugin-popover");
            wait_for_popover(&mut visual, None);
        } else {
            wait_for_plugin_text(&mut visual, "普通顶栏动作已触发");
        }
    }
    let trigger = panel_trigger(&mut visual);
    visual.simulate_click(trigger.center(), Default::default());
    wait_for_panel(&mut visual, true, "overlay");
    visual.simulate_click(point(px(400.), px(100.)), Default::default());
    wait_for_panel(&mut visual, false, "overlay");
    assert_eq!(active(&mut visual), None);
    for (position, action) in [
        (quota_trigger(&mut visual).center(), "button"),
        (button_bounds(&mut visual, "浮卡容器").center(), "box"),
    ] {
        visual.simulate_click(position, Default::default());
        wait_for_popover(&mut visual, Some(false));
        wait_for_plugin_text(&mut visual, &format!("{action}:True"));
        assert_active(&mut visual, "plugin-card", "summary", false);
        assert!(!visual
            .debug_bounds("plugin-popover")
            .unwrap()
            .contains(&position));
        visual.simulate_mouse_down(position, MouseButton::Left, Default::default());
        assert_active(&mut visual, "plugin-card", "summary", false);
        visual.simulate_mouse_up(position, MouseButton::Left, Default::default());
        wait_for_popover(&mut visual, None);
    }
}

#[gpui_kit::test]
fn plugin_widget_pressure_preserves_hidden_text_attachments_and_mounted_fields(
    cx: &mut TestAppContext,
) {
    use super::{FileSource, Palette, PluginRenderer, PluginWidgets, Surface};
    use gpui_kit::{AppContext, Context, Entity, IntoElement, Render, Window};

    struct Fixture(Entity<TetherWindow>, PluginWidgets, bool);
    impl Render for Fixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |view, cx| {
                let count = if self.2 {
                    1
                } else {
                    super::RETAINED_EDITORS + 2
                };
                let fields = (0..count)
                    .map(|i| {
                        json!({
                            "kind":"textarea", "key":format!("field-{i}"), "value":"",
                            "action_id":"change", "allow_images":true, "emit_on_change":false
                        })
                    })
                    .collect::<Vec<_>>();
                let node =
                    serde_json::from_value(json!({"kind":"column","children":fields})).unwrap();
                PluginRenderer {
                    plugin: "fixture",
                    slot: Surface::Slot(PluginSlot::MainView),
                    fixed_main: false,
                    markdown_workspace: None,
                    file_source: FileSource::Focus,
                    thumbnails: &view.thumbnails,
                    console: &view.state,
                    right_panel_triggers: &view.plugins.right_panel_triggers,
                    popover_triggers: &view.plugins.popover_triggers,
                    header_tabs: None,
                    context_actions: &mut None,
                    shared_diffs: None,
                    widgets: &mut self.1,
                    window,
                    surface_background: Palette::current(cx).canvas_bg,
                    cx,
                    primary_foreground: None,
                    frame: Default::default(),
                    stretch_width: true,
                }
                .root(&node)
            })
        }
    }
    let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let image = runtime
        .stage_draft_image(b"image", "image/png", None)
        .unwrap();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(680.), px(500.)), |window, cx| {
        Fixture(
            cx.new(|cx| TetherWindow::loading(window, cx, View::Command, false)),
            PluginWidgets::default(),
            false,
        )
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    handle
        .update(&mut visual, |fixture, window, cx| {
            let fields = &mut fixture.1.textareas;
            fields["key/field-1"]
                .state
                .update(cx, |state, cx| state.set_value("未提交", window, cx));
            fields
                .get_mut("key/field-2")
                .unwrap()
                .attachments
                .push(image.clone());
            fixture.2 = true;
            cx.notify();
        })
        .unwrap();
    draw(&mut visual);
    handle
        .read_with(&visual, |fixture, cx| {
            let fields = &fixture.1.textareas;
            assert_eq!(fields.len(), 3);
            assert!(fields.contains_key("key/field-0"));
            assert_eq!(
                fields["key/field-1"].state.read(cx).value().as_ref(),
                "未提交"
            );
            assert!(Arc::ptr_eq(&fields["key/field-2"].attachments[0], &image));
        })
        .unwrap();
}

#[gpui_kit::test]
fn textarea_submits_and_syncs_plugin_values(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("textarea-test");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
id = "textarea-test"
name = "多行输入测试"
version = "1.0"
protocol_version = 3
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
target = "main_view"
icon = "file"
label = "多行输入"
sidebar_mode = "none"
"#,
    )
    .unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json
import sys

node = {"kind": "textarea", "key": "draft", "action_id": "edit", "value": "",
        "rows": 1, "max_rows": 2, "submit_on_enter": True, "emit_on_change": False}
actions = []

def render(event, **params):
    print(json.dumps({"event": event, "params": {"slot": "main_view", **params}}), flush=True)

for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "host.init":
        render("ui.render", root=node)
    if frame.get("event") == "ui.action":
        params = frame["params"]
        payload = params["payload"]
        actions.append({"action_id": params["action_id"], "payload": payload})
        with open("actions.json", "w", encoding="utf-8") as output:
            json.dump(actions, output)
        if payload.get("trigger") == "submit":
            if "revision" not in node:
                node.update(revision=1, action_id="edit-next")
                render("ui.render_patch", key="draft", node=node)
            else:
                node.update(value="@arch ", submit_on_enter=False)
                del node["emit_on_change"]
                render("ui.render", root=node)
    if frame.get("event") == "host.shutdown":
        break
"#,
    )
    .unwrap();

    let root = directory.path().to_path_buf();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    cx.executor().allow_parking();
    let startup = PluginWorker::start(runtime, None, move |runtime, _| {
        Ok(PluginHost::discover_in_with_settings(
            runtime,
            [&root],
            PluginSettingsStore::new(
                root.join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
        ))
    });
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        let mut view =
            TetherWindow::loading(window, cx, View::Plugin("textarea-test".into()), false);
        view.attach_plugins(startup, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let wait = |visual: &mut VisualTestContext,
                condition: &mut dyn FnMut(&mut VisualTestContext) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            visual.run_until_parked();
            draw(visual);
            if condition(visual) {
                break;
            }
            assert!(Instant::now() < deadline, "等待多行输入插件超时");
            thread::sleep(Duration::from_millis(5));
        }
    };
    let selector = "plugin-node:textarea";
    wait(&mut visual, &mut |visual| {
        visual.debug_bounds(selector).is_some()
    });
    let field = |visual: &mut VisualTestContext| {
        handle
            .read_with(visual, |view, cx| {
                let state = &view.plugins.cards["textarea-test"].widgets
                    [&super::Surface::Slot(PluginSlot::MainView)]
                    .textareas["key/draft"]
                    .state;
                (state.entity_id(), state.read(cx).value())
            })
            .unwrap()
    };
    let value = |visual: &mut VisualTestContext| field(visual).1;
    let editor = field(&mut visual).0;
    let actions = || -> Vec<serde_json::Value> {
        fs::read(plugin.join("actions.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    };

    click(&mut visual, selector);
    visual.simulate_input("draft");
    draw(&mut visual);
    let one_row = visual.debug_bounds(selector).unwrap().size.height;
    visual.simulate_keystrokes("shift-enter");
    draw(&mut visual);
    let two_rows = visual.debug_bounds(selector).unwrap().size.height;
    assert!(two_rows > one_row);
    visual.simulate_keystrokes("shift-enter shift-enter");
    draw(&mut visual);
    assert_eq!(visual.debug_bounds(selector).unwrap().size.height, two_rows);
    assert_eq!(value(&mut visual), "draft\n\n\n");
    visual.simulate_keystrokes("enter");
    wait(&mut visual, &mut |visual| value(visual).is_empty());
    assert_eq!(field(&mut visual).0, editor);
    let first = json!({"action_id":"edit", "payload":{"value":"draft\n\n\n", "trigger":"submit"}});
    assert_eq!(actions().as_slice(), std::slice::from_ref(&first));

    visual.simulate_input("second");
    let secondary_enter = visual.update(|_, cx| {
        if cx.platform_info().is_mac() {
            "cmd-enter"
        } else {
            "ctrl-enter"
        }
    });
    visual.simulate_keystrokes(secondary_enter);
    wait(&mut visual, &mut |visual| value(visual) == "@arch ");
    let second = json!({"action_id":"edit-next", "payload":{"value":"second", "trigger":"submit"}});
    assert_eq!(actions(), [first.clone(), second.clone()]);

    visual.simulate_keystrokes("enter");
    let draft = value(&mut visual);
    assert!(draft.contains('\n'));
    wait(&mut visual, &mut |_| actions().len() >= 3);
    let legacy = json!({"action_id":"edit-next", "payload":{"value": draft.as_str()}});
    assert_eq!(actions(), [first.clone(), second.clone(), legacy.clone()]);
    visual.simulate_keystrokes(secondary_enter);
    wait(&mut visual, &mut |_| actions().len() >= 4);
    assert_eq!(actions(), [first, second, legacy.clone(), legacy]);
}

#[gpui_kit::test]
fn textarea_preserves_edits_and_ime_across_delayed_plugin_echoes(cx: &mut TestAppContext) {
    use gpui_kit::{EntityInputHandler as _, Focusable as _};

    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("echo-test");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "echo-test"
name = "输入回声测试"
version = "1"
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
target = "main_view"
icon = "file"
label = "输入回声测试"
sidebar_mode = "none"
"#,
    )
    .unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json
import sys

draft = {"kind": "chat_composer", "key": "composer", "input_key": "draft",
         "action_id": "edit", "value": "", "revision": 0}
count = 0

def render(event, **params):
    print(json.dumps({"event": event, "params": {"slot": "main_view", **params}}), flush=True)

def receipt(value):
    return {"kind": "text", "key": "receipt", "value": f"{count} · {value}"}

for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    if event == "host.init":
        render("ui.render", root={"kind": "column", "children": [receipt("开始"), draft]})
    elif event == "ui.action":
        params = frame["params"]
        if params["action_id"] == "edit":
            count += 1
            render("ui.render_patch", key="receipt", node=receipt(params["payload"]["value"]))
        elif params["action_id"] == "render":
            draft.update(params["payload"])
            render("ui.render", root={"kind": "column", "children": [receipt(f"已渲染 [{draft['value']}]"), draft]})
    elif event == "host.shutdown":
        break
"#,
    )
    .unwrap();
    let handle = start_panel_fixture(
        cx,
        directory.path(),
        View::Plugin("echo-test".into()),
        px(900.),
    );
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "0 · 开始");
    let editor = handle
        .read_with(&visual, |view, _| {
            view.plugins.cards["echo-test"].widgets[&super::Surface::Slot(PluginSlot::MainView)]
                .textareas["key/draft"]
                .state
                .clone()
        })
        .unwrap();
    let render = |visual: &mut VisualTestContext, payload, receipt: &str| {
        handle
            .update(visual, |view, _, cx| {
                view.plugin_action(
                    "echo-test",
                    "render",
                    payload,
                    ("slot", Some(PluginSlot::MainView)),
                    |_| {},
                    cx,
                );
            })
            .unwrap();
        wait_for_plugin_text(visual, receipt);
    };
    let editor_state = |visual: &mut VisualTestContext| {
        editor.update_in(visual, |input, window, cx| {
            (
                input.value(),
                input.cursor(),
                input.marked_text_range(window, cx),
            )
        })
    };

    click(&mut visual, "plugin-node:textarea");
    visual.simulate_input("前");
    wait_for_plugin_text(&mut visual, "1 · 前");
    visual.simulate_input("言");
    wait_for_plugin_text(&mut visual, "2 · 前言");
    render(&mut visual, json!({"value": "前"}), "2 · 已渲染 [前]");
    assert_eq!(
        editor_state(&mut visual),
        ("前言".into(), "前言".len(), None)
    );

    editor.update_in(&mut visual, |input, window, cx| {
        input.set_selected_range("前".len().."前".len(), cx);
        input.replace_and_mark_text_in_range(None, "ni", None, window, cx);
    });
    let preedit = editor_state(&mut visual);
    assert_eq!(preedit.0, "前ni言");
    assert!(preedit.1 > 0);
    assert_eq!(preedit.2, Some(1..3));
    render(
        &mut visual,
        json!({"value": "前言", "placeholder": "继续输入", "rows": 2, "max_rows": 4}),
        "2 · 已渲染 [前言]",
    );
    assert_eq!(editor_state(&mut visual), preedit);
    editor.update_in(&mut visual, |input, window, cx| {
        assert!(input.focus_handle(cx).is_focused(window));
        input.replace_text_in_range(None, "你", window, cx);
    });
    wait_for_plugin_text(&mut visual, "3 · 前你言");
    assert_eq!(
        editor_state(&mut visual),
        ("前你言".into(), "前你".len(), None)
    );

    render(
        &mut visual,
        json!({"value": "插件新值"}),
        "3 · 已渲染 [插件新值]",
    );
    assert_eq!(editor_state(&mut visual).0, "插件新值");
    editor.update_in(&mut visual, |input, window, cx| {
        input.set_selected_range(0..input.text().len(), cx);
        input.replace_text_in_range(None, "恢复的草稿", window, cx);
    });
    wait_for_plugin_text(&mut visual, "4 · 恢复的草稿");
    editor.update_in(&mut visual, |input, window, cx| {
        input.replace_text_in_range(None, "多余的字", window, cx);
    });
    wait_for_plugin_text(&mut visual, "5 · 恢复的草稿多余的字");
    render(
        &mut visual,
        json!({"value": "恢复的草稿", "revision": 1}),
        "5 · 已渲染 [恢复的草稿]",
    );
    assert_eq!(
        editor_state(&mut visual),
        ("恢复的草稿".into(), "恢复的草稿".len(), None)
    );
    editor.update_in(&mut visual, |input, window, cx| {
        input.replace_text_in_range(None, "继续", window, cx);
    });
    wait_for_plugin_text(&mut visual, "6 · 恢复的草稿继续");
    render(
        &mut visual,
        json!({"value": "", "revision": 2}),
        "6 · 已渲染 []",
    );
    assert_eq!(editor_state(&mut visual), ("".into(), 0, None));
}

#[gpui_kit::test]
fn chat_composer_completes_the_focused_token_without_submitting(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    use gpui_kit::{EntityInputHandler as _, Focusable as _};

    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("completion-test");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "completion-test"
name = "补全测试"
version = "1"
entry = "python3 main.py"
slots = ["main_view", "right_panel"]
[entries.rail]
target = "main_view"
icon = "file"
label = "补全测试"
sidebar_mode = "none"
"#,
    )
    .unwrap();
    let tree = json!({"kind":"column", "children":[
        {"kind":"box", "min_height":132, "children":[
            {"kind":"text", "key":"receipt", "value":"未提交"}
        ]},
        {"kind":"chat_composer", "key":"composer", "input_key":"draft", "action_id":"edit", "value":"", "allow_images":true,
         "rows":3, "submit_on_enter":true, "emit_on_change":false,
         "completions":[{"trigger":"@", "items":[
             {"value":"alpha_file", "label":"源码", "avatar_seed":"member:lead",
              "avatar_shape":"squircle", "avatar_variant":"pixel"},
             {"value":"billing", "label":"Alpha Billing"},
             {"value":"report", "label":"报表", "detail":"Alpha Portal"},
             {"value":"orphan", "label":"其他"}
         ]}]}
    ]});
    fs::write(plugin.join("tree.json"), tree.to_string()).unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json, sys

def send(event, **params):
    print(json.dumps({"event": event, "params": params}), flush=True)

count = 0
for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    if event == "host.init":
        with open("tree.json", encoding="utf-8") as tree:
            send("ui.render", slot="main_view", root=json.load(tree))
        send("ui.render", slot="right_panel", root={"kind": "text", "value": "成员"})
    elif event == "ui.action":
        count += 1
        payload = frame["params"]["payload"]
        value = payload["value"].replace("\n", "↵")
        receipt = f"{count} · {payload.get('trigger')} · [{value}]"
        send("ui.render_patch", slot="main_view", key="receipt",
             node={"kind": "text", "key": "receipt", "value": receipt})
    elif event == "host.shutdown":
        break
"#,
    )
    .unwrap();
    let handle = start_panel_fixture(
        cx,
        directory.path(),
        View::Plugin("completion-test".into()),
        px(1000.),
    );
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(size(px(950.), px(600.)));
    wait_for_plugin_text(&mut visual, "未提交");
    let menu = "plugin-textarea-completions";
    assert!(visual.debug_bounds(menu).is_none());

    let editor = handle
        .read_with(&visual, |view, _| {
            view.plugins.cards["completion-test"].widgets
                [&super::Surface::Slot(PluginSlot::MainView)]
                .textareas["key/draft"]
                .state
                .clone()
        })
        .unwrap();
    let edit = |visual: &mut VisualTestContext, text: &str, selection| {
        editor.update_in(visual, |input, window, cx| {
            input.focus(window, cx);
            input.set_value(text.to_owned(), window, cx);
            input.set_selected_range(selection, cx);
        });
        draw(visual);
    };
    let value = |visual: &VisualTestContext| editor.read_with(visual, |input, _| input.value());

    // 群聊空态快捷 @ 只改声明值，不递增 revision。下一次输入应紧跟成员名。
    let mention = "@执行者 ";
    use base64::Engine as _;
    let drafts = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let draft = drafts
        .stage_draft_image(
            &base64::engine::general_purpose::STANDARD
                .decode(TEST_PNG)
                .unwrap(),
            "image/png",
            Some("mention.png".into()),
        )
        .unwrap();
    let image = draft.path.clone();
    handle
        .update(&mut visual, |view, window, cx| {
            editor.update(cx, |state, cx| state.focus(window, cx));
            let card = view.plugins.cards.get_mut("completion-test").unwrap();
            card.widgets
                .get_mut(&super::Surface::Slot(PluginSlot::MainView))
                .unwrap()
                .textareas
                .get_mut("key/draft")
                .unwrap()
                .attachments
                .push(draft);
            let root = Arc::make_mut(&mut card.snapshot)
                .views
                .get_mut(&PluginSlot::MainView)
                .unwrap();
            let mut composer = tree["children"][1].clone();
            composer["value"] = json!(mention);
            assert!(root.patch_by_key("composer", serde_json::from_value(composer).unwrap()));
            cx.notify();
        })
        .unwrap();
    draw(&mut visual);
    assert_eq!(
        editor.read_with(&visual, |field, _| field.cursor()),
        mention.len()
    );
    visual.simulate_input("继续");
    assert_eq!(value(&visual), "@执行者 继续");
    assert!(visual.debug_bounds("plugin-attachment:0").is_some());
    handle
        .update(&mut visual, |view, _, cx| {
            let field = view
                .plugins
                .widgets_mut(
                    "completion-test",
                    super::Surface::Slot(PluginSlot::MainView),
                )
                .unwrap()
                .textareas
                .get_mut("key/draft")
                .unwrap();
            assert_eq!(field.attachments.pop().unwrap().path, image);
            cx.notify();
        })
        .unwrap();

    let joined = "前言@APa";
    edit(&mut visual, joined, joined.len()..joined.len());
    assert!(visual.debug_bounds(menu).is_none());

    let prefix = "前言 @APa".len();
    edit(&mut visual, "前言 @APaTAIL\n原后缀", prefix..prefix);
    let popup = visual.debug_bounds(menu).unwrap();
    let input = visual.debug_bounds("plugin-node:textarea").unwrap();
    assert!(popup.top() >= px(0.) && popup.bottom() <= input.top());
    for row in [
        "plugin-completion:alpha_file",
        "plugin-completion:billing",
        "plugin-completion:report",
    ] {
        assert!(visual.debug_bounds(row).is_some());
    }
    assert!(visual.debug_bounds("plugin-completion:orphan").is_none());
    let avatar = visual.debug_bounds("completion-avatar").unwrap();
    assert_eq!(avatar.size, size(px(22.), px(22.)));
    assert_eq!(visual.debug_bounds("avatar-generated"), Some(avatar));
    assert!(visual
        .debug_bounds("plugin-completion:alpha_file")
        .unwrap()
        .contains(&avatar.center()));
    wait_for_plugin_text(&mut visual, "Alpha Portal");
    visual.simulate_keystrokes("down down up enter");
    draw(&mut visual);
    assert_eq!(value(&visual), "前言 @billing\n原后缀");
    assert!(visual.debug_bounds(menu).is_none());

    let line = "上一行\n@APa";
    edit(&mut visual, line, (line.len() - 2)..line.len());
    assert!(visual.debug_bounds(menu).is_none());
    visual.simulate_keystrokes("right");
    draw(&mut visual);
    assert!(visual.debug_bounds(menu).is_some());

    plugin_call(
        handle,
        &mut visual,
        "completion-test",
        "ui.set_right_panel",
        json!({"open":true,"mode":"overlay"}),
    )
    .try_recv()
    .unwrap()
    .unwrap();
    wait_for_plugin_text(&mut visual, "成员");
    visual.simulate_keystrokes("escape");
    draw(&mut visual);
    assert!(visual.debug_bounds(menu).is_none());
    assert!(visual.debug_bounds("plugin-right-panel").is_some());
    assert_eq!(value(&visual), line);
    visual.simulate_keystrokes("escape");
    draw(&mut visual);
    assert!(visual.debug_bounds(menu).is_none());
    assert!(visual.debug_bounds("plugin-right-panel").is_none());

    visual.simulate_keystrokes("backspace");
    draw(&mut visual);
    assert!(visual.debug_bounds(menu).is_some());
    visual.simulate_keystrokes("tab");
    draw(&mut visual);
    assert_eq!(value(&visual), "上一行\n@alpha_file ");
    assert!(visual.debug_bounds(menu).is_none());

    let composing = "输入 @";
    edit(&mut visual, composing, composing.len()..composing.len());
    assert!(visual.debug_bounds(menu).is_some());
    editor.update_in(&mut visual, |input, window, cx| {
        input.replace_and_mark_text_in_range(None, "APa", None, window, cx);
    });
    draw(&mut visual);
    assert!(visual.debug_bounds(menu).is_none());
    editor.update_in(&mut visual, |input, window, cx| {
        input.unmark_text(window, cx)
    });
    click(&mut visual, "plugin-completion:report");
    draw(&mut visual);
    assert_eq!(value(&visual), "输入 @report ");
    assert!(visual.debug_bounds(menu).is_none());
    visual.update(|window, cx| assert!(editor.read(cx).focus_handle(cx).is_focused(window)));
    visual.simulate_keystrokes("enter");
    wait_for_plugin_text(&mut visual, "1 · submit · [输入 @report ]");
}

struct SettingsRunner;

impl AgentRunner for SettingsRunner {
    fn id(&self) -> &'static str {
        "settings-runner"
    }

    fn detect(&self) -> RunnerInfo {
        serde_json::from_value(json!({
            "id": self.id(), "display_name": "动态执行器", "available": false, "detected_models": []
        }))
        .unwrap()
    }

    fn run(
        &self,
        _: RunnerRequest,
        _: &CancellationToken,
        _: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        unreachable!("托管设置无需启动执行器")
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}

#[gpui_kit::test]
fn session_tags_render_compactly_show_tooltips_and_dispatch_actions(cx: &mut TestAppContext) {
    use tether_core::{Session, SessionOrigin, SessionStatus, Workspace};

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().to_owned();
    let plugin = root.join("session-tags");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
id = "session-tags"
name = "会话标签测试"
version = "1.0"
protocol_version = 3
entry = "python3 main.py"
[entries]
session_tags = true
"#,
    )
    .unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json, sys
for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    if event == "host.init":
        tags = []
        for session in frame["params"]["snapshot"]["sessions"]:
            if session["title"] == "图标会话":
                item = dict(id="icon", label="图标标签", icon="message-square-code", tone="info",
                            tooltip="显式悬停提示", action_id="open", payload={"target": "group"})
            else:
                item = dict(id="text", label="很长的备用文字标签" * 5, icon="unknown")
            tags.append(dict(session_id=session["id"], item=item))
        print(json.dumps(dict(id=1, method="ui.set_session_tags", params={"tags": tags})), flush=True)
    elif event == "ui.action":
        with open("action.json", "w") as log:
            json.dump(frame["params"], log)
    elif event == "host.shutdown":
        break
"#,
    )
    .unwrap();

    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "项目".into(),
            path: root.clone(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    for (id, title) in [("selected", "当前会话"), ("tagged", "图标会话")] {
        store
            .create_session(&Session {
                id: id.into(),
                title: title.into(),
                workspace_id: "work".into(),
                runner_id: "settings-runner".into(),
                owner_plugin: None,
                origin: SessionOrigin::Local,
                title_customized: false,
                has_bot_prompt: false,
                external_session_id: None,
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                status: SessionStatus::Completed,
                created_at_ms: 0,
                updated_at_ms: 0,
                last_attention_at_ms: None,
                unread: false,
            })
            .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    cx.executor().allow_parking();
    let startup = PluginWorker::start(runtime.clone(), None, move |runtime, _| {
        Ok(PluginHost::discover_in_with_settings(
            runtime,
            [&root],
            PluginSettingsStore::new(
                root.join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
        ))
    });
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.select(&runtime, "selected").unwrap();
        view.runtime = Some(runtime);
        view.draft("selected", window, cx);
        view.attach_plugins(startup, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let icon_selector = "session-tag:tagged:session-tags:icon";
    let text_selector = "session-tag:selected:session-tags:text";
    let deadline = Instant::now() + Duration::from_secs(5);
    let icon = loop {
        visual.run_until_parked();
        draw(&mut visual);
        if let Some(bounds) = visual.debug_bounds(icon_selector) {
            break bounds;
        }
        assert!(Instant::now() < deadline, "未渲染插件会话标签");
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(icon.size, size(px(19.), px(19.)));
    let text_tag = visual.debug_bounds(text_selector).unwrap();
    assert!(text_tag.size.width <= px(84.));
    let title = visual.debug_bounds("session-title:tagged").unwrap();
    assert!(title.right() <= icon.left() && title.size.width > icon.size.width);
    visual.update(|window, _| {
        assert!(!texts(window).iter().any(|text| text.text() == "图标标签"));
    });
    for (bounds, expected) in [
        (icon, "显式悬停提示".into()),
        (text_tag, "很长的备用文字标签".repeat(5)),
    ] {
        visual.simulate_mouse_move(bounds.center(), None, Default::default());
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_secs(1));
        draw(&mut visual);
        visual.update(|window, _| {
            assert!(
                texts(window).iter().any(|text| text.visible()
                    && text.text() == expected
                    && text
                        .path()
                        .iter()
                        .any(|id| id.to_string() == "tooltip-popup")),
                "未找到悬停提示 {expected}"
            );
        });
    }
    visual.simulate_click(icon.center(), Default::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    let action: serde_json::Value = loop {
        visual.run_until_parked();
        if let Some(action) = fs::read(plugin.join("action.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        {
            break action;
        }
        assert!(Instant::now() < deadline, "未派发插件会话标签动作");
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(
        action,
        json!({
            "action_id": "open", "source": "session_tag", "origin": "desktop", "slot": null, "payload": {"target": "group"}
        })
    );
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.state.active().unwrap().session.id, "selected");
        })
        .unwrap();
}

#[gpui_kit::test]
fn managed_settings_save_typed_values_and_clear_a_masked_secret(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("managed");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
id = "managed"
name = "托管设置测试"
version = "1.0"
protocol_version = 3
entry = "python3 main.py"
slots = ["settings_section"]
settings_section_position = "top"
[[settings]]
kind = "number"
key = "threshold"
label = "阈值"
default = 80
min = 10
max = 100
[[settings]]
kind = "boolean"
key = "enabled"
label = "显示状态"
default = true
[[settings]]
kind = "text"
key = "token"
label = "密钥"
secret = true
[[settings]]
kind = "runner"
key = "runner"
label = "执行器"
required = true
[[settings]]
kind = "workspace"
key = "workspace"
label = "工作区"
required = true
"#,
    )
    .unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json
import sys

for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "host.shutdown":
        break
    if frame.get("event") in ("host.init", "settings.updated"):
        settings = frame["params"]["settings"]
        settings["token"] = ("token" in settings)
        if frame["event"] == "settings.updated":
            with open("received.json", "w", encoding="utf-8") as output:
                json.dump(settings, output)
        print(json.dumps({"event": "ui.render", "params": {"slot": "settings_section",
                          "root": {"kind": "text", "value": "插件自定义设置"}}}), flush=True)
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let work = directory.path().join("动态工作区");
    fs::create_dir(&work).unwrap();
    let workspace = runtime.add_workspace(&work, AccessMode::ReadOnly).unwrap();
    runtime.register_runner(Arc::new(SettingsRunner));
    runtime.detect_runners();

    let secrets = Arc::new(MemorySecretStore::default());
    secrets
        .set("plugin:managed:token", "sample-private-value")
        .unwrap();
    let root = directory.path().to_path_buf();
    let worker_secrets = secrets.clone();
    cx.executor().allow_parking();
    let startup = PluginWorker::start(runtime.clone(), None, move |runtime, _| {
        Ok(PluginHost::discover_in_with_settings(
            runtime,
            [&root],
            PluginSettingsStore::new(root.join("settings.json"), worker_secrets.clone()),
        ))
    });
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1020.), px(820.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Settings, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.runners = runtime.runners();
        view.attach_plugins(startup, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let wait = |visual: &mut VisualTestContext,
                condition: &mut dyn FnMut(&mut VisualTestContext) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            visual.run_until_parked();
            draw(visual);
            if condition(visual) {
                break;
            }
            assert!(Instant::now() < deadline, "等待插件设置超时");
            thread::sleep(Duration::from_millis(5));
        }
    };
    wait(&mut visual, &mut |visual| {
        handle
            .read_with(visual, |view, _| view.plugins.cards.contains_key("managed"))
            .unwrap()
    });
    plugin_call(
        handle,
        &mut visual,
        "managed",
        "app.navigate",
        json!({"view":"settings","plugin_id":"managed"}),
    )
    .try_recv()
    .unwrap()
    .unwrap();
    wait(&mut visual, &mut |visual| {
        visual
            .debug_bounds("plugin-setting-clear:managed:token")
            .is_some()
    });
    handle
        .update(&mut visual, |view, _, cx| {
            let form = &view.plugins.cards["managed"].settings;
            let (_, SettingsInput::Line(input)) = &form.inputs["token"] else {
                panic!("应使用单行密码框")
            };
            assert!(input.read(cx).presentation().is_masked());
            assert!(input.read(cx).value().is_empty());
        })
        .unwrap();
    assert!(visual.update(|window, _| texts(window)
        .iter()
        .all(|text| !text.text().contains("sample-private-value"))));

    let menu_choice = |visual: &mut VisualTestContext, label: &str| {
        draw(visual);
        let target = visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some(label))
                .unwrap_or_else(|| panic!("菜单缺少 {label}"))
                .bounds()
                .center()
        });
        visual.simulate_click(target, Default::default());
    };
    click(&mut visual, "plugin-setting:managed:runner:select");
    menu_choice(&mut visual, "动态执行器");
    click(&mut visual, "plugin-setting:managed:workspace:select");
    menu_choice(&mut visual, "动态工作区");
    draw(&mut visual);
    let toggle = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| {
                item.visible() && item.label() == Some("显示状态") && item.checked() == Some(true)
            })
            .unwrap()
            .bounds()
            .center()
    });
    visual.simulate_click(toggle, Default::default());
    let set_threshold = |visual: &mut VisualTestContext, value: &'static str| {
        handle
            .update(visual, |view, window, cx| {
                let (_, SettingsInput::Line(input)) =
                    &view.plugins.cards["managed"].settings.inputs["threshold"]
                else {
                    panic!("应使用单行数字输入")
                };
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            })
            .unwrap();
    };
    set_threshold(&mut visual, "101");
    click(&mut visual, "plugin-settings-save:managed");
    wait(&mut visual, &mut |visual| {
        visual.update(|window, _| {
            texts(window)
                .iter()
                .any(|text| text.text().contains("threshold 的值无效"))
        })
    });
    assert!(!plugin.join("received.json").exists());
    set_threshold(&mut visual, "65");
    click(&mut visual, "plugin-settings-save:managed");
    let received = || {
        fs::read(plugin.join("received.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    };
    wait(&mut visual, &mut |_| {
        received().is_some_and(|values| values["threshold"] == json!(65.0))
    });
    let values = received().unwrap();
    assert_eq!(values["enabled"], false);
    assert_eq!(values["runner"], "settings-runner");
    assert_eq!(values["workspace"], workspace.id);
    assert_eq!(values["token"], true);

    wait(&mut visual, &mut |visual| {
        handle
            .update(visual, |view, _, _| {
                view.plugins.cards["managed"]
                    .snapshot
                    .settings_values
                    .get("threshold")
                    == Some(&json!(65.0))
            })
            .unwrap()
    });
    click(&mut visual, "plugin-setting-clear:managed:token");
    wait(&mut visual, &mut |visual| {
        received().is_some_and(|values| values["token"] == false)
            && visual
                .debug_bounds("plugin-setting-clear:managed:token")
                .is_none()
    });
    assert_eq!(secrets.get("plugin:managed:token").unwrap(), None);
    assert!(visual.update(|window, _| texts(window)
        .iter()
        .any(|text| text.text() == "插件自定义设置")));
}

#[gpui_kit::test]
fn plugin_rail_selects_main_view_and_each_sidebar_mode(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for mode in ["plugin", "sessions", "none"] {
        let plugin = dir.path().join(mode);
        fs::create_dir(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            format!(
                r#"
protocol_version = 3
id = "{mode}-test"
name = "侧栏测试"
version = "1"
entry = "python3 main.py"
slots = ["left_sidebar","main_view"]
[entries.rail]
icon = "blocks"
label = "{mode}"
target = "main_view"
sidebar_mode = "{mode}"
"#
            ),
        )
        .unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime,
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    assert!(
        host.discovery_issues().is_empty(),
        "{:?}",
        host.discovery_issues()
    );
    let mut plugins = BTreeMap::new();
    for mut snapshot in host.list_plugins() {
        snapshot.state = PluginState::Running;
        snapshot.views.insert(
            PluginSlot::LeftSidebar,
            serde_json::from_value(json!({"kind":"text","value":"侧栏正文"})).unwrap(),
        );
        snapshot.views.insert(PluginSlot::MainView,serde_json::from_value(json!({
            "kind":"scroll","max_height":320,"children":[{"kind":"collapsible","key":"details","default_open":true,"title":"详情","children":[
                {"kind":"list","items":[{"id":"item","title":"第一项","selected":true,"badge":"3"}]},
                {"kind":"textarea","value":"多行文字","label":"输入","action_id":"change","rows":3}
            ]}]
        })).unwrap());
        plugins.insert(snapshot.manifest.id.clone(), Arc::new(snapshot));
    }
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(980.), px(600.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.rail_order = crate::ui::parse_rail_order("command,plugin:plugin-test,bot_web,plugins");
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let slots = [
        "rail-slot:0",
        "rail-slot:1",
        "rail-slot:2",
        "rail-slot:3",
        "rail-slot:4",
        "rail-slot:5",
        "rail-slot:6",
    ];
    let assert_slots = |visual: &mut VisualTestContext, items: &[&'static str]| {
        draw(visual);
        for (slot, &item) in slots.into_iter().zip(items) {
            let bounds = visual.debug_bounds(slot).unwrap();
            assert_eq!(bounds.size, size(px(32.), px(32.)));
            assert_eq!(visual.debug_bounds(item), Some(bounds));
        }
        assert!(visual.debug_bounds(slots[items.len()]).is_none());
    };
    let command = "rail-item:command";
    let bot = "rail-item:bot_web";
    let management = "rail-item:plugins";
    let plugin = "plugin-rail:plugin-test";
    let none = "plugin-rail:none-test";
    let sessions = "plugin-rail:sessions-test";
    assert_slots(&mut visual, &[command, bot, management]);
    assert!(visual.debug_bounds(plugin).is_none());

    let sync = |visual: &mut VisualTestContext, scan, plugins| {
        handle
            .update(visual, |view, window, cx| {
                view.sync_plugin_catalog(
                    PluginCatalog {
                        scan,
                        plugins,
                        ..Default::default()
                    },
                    window,
                    cx,
                );
            })
            .unwrap();
    };
    let mut disabled = plugins.clone();
    Arc::make_mut(disabled.get_mut("plugin-test").unwrap()).enabled = false;
    sync(&mut visual, 1, disabled);
    assert_slots(&mut visual, &[command, bot, management, none, sessions]);
    assert!(visual.debug_bounds(plugin).is_none());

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
    let from = visual.debug_bounds(sessions).unwrap().center();
    let target = visual.debug_bounds(bot).unwrap().center();
    drag(&mut visual, from, target);
    assert_slots(&mut visual, &[command, sessions, bot, management, none]);

    sync(&mut visual, 2, plugins);
    assert_slots(
        &mut visual,
        &[command, plugin, sessions, bot, management, none],
    );
    let from = visual.debug_bounds(command).unwrap().center();
    let target = visual.debug_bounds(sessions).unwrap().center();
    drag(&mut visual, from, target);
    let reordered = [plugin, sessions, command, bot, management, none];
    assert_slots(&mut visual, &reordered);
    let settings = visual.debug_bounds("rail-item:settings").unwrap();
    let last = visual.debug_bounds(none).unwrap();
    let gap = point(last.center().x, last.top() - px(5.));
    for target in [settings.center(), gap, last.center()] {
        drag(&mut visual, last.center(), target);
        assert_slots(&mut visual, &reordered);
        assert_eq!(visual.debug_bounds("rail-item:settings"), Some(settings));
        handle
            .read_with(&visual, |view, _| assert_eq!(view.view, View::Command))
            .unwrap();
    }

    for (selector, sidebar, main_left) in [
        (
            "plugin-rail:plugin-test",
            true,
            crate::ui::RAIL_WIDTH + crate::ui::SIDEBAR_WIDTH,
        ),
        (
            "plugin-rail:sessions-test",
            false,
            crate::ui::RAIL_WIDTH + crate::ui::SIDEBAR_WIDTH,
        ),
        ("plugin-rail:none-test", false, crate::ui::RAIL_WIDTH),
    ] {
        click(&mut visual, selector);
        draw(&mut visual);
        let island = visual.debug_bounds("main-island").unwrap();
        assert_eq!(island.left(), px(main_left));
        assert_eq!(
            visual.debug_bounds("plugin-main-view").unwrap().left(),
            island.left() + px(1.)
        );
        assert!(visual.debug_bounds("plugin-main-scroll").is_some());
        assert_eq!(
            visual.debug_bounds("plugin-left-sidebar").is_some(),
            sidebar
        );
        if sidebar {
            assert_eq!(
                visual
                    .debug_bounds("plugin-left-sidebar")
                    .unwrap()
                    .size
                    .width,
                px(236. - 2.)
            );
        }
        for node in [
            "plugin-node:list",
            "plugin-node:scroll",
            "plugin-node:collapsible",
            "plugin-node:textarea",
        ] {
            assert!(visual.debug_bounds(node).is_some(), "{node}");
        }
    }
}

#[gpui_kit::test]
fn fixed_main_view_grows_the_inner_scroll_and_follows_the_bottom(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("fixed-layout");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "fixed-layout"
name = "固定主区"
version = "1"
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
icon = "blocks"
label = "固定主区"
target = "main_view"
sidebar_mode = "none"
main_layout = "fixed"
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime,
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    assert!(host.discovery_issues().is_empty());
    let mut snapshot = host.snapshot("fixed-layout").unwrap();
    snapshot.state = PluginState::Running;
    let catalog = |rows, restart_count| {
        let mut snapshot = snapshot.clone();
        snapshot.restart_count = restart_count;
        let children: Vec<_> = (0..rows)
            .map(|row| {
                json!({
                    "kind": "box", "min_height": 30,
                    "children": [{"kind": "text", "value": format!("条目 {row}")}]
                })
            })
            .collect();
        snapshot.views.insert(
            PluginSlot::MainView,
            serde_json::from_value(json!({
                "kind": "column", "grow": true,
                "children": [
                    {"kind": "scroll", "key": "items", "grow": true, "stick_to_bottom": true, "children": children},
                    {"kind": "textarea", "rows": 1, "action_id": "note", "placeholder": "备注", "value": ""}
                ]
            }))
            .unwrap(),
        );
        PluginCatalog {
            scan: 1,
            plugins: BTreeMap::from([("fixed-layout".into(), Arc::new(snapshot))]),
            ..Default::default()
        }
    };
    cx.update(gpui_kit::init);
    let window = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        let mut view =
            TetherWindow::loading(window, cx, View::Plugin("fixed-layout".into()), false);
        view.sync_plugin_catalog(catalog(40, 0), window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    draw(&mut visual);
    let viewport = visual.debug_bounds("plugin-main-fixed").unwrap();
    assert_eq!(viewport.bottom(), px(600. - crate::ui::GAP - 1.));
    let bounds = visual.debug_bounds("plugin-node:scroll").unwrap();
    let input = visual.debug_bounds("plugin-node:textarea").unwrap();
    assert!(bounds.size.height > px(400.));
    assert!(bounds.bottom() <= input.top());
    assert!(input.bottom() <= viewport.bottom());
    assert!(input.bottom() >= viewport.bottom() - px(20.));
    assert!(visual.debug_bounds("plugin-main-scroll").is_none());

    let active_scroll = |visual: &mut VisualTestContext| {
        window
            .update(visual, |view, _, _| {
                let widgets = &view.plugins.cards["fixed-layout"].widgets;
                widgets[&super::Surface::Slot(PluginSlot::MainView)].scrolls["key/items"]
                    .timeline_scroll
                    .clone()
            })
            .unwrap()
    };
    let scroll = active_scroll(&mut visual);
    assert!(scroll.max_offset().y > px(300.));
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    let update = |visual: &mut VisualTestContext, rows, restart_count| {
        window
            .update(visual, |view, window, cx| {
                view.sync_plugin_catalog(catalog(rows, restart_count), window, cx)
            })
            .unwrap();
        draw(visual);
    };
    let wheel = |visual: &mut VisualTestContext, delta| {
        visual.simulate_event(ScrollEvent {
            position: bounds.center(),
            delta: ScrollDelta::Pixels(point(px(0.), delta)),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: Default::default(),
        });
        draw(visual);
    };

    let old_bottom = scroll.offset().y;
    update(&mut visual, 44, 0);
    assert!(scroll.offset().y < old_bottom);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);

    let latest = scroll.offset().y;
    wheel(&mut visual, px(8.));
    assert!(scroll.offset().y > latest);
    wheel(&mut visual, px(112.));
    let browsing_offset = scroll.offset().y;
    assert!(browsing_offset > -scroll.max_offset().y + px(24.));
    update(&mut visual, 48, 0);
    assert_eq!(scroll.offset().y, browsing_offset);

    wheel(
        &mut visual,
        -(scroll.max_offset().y + browsing_offset - px(12.)),
    );
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    update(&mut visual, 50, 0);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);

    wheel(&mut visual, px(120.));
    update(&mut visual, 44, 0);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    update(&mut visual, 50, 0);
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);

    wheel(&mut visual, px(120.));
    let stopped_offset = scroll.offset().y;
    update(&mut visual, 50, 1);
    let restarted = active_scroll(&mut visual);
    assert_eq!(restarted.offset().y, -restarted.max_offset().y);
    assert_eq!(scroll.offset().y, stopped_offset);
}

#[gpui_kit::test]
fn fixed_main_view_can_hide_host_header_and_fill_a_centered_max_width_box(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("custom-layout");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "custom-layout"
name = "固定主区"
version = "1"
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
icon = "blocks"
label = "固定主区"
target = "main_view"
sidebar_mode = "none"
main_layout = "fixed"
hide_host_header = true
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime,
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    assert!(host.discovery_issues().is_empty());
    let mut snapshot = host.snapshot("custom-layout").unwrap();
    snapshot.state = PluginState::Running;
    snapshot.views.insert(
        PluginSlot::MainView,
        serde_json::from_value(json!({
            "kind":"box", "align":"center", "grow":true, "children":[
                {"kind":"icon", "name":"blocks"},
                {"kind":"box", "max_width":720, "grow":true, "justify":"end", "children":[
                    {"kind":"textarea", "rows":1, "action_id":"write", "value":""}
                ]}
            ]
        }))
        .unwrap(),
    );
    let catalog = |hidden| {
        let mut snapshot = snapshot.clone();
        snapshot
            .manifest
            .entries
            .rail
            .as_mut()
            .unwrap()
            .hide_host_header = hidden;
        PluginCatalog {
            scan: 1,
            plugins: BTreeMap::from([("custom-layout".into(), Arc::new(snapshot))]),
            ..Default::default()
        }
    };
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1000.), px(600.)), |window, cx| {
        let mut view =
            TetherWindow::loading(window, cx, View::Plugin("custom-layout".into()), false);
        view.sync_plugin_catalog(catalog(Some(true)), window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let assert_width = |visual: &mut VisualTestContext, expected| {
        draw(visual);
        let viewport = visual.debug_bounds("plugin-main-fixed").unwrap();
        let editor = visual.debug_bounds("plugin-node:textarea").unwrap();
        assert_eq!(editor.size.width, px(expected));
        assert_eq!(editor.center().x, viewport.center().x);
    };
    assert_width(&mut visual, 720.);
    let main = visual.debug_bounds("plugin-main-view").unwrap();
    assert!(visual.debug_bounds("plugin-main-header").is_none());
    assert_eq!(visual.debug_bounds("plugin-main-fixed"), Some(main));
    assert_eq!(
        visual.debug_bounds("plugin-node:icon").unwrap().top(),
        main.top()
    );
    assert_eq!(
        visual
            .debug_bounds("plugin-node:textarea")
            .unwrap()
            .bottom(),
        main.bottom()
    );

    visual.simulate_resize(size(px(650.), px(600.)));
    visual.run_until_parked();
    let content_width = 650. - crate::ui::RAIL_WIDTH - crate::ui::GAP - 2.;
    assert_width(&mut visual, content_width);
    for hide_header in [Some(false), None] {
        handle
            .update(&mut visual, |view, window, cx| {
                view.sync_plugin_catalog(catalog(hide_header), window, cx);
            })
            .unwrap();
        assert_width(&mut visual, content_width - 24.);
        let header = visual.debug_bounds("plugin-main-header").unwrap();
        assert_eq!(header.size.height, px(crate::ui::CHROME_TOP));
        assert_eq!(
            visual.debug_bounds("plugin-node:icon").unwrap().top(),
            header.bottom() + px(12.)
        );
        assert_eq!(
            visual
                .debug_bounds("plugin-node:textarea")
                .unwrap()
                .bottom(),
            main.bottom() - px(12.)
        );
    }
}

#[gpui_kit::test]
fn plugin_dialog_returns_typed_form_values_and_clears_overlay(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Command, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let request = |visual: &mut VisualTestContext, method: &str, params| {
        plugin_call(handle, visual, "sample", method, params)
    };
    request(&mut visual, "app.navigate", json!({"view":"settings"}))
        .try_recv()
        .unwrap()
        .unwrap();
    assert_eq!(
        request(&mut visual, "app.get_state", json!({}))
            .try_recv()
            .unwrap()
            .unwrap()["active_view"],
        "settings"
    );
    let spec = json!({"title":"确认参数","fields":[{"key":"count","kind":"number","label":"数量","default":12},{"key":"notes","kind":"textarea","label":"备注","default":"文本"}]});
    let mut response = request(&mut visual, "ui.show_dialog", spec.clone());
    draw(&mut visual);
    let dialog = visual.debug_bounds("plugin-dialog").unwrap();
    assert_eq!(dialog.center(), point(px(450.), px(300.)));
    assert!(handle
        .read_with(&visual, |v, _| v.open_overlays.contains("plugin-dialog"))
        .unwrap());
    click(&mut visual, "plugin-dialog-submit");
    assert_eq!(
        response.try_recv().unwrap().unwrap(),
        json!({"submitted":true,"values":{"count":12.0,"notes":"文本"}})
    );
    let mut response = request(&mut visual, "ui.show_dialog", spec);
    click(&mut visual, "plugin-dialog-cancel");
    assert_eq!(
        response.try_recv().unwrap().unwrap(),
        json!({"submitted":false,"values":{}})
    );
    assert!(!handle
        .read_with(&visual, |v, _| v.open_overlays.contains("plugin-dialog"))
        .unwrap());

    visual.update(|_, cx| cx.set_reduce_motion(false));
    let mut response = request(
        &mut visual,
        "ui.show_dialog",
        json!({"title":"带动效的弹窗"}),
    );
    draw(&mut visual);
    visual.executor().advance_clock(Duration::from_millis(240));
    draw(&mut visual);
    click(&mut visual, "plugin-dialog-cancel");
    assert_eq!(response.try_recv().unwrap().unwrap()["submitted"], false);
    assert!(handle
        .read_with(&visual, |view, _| view.plugin_webview_occluded())
        .unwrap());
    assert!(visual.debug_bounds("plugin-dialog").is_some());
    visual.executor().advance_clock(Duration::from_millis(240));
    draw(&mut visual);
    assert!(!handle
        .read_with(&visual, |view, _| view.plugin_webview_occluded())
        .unwrap());
    assert!(visual.debug_bounds("plugin-dialog").is_none());
}

#[gpui_kit::test]
fn plugin_modal_routes_slot_updates_and_closes_in_overlay_order(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("modal-test");
    let denied_dir = dir.path().join("modal-denied");
    for (path, id, slots) in [
        (&plugin_dir, "modal-test", "[\"modal\"]"),
        (&denied_dir, "modal-denied", "[]"),
    ] {
        fs::create_dir(path).unwrap();
        fs::write(
            path.join("plugin.toml"),
            format!(
                "protocol_version = 3\nid = \"{id}\"\nname = \"弹窗测试\"\nversion = \"1\"\nentry = \"python3 main.py\"\nslots = {slots}\n"
            ),
        )
        .unwrap();
    }
    fs::write(
        plugin_dir.join("main.py"),
        r#"
import json, sys

def send(id, method, params):
    print(json.dumps({"id": id, "method": method, "params": params}), flush=True)

for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "host.init":
        send("render", "ui.render", {"slot": "modal", "root": {
            "kind": "column", "children": [
                {"kind": "text", "key": "status", "value": "等待槽位"},
                {"kind": "select", "action_id": "choice", "placeholder": "选择内容",
                 "options": [{"label": "选项一", "value": "one"}]},
                {"kind": "box", "height": 540, "children": []},
                {"kind": "text", "value": "底部内容"}
            ]
        }})
    elif frame.get("id") == "render" and frame.get("ok"):
        send("open", "ui.set_modal", {"open": True, "title": "插件内容", "size": "lg"})
    elif frame.get("event") == "ui.slot_state" and frame["params"]["slot"] == "modal":
        visible = frame["params"]["visible"]
        with open("visibility.log", "a") as log:
            log.write("open\n" if visible else "close\n")
        if visible:
            send("patch", "ui.render_patch", {"slot": "modal", "key": "status",
                "node": {"kind": "text", "key": "status", "value": "已同步槽位"}})
    elif frame.get("event") == "host.shutdown":
        break
"#,
    )
    .unwrap();
    fs::write(
        denied_dir.join("main.py"),
        r#"
import json, sys
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "host.init":
        print('{"id":"deny","method":"ui.set_modal","params":{"open":true}}', flush=True)
    elif frame.get("id") == "deny":
        with open("denied.log", "w") as log:
            log.write(frame["error"]["code"])
    elif frame.get("event") == "host.shutdown":
        break
"#,
    )
    .unwrap();
    let handle = start_panel_fixture(cx, dir.path(), View::Command, px(1000.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let call = |visual: &mut VisualTestContext, method, params| {
        plugin_call(handle, visual, "modal-test", method, params)
            .try_recv()
            .unwrap()
            .unwrap()
    };
    let visibility = |visual: &mut VisualTestContext, expected: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            draw(visual);
            visual.run_until_parked();
            if fs::read_to_string(plugin_dir.join("visibility.log"))
                .ok()
                .as_deref()
                == Some(expected)
            {
                break;
            }
            assert!(Instant::now() < deadline, "未收到弹窗可见状态 {expected:?}");
            thread::sleep(Duration::from_millis(5));
        }
    };

    wait_for_plugin_text(&mut visual, "已同步槽位");
    assert_eq!(
        call(&mut visual, "app.get_state", json!({}))["modal"],
        json!({"plugin_id":"modal-test","title":"插件内容","size":"lg"})
    );
    let modal = visual.debug_bounds("plugin-modal").unwrap();
    assert_eq!(modal.center(), point(px(500.), px(300.)));
    assert_eq!(modal.size, size(px(680.), px(492.)));
    assert!(visual.debug_bounds("plugin-modal-body").unwrap().bottom() <= modal.bottom());
    plugin_call(
        handle,
        &mut visual,
        "modal-denied",
        "ui.set_modal",
        json!({"open":false}),
    )
    .try_recv()
    .unwrap()
    .unwrap();
    let close = visual.debug_bounds("close-plugin-modal").unwrap().center();
    let mut dialog = plugin_call(
        handle,
        &mut visual,
        "modal-test",
        "ui.show_dialog",
        json!({"title":"二次确认"}),
    );
    draw(&mut visual);
    assert_eq!(
        visual.debug_bounds("plugin-dialog").unwrap().center(),
        modal.center()
    );
    visual.simulate_click(close, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-modal").is_some());
    visual.simulate_keystrokes("escape");
    assert_eq!(dialog.try_recv().unwrap().unwrap()["submitted"], false);
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-modal").is_some());
    assert!(visual.debug_bounds("plugin-dialog").is_none());
    let body = visual.debug_bounds("plugin-modal-body").unwrap();
    visual.simulate_event(ScrollEvent {
        position: body.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-400.))),
        touch_phase: TouchPhase::Moved,
        modifiers: Default::default(),
        source: Default::default(),
    });
    wait_for_plugin_text(&mut visual, "底部内容");
    click(&mut visual, "close-plugin-modal");
    visibility(&mut visual, "open\nclose\n");
    assert!(call(&mut visual, "app.get_state", json!({}))["modal"].is_null());

    call(&mut visual, "ui.set_modal", json!({"open":true}));
    visibility(&mut visual, "open\nclose\nopen\n");
    assert_eq!(
        visual.debug_bounds("plugin-modal").unwrap().size.width,
        px(540.)
    );
    let chooser = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("选择内容"))
            .unwrap()
            .bounds()
            .center()
    });
    visual.simulate_click(chooser, Default::default());
    draw(&mut visual);
    assert!(handle
        .read_with(&visual, |view, _| view
            .plugin_slot_menu_open(PluginSlot::Modal, "modal-test"))
        .unwrap());
    assert!(visual.update(|window, _| find(window, &[], &"popup-menu".into()).is_some()));
    let backdrop = point(px(10.), px(100.));
    visual.simulate_click(backdrop, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-modal").is_some());
    assert!(visual.update(|window, _| find(window, &[], &"popup-menu".into()).is_none()));
    visual.simulate_click(backdrop, Default::default());
    visibility(&mut visual, "open\nclose\nopen\nclose\n");

    call(
        &mut visual,
        "ui.set_modal",
        json!({"open":true,"size":"sm"}),
    );
    visibility(&mut visual, "open\nclose\nopen\nclose\nopen\n");
    assert_eq!(
        visual.debug_bounds("plugin-modal").unwrap().size.width,
        px(420.)
    );
    visual.simulate_resize(size(px(400.), px(500.)));
    draw(&mut visual);
    let narrow = visual.debug_bounds("plugin-modal").unwrap();
    assert!(narrow.size.width < px(400.));
    assert!(narrow.size.height <= px(410.));
    visual.simulate_keystrokes("escape");
    visibility(&mut visual, "open\nclose\nopen\nclose\nopen\nclose\n");
    call(&mut visual, "ui.set_modal", json!({"open":true}));
    call(&mut visual, "app.navigate", json!({"view":"settings"}));
    assert!(call(&mut visual, "app.get_state", json!({}))["modal"].is_null());

    let (scan, running) = handle
        .read_with(&visual, |view, _| {
            (
                view.plugins.scan,
                view.plugins.cards["modal-test"].snapshot.clone(),
            )
        })
        .unwrap();
    for snapshot in [
        tether_plugins::PluginSnapshot {
            state: PluginState::Stopped,
            ..(*running).clone()
        },
        tether_plugins::PluginSnapshot {
            enabled: false,
            ..(*running).clone()
        },
        tether_plugins::PluginSnapshot {
            restart_count: running.restart_count + 1,
            ..(*running).clone()
        },
    ] {
        call(&mut visual, "ui.set_modal", json!({"open":true}));
        handle
            .update(&mut visual, |view, window, cx| {
                let catalog = |snapshot| PluginCatalog {
                    scan,
                    plugins: BTreeMap::from([("modal-test".into(), snapshot)]),
                    ..Default::default()
                };
                view.sync_plugin_catalog(catalog(Arc::new(snapshot)), window, cx);
                assert!(view.plugins.modal.is_none());
                assert!(!view.open_overlays.contains("plugin-modal"));
                view.sync_plugin_catalog(catalog(running.clone()), window, cx);
            })
            .unwrap();
    }

    assert_eq!(
        fs::read_to_string(denied_dir.join("denied.log")).unwrap(),
        "forbidden"
    );
    assert!(handle
        .read_with(&visual, |view, _| !view
            .open_overlays
            .contains("plugin-modal"))
        .unwrap());
}

#[gpui_kit::test]
fn markdown_wakes_an_on_demand_plugin_and_reuses_its_block(cx: &mut TestAppContext) {
    use tether_core::{RuntimeEvent, SessionEvent, SessionEventKind, SessionOrigin};
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("diagram");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "diagram"
name = "图示"
version = "1"
activation = "on_demand"
entry = "python3 main.py"
rich_blocks = ["diagram"]
"#,
    )
    .unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json, sys
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "host.shutdown":
        break
    if frame.get("method") == "ui.render_block":
        with open("blocks.log","a") as log:
            print(frame["params"]["code"],file=log)
        print(json.dumps({"id":frame["id"],"ok":True,"result":{"label":"图示","node":{
            "kind":"text","value":"插件绘图结果"
        }}}),flush=True)
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime.register_runner(Arc::new(SettingsRunner));
    let workspace = runtime
        .add_workspace(dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "settings-runner",
            SessionOrigin::Local,
            "绘图",
            None,
            None,
        )
        .unwrap();
    let root = dir.path().to_owned();
    cx.executor().allow_parking();
    let startup = PluginWorker::start(runtime.clone(), None, move |runtime, bridge| {
        Ok(PluginHost::discover_in_with_settings_and_bridge(
            runtime,
            [&root],
            PluginSettingsStore::new(
                root.join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
            bridge,
        ))
    });
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1000.), px(620.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state
            .apply_event(
                &runtime,
                RuntimeEvent::SessionEventAppended(SessionEvent {
                    id: "diagram-message".into(),
                    session_id: session.id.clone(),
                    request_id: Some("turn".into()),
                    timestamp_ms: 0,
                    kind: SessionEventKind::AssistantDelta {
                        text: "```diagram\nA -> B\n```".into(),
                    },
                }),
                true,
            )
            .unwrap();
        view.runtime = Some(runtime);
        view.draft(&session.id, window, cx);
        view.attach_plugins(startup, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        visual.run_until_parked();
        draw(&mut visual);
        if visual.update(|window, _| {
            texts(window)
                .iter()
                .any(|text| text.text() == "插件绘图结果")
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "未显示已返回的声明式富内容块");
        thread::sleep(Duration::from_millis(5));
    }
    draw(&mut visual);
    assert_eq!(
        fs::read_to_string(plugin.join("blocks.log")).unwrap(),
        "A -> B\n"
    );
    handle
        .read_with(&visual, |view, _| {
            let bytes = view.plugins.cards["diagram"].blocks.bytes;
            assert!(
                bytes
                    >= size_of::<tether_plugins::UiNode>() + "插件绘图结果".len() + "A -> B".len()
            );
            assert!(bytes <= super::PLUGIN_BLOCK_BYTES);
        })
        .unwrap();
}

#[gpui_kit::test]
fn plugin_text_and_markdown_copy_after_focused_textarea(cx: &mut TestAppContext) {
    use gpui_kit::{
        base::TextSelection, AppContext as _, Bounds, Focusable as _, WindowBounds, WindowOptions,
    };

    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("selectable-ui");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "selectable-ui"
name = "文本选区测试"
version = "1"
entry = "python3 main.py"
slots = ["main_view", "modal"]
[entries.rail]
icon = "blocks"
label = "文本选区测试"
target = "main_view"
sidebar_mode = "none"
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let mut snapshot = host.snapshot("selectable-ui").unwrap();
    snapshot.state = PluginState::Running;
    let cases = [
        (PluginSlot::MainView, "**纯文本**", "主视图 Markdown"),
        (PluginSlot::Modal, "**弹窗纯文本**", "弹窗 Markdown"),
    ];
    for (slot, plain, markdown) in cases {
        snapshot.views.insert(
            slot,
            serde_json::from_value(json!({
                "kind": "column", "children": [
                    {"kind": "box", "fit_content": true, "max_width": 240, "padding": "sm",
                        "children": [{"kind": "text", "value": plain, "selectable": true}]},
                    {"kind": "markdown", "content": format!("**{markdown}**")},
                    {"kind": "chat_message", "key": "copyable-message", "role": "user",
                     "content": format!("{plain} 的用户消息")},
                    {"kind": "textarea", "key": "draft", "value": "输入框草稿", "action_id": "draft"}
                ]
            }))
            .unwrap(),
        );
    }
    let catalog = PluginCatalog {
        scan: 1,
        plugins: BTreeMap::from([("selectable-ui".into(), Arc::new(snapshot))]),
        ..Default::default()
    };
    let opening = cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(840.), px(600.)),
                ))),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    let mut view = TetherWindow::loading(
                        window,
                        cx,
                        View::Plugin("selectable-ui".into()),
                        false,
                    );
                    view.state = ConsoleState::load(&runtime).unwrap();
                    view.runtime = Some(runtime);
                    view.sync_plugin_catalog(catalog, window, cx);
                    view
                })
            },
        )
    });
    let (handle, view) = cx.foreground_executor().block_test(opening).unwrap();
    let mut visual = VisualTestContext::from_window(handle, cx);
    draw(&mut visual);
    let bubble = visual.debug_bounds("plugin-node:box").unwrap();
    assert!(bubble.size.width > px(40.) && bubble.size.width < px(120.));

    let (select_all, copy) = if cfg!(target_os = "macos") {
        ("cmd-a", "cmd-c")
    } else {
        ("ctrl-a", "ctrl-c")
    };
    for (slot, plain, markdown) in cases {
        if slot == PluginSlot::Modal {
            let (reply, mut receive) = oneshot::channel();
            visual.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.handle_plugin_call(
                        AppCall {
                            scope: None,
                            plugin: "selectable-ui".into(),
                            method: "ui.set_modal".into(),
                            params: json!({"open": true}),
                            reply,
                        },
                        window,
                        cx,
                    );
                })
            });
            receive.try_recv().unwrap().unwrap();
            draw(&mut visual);
        }
        let user_text = format!("{plain} 的用户消息");
        for expected in [plain, markdown, user_text.as_str()] {
            let input_focus = visual.update(|window, cx| {
                view.update(cx, |view, cx| {
                    let input = &view.plugins.cards["selectable-ui"].widgets
                        [&super::Surface::Slot(slot)]
                        .textareas["key/draft"]
                        .state;
                    let focus = input.read(cx).focus_handle(cx);
                    focus.focus(window, cx);
                    focus
                })
            });
            draw(&mut visual);
            visual.simulate_keystrokes(select_all);
            let bounds = visual.update(|window, _| {
                texts(window)
                    .into_iter()
                    .find(|text| text.visible() && text.text() == expected)
                    .unwrap()
                    .bounds()
            });
            let from = point(bounds.left() + px(1.), bounds.center().y);
            let to = point(bounds.right() + px(1.), from.y);
            visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
            visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
            visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
            draw(&mut visual);
            assert_eq!(visual.update(TextSelection::selected_text).trim(), expected);
            visual.update(|window, cx| {
                assert!(!input_focus.is_focused(window));
                if let Some(modal) = &view.read(cx).plugins.modal {
                    assert!(modal.focus.contains_focused(window, cx));
                }
            });
            visual.simulate_keystrokes(copy);
            assert_eq!(
                visual.read_from_clipboard().unwrap().text().as_deref(),
                Some(expected)
            );
        }
    }
}

#[gpui_kit::test]
fn declarative_v3_extended_primitives_render_without_stack_overflow(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("extended-ui");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "extended-ui"
name = "扩展组件"
version = "1.0"
entry = "python3 main.py"
slots = ["left_sidebar", "main_view"]
[entries.rail]
icon = "layers"
label = "扩展组件"
target = "main_view"
sidebar_mode = "plugin"
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    assert!(host.discovery_issues().is_empty());
    let mut snapshot = host.snapshot("extended-ui").unwrap();
    snapshot.state = PluginState::Running;
    snapshot.views.insert(
        PluginSlot::LeftSidebar,
        serde_json::from_value(json!({
            "kind": "column",
            "gap": "sm",
            "children": [
                {"kind": "button", "label": "新建待办", "action_id": "new", "tone": "primary", "icon": "plus", "full_width": true},
                {"kind": "list", "items": [
                    {"id": "todo", "title": "待办", "icon": "dot", "tone": "info", "badge": "2", "selected": true, "action_id": "filter"}
                ]},
                {"kind": "row", "gap": "sm", "wrap": false, "children": [
                    {"kind": "box", "grow": true, "children": [
                        {"kind": "text", "value": "群消息预览".repeat(30), "style": "caption", "truncate": true}
                    ]},
                    {"kind": "text", "value": "2人", "style": "caption", "truncate": true}
                ]},
                {"kind": "skeleton", "width": 84, "height": 6, "lines": 2},
                {"kind": "progress", "label": "同步比例", "value": 0.5, "variant": "circle"}
            ]
        }))
        .unwrap(),
    );
    let aligned_row = json!({
        "kind": "box", "direction": "row", "align": "center", "wrap": false,
        "surface": "inset", "accent_bar": true, "height": 84, "width": 360,
        "padding": "md", "padding_x": "lg", "padding_y": "xs",
        "children": [
            {"kind": "row", "align": "center", "wrap": false, "children": [
                {"kind": "button", "label": "图标对齐", "icon": "layers", "icon_only": true},
                {"kind": "button", "label": "文字对齐"},
                {"kind": "box", "direction": "row", "align": "center", "height": 40, "children": [
                    {"kind": "row", "align": "center", "gap": "none", "wrap": false, "children": [
                        {"kind": "avatar", "name": "AG", "tone": "warning", "size": "xs"},
                        {"kind": "avatar", "name": "CO", "tone": "danger", "size": "xs", "overlap": true},
                        {"kind": "avatar", "name": "CX", "tone": "accent", "size": "xs", "overlap": true}
                    ]}
                ]}
            ]},
            {"kind": "divider", "orientation": "vertical"}
        ]
    });
    let long_message = "超过最大宽度的文字应当自动折行。".repeat(6);
    snapshot.views.insert(
        PluginSlot::MainView,
        serde_json::from_value(json!({
            "kind": "column",
            "gap": "md",
            "children": [
                {
                    "kind": "row",
                    "justify": "between",
                    "align": "center",
                    "wrap": false,
                    "children": [
                        {"kind": "segmented", "selected": "kanban", "action_id": "view", "options": [{"label": "看板", "value": "kanban"}, {"label": "列表", "value": "list"}]},
                        {"kind": "input", "placeholder": "搜索任务...", "action_id": "search", "value": "", "width": 220}
                    ]
                },
                {
                    "kind": "box",
                    "surface": "lane",
                    "padding": "sm",
                    "radius": "lg",
                    "border": true,
                    "children": [
                        {
                            "kind": "row",
                            "align": "center",
                            "gap": "xs",
                            "children": [
                                {"kind": "dot", "tone": "info", "size": 7, "pulse": true},
                                {"kind": "icon", "name": "layers", "tone": "info"},
                                {"kind": "avatar", "name": "Dot", "size": "xs"},
                                {"kind": "spinner", "label": "同步中", "size": "xs"},
                                {"kind": "kbd", "keys": "Enter"},
                                {"kind": "link", "label": "查看详情", "action_id": "open"}
                            ]
                        },
                        {"kind": "alert", "title": "状态提示", "message": "新原语可正常组合渲染", "tone": "info", "visible": true, "enter": "slide_up"},
                        {"kind": "checkbox", "label": "仅看关联会话", "checked": true, "action_id": "toggle-linked"},
                        {
                            "kind": "grid",
                            "columns": 4,
                            "min_column_width": 160,
                            "children": [
                                {"kind":"box","surface":"lane","tone":"muted","padding":"sm","children":[{"kind":"text","value":"泳道·待办"}]},
                                {"kind":"box","surface":"lane","tone":"info","padding":"sm","border":true,"children":[{"kind":"text","value":"泳道·进行中"}]},
                                {"kind":"box","surface":"lane","tone":"warning","padding":"sm","children":[{"kind":"text","value":"泳道·待确认"}]},
                                {"kind":"box","surface":"lane","tone":"success","padding":"sm","children":[{"kind":"text","value":"泳道·已完成"}]},
                                {"kind":"box","surface":"lane","tone":"danger","padding":"sm","children":[{"kind":"text","value":"泳道·失败"}]},
                                {"kind":"box","surface":"lane","tone":"accent","padding":"sm","border":false,"children":[{"kind":"text","value":"泳道·选中"}]}
                            ]
                        }
                    ]
                },
                {
                    "kind": "box", "surface": "primary", "fit_content": true, "max_width": 420,
                    "accent_bar": true, "tone": "warning", "padding": "md", "radius": "md",
                    "children": [
                        {"kind": "text", "value": "短消息", "tone": "on_primary"},
                        {"kind": "dot", "tone": "on_primary", "size": 7}
                    ]
                },
                {
                    "kind": "box", "surface": "primary", "fit_content": true, "max_width": 200,
                    "padding": "md", "children": [{"kind": "text", "value": long_message}]
                },
                {
                    "kind": "box", "surface": "inset", "max_width": 420, "padding": "md",
                    "children": [{"kind": "text", "value": "宽度参考"}]
                },
                {
                    "kind": "row", "gap": "none", "wrap": false,
                    "children": [
                        {"kind": "avatar", "name": "Avery", "tone": "info"},
                        {"kind": "avatar", "name": "Blaire", "tone": "bot", "size":28, "shape":"squircle", "overlap": true},
                        {"kind": "avatar", "name": "Casey", "tone": "success"}
                    ]
                },
                aligned_row,
                {
                    "kind": "row", "gap": "md",
                    "children": [
                        {"kind": "box", "width": 240, "children": [
                            {"kind": "textarea", "key": "normal", "rows": 1, "placeholder": "常规输入", "action_id": "normal", "value": ""}
                        ]},
                        {"kind": "box", "width": 240, "children": [
                            {"kind": "textarea", "key": "flat", "rows": 1, "placeholder": "无边框输入", "action_id": "flat", "value": "", "borderless": true}
                        ]}
                    ]
                }
            ]
        }))
        .unwrap(),
    );
    let catalog = PluginCatalog {
        scan: 1,
        plugins: BTreeMap::from([("extended-ui".into(), Arc::new(snapshot))]),
        ..Default::default()
    };
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let handle = cx.open_window(size(px(1120.), px(900.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugin("extended-ui".into()), true);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.sync_plugin_catalog(catalog, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    for selector in [
        "plugin-node:box",
        "plugin-node:dot",
        "plugin-node:icon",
        "plugin-node:avatar",
        "plugin-node:spinner",
        "plugin-node:skeleton",
        "plugin-node:progress",
        "plugin-node:kbd",
        "plugin-node:link",
        "plugin-node:alert",
        "plugin-node:checkbox",
        "plugin-node:grid",
        "plugin-node:segmented",
    ] {
        assert!(visual.debug_bounds(selector).is_some(), "未渲染 {selector}");
    }
    let sidebar = visual.debug_bounds("plugin-left-sidebar").unwrap();
    visual.update(|window, _| {
        let texts = texts(window);
        let preview = texts
            .iter()
            .find(|text| text.text().starts_with("群消息预览"))
            .unwrap();
        let members = texts.iter().find(|text| text.text() == "2人").unwrap();
        assert!(members.visible());
        assert!(members.bounds().left() - preview.bounds().right() >= px(8.));
        assert!(members.bounds().right() <= sidebar.right());
        assert_eq!(preview.bounds().size.height, members.bounds().size.height);
    });

    use crate::ui::palette::Palette;
    use gpui_kit::{
        component::{ActiveTheme, Theme, ThemeMode},
        Bounds, Hsla, Pixels,
    };

    handle
        .update(&mut visual, |view, window, cx| {
            let flat = &view.plugins.cards["extended-ui"].widgets
                [&super::Surface::Slot(PluginSlot::MainView)]
                .textareas["key/flat"]
                .state;
            flat.update(cx, |input, cx| input.focus(window, cx));
        })
        .unwrap();
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        visual.update(|window, cx| {
            Theme::change(mode, None, cx);
            Palette::current(cx).apply(cx);
            window.draw(cx).clear(cx);
            let scale = window.scale_factor();
            let palette = Palette::current(cx);
            let quads = window.painted_quads();
            let quad_at_text = |label, color: Hsla| {
                let text = texts(window)
                    .into_iter()
                    .find(|text| text.visible() && text.text() == label)
                    .unwrap();
                let center = text.bounds().scale(scale).center();
                quads
                    .iter()
                    .find(|quad| quad.background == color.into() && quad.bounds.contains(&center))
                    .unwrap_or_else(|| panic!("「{label}」缺少 {color:?} 背景"))
                    .bounds
            };
            let (base, opacity) = match mode {
                ThemeMode::Light => (palette.soft_bg, 0.10),
                ThemeMode::Dark => (palette.canvas_bg, 0.06),
            };
            for (label, tint, bordered) in [
                ("泳道·待办", palette.text_secondary, true),
                ("泳道·进行中", palette.tool_verb, true),
                ("泳道·待确认", palette.status_warning, true),
                ("泳道·已完成", palette.status_ok, true),
                ("泳道·失败", palette.status_error, true),
                ("泳道·选中", palette.accent, false),
            ] {
                let bounds = quad_at_text(label, base.blend(tint.opacity(opacity)));
                let mut edges = quads
                    .iter()
                    .filter(|quad| quad.bounds == bounds && quad.border_widths.left.0 > 0.);
                if bordered {
                    assert!(
                        edges.any(|quad| quad.border_color == tint.opacity(0.22)),
                        "{label}"
                    );
                } else {
                    assert!(edges.next().is_none(), "{label}");
                }
            }
            let bubble = quad_at_text("短消息", palette.accent);
            let wrapped = quad_at_text(long_message.as_str(), palette.accent);
            let reference = quad_at_text("宽度参考", palette.inset_bg);
            assert_eq!(reference.size.width, px(420.).scale(scale));
            assert!(bubble.size.width * 2. < reference.size.width);
            assert!(wrapped.size.width <= px(200.).scale(scale));
            assert!(wrapped.size.height > bubble.size.height);
            let stripe = painted_bounds(quads.iter().filter(|quad| {
                quad.background == palette.status_warning.into()
                    && quad.bounds.origin == bubble.origin
                    && quad.corner_radii.top_left == px(6.).scale(scale)
                    && quad.corner_radii.bottom_left == px(6.).scale(scale)
            }))
            .expect("短消息应显示圆角状态条");
            assert_eq!(stripe.origin, bubble.origin);
            assert_eq!(stripe.size.height, bubble.size.height);
            assert_eq!(stripe.size.width, px(2.).scale(scale));
            assert!(quads.iter().any(|quad| {
                let bounds = quad.bounds;
                quad.background == palette.accent_foreground.into()
                    && bounds.size == size(px(7.), px(7.)).scale(scale)
                    && bubble.contains(&bounds.center())
            }));

            let avatars = [palette.tool_verb, palette.bot_accent, palette.status_ok].map(|tone| {
                quads
                    .iter()
                    .find(|quad| quad.background == tone.opacity(0.18).into())
                    .unwrap()
            });
            let [first, middle, last] = avatars.map(|quad| quad.bounds);
            // GPUI 将圆角背景分成矩形中心和四个角分别绘制。
            assert!(quads.iter().any(|quad| {
                quad.bounds == middle && quad.corner_radii.top_left == px(8.).scale(scale)
            }));
            assert!(first.left() < middle.left() && middle.left() < first.right());
            assert!(middle.left() < last.left() && last.left() >= middle.right());
            assert!(quads.iter().any(|quad| {
                let bounds = quad.bounds;
                quad.background == palette.canvas_bg.into()
                    && bounds.center() == middle.center()
                    && quad.corner_radii.top_left == px(9.5).scale(scale)
                    && bounds.size.width > middle.size.width
                    && bounds.size.width <= middle.size.width + px(4.).scale(scale)
            }));

            let fields = snapshots(window);
            let bounds_for_label = |label| {
                fields
                    .iter()
                    .find(|item| item.label() == Some(label) && item.visible())
                    .unwrap_or_else(|| panic!("未显示 {label}"))
                    .bounds()
                    .scale(scale)
            };
            let primary_button = bounds_for_label("新建待办");
            assert!(quads.iter().any(|quad| {
                quad.bounds.contains(&primary_button.center())
                    && quad.background == palette.accent.into()
            }));
            assert_eq!(
                cx.theme().button_primary_foreground,
                palette.accent_foreground
            );
            // 内置按钮标签继承按钮前景色，独立的 Label 会使用通用正文颜色。
            assert!(!fields.iter().any(|item| item.value() == Some("新建待办")));
            let icon_button = bounds_for_label("图标对齐");
            let text_button = bounds_for_label("文字对齐");
            let row = quad_at_text("文字对齐", palette.inset_bg);
            let divider = quads
                .iter()
                .find(|quad| {
                    quad.bounds.size.width == px(1.).scale(scale)
                        && row.contains(&quad.bounds.center())
                        && quad.bounds.left() >= text_button.right()
                })
                .unwrap()
                .bounds;
            assert_eq!(icon_button.left() - row.left(), px(23.).scale(scale));
            assert_eq!(icon_button.center().y, row.center().y);
            assert_eq!(text_button.center().y, row.center().y);
            assert_eq!(divider.top() - row.top(), px(4.).scale(scale));
            assert_eq!(row.bottom() - divider.bottom(), px(4.).scale(scale));
            for tone in [palette.status_warning, palette.status_error, palette.accent] {
                let disk = quads
                    .iter()
                    .find(|quad| {
                        quad.background == tone.opacity(0.18).into()
                            && row.contains(&quad.bounds.center())
                    })
                    .unwrap()
                    .bounds;
                assert_eq!(disk.size, size(px(20.), px(20.)).scale(scale));
                assert_eq!(disk.center().y, row.center().y);
                if tone != palette.status_warning {
                    assert!(quads.iter().any(|quad| {
                        quad.background == palette.inset_bg.into()
                            && quad.bounds.size == size(px(23.), px(23.)).scale(scale)
                            && quad.bounds.center() == disk.center()
                    }));
                }
            }
            let field = |placeholder| {
                fields
                    .iter()
                    .find(|item| item.visible() && item.placeholder() == Some(placeholder))
                    .unwrap()
            };
            let frame_quads = |bounds: Bounds<Pixels>| {
                let bounds = bounds.scale(scale);
                quads.iter().filter(move |quad| {
                    quad.bounds.contains(&bounds.center())
                        && quad.bounds.size.width >= bounds.size.width
                        && quad.bounds.size.width <= bounds.size.width + px(32.).scale(scale)
                })
            };
            let input_bg = cx.theme().input_background().into();
            let normal = field("常规输入").bounds();
            assert!(frame_quads(normal).any(|quad| quad.border_widths.left.0 > 0.));
            assert!(frame_quads(normal).any(|quad| quad.background == input_bg));
            let flat = field("无边框输入");
            assert_eq!(flat.focused(), Some(true));
            assert!(!frame_quads(flat.bounds())
                .any(|quad| quad.border_widths.left.0 > 0. || quad.background == input_bg));
        });
    }
}

#[gpui_kit::test]
fn plugin_drop_and_image_submission_use_the_declared_action_payloads(cx: &mut TestAppContext) {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use gpui_kit::{
        component::{ActiveTheme, Theme, ThemeMode},
        Keystroke, MouseUpEvent, PlatformInput,
    };

    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("interaction-test");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
id = "interaction-test"
name = "交互验收"
version = "1"
protocol_version = 3
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
icon = "blocks"
label = "交互"
target = "main_view"
sidebar_mode = "none"
main_layout = "fixed"
hide_host_header = true
"#,
    )
    .unwrap();
    let image_base64 = TEST_PNG;
    let drafts = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
    let stage = |png: &str, name: &str| {
        drafts
            .stage_draft_image(
                &STANDARD.decode(png).unwrap(),
                "image/png",
                Some(name.into()),
            )
            .unwrap()
    };
    let draft = stage(image_base64, "test.png");
    let image = draft.path.clone();
    let extra_images = [
        ("portrait.png", "iVBORw0KGgoAAAANSUhEUgAAAAYAAAAYCAIAAABWchv0AAAAE0lEQVR4nGMI6DiAhhhGhYaeEAA0vOWByCdiuAAAAABJRU5ErkJggg=="),
        ("landscape.png", "iVBORw0KGgoAAAANSUhEUgAAABgAAAAGCAIAAABWyclEAAAAFElEQVR4nGMI6DhAFcQwahD9DAIAIrLlgQRr1MwAAAAASUVORK5CYII="),
    ]
    .map(|(name,png)|stage(png,name));
    let content = json!({
        "kind":"column","grow":true,"children":[
            {"kind":"box","width":300,"children":[
                {"kind":"segmented","full_width":true,"selected":"one","action_id":"choose",
                 "options":[{"label":"第一项","value":"one"},{"label":"较长的第二项","value":"two"}]}
            ]},
            {"kind":"grid","grow":true,"columns":2,"children":[
                {"kind":"box","surface":"lane","tone":"info","padding":"sm","children":[
                    {"kind":"card","height":60,"title":"拖动任务","drag_type":"task",
                     "drag_payload":{"task":"one"},"children":[]}
                ]},
                {"kind":"box","surface":"lane","tone":"success","padding":"sm","drop_accept":"task",
                 "drop_action_id":"lane","children":[
                    {"kind":"card","height":80,"title":"目标卡片","drop_accept":"task",
                     "drop_action_id":"drop","drop_payload":{"after":"two"},"children":[]}
                ]}
            ]},
            {"kind":"box","action_id":"parent","children":[
                {"kind":"badge","label":"筛选标签","action_id":"badge","payload":{"tag":4}}
            ]},
            {"kind":"chat_composer","key":"draft","input_key":"draft","placeholder":"附件输入","value":"","action_id":"enter",
             "rows":1,"submit_on_enter":true,"emit_on_change":false,"allow_images":true,"revision":1,
             "trailing_actions":[{"kind":"button","label":"发送附件","icon":"arrow-up","icon_only":true,
                 "action_id":"send","payload":{"existing":true},"include_input_keys":["draft"]}]},
            {"kind":"button","label":"重置附件","action_id":"reset"},
            {"kind":"image","path":image,"alt":"示例图","width":44,"height":30,"radius":4}
        ]
    });
    fs::write(plugin.join("ui.json"), content.to_string()).unwrap();
    fs::write(plugin.join("main.py"), r#"
import json, sys

with open("ui.json") as source:
    root = json.load(source)

for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    if event == "host.init":
        print(json.dumps({"event":"ui.render","params":{"slot":"main_view","root":root}}), flush=True)
    elif event == "ui.action":
        params = frame["params"]
        with open("actions.txt", "a") as actions:
            actions.write(json.dumps(params) + "\n")
        if params["action_id"] == "reset":
            draft = next(child for child in root["children"] if child.get("key") == "draft")
            draft["revision"] += 1
            print(json.dumps({"event":"ui.render_patch",
                              "params":{"slot":"main_view","key":"draft","node":draft}}), flush=True)
    elif event == "host.shutdown":
        break
"#).unwrap();
    let handle = start_panel_fixture(
        cx,
        directory.path(),
        View::Plugin("interaction-test".into()),
        px(1000.),
    );
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "拖动任务");
    let track = visual.debug_bounds("plugin-node:segmented").unwrap();
    let segments = ["plugin-segment:0", "plugin-segment:1"]
        .map(|selector| visual.debug_bounds(selector).unwrap());
    assert_eq!(track.size.width, px(300.));
    assert_eq!(segments[0].size.width, segments[1].size.width);
    assert_eq!(segments[0].left(), track.left() + px(3.));
    assert_eq!(segments[1].right(), track.right() - px(3.));
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        visual.update(|_, cx| {
            Theme::change(mode, None, cx);
            super::Palette::current(cx).apply(cx);
        });
        draw(&mut visual);
        visual.update(|window, cx| {
            let theme = cx.theme();
            let edge = super::Palette::current(cx).segment_border();
            let scale = window.scale_factor();
            let quads = window.painted_quads();
            assert!(quads.iter().any(|quad| {
                quad.bounds == track.scale(scale)
                    && quad.background == theme.tab_bar_segmented.into()
            }));
            assert!(quads.iter().any(|quad| {
                quad.bounds == segments[0].scale(scale)
                    && quad.background == theme.tab_active.into()
            }));
            assert!(quads.iter().any(|quad| {
                quad.bounds == segments[0].scale(scale) && quad.border_color == edge
            }));
            assert!(!quads.iter().any(|quad| {
                quad.bounds == segments[1].scale(scale)
                    && quad.background == theme.tab_active.into()
            }));
        });
    }
    visual.simulate_click(segments[1].center(), Default::default());
    let text_at = |visual: &mut VisualTestContext, label: &str| {
        visual.update(|window, _| {
            texts(window)
                .into_iter()
                .find(|item| item.visible() && item.text() == label)
                .unwrap()
                .bounds()
                .center()
        })
    };
    let from = text_at(&mut visual, "拖动任务");
    let to = text_at(&mut visual, "目标卡片");
    visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(
        from + point(px(6.), px(0.)),
        MouseButton::Left,
        Default::default(),
    );
    assert!(visual.update(|_, cx| cx.has_active_drag()));
    visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
    draw(&mut visual);
    visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
    let badge = text_at(&mut visual, "筛选标签");
    visual.simulate_click(badge, Default::default());

    handle
        .update(&mut visual, |view, window, cx| {
            let widgets = view
                .plugins
                .widgets_mut(
                    "interaction-test",
                    super::Surface::Slot(PluginSlot::MainView),
                )
                .unwrap();
            let field = widgets.textareas.get_mut("key/draft").unwrap();
            field.attachments.extend(extra_images);
            field.attachments.push(draft);
            field.state.update(cx, |state, cx| state.focus(window, cx));
            cx.notify();
        })
        .unwrap();
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-node:image").is_some());
    let thumbnails = ["plugin-attachment:0", "plugin-attachment:1"]
        .map(|selector| visual.debug_bounds(selector).unwrap());
    assert!(thumbnails[0].right() < thumbnails[1].left());
    let (editor, remove) = visual.update(|window, _| {
        let fields = snapshots(window);
        let editor = fields
            .iter()
            .find(|item| item.placeholder() == Some("附件输入"))
            .unwrap()
            .bounds();
        let remove = thumbnails.map(|thumb| {
            fields
                .iter()
                .find(|item| {
                    item.label() == Some("移除图片") && thumb.contains(&item.bounds().center())
                })
                .unwrap()
                .bounds()
        });
        (editor, remove)
    });
    for (thumb, button) in thumbnails.into_iter().zip(remove) {
        assert_eq!(thumb.size, size(px(52.), px(52.)));
        assert!(thumb.bottom() <= editor.top());
        assert_eq!(thumb.intersect(&button), button);
    }
    visual.update(|window, cx| {
        let palette = super::Palette::current(cx);
        let scale = window.scale_factor();
        let quads = window.painted_quads();
        for (thumb, button) in thumbnails.into_iter().zip(remove) {
            assert!(quads.iter().any(|quad| {
                quad.bounds == thumb.scale(scale)
                    && quad.background == palette.inset_bg.into()
                    && quad.corner_radii.top_left == px(6.).scale(scale)
            }));
            let painted = painted_bounds(quads.iter().filter(|quad| {
                quad.bounds == button.scale(scale) && quad.background == palette.surface_bg.into()
            }))
            .expect("移除图片按钮应可见");
            assert_eq!(painted, button.scale(scale));
            assert_eq!(painted.intersect(&thumb.scale(scale)), painted);
        }
    });
    for button in remove.into_iter().rev() {
        visual.simulate_click(button.center(), Default::default());
        draw(&mut visual);
    }
    assert!(visual.debug_bounds("plugin-attachment:1").is_none());
    assert!(visual.update(|window, _| {
        !texts(window)
            .iter()
            .any(|item| item.text() == "发送附件" && item.visible())
    }));
    visual.simulate_keystrokes("enter");
    let send = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("发送附件"))
            .unwrap()
            .bounds()
    });
    assert_eq!(send.size, size(px(24.), px(24.)));
    // 不让事件循环先跑完后台编码，在采集快照和派发动作之间追加下一条图片。
    visual.simulate_mouse_down(send.center(), MouseButton::Left, Default::default());
    visual.update(|window, cx| {
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: send.center(),
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
    });
    let later = stage(image_base64, "later.png");
    let later_path = later.path.clone();
    handle
        .update(&mut visual, |view, _, cx| {
            let field = view
                .plugins
                .widgets_mut(
                    "interaction-test",
                    super::Surface::Slot(PluginSlot::MainView),
                )
                .unwrap()
                .textareas
                .get_mut("key/draft")
                .unwrap();
            field.attachments.push(later);
            cx.notify();
        })
        .unwrap();

    let action_log = plugin.join("actions.txt");
    let deadline = Instant::now() + Duration::from_secs(5);
    let actions: Vec<serde_json::Value> = loop {
        visual.run_until_parked();
        let wire = fs::read_to_string(&action_log).unwrap_or_default();
        if wire.lines().count() >= 5 {
            break wire
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
        }
        assert!(Instant::now() < deadline, "缺少插件动作：{wire}");
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(actions.len(), 5, "{actions:?}");
    let action = |id| {
        actions
            .iter()
            .find(|entry| entry["action_id"] == id)
            .unwrap()
    };
    assert_eq!(action("drop")["slot"], "main_view");
    assert_eq!(
        action("drop")["payload"],
        json!({"drag":{"task":"one"},"drop":{"after":"two"}})
    );
    assert_eq!(action("badge")["payload"], json!({"tag":4}));
    assert_eq!(action("choose")["payload"], json!({"value":"two"}));
    let image_wire = json!({"media_type":"image/png","data_base64":image_base64,"filename":"test.png","path":image});
    assert_eq!(
        action("enter")["payload"],
        json!({"value":"","trigger":"submit","images":[image_wire]})
    );
    assert_eq!(
        action("send")["payload"],
        json!({"existing":true,"inputs":{"draft":""},"input_images":{"draft":[image_wire]}})
    );

    let reset = text_at(&mut visual, "重置附件");
    visual.simulate_click(reset, Default::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        visual.run_until_parked();
        draw(&mut visual);
        let cleared = handle
            .read_with(&visual, |view, _| {
                let widgets = &view.plugins.cards["interaction-test"].widgets
                    [&super::Surface::Slot(PluginSlot::MainView)];
                let field = &widgets.textareas["key/draft"];
                field.revision == Some(2)
                    && field.attachments.len() == 1
                    && field.attachments[0].path == later_path
            })
            .unwrap();
        if cleared {
            break;
        }
        assert!(Instant::now() < deadline, "轮次更新后仍保留附件");
        thread::sleep(Duration::from_millis(5));
    }

    assert!(!image.exists() && later_path.exists());
    // 模拟派发失败，原图可重试。追加另一张后主动重置应清空两张草稿。
    let worker = handle
        .update(&mut visual, |view, _, _| {
            view.plugins.worker.take().unwrap()
        })
        .unwrap();
    visual.simulate_click(send.center(), Default::default());
    visual.run_until_parked();
    let extra = stage(image_base64, "after-failure.png");
    let extra_path = extra.path.clone();
    handle
        .update(&mut visual, |view, _, cx| {
            view.plugins.worker = Some(worker);
            assert!(view.toast.is_some());
            let field = view
                .plugins
                .widgets_mut(
                    "interaction-test",
                    super::Surface::Slot(PluginSlot::MainView),
                )
                .unwrap()
                .textareas
                .get_mut("key/draft")
                .unwrap();
            assert!(field.submitted_images.is_empty() && later_path.exists());
            field.attachments.push(extra);
            cx.notify();
        })
        .unwrap();
    draw(&mut visual);
    let reset = text_at(&mut visual, "重置附件");
    visual.simulate_click(reset, Default::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    while later_path.exists() || extra_path.exists() {
        visual.run_until_parked();
        draw(&mut visual);
        assert!(Instant::now() < deadline, "主动重置未释放草稿");
        thread::sleep(Duration::from_millis(5));
    }
    // 绕过会自动执行任务队列的测试输入方法，让重渲染先于图片编码回调。
    let surface = super::Surface::Slot(PluginSlot::MainView);
    for (via_button, revision) in [(false, 10), (true, 11)] {
        handle
            .update(&mut visual, |view, window, cx| {
                let widgets = view
                    .plugins
                    .widgets_mut("interaction-test", surface)
                    .unwrap();
                let field = widgets.textareas.get_mut("key/draft").unwrap();
                field.attachments.push(stage(image_base64, "test.png"));
                field.state.update(cx, |state, cx| state.focus(window, cx));
                cx.notify();
            })
            .unwrap();
        draw(&mut visual);
        if via_button {
            let position = visual.update(|window, _| {
                snapshots(window)
                    .into_iter()
                    .find(|item| item.label() == Some("发送附件"))
                    .unwrap()
                    .bounds()
                    .center()
            });
            visual.simulate_mouse_down(position, MouseButton::Left, Default::default());
            visual.update(|window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        modifiers: Default::default(),
                        click_count: 1,
                    }),
                    cx,
                );
            });
        } else {
            visual.update(|window, cx| {
                assert!(window.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx));
            });
        }
        let mut draft = content["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["key"] == "draft")
            .unwrap()
            .clone();
        draft["revision"] = json!(revision);
        handle
            .update(&mut visual, |view, _, cx| {
                let card = view.plugins.cards.get_mut("interaction-test").unwrap();
                let root = Arc::make_mut(&mut card.snapshot)
                    .views
                    .get_mut(&PluginSlot::MainView)
                    .unwrap();
                assert!(root.patch_by_key("draft", serde_json::from_value(draft).unwrap()));
                cx.notify();
            })
            .unwrap();
        draw(&mut visual);
        assert!(visual.debug_bounds("plugin-attachment:0").is_none());
        visual.run_until_parked();
    }

    // 同一插件进程收到第三次 reset 后，日志已包含任何更早派发的动作。
    let reset = text_at(&mut visual, "重置附件");
    visual.simulate_click(reset, Default::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        visual.run_until_parked();
        let wire = fs::read_to_string(&action_log).unwrap();
        let later_actions: Vec<_> = wire
            .lines()
            .skip(actions.len())
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect();
        assert!(
            later_actions
                .iter()
                .all(|action| action["action_id"] == "reset"),
            "过期的带图动作已发出：{later_actions:?}"
        );
        if later_actions.len() == 3 {
            break;
        }
        assert!(Instant::now() < deadline, "等待插件确认最后一次操作超时");
        thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn fixed_main_view_side_by_side_track_rail_and_chat_column_stay_bounded(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("group-split");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(
        plugin_dir.join("plugin.toml"),
        r#"protocol_version = 3
id = "group-split"
name = "并行轨道布局"
version = "0.1.0"
entry = "python3 -c pass"
slots = ["main_view"]
[entries.rail]
icon = "blocks"
label = "并行轨道"
target = "main_view"
sidebar_mode = "none"
main_layout = "fixed"
hide_host_header = true
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime,
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    assert!(host.discovery_issues().is_empty());
    let mut snapshot = host.snapshot("group-split").unwrap();
    snapshot.state = PluginState::Running;
    let rail_items: Vec<_> = (0..25)
        .map(|i| {
            json!({
                "kind": "box", "key": format!("track-t{i}"), "padding": "xs", "radius": "md",
                "surface": "surface", "border": true, "gap": "xs",
                "children": [
                    {"kind": "text", "value": format!("执行者-{i}"), "style": "label", "truncate": true},
                    {"kind": "text", "value": format!("正在处理轨道 {i} 的任务"), "style": "caption", "tone": "muted", "truncate": true}
                ]
            })
        })
        .collect();
    let chat_items: Vec<_> = (0..25)
        .map(|i| {
            json!({
                "kind": "box", "min_height": 40,
                "children": [{"kind": "text", "value": format!("消息正文 {i}")}]
            })
        })
        .collect();
    let rail = json!({
        "kind": "box", "key": "track-rail", "width": 244, "surface": "lane",
        "padding": "sm", "gap": "sm", "border": false,
        "children": [
            {"kind": "box", "key": "track-all", "padding": "xs", "children": [{"kind": "text", "value": "全部群聊", "style": "label"}]},
            {"kind": "scroll", "key": "track_scroll", "grow": true, "children": [{"kind": "column", "gap": "xs", "children": rail_items}]}
        ]
    });
    let chat_scroll = json!({
        "kind": "scroll", "key": "chat_scroll", "grow": true, "stick_to_bottom": true,
        "children": [{
            "kind": "box", "key": "chat-lane", "align": "center", "padding": "md",
            "children": [{"kind": "box", "key": "chat-flow", "max_width": 720, "gap": "md", "children": chat_items}]
        }]
    });
    let composer = json!({
        "kind": "box", "key": "composer-dock", "align": "center", "padding": "sm",
        "children": [{
            "kind": "box", "key": "composer-stack", "max_width": 720,
            "children": [{"kind": "textarea", "key": "composer_input", "rows": 1, "action_id": "send", "placeholder": "发给 执行者-0", "value": ""}]
        }]
    });
    let chat_column = json!({
        "kind": "column", "key": "chat-column", "grow": true, "gap": "none",
        "children": [
            {"kind": "box", "key": "track-focus-bar", "padding": "xs", "surface": "inset", "children": [{"kind": "text", "value": "聚焦：执行者-0", "style": "label"}]},
            {"kind": "divider"},
            chat_scroll,
            composer
        ]
    });
    snapshot.views.insert(
        PluginSlot::MainView,
        serde_json::from_value(json!({
            "kind": "column", "key": "main-root", "grow": true, "gap": "none",
            "children": [
                {
                    "kind": "box", "key": "group-header", "direction": "row", "align": "center",
                    "justify": "between", "padding": "sm", "min_height": 44, "wrap": false,
                    "children": [{"kind": "text", "value": "并行研发群", "style": "title"}]
                },
                {"kind": "divider"},
                {
                    "kind": "box", "key": "main-body", "direction": "row", "align": "stretch",
                    "grow": true, "gap": "none", "wrap": false,
                    "children": [rail, chat_column]
                }
            ]
        }))
        .unwrap(),
    );
    let catalog = PluginCatalog {
        scan: 1,
        plugins: BTreeMap::from([("group-split".into(), Arc::new(snapshot))]),
        ..Default::default()
    };
    cx.update(gpui_kit::init);
    let window = cx.open_window(size(px(1280.), px(720.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugin("group-split".into()), false);
        view.sync_plugin_catalog(catalog, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    draw(&mut visual);
    let viewport = visual.debug_bounds("plugin-main-fixed").unwrap();
    assert_eq!(viewport.bottom(), px(720. - crate::ui::GAP - 1.));
    let text_at = |visual: &mut VisualTestContext, label: &str| {
        visual.update(|window, _| {
            texts(window)
                .into_iter()
                .find(|item| item.visible() && item.text() == label)
                .unwrap()
                .bounds()
                .center()
        })
    };
    let all_label = text_at(&mut visual, "全部群聊");
    let focus_label = text_at(&mut visual, "聚焦：执行者-0");
    let input = visual.debug_bounds("plugin-node:textarea").unwrap();
    // 左侧轨道栏在左边 244px 内，右侧聚焦栏与输入框在其右侧且完全不溢出窗口底部
    assert!(all_label.x < viewport.left() + px(244.));
    assert!(focus_label.x >= viewport.left() + px(244.));
    assert!(input.left() >= viewport.left() + px(244.));
    assert!(input.bottom() <= viewport.bottom());
    assert!(input.bottom() >= viewport.bottom() - px(40.));
}

#[gpui_kit::test]
fn model_picker_keeps_overlay_panel_open_and_dispatches_atomic_selection(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    use crate::ui::new_session::tests::{add_test_speed_tiers, TestRunner};
    use std::sync::mpsc;

    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("picker");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "picker"
name = "选择器测试"
version = "1"
entry = "python3 main.py"
slots = ["main_view", "right_panel"]
[entries.rail]
icon = "blocks"
label = "选择器测试"
target = "main_view"
sidebar_mode = "none"
"#,
    )
    .unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json, sys

def render(slot, root):
    print(json.dumps({"event":"ui.render","params":{"slot":slot,"root":root}}), flush=True)

def panel(revision):
    render("right_panel", {"kind":"column","children":[
        {"kind":"text","value":f"选择回传 {revision}"},
        {"kind":"model_picker","key":"picker","action_id":"pick","full_width":True,
         "allow_default":True,"runner_id":"test-runner","model":"test-model",
         "thinking_level":"high","service_tier":"default","payload":{
            "member_id":"member-1","runner_id":"old","model":"old",
            "thinking_level":"old","service_tier":"old"
         }}
    ]})

revision = 0
for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    if event == "host.init":
        render("main_view", {"kind":"text","value":"选择器测试已就绪"})
        panel(revision)
    elif event == "ui.action":
        with open("selection.jsonl", "a", encoding="utf-8") as out:
            print(json.dumps(frame["params"]), file=out)
        revision += 1
        panel(revision)
    elif event == "host.shutdown":
        break
"#,
    )
    .unwrap();

    let handle = start_panel_fixture(
        cx,
        directory.path(),
        View::Plugin("picker".into()),
        px(1000.),
    );
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(size(px(820.), px(520.)));
    wait_for_plugin_text(&mut visual, "选择器测试已就绪");
    handle
        .update(&mut visual, |view, window, cx| {
            let mut runner = TestRunner(mpsc::channel().0).detect();
            runner
                .model_display_names
                .insert("test-model".into(), "测试模型".into());
            add_test_speed_tiers(&mut runner);
            runner.default_model = Some("default-model".into());
            runner.detected_models.push("default-model".into());
            runner
                .model_thinking_levels
                .insert("default-model".into(), vec!["low".into()]);
            let mut default_tiers = runner.service_tiers.clone();
            default_tiers.push(tether_core::ServiceTierOption {
                id: "ultrafast".into(),
                label: "Ultrafast".into(),
                description: None,
            });
            runner
                .model_service_tiers
                .insert("default-model".into(), default_tiers);
            view.state.runners = vec![
                runner.clone(),
                RunnerInfo {
                    id: "second-runner".into(),
                    display_name: "另一个执行器".into(),
                    ..runner
                },
            ];
            assert_eq!(
                view.effective_right_panel_mode(window),
                RightPanelMode::Overlay
            );
            assert!(view.set_plugin_panel_open(true, cx));
        })
        .unwrap();
    wait_for_plugin_text(&mut visual, "选择回传 0");
    let panel = visual.debug_bounds("plugin-right-panel").unwrap();
    let capsule = visual.debug_bounds("model-picker").unwrap();
    assert_eq!(capsule.size.width, panel.size.width - px(2. + 24.));
    click(&mut visual, "model-picker");
    let popup = visual.debug_bounds("model-picker-menu").unwrap();
    let models = visual.debug_bounds("model-picker-models").unwrap();
    let options = visual.debug_bounds("model-picker-options").unwrap();
    let runners = visual.debug_bounds("model-picker-runners").unwrap();
    assert!(popup.left() >= px(8.) && popup.right() <= px(812.));
    assert!(options.right() <= models.left() && models.right() <= runners.left());
    let speed = visual.debug_bounds("model-picker-speed:priority").unwrap();
    assert!(!panel.contains(&speed.center()));

    for runner in [
        "model-picker-runner:second-runner",
        "model-picker-runner:test-runner",
    ] {
        click(&mut visual, runner);
        visual.update(|window, _| {
            let texts = gpui_kit::base::test_support::texts(window);
            let effort = texts.iter().find(|text| text.text() == "思考程度").unwrap();
            let speed = texts.iter().find(|text| text.text() == "速度档位").unwrap();
            assert_ne!(effort.path(), speed.path(), "选项标题的无障碍路径必须唯一");
        });
    }

    click(&mut visual, "model-picker-speed:priority");
    wait_for_plugin_text(&mut visual, "选择回传 1");
    assert!(visual.debug_bounds("model-picker-menu").is_some());
    handle
        .read_with(&visual, |view, _| {
            let widget = &view.plugins.cards["picker"].widgets
                [&super::Surface::Slot(PluginSlot::RightPanel)]
                .model_pickers["key/picker"];
            assert_eq!(
                widget.optimistic.as_ref().unwrap().service_tier.as_deref(),
                Some("priority")
            );
        })
        .unwrap();

    click(&mut visual, "model-picker-speed:");
    wait_for_plugin_text(&mut visual, "选择回传 2");
    assert!(visual.debug_bounds("model-picker-menu").is_some());
    visual.simulate_keystrokes("escape");
    assert!(visual.debug_bounds("model-picker-menu").is_none());
    assert!(visual.debug_bounds("plugin-right-panel").is_some());

    click(&mut visual, "model-picker");
    click(&mut visual, "model-picker-thinking:");
    wait_for_plugin_text(&mut visual, "选择回传 3");
    assert!(visual.debug_bounds("model-picker-menu").is_none());
    assert!(visual.debug_bounds("plugin-right-panel").is_some());

    click(&mut visual, "model-picker");
    click(&mut visual, "model-picker-model:");
    wait_for_plugin_text(&mut visual, "选择回传 4");
    assert!(visual.debug_bounds("model-picker-menu").is_none());
    assert!(visual.debug_bounds("plugin-right-panel").is_some());

    click(&mut visual, "model-picker");
    assert!(visual.debug_bounds("model-picker-options").is_some());
    assert!(visual.debug_bounds("model-picker-thinking:low").is_some());
    assert!(visual.debug_bounds("model-picker-thinking:high").is_none());
    assert!(visual
        .debug_bounds("model-picker-speed:ultrafast")
        .is_some());
    click(&mut visual, "model-picker-speed:priority");
    wait_for_plugin_text(&mut visual, "选择回传 5");
    assert!(visual.debug_bounds("model-picker-menu").is_some());
    click(&mut visual, "model-picker-thinking:low");
    wait_for_plugin_text(&mut visual, "选择回传 6");
    assert!(visual.debug_bounds("model-picker-menu").is_none());

    click(&mut visual, "model-picker");
    click(&mut visual, "model-picker-model:test-model");
    wait_for_plugin_text(&mut visual, "选择回传 7");
    click(&mut visual, "model-picker");
    click(&mut visual, "model-picker-model:");
    wait_for_plugin_text(&mut visual, "选择回传 8");
    assert!(visual.debug_bounds("model-picker-menu").is_none());
    assert!(visual.debug_bounds("plugin-right-panel").is_some());
    let frames: Vec<serde_json::Value> = fs::read_to_string(plugin.join("selection.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let expected = [
        (Some("test-model"), Some("high"), Some("priority")),
        (Some("test-model"), Some("high"), None),
        (Some("test-model"), None, None),
        (None, None, None),
        (None, None, Some("priority")),
        (None, Some("low"), Some("priority")),
        (Some("test-model"), Some("high"), Some("priority")),
        (None, None, Some("priority")),
    ]
    .map(|(model, thinking_level, service_tier)| {
        json!({
            "action_id":"pick","source":"slot","origin":"desktop","slot":"right_panel","payload":{
                "member_id":"member-1","runner_id":"test-runner","model":model,
                "thinking_level":thinking_level,"service_tier":service_tier
            }
        })
    });
    assert_eq!(frames, expected);
}

#[gpui_kit::test]
fn frontend_plugin_has_a_rail_entry_and_uses_the_main_view_overlay_state(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("frontend");
    fs::create_dir(&plugin).unwrap();
    fs::write(plugin.join("index.html"), "<title>纯前端插件</title>").unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "frontend"
name = "纯前端插件"
version = "1"
slots = ["main_view"]
[entries.rail]
icon = "blocks"
label = "纯前端插件"
target = "main_view"
sidebar_mode = "none"
main_layout = "fixed"
hide_host_header = true
[webview]
entry = "index.html"
[[bots]]
id = "frontend-bot"
display_name = "测试 Bot"
web_url = "https://example.invalid/"
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime,
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let snapshot = host.snapshot("frontend").unwrap();
    assert_eq!(snapshot.state, PluginState::Stopped);
    let catalog = |enabled, hide_header| {
        let mut snapshot = snapshot.clone();
        snapshot.enabled = enabled;
        snapshot
            .manifest
            .entries
            .rail
            .as_mut()
            .unwrap()
            .hide_host_header = Some(hide_header);
        PluginCatalog {
            scan: 1,
            plugins: BTreeMap::from([("frontend".into(), Arc::new(snapshot))]),
            ..Default::default()
        }
    };

    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(650.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugins, false);
        view.sync_plugin_catalog(catalog(false, true), window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-rail:frontend").is_none());
    wait_for_plugin_text(&mut visual, "主视图网页 · 已停用");

    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_plugin_catalog(catalog(true, true), window, cx);
        })
        .unwrap();
    wait_for_plugin_text(&mut visual, "主视图网页 · 就绪");
    wait_for_plugin_text(&mut visual, "重启生效");
    draw(&mut visual);
    let entry = visual.debug_bounds("plugin-rail:frontend").unwrap();
    visual.simulate_click(entry.center(), Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-main-header").is_none());
    assert_eq!(
        visual.debug_bounds("plugin-main-webview").unwrap(),
        visual.debug_bounds("plugin-main-view").unwrap(),
    );

    handle
        .update(&mut visual, |view, _, cx| {
            view.toast(crate::ui::toast::ToastKind::Info, "网页操作已完成", cx);
        })
        .unwrap();
    draw(&mut visual);
    let strip = visual.debug_bounds("plugin-toast-strip").unwrap();
    assert_eq!(
        strip.bottom(),
        visual.debug_bounds("plugin-main-webview").unwrap().top()
    );
    assert!(visual.debug_bounds("plugin-header-toast").is_none());
    wait_for_plugin_text(&mut visual, "网页操作已完成");

    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_plugin_catalog(catalog(true, false), window, cx);
        })
        .unwrap();
    draw(&mut visual);
    let header = visual.debug_bounds("plugin-main-header").unwrap();
    let toast = visual.debug_bounds("plugin-header-toast").unwrap();
    assert!(toast.right() <= header.right() && toast.center().x > header.center().x);
    assert!(toast.bottom() <= visual.debug_bounds("plugin-main-webview").unwrap().top());
    assert!(visual.debug_bounds("plugin-toast-strip").is_none());

    handle
        .update(&mut visual, |view, _, cx| {
            for overlay in [
                "plugin-modal",
                "plugin-popover",
                "plugin-dialog",
                "plugin-right-panel",
                "plugin-select",
            ] {
                assert!(!view.plugin_webview_occluded());
                view.set_overlay_open(overlay, true, cx);
                assert!(view.plugin_webview_occluded());
                view.set_overlay_open(overlay, false, cx);
            }
            assert!(!view.plugin_webview_occluded());
        })
        .unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_plugin_catalog(
                PluginCatalog {
                    scan: 1,
                    ..Default::default()
                },
                window,
                cx,
            );
            assert!(view.view == View::Command);
            assert!(view.plugins.cards.is_empty());
            assert!(view.plugin_webview_target().is_none());
        })
        .unwrap();
}

#[gpui_kit::test]
fn plugin_chat_composer_controls_and_trailing_patch_share_the_live_editor(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("chat-kit-test");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
id = "chat-kit-test"
name = "聊天底座测试"
version = "1"
protocol_version = 3
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
target = "main_view"
icon = "file"
label = "聊天底座测试"
sidebar_mode = "none"
main_layout = "fixed"
"#,
    )
    .unwrap();
    let composer = json!({
        "kind":"chat_composer", "key":"composer", "input_key":"draft",
        "value":"", "action_id":"edit", "rows":1, "emit_on_change":false,
        "reply_to":{"label":"回复上一条", "cancel_action_id":"cancel_reply", "cancel_payload":{"id":7}},
        "queue":{"title":"待发队列", "resume":{"label":"发送下一条", "action_id":"resume"}, "items":[{
            "id":"queued", "target":"执行者", "preview":"待发送消息", "image_count":2,
            "remove_action_id":"remove", "remove_payload":{"id":"queued"}
        }]},
        "controls":[{
            "kind":"approval", "id":"approval", "title":"允许写入？", "actor":"执行者", "detail":"release.md",
            "options":[{"id":"allow", "label":"允许", "allow":true, "action_id":"approve", "payload":{"id":"allow"}}]
        },{
            "kind":"question", "id":"question", "title":"补充问题", "actor":"执行者",
            "questions":[
                {"id":"choices", "prompt":"请选择", "options":[{"value":"a", "label":"甲"},{"value":"b", "label":"乙"}],
                 "multi_select":true},
                {"id":"secret", "prompt":"请输入", "allow_custom":true, "secret":true}
            ],
            "submit_action_id":"answer", "submit_payload":{"question_id":"question", "answers":[]},
            "skip_action_id":"skip", "skip_payload":{"question_id":"question"}
        }],
        "next_control_action_id":"next",
        "trailing_actions":[{"kind":"row", "key":"composer-actions", "children":[
            {"kind":"button", "label":"发送", "action_id":"send", "include_input_keys":["draft"]}
        ]}],
        "footer":{"kind":"text", "value":"底栏状态"}
    });
    fs::write(plugin.join("ui.json"), composer.to_string()).unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json, sys

with open("ui.json") as source:
    composer = json.load(source)

def emit(method, **params):
    print(json.dumps({"event":method,"params":{"slot":"main_view",**params}}), flush=True)

for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    if event == "host.init":
        emit("ui.render", root={"kind":"tabs", "key":"chat-tabs", "tabs":[
            {"id":"chat","label":"对话","children":[composer]},
            {"id":"other","label":"其他页","children":[{"kind":"text","value":"另一页内容"}]},
        ]})
    elif event == "ui.action":
        action = frame["params"]
        with open("actions.txt", "a") as log:
            log.write(json.dumps(action) + "\n")
        if action["action_id"] == "next":
            composer["active_control_index"] = 1 - composer.get("active_control_index", 0)
            emit("ui.render_patch", key="composer", node=composer)
        elif action["action_id"] == "approve":
            tools = composer["trailing_actions"][0]
            tools["children"][0]["label"] = "发送草稿"
            emit("ui.render_patch", key="composer-actions", node=tools)
        elif action["action_id"] == "skip":
            composer["controls"] = [{
                "kind":"question","id":"empty","title":"空问答",
                "questions":[],"submit_action_id":"unused","skip_action_id":"skip_empty",
                "extra_actions":[{"kind":"button","label":"查看原会话","action_id":"open"}],
            }]
            emit("ui.render_patch", key="composer", node=composer)
    elif event == "host.shutdown":
        break
"#,
    )
    .unwrap();

    let handle = start_panel_fixture(
        cx,
        directory.path(),
        View::Plugin("chat-kit-test".into()),
        px(900.),
    );
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "允许写入？");
    for selector in [
        "composer",
        "composer-reply",
        "composer-queue",
        "approval-detail",
    ] {
        assert!(visual.debug_bounds(selector).is_some(), "缺少 {selector}");
    }
    let queue = visual.debug_bounds("composer-queue").unwrap();
    let approval = visual.debug_bounds("composer-approval").unwrap();
    assert!(queue.bottom() <= approval.top());

    let click_label = |visual: &mut VisualTestContext, label: &str| {
        draw(visual);
        let bounds = visual.update(|window, _| {
            snapshots(window)
                .iter()
                .find(|item| item.label() == Some(label))
                .unwrap()
                .bounds()
        });
        visual.simulate_click(bounds.center(), Default::default());
    };
    let field = |visual: &mut VisualTestContext| {
        handle
            .read_with(visual, |view, cx| {
                let state = &view.plugins.cards["chat-kit-test"].widgets
                    [&super::Surface::Slot(PluginSlot::MainView)]
                    .textareas["key/draft"]
                    .state;
                (state.entity_id(), state.read(cx).value())
            })
            .unwrap()
    };

    click(&mut visual, "plugin-node:textarea");
    visual.simulate_input("保留草稿");
    let editor = field(&mut visual).0;
    click(&mut visual, "approval-option:0");
    wait_for_plugin_text(&mut visual, "发送草稿");
    assert_eq!(field(&mut visual), (editor, "保留草稿".into()));
    click_label(&mut visual, "发送草稿");
    click_label(&mut visual, "取消引用");
    click(&mut visual, "remove-queued-prompt:0");

    click_label(&mut visual, "切换查看");
    wait_for_plugin_text(&mut visual, "补充问题");
    let body = visual.debug_bounds("question-scroll").unwrap();
    for selector in [
        "question-option:0:0",
        "question-option:0:1",
        "question-option:1:0",
    ] {
        draw(&mut visual);
        let option = visual.debug_bounds(selector).unwrap();
        visual.simulate_event(ScrollEvent {
            position: body.center(),
            delta: ScrollDelta::Pixels(point(px(0.), body.center().y - option.center().y)),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: Default::default(),
        });
        draw(&mut visual);
        let target = visual.debug_bounds(selector).unwrap().center();
        assert!(body.contains(&target), "{selector} {body:?} {target:?}");
        visual.simulate_click(target, Default::default());
    }
    draw(&mut visual);
    assert!(visual.debug_bounds("question-input:1").is_some());
    visual.simulate_input("密钥");
    click_label(&mut visual, "其他页");
    wait_for_plugin_text(&mut visual, "另一页内容");
    click_label(&mut visual, "对话");
    wait_for_plugin_element(&mut visual, "question-input:1");
    wait_for_plugin_text(&mut visual, "补充问题");
    click_label(&mut visual, "切换查看");
    // 标题在初始帧已出现过，等待本次异步补丁实际挂载审批按钮后再切回问答。
    wait_for_plugin_element(&mut visual, "approval-option:0");
    assert!(visual.debug_bounds("question-input:1").is_none());
    wait_for_plugin_text(&mut visual, "允许写入？");
    click_label(&mut visual, "切换查看");
    wait_for_plugin_element(&mut visual, "question-input:1");
    wait_for_plugin_text(&mut visual, "补充问题");
    draw(&mut visual);
    let submit = visual.debug_bounds("question-submit").unwrap();
    let controls = visual.debug_bounds("composer-controls").unwrap();
    assert!(
        controls.contains(&submit.center()),
        "{submit:?} {controls:?}"
    );
    click(&mut visual, "question-submit");
    click(&mut visual, "question-dismiss");
    wait_for_plugin_text(&mut visual, "空问答");
    assert!(visual.debug_bounds("question-submit").is_none());
    assert!(visual.debug_bounds("question-dismiss").is_some());
    assert!(!handle
        .read_with(&visual, |view, _| {
            view.plugins.cards["chat-kit-test"].widgets[&super::Surface::Slot(PluginSlot::MainView)]
                .questions
                .contains_key(&("draft".into(), "question".into()))
        })
        .unwrap());
    assert_eq!(field(&mut visual), (editor, "保留草稿".into()));

    let action_log = plugin.join("actions.txt");
    let deadline = Instant::now() + Duration::from_secs(5);
    let actions: Vec<Value> = loop {
        visual.run_until_parked();
        let wire = fs::read_to_string(&action_log).unwrap_or_default();
        if wire.lines().count() >= 9 {
            break wire
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
        }
        assert!(Instant::now() < deadline, "缺少聊天操作：{wire}");
        thread::sleep(Duration::from_millis(5));
    };
    let payload = |id| {
        &actions
            .iter()
            .find(|action| action["action_id"] == id)
            .unwrap()["payload"]
    };
    assert_eq!(payload("approve"), &json!({"id":"allow"}));
    assert_eq!(payload("send"), &json!({"inputs":{"draft":"保留草稿"}}));
    assert_eq!(payload("cancel_reply"), &json!({"id":7}));
    assert_eq!(payload("remove"), &json!({"id":"queued"}));
    assert_eq!(
        payload("answer"),
        &json!({
            "question_id":"question",
            "answers":[{"id":"choices","selected":["a","b"]},{"id":"secret","selected":[],"custom_text":"密钥"}]
        })
    );
    assert_eq!(payload("skip"), &json!({"question_id":"question"}));
    handle
        .update(&mut visual, |view, window, cx| {
            view.set_view(View::Command, window, cx)
        })
        .unwrap();
    draw(&mut visual);
    assert!(handle
        .read_with(&visual, |view, _| {
            view.plugins.cards["chat-kit-test"].widgets[&super::Surface::Slot(PluginSlot::MainView)]
                .questions
                .is_empty()
        })
        .unwrap());
}

#[gpui_kit::test]
fn chat_composer_keeps_the_toolbar_and_timeline_visible_in_small_windows(cx: &mut TestAppContext) {
    use gpui_kit::component::{Theme, ThemeMode};

    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("small-chat");
    fs::create_dir(&plugin_dir).unwrap();
    fs::write(
        plugin_dir.join("plugin.toml"),
        r#"protocol_version = 3
id = "small-chat"
name = "群聊小窗测试"
version = "1"
entry = "python3 -c pass"
slots = ["main_view", "left_sidebar"]
[entries.rail]
icon = "blocks"
label = "小窗"
target = "main_view"
sidebar_mode = "plugin"
main_layout = "fixed"
hide_host_header = true
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime,
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let mut snapshot = host.snapshot("small-chat").unwrap();
    snapshot.state = PluginState::Running;
    let options: Vec<_> = (1..=6)
        .map(|i| json!({"value":format!("option-{i}"),"label":format!("选项 {i}")}))
        .collect();
    cx.update(gpui_kit::init);
    for (width, height, mode, queued) in [
        (820., 540., ThemeMode::Dark, 0),
        (1040., 670., ThemeMode::Light, 1),
        (1120., 720., ThemeMode::Dark, 3),
    ] {
        let rows: Vec<_> = (1..=queued)
            .map(|i| json!({"id":format!("queued-{i}"),"preview":"排队内容","remove_action_id":"remove"}))
            .collect();
        let root = if queued == 0 {
            json!({
                "kind":"column","grow":true,"gap":"none","children":[
                    {"kind":"scroll","grow":true,"children":[{"kind":"text","value":"消息"}]},
                    {"kind":"chat_composer","key":"composer","input_key":"draft","action_id":"send","value":"",
                     "controls":[{"kind":"question","id":"question","actor":"执行者-1","title":"确认执行方式",
                       "questions":[{"id":"choice","prompt":"选择执行方案","allow_custom":true,
                         "options":[{"value":"a","label":"方案一"},{"value":"b","label":"方案二"}]}],
                       "submit_action_id":"answer","skip_action_id":"skip"}],
                     "trailing_actions":[{"kind":"button","label":"发送","action_id":"send"}]}
                ]
            })
        } else {
            json!({
                "kind":"column","key":"root","grow":true,"gap":"none","children":[
                    {"kind":"box","min_height":40,"children":[{"kind":"text","value":"群聊"}]},
                    {"kind":"scroll","key":"chat_scroll","grow":true,"children":[
                        {"kind":"text","value":"第一条可见消息"}
                    ]},
                    {"kind":"chat_composer","key":"composer","input_key":"draft","action_id":"send",
                     "value":"草稿 1\n草稿 2\n草稿 3\n草稿 4\n草稿 5\n草稿 6",
                     "rows":1,"max_rows":6,"allow_images":true,
                     "controls":[
                         {"kind":"question","id":"question","title":"两题待回答","questions":[
                             {"id":"choice","prompt":"任选多项","multi_select":true,"options":options},
                             {"id":"secret","prompt":"补充密钥","secret":true}
                         ],"submit_action_id":"answer","skip_action_id":"skip"},
                         {"kind":"approval","id":"approval","title":"待审批","options":[]}
                     ],
                     "next_control_action_id":"next",
                     "queue":{"title":"待发送","items":rows},
                     "leading_actions":[{"kind":"button","label":"添加图片","icon":"image","icon_only":true,
                         "tone":"secondary","pick_images_for_key":"draft"}],
                     "trailing_actions":[
                         {"kind":"button","label":"排队","tone":"secondary","action_id":"queue"},
                         {"kind":"button","label":"插话","tone":"primary","action_id":"steer"},
                         {"kind":"button","label":"发送","tone":"primary","action_id":"send"}
                     ],
                     "footer":{"kind":"text","value":"底栏状态"}
                    }
                ]
            })
        };
        snapshot
            .views
            .insert(PluginSlot::MainView, serde_json::from_value(root).unwrap());
        let catalog = PluginCatalog {
            scan: 1,
            plugins: BTreeMap::from([("small-chat".into(), Arc::new(snapshot.clone()))]),
            ..Default::default()
        };
        let handle = cx.open_window(size(px(width), px(height)), |window, cx| {
            let mut view =
                TetherWindow::loading(window, cx, View::Plugin("small-chat".into()), false);
            Theme::change(mode, None, cx);
            super::Palette::current(cx).apply(cx);
            cx.set_reduce_motion(true);
            view.sync_plugin_catalog(catalog, window, cx);
            view
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        draw(&mut visual);
        if queued == 0 {
            let body = visual.debug_bounds("question-scroll").unwrap();
            let option = visual.debug_bounds("question-option:0:2").unwrap();
            visual.simulate_event(ScrollEvent {
                position: body.center(),
                delta: ScrollDelta::Pixels(point(px(0.), body.center().y - option.center().y)),
                modifiers: Default::default(),
                touch_phase: TouchPhase::Moved,
                source: Default::default(),
            });
            click(&mut visual, "question-option:0:2");
            draw(&mut visual);
            let input = visual.debug_bounds("question-input:0").unwrap();
            let submit = visual.debug_bounds("question-submit").unwrap();
            let body = visual.debug_bounds("question-scroll").unwrap();
            let controls = visual.debug_bounds("composer-controls").unwrap();
            let actor = visual.update(|window, _| {
                texts(window)
                    .into_iter()
                    .rev()
                    .find(|t| t.text() == "执行者-1")
                    .unwrap()
                    .bounds()
            });
            assert!(
                actor.top() >= controls.top() && actor.bottom() <= body.top(),
                "{actor:?} {controls:?} {body:?}"
            );
            assert!(
                input.top() >= body.top() && input.bottom() + px(3.) <= body.bottom(),
                "{input:?} {body:?}"
            );
            assert_eq!(submit.intersect(&controls), submit);
            assert!(submit.top() >= body.bottom());
            continue;
        }
        let timeline = visual.debug_bounds("plugin-node:scroll").unwrap();
        let editor = visual.debug_bounds("plugin-node:textarea").unwrap();
        let frame = visual.debug_bounds("composer").unwrap();
        visual.update(|window, cx| {
            let viewport = gpui_kit::Bounds::new(Default::default(), window.viewport_size());
            let scale = window.scale_factor();
            let quads = window.painted_quads();
            for label in ["添加图片", "排队", "插话", "发送"] {
                let button = snapshots(window)
                    .into_iter()
                    .find(|item| item.label() == Some(label))
                    .unwrap();
                let bounds = button.bounds();
                assert!(button.visible(), "{width}×{height} 隐藏了 {label}");
                assert_eq!(bounds.intersect(&viewport), bounds, "{label} 被窗口裁切");
                assert_eq!(bounds.intersect(&frame), bounds, "{label} 超出输入框");
                let painted = bounds.scale(scale);
                assert_eq!(
                    painted_bounds(quads.iter().filter(|quad| quad.bounds == painted)),
                    Some(painted),
                    "{label} 被祖先滚动区裁切"
                );
            }
            if mode == ThemeMode::Dark {
                let palette = super::Palette::current(cx);
                let indicator =
                    gpui_kit::Bounds::new(Default::default(), size(px(14.), px(14.))).scale(scale);
                assert!(
                    quads.iter().any(|quad| {
                        quad.bounds.size == indicator.size
                            && quad.border_color == palette.text_secondary
                    }),
                    "暗色问答应使用高对比度选项边框"
                );
            }
            for label in ["第一条可见消息", "底栏状态"] {
                assert!(texts(window)
                    .iter()
                    .any(|item| item.visible() && item.text() == label));
            }
        });
        assert!(timeline.size.height >= px(100.), "消息流只剩 {timeline:?}");
        assert!(editor.size.height >= px(110.), "六行草稿未展开：{editor:?}");
        let body = visual.debug_bounds("question-scroll").unwrap();
        visual.simulate_event(ScrollEvent {
            position: body.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-400.))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: Default::default(),
        });
        click(&mut visual, "question-option:1:0");
        draw(&mut visual);
        let input = visual.debug_bounds("question-input:1").unwrap();
        let body = visual.debug_bounds("question-scroll").unwrap();
        let submit = visual.debug_bounds("question-submit").unwrap();
        assert_eq!(
            input.intersect(&body),
            input,
            "展开的输入框被问答滚动区裁切"
        );
        assert!(input.bottom() <= submit.top(), "输入框伸入问答提交栏");
    }
}

#[gpui_kit::test]
fn chat_message_only_shows_thinking_for_the_current_empty_turn(cx: &mut TestAppContext) {
    use tether_core::{RuntimeEvent, SessionEvent, SessionEventKind, SessionOrigin, SessionStatus};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("chat");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("plugin.toml"),
        r#"
protocol_version=3
id="chat"
name="对话"
version="1"
entry="python3 main.py"
slots=["main_view"]
[entries.rail]
icon="file"
label="对话"
target="main_view"
"#,
    )
    .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime.register_runner(Arc::new(SettingsRunner));
    let workspace = runtime
        .add_workspace(dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "settings-runner",
            SessionOrigin::Local,
            "来源",
            None,
            None,
        )
        .unwrap();
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let mut snapshot = host.snapshot("chat").unwrap();
    snapshot.state = PluginState::Running;
    let event = |id: &str, request: &str, kind| {
        RuntimeEvent::SessionEventAppended(SessionEvent {
            id: id.into(),
            session_id: session.id.clone(),
            request_id: Some(request.into()),
            timestamp_ms: 1,
            kind,
        })
    };
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1000.), px(600.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugin("chat".into()), false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.state.select(&runtime, &session.id).unwrap();
        view.state.active_mut().unwrap().session.status = SessionStatus::Running;
        for request in ["old", "live"] {
            view.state
                .apply_event(
                    &runtime,
                    event(
                        request,
                        request,
                        SessionEventKind::Prompt {
                            sender: "你".into(),
                            text: "继续".into(),
                            images: vec![],
                        },
                    ),
                    false,
                )
                .unwrap();
        }
        view.runtime = Some(runtime.clone());
        view.sync_plugin_catalog(
            PluginCatalog {
                scan: 1,
                plugins: BTreeMap::from([("chat".into(), Arc::new(snapshot))]),
                ..Default::default()
            },
            window,
            cx,
        );
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let render =
        |visual: &mut VisualTestContext, request: &str, mut node: Value, body, thinking| {
            node["kind"] = json!("chat_message");
            node["role"] = json!("assistant");
            node["card_tone"] = json!("info");
            if node.get("sender").is_none() {
                node["sender"] = json!({"name":"成员"});
            }
            node["timestamp"] = json!("11:49");
            node["tags"] = json!([{"kind":"text","value":"消息标签"}]);
            node["source_turn"] = json!({"session_id": session.id, "request_id": request});
            handle
                .update(visual, |view, _, cx| {
                    let snapshot =
                        Arc::make_mut(&mut view.plugins.cards.get_mut("chat").unwrap().snapshot);
                    snapshot.views.insert(
                        PluginSlot::MainView,
                        serde_json::from_value(node.clone()).unwrap(),
                    );
                    cx.notify();
                })
                .unwrap();
            draw(visual);
            assert!(visual.debug_bounds("chat-message-header").is_some());
            assert_eq!(
                visual.debug_bounds("chat-message-body").is_some(),
                body,
                "{node}"
            );
            assert_eq!(
                visual.debug_bounds("chat-message-thinking").is_some(),
                thinking,
                "{node}"
            );
        };
    render(&mut visual, "live", json!({"blocks":[]}), false, false);
    render(
        &mut visual,
        "live",
        json!({"blocks":[{"kind":"turn_stream","session_id":session.id,"request_id":"live","include":[]}]}),
        false,
        false,
    );
    render(
        &mut visual,
        "old",
        json!({"surface":"elevated","copy_text":"仅正文","blocks":[
            {"kind":"diff","key":"review","path":"demo.rs","old_text":"原文","new_text":"修改","collapsed":true},
            {"kind":"terminal","key":"log","command":"cargo check","output":"构建输出","exit_code":0,"truncated":true},
            {"kind":"plan","entries":[{"content":"测试","status":"completed","priority":"high"},{"content":"发布","status":"pending"}]},
            {"kind":"custom","node":{"kind":"row","children":[{"kind":"text","value":"扩展内容"}]}}
        ]}),
        true,
        false,
    );
    for label in ["扩展内容", "计划 · 1/2 已完成", "退出码 0", "内容已截断"] {
        wait_for_plugin_text(&mut visual, label);
    }
    let copy = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("复制回复"))
            .unwrap()
            .bounds()
    });
    visual.simulate_click(copy.center(), Default::default());
    assert_eq!(
        visual.read_from_clipboard().unwrap().text().as_deref(),
        Some("仅正文")
    );
    click(&mut visual, "block-fold:diff");
    wait_for_plugin_text(&mut visual, "        1 + 修改");
    click(&mut visual, "block-fold:terminal");
    wait_for_plugin_text(&mut visual, "        1 + 修改");
    render(&mut visual, "old", json!({}), false, false);
    assert!(visual.debug_bounds("avatar-generated").is_none());
    wait_for_plugin_text(&mut visual, "消息标签");
    render(
        &mut visual,
        "old",
        json!({"sender":{"name":"成员","icon":"bot","avatar_seed":"规划者","avatar_shape":"circle"}}),
        false,
        false,
    );
    let avatar = visual.debug_bounds("chat-avatar").unwrap();
    assert_eq!(visual.debug_bounds("avatar-generated"), Some(avatar));
    render(&mut visual, "old", json!({"content":"  \n "}), false, false);
    render(
        &mut visual,
        "live",
        json!({"process_groups":[]}),
        false,
        false,
    );
    render(&mut visual, "live", json!({"content":"  \n "}), true, true);
    wait_for_plugin_text(&mut visual, "正在思考…");
    render(
        &mut visual,
        "live",
        json!({"status_detail":"正在读取"}),
        true,
        true,
    );
    wait_for_plugin_text(&mut visual, "正在读取");
    for node in [
        json!({"images":[{"path":dir.path().join("preview.png")}]}),
        json!({"reply_to":{"label":"上文"}}),
        json!({"changed_files":["changed.txt"]}),
        json!({"content":"正文"}),
    ] {
        render(&mut visual, "live", node, true, false);
    }
    render(
        &mut visual,
        "old",
        json!({"actions":[{"kind":"button","label":"重试","action_id":"retry"}]}),
        false,
        false,
    );
    wait_for_plugin_text(&mut visual, "重试");
    render(
        &mut visual,
        "old",
        json!({"status_detail":"已停止"}),
        true,
        false,
    );
    let bounds = visual.debug_bounds("chat-message-body").unwrap();
    let status = visual.update(|w, _| {
        texts(w)
            .into_iter()
            .find(|t| t.text() == "已停止")
            .unwrap()
            .bounds()
    });
    assert!((bounds.center().y - status.center().y).abs() <= px(2.));
    handle
        .update(&mut visual, |view, _, cx| {
            view.state
                .apply_event(
                    &runtime,
                    event(
                        "thought",
                        "live",
                        SessionEventKind::ThoughtDelta {
                            text: "新思路".into(),
                        },
                    ),
                    false,
                )
                .unwrap();
            cx.notify();
        })
        .unwrap();
    render(&mut visual, "live", json!({}), true, false);
    render(
        &mut visual,
        "live",
        json!({"status_detail":"待审批","status_tone":"warning"}),
        true,
        false,
    );
    wait_for_plugin_text(&mut visual, "待审批");
}

#[gpui_kit::test]
fn hover_actions_stay_outside_stopped_and_empty_message_bubbles(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("messages");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "messages"
name = "消息操作"
version = "1"
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
target = "main_view"
label = "消息"
icon = "file"
"#,
    )
    .unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json, sys
card = {"kind":"chat_message","role":"assistant","card_tone":"info","sender":{"name":"成员"},
        "timestamp":"11:49","status_detail":"已停止","actions_visibility":"hover","actions":[
    {"kind":"button","label":"回复","icon":"reply","icon_only":False,"tone":"ghost","size":"xs",
     "action_id":"reply","payload":{"group_id":"group","msg_id":1}},
    {"kind":"button","label":"查看原会话","icon":"external-link","icon_only":False,"tone":"ghost","size":"xs",
     "action_id":"open_session","payload":{"session_id":"source"}}
]}
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "ui.action":
        params = frame["params"]
        if params["action_id"] == "reply" and params["payload"]["msg_id"] == 1:
            del card["status_detail"]
            card["timestamp"] = "11:50"
        elif params["action_id"] == "open_session":
            card["content"] = params["payload"]["session_id"]
    elif frame.get("event") != "host.init":
        continue
    print(json.dumps({"event":"ui.render","params":{"slot":"main_view","root":card}}),flush=True)
"#,
    )
    .unwrap();
    let handle = start_panel_fixture(cx, dir.path(), View::Plugin("messages".into()), px(900.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "已停止");
    let bubble = visual.debug_bounds("chat-message-body").unwrap();
    let status = visual.update(|window, _| {
        texts(window)
            .into_iter()
            .find(|item| item.text() == "已停止")
            .unwrap()
            .bounds()
    });
    assert!((bubble.center().y - status.center().y).abs() <= px(2.));
    let hover = |visual: &mut VisualTestContext| {
        let header = visual.debug_bounds("chat-message-header").unwrap();
        visual.simulate_mouse_move(header.center(), None, Default::default());
        draw(visual);
        visual.update(|window, _| {
            let items = snapshots(window);
            ["回复", "查看原会话"].map(|label| {
                items
                    .iter()
                    .find(|item| item.visible() && item.label() == Some(label))
                    .unwrap()
                    .bounds()
            })
        })
    };
    let [reply, open] = hover(&mut visual);
    assert_eq!(visual.debug_bounds("chat-message-body"), Some(bubble));
    assert!(reply.top() >= bubble.bottom() && open.top() >= bubble.bottom());
    visual.simulate_mouse_move(reply.center(), None, Default::default());
    draw(&mut visual);
    visual.simulate_click(reply.center(), Default::default());
    wait_for_plugin_text(&mut visual, "11:50");

    let [_, open] = hover(&mut visual);
    assert!(visual.debug_bounds("chat-message-body").is_none());
    visual.simulate_mouse_move(open.center(), None, Default::default());
    draw(&mut visual);
    visual.simulate_click(open.center(), Default::default());
    wait_for_plugin_text(&mut visual, "source");
}

#[gpui_kit::test]
fn chat_message_shares_copy_disclosures_and_turn_projection_across_slots(cx: &mut TestAppContext) {
    use tether_core::{
        RuntimeEvent, Session, SessionEvent, SessionEventKind, SessionOrigin, SessionStatus,
        Workspace,
    };

    let dir = tempfile::tempdir().unwrap();
    let source_workspace = dir.path().join("source");
    fs::create_dir(&source_workspace).unwrap();
    fs::write(source_workspace.join("changed.txt"), "原会话工作区").unwrap();
    let store = SqliteStore::open_in_memory().unwrap();
    for (id, path) in [
        ("source", source_workspace),
        ("current", dir.path().to_owned()),
    ] {
        store
            .create_workspace(&Workspace {
                id: id.into(),
                name: id.into(),
                path,
                access_mode: AccessMode::ReadOnly,
                default_runner: None,
                group_id: None,
                sort_order: 0,
            })
            .unwrap();
    }
    for (id, timestamp, unread) in [("source", 1, true), ("current", 2, false)] {
        store
            .create_session(&Session {
                id: id.into(),
                workspace_id: id.into(),
                runner_id: "fixture".into(),
                title: id.into(),
                owner_plugin: None,
                origin: SessionOrigin::Local,
                title_customized: false,
                has_bot_prompt: false,
                status: SessionStatus::Completed,
                external_session_id: None,
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                unread,
                created_at_ms: timestamp,
                updated_at_ms: timestamp,
                last_attention_at_ms: None,
            })
            .unwrap();
    }
    let event = |id: &str, request: &str, kind| SessionEvent {
        id: id.into(),
        session_id: "source".into(),
        request_id: Some(request.into()),
        timestamp_ms: 3,
        kind,
    };
    for entry in [
        event(
            "history-thought",
            "history",
            SessionEventKind::ThoughtDelta {
                text: "历史思考\n完整历史详情".into(),
            },
        ),
        event(
            "history-tool",
            "history",
            SessionEventKind::ToolCall {
                tool_name: "历史工具".into(),
                summary: "历史工具详情".into(),
                ok: Some(true),
                call_id: None,
                kind: None,
                status: None,
                locations: vec![],
                content: vec![],
            },
        ),
        event(
            "history-plan",
            "history",
            SessionEventKind::Plan {
                entries: vec![tether_core::PlanEntry {
                    content: "历史计划".into(),
                    status: tether_core::PlanStatus::InProgress,
                    priority: None,
                }],
            },
        ),
        event(
            "history-end",
            "history",
            SessionEventKind::Completed {
                summary: String::new(),
                changed_files: vec!["changed.txt".into()],
            },
        ),
    ] {
        store.append_event(&entry).unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let plugin_dir = dir.path().join("message-test");
    fs::create_dir(&plugin_dir).unwrap();
    fs::write(
        plugin_dir.join("plugin.toml"),
        r#"
protocol_version = 3
id = "message-test"
name = "消息测试"
version = "1"
entry = "python3 -c pass"
slots = ["main_view", "modal"]
[entries.rail]
target = "main_view"
icon = "file"
label = "消息测试"
sidebar_mode = "none"
main_layout = "fixed"
"#,
    )
    .unwrap();
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let mut snapshot = host.snapshot("message-test").unwrap();
    snapshot.state = PluginState::Running;
    let mut history = json!({
        "kind":"chat_message","key":"history","role":"assistant","surface":"elevated","card_tone":"info",
        "blocks":[{"kind":"turn_stream","session_id":"source","request_id":"history","key":"steps","include":["plan","process","process"]},
                  {"kind":"text","text":"历史正文"},
                  {"kind":"turn_stream","session_id":"source","request_id":"history","key":"files","include":["changed_files"]},
                  {"kind":"turn_stream","session_id":"current","request_id":"history"},
                  {"kind":"turn_stream","session_id":"deleted","request_id":"history"}],
        "collapsed":true,"collapsed_preview":"折叠的历史摘要"
    });
    let mut live = json!({
        "kind":"chat_message","key":"live","role":"assistant","blocks":[
            {"kind":"turn_stream","session_id":"source","request_id":"live","include":["process"]},
            {"kind":"text","text":"流式轮次正文"}],"collapsed":true,
    });
    let explicit = json!({
        "kind":"chat_message","key":"explicit","role":"assistant","appearance":"compact",
        "sender":{"name":"执行者","avatar_tone":"info","badges":[
            {"label":"最高档","tone":"accent"},{"label":"已完成","tone":"success"}
        ]},
        "directions":["执行者 → 全体成员","执行者 ↩ 你"],
        "collapsed":true,"collapsed_preview":"紧凑摘要","content":"展开后的正文",
        "source_turn":{"session_id":"source","request_id":"history"},"changed_files":[],
        "process_groups":[{"id":"manual","live":true,"at_tail":true,"items":[
            {"kind":"thought","text":"显式思考"},
            {"kind":"tool_call","id":"0","tool_name":"验证","summary":"显式工具详情","ok":null,
             "tool_kind":"execute","status":"completed","content":[{"type":"terminal","command":"test","output":"输出","exit_code":0}]}
        ]}],
    });
    let mut expanded = explicit.clone();
    expanded["collapsed"] = json!(false);
    expanded["changed_files"] = json!(["compact.rs"]);
    let msg = |wire| serde_json::from_value::<tether_plugins::UiNode>(wire).unwrap();
    snapshot.views.insert(PluginSlot::MainView, msg(json!({
        "kind":"column","children":[
            {"kind":"chat_message","key":"user","role":"user","content":"可选择的群聊输入","copy_text":"群聊原文",
             "card_tone":"accent","actions_visibility":"hover","timestamp":"12:43"},
            {"kind":"row","reveal_on_hover":true,"children":[{"kind":"text","value":"父容器悬停"}]},
            history,
            live
        ]
    })));
    snapshot.views.insert(PluginSlot::Modal, msg(explicit));
    let catalog = PluginCatalog {
        scan: 1,
        plugins: BTreeMap::from([("message-test".into(), Arc::new(snapshot))]),
        ..Default::default()
    };
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(1060.), px(720.)), |window, cx| {
        let mut view =
            TetherWindow::loading(window, cx, View::Plugin("message-test".into()), false);
        view.state = ConsoleState::load(&runtime).unwrap();
        let source = view
            .state
            .sessions
            .iter()
            .find(|row| row.session.id == "source")
            .unwrap();
        assert!(source.events().is_empty());
        assert!(source.session.unread);
        view.runtime = Some(runtime.clone());
        cx.set_reduce_motion(true);
        view.sync_plugin_catalog(catalog, window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "折叠的历史摘要");
    handle
        .read_with(&visual, |view, _| {
            let source = view
                .state
                .sessions
                .iter()
                .find(|row| row.session.id == "source")
                .unwrap();
            assert!(source.events().is_empty(), "折叠消息无需加载来源时间线");
        })
        .unwrap();
    history["collapsed"] = json!(false);
    live["collapsed"] = json!(false);
    handle
        .update(&mut visual, |view, _, cx| {
            let snapshot =
                Arc::make_mut(&mut view.plugins.cards.get_mut("message-test").unwrap().snapshot);
            let root = snapshot.views.get_mut(&PluginSlot::MainView).unwrap();
            assert!(root.patch_by_key("history", msg(history)));
            assert!(root.patch_by_key("live", msg(live)));
            cx.notify();
        })
        .unwrap();
    wait_for_plugin_text(&mut visual, "历史正文");
    wait_for_plugin_text(&mut visual, "历史计划");
    handle
        .read_with(&visual, |view, _| {
            assert_eq!(view.state.active().unwrap().session.id, "current");
            assert!(
                view.state
                    .sessions
                    .iter()
                    .find(|row| row.session.id == "source")
                    .unwrap()
                    .session
                    .unread
            );
        })
        .unwrap();

    let message = visual.debug_bounds("local-prompt-text").unwrap();
    let actions = |visual: &mut VisualTestContext| {
        visual.update(|window, _| {
            let painted = texts(window);
            ["12:43", "父容器悬停"]
                .map(|label| painted.iter().any(|t| t.visible() && t.text() == label))
        })
    };
    assert_eq!(actions(&mut visual), [true, false]);
    visual.simulate_mouse_move(message.center(), None, Default::default());
    draw(&mut visual);
    assert_eq!(actions(&mut visual), [true, true]);
    let copy = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("复制消息"))
            .unwrap()
            .bounds()
    });
    visual.simulate_click(copy.center(), Default::default());
    assert_eq!(
        visual.read_from_clipboard().unwrap().text().as_deref(),
        Some("群聊原文")
    );

    click(&mut visual, "process-group:history-thought");
    click(&mut visual, "disclosure:history-tool");
    wait_for_plugin_text(&mut visual, "历史工具详情");
    let changed_file = visual.debug_bounds("changed-file:0").unwrap();
    visual.simulate_mouse_down(
        changed_file.center(),
        MouseButton::Right,
        Default::default(),
    );
    visual.simulate_mouse_up(
        changed_file.center(),
        MouseButton::Right,
        Default::default(),
    );
    visual.run_until_parked();
    draw(&mut visual);
    assert!(
        visual.update(|window, _| snapshots(window).into_iter().any(|item| {
            item.label() == Some("在 Finder 中显示") && item.disabled() != Some(true)
        }))
    );
    visual.simulate_keystrokes("escape");

    handle
        .update(&mut visual, |view, window, cx| {
            let mut source = view
                .state
                .sessions
                .iter()
                .find(|row| row.session.id == "source")
                .unwrap()
                .session
                .clone();
            source.status = SessionStatus::Running;
            view.sync_events(
                [
                    RuntimeEvent::SessionUpserted(source),
                    RuntimeEvent::SessionEventAppended(event(
                        "live-thought",
                        "live",
                        SessionEventKind::ThoughtDelta {
                            text: "实时思考".into(),
                        },
                    )),
                    RuntimeEvent::SessionEventAppended(event(
                        "live-tool",
                        "live",
                        SessionEventKind::ToolCall {
                            tool_name: "实时工具".into(),
                            summary: "运行中的步骤".into(),
                            ok: None,
                            call_id: None,
                            kind: None,
                            status: None,
                            locations: vec![],
                            content: vec![],
                        },
                    )),
                ]
                .into_iter(),
                window,
                cx,
            );
        })
        .unwrap();
    wait_for_plugin_text(&mut visual, "正在执行 · 实时工具 运行中的步骤");

    let mut opened = plugin_call(
        handle,
        &mut visual,
        "message-test",
        "ui.set_modal",
        json!({"open":true,"title":"历史消息"}),
    );
    visual.run_until_parked();
    assert!(opened.try_recv().unwrap().is_ok());
    wait_for_plugin_text(&mut visual, "紧凑摘要");
    visual.update(|window, _| {
        let labels = texts(window);
        for pair in [["最高档", "已完成"], ["执行者 → 全体成员", "执行者 ↩ 你"]]
        {
            let [first, second] = pair.map(|name| {
                labels
                    .iter()
                    .find(|entry| entry.visible() && entry.text() == name)
                    .unwrap()
            });
            assert_ne!(
                first.path(),
                second.path(),
                "消息标签应有独立的辅助功能标识"
            );
        }
    });
    assert!(!visual.update(|window, _| texts(window)
        .iter()
        .any(|item| item.visible() && item.text() == "展开后的正文")));
    handle
        .update(&mut visual, |view, _, cx| {
            let snapshot =
                Arc::make_mut(&mut view.plugins.cards.get_mut("message-test").unwrap().snapshot);
            assert!(snapshot
                .views
                .get_mut(&PluginSlot::Modal)
                .unwrap()
                .patch_by_key("explicit", msg(expanded)));
            cx.notify();
        })
        .unwrap();
    wait_for_plugin_text(&mut visual, "展开后的正文");
    visual.simulate_mouse_move(point(px(12.), px(60.)), None, Default::default());
    for mode in [
        gpui_kit::component::ThemeMode::Light,
        gpui_kit::component::ThemeMode::Dark,
    ] {
        visual.update(|_, cx| {
            gpui_kit::component::Theme::change(mode, None, cx);
            super::Palette::current(cx).apply(cx);
        });
        draw(&mut visual);
        visual.update(|window, cx| {
            let palette = super::Palette::current(cx);
            let scale = window.scale_factor();
            let label = texts(window)
                .into_iter()
                .find(|item| item.visible() && item.text() == "compact.rs")
                .unwrap();
            let label_center = label.bounds().scale(scale).center();
            let quads = window.painted_quads();
            let pill = quads
                .iter()
                .find(|quad| {
                    quad.bounds.contains(&label_center)
                        && quad.bounds.size.height == size(px(0.), px(25.)).scale(scale).height
                        && quad.background == palette.surface_bg.into()
                })
                .expect("紧凑卡中的文件药丸应有独立背景");
            assert!(
                quads.iter().any(|quad| {
                    quad.bounds == pill.bounds && quad.border_color == palette.hairline
                }),
                "{mode:?} 紧凑卡中的文件药丸需要边框"
            );
        });
    }
    click(&mut visual, "process-group:manual");
    assert!(visual.debug_bounds("disclosure:6:manual/index:0").is_some());
    click(&mut visual, "disclosure:6:manual/id:0");
    wait_for_plugin_text(&mut visual, "显式工具详情");
    wait_for_plugin_text(&mut visual, "退出码 0");
    handle
        .update(&mut visual, |view, window, cx| {
            view.close_plugin_modal(window, cx);
        })
        .unwrap();
    draw(&mut visual);
    handle
        .read_with(&visual, |view, _| {
            assert!(view.plugins.cards["message-test"].widgets
                [&super::Surface::Slot(PluginSlot::Modal)]
                .message_disclosures
                .is_empty());
        })
        .unwrap();
}

#[gpui_kit::test]
fn chat_reading_column_aligns_list_markers_avatars_and_composer(cx: &mut TestAppContext) {
    use gpui_kit::component::{Theme, ThemeMode};
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("reading");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "reading"
name = "阅读排版测试"
version = "1"
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
target = "main_view"
label = "阅读"
icon = "file"
main_layout = "fixed"
hide_host_header = true
sidebar_mode = "none"
"#,
    )
    .unwrap();
    fs::write(plugin.join("main.py"), r#"
import json, sys
sender = {"name":"执行者", "model":"模型 A"}
items = [
    {"kind":"chat_message","key":"a","role":"assistant","sender":sender,"content":"首条"},
    {"kind":"chat_message","key":"b","role":"assistant","sender":sender,"content":"跟进"},
    {"kind":"chat_message","key":"c","role":"assistant","sender":sender,"reply_to":{"label":"引用"},
     "content":"1. `一`\n2. `二`\n3. `三`\n4. `四`\n\n- `无序`"},
]
root = {"kind":"column","grow":True,"gap":"none","children":[
    {"kind":"chat_timeline","items":items,"minimap":[{"id":"a","preview":"首条"},{"id":"c","preview":"末条"}]},
    {"kind":"chat_composer","input_key":"draft","value":"","action_id":"send"}]}
for line in sys.stdin:
    if json.loads(line).get("event") == "host.init":
        print(json.dumps({"event":"ui.render","params":{"slot":"main_view","root":root}}),flush=True)
"#).unwrap();
    let handle = start_panel_fixture(cx, dir.path(), View::Plugin("reading".into()), px(820.));
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_element(&mut visual, "chat-avatar");
    for (width, theme, limit) in [
        (820., ThemeMode::Light, None),
        (1080., ThemeMode::Dark, Some(740.)),
        (1450., ThemeMode::Dark, Some(900.)),
        (1450., ThemeMode::Light, Some(1180.)),
    ] {
        visual.simulate_resize(size(px(width), px(760.)));
        visual.update(|window, cx| {
            Theme::change(theme, Some(window), cx);
            if limit == Some(1180.) {
                crate::ui::palette::set_reading_width(tether_plugins::ReadingWidth::Wide, cx);
            }
        });
        draw(&mut visual);
        draw(&mut visual);
        let card = visual.debug_bounds("chat-message-body").unwrap();
        let avatar = visual.debug_bounds("chat-avatar").unwrap();
        let composer = visual.debug_bounds("composer").unwrap();
        assert_eq!(card.left(), composer.left());
        assert_eq!(card.right(), composer.right());
        if let Some(limit) = limit {
            assert_eq!(card.size.width, px(limit));
            assert_eq!(avatar.size.width, px(34.));
            assert_eq!(avatar.left(), card.left() - px(46.));
        } else {
            assert_eq!(avatar.size.width, px(22.));
            assert_eq!(avatar.left(), card.left());
        }
        if width >= 1450. {
            let rail = visual.debug_bounds("turn-minimap-trigger").unwrap();
            assert!((rail.left() - card.right() - px(24.)).abs() <= px(1.));
        }
        let first = visual.debug_bounds("chat-row:0").unwrap();
        let follow = visual.debug_bounds("chat-row:1").unwrap();
        let quote = visual.debug_bounds("chat-row:2").unwrap();
        assert_eq!(follow.top() - first.bottom(), px(6.));
        assert_eq!(quote.top() - follow.bottom(), px(18.));
        assert!(first.size.height - follow.size.height >= px(22.));
        visual.update(|window, cx| {
            // 行首内联代码的绘制起点反映真实标记列宽，覆盖有序与无序列表。
            let scale = window.scale_factor();
            let palette = super::Palette::current(cx);
            assert!(window
                .painted_quads()
                .iter()
                .any(|q| q.bounds == composer.scale(scale)
                    && q.background == palette.surface_bg.into()));
            let code = palette.md_code_bg;
            let card = card.scale(scale);
            let starts: std::collections::BTreeMap<_, _> = window
                .painted_quads()
                .into_iter()
                .filter(|q| q.background == code.into() && card.contains(&q.bounds.center()))
                .map(|q| {
                    (
                        q.bounds.top().0 as i32,
                        (q.bounds.left() - card.left()).0 / scale,
                    )
                })
                .collect();
            assert_eq!(starts.len(), 5, "{starts:?}");
            assert!(starts.values().all(|x| *x >= 44.), "{starts:?}");
        });
    }
}

#[gpui_kit::test]
fn chat_timeline_preserves_browsing_and_jumps_across_plugin_pages(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("timeline-test");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "timeline-test"
name = "聊天时间线测试"
version = "1"
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
target = "main_view"
icon = "file"
label = "时间线测试"
sidebar_mode = "none"
main_layout = "fixed"
"#,
    )
    .unwrap();
    fs::write(
        plugin.join("main.py"),
        r#"
import json, sys

def item(key):
    return {"kind":"box","key":key,"min_height":94,
            "children":[{"kind":"chat_message","key":f"msg-{key}","role":"assistant","content":key}]}

timeline = {
    "kind":"chat_timeline","key":"feed","anchor_key":"topic-a",
    "items":[item(str(i)) for i in range(10)],
    "minimap":[{"id":"older","preview":"历史页","loaded":False,
                "on_jump_unloaded_action_id":"load","on_jump_unloaded_payload":{"wanted":"older"}}]
              + [{"id":str(i),"preview":f"条目 {i}"} for i in range(10)],
    "header":[{"kind":"text","value":"页首"}],
    "footer":[{"kind":"text","value":"页尾"}],
}

def emit(method, **params):
    print(json.dumps({"event":method,"params":{"slot":"main_view",**params}}), flush=True)

for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    if event == "host.init":
        actions = [{"kind":"button","label":label,"action_id":action}
                   for action,label in [("append","追加"),("prepend","前插"),("a","话题 A"),("b","话题 B"),("add_missing","准备缺失目标"),("late","迟到的页面"),("history","浏览历史")]]
        emit("ui.render", root={"kind":"column","grow":True,"children":[
            {"kind":"row","children":actions},
            {"kind":"text","key":"receipt","value":"时间线已就绪"},timeline
        ]})
    elif event == "ui.action":
        action = frame["params"]["action_id"]
        if action == "append":
            key = "new-" + str(len(timeline["items"]))
            timeline["items"].append(item(key))
            timeline["minimap"].append({"id":key,"preview":"新消息"})
        elif action == "prepend":
            timeline["items"].insert(0,item("prepended"))
            timeline["minimap"].insert(1,{"id":"prepended","preview":"前插消息"})
        elif action == "load":
            assert frame["params"]["payload"] == {"wanted":"older"}
            timeline["items"].insert(0,item("older"))
            timeline["minimap"][0]["loaded"] = True
        elif action == "add_missing":
            timeline["minimap"][:0] = [
                {"id":"missing","preview":"已消失","loaded":False,"on_jump_unloaded_action_id":"missing"},
                {"id":"late","preview":"仍未加载","loaded":False,"on_jump_unloaded_action_id":"unchanged"},
            ]
        elif action == "missing":
            del timeline["minimap"][0]
        elif action == "late":
            timeline["items"].insert(0,item("late"))
            timeline["minimap"][0]["loaded"] = True
        elif action == "history":
            timeline["stick_to_bottom"] = False
        shown = timeline if action != "b" else {
            "kind":"chat_timeline","key":"feed","anchor_key":"topic-b",
            "presentation":"terminal","terminal_session_id":"unknown",
            "items":[],"empty_state":{"kind":"text","value":"另一话题暂无消息"},
            "minimap":[{"id":"past","preview":"话题 B 的历史","loaded":False,"on_jump_unloaded_action_id":"load"},
                       {"id":"recent","preview":"最近","loaded":False}],
        }
        emit("ui.render_patch", key="feed", node=shown)
        emit("ui.render_patch", key="receipt", node={"kind":"text","key":"receipt","value":f"完成 {action}"})
    elif event == "host.shutdown":
        break
"#,
    ).unwrap();
    let handle = start_panel_fixture(
        cx,
        dir.path(),
        View::Plugin("timeline-test".into()),
        px(920.),
    );
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "时间线已就绪");
    let handle_for = |visual: &mut VisualTestContext, anchor: &str| {
        handle
            .update(visual, |view, _, _| {
                view.plugins
                    .widgets_mut("timeline-test", super::Surface::Slot(PluginSlot::MainView))
                    .unwrap()
                    .timeline_views
                    .get_mut("key/feed")
                    .unwrap()
                    .get_mut(anchor)
                    .unwrap()
                    .viewport
                    .timeline_scroll
                    .clone()
            })
            .unwrap()
    };
    let scroll = handle_for(&mut visual, "topic-a");
    assert!(scroll.max_offset().y > px(300.));
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    let bounds = visual.debug_bounds("plugin-node:chat-timeline").unwrap();
    visual.simulate_event(ScrollEvent {
        position: bounds.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(300.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    let wheel_offset = scroll.offset().y;
    let track = visual.debug_bounds("timeline-scrollbar").unwrap();
    visual.simulate_click(
        point(track.center().x, track.top() + px(35.)),
        Default::default(),
    );
    draw(&mut visual);
    let browsing = scroll.offset().y;
    assert!(browsing > wheel_offset);
    let click_action = |visual: &mut VisualTestContext, label: &str, action: &str| {
        let position = visual.update(|window, _| {
            // 两次追加的回执相同，等待本次操作时不能命中旧帧的文字。
            gpui_kit::base::test_support::begin_frame(window);
            snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some(label) && item.visible())
                .unwrap()
                .bounds()
                .center()
        });
        visual.simulate_click(position, Default::default());
        wait_for_plugin_text(visual, &format!("完成 {action}"));
        draw(visual);
        draw(visual);
    };
    click_action(&mut visual, "追加", "append");
    assert_eq!(scroll.offset().y, browsing);
    click_action(&mut visual, "前插", "prepend");
    assert_eq!(scroll.offset().y, browsing - px(106.));
    hover_minimap(&mut visual);
    click(&mut visual, "turn-minimap:0");
    wait_for_plugin_text(&mut visual, "完成 load");
    draw(&mut visual);
    draw(&mut visual);
    let older = visual.update(|window, _| {
        texts(window)
            .into_iter()
            .find(|item| item.visible() && item.text() == "older")
            .unwrap()
            .bounds()
    });
    assert!((older.top() - bounds.top()).abs() < px(24.));
    hover_minimap(&mut visual);
    assert!(visual.debug_bounds("turn-minimap-active").is_some());
    click(&mut visual, "turn-minimap:4");
    draw(&mut visual);
    draw(&mut visual);
    let reading = scroll.offset().y;
    assert!(reading < px(-200.));
    click_action(&mut visual, "话题 B", "b");
    wait_for_plugin_text(&mut visual, "另一话题暂无消息");
    assert_eq!(handle_for(&mut visual, "topic-b").offset().y, px(0.));
    assert!(painted_thumb(&mut visual).is_none());
    assert!(visual.debug_bounds("turn-minimap").is_none());
    assert!(visual.update(|window, _| texts(window)
        .into_iter()
        .any(|item| item.visible() && item.text() == "当前显示结构化时间线")));
    assert!(visual.debug_bounds("turn-minimap-preview").is_none());
    hover_minimap(&mut visual);
    let past = visual.debug_bounds("turn-minimap:0").unwrap();
    visual.simulate_mouse_move(past.center(), None, Default::default());
    draw(&mut visual);
    assert!(visual.update(|window, _| texts(window)
        .iter()
        .any(|t| t.visible() && t.text().contains("话题 B 的历史"))));
    click_action(&mut visual, "话题 A", "a");
    assert!(visual.debug_bounds("turn-minimap-preview").is_none());
    assert_eq!(scroll.offset().y, reading);
    click_action(&mut visual, "准备缺失目标", "add_missing");
    hover_minimap(&mut visual);
    click(&mut visual, "turn-minimap:0");
    wait_for_plugin_text(&mut visual, "完成 missing");
    draw(&mut visual);
    assert_eq!(scroll.offset().y, reading);
    assert!(reading > -scroll.max_offset().y);
    hover_minimap(&mut visual);
    click(&mut visual, "turn-minimap:0");
    wait_for_plugin_text(&mut visual, "完成 unchanged");
    draw(&mut visual);
    assert_eq!(scroll.offset().y, reading);
    click_action(&mut visual, "迟到的页面", "late");
    assert_eq!(scroll.offset().y, reading - px(106.));
    assert!(scroll.offset().y > -scroll.max_offset().y);
    click_action(&mut visual, "浏览历史", "history");
    let thumb = painted_thumb(&mut visual).unwrap();
    visual.simulate_mouse_down(
        thumb.center(),
        gpui_kit::MouseButton::Left,
        Default::default(),
    );
    visual.simulate_mouse_up(
        bounds.bottom_right(),
        gpui_kit::MouseButton::Left,
        Default::default(),
    );
    draw(&mut visual);
    let page_bottom = scroll.offset().y;
    assert_eq!(page_bottom, -scroll.max_offset().y);
    click_action(&mut visual, "追加", "append");
    assert_eq!(scroll.offset().y, page_bottom);
    assert!(page_bottom > -scroll.max_offset().y);
}

#[gpui_kit::test]
fn agent_group_restores_the_loaded_page_and_its_anchor_after_switching_groups(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/agent-group");
    let plugin = dir.path().join("agent-group");
    fs::create_dir(&plugin).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        if entry.path().extension().is_some_and(|ext| ext == "py")
            || entry.file_name() == "plugin.toml"
        {
            fs::copy(entry.path(), plugin.join(entry.file_name())).unwrap();
        }
    }
    let status = std::process::Command::new("python3")
        .args([
            "-B",
            "-c",
            r#"
import sys
from store import Store

store = Store(sys.argv[1])
a = store.create_group("验收群 A", "test")
b = store.create_group("验收群 B", "test")
store.append_message(b["id"], "user", "你", "B-01")
for i in range(1, 34):
    store.append_message(a["id"], "user", "你", f"A-{i:02}")
"#,
        ])
        .arg(dir.path().join("plugin-data/agent-group"))
        .current_dir(&plugin)
        .status()
        .unwrap();
    assert!(status.success());

    let handle = start_panel_fixture(
        cx,
        dir.path(),
        View::Plugin("agent-group".into()),
        px(1080.),
    );
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "B-01");
    let select = |visual: &mut VisualTestContext, group: &str| {
        let position = visual.update(|window, _| {
            texts(window)
                .into_iter()
                .find(|item| {
                    item.visible() && item.text() == group && item.bounds().left() < px(270.)
                })
                .unwrap()
                .bounds()
                .center()
        });
        visual.simulate_click(position, Default::default());
    };
    select(&mut visual, "验收群 A");
    wait_for_plugin_text(&mut visual, "A-33");
    wait_for_plugin_element(&mut visual, "plugin-header-tools");
    wait_for_plugin_text(&mut visual, "0 成员");
    let tools_bounds = visual.debug_bounds("plugin-header-tools").unwrap();
    assert!(visual
        .debug_bounds("plugin-header-action:agent-group:view_options")
        .is_none());
    assert!(visual
        .debug_bounds("plugin-header-action:agent-group:members")
        .is_none());
    assert_eq!(
        visual.update(|window, _| snapshots(window)
            .iter()
            .filter(|s| s.visible()
                && matches!(s.label(), Some("协作画布" | "群聊协作")))
            .count()),
        0
    );
    let capsule_texts = visual.update(|window, _| {
        texts(window)
            .into_iter()
            .filter(|item| {
                item.visible()
                    && item.text() == "0 成员"
                    && tools_bounds.contains(&item.bounds().center())
            })
            .map(|item| item.bounds())
            .collect::<Vec<_>>()
    });
    assert!(
        !capsule_texts.is_empty(),
        "plugin-header-tools 中未找到 0 成员胶囊"
    );
    let first = capsule_texts[0];
    assert!(
        capsule_texts
            .iter()
            .all(|bounds| (bounds.left() - first.left()).abs() <= px(1.)
                && (bounds.top() - first.top()).abs() <= px(1.)),
        "plugin-header-tools 中存在重复位置的多枚 0 成员胶囊：{capsule_texts:?}"
    );
    for wanted in ["A-23", "A-13"] {
        hover_minimap(&mut visual);
        click(&mut visual, "turn-minimap:0");
        wait_for_plugin_text(&mut visual, wanted);
        draw(&mut visual);
        draw(&mut visual);
    }
    let anchor_top = |visual: &mut VisualTestContext| {
        let bounds = visual.debug_bounds("plugin-node:chat-timeline").unwrap();
        visual.update(|window, _| {
            texts(window)
                .into_iter()
                .find(|item| item.visible() && item.text() == "A-13")
                .unwrap()
                .bounds()
                .top()
                - bounds.top()
        })
    };
    let before_switch = anchor_top(&mut visual);
    // 锚点对齐整条消息，正文前还有外置时间、6px 间隔和气泡内边距。
    assert!(before_switch.abs() <= px(42.), "{before_switch:?}");
    select(&mut visual, "验收群 B");
    wait_for_plugin_text(&mut visual, "B-01");
    assert!(visual.debug_bounds("turn-minimap").is_none());
    select(&mut visual, "验收群 A");
    wait_for_plugin_text(&mut visual, "A-13");
    draw(&mut visual);
    assert!((anchor_top(&mut visual) - before_switch).abs() <= px(1.));
}

#[gpui_kit::test]
fn agent_group_capsule_and_gear_open_popover_and_command_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/agent-group");
    let plugin = dir.path().join("agent-group");
    fs::create_dir(&plugin).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        if entry.path().extension().is_some_and(|ext| ext == "py")
            || entry.file_name() == "plugin.toml"
        {
            fs::copy(entry.path(), plugin.join(entry.file_name())).unwrap();
        }
    }
    let status = std::process::Command::new("python3")
        .args([
            "-B",
            "-c",
            r#"
import sys
from store import Store

store = Store(sys.argv[1])
store.create_group("联调群", "test")
"#,
        ])
        .arg(dir.path().join("plugin-data/agent-group"))
        .current_dir(&plugin)
        .status()
        .unwrap();
    assert!(status.success());

    let handle = start_panel_fixture(
        cx,
        dir.path(),
        View::Plugin("agent-group".into()),
        px(1200.),
    );
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_element(&mut visual, "plugin-header-tools");
    wait_for_plugin_text(&mut visual, "0 成员");
    let tools_bounds = visual.debug_bounds("plugin-header-tools").unwrap();
    assert!(visual
        .debug_bounds("plugin-header-action:agent-group:view_options")
        .is_none());
    assert!(visual
        .debug_bounds("plugin-header-action:agent-group:members")
        .is_none());
    assert_eq!(
        visual.update(|window, _| snapshots(window)
            .iter()
            .filter(|s| s.visible()
                && matches!(s.label(), Some("协作画布" | "群聊协作")))
            .count()),
        0
    );

    // 点击唯一胶囊打开花名册浮卡
    let capsule = visual.update(|window, _| {
        texts(window)
            .into_iter()
            .find(|item| {
                item.visible()
                    && item.text() == "0 成员"
                    && tools_bounds.contains(&item.bounds().center())
            })
            .unwrap()
            .bounds()
            .center()
    });
    visual.simulate_click(capsule, Default::default());
    wait_for_plugin_text(&mut visual, "群聊成员");

    // 切到右侧协作画布面板，点击小齿轮升格到 command_tab 而非 modal_full
    plugin_call(
        handle,
        &mut visual,
        "agent-group",
        "ui.set_surface",
        json!({"entry_id":"view_options","mode":"panel","open":true}),
    )
    .try_recv()
    .unwrap()
    .unwrap();
    wait_for_plugin_text(&mut visual, "群聊协作");
    let gear = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|s| s.visible() && s.label() == Some("成员、设置与历史会话"))
            .unwrap()
            .bounds()
            .center()
    });
    visual.simulate_click(gear, Default::default());
    wait_for_plugin_text(&mut visual, "全部成员");
    assert!(visual.update(|window, _| {
        let items = snapshots(window);
        let labels: Vec<_> = items
            .iter()
            .filter(|s| s.visible())
            .filter_map(|s| s.label())
            .collect();
        ["全部成员", "群聊设置", "历史会话", "协作画布"]
            .into_iter()
            .all(|label| labels.contains(&label))
    }));
    handle
        .read_with(&visual, |view, _| {
            assert!(view.promoted_modal.is_none());
            let tabs = view.plugins.tabs(&view.view);
            assert_eq!(tabs.active.as_deref(), Some("agent-group"));
            assert_eq!(
                tabs.entries.get("agent-group").map(String::as_str),
                Some("view_options")
            );
            let tab = tabs
                .items
                .iter()
                .find(|item| item.plugin_id == "agent-group")
                .unwrap();
            assert_eq!(tab.title, "群聊协作");
        })
        .unwrap();
}

#[gpui_kit::test]
fn progress_rings_center_values_and_stack_captions_in_both_themes(cx: &mut TestAppContext) {
    use gpui_kit::component::{Theme, ThemeMode};
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("indicators");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "indicators"
name = "指标"
version = "1"
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
icon = "gauge"
label = "指标"
target = "main_view"
sidebar_mode = "none"
"#,
    )
    .unwrap();
    fs::write(plugin.join("main.py"), r##"
import json, sys
for line in sys.stdin:
    if json.loads(line).get("event") == "host.init":
        root = {"kind":"grid","columns":3,"children":[
            {"kind":"progress","variant":"circle","label":"同步比例","value":0.95,"value_label":"95%",
             "color":"#D97757","tone":"neutral","size":"sm","caption":"3小时后重置","tooltip":"本周同步比例 95%"},
            {"kind":"progress","variant":"circle","label":"当日额度","value":0,"value_label":"0%",
             "tone":"neutral","caption":"明日重置"},
            {"kind":"progress","variant":"circle","label":"读取中","tone":"info","value_label":"—"}
        ]}
        print(json.dumps({"event":"ui.render","params":{"slot":"main_view","root":root}}), flush=True)
"##).unwrap();
    let handle = start_panel_fixture(cx, dir.path(), View::Plugin("indicators".into()), px(840.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "同步比例");
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        visual.update(|window, cx| {
            Theme::change(mode, None, cx);
            super::Palette::current(cx).apply(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                super::tone_color(Some("neutral"), cx),
                Some(super::Palette::current(cx).text_primary)
            );
            assert_eq!(
                super::progress_color("#D97757"),
                gpui_kit::rgb(0xD97757).into()
            );
        });
        let small = visual.debug_bounds("plugin-progress-ring:sm").unwrap();
        let medium = visual.debug_bounds("plugin-progress-ring:md").unwrap();
        assert_eq!(small.size, size(px(40.), px(40.)));
        assert_eq!(medium.size, size(px(48.), px(48.)));
        visual.update(|window, _| {
            let texts = texts(window);
            let bounds = |label: &str| {
                texts
                    .iter()
                    .find(|entry| entry.visible() && entry.text() == label)
                    .unwrap_or_else(|| panic!("未显示 {label}"))
                    .bounds()
            };
            for (value, label, caption) in [
                ("95%", "同步比例", "3小时后重置"),
                ("0%", "当日额度", "明日重置"),
            ] {
                let value = bounds(value);
                let label = bounds(label);
                let caption = bounds(caption);
                assert!(value.bottom() < label.top() && label.bottom() <= caption.top());
                assert!((value.center().x - label.center().x).abs() <= px(1.));
                assert!((value.center().x - caption.center().x).abs() <= px(1.));
            }
            assert!(bounds("95%").right() < bounds("0%").left());
            assert!(bounds("0%").right() < bounds("—").left());
            assert!((bounds("95%").center().x - small.center().x).abs() <= px(1.));
            assert!((bounds("95%").center().y - small.center().y).abs() <= px(1.));
            assert!((bounds("0%").center().y - medium.center().y).abs() <= px(1.));
        });
    }
}

#[gpui_kit::test]
fn command_tab_hosts_diff_and_panel_drag_keeps_plugin_width(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        crate::ui::bind_diff_keys(cx);
    });
    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("review");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "review"
name = "审阅"
version = "1"
entry = "python3 main.py"
activation = "startup"
slots = ["command_tab", "right_panel"]
right_panel_width = 360
[[entries.header_actions]]
id = "toggle"
icon = "file-diff"
label = "切换审阅"
mode = "action"
"#,
    )
    .unwrap();
    fs::write(plugin.join("main.py"),r#"
import json, sys
def send(**frame):
    print(json.dumps(frame), flush=True)
def render(label, slot="command_tab"):
    panel = slot == "right_panel"
    root = dict(kind="column",grow=True,children=[
        dict(kind="text",value=label),
        dict(kind="diff_editor",key="file",path="hello.rs",original="let n = 1;",modified="let n = 2;",
             mode="unified" if panel else "split",grow=not panel,
             revision=3,save_action_id="save",change_action_id="change",payload=dict(path="old",extra=1))])
    send(event="ui.render",params=dict(slot=slot,root=root))
visible = False
tabs = 0
for line in sys.stdin:
    frame = json.loads(line)
    event = frame.get("event")
    p = frame.get("params",{})
    if event == "host.init":
        send(id=1,method="ui.set_command_tab",params=dict(open=True,title="Diff",icon="file-diff",badge="3",badge_tone="accent"))
    elif event == "ui.slot_state":
        if p["slot"] == "right_panel":
            visible = p["visible"]
            if visible:
                render("文件面板","right_panel")
        elif p["slot"] == "command_tab":
            tabs += 1
            if p["visible"]:
                render(f"进入审阅 {tabs}")
    elif event == "ui.action":
        if p["action_id"] == "toggle":
            send(id=2,method="ui.set_right_panel",params=dict(open=not visible))
            render("面板切换")
        else:
            assert p["source"] == "slot"
            expected = dict(path="hello.rs",extra=1,revision=3)
            if p["action_id"]=="change":
                assert p["payload"]["line"]==1 and p["payload"]["column"]>=1,p
                if p["payload"]["reason"]=="hunk":
                    continue
                expected.update(line=1,column=p["payload"]["column"],reason="dirty",
                                hunk_count=p["payload"]["hunk_count"],hunk_index=None)
                if p["payload"]["dirty"] != (p["slot"]=="command_tab"):
                    continue
            if p["slot"] == "right_panel":
                if p["action_id"] == "save":
                    assert p["payload"] == dict(expected,content="x"),p
                    render("右栏保存了标签页草稿","right_panel")
                else:
                    assert p["payload"] == dict(expected,dirty=False),p
                    render("右栏撤销了标签页编辑","right_panel")
                continue
            assert p["slot"] == "command_tab"
            if p["action_id"] == "change":
                assert p["payload"] == dict(expected,dirty=True),p
                render("有修改")
            else:
                assert p["payload"] == dict(expected,content="x"),p
                render("已保存")
    elif event == "host.shutdown":
        break
"#).unwrap();
    let handle = start_panel_fixture(cx, directory.path(), View::Command, px(1100.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "进入审阅 1");
    let call = |visual: &mut VisualTestContext, method, params| {
        plugin_call(handle, visual, "review", method, params)
            .try_recv()
            .unwrap()
            .unwrap()
    };
    assert_eq!(
        call(&mut visual, "app.get_state", json!({}))["command_tabs"],
        json!([{"plugin_id":"review","title":"Diff","active":true}])
    );
    assert!(visual.debug_bounds("plugin-command-tab").is_some());
    click(&mut visual, "diff-modified");
    visual.simulate_keystrokes("cmd-a");
    visual.simulate_input("x");
    // 不推进测试时钟，插件必须在 Diff 防抖到期前看到脏状态。
    wait_for_plugin_text(&mut visual, "有修改");
    visual.simulate_keystrokes("cmd-s");
    wait_for_plugin_text(&mut visual, "已保存");

    let viewport = visual.debug_bounds("plugin-tab-strip:viewport").unwrap();
    let position = point(viewport.left() + px(20.), viewport.center().y);
    visual.simulate_click(position, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-command-tab").is_none());
    call(
        &mut visual,
        "ui.set_command_tab",
        json!({"open":true,"focus":false}),
    );
    assert_eq!(
        call(&mut visual, "app.get_state", json!({}))["command_tabs"],
        json!([{"plugin_id":"review","title":"审阅","active":false}])
    );
    click(&mut visual, "plugin-tab:review");
    wait_for_plugin_text(&mut visual, "进入审阅 3");
    click(&mut visual, "plugin-header-action:review:toggle");
    wait_for_plugin_text(&mut visual, "文件面板");
    let editor = handle
        .update(&mut visual, |view, _, _| {
            let card = &view.plugins.cards["review"];
            let tab = &card.shared_diffs.editors["key/file"].editor;
            let panel = &card.widgets[&super::Surface::Slot(PluginSlot::RightPanel)].diffs
                ["key/file"]
                .editor;
            assert_ne!(tab.entity_id(), panel.entity_id());
            tab.entity_id()
        })
        .unwrap();
    assert_eq!(
        visual
            .debug_bounds("plugin-right-panel")
            .unwrap()
            .size
            .width,
        px(360.)
    );
    let drag = |visual: &mut VisualTestContext, x| {
        draw(visual);
        let start = visual.debug_bounds("panel-resize").unwrap().center();
        let end = point(px(x), start.y);
        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(
            start - point(px(12.), px(0.)),
            MouseButton::Left,
            Default::default(),
        );
        visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
        draw(visual);
        visual
            .debug_bounds("plugin-right-panel")
            .unwrap()
            .size
            .width
    };
    assert_eq!(
        call(&mut visual, "app.get_state", json!({}))["right_panel"]["mode"],
        "overlay"
    );
    let limit = drag(&mut visual, 1.);
    assert!(limit > px(360.) && limit < px(720.));
    assert_eq!(drag(&mut visual, 1050.), px(260.));
    let resized = drag(&mut visual, 700.);
    let grip = visual.debug_bounds("panel-resize").unwrap();
    assert!(
        (grip.center().x - px(700.)).abs() <= px(1.),
        "{resized:?} {grip:?}"
    );
    click(&mut visual, "plugin-header-action:review:toggle");
    let deadline = Instant::now() + Duration::from_secs(5);
    while visual.debug_bounds("plugin-right-panel").is_some() {
        visual.run_until_parked();
        draw(&mut visual);
        assert!(Instant::now() < deadline);
    }
    visual.simulate_resize(size(px(1800.), px(600.)));
    call(&mut visual, "ui.set_right_panel", json!({"open":true}));
    draw(&mut visual);
    assert_eq!(
        visual
            .debug_bounds("plugin-right-panel")
            .unwrap()
            .size
            .width,
        resized
    );
    assert_eq!(
        call(&mut visual, "app.get_state", json!({}))["right_panel"]["mode"],
        "docked"
    );
    assert_eq!(drag(&mut visual, 10.), px(600.));
    let threshold = px(crate::ui::RAIL_WIDTH
        + crate::ui::SIDEBAR_WIDTH
        + 2. * crate::ui::GAP
        + 600.
        + 640.
        + 2.);
    visual.simulate_resize(size(threshold - px(1.), px(600.)));
    draw(&mut visual);
    assert_eq!(
        call(&mut visual, "app.get_state", json!({}))["right_panel"]["mode"],
        "overlay"
    );
    visual.simulate_resize(size(threshold, px(600.)));
    draw(&mut visual);
    assert_eq!(
        call(&mut visual, "app.get_state", json!({}))["right_panel"]["mode"],
        "docked"
    );
    call(&mut visual, "ui.set_right_panel", json!({"open":false}));
    click(&mut visual, "plugin-tab-close:review");
    draw(&mut visual);
    assert_eq!(
        call(&mut visual, "app.get_state", json!({}))["command_tabs"],
        json!([])
    );
    assert!(visual.debug_bounds("plugin-command-tab").is_none());
    call(&mut visual, "ui.set_right_panel", json!({"open":true}));
    wait_for_plugin_text(&mut visual, "文件面板");
    handle
        .update(&mut visual, |view, _, _| {
            let current = &view.plugins.cards["review"].shared_diffs.editors["key/file"];
            assert_eq!(current.editor.entity_id(), editor);
            assert!(current.surface.get() == super::Surface::Slot(PluginSlot::RightPanel));
        })
        .unwrap();
    assert!(visual.debug_bounds("diff-original").is_none());
    click(&mut visual, "diff-modified");
    visual.simulate_keystrokes("cmd-s");
    wait_for_plugin_text(&mut visual, "右栏保存了标签页草稿");
    visual.simulate_keystrokes("cmd-z");
    wait_for_plugin_text(&mut visual, "右栏撤销了标签页编辑");
    call(&mut visual, "ui.set_right_panel", json!({"open":false}));
    call(&mut visual, "ui.set_command_tab", json!({"open":true}));
    wait_for_plugin_text(&mut visual, "进入审阅 5");
    click(&mut visual, "diff-modified");
    visual.simulate_keystrokes("cmd-shift-z");
    wait_for_plugin_text(&mut visual, "有修改");
    call(&mut visual, "ui.set_command_tab", json!({"open":false}));
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-command-tab").is_none());
}

#[gpui_kit::test]
fn full_modal_shares_diff_draft_with_panel_and_reports_escape(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        crate::ui::bind_diff_keys(cx);
    });
    let root = tempfile::tempdir().unwrap();
    let plugin = root.path().join("review");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "review"
name = "审阅"
version = "1"
entry = "python3 main.py"
slots = ["modal", "right_panel"]
activation = "startup"
"#,
    )
    .unwrap();
    fs::write(plugin.join("main.py"), r#"
import json, sys
def send(method, **params):
    print(json.dumps(dict(event=method,params=params)),flush=True)
def render(slot, label):
    editor = dict(kind="diff_editor",key="file",path="a.rs",original="old",modified="new",
                  grow=True,revision=1,save_action_id="save",change_action_id="change")
    children = [dict(kind="text",value=label), editor]
    if slot == "modal":
        files = dict(kind="scroll",grow=True,children=[dict(kind="text",value=str(i)) for i in range(100)])
        children = [dict(kind="row",grow=True,wrap=False,align="stretch",children=[files,editor]),children[0]]
    send("ui.render",slot=slot,root=dict(kind="column",grow=True,children=children))
for line in sys.stdin:
    f = json.loads(line)
    p = f.get("params",{})
    if f.get("event") == "host.init":
        render("modal","审阅文件")
        send("ui.set_modal",open=True,size="full")
    elif f.get("event") == "ui.action":
        assert p["slot"] == "modal",p
        if p["action_id"] == "change" and p["payload"]["dirty"]:
            render("modal","弹窗已修改")
        elif p["action_id"] == "save":
            assert p["payload"]["content"] == "draft",p
            render("modal","收到弹窗保存")
    elif f.get("event") == "ui.slot_state" and p["slot"] == "modal" and not p["visible"]:
        render("right_panel","弹窗已关闭")
        send("ui.set_right_panel",open=True,role="inspector")
    elif f.get("event") == "host.shutdown":
        break
"#).unwrap();
    let handle = start_panel_fixture(cx, root.path(), View::Settings, px(1000.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "审阅文件");
    let modal = visual.debug_bounds("plugin-modal").unwrap();
    assert_eq!(modal.size, size(px(900.), px(528.)));
    let body = visual.debug_bounds("plugin-modal-body").unwrap();
    for selector in ["plugin-node:scroll", "diff-modified"] {
        let node = visual.debug_bounds(selector).unwrap();
        assert!(
            node.size.height > px(400.) && node.bottom() <= body.bottom(),
            "{node:?}"
        );
    }
    let editor = visual.debug_bounds("diff-modified").unwrap();
    let position = visual.debug_bounds("plugin-node:scroll").unwrap().center();
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-2000.))),
        touch_phase: TouchPhase::Moved,
        modifiers: Default::default(),
        source: Default::default(),
    });
    wait_for_plugin_text(&mut visual, "99");
    assert_eq!(visual.debug_bounds("diff-modified").unwrap(), editor);
    visual.simulate_resize(size(px(1600.), px(720.)));
    draw(&mut visual);
    assert_eq!(
        visual.debug_bounds("plugin-modal").unwrap().size.width,
        px(1360.)
    );
    visual.simulate_resize(size(px(1120.), px(720.)));
    click(&mut visual, "diff-modified");
    visual.simulate_keystrokes("cmd-a");
    visual.simulate_input("draft");
    wait_for_plugin_text(&mut visual, "弹窗已修改");
    visual.simulate_keystrokes("cmd-s");
    wait_for_plugin_text(&mut visual, "收到弹窗保存");
    plugin_call(
        handle,
        &mut visual,
        "review",
        "app.toast",
        json!({"message":"已保存 a.rs","tone":"success"}),
    )
    .try_recv()
    .unwrap()
    .unwrap();
    draw(&mut visual);
    let toast = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("已保存 a.rs，关闭提示"))
            .unwrap()
            .bounds()
    });
    // 点击提示与弹窗重叠的部分，不能穿透到编辑器或遮罩。
    let position = toast.origin + point(px(12.), px(8.));
    assert!(visual
        .debug_bounds("plugin-modal")
        .unwrap()
        .contains(&position));
    visual.simulate_click(position, Default::default());
    draw(&mut visual);
    assert!(handle
        .read_with(&visual, |view, _| view.toast.is_none())
        .unwrap());
    assert!(visual.debug_bounds("plugin-modal").is_some());
    visual.simulate_keystrokes("escape");
    wait_for_plugin_text(&mut visual, "弹窗已关闭");
    assert!(visual.debug_bounds("plugin-modal").is_none());
    handle
        .read_with(&visual, |view, cx| {
            let shared = &view.plugins.cards["review"].shared_diffs.editors["key/file"];
            assert!(shared.surface.get() == super::Surface::Slot(PluginSlot::RightPanel));
            assert_eq!(shared.editor.read(cx).value(cx).as_ref(), "draft");
        })
        .unwrap();
}

#[gpui_kit::test]
fn stale_panel_reuses_acknowledged_tab_and_collects_live_diff(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        crate::ui::bind_diff_keys(cx);
    });
    let root = tempfile::tempdir().unwrap();
    let plugin = root.path().join("review");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version = 3
id = "review"
name = "审阅"
version = "1"
entry = "python3 main.py"
activation = "startup"
slots = ["command_tab", "right_panel"]
right_panel_width = 520
"#,
    )
    .unwrap();
    fs::write(plugin.join("main.py"),r#"
import json, sys
def send(**frame):
    print(json.dumps(frame),flush=True)
def render(slot,revision,modified):
    panel = slot == "right_panel"
    editor = dict(kind="diff_editor",key="file",path="a.rs",original="initial",
                  revision=revision,modified=modified,save_action_id="save",change_action_id="change",
                  payload=dict(epoch=revision),sync_mode="auto" if revision==1 else "save_ack",
                  mode="unified" if panel else "split", grow=not panel)
    children = [dict(kind="text",key="status",value="文件面板" if panel else "审阅标签"),editor]
    if panel:
        children.append(dict(kind="row",children=[
            dict(kind="button",label="保存草稿",diff_action="save",diff_key="file"),
            dict(kind="button",label="放弃草稿",diff_action="discard",diff_key="file"),
            dict(kind="button",label="更多操作",menu_items=[
                dict(label="打开原文",action_id="open",payload=dict(file="a.rs")),
                dict(label="删除文件",action_id="delete",tone="danger",disabled=True)])]))
        children.append(dict(kind="button",label="覆盖保存",action_id="overwrite",
                             include_input_keys=["file"],payload=dict(source="panel")))
    send(event="ui.render",params=dict(slot=slot,root=dict(kind="column",grow=True,children=children)))
def status(slot,value):
    send(event="ui.render_patch",params=dict(slot=slot,key="status",node=dict(kind="text",key="status",value=value)))
for line in sys.stdin:
    frame = json.loads(line)
    p = frame.get("params",{})
    if frame.get("event") == "host.init":
        render("right_panel",1,"initial")
        render("command_tab",1,"initial")
        send(id=1,method="ui.set_right_panel",params=dict(open=True))
    elif frame.get("event") == "ui.action":
        action, payload = p["action_id"],p["payload"]
        if action == "save":
            if p["slot"]=="right_panel":
                assert payload["content"]=="xy",p
                status("right_panel","按钮收到全文")
                continue
            assert p["slot"]=="command_tab" and payload["content"]=="x",p
            render("command_tab",2,payload["content"])
        elif action == "change" and payload["revision"]==2 and payload["reason"]!="hunk":
            assert payload["epoch"]==2,p
            status(p["slot"],"有新编辑" if payload["dirty"] else "已确认")
        elif action == "overwrite":
            assert payload == dict(source="panel",inputs=dict(file="xy")),p
            status("right_panel","已取实时全文")
        elif action=="open":
            assert payload == dict(file="a.rs") and p["slot"]=="right_panel",p
            status("right_panel","已打开原文")
    elif frame.get("event")=="host.shutdown":
        break
"#).unwrap();
    let handle = start_panel_fixture(cx, root.path(), View::Command, px(1366.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let set = |visual: &mut VisualTestContext, method, open| {
        plugin_call(handle, visual, "review", method, json!({"open":open}))
            .try_recv()
            .unwrap()
            .unwrap();
        draw(visual);
    };
    wait_for_plugin_text(&mut visual, "文件面板");
    set(&mut visual, "ui.set_right_panel", false);
    set(&mut visual, "ui.set_command_tab", true);
    wait_for_plugin_text(&mut visual, "审阅标签");
    click(&mut visual, "diff-modified");
    visual.simulate_keystrokes("cmd-a");
    visual.simulate_input("x");
    visual.simulate_keystrokes("cmd-s");
    wait_for_plugin_text(&mut visual, "已确认");
    visual.simulate_input("y");
    wait_for_plugin_text(&mut visual, "有新编辑");
    // 两槽位同时显示。右栏自己的旧快照和第二个临时编辑器都不能代替主编辑器的全文。
    set(&mut visual, "ui.set_right_panel", true);
    wait_for_plugin_text(&mut visual, "文件面板");
    let pos = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("覆盖保存"))
            .unwrap()
            .bounds()
            .center()
    });
    visual.simulate_click(pos, Default::default());
    wait_for_plugin_text(&mut visual, "已取实时全文");
    set(&mut visual, "ui.set_command_tab", false);
    handle
        .update(&mut visual, |view, _, cx| {
            let shared = &view.plugins.cards["review"].shared_diffs.editors["key/file"];
            assert!(shared.surface.get() == super::Surface::Slot(PluginSlot::RightPanel));
            assert_eq!(shared.editor.read(cx).value(cx).as_ref(), "xy");
            assert!(shared.has_edits(cx));
        })
        .unwrap();
    click(&mut visual, "diff-modified");
    visual.simulate_keystrokes("cmd-z");
    wait_for_plugin_text(&mut visual, "已确认");
    visual.simulate_keystrokes("cmd-shift-z");
    wait_for_plugin_text(&mut visual, "有新编辑");
    let press = |visual: &mut VisualTestContext, label: &str| {
        draw(visual);
        let pos = visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some(label))
                .unwrap_or_else(|| panic!("找不到 {label}"))
                .bounds()
                .center()
        });
        visual.simulate_click(pos, Default::default());
        visual.run_until_parked();
    };
    press(&mut visual, "保存草稿");
    wait_for_plugin_text(&mut visual, "按钮收到全文");
    press(&mut visual, "放弃草稿");
    wait_for_plugin_text(&mut visual, "已确认");
    handle
        .read_with(&visual, |view, cx| {
            assert_eq!(
                view.plugins.cards["review"].shared_diffs.editors["key/file"]
                    .editor
                    .read(cx)
                    .value(cx)
                    .as_ref(),
                "x"
            );
        })
        .unwrap();
    press(&mut visual, "更多操作");
    press(&mut visual, "打开原文");
    wait_for_plugin_text(&mut visual, "已打开原文");
}

#[gpui_kit::test]
fn overlay_toast_is_clickable_above_the_right_panel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let handle = cx.open_window(size(px(1366.), px(720.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, true);
        view.load_test_right_panel(window, cx);
        view.plugins.panel_widths.insert("panel".into(), px(520.));
        view.toast(crate::ui::toast::ToastKind::Warning, "请先保存当前文件", cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    let panel = visual.debug_bounds("plugin-right-panel").unwrap();
    let position = visual.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("请先保存当前文件，关闭提示"))
            .unwrap()
            .bounds()
            .center()
    });
    assert!(panel.contains(&position));
    visual.simulate_click(position, Default::default());
    draw(&mut visual);
    handle
        .update(&mut visual, |view, window, _| {
            assert_eq!(
                view.effective_right_panel_mode(window),
                RightPanelMode::Overlay
            );
            assert!(view.plugin_panel_visible(window));
            assert!(view.toast.is_none());
        })
        .unwrap();
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn dual_webview_moves_between_command_tab_and_overlay_panel(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime
        .add_workspace(dir.path(), AccessMode::ReadOnly)
        .unwrap();
    review_fixture(dir.path());
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"),
            dir.path().to_path_buf(),
        ],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let id = "file-preview";
    let mut snapshot = host.snapshot(id).unwrap();
    snapshot.enabled = true;
    snapshot.state = PluginState::Running;
    snapshot.manifest.panel_header = false;
    let mut plain = host.snapshot("review-fixture").unwrap();
    plain.state = PluginState::Running;
    plain.enabled = true;
    plain.manifest.entries.header_actions.clear();
    let catalog = |snapshot| PluginCatalog {
        scan: 1,
        plugins: BTreeMap::from([
            (id.into(), Arc::new(snapshot)),
            ("review-fixture".into(), Arc::new(plain.clone())),
        ]),
        ..Default::default()
    };
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let handle = cx.open_window(size(px(900.), px(650.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.begin_session(window, cx);
        view.sync_plugin_catalog(catalog(snapshot.clone()), window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for (method, slot) in [
        ("ui.set_right_panel", PluginSlot::RightPanel),
        ("ui.set_command_tab", PluginSlot::CommandTab),
        ("ui.set_right_panel", PluginSlot::RightPanel),
    ] {
        plugin_call(handle, &mut visual, id, method, json!({"open":true}))
            .try_recv()
            .unwrap()
            .unwrap();
        handle
            .update(&mut visual, |view, _, cx| {
                view.toast(crate::ui::toast::ToastKind::Success, "已保存文件", cx)
            })
            .unwrap();
        draw(&mut visual);
        let (toast, web) = if slot == PluginSlot::CommandTab {
            ("plugin-tab-toast", "plugin-command-tab")
        } else {
            ("plugin-panel-toast", "plugin-panel-webview")
        };
        assert!(
            visual.debug_bounds(toast).unwrap().bottom() <= visual.debug_bounds(web).unwrap().top()
        );
        assert!(visual.update(|window, _| texts(window)
            .iter()
            .any(|t| t.visible() && t.text() == "已保存文件")));
        handle
            .update(&mut visual, |view, _, cx| {
                assert_eq!(view.plugin_webview_target(), Some((id, slot)));
                assert_eq!(
                    view.plugins.visible,
                    std::collections::BTreeSet::from([(id.into(), slot)])
                );
                if slot == PluginSlot::RightPanel {
                    assert!(!view.plugin_webview_occluded());
                    view.set_overlay_open("plugin-dialog", true, cx);
                    assert!(view.plugin_webview_occluded());
                    view.set_overlay_open("plugin-dialog", false, cx);
                }
            })
            .unwrap();
    }
    // 开启动画后，原生页面在手柄按下、超限拖动、松手升格的每一帧都只有一个挂载点。
    visual.update(|_, cx| cx.set_reduce_motion(false));
    for grip in ["surface-grip", "panel-resize"] {
        let start = visual.debug_bounds(grip).unwrap().center();
        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        draw(&mut visual);
        handle
            .read_with(&visual, |view, _| {
                assert!(view.shell_drag.is_some());
                assert!(view
                    .web_drag_handles
                    .borrow()
                    .iter()
                    .any(|b| b.contains(&start)));
                assert!(!view.plugin_webview_occluded());
            })
            .unwrap();
        let end = if grip == "panel-resize" {
            point(start.x - px(90.), start.y)
        } else {
            start
        };
        visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
        draw(&mut visual);
        handle
            .read_with(&visual, |view, _| {
                assert!(!view.plugin_webview_occluded());
                assert_eq!(
                    view.plugin_webview_target(),
                    Some((id, PluginSlot::RightPanel))
                );
            })
            .unwrap();
        visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
        draw(&mut visual);
    }
    handle
        .read_with(&visual, |view, _| {
            assert_eq!(
                view.plugin_webview_target(),
                Some((id, PluginSlot::CommandTab))
            );
            assert!(!view.plugin_webview_occluded());
            assert!(view.plugins.exiting_panel.is_none());
            assert!(view.surface_morph.active());
        })
        .unwrap();
    assert!(visual.debug_bounds("plugin-right-panel").is_none());
    assert!(visual.debug_bounds("plugin-command-tab").is_some());
    visual.update(|_, cx| cx.set_reduce_motion(true));
    plugin_call(
        handle,
        &mut visual,
        id,
        "ui.set_right_panel",
        json!({"open":true}),
    )
    .try_recv()
    .unwrap()
    .unwrap();
    draw(&mut visual);
    // 同一按下位置分别在右下角、窗口外释放。重复释放不得消费第二次。
    visual.simulate_resize(size(px(1640.), px(860.)));
    for end in [point(px(1629.), px(855.)), point(px(1650.), px(875.))] {
        handle
            .update(&mut visual, |view, _, cx| {
                view.plugins.panel_widths.insert(id.into(), px(365.));
                cx.notify();
            })
            .unwrap();
        draw(&mut visual);
        let start = point(px(1260.), px(422.));
        assert!(visual
            .debug_bounds("panel-resize")
            .unwrap()
            .contains(&start));
        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
        draw(&mut visual);
        handle
            .read_with(&visual, |view, _| {
                let drag = view.shell_drag.as_ref().unwrap();
                assert!(drag.delta < 0. && !drag.armed());
            })
            .unwrap();
        visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(point(px(0.), px(0.)), MouseButton::Left, Default::default());
        draw(&mut visual);
        handle
            .read_with(&visual, |view, _| {
                assert!(view.shell_drag.is_none());
                assert_eq!(view.plugins.panel_widths[id], px(260.));
                assert_eq!(
                    view.plugin_webview_target(),
                    Some((id, PluginSlot::RightPanel))
                );
            })
            .unwrap();
    }
    handle
        .update(&mut visual, |view, _, _| {
            view.plugins.panel_widths.remove(id);
        })
        .unwrap();
    // 保持宽窗停靠，点击标签不应先触发覆盖层的外部点击关闭。
    visual.simulate_resize(size(px(1550.), px(720.)));
    draw(&mut visual);
    for activate in [false, true] {
        plugin_call(
            handle,
            &mut visual,
            "review-fixture",
            "ui.set_right_panel",
            json!({"open":true,"role":"inspector"}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(&mut visual);
        handle
            .read_with(&visual, |view, _| {
                assert_eq!(
                    view.plugin_webview_target(),
                    Some((id, PluginSlot::RightPanel))
                );
                assert!(view.plugin_webview_occluded());
                assert!(view
                    .plugins
                    .visible
                    .contains(&(id.into(), PluginSlot::RightPanel)));
            })
            .unwrap();
        if activate {
            click(&mut visual, "plugin-tab:file-preview");
        }
        click(&mut visual, "close-plugin-panel");
        draw(&mut visual);
        handle
            .read_with(&visual, |view, _| {
                assert_eq!(view.plugin_panel_open, !activate);
                assert_eq!(
                    view.plugin_webview_target(),
                    Some((
                        id,
                        if activate {
                            PluginSlot::CommandTab
                        } else {
                            PluginSlot::RightPanel
                        }
                    ))
                );
                assert!(!view.plugin_webview_occluded());
            })
            .unwrap();
    }
    let file = dir.path().canonicalize().unwrap().join("readme.txt");
    fs::write(&file, "hello").unwrap();
    handle
        .read_with(&visual, |v, _| {
            v.plugin_webview.borrow_mut().set_deactivation_guard(true)
        })
        .unwrap();
    // 到同页的面板无需等待。声明式回缩未确认时仍保留面板及文件授权。
    plugin_call(
        handle,
        &mut visual,
        id,
        "ui.set_right_panel",
        json!({"open":true}),
    )
    .try_recv()
    .unwrap()
    .unwrap();
    draw(&mut visual);
    let grant = handle
        .read_with(&visual, |v, _| {
            v.plugin_webview.borrow_mut().grant_file(id, &file).unwrap()
        })
        .unwrap();
    let mut closing = plugin_call(
        handle,
        &mut visual,
        id,
        "ui.set_right_panel",
        json!({"open":false}),
    );
    assert!(matches!(
        closing.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert!(plugin_call(
        handle,
        &mut visual,
        id,
        "ui.set_command_tab",
        json!({"open":true})
    )
    .try_recv()
    .unwrap()
    .is_err());
    visual.executor().advance_clock(Duration::from_secs(4));
    visual.run_until_parked();
    draw(&mut visual);
    assert!(closing.try_recv().unwrap().is_err());
    handle
        .read_with(&visual, |v, _| {
            assert_eq!(
                v.plugin_webview_target(),
                Some((id, PluginSlot::RightPanel))
            );
            assert!(v
                .plugin_webview
                .borrow()
                .has_grant(id, grant["url"].as_str().unwrap()));
            assert!(v.toast.is_some());
            v.plugin_webview.borrow_mut().set_deactivation_guard(false);
        })
        .unwrap();
    handle
        .update(&mut visual, |view, window, cx| {
            let grant = view
                .plugin_webview
                .borrow_mut()
                .grant_file(id, &file)
                .unwrap();
            let url = grant["url"].as_str().unwrap();
            snapshot.enabled = false;
            view.sync_plugin_catalog(catalog(snapshot), window, cx);
            assert!(view.plugin_webview_target().is_none());
            assert!(!view.plugin_webview.borrow().has_grant(id, url));
        })
        .unwrap();
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn three_webview_slots_and_return_to_source_keep_grants(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("triple");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("index.html"), "<title>预览</title>").unwrap();
    fs::write(
        dir.join("plugin.toml"),
        r#"
protocol_version=3
id="triple"
name="三槽位"
version="1"
entry="python3 main.py"
slots=["main_view","command_tab","right_panel"]
[entries.rail]
target="main_view"
label="三槽位"
icon="file-text"
[webview]
entry="index.html"
slots=["main_view","command_tab","right_panel"]
"#,
    )
    .unwrap();
    let host = PluginHost::discover_in_with_settings(
        Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap()),
        [temp.path()],
        PluginSettingsStore::new(
            temp.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let mut snapshot = host.snapshot("triple").unwrap();
    snapshot.enabled = true;
    snapshot.state = PluginState::Running;
    let mut inspector = snapshot.clone();
    inspector.manifest.id = "plain".into();
    inspector.manifest.entries = Default::default();
    inspector.manifest.webview = None;
    inspector.manifest.slots = vec![PluginSlot::RightPanel];
    inspector.views.insert(
        PluginSlot::RightPanel,
        serde_json::from_value(json!({"kind":"text","value":"检视器"})).unwrap(),
    );
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let handle = cx.open_window(size(px(1550.), px(730.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugin("triple".into()), false);
        view.sync_plugin_catalog(
            PluginCatalog {
                scan: 1,
                plugins: BTreeMap::from([
                    ("triple".into(), Arc::new(snapshot)),
                    ("plain".into(), Arc::new(inspector)),
                ]),
                ..Default::default()
            },
            window,
            cx,
        );
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    let file = dir.join("index.html").canonicalize().unwrap();
    let grant = handle
        .read_with(&visual, |view, _| {
            view.plugin_webview
                .borrow_mut()
                .grant_file("triple", &file)
                .unwrap()
        })
        .unwrap();
    let check = |visual: &mut VisualTestContext, slot| {
        draw(visual);
        handle
            .read_with(visual, |view, _| {
                assert_eq!(view.plugin_webview_target(), Some(("triple", slot)));
                assert_eq!(
                    view.plugins.visible,
                    std::collections::BTreeSet::from([("triple".into(), slot)])
                );
                assert!(view
                    .plugin_webview
                    .borrow()
                    .has_grant("triple", grant["url"].as_str().unwrap()));
                assert_eq!(view.plugin_panel_open, slot == PluginSlot::RightPanel);
                assert_eq!(
                    view.plugins.tabs(&view.view).active.is_some(),
                    slot == PluginSlot::CommandTab
                );
            })
            .unwrap();
    };
    let open = |visual: &mut VisualTestContext, method| {
        plugin_call(handle, visual, "triple", method, json!({"open":true}))
            .try_recv()
            .unwrap()
            .unwrap();
    };
    let cover = |visual: &mut VisualTestContext, slot| {
        plugin_call(
            handle,
            visual,
            "plain",
            "ui.set_right_panel",
            json!({"open":true,"role":"inspector"}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(visual);
        handle
            .read_with(visual, |v, _| {
                assert_eq!(v.plugin_webview_target(), Some(("triple", slot)));
                assert!(v.plugin_webview_occluded());
                assert!(v.plugins.visible.contains(&("triple".into(), slot)));
                assert!(v
                    .plugins
                    .visible
                    .contains(&("plain".into(), PluginSlot::RightPanel)));
                assert!(v
                    .plugin_webview
                    .borrow()
                    .has_grant("triple", grant["url"].as_str().unwrap()));
            })
            .unwrap();
    };
    check(&mut visual, PluginSlot::MainView);
    cover(&mut visual, PluginSlot::MainView);
    click(&mut visual, "close-plugin-panel");
    check(&mut visual, PluginSlot::MainView);
    open(&mut visual, "ui.set_command_tab");
    check(&mut visual, PluginSlot::CommandTab);
    open(&mut visual, "ui.set_right_panel");
    check(&mut visual, PluginSlot::RightPanel);
    assert_eq!(
        handle.read_with(&visual, |v, _| v.view.clone()).unwrap(),
        View::Plugin("triple".into())
    );
    click(&mut visual, "plugin-rail:triple");
    check(&mut visual, PluginSlot::MainView);
    open(&mut visual, "ui.set_right_panel");
    check(&mut visual, PluginSlot::RightPanel);
    click(&mut visual, "plugin-rail:triple");
    check(&mut visual, PluginSlot::MainView);
    open(&mut visual, "ui.set_command_tab");
    click(&mut visual, "plugin-tab-close:triple");
    check(&mut visual, PluginSlot::MainView);
}

fn context_header_fixture(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, WindowHandle<TetherWindow>) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let temp = tempfile::tempdir().unwrap();
    let owner = temp.path().join("owner");
    let helper = temp.path().join("helper");
    fs::create_dir(&owner).unwrap();
    fs::create_dir(&helper).unwrap();
    fs::write(
        owner.join("plugin.toml"),
        r#"
protocol_version=3
id="owner"
name="主应用"
version="1"
entry="python3 main.py"
slots=["main_view","main_header","right_panel"]
[entries.rail]
icon="file"
label="主应用"
target="main_view"
sidebar_mode="none"
context_actions=true
"#,
    )
    .unwrap();
    fs::write(owner.join("main.py"),r#"
import json,sys
def send(**f):print(json.dumps(f),flush=True)
def header(inline):
    children=[dict(kind="button",label="切换执行器",action_id="runner")]
    if inline:
        children.extend([dict(kind="context_actions")]*2)
    children.append(dict(kind="button",key="member-overview",label="成员概览",action_id="members"))
    send(event="ui.render",params=dict(slot="main_header",root=dict(kind="row",gap="sm",wrap=False,children=children)))
for line in sys.stdin:
    f=json.loads(line)
    if f.get('event')=='host.init':
        ws=f["params"]["snapshot"]["workspaces"][0]["id"]
        send(id="context",method="app.set_view_context",params=dict(workspace_id=ws,runner_ids=["runner"]))
        header(False)
        runners=True
        send(event="ui.render",params=dict(slot="right_panel",root=dict(kind="column",children=[
            dict(kind="text",value="成员管理"),dict(kind="textarea",key="draft",value="",action_id="edit",emit_on_change=False)
        ]+[dict(kind="text",value=str(n)) for n in range(60)])))
    elif f.get("id")=="context" and f["ok"]:
        send(event="ui.render",params=dict(slot="main_view",root=dict(kind="text",value="主区已就绪")))
    elif f.get("event")=="ui.action" and f["params"]["action_id"]=="runner":
        header(True)
        runners=not runners
        send(id="refresh",method="app.set_view_context",params=dict(workspace_id=ws,runner_ids=["runner"] if runners else []))
    elif f.get("id")=="refresh" and f["ok"]:
        send(event="ui.render",params=dict(slot="main_view",root=dict(kind="text",value="可用" if runners else "无执行器")))
    elif f.get("event")=="host.shutdown":break
"#).unwrap();
    fs::write(
        helper.join("plugin.toml"),
        r#"
protocol_version=3
id="helper"
name="外部工具"
version="1"
entry="python3 main.py"
slots=["right_panel","popover","command_tab"]
right_panel_width=390
[[entries.header_actions]]
id="status"
icon="smartphone"
mode="popover"
placement="system"
label="设备连接"
[[entries.header_actions]]
id="summary"
icon="gauge"
mode="popover"
requires=["workspace","runners"]
label="用量"
"#,
    )
    .unwrap();
    fs::write(helper.join("main.py"),r#"
import json,sys
def send(**f):print(json.dumps(f),flush=True)
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.init":
        send(event="ui.render",params=dict(slot="right_panel",root=dict(kind="text",value="检视内容")))
        send(event="ui.render",params=dict(slot="popover",root=dict(kind="text",value="连接状态")))
        send(event="ui.set_badge",params=dict(target="header",action_id="status",count=77,tone="warning",tooltip="等待连接"))
        send(event="ui.set_badge",params=dict(target="header",action_id="summary",count=88))
    elif f.get("event")=="ui.action":
        text="调用方额度" if f["params"]["action_id"]=="summary" else "连接状态"
        send(event="ui.render",params=dict(slot="popover",root=dict(kind="text",value=text)))
    elif f.get("event")=="host.shutdown":break
"#).unwrap();
    let handle = start_panel_fixture(cx, temp.path(), View::Plugin("owner".into()), px(1500.));
    (temp, handle)
}

#[gpui_kit::test]
fn main_header_places_context_actions_once_and_skips_empty_placeholders(cx: &mut TestAppContext) {
    let (_temp, handle) = context_header_fixture(cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "主区已就绪");
    let buttons = |visual: &mut VisualTestContext| {
        visual.update(|window, _| {
            let items = snapshots(window);
            let bounds = |label: &str| {
                items
                    .iter()
                    .filter(|item| item.visible() && item.label() == Some(label))
                    .map(|item| item.bounds())
                    .collect::<Vec<_>>()
            };
            (
                bounds("切换执行器")[0],
                bounds("用量"),
                bounds("成员概览")[0],
            )
        })
    };
    let (runner, tools, members) = buttons(&mut visual);
    assert_eq!(tools.len(), 1);
    assert!(members.right() <= tools[0].left());

    visual.simulate_click(runner.center(), Default::default());
    wait_for_plugin_text(&mut visual, "无执行器");
    let (runner, tools, members) = buttons(&mut visual);
    assert!(tools.is_empty());
    assert_eq!(members.left() - runner.right(), px(8.));

    visual.simulate_click(runner.center(), Default::default());
    wait_for_plugin_text(&mut visual, "可用");
    let (runner, tools, members) = buttons(&mut visual);
    assert_eq!(tools.len(), 1);
    assert_eq!(members.left() - runner.right(), px(8.));
    assert!(visual
        .debug_bounds("window-chrome")
        .unwrap()
        .contains(&tools[0].center()));
    assert!(tools[0].bottom() < runner.top());
}

#[gpui_kit::test]
fn context_popovers_dock_while_system_popovers_and_inspectors_preserve_owner_draft(
    cx: &mut TestAppContext,
) {
    let (_temp, handle) = context_header_fixture(cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "主区已就绪");
    let call = |visual: &mut VisualTestContext, id, params| {
        plugin_call(handle, visual, id, "ui.set_right_panel", params)
            .try_recv()
            .unwrap()
    };
    let state = |visual: &mut VisualTestContext| {
        plugin_call(handle, visual, "owner", "app.get_state", json!({}))
            .try_recv()
            .unwrap()
            .unwrap()
    };
    let system = "plugin-system-action:helper:status";
    assert!(
        visual.debug_bounds(system).unwrap().bottom()
            <= visual.debug_bounds("rail-item:settings").unwrap().top()
    );
    let summary = "plugin-header-action:helper:summary";
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        visual.run_until_parked();
        draw(&mut visual);
        if visual
            .debug_bounds("plugin-header-badge:helper:summary")
            .is_some()
            && visual
                .debug_bounds("plugin-header-badge:helper:status")
                .is_some()
        {
            break;
        }
        assert!(Instant::now() < deadline, "入口角标未渲染");
        thread::sleep(Duration::from_millis(5));
    }
    handle
        .read_with(&visual, |v, _| {
            let badges = &v.plugins.cards["helper"].snapshot.header_badges;
            assert_eq!(badges["status"].count, 77);
            assert_eq!(badges["status"].tone.as_deref(), Some("warning"));
            assert_eq!(badges["status"].tooltip.as_deref(), Some("等待连接"));
            assert_eq!(badges["summary"].count, 88);
        })
        .unwrap();
    let header = visual.debug_bounds("plugin-header-tools").unwrap();
    assert!(header.contains(&visual.debug_bounds(summary).unwrap().center()));
    // 本视图没有私有浮卡，唯一满足条件的业务浮卡自动停靠。
    let assert_summary = |visual: &mut VisualTestContext, mode: &str| {
        let popover = &state(visual)["popover"];
        assert_eq!(popover["plugin_id"], "helper");
        assert_eq!(popover["action_id"], "summary");
        assert_eq!(popover["mode"], mode);
    };
    assert_summary(&mut visual, "docked");
    for (ready, expected) in [("无执行器", false), ("可用", true)] {
        let button = visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some("切换执行器"))
                .unwrap()
                .bounds()
                .center()
        });
        visual.simulate_click(button, Default::default());
        wait_for_plugin_text(&mut visual, ready);
        assert_eq!(visual.debug_bounds(summary).is_some(), expected);
        assert!(visual.debug_bounds(system).is_some());
        if expected {
            assert_summary(&mut visual, "docked");
        } else {
            assert!(state(&mut visual)["popover"].is_null());
            assert!(visual.debug_bounds("plugin-popover").is_none());
        }
    }
    call(&mut visual, "owner", json!({"open":true})).unwrap();
    assert!(state(&mut visual)["popover"].is_null());
    wait_for_plugin_text(&mut visual, "成员管理");
    click(&mut visual, "plugin-node:textarea");
    visual.simulate_input("未提交成员");
    draw(&mut visual);
    let field = |visual: &mut VisualTestContext| {
        handle
            .read_with(visual, |view, cx| {
                let card = &view.plugins.cards["owner"];
                let edit = &card.widgets[&super::Surface::Slot(PluginSlot::RightPanel)].textareas
                    ["key/draft"]
                    .state;
                (edit.entity_id(), edit.read(cx).value())
            })
            .unwrap()
    };
    let draft = field(&mut visual);
    assert_eq!(draft.1.as_ref(), "未提交成员");
    click(&mut visual, system);
    wait_for_plugin_text(&mut visual, "连接状态");
    let bounds = visual.debug_bounds("plugin-popover").unwrap();
    assert_eq!(bounds.left(), px(crate::ui::RAIL_WIDTH));
    assert!(bounds.bottom() > visual.debug_bounds(system).unwrap().top());
    assert_eq!(state(&mut visual)["popover"]["mode"], "overlay");
    assert_eq!(state(&mut visual)["right_panel"]["plugin_id"], "owner");
    assert_eq!(state(&mut visual)["right_panel"]["open"], true);
    click(&mut visual, "close-plugin-popover");
    assert_eq!(field(&mut visual), draft);
    click(&mut visual, summary);
    wait_for_plugin_text(&mut visual, "调用方额度");
    assert_eq!(state(&mut visual)["right_panel"]["open"], false);
    assert!(visual.debug_bounds("plugin-right-panel").is_none());
    assert_summary(&mut visual, "docked");
    click(&mut visual, "plugin-main-view");
    visual.simulate_keystrokes("escape");
    draw(&mut visual);
    assert_summary(&mut visual, "docked");
    call(&mut visual, "owner", json!({"open":true})).unwrap();
    wait_for_plugin_text(&mut visual, "成员管理");
    assert!(state(&mut visual)["popover"].is_null());
    handle
        .update(&mut visual, |view, _, _| {
            view.plugins.cards["owner"]
                .panel_scroll
                .set_offset(point(px(0.), px(-120.)))
        })
        .unwrap();
    draw(&mut visual);
    let offset = handle
        .read_with(&visual, |v, _| {
            v.plugins.cards["owner"].panel_scroll.offset()
        })
        .unwrap();
    assert!(offset.y < px(0.));
    for close in ["rpc", "button", "escape", "outside"] {
        if matches!(close, "escape" | "outside") {
            visual.simulate_resize(size(px(800.), px(600.)));
            draw(&mut visual);
        }
        call(
            &mut visual,
            "helper",
            json!({"open":true,"role":"inspector"}),
        )
        .unwrap();
        wait_for_plugin_text(&mut visual, "检视内容");
        let panel = state(&mut visual)["right_panel"].clone();
        assert_eq!(panel["plugin_id"], "helper");
        assert_eq!(panel["role"], "inspector");
        assert_eq!(
            visual
                .debug_bounds("plugin-right-panel")
                .unwrap()
                .size
                .width,
            px(390.)
        );
        call(&mut visual, "helper", json!({"open":false,"role":"panel"})).unwrap();
        assert_eq!(state(&mut visual)["right_panel"]["role"], "inspector");
        match close {
            "rpc" => {
                call(&mut visual, "helper", json!({"open":false})).unwrap();
            }
            "button" => click(&mut visual, "close-plugin-panel"),
            "escape" => visual.simulate_keystrokes("escape"),
            _ => visual.simulate_click(point(px(130.), px(310.)), Default::default()),
        }
        draw(&mut visual);
        assert_eq!(
            state(&mut visual)["right_panel"]["plugin_id"],
            "owner",
            "{close}"
        );
        assert_eq!(field(&mut visual), draft);
        assert_eq!(
            handle
                .read_with(&visual, |v, _| v.plugins.cards["owner"]
                    .panel_scroll
                    .offset())
                .unwrap(),
            offset
        );
    }
    click(&mut visual, system);
    wait_for_plugin_text(&mut visual, "连接状态");
    assert_eq!(state(&mut visual)["right_panel"]["plugin_id"], "owner");
    call(
        &mut visual,
        "helper",
        json!({"open":true,"role":"inspector"}),
    )
    .unwrap();
    wait_for_plugin_text(&mut visual, "检视内容");
    assert_eq!(state(&mut visual)["popover"]["action_id"], "status");
    assert_eq!(state(&mut visual)["right_panel"]["role"], "inspector");
    visual.simulate_keystrokes("escape");
    draw(&mut visual);
    assert!(state(&mut visual)["popover"].is_null());
    assert_eq!(state(&mut visual)["right_panel"]["role"], "inspector");
    assert_eq!(field(&mut visual), draft);
    // 窄窗中打开业务浮卡应同时收起检视器及其下的持久辅栏。
    for escape in [false, true] {
        click(&mut visual, summary);
        wait_for_plugin_text(&mut visual, "调用方额度");
        assert_summary(&mut visual, "overlay");
        assert_eq!(state(&mut visual)["right_panel"]["open"], false);
        assert!(state(&mut visual)["right_panel"]["role"].is_null());
        if escape {
            visual.simulate_keystrokes("escape");
        } else {
            click(&mut visual, "plugin-main-view");
        }
        draw(&mut visual);
        assert!(state(&mut visual)["popover"].is_null());
    }
    for view in [
        View::Command,
        View::Plugins,
        View::Settings,
        View::Plugin("owner".into()),
    ] {
        handle
            .update(&mut visual, |v, w, cx| v.set_view(view.clone(), w, cx))
            .unwrap();
        visual.simulate_resize(size(px(1500.), px(600.)));
        draw(&mut visual);
        assert!(visual.debug_bounds(system).is_some());
        assert_eq!(
            visual.debug_bounds(summary).is_some(),
            matches!(view, View::Plugin(_))
        );
        assert!(visual
            .debug_bounds("plugin-header-action:helper:status")
            .is_none());
        assert!(visual.debug_bounds("plugin-right-panel").is_none());
        if matches!(view, View::Plugin(_)) {
            assert_summary(&mut visual, "docked");
        } else {
            assert!(visual.debug_bounds("plugin-popover").is_none());
        }
    }
    let tab = |visual: &mut VisualTestContext, params| {
        plugin_call(handle, visual, "helper", "ui.set_command_tab", params)
            .try_recv()
            .unwrap()
            .unwrap();
        draw(visual);
    };
    for shrink in [false, true] {
        call(&mut visual, "helper", json!({"open":true})).unwrap();
        tab(&mut visual, json!({"open":true}));
        tab(
            &mut visual,
            json!({"open":true,"focus":false,"title":"更新标题"}),
        );
        assert_eq!(state(&mut visual)["active_view"], "command");
        if shrink {
            call(&mut visual, "helper", json!({"open":true})).unwrap();
            assert_eq!(state(&mut visual)["right_panel"]["role"], "inspector");
        } else {
            click(&mut visual, "plugin-tab-close:helper");
        }
        assert_eq!(state(&mut visual)["active_view"], "plugin:owner");
    }
    for back_to_session in [true, false] {
        tab(&mut visual, json!({"open":true}));
        if back_to_session {
            click(&mut visual, "plugin-tab:session:empty");
            handle
                .read_with(&visual, |v, _| {
                    assert!(v.plugins.tabs(&v.view).active.is_none());
                    assert!(v
                        .plugins
                        .tabs(&v.view)
                        .items
                        .iter()
                        .all(|tab| tab.return_view.is_none()));
                })
                .unwrap();
        }
        tab(&mut visual, json!({"open":true,"focus":true}));
        tab(
            &mut visual,
            json!({"open":true,"focus":false,"title":"指挥台标题"}),
        );
        click(&mut visual, "plugin-tab-close:helper");
        assert_eq!(state(&mut visual)["active_view"], "command");
        click(&mut visual, "plugin-rail:owner");
    }
    handle
        .update(&mut visual, |v, w, cx| {
            let mut disabled = (*v.plugins.cards["helper"].snapshot).clone();
            disabled.enabled = false;
            v.sync_plugin_catalog(
                PluginCatalog {
                    scan: v.plugins.scan,
                    plugins: BTreeMap::from([("helper".into(), Arc::new(disabled))]),
                    ..Default::default()
                },
                w,
                cx,
            );
        })
        .unwrap();
    draw(&mut visual);
    assert!(visual.debug_bounds(system).is_none());
    assert_eq!(
        call(
            &mut visual,
            "helper",
            json!({"open":true,"role":"inspector"})
        )
        .unwrap_err()
        .code,
        "unavailable"
    );
    for action in ["summary", "status"] {
        let result = plugin_call(
            handle,
            &mut visual,
            "helper",
            "ui.set_popover",
            json!({"open":true,"action_id":action}),
        )
        .try_recv()
        .unwrap();
        assert_eq!(result.unwrap_err().code, "unavailable");
    }
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn webview_inspector_switches_one_host_and_restores_main_target(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let workspace = runtime
        .add_workspace(root.path(), AccessMode::ReadOnly)
        .unwrap();
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")],
        PluginSettingsStore::new(
            root.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let mut cards = BTreeMap::new();
    for id in ["hello-webview", "file-preview", "task-board"] {
        let mut s = host.snapshot(id).unwrap();
        s.enabled = true;
        if s.manifest.entry.is_some() {
            s.state = PluginState::Running;
        }
        if id != "file-preview" {
            // 合成两种接纳上下文工具的主视图，分别覆盖原生网页和声明式布局。
            s.manifest.entries.rail.as_mut().unwrap().context_actions = true;
            s.view_context = Some(tether_plugins::FocusContext {
                view: format!("plugin:{id}"),
                workspace_id: Some(workspace.id.clone()),
                ..Default::default()
            });
        }
        cards.insert(id.into(), Arc::new(s));
    }
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let handle = cx.open_window(size(px(1350.), px(700.)), |win, cx| {
        let mut v = TetherWindow::loading(win, cx, View::Plugins, false);
        v.state = ConsoleState::load(&runtime).unwrap();
        v.sync_plugin_catalog(
            PluginCatalog {
                scan: 1,
                plugins: cards,
                ..Default::default()
            },
            win,
            cx,
        );
        v
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for id in ["hello-webview", "task-board"] {
        handle
            .update(&mut visual, |v, w, cx| {
                v.set_view(View::Plugin(id.into()), w, cx)
            })
            .unwrap();
        draw(&mut visual);
        let host = handle
            .read_with(&visual, |v, _| v.plugin_webview.clone())
            .unwrap();
        plugin_call(
            handle,
            &mut visual,
            "file-preview",
            "ui.set_right_panel",
            json!({"role":"inspector","open":true}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(&mut visual);
        handle
            .read_with(&visual, |v, _| {
                assert_eq!(
                    v.plugin_webview_target(),
                    Some(("file-preview", PluginSlot::RightPanel))
                );
                assert!(std::rc::Rc::ptr_eq(&host, &v.plugin_webview));
                assert_eq!(
                    v.plugins
                        .visible
                        .contains(&(id.into(), PluginSlot::MainView)),
                    id == "task-board"
                );
            })
            .unwrap();
        click(&mut visual, "close-plugin-panel");
        draw(&mut visual);
        handle
            .read_with(&visual, |v, _| {
                assert_eq!(
                    v.plugin_webview_target(),
                    (id == "hello-webview").then_some((id, PluginSlot::MainView))
                );
                assert!(v
                    .plugins
                    .visible
                    .contains(&(id.into(), PluginSlot::MainView)));
                assert!(std::rc::Rc::ptr_eq(&host, &v.plugin_webview));
            })
            .unwrap();
    }
}

#[gpui_kit::test]
fn consecutive_command_files_reuse_the_handler_panel_and_close_once(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let root = tempfile::tempdir().unwrap();
    for (id, ext) in [("viewer", "*"), ("special", "txt")] {
        let directory = root.path().join(id);
        fs::create_dir(&directory).unwrap();
        fs::write(
            directory.join("plugin.toml"),
            format!(
                r#"
protocol_version=3
id="{id}"
name="{id}"
version="1"
entry="python3 -B main.py"
slots=["right_panel"]
[[file_handlers]]
id="show"
label="打开"
extensions=["{ext}"]
"#
            ),
        )
        .unwrap();
        fs::write(directory.join("main.py"),r#"
import json,sys
def send(**kwargs): print(json.dumps(kwargs),flush=True)
n=0
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.shutdown": break
    if f.get("event")=="host.init": plugin=f["params"]["plugin_id"]
    if f.get("method")=="ui.open_file":
        n+=1
        presentation=f["params"]["presentation"]
        send(id=f["id"],ok=True,result={"handled":True})
        # 第二次刻意请求 inspector，验证即使插件未遵循建议宿主也不叠同一层。
        role="inspector" if n==2 else presentation
        send(id="panel",method="ui.set_right_panel",params={"open":True,"role":role})
    if f.get("id")=="panel" and f.get("ok"):
        send(event="ui.render",params={"slot":"right_panel","root":{"kind":"text","value":f"{plugin}-{n}-{presentation}"}})
"#).unwrap();
    }
    let handle = start_panel_fixture(cx, root.path(), View::Command, px(1500.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let open = |visual: &mut VisualTestContext, name: &str, expected: &str| {
        let path = root.path().join(name);
        fs::write(&path, "test").unwrap();
        handle
            .update(visual, |v, _, cx| {
                v.open_conversation_file(
                    path,
                    None,
                    &super::FileSource::Focus,
                    |_, _| panic!("文件应由声明的处理器接管"),
                    cx,
                )
            })
            .unwrap();
        wait_for_plugin_text(visual, expected);
    };
    open(&mut visual, "one.md", "viewer-1-panel");
    open(&mut visual, "two.md", "viewer-2-panel");
    handle
        .read_with(&visual, |v, _| {
            assert!(v.plugin_panel_open);
            assert_eq!(v.plugins.right.panel_plugin.as_deref(), Some("viewer"));
            assert!(v.plugins.right.inspector.is_none());
        })
        .unwrap();
    click(&mut visual, "close-plugin-panel");
    draw(&mut visual);
    handle
        .read_with(&visual, |v, _| {
            assert!(!v.panel_open());
            assert!(!v
                .plugins
                .visible
                .contains(&("viewer".into(), PluginSlot::RightPanel)));
        })
        .unwrap();
    open(&mut visual, "three.md", "viewer-3-panel");
    open(&mut visual, "four.txt", "special-1-inspector");
    click(&mut visual, "close-plugin-panel");
    wait_for_plugin_text(&mut visual, "viewer-3-panel");
    plugin_call(
        handle,
        &mut visual,
        "viewer",
        "ui.set_right_panel",
        json!({"open":false}),
    )
    .try_recv()
    .unwrap()
    .unwrap();
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-right-panel").is_none());
}

#[gpui_kit::test]
fn plugin_file_clicks_prefer_message_then_view_context_and_preserve_fallback(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    let app = dir.join("app");
    let source_dir = dir.join("source");
    let focus_dir = dir.join("focus");
    let command_dir = dir.join("command");
    for d in [&app, &source_dir, &focus_dir, &command_dir] {
        fs::create_dir(d).unwrap();
    }
    let rt = Arc::new(
        TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap(),
    );
    let make = |path: &Path| {
        let w = rt.add_workspace(path, AccessMode::ReadOnly).unwrap();
        rt.create_session(
            &w.id,
            "codex",
            tether_core::SessionOrigin::Local,
            "测试",
            None,
            None,
        )
        .unwrap()
    };
    let current = make(&command_dir);
    let source = make(&source_dir);
    let focus = make(&focus_dir);
    fs::write(source_dir.join("target.txt"), "from message").unwrap();
    fs::write(focus_dir.join("target.txt"), "wrong workspace").unwrap();
    fs::write(
        source_dir.join("sample.gif"),
        crate::attachments::tests::animated_gif(),
    )
    .unwrap();
    fs::write(
        focus_dir.join("sample.gif"),
        crate::attachments::tests::animated_gif(),
    )
    .unwrap();
    fs::write(
        app.join("plugin.toml"),
        r#"
protocol_version=3
id="app"
name="消息视图"
version="1"
entry="python3 main.py"
slots=["main_view"]
[entries.rail]
icon="file"
label="消息视图"
target="main_view"
sidebar_mode="none"
[[file_handlers]]
id="handler"
label="查看"
extensions=["*"]
"#,
    )
    .unwrap();
    fs::write(
        app.join("data.json"),
        json!({"focus":focus.id,"source":source.id,"absolute":source_dir.join("target.txt")})
            .to_string(),
    )
    .unwrap();
    fs::write(app.join("main.py"),r#"
import json,sys
data=json.load(open("data.json"))
def send(**f):print(json.dumps(f),flush=True)
n=0
def render():
    image={"kind":"image","width":48,"height":30,"path":"sample.gif","alt":"点击测试"}
    message={"kind":"chat_message","role":"assistant","content":"成员消息",
             "source_turn":{"session_id":data["source"],"request_id":"r"},"changed_files":["target.txt"]}
    children=[{"kind":"text","value":"就绪"+str(n)}, message]
    if n==5:
        message["source_turn"]["session_id"]="deleted"
        message["changed_files"].append(data["absolute"])
        message["actions"]=[{"kind":"box","children":[image]}]
    elif n<3:
        message["actions" if n<2 else "tags"]=[{"kind":"row","children":[{"kind":"box","children":[image]}]}]
    else:
        children.append(image)
    send(event="ui.render",params={"slot":"main_view","root":{"kind":"column","children":children}})
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.init":
        send(id="report",method="app.set_view_context",params={"session_id":data["focus"]})
    elif f.get("id")=="report" and f.get("ok"):
        render()
    elif f.get("method")=="ui.open_file":
        n+=1
        with open("clicks","a") as out:print(json.dumps(f["params"]),file=out)
        send(id=f["id"],ok=True,result=dict(handled=n!=5))
        render()
    elif f.get("event")=="host.shutdown":break
"#).unwrap();
    cx.executor().allow_parking();
    let startup = PluginWorker::start(rt.clone(), None, move |runtime, bridge| {
        Ok(PluginHost::discover_in_with_settings_and_bridge(
            runtime,
            [&dir],
            PluginSettingsStore::new(
                dir.join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
            bridge,
        ))
    });
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(970.), px(700.)), |window, cx| {
        let mut v = TetherWindow::loading(window, cx, View::Command, false);
        v.state = ConsoleState::load(&rt).unwrap();
        v.runtime = Some(rt);
        v.select_session(&current.id, window, cx);
        v.set_view(View::Plugin("app".into()), window, cx);
        v.attach_plugins(startup, window, cx);
        v
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for i in 0..5 {
        wait_for_plugin_text(&mut visual, &format!("就绪{i}"));
        click(
            &mut visual,
            if i == 0 {
                "changed-file:0"
            } else {
                "plugin-node:image"
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let params: Value = loop {
            visual.run_until_parked();
            let lines = fs::read_to_string(app.join("clicks")).unwrap_or_default();
            if let Some(frame) = lines
                .lines()
                .nth(i)
                .and_then(|line| serde_json::from_str(line).ok())
            {
                if i < 4 || visual.opened_path().is_some() {
                    break frame;
                }
            }
            assert!(Instant::now() < deadline, "未接到第 {i} 次点击");
            thread::sleep(Duration::from_millis(5));
        };
        let expected = if i < 3 { &source } else { &focus };
        assert_eq!(
            params["context"],
            json!({"view":"plugin:app","workspace_id":expected.workspace_id,"session_id":expected.id})
        );
        assert_eq!(params["presentation"], "inspector");
        assert_eq!(
            params["path"],
            json!(if i == 0 {
                source_dir.join("target.txt")
            } else if i < 3 {
                source_dir.join("sample.gif")
            } else {
                focus_dir.join("sample.gif")
            })
        );
        assert_eq!(
            visual.opened_path(),
            (i == 4).then(|| focus_dir.join("sample.gif"))
        );
    }
    // 失效来源不能打开焦点工作区中的同名文件。用绝对路径请求作为有序的检查点。
    wait_for_plugin_text(&mut visual, "就绪5");
    click(&mut visual, "changed-file:0");
    click(&mut visual, "plugin-node:image");
    click(&mut visual, "changed-file:1");
    wait_for_plugin_text(&mut visual, "就绪6");
    let clicks = fs::read_to_string(app.join("clicks")).unwrap();
    assert_eq!(clicks.lines().count(), 6);
    let last: Value = serde_json::from_str(clicks.lines().last().unwrap()).unwrap();
    assert_eq!(last["path"], json!(source_dir.join("target.txt")));
    assert_eq!(
        last["context"],
        json!({"view":"plugin:app","workspace_id":null,"session_id":null})
    );
    handle
        .update(&mut visual, |v, w, cx| {
            v.set_view(View::Settings, w, cx);
            assert!(v
                .file_context(&super::FileSource::Focus)
                .workspace_id
                .is_none());
            v.set_view(View::Command, w, cx);
            assert_eq!(
                v.file_context(&super::FileSource::Focus)
                    .session_id
                    .as_deref(),
                Some(current.id.as_str())
            );
        })
        .unwrap();
}

#[gpui_kit::test]
fn session_notification_routing_and_click_fallback(cx: &mut TestAppContext) {
    use crate::notifications::{
        NotificationAction, NotificationManager, NotificationTarget, PluginNotification,
    };
    use tether_core::{
        PendingApproval, PendingUserQuestion, RuntimeEvent, SessionEvent, SessionEventKind,
        SessionOrigin,
    };

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime.register_runner(Arc::new(SettingsRunner));
    let workspace = runtime.add_workspace(&root, AccessMode::ReadOnly).unwrap();
    let [current, background] = ["当前", "后台"].map(|title| {
        runtime
            .create_session(
                &workspace.id,
                "settings-runner",
                SessionOrigin::Local,
                title,
                None,
                None,
            )
            .unwrap()
            .id
    });
    for id in ["zulu", "alpha"] {
        let path = root.join(id);
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("plugin.toml"),
            format!(
                r#"
protocol_version=3
id="{id}"
name="{id}"
version="1"
entry="python3 main.py"
[entries]
session_notifications=true
"#
            ),
        )
        .unwrap();
        fs::write(path.join("main.py"),r#"
import json,sys
for line in sys.stdin:
    frame=json.loads(line)
    if frame.get("event")=="host.init":
        item=dict(session_id="SESSION_ID",action_id="open",payload=[1],subtitle="项目群")
        print(json.dumps(dict(event="ui.set_session_notifications",params=dict(items=[item]))),flush=True)
    elif frame.get("event")=="ui.action":
        with open("received","a") as log: print(json.dumps(frame["params"]),file=log)
    elif frame.get("event")=="host.shutdown": break
"#.replace("SESSION_ID",&background)).unwrap();
    }
    let (release, gate) = std::sync::mpsc::channel();
    let received = root.join("alpha/received");
    cx.executor().allow_parking();
    let startup = PluginWorker::start(runtime.clone(), None, move |runtime, bridge| {
        gate.recv_timeout(Duration::from_secs(10)).unwrap();
        Ok(PluginHost::discover_in_with_settings_and_bridge(
            runtime,
            [&root],
            PluginSettingsStore::new(
                root.join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
            bridge,
        ))
    });
    let callback = PluginNotification {
        plugin_id: "alpha".into(),
        action_id: "open".into(),
        payload: json!([1]),
        fallback_session_id: Some(background.clone()),
    };
    let (manager, notifications) = NotificationManager::capturing_for_test();
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.notifications = manager;
        view.select_session(&current, window, cx);
        view.attach_plugins(startup, window, cx);
        view.open_notification(NotificationAction::Plugin(callback.clone()), window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(view.plugins.scan, 0);
            assert_eq!(view.state.active().unwrap().session.id, current);
        })
        .unwrap();
    release.send(()).unwrap();
    let wait = |visual: &mut VisualTestContext, predicate: &dyn Fn(&TetherWindow) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            visual.run_until_parked();
            if handle.update(visual, |view, _, _| predicate(view)).unwrap() {
                break;
            }
            assert!(Instant::now() < deadline, "等待通知处理超时");
            thread::sleep(Duration::from_millis(5));
        }
    };
    wait(&mut visual, &|view| {
        view.plugins.cards.len() == 2
            && view
                .plugins
                .cards
                .values()
                .all(|c| c.snapshot.session_notifications.contains_key(&background))
            && fs::read_to_string(&received).is_ok_and(|s| s.ends_with('\n'))
    });
    assert_eq!(
        serde_json::from_str::<Value>(&fs::read_to_string(&received).unwrap()).unwrap(),
        json!({"source":"notification","origin":"desktop","slot":null,"payload":[1],"action_id":"open"})
    );

    let appended = |id: &str, kind| {
        RuntimeEvent::SessionEventAppended(SessionEvent {
            id: id.into(),
            session_id: background.clone(),
            timestamp_ms: 0,
            request_id: None,
            kind,
        })
    };
    handle
        .update(&mut visual, |view, window, cx| {
            assert_eq!(view.state.active().unwrap().session.id, current);
            view.sync_events(
                [
                    appended(
                        "done",
                        SessionEventKind::Completed {
                            summary: "完成".into(),
                            changed_files: vec![],
                        },
                    ),
                    appended(
                        "failed",
                        SessionEventKind::Failed {
                            message: "失败".into(),
                        },
                    ),
                    RuntimeEvent::QuestionUpdated {
                        session_id: background.clone(),
                        question: Some(PendingUserQuestion {
                            session_id: background.clone(),
                            request_id: "turn".into(),
                            question_id: "q".into(),
                            message: Some("问题".into()),
                            questions: vec![],
                        }),
                    },
                    RuntimeEvent::ApprovalUpdated {
                        session_id: background.clone(),
                        approval: Some(PendingApproval {
                            session_id: background.clone(),
                            request_id: "turn".into(),
                            approval_id: "a".into(),
                            title: "确认".into(),
                            detail: None,
                            options: vec![],
                        }),
                    },
                ]
                .into_iter(),
                window,
                cx,
            );
            for status in ["已完成", "执行失败", "等待回答", "等待确认"] {
                let note = notifications.try_recv().unwrap();
                assert!(note.title.ends_with(status));
                assert_eq!(note.subtitle.as_deref(), Some("项目群"));
                assert_eq!(note.target, NotificationTarget::Plugin(callback.clone()));
            }
            for (enabled, winner) in [(false, "zulu"), (true, "alpha")] {
                Arc::make_mut(&mut view.plugins.cards.get_mut("alpha").unwrap().snapshot).enabled =
                    enabled;
                view.sync_events(
                    std::iter::once(appended(
                        winner,
                        SessionEventKind::Failed {
                            message: "失败".into(),
                        },
                    )),
                    window,
                    cx,
                );
                let NotificationTarget::Plugin(target) = notifications.try_recv().unwrap().target
                else {
                    panic!()
                };
                assert_eq!(target.plugin_id, winner);
            }
        })
        .unwrap();
    let failure = |id: &str, request: Option<&str>| {
        RuntimeEvent::SessionEventAppended(SessionEvent {
            id: id.into(),
            session_id: background.clone(),
            timestamp_ms: 0,
            request_id: request.map(str::to_owned),
            kind: SessionEventKind::Failed {
                message: "失败".into(),
            },
        })
    };
    handle
        .update(&mut visual, |view, window, cx| {
            let alpha = Arc::make_mut(&mut view.plugins.cards.get_mut("alpha").unwrap().snapshot);
            let route = alpha.session_notifications.get_mut(&background).unwrap();
            route.request_id = Some("turn".into());
            route.suppress_events = vec![SessionNotificationEvent::Failed];
            view.sync_events(
                [
                    failure("silent", Some("turn")),
                    failure("independent", Some("other")),
                    failure("missing", None),
                    RuntimeEvent::QuestionUpdated {
                        session_id: background.clone(),
                        question: Some(PendingUserQuestion {
                            session_id: background.clone(),
                            request_id: "turn".into(),
                            question_id: "q2".into(),
                            message: Some("问题".into()),
                            questions: vec![],
                        }),
                    },
                ]
                .into_iter(),
                window,
                cx,
            );
            // 首个命中插件静默时，不能继续派给 zulu。请求不匹配时仍可由 zulu 接管。
            for winner in ["zulu", "zulu", "alpha"] {
                let NotificationTarget::Plugin(target) = notifications.try_recv().unwrap().target
                else {
                    panic!()
                };
                assert_eq!(target.plugin_id, winner);
            }
            assert!(notifications.try_recv().is_err());
            Arc::make_mut(&mut view.plugins.cards.get_mut("zulu").unwrap().snapshot).enabled =
                false;
            view.sync_events(
                std::iter::once(failure("unmatched", Some("other"))),
                window,
                cx,
            );
            assert_eq!(
                notifications.try_recv().unwrap().target,
                NotificationTarget::Session(background.clone())
            );
        })
        .unwrap();
    for (id, active, plugin, suppressed) in [
        ("foreground", true, "alpha", true),
        ("background", false, "alpha", false),
        ("other-view", true, "zulu", false),
    ] {
        if active {
            visual.update(|window, _| window.activate_window());
        } else {
            visual.deactivate_window();
        }
        visual.run_until_parked();
        handle
            .update(&mut visual, |view, window, cx| {
                assert_eq!(window.is_window_active(), active);
                view.view = View::Plugin(plugin.into());
                let alpha =
                    Arc::make_mut(&mut view.plugins.cards.get_mut("alpha").unwrap().snapshot);
                let route = alpha.session_notifications.get_mut(&background).unwrap();
                route.suppress_events.clear();
                route.suppress_when_view_active = true;
                view.sync_events(std::iter::once(failure(id, Some("turn"))), window, cx);
            })
            .unwrap();
        let mut reply = plugin_call(
            handle,
            &mut visual,
            "alpha",
            "app.notify",
            json!({"title":"提醒","suppress_when_view_active":true}),
        );
        assert_eq!(reply.try_recv().unwrap().unwrap(), json!({}));
        if !suppressed {
            assert_eq!(
                notifications.try_recv().unwrap().target,
                NotificationTarget::Plugin(callback.clone())
            );
            assert_eq!(notifications.try_recv().unwrap().title, "提醒");
        }
        assert!(notifications.try_recv().is_err());
    }
    handle
        .update(&mut visual, |view, _, _| view.view = View::Command)
        .unwrap();
    for flag in [json!(null), json!("true"), json!(1)] {
        let mut reply = plugin_call(
            handle,
            &mut visual,
            "alpha",
            "app.notify",
            json!({"title":"提醒","suppress_when_view_active":flag}),
        );
        assert_eq!(
            reply.try_recv().unwrap().unwrap_err().code,
            "invalid_params"
        );
    }
    for params in [
        json!({"title":"无动作"}),
        json!({"title":"空白动作","action_id":"  "}),
        json!({"title":"普通通知","action_id":" read "}),
    ] {
        let mut reply = plugin_call(handle, &mut visual, "alpha", "app.notify", params);
        assert_eq!(reply.try_recv().unwrap().unwrap(), json!({}));
    }
    for _ in 0..2 {
        assert_eq!(
            notifications.try_recv().unwrap().target,
            NotificationTarget::None
        );
    }
    let NotificationTarget::Plugin(ordinary) = notifications.try_recv().unwrap().target else {
        panic!()
    };
    assert_eq!(ordinary.action_id, " read ");
    assert_eq!(ordinary.fallback_session_id, None);
    handle
        .update(&mut visual, |view, window, cx| {
            Arc::make_mut(&mut view.plugins.cards.get_mut("alpha").unwrap().snapshot)
                .manifest
                .entries
                .session_notifications = false;
            view.open_notification(NotificationAction::Plugin(ordinary), window, cx);
        })
        .unwrap();
    wait(&mut visual, &|_| {
        fs::read_to_string(&received)
            .unwrap()
            .contains(r#"" read ""#)
    });
    for reason in ["disabled", "crashed", "undeclared", "dispatch"] {
        handle
            .update(&mut visual, |view, window, cx| {
                view.select_session(&current, window, cx);
                let mut target = callback.clone();
                let mut card = view.plugins.cards.remove("alpha").unwrap();
                let snapshot = Arc::make_mut(&mut card.snapshot);
                snapshot.enabled = reason != "disabled";
                snapshot.state = if reason == "crashed" {
                    PluginState::Crashed {
                        message: "退出".into(),
                    }
                } else {
                    PluginState::Running
                };
                snapshot.manifest.entries.session_notifications = reason != "undeclared";
                if reason == "dispatch" {
                    // 目录仍有记录，但后台并不存在这个插件，强制走异步派发失败分支。
                    target.plugin_id = "removed".into();
                }
                view.plugins.cards.insert(target.plugin_id.clone(), card);
                view.open_notification(NotificationAction::Plugin(target), window, cx);
            })
            .unwrap();
        wait(&mut visual, &|view| {
            view.state.active().unwrap().session.id == background
        });
    }
}

#[gpui_kit::test]
fn declarative_bot_only_plugin_status_matrix(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let manifest_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins/gemini-web/plugin.toml");
    let raw = fs::read_to_string(&manifest_path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("gemini-web");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(plugin_dir.join("plugin.toml"), &raw).unwrap();

    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime,
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let base_snapshot = host.snapshot("gemini-web").unwrap();
    assert_eq!(base_snapshot.state, PluginState::Stopped);

    cx.update(gpui_kit::init);

    for (startup_enabled, enabled, expected_status, expect_restart) in [
        (true, true, "网页 Bot · 已启用", false),
        (true, false, "网页 Bot · 已启用", true),
        (false, true, "网页 Bot · 已停用", true),
        (false, false, "网页 Bot · 已停用", false),
    ] {
        let mut initial = base_snapshot.clone();
        initial.enabled = startup_enabled;
        let mut current = base_snapshot.clone();
        current.enabled = enabled;
        let handle = cx.open_window(size(px(900.), px(650.)), |window, cx| {
            let mut view = TetherWindow::loading(window, cx, View::Plugins, false);
            view.sync_plugin_catalog(
                PluginCatalog {
                    scan: 1,
                    plugins: BTreeMap::from([("gemini-web".into(), Arc::new(initial))]),
                    ..Default::default()
                },
                window,
                cx,
            );
            if enabled != startup_enabled {
                view.sync_plugin_catalog(
                    PluginCatalog {
                        scan: 1,
                        plugins: BTreeMap::from([("gemini-web".into(), Arc::new(current))]),
                        ..Default::default()
                    },
                    window,
                    cx,
                );
            }
            view
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        draw(&mut visual);
        let labels = visual.update(|window, _| {
            texts(window)
                .iter()
                .filter(|t| t.visible())
                .map(|t| t.text().to_string())
                .collect::<Vec<_>>()
        });
        assert!(
            labels.iter().any(|l| l == expected_status),
            "startup_enabled={startup_enabled}, enabled={enabled}: expected {expected_status}, got {labels:?}"
        );
        assert_eq!(
            labels.iter().any(|l| l == "重启生效"),
            expect_restart,
            "startup_enabled={startup_enabled}, enabled={enabled}: labels={labels:?}"
        );
    }

    // 确认 Crashed 状态优先级高于 declarative_bot_only
    let mut crashed = base_snapshot.clone();
    crashed.enabled = true;
    crashed.state = PluginState::Crashed {
        message: "boom".into(),
    };
    let handle = cx.open_window(size(px(900.), px(650.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugins, false);
        view.sync_plugin_catalog(
            PluginCatalog {
                scan: 1,
                plugins: BTreeMap::from([("gemini-web".into(), Arc::new(crashed))]),
                ..Default::default()
            },
            window,
            cx,
        );
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    wait_for_plugin_text(&mut visual, "已崩溃");
}

#[gpui_kit::test]
fn gemini_web_plugin_bot_is_selectable_alongside_builtin_gemini(cx: &mut TestAppContext) {
    use std::borrow::Cow;
    use tether_bots::{
        BotAdapter, BotConfigField, BotConfigFieldKind, BotConfigValue, BotDescriptor,
        GeminiBotAdapter, MemorySecretStore as BotMemorySecretStore,
    };

    let manifest_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins/gemini-web/plugin.toml");
    let raw = fs::read_to_string(&manifest_path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("gemini-web");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(plugin_dir.join("plugin.toml"), &raw).unwrap();

    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let spec = host.snapshot("gemini-web").unwrap().manifest.bots[0].clone();
    assert_eq!(spec.id, "gemini-web");
    assert_eq!(
        spec.web_url.as_deref(),
        Some("https://gemini.google.com/app")
    );
    assert!(!spec.managed);

    let gemini_web_desc = BotDescriptor {
        id: Cow::Owned(spec.id),
        display_name: Cow::Owned(spec.display_name),
        web_url: spec.web_url.map(Cow::Owned),
        fields: Cow::Owned(
            spec.fields
                .into_iter()
                .map(|field| BotConfigField {
                    id: Cow::Owned(field.id),
                    label: Cow::Owned(field.label),
                    kind: BotConfigFieldKind::WebUrl,
                    secret: field.secret,
                    required: field.required,
                    default: field.default.map(BotConfigValue::Text),
                })
                .collect(),
        ),
        web_presentation: None,
        web_notification: None,
    };
    let gemini = GeminiBotAdapter::new(runtime, Arc::new(BotMemorySecretStore::default()));
    let refs = [gemini.descriptor(), &gemini_web_desc];

    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(650.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::BotWeb, false);
        view.bridge = crate::ui::bridge::BridgeState::with_test_bots(&refs);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    handle
        .update(&mut visual, |view, window, cx| {
            let web_ids: Vec<_> = view
                .bridge
                .web_bots()
                .map(|(bot, _)| bot.id.to_string())
                .collect();
            assert_eq!(web_ids, vec!["gemini", "gemini-web"]);
            view.select_bot_web("gemini-web", window, cx);
            assert_eq!(
                view.selected_web_bot().map(|bot| bot.id.to_string()),
                Some("gemini-web".to_string())
            );
            view.select_bot_web("gemini", window, cx);
            assert_eq!(
                view.selected_web_bot().map(|bot| bot.id.to_string()),
                Some("gemini".to_string())
            );
        })
        .unwrap();
}

#[gpui_kit::test]
fn nested_clickable_boxes_dispatch_only_the_innermost_action(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let plugin = root.path().join("nested");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"
protocol_version=3
id="nested"
name="嵌套点击"
version="1"
entry="python3 main.py"
slots=["main_view"]
[entries.rail]
target="main_view"
icon="users"
label="画布"
"#,
    )
    .unwrap();
    fs::write(plugin.join("main.py"),r#"
import json, sys
actions = []
for line in sys.stdin:
    event = json.loads(line)
    if event.get("event") == "host.init":
        root = {"kind":"column","children":[
            {"kind":"box","action_id":"reset","children":[
                {"kind":"text","value":"空白复位"},
                {"kind":"box","action_id":"select","children":[{"kind":"text","value":"选择成员"}]}]},
            {"kind":"button","label":"读取动作","action_id":"read"}]}
    elif event.get("event") == "ui.action":
        action = event["params"]["action_id"]
        if action != "read":
            actions.append(action)
            continue
        root = {"kind":"text","value":",".join(actions)}
    else:
        continue
    print(json.dumps({"event":"ui.render","params":{"slot":"main_view","root":root}}),flush=True)
"#).unwrap();
    let handle = start_panel_fixture(cx, root.path(), View::Plugin("nested".into()), px(1000.));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "选择成员");
    for label in ["选择成员", "空白复位", "读取动作"] {
        let position = visual.update(|window, _| {
            texts(window)
                .into_iter()
                .find(|t| t.visible() && t.text() == label)
                .unwrap()
                .bounds()
                .center()
        });
        visual.simulate_click(position, Default::default());
    }
    // 第三次点击作为队列屏障，若内层点击冒泡则会多出一次 reset。
    wait_for_plugin_text(&mut visual, "select,reset");
}

#[gpui_kit::test]
fn inspector_promotes_in_place_and_plugin_tabs_suspend_business_cards(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    for (id, manifest) in [
        (
            "room",
            r#"
slots=["main_view","right_panel"]
[entries.rail]
target="main_view"
icon="users"
label="群聊"
context_actions=true
"#,
        ),
        (
            "review",
            r#"
slots=["right_panel","command_tab","popover","modal"]
[[entries.header_actions]]
id="review"
icon="file-diff"
label="检视"
mode="popover"
scope="context"
surfaces=["card","panel","tab"]
"#,
        ),
        (
            "legacy",
            r#"
slots=["popover","command_tab"]
[[entries.header_actions]]
id="notes"
mode="popover"
label="笔记"
icon="pencil"
"#,
        ),
    ] {
        let dir = root.path().join(id);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("plugin.toml"),format!("protocol_version=3\nid='{id}'\nname='{id}'\nversion='1'\nentry='python3 main.py'\n{manifest}")).unwrap();
        fs::write(dir.join("main.py"),r#"
import json,sys
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.shutdown":break
    if f.get("event")=="ui.slot_state" and f["params"]["visible"]:
        slot=f["params"]["slot"]
        print(json.dumps(dict(event="ui.render",params=dict(slot=slot,root=dict(kind="text",value="mounted:"+slot)))),flush=True)
"#).unwrap();
    }
    let handle = start_panel_fixture(cx, root.path(), View::Command, px(1580.));
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let rpc = |v: &mut VisualTestContext, plugin, method, params| {
        plugin_call(handle, v, plugin, method, params)
            .try_recv()
            .unwrap()
            .unwrap()
    };
    let state = |v: &mut VisualTestContext| rpc(v, "room", "app.get_state", json!({}));
    let switch = |v: &mut VisualTestContext, view| {
        handle
            .update(v, |t, w, cx| t.set_view(view, w, cx))
            .unwrap();
        draw(v);
    };
    wait_for_plugin_element(&mut visual, "plugin-header-action:review:review");
    // 指挥台记住显式浮卡，离开后从群聊升格时不得自动恢复。
    rpc(
        &mut visual,
        "review",
        "ui.set_surface",
        json!({"open":true,"mode":"card"}),
    );
    draw(&mut visual);
    assert_eq!(state(&mut visual)["popover"]["plugin_id"], "review");
    switch(&mut visual, View::Plugin("room".into()));
    rpc(
        &mut visual,
        "room",
        "ui.set_right_panel",
        json!({"open":true}),
    );
    rpc(
        &mut visual,
        "review",
        "ui.set_right_panel",
        json!({"open":true,"role":"inspector"}),
    );
    wait_for_plugin_text(&mut visual, "mounted:right_panel");
    assert_eq!(state(&mut visual)["right_panel"]["role"], "inspector");
    let start = visual.debug_bounds("panel-resize").unwrap().center();
    let width = visual
        .debug_bounds("plugin-right-panel")
        .unwrap()
        .size
        .width;
    let limit = handle
        .update(&mut visual, |v, w, _| v.panel_limit(w))
        .unwrap();
    let end = point(start.x - (px(limit + 68.) - width), start.y);
    visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("edge-hint").is_some());
    visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
    wait_for_plugin_text(&mut visual, "mounted:command_tab");
    let full = state(&mut visual);
    assert_eq!(full["active_view"], "plugin:room");
    assert_eq!(full["command_tabs"][0]["plugin_id"], "review");
    assert_eq!(full["command_tabs"][0]["active"], true);
    assert!(full["modal"].is_null() && full["popover"].is_null());
    assert_eq!(full["right_panel"]["plugin_id"], "room");
    rpc(
        &mut visual,
        "legacy",
        "ui.set_command_tab",
        json!({"open":true,"target_view":"current","focus":false}),
    );
    draw(&mut visual);
    let legacy = visual.debug_bounds("plugin-tab:aux:legacy").unwrap();
    visual.simulate_mouse_move(legacy.center(), None, Default::default());
    click(&mut visual, "plugin-tab-close:aux:legacy");
    assert_eq!(state(&mut visual)["command_tabs"], full["command_tabs"]);
    // 默认目标仍是指挥台，关闭指挥台标签不影响主视图自己的标签。
    rpc(
        &mut visual,
        "review",
        "ui.set_command_tab",
        json!({"open":true}),
    );
    draw(&mut visual);
    assert_eq!(state(&mut visual)["active_view"], "command");
    assert!(state(&mut visual)["popover"].is_null());
    click(&mut visual, "plugin-tab-close:review");
    assert_eq!(state(&mut visual)["active_view"], "plugin:room");
    assert_eq!(state(&mut visual)["command_tabs"], full["command_tabs"]);
    click(&mut visual, "plugin-tab-close:aux:review");
    assert_eq!(state(&mut visual)["command_tabs"], json!([]));
    switch(&mut visual, View::Command);
    for id in ["legacy", "review"] {
        handle
            .update(&mut visual, |v, w, cx| v.activate_command_tab(None, w, cx))
            .unwrap();
        draw(&mut visual);
        assert_eq!(state(&mut visual)["popover"]["plugin_id"], "review");
        // 旧清单没有 tab_entries，激活时也应收起其他插件的浮卡。
        rpc(&mut visual, id, "ui.set_command_tab", json!({"open":true}));
        assert!(state(&mut visual)["popover"].is_null());
        for width in [920., 1580.] {
            visual.simulate_resize(size(px(width), px(600.)));
            draw(&mut visual);
            assert!(state(&mut visual)["popover"].is_null());
        }
    }
}

#[gpui_kit::test]
fn narrow_diff_panel_keeps_dirty_actions_and_line_counts_on_one_row(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("sample");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        r#"
protocol_version=3
id="sample"
name="变更"
version="1"
entry="python3 -B fixture.py"
slots=["right_panel"]
panel_header=false
right_panel_width=322
"#,
    )
    .unwrap();
    fs::write(
        dir.join("fixture.py"),
        r#"
import json, sys
for line in sys.stdin:
    event=json.loads(line).get("event")
    if event=="host.shutdown": break
    if event=="host.init":
        editor=dict(kind="diff_editor",key="change",path="long/directory/a.js",revision=1,
                    original="before",modified="after",mode="unified",grow=True,
                    save_action_id="save",change_action_id="edit")
        bar=dict(kind="row",wrap=False,align="center",children=[
            dict(kind="text",value="+123",tone="success",style="caption",max_lines=1),
            dict(kind="text",value="−42",tone="danger",style="caption",max_lines=1),
            dict(kind="spacer",size="flex"),
            dict(kind="button",label="保存 ⌘S",size="xs",tone="primary",diff_action="save",diff_key="change"),
            dict(kind="button",label="放弃",size="xs",icon="undo-2",diff_action="discard",diff_key="change")])
        root=dict(kind="column",grow=True,children=[bar,editor])
        print(json.dumps(dict(event="ui.render",params=dict(slot="right_panel",root=root))),flush=True)
        print(json.dumps(dict(event="ui.set_right_panel",params=dict(open=True))),flush=True)
"#,
    )
    .unwrap();
    let handle = start_panel_fixture(cx, root.path(), View::Command, px(1250.));
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut visual, "+123");
    let panel = visual.debug_bounds("plugin-right-panel").unwrap();
    assert_eq!(panel.size.width, px(322.));
    visual.update(|window, _| {
        let labels = texts(window);
        let bounds = |name: &str| {
            labels
                .iter()
                .find(|t| t.visible() && t.text() == name)
                .unwrap()
                .bounds()
        };
        let plus = bounds("+123");
        let minus = bounds("−42");
        assert!(
            plus.size.width >= px(24.) && minus.size.width >= px(16.),
            "{plus:?} {minus:?}"
        );
        assert!(plus.size.height <= px(20.) && minus.size.height <= px(20.));
        assert_eq!(plus.top(), minus.top());
        let controls = snapshots(window);
        for name in ["保存 ⌘S", "放弃"] {
            let button = controls
                .iter()
                .find(|b| b.visible() && b.label() == Some(name))
                .unwrap()
                .bounds();
            assert!(button.left() >= minus.right() && button.right() <= panel.right());
            assert!((button.center().y - plus.center().y).abs() <= px(2.));
        }
    });
}

#[gpui_kit::test]
fn scoped_entries_tools_and_system_cards_are_independent(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    for (id, manifest) in [
        (
            "room",
            r#"
slots=["main_view","main_header","header_tools","popover","right_panel","command_tab"]
[entries.rail]
target="main_view"
icon="users"
label="群聊"
context_actions=true
hide_host_header=true
[[entries.header_actions]]
id="people"
mode="popover"
icon="users"
label="成员"
scope="view_local"
views=["command","plugin:room"]
surfaces=["card","panel","tab"]
[[entries.header_actions]]
id="other"
mode="action"
icon="file"
label="另一个面板"
scope="view_local"
surfaces=["panel"]
"#,
        ),
        (
            "tools",
            r#"
slots=["popover"]
[[entries.header_actions]]
id="status"
mode="popover"
placement="system"
scope="global"
label="连接"
icon="link"
[[entries.header_actions]]
id="search"
mode="action"
scope="context"
views=["plugin:room"]
label="搜索"
icon="search"
"#,
        ),
    ] {
        let dir = root.path().join(id);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("plugin.toml"),format!("protocol_version=3\nid='{id}'\nname='{id}'\nversion='1'\nentry='python3 main.py'\n{manifest}")).unwrap();
    }
    let host = PluginHost::discover_in_with_settings(
        Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap()),
        [root.path()],
        PluginSettingsStore::new(
            root.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let mut room = host.snapshot("room").unwrap();
    let mut tools = host.snapshot("tools").unwrap();
    for s in [&mut room, &mut tools] {
        s.state = PluginState::Running;
        s.views.insert(
            PluginSlot::Popover,
            serde_json::from_value(json!({"kind":"text","value":s.manifest.id})).unwrap(),
        );
    }
    room.views.insert(PluginSlot::HeaderTools,serde_json::from_value(json!({"kind":"row","children":[{"kind":"context_actions"},{"kind":"context_actions"}]})).unwrap());
    room.views.insert(PluginSlot::MainHeader,serde_json::from_value(json!({
        "kind":"tab_strip","key":"topics","items":[{"id":"room","label":"原话题"}],
        "active_id":"room","select_action_id":"select","close_action_id":"close","reorder_action_id":"move"
    })).unwrap());
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let handle = cx.open_window(size(px(1250.), px(690.)), |w, cx| {
        let mut view = TetherWindow::loading(w, cx, View::Command, false);
        view.sync_plugin_catalog(
            PluginCatalog {
                scan: 1,
                plugins: BTreeMap::from([
                    ("room".into(), Arc::new(room)),
                    ("tools".into(), Arc::new(tools)),
                ]),
                ..Default::default()
            },
            w,
            cx,
        );
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let change = |v: &mut VisualTestContext, view| {
        handle
            .update(v, |t, w, cx| t.set_view(view, w, cx))
            .unwrap();
        draw(v);
    };
    let rpc = |v: &mut VisualTestContext, plugin, method, params| {
        plugin_call(handle, v, plugin, method, params)
            .try_recv()
            .unwrap()
    };
    let state = |v: &mut VisualTestContext| rpc(v, "room", "app.get_state", json!({})).unwrap();
    let entry = "plugin-header-action:room:people";
    let search = "plugin-header-action:tools:search";
    for _ in 0..2 {
        assert!(visual.debug_bounds(entry).is_none());
        assert!(visual.debug_bounds(search).is_none());
        assert!(state(&mut visual)["right_surface"].is_null());
        for (method, params) in [
            ("ui.set_surface", json!({"open":true,"mode":"card"})),
            (
                "ui.set_surface",
                json!({"open":true,"mode":"panel","entry_id":"people"}),
            ),
            ("ui.set_command_tab", json!({"open":true})),
        ] {
            assert_eq!(
                rpc(&mut visual, "room", method, params).unwrap_err().code,
                "unavailable"
            );
        }
        // 没有活动标签时，旧接口仍不能猜测应打开哪个入口。
        assert_eq!(
            rpc(
                &mut visual,
                "room",
                "ui.set_right_panel",
                json!({"open":true})
            )
            .unwrap_err()
            .code,
            "invalid_params"
        );
        change(&mut visual, View::Plugin("room".into()));
        assert!(visual.debug_bounds(entry).is_some());
        assert!(visual.debug_bounds(search).is_some());
        assert_eq!(
            visual.update(|window, _| snapshots(window)
                .iter()
                .filter(|s| s.visible() && s.label() == Some("搜索"))
                .count()),
            1
        );
        assert!(handle
            .read_with(&visual, |v, _| v
                .plugins
                .visible
                .contains(&("room".into(), PluginSlot::HeaderTools)))
            .unwrap());
        rpc(
            &mut visual,
            "room",
            "ui.set_surface",
            json!({"open":true,"mode":"card"}),
        )
        .unwrap();
        click(&mut visual, "plugin-system-action:tools:status");
        draw(&mut visual);
        assert_eq!(
            visual
                .debug_bounds("plugin-system-popover")
                .unwrap()
                .size
                .width,
            px(288.)
        );
        assert_eq!(
            visual.debug_bounds("plugin-popover").unwrap().size.width,
            px(340.)
        );
        assert_eq!(state(&mut visual)["popover"]["plugin_id"], "tools");
        assert_eq!(state(&mut visual)["right_surface"]["entry_id"], "people");
        visual.simulate_keystrokes("escape");
        draw(&mut visual);
        assert_eq!(state(&mut visual)["popover"]["plugin_id"], "room");
        // 拖过阈值后回撤，以及窗口失焦，都不得升格。
        for deactivate in [false, true] {
            let start = visual.debug_bounds("surface-grip").unwrap().center();
            let far = point(start.x, start.y + px(72.));
            visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
            visual.simulate_mouse_move(far, MouseButton::Left, Default::default());
            if deactivate {
                visual.deactivate_window();
            }
            let end = if deactivate {
                far
            } else {
                point(start.x, start.y + px(55.))
            };
            visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
            visual.update(|w, _| w.activate_window());
            draw(&mut visual);
            assert_eq!(state(&mut visual)["right_surface"]["mode"], "card");
        }
        for (dy, mode) in [(56., "panel"), (-56., "card")] {
            let start = visual.debug_bounds("surface-grip").unwrap().center();
            let end = point(start.x, start.y + px(dy));
            visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
            visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
            visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
            draw(&mut visual);
            assert_eq!(state(&mut visual)["right_surface"]["mode"], mode);
        }
        rpc(
            &mut visual,
            "room",
            "ui.set_surface",
            json!({"entry_id":"people","open":true,"mode":"panel"}),
        )
        .unwrap();
        draw(&mut visual);
        for (over, cancel, expected) in [
            (64., true, "panel"),
            (63., false, "panel"),
            (64., false, "tab"),
        ] {
            let start = visual.debug_bounds("panel-resize").unwrap().center();
            let width = visual
                .debug_bounds("plugin-right-panel")
                .unwrap()
                .size
                .width;
            let limit = handle
                .update(&mut visual, |v, w, _| v.panel_limit(w))
                .unwrap();
            let end = point(start.x - (px(limit + over) - width), start.y);
            visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
            visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
            draw(&mut visual);
            let sample = handle
                .read_with(&visual, |v, _| {
                    v.shell_drag
                        .as_ref()
                        .map(|d| (d.edge.clone(), d.delta, d.initial, d.armed()))
                })
                .unwrap();
            assert_eq!(
                visual.debug_bounds("edge-hint").is_some(),
                over >= 64.,
                "{sample:?} start {start:?} end {end:?} width {width:?}"
            );
            if cancel {
                visual.simulate_keystrokes("escape");
            }
            visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
            draw(&mut visual);
            assert_eq!(state(&mut visual)["right_surface"]["mode"], expected);
        }
        // 同名话题和辅助标签分别处理，收回与关闭均留在原视图。
        for action in ["ui.set_surface", "ui.set_right_panel", "close"] {
            if action != "ui.set_surface" {
                rpc(
                    &mut visual,
                    "room",
                    "ui.set_surface",
                    json!({"entry_id":"people","open":true,"mode":"tab"}),
                )
                .unwrap();
                draw(&mut visual);
            }
            assert_eq!(state(&mut visual)["active_view"], "plugin:room");
            click(&mut visual, "plugin-tab:room");
            assert_eq!(state(&mut visual)["command_tabs"][0]["active"], false);
            click(&mut visual, "plugin-tab:aux:room");
            assert_eq!(state(&mut visual)["right_surface"]["mode"], "tab");
            if action == "close" {
                click(&mut visual, "plugin-tab-close:aux:room");
            } else {
                let params = if action == "ui.set_surface" {
                    json!({"open":true,"mode":"panel"})
                } else {
                    json!({"open":true})
                };
                rpc(&mut visual, "room", action, params).unwrap();
                draw(&mut visual);
                let current = state(&mut visual);
                assert_eq!(current["right_surface"]["mode"], "panel");
                assert_eq!(current["right_surface"]["entry_id"], "people");
                assert!(visual.debug_bounds("plugin-right-panel").is_some());
            }
            let returned = state(&mut visual);
            assert_eq!(returned["active_view"], "plugin:room");
            assert_eq!(returned["command_tabs"], json!([]));
        }
        for mode in ["panel", "panel", "tab", "tab", "card"] {
            rpc(
                &mut visual,
                "room",
                "ui.set_surface",
                json!({"entry_id":"people","open":true,"mode":mode}),
            )
            .unwrap();
            draw(&mut visual);
            let s = state(&mut visual);
            assert_eq!(s["right_surface"]["mode"], mode, "{s}");
            assert!(matches!(
                s["right_panel"]["mode"].as_str(),
                Some("overlay" | "docked")
            ));
        }
        assert_eq!(state(&mut visual)["active_view"], "plugin:room");
        change(&mut visual, View::Command);
    }
    change(&mut visual, View::BotWeb);
    assert!(visual
        .debug_bounds("plugin-system-action:tools:status")
        .is_none());
}

#[gpui_kit::test]
fn island_handles_restore_sidebar_and_reorder_equal_tabs_at_minimum_size(cx: &mut TestAppContext) {
    use crate::ui::{BridgeState, GAP};
    use tether_bots::BotDescriptor;
    let bots = ["a", "b", "c"].map(|id| BotDescriptor {
        id: id.to_owned().into(),
        display_name: format!("网页 {id}").into(),
        web_url: Some("https://example.invalid".into()),
        web_notification: None,
        web_presentation: None,
        fields: (&[][..]).into(),
    });
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.bridge = BridgeState::with_test_bots(&bots.each_ref());
        for id in ["one", "two", "three"] {
            view.plugins
                .tabs_mut(&view.view)
                .items
                .push(super::CommandTab {
                    plugin_id: id.into(),
                    title: format!("标签页 {id}"),
                    return_view: None,
                    icon: None,
                    badge: None,
                    badge_tone: None,
                });
        }
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    let drag = |v: &mut VisualTestContext, selector, dx: f32, cancel: bool| {
        let start = v.debug_bounds(selector).unwrap().center();
        let end = point(start.x + px(dx), start.y);
        v.simulate_mouse_down(start, MouseButton::Left, Default::default());
        v.simulate_mouse_move(end, MouseButton::Left, Default::default());
        draw(v);
        if cancel {
            v.simulate_keystrokes("escape");
        }
        v.simulate_mouse_up(end, MouseButton::Left, Default::default());
        draw(v);
    };
    let first = visual.debug_bounds("plugin-tab:one").unwrap();
    let last = visual.debug_bounds("plugin-tab:three").unwrap();
    assert!((first.size.width - last.size.width).abs() <= px(1.));
    let area = visual.debug_bounds("plugin-tab-strip:viewport").unwrap();
    assert!(
        (first.size.width - (area.size.width - px(9.)) / 4.).abs() <= px(1.),
        "{first:?} {area:?}"
    );
    assert!(visual.debug_bounds("command-tab-add").unwrap().left() >= last.right());
    drag(&mut visual, "sidebar-resize", 44., false);
    let sidebar = visual.debug_bounds("sidebar-island").unwrap();
    assert_eq!(sidebar.size.width, px(280.));
    assert_eq!(
        visual.debug_bounds("main-island").unwrap().left() - sidebar.right(),
        px(GAP)
    );
    drag(&mut visual, "sidebar-resize", -132., true);
    assert_eq!(
        visual.debug_bounds("sidebar-island").unwrap().size.width,
        px(280.)
    );
    drag(&mut visual, "sidebar-resize", -132., false);
    assert!(visual.debug_bounds("sidebar-island").is_none());
    assert!(visual.debug_bounds("toggle-sidebar").is_none());
    assert!(visual.debug_bounds("expand-sidebar").is_some());
    let assert_selection = |v: &mut VisualTestContext| {
        assert_eq!(
            v.debug_bounds("rail-selection").unwrap().center(),
            v.debug_bounds("rail-item:command").unwrap().center()
        );
    };
    assert_selection(&mut visual);
    click(&mut visual, "expand-sidebar");
    draw(&mut visual);
    assert_selection(&mut visual);
    assert_eq!(
        visual.debug_bounds("sidebar-island").unwrap().size.width,
        px(280.)
    );
    let reorder = |v: &mut VisualTestContext, a, b| {
        let from = v.debug_bounds(a).unwrap().center();
        let to = v.debug_bounds(b).unwrap().center();
        v.simulate_mouse_down(from, MouseButton::Left, Default::default());
        v.simulate_mouse_move(
            from + point(px(12.), px(0.)),
            MouseButton::Left,
            Default::default(),
        );
        v.simulate_mouse_move(to, MouseButton::Left, Default::default());
        v.simulate_mouse_up(to, MouseButton::Left, Default::default());
        draw(v);
        assert!(v.debug_bounds(a).unwrap().left() > v.debug_bounds(b).unwrap().left());
    };
    reorder(&mut visual, "plugin-tab:one", "plugin-tab:three");
    click(&mut visual, "rail-item:bot_web");
    draw(&mut visual);
    assert!(visual.debug_bounds("bot-sidebar-placeholder").is_some());
    assert!(
        visual.debug_bounds("bot-web-toolbar").unwrap().bottom()
            < visual.debug_bounds("bot-tabs").unwrap().top()
    );
    reorder(&mut visual, "plugin-tab:a", "plugin-tab:c");
    visual.simulate_keystrokes("cmd-\\");
    draw(&mut visual);
    assert!(visual.debug_bounds("bot-sidebar-placeholder").is_none());
    assert_eq!(
        visual.debug_bounds("plugin-tab:a").unwrap().size.width,
        px(210.)
    );
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn preview_header_keeps_foreign_panel_or_card_with_a_background_tab(cx: &mut TestAppContext) {
    use tether_plugins::SurfaceMode::{Card, Panel, Tab};
    let root = tempfile::tempdir().unwrap();
    let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    review_fixture(root.path());
    let dst = root.path().join("file-preview");
    fs::create_dir_all(dst.join("web")).unwrap();
    for entry in fs::read_dir(bundled.join("file-preview")).unwrap() {
        let path = entry.unwrap().path();
        if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("py" | "toml")
        ) {
            fs::copy(&path, dst.join(path.file_name().unwrap())).unwrap();
        }
    }
    fs::copy(
        bundled.join("file-preview/web/index.html"),
        dst.join("web/index.html"),
    )
    .unwrap();
    let handle = start_panel_fixture(cx, root.path(), View::Command, px(930.));
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let preview = "file-preview";
    let trigger = "plugin-header-action:file-preview:toggle_preview";
    wait_for_plugin_element(&mut visual, trigger);
    wait_for_plugin_element(
        &mut visual,
        "plugin-header-action:review-fixture:toggle_diff",
    );
    let open = |v: &mut VisualTestContext, plugin, mode| {
        plugin_call(
            handle,
            v,
            plugin,
            "ui.set_surface",
            json!({"open":true,"mode":mode}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(v);
    };
    open(&mut visual, preview, Panel);
    open(&mut visual, preview, Tab);
    let native = handle
        .update(&mut visual, |view, window, cx| {
            assert_eq!(
                view.plugin_webview_target(),
                Some((preview, PluginSlot::CommandTab))
            );
            view.activate_command_tab(None, window, cx);
            view.plugin_webview.clone()
        })
        .unwrap();
    draw(&mut visual);
    for (mode, width) in [(Card, 930.), (Panel, 930.), (Panel, 1600.), (Card, 1600.)] {
        visual.simulate_resize(size(px(width), px(600.)));
        draw(&mut visual);
        open(&mut visual, "review-fixture", mode);
        let position = visual.debug_bounds(trigger).unwrap().center();
        visual.simulate_mouse_down(position, MouseButton::Left, Default::default());
        handle
            .read_with(&visual, |view, _| {
                let surface = view.right_surface().unwrap();
                assert_eq!(
                    (surface.plugin_id.as_str(), surface.mode),
                    ("review-fixture", mode)
                );
            })
            .unwrap();
        visual.simulate_mouse_up(position, MouseButton::Left, Default::default());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            visual.run_until_parked();
            draw(&mut visual);
            let switched = handle
                .read_with(&visual, |view, _| {
                    assert!(view.plugins.tabs(&view.view).active.is_none());
                    assert!(view
                        .plugins
                        .tabs(&view.view)
                        .items
                        .iter()
                        .any(|t| t.plugin_id == preview));
                    view.right_surface()
                        .is_some_and(|s| s.plugin_id == preview && s.mode == mode)
                })
                .unwrap();
            if switched {
                break;
            }
            assert!(Instant::now() < deadline, "文件预览未沿用 {mode:?}");
            thread::sleep(Duration::from_millis(5));
        }
        handle
            .read_with(&visual, |view, _| {
                assert!(std::rc::Rc::ptr_eq(&native, &view.plugin_webview));
                assert_eq!(
                    view.plugin_webview_target(),
                    (mode == Panel).then_some((preview, PluginSlot::RightPanel))
                );
                assert!(!view
                    .plugins
                    .visible
                    .contains(&("review-fixture".into(), mode.slot())));
            })
            .unwrap();
    }
}

#[gpui_kit::test]
fn progressive_surface_morph_preserves_bounds_and_limits_preview(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("morph");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        r#"
protocol_version=3
id="morph"
name="Morph"
version="1"
entry="python3 main.py"
panel_header=false
right_panel_width=480
slots=["right_panel","command_tab","popover"]
[[entries.header_actions]]
id="review"
icon="file-diff"
label="检视"
mode="popover"
scope="context"
surfaces=["card","panel","tab"]
"#,
    )
    .unwrap();
    fs::write(dir.join("main.py"),r#"
import json,sys
opens=0
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.shutdown":break
    if f.get("event")=="ui.slot_state" and f["params"]["slot"]=="popover" and f["params"]["visible"]:
        opens+=1
        if opens==1:
            print(json.dumps(dict(event="ui.render",params=dict(slot="popover",root=dict(kind="text",value="source")))),flush=True)
        if opens==3:
            print(json.dumps(dict(event="ui.render",params=dict(slot="right_panel",root=dict(kind="text",value="cached")))),flush=True)
"#).unwrap();
    let handle = start_panel_fixture(cx, root.path(), View::Command, px(1660.));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_element(&mut v, "plugin-header-action:morph:review");
    let switch = |v: &mut VisualTestContext, mode: &str| {
        plugin_call(
            handle,
            v,
            "morph",
            "ui.set_surface",
            json!({"open":true,"mode":mode}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(v);
        handle
            .read_with(v, |view, _| assert!(view.plugins.exiting_panel.is_none()))
            .unwrap();
    };
    let tick = |v: &mut VisualTestContext, ms| {
        v.executor().advance_clock(Duration::from_millis(ms));
        v.run_until_parked();
        draw(v);
    };
    let body = |v: &mut VisualTestContext| v.debug_bounds("main-body").unwrap().size.width;
    let panel = |v: &mut VisualTestContext| v.debug_bounds("plugin-right-panel").unwrap();
    let card = |v: &mut VisualTestContext| v.debug_bounds("plugin-popover").unwrap();
    switch(&mut v, "card");
    wait_for_plugin_text(&mut v, "source");
    tick(&mut v, 300);
    let original = card(&mut v);
    let width = body(&mut v);
    switch(&mut v, "panel");
    assert_eq!(panel(&mut v), original);
    assert_eq!(body(&mut v), width);
    assert!(v.debug_bounds("plugin-popover").is_none());
    assert!(v.debug_bounds("surface-preview").is_some());
    assert!(v.debug_bounds("plugin-panel-header").is_none());
    tick(&mut v, 80);
    let partial = panel(&mut v);
    assert!(partial.size.width > original.size.width);
    let partial_width = body(&mut v);
    assert!(partial_width < width);
    let grip = v.debug_bounds("surface-grip").unwrap().center();
    v.simulate_mouse_down(grip, MouseButton::Left, Default::default());
    draw(&mut v);
    assert_eq!(panel(&mut v), partial);
    assert_eq!(body(&mut v), partial_width);
    tick(&mut v, 250);
    assert_eq!(panel(&mut v), partial);
    let up = point(grip.x, grip.y - px(64.));
    v.simulate_mouse_move(up, MouseButton::Left, Default::default());
    draw(&mut v);
    let dragged = panel(&mut v);
    assert_eq!(dragged.origin, partial.origin);
    assert_eq!(dragged.size.width, partial.size.width);
    assert!(dragged.size.height < partial.size.height);
    assert_eq!(body(&mut v), partial_width);
    v.simulate_mouse_up(up, MouseButton::Left, Default::default());
    draw(&mut v);
    assert_eq!(card(&mut v), dragged);
    assert_eq!(body(&mut v), partial_width);
    tick(&mut v, 250);
    assert_eq!(card(&mut v), original);
    handle
        .update(&mut v, |view, _, _| {
            view.plugins
                .cards
                .get_mut("morph")
                .unwrap()
                .widgets
                .remove(&super::Surface::Slot(PluginSlot::Popover));
        })
        .unwrap();
    switch(&mut v, "panel");
    handle
        .read_with(&v, |view, _| {
            let card = &view.plugins.cards["morph"];
            assert!(!card
                .widgets
                .contains_key(&super::Surface::Slot(PluginSlot::Popover)));
            assert_eq!(card.snapshot.render_generations[&PluginSlot::Popover], 1);
        })
        .unwrap();
    tick(&mut v, 121);
    assert!(v.debug_bounds("surface-preview").is_none());
    assert!(v.debug_bounds("plugin-panel-header").is_some());
    tick(&mut v, 120);
    let full = panel(&mut v);
    assert_eq!(full.size.width, px(480.));
    assert!(body(&mut v) < partial_width);
    switch(&mut v, "card");
    assert_eq!(card(&mut v), full);
    assert!(v.debug_bounds("plugin-right-panel").is_none());
    tick(&mut v, 65);
    let mid = card(&mut v);
    assert!(mid.size.height < full.size.height && mid.size.height > original.size.height);
    let mid_width = body(&mut v);
    switch(&mut v, "panel");
    assert_eq!(panel(&mut v), mid);
    assert_eq!(body(&mut v), mid_width);
    tick(&mut v, 60);
    let reversed = panel(&mut v);
    assert!(reversed.size.height > mid.size.height);
    switch(&mut v, "card");
    assert_eq!(card(&mut v), reversed);
    tick(&mut v, 250);
    assert_eq!(card(&mut v), original);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !handle
        .read_with(&v, |view, _| {
            view.plugins.cards["morph"]
                .snapshot
                .views
                .contains_key(&PluginSlot::RightPanel)
        })
        .unwrap()
    {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
        v.run_until_parked();
    }
    switch(&mut v, "panel");
    assert!(v.debug_bounds("surface-preview").is_none());
    assert!(v.debug_bounds("plugin-panel-header").is_none());
    tick(&mut v, 80);
    let resize = v.debug_bounds("panel-resize").unwrap().center();
    let before = panel(&mut v);
    let space = body(&mut v);
    v.simulate_mouse_down(resize, MouseButton::Left, Default::default());
    draw(&mut v);
    assert_eq!(panel(&mut v), before);
    assert_eq!(body(&mut v), space);
    let right = point(resize.x + px(20.), resize.y);
    v.simulate_mouse_move(right, MouseButton::Left, Default::default());
    draw(&mut v);
    let narrower = panel(&mut v);
    assert_eq!(narrower.size.width, before.size.width - px(20.));
    assert_eq!(narrower.right(), before.right());
    assert_eq!(body(&mut v), space + px(20.));
    v.simulate_mouse_up(right, MouseButton::Left, Default::default());
    draw(&mut v);
    assert_eq!(panel(&mut v), narrower);
    assert_eq!(body(&mut v), space + px(20.));
    tick(&mut v, 250);
    let full = panel(&mut v);
    assert_eq!(full.size.width, narrower.size.width);
    let start = v.debug_bounds("panel-resize").unwrap().center();
    let end = point(start.x - (px(680.) - full.size.width), start.y);
    v.simulate_mouse_down(start, MouseButton::Left, Default::default());
    v.simulate_mouse_move(end, MouseButton::Left, Default::default());
    draw(&mut v);
    assert!(panel(&mut v).size.width > px(600.));
    let stretched = body(&mut v);
    v.simulate_mouse_up(end, MouseButton::Left, Default::default());
    draw(&mut v);
    assert!(v.debug_bounds("plugin-right-panel").is_none());
    assert!(v.debug_bounds("plugin-command-tab").is_some());
    assert!(v.debug_bounds("surface-preview").is_some());
    assert_eq!(body(&mut v), stretched);
    tick(&mut v, 65);
    let released = body(&mut v);
    tick(&mut v, 200);
    let expanded = body(&mut v);
    assert!(stretched < released && released < expanded);
    switch(&mut v, "panel");
    assert_eq!(body(&mut v), expanded);
    assert!(v.debug_bounds("plugin-command-tab").is_none());
    tick(&mut v, 60);
    assert!(body(&mut v) < expanded && body(&mut v) > stretched);
    tick(&mut v, 200);
    assert_eq!(panel(&mut v), full);
    switch(&mut v, "card");
    v.simulate_resize(size(px(1380.), px(600.)));
    draw(&mut v);
    assert_eq!(card(&mut v).size.width, px(340.));
    let narrow = card(&mut v);
    let narrow_width = body(&mut v);
    switch(&mut v, "panel");
    assert_eq!(panel(&mut v), narrow);
    assert_eq!(body(&mut v), narrow_width);
    tick(&mut v, 60);
    let mixed = body(&mut v);
    tick(&mut v, 200);
    let overlay = panel(&mut v);
    let wide = body(&mut v);
    assert_eq!(overlay.top(), px(0.));
    assert!(wide > mixed && mixed > narrow_width);
    switch(&mut v, "card");
    assert_eq!(card(&mut v), overlay);
    assert_eq!(body(&mut v), wide);
    tick(&mut v, 60);
    assert!(body(&mut v) > narrow_width && body(&mut v) < wide);
    tick(&mut v, 200);
    assert_eq!(card(&mut v), narrow);
    assert_eq!(body(&mut v), narrow_width);
    switch(&mut v, "panel");
    tick(&mut v, 50);
    handle
        .update(&mut v, |view, _, cx| {
            Arc::make_mut(&mut view.plugins.cards.get_mut("morph").unwrap().snapshot)
                .restart_count += 1;
            cx.notify();
        })
        .unwrap();
    draw(&mut v);
    assert_eq!(panel(&mut v), overlay);
    switch(&mut v, "card");
    tick(&mut v, 50);
    v.update(|_, cx| cx.set_reduce_motion(true));
    draw(&mut v);
    assert_eq!(card(&mut v), narrow);
    switch(&mut v, "panel");
    assert_eq!(panel(&mut v), overlay);
    switch(&mut v, "card");
    assert_eq!(card(&mut v), narrow);
}

fn surface_window(cx: &mut TestAppContext, initial: View) -> WindowHandle<TetherWindow> {
    let dir = tempfile::tempdir().unwrap();
    let specs = [
        (
            "aux",
            r#"
slots=["right_panel","popover"]
[[entries.header_actions]]
id="details"
mode="action"
label="详情"
icon="list"
surfaces=["panel"]
[[entries.header_actions]]
id="only"
mode="popover"
label="状态"
icon="list"
auto_dock=false
surfaces=["card"]
"#,
        ),
        (
            "local-tab",
            r#"
slots=["main_view","right_panel","command_tab","popover"]
right_panel_width=400
[entries.rail]
target="main_view"
icon="list"
label="标签"
[[entries.header_actions]]
id="review"
mode="action"
icon="list"
label="检视"
scope="view_local"
surfaces=["panel","tab"]
[[entries.header_actions]]
id="jump"
mode="popover"
icon="list"
label="预览"
scope="view_local"
auto_dock=false
surfaces=["card","tab"]
"#,
        ),
        (
            "local-modal",
            r#"
slots=["main_view","popover","right_panel","modal"]
panel_header=false
popover_header=false
[entries.rail]
target="main_view"
icon="list"
label="原地全屏"
[[entries.header_actions]]
id="jump"
mode="popover"
icon="list"
label="预览"
scope="view_local"
auto_dock=false
fullscreen_mode="modal_full"
surfaces=["card","tab"]
[[entries.header_actions]]
id="review"
mode="action"
icon="list"
label="检视"
scope="view_local"
fullscreen_mode="modal_full"
surfaces=["panel","tab"]
"#,
        ),
    ];
    for (id, spec) in specs {
        let path = dir.path().join(id);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("plugin.toml"),format!("protocol_version=3\nid='{id}'\nname='{id}'\nversion='1'\nentry='python3 main.py'\n{spec}")).unwrap();
    }
    let host = PluginHost::discover_in_with_settings(
        Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap()),
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let plugins = specs
        .into_iter()
        .map(|(id, _)| {
            let mut snapshot = host.snapshot(id).unwrap();
            snapshot.enabled = true;
            snapshot.state = PluginState::Running;
            for &slot in &snapshot.manifest.slots {
                snapshot.views.insert(
                    slot,
                    serde_json::from_value(json!({"kind":"text","value":id})).unwrap(),
                );
            }
            (id.to_owned(), Arc::new(snapshot))
        })
        .collect();
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.open_window(size(px(1640.), px(860.)), |w, cx| {
        let mut view = TetherWindow::loading(w, cx, initial, false);
        view.sync_plugin_catalog(
            PluginCatalog {
                scan: 1,
                plugins,
                ..Default::default()
            },
            w,
            cx,
        );
        view
    })
}

#[gpui_kit::test]
fn single_card_has_no_grip_and_double_click_jumps_to_command_tab(cx: &mut TestAppContext) {
    use gpui_kit::{MouseDownEvent, MouseUpEvent};
    let handle = surface_window(cx, View::Command);
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut v);
    assert!(v.debug_bounds("plugin-popover").is_none());
    click(&mut v, "plugin-header-action:aux:only");
    draw(&mut v);
    assert!(v.debug_bounds("plugin-popover").is_some());
    assert!(v.debug_bounds("surface-grip").is_none());
    handle
        .update(&mut v, |view, w, cx| {
            view.set_view(View::Plugin("local-tab".into()), w, cx)
        })
        .unwrap();
    click(&mut v, "plugin-header-action:local-tab:jump");
    draw(&mut v);
    let position = v.debug_bounds("surface-grip").unwrap().center();
    v.update(|_, cx| cx.set_reduce_motion(false));
    for click_count in [1, 2] {
        v.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        v.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
    }
    draw(&mut v);
    handle
        .read_with(&v, |view, _| {
            assert_eq!(view.view, View::Command);
            assert_eq!(
                view.plugins.tabs(&view.view).active.as_deref(),
                Some("local-tab")
            );
            assert!(view.surface_morph.active());
        })
        .unwrap();
}

#[gpui_kit::test]
fn modal_full_restores_only_a_live_source_and_preserves_physical_slots(cx: &mut TestAppContext) {
    let id = "local-modal";
    let handle = surface_window(cx, View::Plugin(id.into()));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    let rpc = |v: &mut VisualTestContext, method, params| {
        plugin_call(handle, v, id, method, params)
            .try_recv()
            .unwrap()
    };
    let state = |v: &mut VisualTestContext| rpc(v, "app.get_state", json!({})).unwrap();
    let set = |v: &mut VisualTestContext, entry: &str, mode: &str, open: bool| {
        rpc(
            v,
            "ui.set_surface",
            json!({"entry_id":entry,"mode":mode,"open":open}),
        )
        .unwrap();
        draw(v);
    };
    draw(&mut v);
    assert!(state(&mut v)["right_surface"].is_null());
    assert_eq!(
        rpc(&mut v, "ui.set_command_tab", json!({"open":true}))
            .unwrap_err()
            .code,
        "forbidden"
    );
    click(&mut v, "plugin-header-action:local-modal:jump");
    draw(&mut v);
    assert_eq!(state(&mut v)["popover"]["mode"], "docked");
    for dy in [55., 56.] {
        let start = v.debug_bounds("surface-grip").unwrap().center();
        let end = point(start.x, start.y + px(dy));
        v.simulate_mouse_down(start, MouseButton::Left, Default::default());
        v.simulate_mouse_move(end, MouseButton::Left, Default::default());
        draw(&mut v);
        assert_eq!(v.debug_bounds("edge-hint").is_some(), dy >= 56.);
        v.simulate_mouse_up(end, MouseButton::Left, Default::default());
        draw(&mut v);
    }
    let full = state(&mut v);
    assert_eq!(full["active_view"], "plugin:local-modal");
    assert_eq!(full["right_surface"]["mode"], "tab");
    assert_eq!(full["modal"]["size"], "full");
    assert!(full["popover"].is_null());
    assert_eq!(full["command_tabs"], json!([]));
    handle
        .read_with(&v, |view, _| {
            assert!(view
                .plugins
                .visible
                .contains(&(id.into(), PluginSlot::Modal)));
            assert!(!view
                .plugins
                .visible
                .contains(&(id.into(), PluginSlot::Popover)));
            assert!(!view.surface_morph.active());
        })
        .unwrap();
    set(&mut v, "jump", "tab", true);
    v.simulate_keystrokes("escape");
    draw(&mut v);
    assert_eq!(state(&mut v)["right_surface"]["mode"], "card");
    let card = v.debug_bounds("plugin-popover").unwrap();
    v.update(|_, cx| cx.set_reduce_motion(false));
    set(&mut v, "jump", "tab", true);
    assert_eq!(v.debug_bounds("plugin-modal").unwrap(), card);
    v.executor().advance_clock(Duration::from_millis(250));
    draw(&mut v);
    assert_eq!(
        v.debug_bounds("plugin-modal").unwrap().size.width,
        px(1360.)
    );
    v.simulate_click(point(px(18.), px(80.)), Default::default());
    draw(&mut v);
    assert!(v.debug_bounds("plugin-modal").is_none());
    assert_eq!(state(&mut v)["right_surface"]["mode"], "card");
    v.update(|_, cx| cx.set_reduce_motion(true));
    draw(&mut v);
    set(&mut v, "review", "panel", true);
    assert!(v.debug_bounds("surface-grip").is_none());
    let start = v.debug_bounds("panel-resize").unwrap().center();
    let width = v.debug_bounds("plugin-right-panel").unwrap().size.width;
    let limit = handle
        .update(&mut v, |view, w, _| view.panel_limit(w))
        .unwrap();
    let end = point(start.x + width - px(limit + 64.), start.y);
    v.simulate_mouse_down(start, MouseButton::Left, Default::default());
    v.simulate_mouse_move(end, MouseButton::Left, Default::default());
    v.simulate_mouse_up(end, MouseButton::Left, Default::default());
    draw(&mut v);
    assert_eq!(state(&mut v)["modal"]["size"], "full");
    assert_eq!(state(&mut v)["right_panel"]["open"], false);
    click(&mut v, "close-plugin-modal");
    draw(&mut v);
    assert_eq!(state(&mut v)["right_surface"]["mode"], "panel");
    set(&mut v, "review", "tab", true);
    rpc(&mut v, "ui.set_modal", json!({"open":false})).unwrap();
    assert_eq!(state(&mut v)["right_surface"]["mode"], "panel");
    set(&mut v, "review", "panel", false);
    set(&mut v, "review", "tab", true);
    set(&mut v, "review", "tab", false);
    assert!(state(&mut v)["right_surface"].is_null());
    rpc(&mut v, "ui.set_modal", json!({"open":true,"size":"full"})).unwrap();
    set(&mut v, "review", "tab", false);
    assert!(state(&mut v)["right_surface"].is_null());
    assert_eq!(state(&mut v)["modal"]["size"], "full");
    rpc(&mut v, "ui.set_modal", json!({"open":false})).unwrap();
    set(&mut v, "jump", "card", true);
    set(&mut v, "jump", "tab", true);
    for view in [View::Command, View::Plugin(id.into())] {
        handle
            .update(&mut v, |t, w, cx| t.set_view(view, w, cx))
            .unwrap();
        draw(&mut v);
        assert!(state(&mut v)["right_surface"].is_null());
        assert!(state(&mut v)["modal"].is_null());
    }
    set(&mut v, "review", "panel", true);
    set(&mut v, "review", "tab", true);
    handle
        .update(&mut v, |view, w, cx| {
            let mut stopped = (*view.plugins.cards[id].snapshot).clone();
            stopped.state = PluginState::Stopped;
            view.sync_plugin_catalog(
                PluginCatalog {
                    scan: 1,
                    plugins: BTreeMap::from([(id.into(), Arc::new(stopped))]),
                    ..Default::default()
                },
                w,
                cx,
            );
            assert!(view.promoted_modal.is_none());
            assert!(!view.panel_open());
        })
        .unwrap();
    assert!(state(&mut v)["modal"].is_null());
}

#[gpui_kit::test]
fn promoted_tab_keeps_identity_beside_restored_panel(cx: &mut TestAppContext) {
    let handle = surface_window(cx, View::Command);
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    let open = |v: &mut VisualTestContext, id: &str, entry: &str, mode: &str| {
        plugin_call(
            handle,
            v,
            id,
            "ui.set_surface",
            json!({"open":true,"mode":mode,"entry_id":entry}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(v);
    };
    open(&mut v, "aux", "details", "panel");
    let aux = v.debug_bounds("plugin-right-panel").unwrap();
    handle
        .update(&mut v, |view, w, cx| {
            view.set_view(View::Plugin("local-tab".into()), w, cx)
        })
        .unwrap();
    draw(&mut v);
    open(&mut v, "local-tab", "review", "panel");
    v.update(|_, cx| cx.set_reduce_motion(false));
    let start = v.debug_bounds("panel-resize").unwrap().center();
    let end = point(start.x - px(280.), start.y);
    v.simulate_mouse_down(start, MouseButton::Left, Default::default());
    v.simulate_mouse_move(end, MouseButton::Left, Default::default());
    draw(&mut v);
    v.simulate_mouse_up(end, MouseButton::Left, Default::default());
    draw(&mut v);
    for ms in [0, 80, 170] {
        if ms > 0 {
            v.executor().advance_clock(Duration::from_millis(ms));
            draw(&mut v);
        }
        handle
            .read_with(&v, |view, _| {
                assert!(view.view == View::Command);
                assert_eq!(view.persistent_panel_owner(), Some("aux"));
                assert_eq!(
                    view.plugins.tabs(&view.view).active.as_deref(),
                    Some("local-tab")
                );
                let (snapshot, entry, mode) = view.presented_surface().unwrap();
                assert_eq!(snapshot.manifest.id, "local-tab");
                assert_eq!(entry, "review");
                assert_eq!(mode, tether_plugins::SurfaceMode::Tab);
                assert_eq!(view.surface_morph.active(), ms != 170);
            })
            .unwrap();
        assert_eq!(v.debug_bounds("plugin-right-panel").unwrap(), aux);
        // main-view-motion 的淡入首帧同时下移 6px，正文必须直接贴合标签栏。
        assert_eq!(
            v.debug_bounds("plugin-command-tab").unwrap().top(),
            v.debug_bounds("command-tabs").unwrap().bottom()
        );
    }
    open(&mut v, "local-tab", "review", "panel");
    handle
        .read_with(&v, |view, _| {
            assert!(view.view == View::Plugin("local-tab".into()));
            assert!(view.surface_morph.active());
        })
        .unwrap();
}

#[gpui_kit::test]
fn surface_preview_skips_all_hidden_subtrees_and_spacing(cx: &mut TestAppContext) {
    use gpui_kit::{base::v_flex, Context, IntoElement, ParentElement, Render, Window};
    struct Preview(tether_plugins::UiNode);
    impl Render for Preview {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            v_flex().child(super::surface_preview(&self.0, cx))
        }
    }
    cx.update(gpui_kit::init);
    let node = |children: Vec<Value>| {
        serde_json::from_value(json!({"kind":"column","children":children})).unwrap()
    };
    let shown = json!({"kind":"text","value":"保留"});
    let handle = cx.open_window(size(px(400.), px(400.)), |_, _| {
        Preview(node(vec![shown.clone()]))
    });
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut v);
    let before = v.debug_bounds("surface-preview").unwrap();
    assert!(before.size.height > px(0.));
    handle
        .update(&mut v, |view, _, cx| {
            let hidden = json!({"kind":"text","value":"不应展示"});
            view.0 = node(vec![
                shown,
                json!({"kind":"section","visible":false,"title":"隐藏标题","children":[hidden]}),
                json!({"kind":"alert","visible":false,"message":"隐藏提示"}),
                json!({"kind":"box","visible":false,"children":[hidden]}),
                json!({"kind":"card","visible":false,"children":[hidden]}),
            ]);
            cx.notify();
        })
        .unwrap();
    draw(&mut v);
    assert_eq!(v.debug_bounds("surface-preview").unwrap(), before);
}

#[gpui_kit::test]
fn usage_grip_drag_and_active_tab_return_through_header_footer_and_rpc(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("usage-panel");
    fs::create_dir(&path).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/usage-panel/plugin.toml"),
        path.join("plugin.toml"),
    )
    .unwrap();
    // 保留实际清单和自定义胶囊动作，通过真实插件进程回调旧 ui.set_popover。
    fs::write(path.join("main.py"), r#"
import json,sys
for line in sys.stdin:
    frame=json.loads(line)
    event=frame.get("event")
    p=frame.get("params",{})
    if event=="host.shutdown": break
    if event=="host.init":
        for slot in ["popover","command_tab"]:
            print(json.dumps(dict(event="ui.render",params=dict(slot=slot,root=dict(kind="box",height=310,children=[dict(kind="text",value="usage")])))),flush=True)
        print(json.dumps(dict(event="ui.set_status_items",params=dict(items=[
            dict(id="context",label="Context",action_id="open_panel",popover_trigger=True),
            dict(id="direct",label="Direct",action_id="usage_summary")
        ]))),flush=True)
    if event=="ui.action" and p["action_id"]=="open_panel":
        assert p["source"]=="status_item" and p["slot"] is None
        print(json.dumps(dict(event="ui.set_popover",params=dict(action_id="usage_summary",open=True))),flush=True)
"#).unwrap();
    let handle = start_panel_fixture(cx, root.path(), View::Command, px(820.));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    v.simulate_resize(size(px(820.), px(650.)));
    handle
        .update(&mut v, |view, _, cx| {
            view.state.runners = vec![RunnerInfo {
                available: true,
                ..SettingsRunner.detect()
            }];
            cx.set_reduce_motion(true);
            cx.notify();
        })
        .unwrap();
    let header = "plugin-header-action:usage-panel:usage_summary";
    let custom = "plugin-status-item:usage-panel:context";
    let direct = "plugin-status-item:usage-panel:direct";
    wait_for_plugin_element(&mut v, custom);
    click(&mut v, header);
    draw(&mut v);
    let set = |v: &mut VisualTestContext, mode: &str| {
        plugin_call(
            handle,
            v,
            "usage-panel",
            "ui.set_surface",
            json!({"mode":mode,"open":true}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(v);
    };
    // reset 模拟异常松手帧，正常松手应使用最终位置并支持回撤。
    for (dy, clicks, reset) in [
        (40., 1, false),
        (72., 1, false),
        (85., 1, false),
        (144., 1, false),
        (171., 1, false),
        (40., 2, false),
        (85., 1, true),
    ] {
        let start = v.debug_bounds("surface-grip").unwrap().center();
        let end = point(start.x + px(13.), start.y + px(dy));
        v.simulate_event(gpui_kit::MouseDownEvent {
            position: start,
            button: MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
        v.simulate_mouse_move(end, MouseButton::Left, Default::default());
        if dy != 72. {
            draw(&mut v);
            assert_eq!(v.debug_bounds("edge-hint").is_some(), dy >= 56.);
        }
        v.simulate_event(gpui_kit::MouseUpEvent {
            position: if reset { Default::default() } else { end },
            button: MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
        draw(&mut v);
        handle
            .read_with(&v, |view, _| {
                assert!(view.shell_drag.is_none());
                assert_eq!(
                    view.plugins.tabs(&view.view).active.as_deref(),
                    (dy >= 56.).then_some("usage-panel")
                );
            })
            .unwrap();
        if dy >= 56. {
            assert!(v.debug_bounds("surface-grip").is_none());
            set(&mut v, "card");
        }
    }
    for trigger in [header, direct, custom] {
        set(&mut v, "tab");
        assert!(v.debug_bounds("plugin-command-tab").is_some());
        assert!(v.debug_bounds("surface-grip").is_none());
        click(&mut v, trigger);
        wait_for_plugin_element(&mut v, "surface-grip");
        handle
            .read_with(&v, |view, _| {
                assert!(view.plugins.tabs(&view.view).active.is_none());
                assert_eq!(
                    view.plugins.right.popover.as_ref().unwrap().action_id,
                    "usage_summary"
                );
                assert!(!view
                    .plugins
                    .visible
                    .contains(&("usage-panel".into(), PluginSlot::CommandTab)));
            })
            .unwrap();
    }
}

#[gpui_kit::test]
fn group_and_diff_panel_drag_measure_signed_distance_after_leaving_edge(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime
        .add_workspace(root.path(), AccessMode::ReadOnly)
        .unwrap();
    review_fixture(root.path());
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"),
            root.path().to_path_buf(),
        ],
        PluginSettingsStore::new(
            root.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    let plugins = ["agent-group", "review-fixture"]
        .into_iter()
        .map(|id| {
            let mut snapshot = host.snapshot(id).unwrap();
            snapshot.enabled = true;
            snapshot.state = PluginState::Running;
            for &slot in &snapshot.manifest.slots {
                snapshot.views.insert(
                    slot,
                    serde_json::from_value(json!({"kind":"text","value":id})).unwrap(),
                );
            }
            (id.to_owned(), Arc::new(snapshot))
        })
        .collect();
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let handle = cx.open_window(size(px(1570.), px(950.)), |w, cx| {
        let mut view = TetherWindow::loading(w, cx, View::Command, false);
        view.state = ConsoleState::load(&runtime).unwrap();
        view.runtime = Some(runtime);
        view.begin_session(w, cx);
        view.sync_plugin_catalog(
            PluginCatalog {
                scan: 1,
                plugins,
                ..Default::default()
            },
            w,
            cx,
        );
        view
    });
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    for (id, initial, origin) in [
        ("agent-group", 400., View::Plugin("agent-group".into())),
        ("review-fixture", 480., View::Command),
    ] {
        handle
            .update(&mut v, |view, w, cx| view.set_view(origin.clone(), w, cx))
            .unwrap();
        plugin_call(
            handle,
            &mut v,
            id,
            "ui.set_surface",
            json!({"mode":"panel","open":true}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(&mut v);
        let width =
            |v: &mut VisualTestContext| v.debug_bounds("plugin-right-panel").unwrap().size.width;
        assert_eq!(width(&mut v), px(initial));
        assert_eq!(
            handle
                .update(&mut v, |view, w, _| view.panel_limit(w))
                .unwrap(),
            600.
        );
        for (dx, reset) in [
            (-30., false),
            (80., false),
            (-30., true),
            (80., true),
            (initial - 100. - 663., false),
            (-64., false),
        ] {
            let start = v.debug_bounds("panel-resize").unwrap().center();
            let end = point(start.x + px(dx), start.y + px(19.));
            let target = width(&mut v) - px(dx);
            let click_count = if dx == 80. { 2 } else { 1 };
            v.simulate_event(gpui_kit::MouseDownEvent {
                position: start,
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            v.simulate_mouse_move(end, MouseButton::Left, Default::default());
            if dx != 80. {
                draw(&mut v);
                assert_eq!(v.debug_bounds("edge-hint").is_some(), target >= px(664.));
            }
            v.simulate_event(gpui_kit::MouseUpEvent {
                position: if reset { Default::default() } else { end },
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            draw(&mut v);
            handle
                .read_with(&v, |view, _| {
                    assert!(view.shell_drag.is_none());
                    assert_eq!(
                        view.right_surface().unwrap().mode,
                        if target >= px(664.) {
                            tether_plugins::SurfaceMode::Tab
                        } else {
                            tether_plugins::SurfaceMode::Panel
                        }
                    );
                    assert!(view.promoted_modal.is_none());
                    assert_eq!(
                        view.plugins.tabs(&view.view).active.as_deref(),
                        (target >= px(664.)).then_some(id)
                    );
                })
                .unwrap();
            if target < px(664.) {
                assert_eq!(width(&mut v), target.min(px(600.)));
            }
        }
    }
}

#[gpui_kit::test]
fn chat_tints_follow_sender_and_theme_without_overriding_alerts(cx: &mut TestAppContext) {
    use gpui_kit::{
        component::{Theme, ThemeMode},
        hsla, rgb, Hsla,
    };
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("tints");
    fs::create_dir(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        r#"protocol_version = 3
id = "tints"
name = "聊天取色测试"
version = "1"
entry = "python3 main.py"
slots = ["main_view"]
[entries.rail]
target = "main_view"
label = "聊天"
icon = "file"
main_layout = "fixed"
hide_host_header = true
sidebar_mode = "none"
"#,
    )
    .unwrap();
    fs::write(plugin.join("red.svg"), r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#ff0000"/></svg>"##).unwrap();
    fs::write(plugin.join("main.py"), r#"
import json, sys, pathlib
sender = dict(name="成员", avatar_seed="member:lead")
base = dict(kind="chat_message", role="assistant", surface="elevated", card_tint="avatar", card_tone="info", sender=sender)
items = [
    dict(base,key="a",content="首条"),
    dict(base,key="b",content="跟进"),
    dict(base,key="c",content="失败",appearance="danger",card_tone="danger"),
    dict(base,key="d",content="图片",sender=dict(sender,name="图片成员",avatar_src=str(pathlib.Path(__file__).resolve().with_name("red.svg")))),
    dict(base,key="e",content="远程",sender=dict(name="Bot")),
    dict(base,key="f",content="主题",card_tint="accent"),
]
root = dict(kind="column",grow=True,gap="none",children=[
    dict(kind="chat_timeline",items=items),
    dict(kind="chat_composer",surface="tinted",input_key="draft",value="",action_id="send")])
for line in sys.stdin:
    if json.loads(line).get("event") == "host.init":
        print(json.dumps({"event":"ui.render","params":{"slot":"main_view","root":root}}),flush=True)
"#).unwrap();
    let handle = start_panel_fixture(cx, dir.path(), View::Plugin("tints".into()), px(1080.));
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(size(px(1080.), px(980.)));
    wait_for_plugin_text(&mut visual, "首条");
    visual.run_until_parked();
    for (mode, accent) in [(ThemeMode::Light, 0x4057ed), (ThemeMode::Dark, 0xd16129)] {
        visual.update(|window, cx| {
            Theme::change(mode, Some(window), cx);
            super::Palette::with_accent(mode == ThemeMode::Dark, accent).apply(cx);
        });
        draw(&mut visual);
        draw(&mut visual);
        let composer = visual.debug_bounds("composer").unwrap();
        visual.update(|window, cx| {
            let p = super::Palette::current(cx);
            let scale = window.scale_factor();
            let quads = window.painted_quads();
            let generated = Hsla::from(rgb(0xf771a3));
            for (label, color) in [
                ("首条", generated),
                ("跟进", generated),
                ("失败", p.status_error),
                ("图片", hsla(0., 0.8, 0.5, 1.)),
                ("远程", p.tool_verb),
                ("主题", p.accent),
            ] {
                let center = texts(window)
                    .into_iter()
                    .find(|t| t.visible() && t.text() == label)
                    .unwrap()
                    .bounds()
                    .scale(scale)
                    .center();
                let bg = p.surface_bg.blend(color.opacity(0.025));
                assert!(
                    quads
                        .iter()
                        .any(|q| q.bounds.contains(&center) && q.background == bg.into()),
                    "{label} 缺少 {bg:?} 背景"
                );
            }
            let bg = p
                .surface_bg
                .blend(p.accent.opacity(if p.is_dark { 0.03 } else { 0.028 }));
            assert!(quads
                .iter()
                .any(|q| q.bounds == composer.scale(scale) && q.background == bg.into()));
        });
    }
}

#[gpui_kit::test]
fn chat_timeline_retries_unloaded_targets_and_only_replays_new_revisions(cx: &mut TestAppContext) {
    let handle = surface_window(cx, View::Plugin("local-tab".into()));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    let render = |v: &mut VisualTestContext,
                  revision: u64,
                  rail: Option<bool>,
                  present: bool,
                  highlighted: bool| {
        let mut items = (0..16)
            .map(|i| json!({"kind":"box","key":format!("row-{i}"),"min_height":100,"children":[]}))
            .collect::<Vec<_>>();
        if present {
            items.insert(
                2,
                json!({
                    "kind":"chat_message","key":"target","role":"assistant",
                    "content":"目标","highlighted":highlighted
                }),
            );
        }
        let minimap = rail
            .map(|loaded| {
                vec![
                    json!({"id":"row-0","preview":"旧分页","loaded":!loaded,"on_jump_unloaded_action_id":"load"}),
                    json!({"id":"target","preview":"目标","loaded":loaded}),
                    json!({"id":"row-15","preview":"最新"}),
                ]
            })
            .unwrap_or_default();
        let tree = serde_json::from_value(json!({
            "kind":"chat_timeline","key":"feed","anchor_key":"topic","items":items,"minimap":minimap,
            "scroll_to_item":"target","scroll_to_revision":revision
        })).unwrap();
        handle
            .update(v, |view, _, cx| {
                let card = view.plugins.cards.get_mut("local-tab").unwrap();
                Arc::make_mut(&mut card.snapshot)
                    .views
                    .insert(PluginSlot::MainView, tree);
                cx.notify();
            })
            .unwrap();
        draw(v);
        draw(v);
    };
    render(&mut v, 1, None, true, true);
    let viewport = handle
        .update(&mut v, |view, _, _| {
            view.plugins
                .widgets_mut("local-tab", super::Surface::Slot(PluginSlot::MainView))
                .unwrap()
                .timeline_views
                .get_mut("key/feed")
                .unwrap()
                .get_mut("topic")
                .unwrap()
                .viewport
                .clone()
        })
        .unwrap();
    let scroll = &viewport.timeline_scroll;
    let aligned = scroll.offset().y;
    assert!(aligned < -px(180.) && aligned > -px(260.), "{aligned:?}");
    use gpui_kit::component::{Theme, ThemeMode};
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        v.update(|window, cx| Theme::change(mode, Some(window), cx));
        draw(&mut v);
        let bounds = v.debug_bounds("plugin-node:chat-message").unwrap();
        v.update(|window, cx| {
            let accent = super::Palette::current(cx).accent;
            let quads = window.painted_quads();
            let surface = quads
                .iter()
                .find(|q| {
                    q.bounds
                        .contains(&bounds.scale(window.scale_factor()).center())
                        && q.background == accent.opacity(0.08).into()
                })
                .expect("缺少高亮底色");
            assert!(quads.iter().any(|q| q.bounds == surface.bounds
                && q.border_color == accent.opacity(0.85)
                && q.border_widths.left.0 > 0.));
        });
    }
    viewport.scroll_to_latest();
    render(&mut v, 1, None, true, false);
    assert!(v.debug_bounds("chat-message-highlight").is_none());
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    render(&mut v, 2, None, true, false);
    assert_eq!(scroll.offset().y, aligned);
    assert!(v.debug_bounds("chat-message-highlight").is_none());
    viewport.scroll_to_latest();
    for (loaded, present) in [(false, true), (true, false)] {
        render(&mut v, 3, Some(loaded), present, false);
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    }
    render(&mut v, 3, Some(true), true, true);
    assert_eq!(scroll.offset().y, aligned);

    // 旧分页返回时，新定位目标尚未加载，不能先跳到旧页首。
    hover_minimap(&mut v);
    click(&mut v, "turn-minimap:0");
    render(&mut v, 4, Some(false), true, false);
    assert_eq!(scroll.offset().y, aligned);
}

#[gpui_kit::test]
fn own_command_tab_restores_main_slot_and_keeps_other_tabs(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let owner = root.path().join("owner");
    fs::create_dir(&owner).unwrap();
    fs::write(
        owner.join("plugin.toml"),
        r#"
protocol_version=3
id="owner"
name="主应用"
version="1"
entry="python3 main.py"
slots=["main_view","main_header","header_tools","popover","right_panel","command_tab"]
[entries.rail]
target="main_view"
icon="users"
label="主应用"
sidebar_mode="none"
context_actions=true
hide_host_header=true
[[entries.header_actions]]
id="view_options"
mode="popover"
icon="users"
label="默认入口"
scope="view_local"
auto_dock=false
surfaces=["card","panel","tab"]
"#,
    )
    .unwrap();
    fs::write(owner.join("main.py"), r#"
import json, sys
def send(**f):
    print(json.dumps(f), flush=True)
def render(slot, root):
    send(event="ui.render", params=dict(slot=slot,root=root))
def text(value):
    return dict(kind="text", value=value)
counts={"main_view":0,"command_tab":0}
for line in sys.stdin:
    f=json.loads(line)
    event,p=f.get("event"),f.get("params",{})
    if event=="host.init":
        render("main_header",dict(kind="tab_strip",items=[dict(id="topic",label="原话题")],active_id="topic",select_action_id="select"))
        render("header_tools",dict(kind="box",width=96,action_id="view_options",popover_trigger=True,right_panel_trigger=True,children=[text("自绘入口")]))
        render("popover",text("浮卡内容"))
        render("right_panel",text("右栏内容"))
    elif event=="ui.slot_state" and p["visible"] and p["slot"] in counts:
        slot=p["slot"]
        counts[slot]+=1
        render(slot,text(f"{slot}-{counts[slot]}"))
    elif event=="ui.action" and p["action_id"]=="view_options":
        assert p["slot"]=="header_tools"
        send(id="state",method="app.get_state",params={})
    elif f.get("id")=="state":
        current=f["result"]["right_surface"]
        mode=current["mode"] if current else "card"
        send(id=mode,method="ui.set_surface",params=dict(open=not current,mode=mode))
    elif f.get("id") in ("card","panel") and f["ok"]:
        render("main_view",text("切换"+f["id"]+str(bool(current))))
    elif event=="host.shutdown":
        break
"#).unwrap();
    let helper = root.path().join("helper");
    fs::create_dir(&helper).unwrap();
    fs::write(
        helper.join("plugin.toml"),
        r#"
protocol_version=3
id="helper"
name="工具"
version="1"
entry="python3 main.py"
slots=["command_tab"]
"#,
    )
    .unwrap();
    fs::write(
        helper.join("main.py"),
        "import sys\nfor line in sys.stdin: pass\n",
    )
    .unwrap();
    let handle = start_panel_fixture(cx, root.path(), View::Plugin("owner".into()), px(940.));
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    wait_for_plugin_text(&mut v, "main_view-1");
    wait_for_plugin_text(&mut v, "自绘入口");
    assert!(v
        .debug_bounds("plugin-header-action:owner:view_options")
        .is_none());
    let set = |v: &mut VisualTestContext, mode, open| {
        plugin_call(
            handle,
            v,
            "owner",
            "ui.set_surface",
            json!({"mode":mode,"open":open}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(v);
    };
    click(&mut v, "plugin-node:box");
    wait_for_plugin_text(&mut v, "浮卡内容");
    click(&mut v, "plugin-node:box");
    wait_for_plugin_text(&mut v, "切换cardTrue");
    assert!(v.debug_bounds("plugin-popover").is_none());
    plugin_call(
        handle,
        &mut v,
        "helper",
        "ui.set_command_tab",
        json!({"open":true,"focus":false,"target_view":"current"}),
    )
    .try_recv()
    .unwrap()
    .unwrap();
    click(&mut v, "plugin-node:box");
    wait_for_plugin_text(&mut v, "浮卡内容");
    set(&mut v, "panel", true);
    wait_for_plugin_text(&mut v, "右栏内容");
    set(&mut v, "tab", true);
    wait_for_plugin_text(&mut v, "command_tab-1");
    set(&mut v, "panel", true);
    wait_for_plugin_text(&mut v, "main_view-2");
    assert!(v.debug_bounds("plugin-tab:aux:owner").is_none());
    assert!(v.debug_bounds("plugin-right-panel").is_some());
    click(&mut v, "plugin-node:box");
    wait_for_plugin_text(&mut v, "切换panelTrue");
    assert!(v.debug_bounds("plugin-right-panel").is_none());
    set(&mut v, "tab", true);
    wait_for_plugin_text(&mut v, "command_tab-2");
    click(&mut v, "plugin-tab:topic");
    wait_for_plugin_text(&mut v, "main_view-3");
    click(&mut v, "plugin-tab:aux:owner");
    wait_for_plugin_text(&mut v, "command_tab-3");
    set(&mut v, "tab", false);
    wait_for_plugin_text(&mut v, "main_view-4");
    assert!(v.debug_bounds("plugin-tab:aux:owner").is_none());
    assert!(v.debug_bounds("plugin-tab:aux:helper").is_some());
}

#[gpui_kit::test]
fn streaming_timeline_keeps_fractional_scroll_across_patches_and_new_pages(
    cx: &mut TestAppContext,
) {
    let handle = surface_window(cx, View::Plugin("local-tab".into()));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    v.update(|_, cx| cx.set_reduce_motion(false));
    let page = |height: i32, first: i32| {
        let mut items=(0..18).map(|i|json!({"kind":"box","key":format!("item-{i}"),"min_height":if i==0{first}else{100},"children":[]})).collect::<Vec<_>>();
        items.push(json!({"kind":"box","key":"tail","min_height":height,"children":[{"kind":"chat_message","role":"assistant","blocks":[{"kind":"status","thinking":true,"detail":"生成中"}]}]}));
        serde_json::from_value::<tether_plugins::UiNode>(json!({"kind":"chat_timeline","key":"chat_scroll","anchor_key":"group:a:t","stick_to_bottom":true,"items":items})).unwrap()
    };
    let update = |v: &mut VisualTestContext, frame: i32, first: i32| {
        handle
            .update(v, |view, _, cx| {
                let snapshot =
                    Arc::make_mut(&mut view.plugins.cards.get_mut("local-tab").unwrap().snapshot);
                let mut tree = page(100 + frame * 9, first);
                if frame % 2 == 0 {
                    snapshot.views.insert(PluginSlot::MainView, tree);
                } else {
                    let tether_plugins::UiNode::ChatTimeline(ref mut timeline) = tree else {
                        unreachable!()
                    };
                    assert!(snapshot
                        .views
                        .get_mut(&PluginSlot::MainView)
                        .unwrap()
                        .patch_by_key("tail", timeline.items.pop().unwrap()));
                }
                cx.notify();
            })
            .unwrap();
        v.executor()
            .advance_clock(Duration::from_nanos(1_000_000_000 / 24 + 1));
        draw(v);
    };
    update(&mut v, 0, 100);
    draw(&mut v);
    let viewport = handle
        .update(&mut v, |view, _, _| {
            view.plugins
                .widgets_mut("local-tab", super::Surface::Slot(PluginSlot::MainView))
                .unwrap()
                .timeline_views
                .get_mut("key/chat_scroll")
                .unwrap()
                .get_mut("group:a:t")
                .unwrap()
                .viewport
                .clone()
        })
        .unwrap();
    let scroll = &viewport.timeline_scroll;
    let max = scroll.max_offset().y;
    assert!(max > px(500.));
    let position = v
        .debug_bounds("plugin-node:chat-timeline")
        .unwrap()
        .center();
    v.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(420.1875))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut v);
    let offset = scroll.offset().y;
    assert!(offset > -max + px(410.));
    for i in 1..=24 {
        update(&mut v, i, 100);
        assert_eq!(scroll.offset().y, offset, "frame {i}");
        assert_eq!(viewport.browsing_state(), (true, 0));
    }
    assert!(scroll.max_offset().y > max + px(200.));
    update(&mut v, 26, 139);
    assert_eq!(scroll.offset().y, offset - px(39.));
    assert_eq!(viewport.browsing_state(), (true, 1));
    draw(&mut v);
    assert_eq!(viewport.browsing_state(), (true, 1));
}

#[gpui_kit::test]
fn resizing_surfaces_follow_reverse_rebound_and_land_on_the_tab(cx: &mut TestAppContext) {
    let handle = surface_window(cx, View::Plugin("local-tab".into()));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    let switch = |v: &mut VisualTestContext, entry: &str, mode: &str| {
        plugin_call(
            handle,
            v,
            "local-tab",
            "ui.set_surface",
            json!({"open":true,"entry_id":entry,"mode":mode}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(v);
    };
    let tick = |v: &mut VisualTestContext, ms| {
        v.executor().advance_clock(Duration::from_millis(ms));
        draw(v);
    };
    v.update(|_, cx| cx.set_reduce_motion(false));
    for (entry, mode, selector, edge) in [
        ("jump", "card", "plugin-popover", "card-resize"),
        ("review", "panel", "plugin-right-panel", "panel-resize"),
    ] {
        switch(&mut v, entry, mode);
        tick(&mut v, 260);
        let bounds = |v: &mut VisualTestContext| v.debug_bounds(selector).unwrap();
        let original = bounds(&mut v);
        let start = v.debug_bounds(edge).unwrap().center();
        v.simulate_mouse_down(start, MouseButton::Left, Default::default());
        for delta in [5., 45., -20., 31.] {
            let pos = point(start.x - px(delta), start.y);
            v.simulate_mouse_move(pos, MouseButton::Left, Default::default());
            draw(&mut v);
            assert_eq!(bounds(&mut v).right(), original.right());
            assert_eq!(bounds(&mut v).size.width, original.size.width + px(delta));
        }
        let end = point(start.x + original.size.width - px(630.), start.y);
        v.simulate_mouse_move(end, MouseButton::Left, Default::default());
        draw(&mut v);
        let stretched = bounds(&mut v);
        assert!(stretched.size.width > px(600.) && stretched.size.width < px(630.));
        assert!(v.debug_bounds("edge-hint").is_none());
        v.simulate_mouse_up(end, MouseButton::Left, Default::default());
        draw(&mut v);
        assert_eq!(bounds(&mut v), stretched);
        tick(&mut v, 65);
        assert!(
            bounds(&mut v).size.width < stretched.size.width
                && bounds(&mut v).size.width > px(600.)
        );
        tick(&mut v, 180);
        assert_eq!(bounds(&mut v).size.width, px(600.));
        let start = v.debug_bounds(edge).unwrap().center();
        let end = point(start.x - px(74.), start.y);
        v.simulate_mouse_down(start, MouseButton::Left, Default::default());
        v.simulate_mouse_move(end, MouseButton::Left, Default::default());
        draw(&mut v);
        assert!(v.debug_bounds("edge-hint").is_some());
        let source = bounds(&mut v);
        v.simulate_mouse_up(end, MouseButton::Left, Default::default());
        draw(&mut v);
        let shell = |v: &mut VisualTestContext| v.debug_bounds("surface-tab-shell").unwrap();
        assert_eq!(shell(&mut v), source);
        tick(&mut v, 60);
        let mid = shell(&mut v);
        assert!(mid.left() < source.left() && mid.size.width > source.size.width);
        tick(&mut v, 169);
        let landing = shell(&mut v);
        tick(&mut v, 2);
        assert_eq!(landing, v.debug_bounds("main-body").unwrap());
        switch(&mut v, entry, mode);
        assert_eq!(bounds(&mut v), landing);
        tick(&mut v, 24);
        let returning = bounds(&mut v);
        assert!(returning.size.width > px(664.));
        let start = v.debug_bounds(edge).unwrap().center();
        v.simulate_mouse_down(start, MouseButton::Left, Default::default());
        draw(&mut v);
        assert_eq!(bounds(&mut v), returning);
        assert!(v.debug_bounds("edge-hint").is_none());
        v.simulate_mouse_up(start, MouseButton::Left, Default::default());
        draw(&mut v);
        tick(&mut v, 260);
        assert_eq!(bounds(&mut v).size.width, px(600.));
        v.update(|_, cx| cx.set_reduce_motion(true));
        switch(&mut v, entry, "tab");
        assert!(v.debug_bounds("surface-tab-shell").is_none());
        assert!(v.debug_bounds("plugin-command-tab").is_some());
        switch(&mut v, entry, mode);
        assert_eq!(bounds(&mut v).size.width, px(600.));
        v.update(|_, cx| cx.set_reduce_motion(false));
    }
}

#[gpui_kit::test]
fn promoted_modal_animates_from_and_back_to_the_card(cx: &mut TestAppContext) {
    let handle = surface_window(cx, View::Plugin("local-modal".into()));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    let switch = |v: &mut VisualTestContext, mode: &str| {
        plugin_call(
            handle,
            v,
            "local-modal",
            "ui.set_surface",
            json!({"open":true,"entry_id":"jump","mode":mode}),
        )
        .try_recv()
        .unwrap()
        .unwrap();
        draw(v);
    };
    switch(&mut v, "card");
    let card = v.debug_bounds("plugin-popover").unwrap();
    v.update(|_, cx| cx.set_reduce_motion(false));
    switch(&mut v, "tab");
    assert_eq!(card, v.debug_bounds("plugin-modal").unwrap());
    v.executor().advance_clock(Duration::from_millis(72));
    draw(&mut v);
    let mid = v.debug_bounds("plugin-modal").unwrap();
    assert!(mid.size.width > card.size.width);
    v.simulate_keystrokes("escape");
    draw(&mut v);
    assert_eq!(v.debug_bounds("plugin-popover").unwrap(), mid);
    v.executor().advance_clock(Duration::from_millis(260));
    draw(&mut v);
    assert_eq!(v.debug_bounds("plugin-popover").unwrap(), card);
}

fn assert_collapsed_timeline(cx: &mut TestAppContext, history: usize, browse: bool) {
    let handle = surface_window(cx, View::Plugin("local-tab".into()));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    let message = |collapsed| {
        json!({
            "kind":"chat_message","key":"answer","role":"assistant",
            "sender":{"name":"执行者"},"surface":"elevated",
            "content_format":"plain","content":"很长的执行进度。\n".repeat(180),
            "collapsed":collapsed,"collapsed_preview":"执行结果摘要"
        })
    };
    let mut items = (0..history)
        .map(|i| {
            json!({
                "kind":"chat_message","key":format!("history-{i}"),"role":"user",
                "content":format!("第 {i} 条历史消息")
            })
        })
        .collect::<Vec<_>>();
    items.push(message(false));
    handle
        .update(&mut v, |view, _, cx| {
            let card = view.plugins.cards.get_mut("local-tab").unwrap();
            Arc::make_mut(&mut card.snapshot).views.insert(
                PluginSlot::MainView,
                serde_json::from_value(json!({"kind":"chat_timeline","key":"feed",
                "anchor_key":"topic","stick_to_bottom":true,"items":items}))
                .unwrap(),
            );
            cx.notify();
        })
        .unwrap();
    draw(&mut v);
    draw(&mut v);
    let viewport = handle
        .update(&mut v, |view, _, _| {
            view.plugins
                .widgets_mut("local-tab", super::Surface::Slot(PluginSlot::MainView))
                .unwrap()
                .timeline_views
                .get_mut("key/feed")
                .unwrap()
                .get_mut("topic")
                .unwrap()
                .viewport
                .clone()
        })
        .unwrap();
    let scroll = &viewport.timeline_scroll;
    let bounds = scroll.bounds();
    let row = if history == 0 {
        "chat-row:0"
    } else {
        "chat-row:24"
    };
    assert!(v.debug_bounds(row).unwrap().size.height > bounds.size.height * 3.);
    let old_thumb = painted_thumb(&mut v).unwrap();
    if browse {
        v.simulate_event(ScrollEvent {
            position: bounds.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(184.1875))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: Default::default(),
        });
        draw(&mut v);
    }
    assert_eq!(viewport.browsing_state().0, browse);
    assert!(scroll.offset().y < -bounds.size.height);
    // 在同一次窗口更新内打补丁并立即绘制，避免自动重绘掩盖第一帧的白屏。
    v.update(|window, cx| {
        window
            .root::<TetherWindow>()
            .unwrap()
            .unwrap()
            .update(cx, |view, cx| {
                let card = view.plugins.cards.get_mut("local-tab").unwrap();
                assert!(Arc::make_mut(&mut card.snapshot)
                    .views
                    .get_mut(&PluginSlot::MainView)
                    .unwrap()
                    .patch_by_key("answer", serde_json::from_value(message(true)).unwrap()));
                cx.notify();
            });
        gpui_kit::base::test_support::begin_frame(window);
        window.draw(cx).clear(cx);
        assert!(
            texts(window)
                .iter()
                .any(|text| text.visible() && text.text() == "执行结果摘要"),
            "折叠首帧必须绘制摘要"
        );
    });
    for frame in 1..=2 {
        draw(&mut v);
        let card = v.debug_bounds(row).unwrap();
        assert!(
            card.top() >= bounds.top() && card.bottom() <= bounds.bottom(),
            "折叠后第 {frame} 帧卡片不可见 {card:?}, viewport={bounds:?}, offset={:?}",
            scroll.offset()
        );
        let bottom_gap = bounds.bottom() - card.bottom();
        if history == 0 {
            assert!(scroll.offset().y.abs() < px(1.));
            assert!(scroll.max_offset().y < px(1.));
            assert!(painted_thumb(&mut v).is_none());
        } else {
            assert!(bottom_gap < px(48.), "第 {frame} 帧底部留白 {bottom_gap:?}");
            assert!(scroll.max_offset().y > px(0.));
            assert!((scroll.max_offset().y + scroll.offset().y).abs() < px(1.));
            assert!(painted_thumb(&mut v).unwrap().size.height > old_thumb.size.height);
        }
        assert!(
            scroll.bounds_for_item(0).unwrap().bottom() + scroll.offset().y - card.bottom()
                < px(48.)
        );
    }
}

#[gpui_kit::test]
fn collapsed_timeline_browsing_short_history(cx: &mut TestAppContext) {
    assert_collapsed_timeline(cx, 0, true);
}

#[gpui_kit::test]
fn collapsed_timeline_browsing_long_history(cx: &mut TestAppContext) {
    assert_collapsed_timeline(cx, 24, true);
}

#[gpui_kit::test]
fn collapsed_timeline_following_latest(cx: &mut TestAppContext) {
    assert_collapsed_timeline(cx, 24, false);
}

#[gpui_kit::test]
fn hidden_catalog_changes_sync_without_redrawing_and_skipped_batches_keep_visible_updates(
    cx: &mut TestAppContext,
) {
    use tether_plugins::{PluginChange, PluginHostEvent};

    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(660.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Plugins, false);
        view.load_test_right_panel(window, cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    let renders = |visual: &VisualTestContext| {
        handle
            .read_with(visual, |view, _| view.render_count)
            .unwrap()
    };
    let snapshot = handle
        .read_with(&visual, |view, _| {
            view.plugins.cards["panel"].snapshot.clone()
        })
        .unwrap();
    let mut catalog = PluginCatalog {
        scan: 1,
        plugins: BTreeMap::from([("panel".into(), snapshot)]),
        ..Default::default()
    };
    let mut publish = |visual: &mut VisualTestContext, changes: &[PluginChange]| {
        for change in changes {
            let summary = Arc::make_mut(&mut catalog.changes);
            summary.revision += 1;
            summary.record(PluginHostEvent {
                plugin_id: "panel".into(),
                change: change.clone(),
            });
        }
        let mut snapshot = catalog.plugins["panel"].as_ref().clone();
        snapshot.logs.push_back(tether_plugins::PluginLog {
            level: "info".into(),
            message: catalog.changes.revision.to_string(),
        });
        catalog.plugins.insert("panel".into(), Arc::new(snapshot));
        handle
            .update(visual, |view, window, cx| {
                view.sync_plugin_catalog(catalog.clone(), window, cx)
            })
            .unwrap();
    };
    let before = renders(&visual);
    publish(
        &mut visual,
        &[
            PluginChange::Render(PluginSlot::RightPanel),
            PluginChange::Logs,
        ],
    );
    assert_eq!(renders(&visual), before);
    handle
        .update(&mut visual, |view, _, _| {
            assert_eq!(
                view.plugins.cards["panel"]
                    .snapshot
                    .logs
                    .back()
                    .unwrap()
                    .message,
                "2"
            );
            view.plugins
                .visible
                .insert(("panel".into(), PluginSlot::RightPanel));
        })
        .unwrap();
    publish(
        &mut visual,
        &[
            PluginChange::Render(PluginSlot::RightPanel),
            PluginChange::Logs,
        ],
    );
    assert!(renders(&visual) > before);
    let before = renders(&visual);
    publish(&mut visual, &[PluginChange::Logs]);
    assert_eq!(renders(&visual), before);
    publish(&mut visual, &[PluginChange::Badge, PluginChange::Logs]);
    assert!(renders(&visual) > before);
}

#[gpui_kit::test]
fn plugin_timeline_window_restores_target_and_pins_live_and_selected_rows(cx: &mut TestAppContext) {
    let handle = surface_window(cx, View::Plugin("local-tab".into()));
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    let items = (0..80).map(|i| {
        let mut message = json!({"kind":"chat_message","key":format!("row-{i}"),"role":"assistant",
            "blocks":[{"kind":"markdown","text":format!("第 {i} 项\n\n{}", "多行内容".repeat(42))}]});
        match i {
            5 => message["highlighted"] = json!(true),
            6 => message["blocks"] = json!([{"kind":"status","detail":"生成中","thinking":true}]),
            7 => message["blocks"] = json!([{"kind":"markdown","text":"```html\n<div>预览</div>\n```"}]),
            _ => {}
        }
        message
    }).collect::<Vec<_>>();
    let minimap = (0..80)
        .map(|i| json!({"id":format!("row-{i}"),"preview":format!("第 {i} 项")}))
        .collect::<Vec<_>>();
    let render = |v: &mut VisualTestContext, revision| {
        let tree = serde_json::from_value(json!({"kind":"chat_timeline","key":"feed","anchor_key":"long",
            "items":items,"minimap":minimap,"scroll_to_item":"row-20","scroll_to_revision":revision})).unwrap();
        handle
            .update(v, |view, _, cx| {
                let card = view.plugins.cards.get_mut("local-tab").unwrap();
                Arc::make_mut(&mut card.snapshot)
                    .views
                    .insert(PluginSlot::MainView, tree);
                cx.notify();
            })
            .unwrap();
        for _ in 0..3 {
            draw(v);
        }
    };
    render(&mut v, 0);
    let viewport = handle
        .update(&mut v, |view, _, _| {
            view.plugins
                .widgets_mut("local-tab", super::Surface::Slot(PluginSlot::MainView))
                .unwrap()
                .timeline_views
                .get_mut("key/feed")
                .unwrap()
                .get_mut("long")
                .unwrap()
                .viewport
                .clone()
        })
        .unwrap();
    let scroll = &viewport.timeline_scroll;
    let extent = scroll.max_offset().y;
    for key in [
        "chat-row:0",
        "chat-row:5",
        "chat-row:6",
        "chat-row:7",
        "chat-row:79",
    ] {
        assert!(v.debug_bounds(key).is_some(), "{key}");
    }
    let spacer = v.debug_bounds("chat-placeholder:20").unwrap();
    assert!(v.debug_bounds("chat-row:20").is_none());
    render(&mut v, 1);
    let target = v.debug_bounds("chat-row:20").unwrap();
    assert_eq!(spacer.size.height, target.size.height);
    assert!((target.top() - scroll.bounds().top()).abs() <= px(1.));
    assert!((extent - scroll.max_offset().y).abs() <= px(1.));
    assert_eq!(viewport.active_index(), Some(20));
    let previous_height = v.debug_bounds("chat-placeholder:55").unwrap().size.height;
    handle
        .update(&mut v, |view, _, cx| {
            let card = view.plugins.cards.get_mut("local-tab").unwrap();
            let timeline = Arc::make_mut(&mut card.snapshot)
                .views
                .get_mut(&PluginSlot::MainView)
                .unwrap();
            let collapsed = serde_json::from_value(json!({
                "kind":"chat_message","role":"assistant","key":"row-55","collapsed":true,
                "collapsed_preview":"已折叠","blocks":items[55]["blocks"]
            }))
            .unwrap();
            assert!(timeline.patch_by_key("row-55", collapsed));
            cx.notify();
        })
        .unwrap();
    for _ in 0..2 {
        draw(&mut v);
    }
    assert!(v.debug_bounds("chat-placeholder:55").unwrap().size.height < previous_height);
    v.simulate_event(ScrollEvent {
        position: scroll.bounds().center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-15.25))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut v);
    let top = v.debug_bounds("chat-row:20").unwrap().top() - scroll.bounds().top();
    v.simulate_resize(size(px(660.), px(600.)));
    for _ in 0..4 {
        draw(&mut v);
    }
    let resized = v.debug_bounds("chat-row:20").unwrap();
    assert!(resized.size.height > target.size.height);
    assert!((resized.top() - scroll.bounds().top() - top).abs() <= px(1.));
}

#[gpui_kit::test]
fn plugin_code_remeasures_overflow_after_content_update(cx: &mut TestAppContext) {
    let handle = surface_window(cx, View::Plugin("local-tab".into()));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for (count, overflow) in [(1, false), (200, true), (1, false)] {
        let code = serde_json::from_value(json!({
            "kind": "code", "key": "block", "content": "abcdefgh".repeat(count)
        }))
        .unwrap();
        handle
            .update(&mut visual, |view, _, cx| {
                let card = view.plugins.cards.get_mut("local-tab").unwrap();
                Arc::make_mut(&mut card.snapshot)
                    .views
                    .insert(PluginSlot::MainView, code);
                cx.notify();
            })
            .unwrap();
        // 首帧测量溢出，下一帧应按测量结果更新槽道，无需额外交互或强制刷新。
        for _ in 0..2 {
            visual.update(|window, cx| window.simulate_next_frame(cx));
            visual.run_until_parked();
            draw(&mut visual);
        }
        let body = visual.debug_bounds("code-text").unwrap();
        let gutter = visual.debug_bounds("code-hscroll-gutter");
        assert_eq!(gutter.is_some(), overflow, "代码长度为 {} 字节", count * 8);
        if let Some(gutter) = gutter {
            assert!(gutter.top() >= body.bottom());
        }
    }
}
