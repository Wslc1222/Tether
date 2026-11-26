use crate::{PluginSlot, SelectOption, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};
use thiserror::Error;

/// 插件根目录 `plugin.toml` 清单定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub protocol_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub entry: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    #[serde(default)]
    pub popover_size: PopoverSize,
    pub slots: Vec<PluginSlot>,
    #[serde(default)]
    pub entries: PluginEntries,
    #[serde(default)]
    pub permissions: Vec<PluginPermission>,
    #[serde(default)]
    pub settings: Vec<SettingFieldSpec>,
}

impl PluginManifest {
    pub(crate) fn permits(&self, permission: PluginPermission) -> bool {
        self.permissions.contains(&permission)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PopoverSize {
    Sm,
    #[default]
    Md,
    Lg,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginEntries {
    #[serde(default)]
    pub composer_footer: bool,
    #[serde(default)]
    pub header_actions: Vec<HeaderActionSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderActionSpec {
    pub id: String,
    pub icon: String,
    pub label: String,
    pub mode: HeaderActionMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderActionMode {
    Action,
    Popover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginPermission {
    ReadSessions,
    ReadSessionContent,
    ReadRunners,
    ReadAccounts,
    ReadWorkspaces,
    DriveSessions,
    UiEffects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingKind {
    Text,
    Textarea,
    Number,
    Boolean,
    Select,
    Runner,
    Workspace,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingFieldSpec {
    pub key: String,
    pub label: String,
    pub kind: SettingKind,
    pub description: Option<String>,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub required: bool,
    pub default: Option<Value>,
    pub options: Option<Vec<SelectOption>>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub placeholder: Option<String>,
}

impl SettingFieldSpec {
    pub(crate) fn accepts(&self, value: &Value) -> bool {
        match self.kind {
            SettingKind::Boolean => value.is_boolean(),
            SettingKind::Number => value.as_f64().is_some_and(|number| {
                number.is_finite()
                    && self.min.is_none_or(|min| number >= min)
                    && self.max.is_none_or(|max| number <= max)
                    && self.step.is_none_or(|step| {
                        let steps = (number - self.min.unwrap_or(0.0)) / step;
                        (steps - steps.round()).abs() <= 1e-8
                    })
            }),
            SettingKind::Select => value.as_str().is_some_and(|value| {
                self.options
                    .iter()
                    .flatten()
                    .any(|option| option.value == value)
            }),
            SettingKind::Runner | SettingKind::Workspace => {
                value.as_str().is_some_and(|value| !value.trim().is_empty())
            }
            SettingKind::Text | SettingKind::Textarea => value
                .as_str()
                .is_some_and(|value| !self.required || !value.trim().is_empty()),
        }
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
    Toml(String),
    #[error("{0}")]
    Invalid(&'static str),
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub(crate) fn read_manifest(path: &Path) -> Result<(PluginManifest, Vec<String>), ManifestError> {
    let manifest: PluginManifest = toml::from_str(&fs::read_to_string(path)?).map_err(|error| {
        let message = error.message();
        if message.contains("`left_rail`") || message.contains("`status_bar`") {
            ManifestError::Invalid(
                "旧槽位 left_rail 和 status_bar 已移除，请迁移到 v1 槽位或 entries.composer_footer",
            )
        } else {
            ManifestError::Toml(message.into())
        }
    })?;
    if manifest.protocol_version != PROTOCOL_VERSION {
        return Err(ManifestError::Invalid("protocol_version 必须为 1"));
    }
    if !valid_id(&manifest.id) {
        return Err(ManifestError::Invalid(
            "id 需要由字母、数字、连字符或下划线组成",
        ));
    }
    if manifest.name.trim().is_empty() || manifest.version.trim().is_empty() {
        return Err(ManifestError::Invalid("name 和 version 不能为空"));
    }
    let slots: BTreeSet<_> = manifest.slots.iter().collect();
    if slots.len() != manifest.slots.len() {
        return Err(ManifestError::Invalid("slots 不能重复"));
    }
    let actions = &manifest.entries.header_actions;
    let mut action_ids = BTreeSet::new();
    if actions.len() > 2
        || actions.iter().any(|action| {
            !valid_id(&action.id)
                || !action_ids.insert(&action.id)
                || action.icon.trim().is_empty()
                || action.label.trim().is_empty()
        })
    {
        return Err(ManifestError::Invalid(
            "header_actions 最多 2 项，id 必须合法且唯一，icon 和 label 不能为空",
        ));
    }
    if actions
        .iter()
        .any(|action| action.mode == HeaderActionMode::Popover)
        != manifest.slots.contains(&PluginSlot::Popover)
    {
        return Err(ManifestError::Invalid(
            r#"popover 槽位和 mode = "popover" 的 header_actions 必须同时声明"#,
        ));
    }
    if manifest.permissions.iter().collect::<BTreeSet<_>>().len() != manifest.permissions.len() {
        return Err(ManifestError::Invalid("permissions 不能重复"));
    }
    if manifest.permits(PluginPermission::ReadSessionContent)
        && !manifest.permits(PluginPermission::ReadSessions)
    {
        return Err(ManifestError::Invalid(
            "read_session_content 需要同时声明 read_sessions",
        ));
    }
    let mut keys = BTreeSet::new();
    if manifest.settings.len() > 32
        || manifest.settings.iter().any(|field| {
            !valid_id(&field.key) || !keys.insert(&field.key) || field.label.trim().is_empty()
        })
    {
        return Err(ManifestError::Invalid(
            "settings 最多 32 项，key 必须合法且唯一，label 不能为空",
        ));
    }
    for field in &manifest.settings {
        if field.secret && field.kind != SettingKind::Text {
            return Err(ManifestError::Invalid("secret 仅可用于 text 设置"));
        }
        if let Some(value) = &field.default {
            if field.secret
                || matches!(field.kind, SettingKind::Runner | SettingKind::Workspace)
                || !field.accepts(value)
            {
                return Err(ManifestError::Invalid(
                    "设置的 default 与字段类型、范围或密钥要求不符",
                ));
            }
        }
        let numbers = [field.min, field.max, field.step];
        if numbers
            .iter()
            .flatten()
            .any(|number| !number.is_finite() || field.kind != SettingKind::Number)
            || field.min.zip(field.max).is_some_and(|(min, max)| min > max)
            || field.step.is_some_and(|step| step <= 0.0)
        {
            return Err(ManifestError::Invalid(
                "min、max、step 仅可用于 number 设置，且要求 min ≤ max、step > 0",
            ));
        }
        let mut values = BTreeSet::new();
        match &field.options {
            Some(options)
                if field.kind == SettingKind::Select
                    && !options.is_empty()
                    && options.len() <= 64
                    && options.iter().all(|option| {
                        !option.value.trim().is_empty()
                            && !option.label.trim().is_empty()
                            && values.insert(&option.value)
                    }) => {}
            None if field.kind != SettingKind::Select => {}
            _ => {
                return Err(ManifestError::Invalid(
                    "options 仅用于 select 设置，需要 1 至 64 个有效且唯一的选项",
                ))
            }
        }
        if field.kind == SettingKind::Boolean && field.placeholder.is_some() {
            return Err(ManifestError::Invalid("boolean 设置不支持 placeholder"));
        }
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
protocol_version = 1
id = "demo"
name = "示例插件"
version = "0.1.0"
entry = 'python3 "main script.py"'
slots = ["settings_section", "right_panel"]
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
            [PluginSlot::SettingsSection, PluginSlot::RightPanel]
        );
        assert!(manifest.permissions.is_empty());
        assert_eq!(argv, ["python3", "main script.py"]);

        for (old, new) in [
            ("protocol_version = 1", ""),
            ("protocol_version = 1", "protocol_version = 2"),
            ("protocol_version = 1", "protocol_version = 1\nrunners = []"),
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
            ("[\"settings_section\", \"right_panel\"]", "['popover']"),
            (
                "[\"settings_section\", \"right_panel\"]",
                "['settings_section', 'settings_section']",
            ),
            ("[\"settings_section\", \"right_panel\"]", "['unknown']"),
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
