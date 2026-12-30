use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tether_core::{SqliteStore, TetherRuntime};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSettingsStore},
    PluginHost, PluginState,
};

fn builtin_plugins_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

fn copy_plugin_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == "__pycache__"
            || name_str == ".DS_Store"
            || name_str == "tests"
            || name_str.starts_with("tmp")
        {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if from.is_dir() {
            copy_plugin_dir(&from, &to);
        } else {
            fs::copy(&from, &to).unwrap();
        }
    }
}

fn rewrite_top_level_python_entry(manifest_path: &Path, interpreter: &str) -> Option<String> {
    let raw = fs::read_to_string(manifest_path).unwrap();
    let mut in_table = false;
    let mut replaced = None;
    let mut lines = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_table = true;
        }
        if !in_table && replaced.is_none() && trimmed.starts_with("entry") {
            if let Some((_, rest)) = trimmed.split_once('=') {
                let value = rest.trim().trim_matches('"').trim_matches('\'');
                if let Some(args) = shlex::split(value) {
                    if let Some((cmd, tail)) = args.split_first() {
                        if matches!(cmd.as_str(), "python3" | "python") {
                            let new_entry = std::iter::once(interpreter.to_string())
                                .chain(tail.iter().cloned())
                                .map(|part| shlex::try_quote(&part).unwrap().into_owned())
                                .collect::<Vec<_>>()
                                .join(" ");
                            replaced = Some(new_entry.clone());
                            lines.push(format!("entry = {new_entry:?}"));
                            continue;
                        }
                    }
                }
            }
        }
        lines.push(line.to_string());
    }
    if replaced.is_some() {
        let mut out = lines.join("\n");
        if raw.ends_with('\n') {
            out.push('\n');
        }
        fs::write(manifest_path, out).unwrap();
    }
    replaced
}

fn python_interpreters() -> Vec<&'static str> {
    let mut list = vec!["python3"];
    if Path::new("/usr/bin/python3").is_file() {
        list.push("/usr/bin/python3");
    }
    list
}

#[tokio::test]
async fn builtin_python_plugins_boot_and_shutdown_cleanly() {
    let source_root = builtin_plugins_root();
    let mut discovered_ids = Vec::new();
    for entry in fs::read_dir(&source_root).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if !path.is_dir() || !path.join("plugin.toml").is_file() {
            continue;
        }
        discovered_ids.push(path);
    }
    discovered_ids.sort();

    for interpreter in python_interpreters() {
        let sandbox = tempfile::tempdir().unwrap();
        let plugins_dir = sandbox.path().join("plugins");
        let data_dir = sandbox.path().join("data");
        fs::create_dir_all(&plugins_dir).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let mut python_plugin_ids = Vec::new();
        for plugin_dir in &discovered_ids {
            let id = plugin_dir.file_name().unwrap().to_string_lossy().to_string();
            let dst = plugins_dir.join(&id);
            copy_plugin_dir(plugin_dir, &dst);
            if rewrite_top_level_python_entry(&dst.join("plugin.toml"), interpreter).is_some() {
                python_plugin_ids.push(id);
            } else {
                fs::remove_dir_all(&dst).unwrap();
            }
        }

        assert!(
            python_plugin_ids.iter().any(|id| id == "file-preview"),
            "未发现内置 file-preview 插件"
        );

        let runtime =
            Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let settings = PluginSettingsStore::new(
            data_dir.join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        );
        let host = PluginHost::discover_in_with_settings(runtime, [&plugins_dir], settings);

        for id in &python_plugin_ids {
            let start_result = host.start_plugin(id).await;
            assert!(
                start_result.is_ok(),
                "插件 {id} 使用 {interpreter} 启动失败：{start_result:?}"
            );
            tokio::time::sleep(Duration::from_millis(300)).await;
            let snapshot = host.snapshot(id).unwrap();
            assert_eq!(
                snapshot.state,
                PluginState::Running,
                "插件 {id} 使用 {interpreter} 启动后未保持运行：{:?}",
                snapshot.state
            );
            let stop_result = host.stop_plugin(id).await;
            assert!(
                stop_result.is_ok(),
                "插件 {id} 使用 {interpreter} 响应 host.shutdown 失败：{stop_result:?}"
            );
            let after = host.snapshot(id).unwrap();
            assert_eq!(
                after.state,
                PluginState::Stopped,
                "插件 {id} 使用 {interpreter} 停止后状态异常：{:?}",
                after.state
            );
        }
    }
}
