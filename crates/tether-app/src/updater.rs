//! 更新源、清单和下载文件的生命周期均由主窗口持有。
#[cfg(target_os = "macos")]
mod install;
mod package;
mod transfer;
#[cfg(target_os = "macos")]
pub(crate) use install::run_helper;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{env, fs, io, path::PathBuf, sync::Arc};
use tokio::sync::oneshot;
use url::Url;

pub(crate) const DEFAULT_SOURCE: Option<&str> = {
    let url = env!("TETHER_COMPILED_DEFAULT_UPDATE_URL");
    if url.is_empty() {
        None
    } else {
        Some(url)
    }
};
const APP_ID: &str = "dev.tether.app";
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Version {
    pub name: String,
    pub code: u64,
    bundle: Option<PathBuf>,
}

fn positive(value: &str) -> Option<u64> {
    value.parse().ok().filter(|n| *n > 0)
}

impl Version {
    fn current() -> Self {
        let mut version = Self {
            name: env!("CARGO_PKG_VERSION").into(),
            code: env!("TETHER_COMPILED_VERSION_CODE").parse().unwrap(),
            bundle: None,
        };
        #[cfg(target_os = "macos")]
        {
            use objc2_foundation::{NSBundle, NSString};
            let bundle = NSBundle::mainBundle();
            let path = PathBuf::from(bundle.bundlePath().to_string());
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
            {
                let info = |key| {
                    bundle
                        .objectForInfoDictionaryKey(&NSString::from_str(key))
                        .and_then(|obj| obj.downcast::<NSString>().ok())
                        .map(|s| s.to_string())
                };
                if let Some(name) = info("CFBundleShortVersionString").filter(|s| !s.is_empty()) {
                    version.name = name;
                }
                if let Some(code) = info("CFBundleVersion").as_deref().and_then(positive) {
                    version.code = code;
                    version.bundle = Some(path);
                }
                return version;
            }
        }
        if let Some(code) = env::var("TETHER_VERSION_CODE")
            .ok()
            .as_deref()
            .and_then(positive)
        {
            version.code = code;
        }
        version
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
struct Config {
    auto_check: bool,
    custom_url: Option<String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            auto_check: true,
            custom_url: None,
        }
    }
}

fn update_path(key: &str, location: &str) -> PathBuf {
    env::var_os(key)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::home_dir()
                .expect("无法获取用户目录")
                .join("Library")
                .join(location)
        })
}

fn cache() -> PathBuf {
    update_path("TETHER_UPDATE_CACHE_DIR", "Caches/dev.tether.app/updates")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Error {
    Source,
    Network,
    Manifest,
    Storage,
    Size,
    Digest,
    Archive,
    Bundle,
    System,
    Architecture,
    Signature,
    Install,
    Draft,
}
impl Error {
    fn code(self) -> &'static str {
        match self {
            Self::Source => "invalid_source",
            Self::Network => "network",
            Self::Manifest => "invalid_manifest",
            Self::Storage => "storage",
            Self::Size => "size",
            Self::Digest => "sha256",
            Self::Archive => "archive",
            Self::Bundle => "bundle",
            Self::System => "system",
            Self::Architecture => "architecture",
            Self::Signature => "signature",
            Self::Install => "install",
            Self::Draft => "draft",
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Source => "请输入 HTTPS 清单地址，HTTP 仅支持本机回环地址",
            Self::Network => "更新服务暂时不可用，请检查网络后重试",
            Self::Manifest => "清单过大、格式有误或不适用于此应用",
            Self::Storage => "无法保存更新数据，请检查磁盘空间与写入权限",
            Self::Size => "安装包大小超限或与清单不符",
            Self::Digest => "安装包 SHA-256 校验失败",
            Self::Archive => "安装包格式或解压安全检查未通过",
            Self::Bundle => "应用标识或构建号不匹配",
            Self::System => "无法确认系统兼容性，请检查 macOS 版本",
            Self::Architecture => "应用或移动桥接程序不支持当前架构",
            Self::Signature => "应用签名未通过当前开发团队验证",
            Self::Install => "无法准备替换，请检查应用位置与写入权限或手动安装",
            Self::Draft => "草稿同步未确认，已取消安装",
        }
    }
}
impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::Storage
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manifest {
    schema_version: u64,
    application_id: String,
    platform: String,
    pub version_name: String,
    pub version_code: u64,
    pub file_size: u64,
    sha256: String,
    #[serde(deserialize_with = "transfer::download_url")]
    download_url: Url,
    #[serde(default)]
    pub notes: String,
    pub published_at: Option<String>,
}

pub(crate) struct Package {
    dir: tempfile::TempDir,
    team: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Idle,
    Checking,
    Current,
    Available,
    Downloading,
    Ready,
    Installing,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct JobId {
    generation: u64,
    task_id: u64,
    source_url: Url,
}

pub(crate) struct Job {
    pub id: JobId,
    local: Version,
    download: Option<Arc<Manifest>>,
    cancel: oneshot::Receiver<()>,
}

pub(crate) enum Outcome {
    Checked(Option<Arc<Manifest>>),
    Downloaded(Package),
}

pub(crate) struct Updater {
    config_path: PathBuf,
    config: Config,
    pub local: Version,
    pub phase: Phase,
    pub available: Option<Arc<Manifest>>,
    package: Option<Package>,
    error: Option<Error>,
    generation: u64,
    task_id: u64,
    cancel: Option<oneshot::Sender<()>>,
    pub received: u64,
}

impl Updater {
    pub fn new() -> Self {
        Self::load(update_path(
            "TETHER_UPDATE_CONFIG_PATH",
            "Application Support/dev.tether.app/updater.json",
        ))
    }

    pub fn load(config_path: PathBuf) -> Self {
        let config = fs::read(&config_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Config>(&b).ok())
            .filter(|c| {
                c.custom_url
                    .as_deref()
                    .is_none_or(|u| transfer::url(u).is_ok())
            })
            .unwrap_or_default();
        Self {
            config_path,
            config,
            local: Version::current(),
            phase: Phase::Idle,
            available: None,
            package: None,
            error: None,
            generation: 0,
            task_id: 0,
            cancel: None,
            received: 0,
        }
    }

    #[cfg(target_os = "macos")]
    pub fn cleanup_backup(&self) {
        if let Some(bundle) = &self.local.bundle {
            install::cleanup_backup(bundle);
        }
    }

    pub fn auto_check(&self) -> bool {
        self.config.auto_check
    }
    pub fn custom_url(&self) -> Option<&str> {
        self.config.custom_url.as_deref()
    }
    pub fn source(&self) -> Option<&str> {
        self.custom_url().or(DEFAULT_SOURCE)
    }

    pub fn configure(&mut self, auto_check: bool, source: Option<&str>) -> Result<(), Error> {
        let custom_url = source
            .map(|u| transfer::url(u.trim()).map(String::from))
            .transpose()?;
        let changed = custom_url != self.config.custom_url;
        let config = Config {
            auto_check,
            custom_url,
        };
        let parent = self.config_path.parent().ok_or(Error::Storage)?;
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut tmp, &config).map_err(|_| Error::Storage)?;
        tmp.persist(&self.config_path).map_err(|_| Error::Storage)?;
        self.config = config;
        if changed {
            self.generation += 1;
            self.cancel();
            self.available = None;
            self.package = None;
            self.phase = Phase::Idle;
        }
        Ok(())
    }

    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking | Phase::Downloading | Phase::Installing
        )
    }

    pub fn begin(&mut self, download: bool) -> Option<Job> {
        if self.busy() {
            return None;
        }
        let Some(source_url) = self.source().and_then(|source| Url::parse(source).ok()) else {
            self.error = Some(Error::Source);
            return None;
        };
        let download = if download {
            Some(self.available.clone()?)
        } else {
            None
        };
        self.package = None;
        self.received = 0;
        self.error = None;
        if download.is_none() {
            self.available = None;
        }
        self.phase = if download.is_some() {
            Phase::Downloading
        } else {
            Phase::Checking
        };
        self.task_id += 1;
        let (tx, cancel) = oneshot::channel();
        self.cancel = Some(tx);
        Some(Job {
            id: JobId {
                generation: self.generation,
                task_id: self.task_id,
                source_url,
            },
            local: self.local.clone(),
            download,
            cancel,
        })
    }

    pub fn cancel(&mut self) {
        self.cancel.take();
        self.task_id += 1;
        self.error = None;
        self.received = 0;
        self.phase = if self.available.is_some() {
            Phase::Available
        } else {
            Phase::Idle
        };
    }

    pub fn active(&self, id: &JobId) -> bool {
        self.generation == id.generation && self.task_id == id.task_id && self.cancel.is_some()
    }

    pub fn finish(&mut self, id: &JobId, result: Result<Outcome, Error>) {
        if !self.active(id) {
            return;
        }
        self.cancel.take();
        match result {
            Ok(Outcome::Checked(manifest)) => {
                self.available = manifest;
                self.phase = if self.available.is_some() {
                    Phase::Available
                } else {
                    Phase::Current
                };
            }
            Ok(Outcome::Downloaded(package)) => {
                self.received = self.available.as_ref().unwrap().file_size;
                self.package = Some(package);
                self.phase = Phase::Ready;
            }
            Err(e) => {
                self.cancel();
                self.error = Some(e);
            }
        }
    }

    pub fn can_install(&self) -> bool {
        self.package.as_ref().is_some_and(|p| p.team.is_some())
    }
    pub fn archive(&self) -> Option<PathBuf> {
        self.package
            .as_ref()
            .map(|p| p.dir.path().join("Tether.zip"))
    }
    #[cfg(target_os = "macos")]
    pub fn install(&self) -> Result<(), Error> {
        let pkg = self.package.as_ref().ok_or(Error::Install)?;
        install::stage_and_launch(
            self.local.bundle.as_deref().ok_or(Error::Install)?,
            pkg.dir.path(),
            pkg.team.as_deref().ok_or(Error::Signature)?,
            self.available.as_ref().ok_or(Error::Install)?.version_code,
        )
    }
    pub fn install_failed(&mut self, error: Error) {
        self.phase = Phase::Ready;
        self.error = Some(error);
    }
    pub fn summary(&self) -> &'static str {
        if self.source().is_none() && self.phase == Phase::Idle {
            return if self.error == Some(Error::Source) {
                "未配置更新源，请先在设置中填写自定义更新源"
            } else {
                "未配置更新源"
            };
        }
        if let Some(e) = self.error {
            return e.message();
        }
        match self.phase {
            Phase::Idle => "尚未检查更新",
            Phase::Checking => "正在检查更新…",
            Phase::Current => "已是最新版本",
            Phase::Available => "有新版本可用",
            Phase::Downloading
                if self
                    .available
                    .as_ref()
                    .is_some_and(|m| self.received == m.file_size) =>
            {
                "正在验证安装包…"
            }
            Phase::Downloading => "正在下载…",
            Phase::Ready if !self.can_install() => "当前应用缺少可信签名基准，请手动核实并安装",
            Phase::Ready => "已验证，可重启安装",
            Phase::Installing => "正在准备重启安装…",
        }
    }
    pub fn snapshot(&self) -> Value {
        // 只列出允许出站的字段。清单文本、URL、文件位置及底层错误均留在宿主。
        json!({
            "source_kind":if self.custom_url().is_some() {"custom"} else {"default"},
            "auto_check":self.auto_check(), "phase":self.phase,
            "version_name":self.local.name,"version_code":self.local.code,
            "available_version_code":self.available.as_ref().map(|m| m.version_code),
            "file_size":self.available.as_ref().map(|m|m.file_size),
            "received":self.received,"can_install":self.can_install(),
            "error_code":self.error.map(Error::code),"summary":self.summary()
        })
    }
}
