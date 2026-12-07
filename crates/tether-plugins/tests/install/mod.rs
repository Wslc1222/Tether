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
