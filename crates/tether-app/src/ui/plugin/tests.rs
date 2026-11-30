use serde_json::json;
use tether_plugins::{SelectOption, TabItem};

use super::{
    active_tab_index, initial_panel_open, selected_option, selection_payload, SelectChoice,
};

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
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::test_support::{snapshots, texts},
    point, px, size, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext,
};
use tether_core::{
    AccessMode, AgentRunner, CancellationToken, RunnerError, RunnerEvent, RunnerInfo,
    RunnerOutcome, RunnerRequest, SqliteStore, TetherRuntime,
};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSecretStore, PluginSettingsStore},
    PluginHost, PluginSlot, PluginState,
};

use super::{settings::SettingsInput, PluginCatalog, PluginWorker, TetherWindow};
use crate::{state::ConsoleState, ui::View};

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
    wait_for_label(&mut visual, "重启生效");
    wait_for_label(&mut visual, "已更新启用状态，重启 Tether 后生效");
    handle
        .update(&mut visual, |view, _, _| {
            let snapshot = &view.plugins.cards["hello-status"].snapshot;
            assert!(snapshot.enabled);
            assert_eq!(snapshot.state, PluginState::Stopped);
        })
        .unwrap();
    assert!(directory
        .path()
        .join("plugins/hello-status/main.py")
        .is_file());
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
        view.sync_plugin_catalog(catalog(snapshot), cx);
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    let footer = visual.debug_bounds("composer-footer").unwrap();
    let composer = visual.debug_bounds("composer").unwrap();
    assert!(footer.top() >= composer.bottom());
    assert_eq!(footer.size.height, px(22.));
    assert!(visual.debug_bounds("plugin-panel-header").is_some());

    click(&mut visual, "plugin-status-item:sample:context");
    draw(&mut visual);
    let popover = visual.debug_bounds("plugin-popover").unwrap();
    assert_eq!(popover.size.width, px(360.));
    assert!(popover.bottom() < visual.debug_bounds("composer-footer").unwrap().top());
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
                    view.plugins.popover.is_some(),
                    view.open_overlays.contains("plugin-popover")
                );
                view.open_overlays.contains("plugin-popover")
            })
            .unwrap()
    };
    assert!(overlay(&mut visual));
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
    visual.simulate_click(point(px(400.), px(100.)), Default::default());
    assert!(!overlay(&mut visual));

    click(&mut visual, "plugin-header-action:sample:open");
    handle
        .update(&mut visual, |view, _, cx| {
            view.set_plugin_panel_open(true, cx)
        })
        .unwrap();
    assert!(!overlay(&mut visual));
    draw(&mut visual);
    assert!(visual.debug_bounds("plugin-panel-header").is_some());

    click(&mut visual, "plugin-header-action:sample:open");
    handle
        .update(&mut visual, |view, window, cx| {
            view.set_view(View::BrainWeb, window, cx)
        })
        .unwrap();
    assert!(!overlay(&mut visual));
    handle
        .update(&mut visual, |view, window, cx| {
            assert!(!view.plugin_panel_open);
            view.set_view(View::Command, window, cx);
        })
        .unwrap();
    click(&mut visual, "plugin-header-action:sample:open");
    handle
        .update(&mut visual, |view, _, cx| {
            view.sync_plugin_catalog(catalog(stopped), cx)
        })
        .unwrap();
    assert!(!overlay(&mut visual));
    draw(&mut visual);
    assert!(visual.debug_bounds("composer-footer").is_none());
    assert!(visual
        .debug_bounds("plugin-header-action:sample:open")
        .is_none());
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
    click(&mut visual, "settings-nav-plugins");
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
        view.sync_plugin_catalog(
            PluginCatalog {
                scan: 1,
                plugins,
                ..Default::default()
            },
            cx,
        );
        view
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for (selector, sidebar, main_left) in [
        ("plugin-rail:plugin-test", true, 288.),
        ("plugin-rail:sessions-test", false, 288.),
        ("plugin-rail:none-test", false, 52.),
    ] {
        click(&mut visual, selector);
        draw(&mut visual);
        assert_eq!(
            visual.debug_bounds("plugin-main-view").unwrap().left(),
            px(main_left)
        );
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
                px(236.)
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
fn plugin_dialog_returns_typed_form_values_and_clears_overlay(cx: &mut TestAppContext) {
    use crate::plugin_worker::AppCall;
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Command, false)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let request = |visual: &mut VisualTestContext, method: &str, params| {
        let (reply, receive) = tokio::sync::oneshot::channel();
        handle
            .update(visual, |view, window, cx| {
                view.handle_plugin_call(
                    AppCall {
                        plugin: "sample".into(),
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
}
