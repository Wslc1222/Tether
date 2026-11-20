use crate::PluginSlot;
use serde::{Deserialize, Serialize};
use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};
use thiserror::Error;

/// 插件根目录 `plugin.toml` 清单定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub entry: String,
    pub slots: Vec<PluginSlot>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

impl PluginManifest {
    pub(crate) fn permits(&self, permission: &str) -> bool {
        self.permissions.iter().any(|value| value == permission)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginDiscoveryIssue {
    Unavailable {
        path: PathBuf,
        message: String,
    },
    Duplicate {
        id: String,
        kept: PathBuf,
        ignored: PathBuf,
    },
}

#[derive(Debug, Error)]
pub(crate) enum ManifestError {
    #[error("无法读取清单（{0}）")]
    Io(#[from] io::Error),
    #[error("清单 TOML 无效（{0}）")]
    Toml(#[from] toml::de::Error),
    #[error("{0}")]
    Invalid(&'static str),
}

pub(crate) fn read_manifest(path: &Path) -> Result<(PluginManifest, Vec<String>), ManifestError> {
    let manifest: PluginManifest = toml::from_str(&fs::read_to_string(path)?)?;
    if manifest.id.is_empty()
        || !manifest
            .id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(ManifestError::Invalid(
            "id 需要由字母、数字、连字符或下划线组成",
        ));
    }
    if manifest.name.trim().is_empty() || manifest.version.trim().is_empty() {
        return Err(ManifestError::Invalid("name 和 version 不能为空"));
    }
    let slots: BTreeSet<_> = manifest.slots.iter().collect();
    if slots.is_empty() || slots.len() != manifest.slots.len() {
        return Err(ManifestError::Invalid("slots 至少需要一个槽位且不能重复"));
    }
    let args = shlex::split(&manifest.entry)
        .filter(|args| {
            args.first()
                .is_some_and(|program| !program.trim().is_empty())
        })
        .filter(|args| args.iter().all(|arg| !arg.contains('\0')))
        .ok_or(ManifestError::Invalid("entry 需要有效的启动命令及参数"))?;
    Ok((manifest, args))
}

pub(crate) fn default_roots(home: Option<&Path>, cwd: &Path, exe: Option<&Path>) -> Vec<PathBuf> {
    let bundle_plugins = exe
        .and_then(Path::parent)
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(Path::parent)
        .map(|contents| contents.join("Resources/plugins"))
        .filter(|root| root.is_dir());
    home.into_iter()
        .map(|home| home.join(".config/tether/plugins"))
        .chain([cwd.join("plugins")])
        .chain(bundle_plugins)
        .collect()
}

pub(crate) fn scan(
    roots: impl IntoIterator<Item = impl AsRef<Path>>,
) -> (
    BTreeMap<String, (PathBuf, PluginManifest)>,
    Vec<PluginDiscoveryIssue>,
) {
    let mut plugins = BTreeMap::<String, (PathBuf, PluginManifest)>::new();
    let mut issues = Vec::new();
    for root in roots {
        let root = root.as_ref();
        let entries = match std::path::absolute(root).and_then(fs::read_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                issues.push(PluginDiscoveryIssue::Unavailable {
                    path: root.into(),
                    message: error.to_string(),
                });
                continue;
            }
        };
        let mut paths = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) if entry.path().is_dir() => paths.push(entry.path().join("plugin.toml")),
                Ok(_) => {}
                Err(error) => issues.push(PluginDiscoveryIssue::Unavailable {
                    path: root.into(),
                    message: error.to_string(),
                }),
            }
        }
        paths.sort_unstable();
        for path in paths {
            match read_manifest(&path) {
                Ok((manifest, _)) => match plugins.entry(manifest.id.clone()) {
                    Entry::Vacant(entry) => {
                        entry.insert((path, manifest));
                    }
                    Entry::Occupied(entry) => issues.push(PluginDiscoveryIssue::Duplicate {
                        id: manifest.id,
                        kept: entry.get().0.clone(),
                        ignored: path,
                    }),
                },
                Err(ManifestError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => issues.push(PluginDiscoveryIssue::Unavailable {
                    path,
                    message: error.to_string(),
                }),
            }
        }
    }
    (plugins, issues)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"
id = "demo"
name = "示例插件"
version = "0.1.0"
entry = 'python3 "main script.py"'
slots = ["status_bar", "right_panel"]
"#;

    #[test]
    fn validates_required_fields_command_and_slots() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugin.toml");
        fs::write(&path, MANIFEST).unwrap();
        let (manifest, argv) = read_manifest(&path).unwrap();
        assert_eq!(manifest.id, "demo");
        assert_eq!(
            manifest.slots,
            [PluginSlot::StatusBar, PluginSlot::RightPanel]
        );
        assert!(manifest.permissions.is_empty());
        assert_eq!(argv, ["python3", "main script.py"]);

        for (old, new) in [
            ("id = \"demo\"", ""),
            ("id = \"demo\"", "id = \"\""),
            ("id = \"demo\"", "id = '../demo'"),
            ("id = \"demo\"", r"id = '..\demo'"),
            ("name = \"示例插件\"", "name = '  '"),
            ("version = \"0.1.0\"", ""),
            ("entry = 'python3 \"main script.py\"'", ""),
            ("entry = 'python3 \"main script.py\"'", "entry = ' '"),
            (
                "entry = 'python3 \"main script.py\"'",
                "entry = 'python3 \"main.py'",
            ),
            ("[\"status_bar\", \"right_panel\"]", "[]"),
            (
                "[\"status_bar\", \"right_panel\"]",
                "['status_bar', 'status_bar']",
            ),
            ("[\"status_bar\", \"right_panel\"]", "['unknown']"),
        ] {
            fs::write(&path, MANIFEST.replace(old, new)).unwrap();
            assert!(read_manifest(&path).is_err(), "应拦截 {new:?}");
        }
    }

    #[test]
    fn scans_bundle_plugins_after_user_and_working_directories() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let cwd = dir.path().join("work");
        let exe = dir.path().join("Tether.app/Contents/MacOS/tether-app");
        let bundled = dir.path().join("Tether.app/Contents/Resources/plugins");
        let user_plugins = home.join(".config/tether/plugins");
        let work_plugins = cwd.join("plugins");

        assert_eq!(
            default_roots(Some(&home), &cwd, Some(&exe)),
            [user_plugins.as_path(), work_plugins.as_path()]
        );

        let bundled_manifest = bundled.join("demo/plugin.toml");
        fs::create_dir_all(bundled_manifest.parent().unwrap()).unwrap();
        fs::write(&bundled_manifest, MANIFEST).unwrap();
        let roots = default_roots(Some(&home), &cwd, Some(&exe));
        assert_eq!(
            roots,
            [
                user_plugins.as_path(),
                work_plugins.as_path(),
                bundled.as_path()
            ]
        );
        assert_eq!(scan(&roots).0["demo"].0, bundled_manifest);

        let user_manifest = user_plugins.join("demo/plugin.toml");
        fs::create_dir_all(user_manifest.parent().unwrap()).unwrap();
        fs::write(&user_manifest, MANIFEST).unwrap();
        assert_eq!(scan(&roots).0["demo"].0, user_manifest);
    }

    #[test]
    fn returns_duplicates_and_skips_invalid_manifests_across_scan_roots() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("config");
        let work = dir.path().join("work");
        let kept = user.join("a/plugin.toml");
        let same_root = user.join("b/plugin.toml");
        let other_root = work.join("b/plugin.toml");
        let invalid = work.join("c/plugin.toml");
        for (path, manifest) in [
            (&other_root, MANIFEST),
            (&same_root, MANIFEST),
            (&kept, MANIFEST),
            (&invalid, "id = 'invalid'"),
        ] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, manifest).unwrap();
        }

        let (found, issues) = scan([&user, &work]);
        assert_eq!(found.len(), 1);
        assert_eq!(found["demo"].0, kept);
        for (issue, ignored) in issues.iter().zip([same_root, other_root]) {
            assert_eq!(
                issue,
                &PluginDiscoveryIssue::Duplicate {
                    id: "demo".into(),
                    kept: kept.clone(),
                    ignored,
                }
            );
        }
        assert!(
            matches!(&issues[2], PluginDiscoveryIssue::Unavailable { path, .. } if path == &invalid)
        );
    }
}
