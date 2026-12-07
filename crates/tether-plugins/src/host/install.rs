use super::PluginHost;
use crate::{manifest::read_manifest, PluginManifest};
use std::{
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
};
use zip::{read::root_dir_common_filter, ZipArchive};

impl PluginHost {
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
