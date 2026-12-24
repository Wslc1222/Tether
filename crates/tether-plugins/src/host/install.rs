use super::PluginHost;
use crate::{manifest::read_manifest, PluginManifest};
use std::{
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
};
use zip::{read::root_dir_common_filter, ZipArchive};

// 保留发现时的原始路径，不能先解析链接再判断来源。
pub(super) fn verified_root(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("插件路径无效"))?;
    if dir.parent() != Some(root) {
        return Err(io::Error::other("插件不在可信安装目录"));
    }
    // symlink_metadata 只检查末级目录项，必须逐级检查原始路径。
    let mut current = PathBuf::new();
    for component in root.components() {
        current.push(component);
        // macOS 的系统临时目录可能以 /tmp 或 /var/folders 开头。
        #[cfg(target_os = "macos")]
        if current != root && (current == Path::new("/tmp") || current == Path::new("/var")) {
            continue;
        }
        if component == Component::ParentDir || !fs::symlink_metadata(&current)?.is_dir() {
            return Err(io::Error::other("可信安装路径含符号链接或无效目录"));
        }
    }
    if !dir.symlink_metadata()?.is_dir() || !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("插件不在可信安装目录或使用了符号链接"));
    }
    let canonical = root.canonicalize()?;
    if dir.canonicalize()?.parent() != Some(canonical.as_path()) {
        return Err(io::Error::other("插件目录越界"));
    }
    Ok(canonical)
}

impl PluginHost {
    pub async fn uninstall_plugin(&self, plugin_id: &str) -> Result<(), super::PluginHostError> {
        let plugin = self.plugin(plugin_id)?;
        let mut process = plugin.process.lock().await;
        let snapshot = plugin.view.snapshot();
        let path = &snapshot.manifest_path;
        let Some((root, expected)) = self
            .trusted_root
            .as_deref()
            .zip(plugin.removable_root.as_ref())
        else {
            return Err(io::Error::other("该插件不允许卸载").into());
        };
        let verify = || -> io::Result<()> {
            if verified_root(root, path)? != *expected
                || read_manifest(path).map_err(io::Error::other)?.0.id != plugin_id
            {
                return Err(io::Error::other("插件来源或清单 ID 已改变"));
            }
            Ok(())
        };
        verify()?;

        let saved = plugin.set_enabled(self, false, true);
        self.refresh_focus();
        let removal = async {
            plugin.stop(plugin_id, &mut process).await?;
            saved?;
            // 等待子进程退出期间，安装路径可能已改变。
            verify()?;
            fs::remove_dir_all(path.parent().unwrap())?;
            Ok::<_, super::PluginHostError>(())
        }
        .await;
        if let Err(error) = removal {
            plugin.view.data.lock().unwrap().uninstalling = false;
            return Err(error);
        }

        let cleanup = self.settings.remove(&snapshot.manifest);
        self.plugins.write().unwrap().remove(plugin_id);
        {
            let mut app = self.app.lock().unwrap();
            if app
                .active_view
                .as_deref()
                .and_then(|v| v.strip_prefix("plugin:"))
                == Some(plugin_id)
            {
                app.active_view = Some("command".into());
            }
        }
        self.refresh_focus();
        self.webviews.changed(&plugin.view.snapshot(), "removed");
        let _ = self.events.send(super::PluginHostEvent {
            plugin_id: plugin_id.into(),
            change: super::PluginChange::Removed,
        });
        cleanup?;
        Ok(())
    }

    /// 将 ZIP 插件包安装到第一个发现目录，发布前校验清单和 WebView 入口。
    /// 新插件由用户手动启用。
    pub fn install_plugin(&self, archive: &Path) -> io::Result<PluginManifest> {
        let root = self
            .install_root
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "未配置插件安装目录"))?;
        let root = std::path::absolute(root)?;
        fs::create_dir_all(&root)?;
        let staging = tempfile::tempdir_in(&root)?;
        // 临时目录本身不放清单。重新发现时只能看到已经完整发布的插件。
        let package = unpack(archive, &staging.path().join("contents"))?;
        let (manifest, _) = read_manifest(&package.join("plugin.toml"))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let destination = root.join(&manifest.id);
        if self.plugin(&manifest.id).is_ok() || destination.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("插件 {} 已存在", manifest.id),
            ));
        }

        let (_, effective) = self.settings.load(&manifest).map_err(io::Error::other)?;
        self.settings
            .set_enabled(&manifest.id, false)
            .map_err(io::Error::other)?;
        fs::rename(package, &destination)?;
        self.register_installed_plugin(
            destination.join("plugin.toml"),
            manifest.clone(),
            &effective,
        );
        Ok(manifest)
    }
}

fn unpack(archive: &Path, contents: &Path) -> io::Result<PathBuf> {
    let mut zip = ZipArchive::new(File::open(archive)?).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("无法读取 ZIP 插件包（{error}）"),
        )
    })?;
    fs::create_dir(contents)?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let path = entry
            .enclosed_name()
            .filter(|path| {
                !path
                    .components()
                    .any(|component| component == Component::ParentDir)
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "插件包包含无效路径"))?;
        if !root_dir_common_filter(&path) {
            continue;
        }
        if entry.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "插件包包含符号链接",
            ));
        }
        let target = contents.join(path);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            fs::create_dir_all(target.parent().unwrap())?;
            let mut file = File::create_new(&target)?;
            io::copy(&mut entry, &mut file)?;
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode().filter(|mode| mode & 0o111 != 0) {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = file.metadata()?.permissions();
                permissions.set_mode(permissions.mode() | (mode & 0o111));
                file.set_permissions(permissions)?;
            }
        }
    }
    if contents.join("plugin.toml").is_file() {
        return Ok(contents.into());
    }
    let mut package = None;
    for entry in fs::read_dir(contents)? {
        let path = entry?.path();
        if path.join("plugin.toml").is_file() && package.replace(path).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "插件包中有多个插件目录",
            ));
        }
    }
    package.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "插件包根目录或一级目录中缺少 plugin.toml",
        )
    })
}
