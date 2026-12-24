use super::webview::FRONTEND_MANIFEST;
use super::{discover, example_root, runtime, wait_change, HELLO};
use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::Path,
};
use tether_plugins::{PluginChange, PluginState};
use zip::{write::SimpleFileOptions, ZipWriter};

const MANIFEST: &str = include_str!("../../../../plugins/hello-status/plugin.toml");
const SCRIPT: &str = include_str!("../../../../plugins/hello-status/main.py");

fn package(path: &Path, files: &[(&str, &str)]) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for (name, content) in files {
        zip.start_file(*name, SimpleFileOptions::default().unix_permissions(0o755))
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[tokio::test]
async fn installs_flat_and_wrapped_packages_without_interrupting_a_running_plugin() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("安装目录");
    let roots = [root.clone(), example_root()];
    let archive = temp.path().join("下载.zip");
    let host = discover(runtime(), temp.path(), &roots);
    host.start_plugin(HELLO).await.unwrap();
    let original_pid = host.snapshot(HELLO).unwrap().pid.unwrap();
    for (id, prefix) in [("flat", ""), ("wrapped", "下载的插件/")] {
        let manifest = MANIFEST.replace(HELLO, id);
        package(
            &archive,
            &[
                (&format!("{prefix}plugin.toml"), &manifest),
                (&format!("{prefix}main.py"), SCRIPT),
                (&format!("{prefix}assets/label.txt"), "内容"),
                ("__MACOSX/._plugin.toml", "metadata"),
            ],
        );
        let mut changes = host.subscribe();
        assert_eq!(host.install_plugin(&archive).unwrap().id, id);
        assert_eq!(host.snapshot(HELLO).unwrap().pid, Some(original_pid));
        let snapshot = host.snapshot(id).unwrap();
        assert_eq!(snapshot.state, PluginState::Stopped);
        assert!(!snapshot.enabled);
        wait_change(&mut changes, id, |change| {
            matches!(change, PluginChange::State(PluginState::Stopped))
        })
        .await;
        let installed = root.join(id);
        assert_eq!(
            fs::read_to_string(installed.join("assets/label.txt")).unwrap(),
            "内容"
        );
        assert!(!installed.join("__MACOSX").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(
                installed
                    .join("main.py")
                    .metadata()
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o100,
                0
            );
        }
        fs::write(installed.join("assets/label.txt"), "已修改").unwrap();
        assert_eq!(
            host.install_plugin(&archive).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        assert_eq!(
            fs::read_to_string(installed.join("assets/label.txt")).unwrap(),
            "已修改"
        );
        assert!(
            !discover(runtime(), temp.path(), &roots)
                .snapshot(id)
                .unwrap()
                .enabled
        );
        host.set_plugin_enabled(id, true).unwrap();
        assert!(host.snapshot(id).unwrap().pid.is_none());
        let restarted = discover(runtime(), temp.path(), &roots);
        restarted.start_enabled_plugins().await;
        assert_eq!(restarted.snapshot(id).unwrap().state, PluginState::Running);
        assert!(restarted.stop_all().await.is_empty());
    }
    host.stop_plugin(HELLO).await.unwrap();
}

#[test]
fn rejects_conflicting_or_invalid_packages_without_publishing_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("plugins");
    let archive = temp.path().join("plugin.zip");
    let host = discover(runtime(), temp.path(), [root.clone(), example_root()]);
    for files in [
        vec![("plugin.toml", MANIFEST)], // 已在另一个发现目录。
        vec![(
            "plugin.toml",
            "protocol_version=2\nid='old'\nname='旧版'\nversion='1'\nentry='echo'",
        )],
        vec![("plugin.toml", "id = '../error'")],
        vec![("missing/main.py", SCRIPT)],
        vec![("a/plugin.toml", MANIFEST), ("b/plugin.toml", MANIFEST)],
        vec![("plugin.toml", MANIFEST), ("../../../escaped", "外部文件")],
    ] {
        package(&archive, &files);
        assert!(host.install_plugin(&archive).is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        assert!(!temp.path().join("escaped").exists());
    }
    let mut zip = ZipWriter::new(File::create(&archive).unwrap());
    zip.add_symlink(
        "plugin.toml",
        "/outside/plugin.toml",
        SimpleFileOptions::default(),
    )
    .unwrap();
    zip.finish().unwrap();
    assert!(host
        .install_plugin(&archive)
        .unwrap_err()
        .to_string()
        .contains("符号链接"));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
}

#[test]
fn installs_webview_assets_only_after_the_entry_is_validated() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("plugins");
    let archive = temp.path().join("frontend.zip");
    let host = discover(runtime(), temp.path(), [&root]);
    package(&archive, &[("frontend/plugin.toml", FRONTEND_MANIFEST)]);
    assert_eq!(
        host.install_plugin(&archive).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert!(!root.join("frontend").exists());

    package(
        &archive,
        &[
            ("frontend/plugin.toml", FRONTEND_MANIFEST),
            ("frontend/dist/index.HTmL", "<html></html>"),
            ("frontend/dist/style.css", "body { margin: 0; }"),
        ],
    );
    let manifest = host.install_plugin(&archive).unwrap();
    assert_eq!(manifest.webview.unwrap().entry, "dist/index.HTmL");
    assert!(!host.snapshot("frontend").unwrap().enabled);
    assert!(root.join("frontend/dist/style.css").is_file());
}

#[tokio::test]
async fn only_explicit_user_installations_are_removable_and_data_survives() {
    use std::sync::Arc;
    use tether_plugins::{
        settings::{MemorySecretStore, PluginSettingsStore},
        NoopHostBridge, PluginHost,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("user");
    let builtin = temp.path().join("Contents/Resources/plugins");
    fs::create_dir_all(&builtin).unwrap();
    super::write_plugin(&builtin, "builtin", "");
    let settings = temp.path().join("settings.json");
    let host = PluginHost::discover_with_trusted_root(
        runtime(),
        [root.clone(), builtin.clone(), example_root()],
        PluginSettingsStore::new(&settings, Arc::new(MemorySecretStore::default())),
        Arc::new(NoopHostBridge),
        Some(root.clone()),
    );
    for id in [HELLO, "builtin"] {
        assert!(!host.snapshot(id).unwrap().removable);
        assert!(host.uninstall_plugin(id).await.is_err());
    }
    let archive = temp.path().join("plugin.zip");
    package(
        &archive,
        &[
            ("plugin.toml", &MANIFEST.replace(HELLO, "user-plugin")),
            ("main.py", SCRIPT),
        ],
    );
    host.install_plugin(&archive).unwrap();
    let id = "user-plugin";
    assert!(host.snapshot(id).unwrap().removable);
    let custom = discover(runtime(), temp.path(), [&root]);
    assert!(!custom.snapshot(id).unwrap().removable);
    assert!(custom.uninstall_plugin(id).await.is_err());
    let path = root.join(id);
    let original = root.join("original");
    #[cfg(unix)]
    {
        fs::rename(&path, &original).unwrap();
        std::os::unix::fs::symlink(&original, &path).unwrap();
        assert!(host.uninstall_plugin(id).await.is_err());
        assert!(original.join("plugin.toml").exists());
        fs::remove_file(&path).unwrap();
        fs::rename(&original, &path).unwrap();
    }
    fs::write(path.join("plugin.toml"), MANIFEST).unwrap();
    assert!(host.uninstall_plugin(id).await.is_err());
    fs::write(path.join("plugin.toml"), MANIFEST.replace(HELLO, id)).unwrap();
    host.start_plugin(id).await.unwrap();
    let data = temp.path().join("plugin-data").join(id).join("saved");
    fs::write(&data, "saved").unwrap();
    let mut events = host.subscribe();
    host.uninstall_plugin(id).await.unwrap();
    wait_change(&mut events, id, |event| *event == PluginChange::Removed).await;
    assert!(host.snapshot(id).is_none());
    assert!(host.ensure_started(id).await.is_err());
    assert!(!path.exists());
    assert!(data.exists());
    assert!(!fs::read_to_string(&settings).unwrap().contains(id));
}

#[tokio::test]
async fn settings_cleanup_errors_cannot_resurrect_deleted_plugin() {
    use std::sync::Arc;
    use tether_plugins::{
        settings::{MemorySecretStore, PluginSettingsStore},
        NoopHostBridge, PluginHost,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("plugins");
    fs::create_dir(&root).unwrap();
    super::write_plugin(&root, "test", "");
    let settings = temp.path().join("settings.json");
    let host = PluginHost::discover_with_trusted_root(
        runtime(),
        [&root],
        PluginSettingsStore::new(&settings, Arc::new(MemorySecretStore::default())),
        Arc::new(NoopHostBridge),
        Some(root.clone()),
    );
    host.stop_plugin("test").await.unwrap();
    fs::write(&settings, "invalid").unwrap();
    assert!(host.uninstall_plugin("test").await.is_err());
    assert!(host.snapshot("test").is_none());
    assert!(!root.join("test").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn linked_install_ancestor_never_authorizes_removing_a_repository_plugin() {
    use std::{os::unix::fs::symlink, sync::Arc};
    use tether_plugins::{
        settings::{MemorySecretStore, PluginSettingsStore},
        NoopHostBridge, PluginHost,
    };
    // 在临时 HOME 下显式指定默认安装路径，不改并行测试共享的 HOME。
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let tether = home.join(".config/tether");
    let root = tether.join("plugins");
    let repo = temp.path().join("repository");
    fs::create_dir_all(repo.join("plugins")).unwrap();
    let external = super::write_plugin(&repo.join("plugins"), "sample", "");
    fs::create_dir_all(home.join(".config")).unwrap();
    let scan = || {
        PluginHost::discover_with_trusted_root(
            runtime(),
            [&root],
            PluginSettingsStore::new(
                home.join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
            Arc::new(NoopHostBridge),
            Some(root.clone()),
        )
    };

    symlink(&repo, &tether).unwrap();
    let linked = scan();
    assert!(!linked.snapshot("sample").unwrap().removable);
    assert!(linked.uninstall_plugin("sample").await.is_err());
    assert!(external.is_file());

    // 正常发现后再替换祖先，已显示的卸载入口也不能沿链接删除。
    fs::remove_file(&tether).unwrap();
    fs::create_dir_all(&root).unwrap();
    super::write_plugin(&root, "sample", "");
    let host = scan();
    assert!(host.snapshot("sample").unwrap().removable);
    fs::rename(&tether, home.join("original")).unwrap();
    symlink(&repo, &tether).unwrap();
    assert!(host.uninstall_plugin("sample").await.is_err());
    assert!(external.is_file());
    assert!(home.join("original/plugins/sample/plugin.toml").is_file());
}
