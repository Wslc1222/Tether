use std::{path::Path, sync::Arc};

use serde_json::{json, Value};
use tether_core::{SqliteStore, TetherRuntime};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSettingsStore},
    ActivationMode, HeaderActionMode, HeaderActionPlacement, PluginHost, PluginSlot, PopoverSize,
    SettingKind,
};

#[test]
fn bundled_manifest_is_valid_and_discoverable() {
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let path = plugins.join("mobile-bridge/plugin.toml");
    let source = std::fs::read_to_string(&path).unwrap();
    let manifest: Value = toml::from_str(&source).unwrap();
    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    validator.validate(&manifest).unwrap();
    assert_eq!(manifest["settings_section_position"], "top");
    assert_eq!(manifest["popover_header"], false);

    let directory = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime,
        [&plugins],
        PluginSettingsStore::new(
            directory.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    assert!(
        host.discovery_issues().is_empty(),
        "{:?}",
        host.discovery_issues()
    );
    let plugin = host
        .snapshot("mobile-bridge")
        .expect("宿主未发现手机远控插件");
    assert_eq!(
        plugin.manifest_path.canonicalize().unwrap(),
        path.canonicalize().unwrap()
    );
    let manifest = plugin.manifest;
    assert_eq!(manifest.name, "手机远控");
    assert_eq!(manifest.version, "0.1.0");
    assert_eq!(manifest.protocol_version, 3);
    assert_eq!(manifest.entry.as_deref(), Some("./tether-mobile-bridge"));
    assert_eq!(manifest.activation, ActivationMode::Startup);
    assert!(manifest.remote_surface);
    assert_eq!(manifest.subscribe, ["*", "plugins"]);
    assert_eq!(
        manifest.slots,
        [PluginSlot::Popover, PluginSlot::SettingsSection]
    );
    assert_eq!(manifest.popover_size, PopoverSize::Lg);
    assert!(manifest.entries.rail.is_none());
    let [action] = manifest.entries.header_actions.as_slice() else {
        panic!("应只声明一个手机远控浮卡入口");
    };
    assert_eq!(
        (
            action.id.as_str(),
            action.icon.as_str(),
            action.label.as_str(),
            action.mode
        ),
        (
            "mobile_status",
            "smartphone",
            "手机远控",
            HeaderActionMode::Popover
        )
    );
    assert_eq!(action.placement, HeaderActionPlacement::System);
    assert!(action.requires.is_empty());
    let [bot] = manifest.bots.as_slice() else {
        panic!("应只声明手机来源");
    };
    assert_eq!(
        (bot.id.as_str(), bot.display_name.as_str(), bot.managed),
        ("mobile", "手机", false)
    );
    assert_eq!(
        manifest
            .settings
            .iter()
            .map(|field| (field.key.as_str(), field.kind, field.secret))
            .collect::<Vec<_>>(),
        [
            ("relay_url", SettingKind::Text, false),
            ("relay_access_token", SettingKind::Text, true),
            ("host_name", SettingKind::Text, false),
            ("auto_connect", SettingKind::Boolean, false),
            ("lan_enabled", SettingKind::Boolean, false),
        ]
    );
    assert_eq!(
        plugin.settings_values.get("lan_enabled"),
        Some(&json!(true))
    );
    assert_eq!(
        plugin.settings_values.get("auto_connect"),
        Some(&json!(true))
    );
    assert_eq!(
        plugin.settings_values.get("relay_access_token"),
        Some(&json!(false))
    );
}
