//! 托管路径只由宿主生成。事件和执行器只拿到图片描述，不能据此声明文件所有权。
use crate::{ImageAttachment, SessionEventKind, SqliteStore, StoreError};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};
use uuid::Uuid;

pub enum PromptImageSource {
    Borrowed(ImageAttachment),
    Draft(Arc<ManagedDraftFile>),
    Inline {
        bytes: Vec<u8>,
        mime_type: String,
        name: Option<String>,
    },
}

#[derive(Debug)]
pub struct ManagedDraftFile {
    image: ImageAttachment,
    store: Arc<AttachmentStore>,
}

impl std::ops::Deref for ManagedDraftFile {
    type Target = ImageAttachment;
    fn deref(&self) -> &ImageAttachment {
        &self.image
    }
}

impl Drop for ManagedDraftFile {
    fn drop(&mut self) {
        if self.path.parent() == Some(&self.store.run) && self.store.regular(&self.path) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn extension(mime: &str) -> io::Result<&'static str> {
    match mime {
        "image/png" => Ok("png"),
        "image/jpeg" => Ok("jpg"),
        "image/webp" => Ok("webp"),
        "image/gif" => Ok("gif"),
        _ => Err(io::Error::other("不支持的图片类型")),
    }
}

fn uuid(s: &str) -> bool {
    Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s)
}

fn image_name(name: &str) -> bool {
    name.split_once('.').is_some_and(|(stem, ext)| {
        uuid(stem) && matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif")
    })
}

fn directory(path: &Path, create: bool) -> io::Result<()> {
    if create {
        match fs::create_dir(path) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
    }
    if !path.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("附件目录无效或为符号链接"));
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) struct AttachmentStore {
    root: PathBuf,
    home: PathBuf,
    run: PathBuf,
    _lock: File,
    _temporary: Option<tempfile::TempDir>,
    db_path: Option<PathBuf>,
    // 只阻止清理与准备图片并发，流式事件不需要这把锁。
    pub gate: RwLock<()>,
    scan: Mutex<Option<(String, Candidates)>>,
}

impl AttachmentStore {
    pub fn open(store: &SqliteStore) -> io::Result<Arc<Self>> {
        let temporary = store
            .attachment_root
            .is_none()
            .then(tempfile::tempdir)
            .transpose()?;
        let root = store
            .attachment_root
            .clone()
            .unwrap_or_else(|| temporary.as_ref().unwrap().path().join("attachments"));
        fs::create_dir_all(
            root.parent()
                .ok_or_else(|| io::Error::other("无效的附件根目录"))?,
        )?;
        directory(&root, true)?;
        let stores = root.join("stores");
        let home = stores.join(store.attachment_id.to_string());
        let drafts = home.join("drafts");
        let run = drafts.join(Uuid::new_v4().to_string());
        for path in [&stores, &home, &drafts] {
            directory(path, true)?;
        }
        let maintenance = File::open(&stores)?;
        maintenance.lock()?;
        let db_path = store
            .db
            .path()
            .filter(|p| !p.is_empty())
            .map(fs::canonicalize)
            .transpose()?;
        // 同一 ID 的数据库副本共享目录时，不据单个副本推断孤儿。
        if let Some(db) = &db_path {
            let marker = home.join(".database");
            if !marker.try_exists()? {
                File::create_new(marker)?.write_all(db.as_os_str().as_encoded_bytes())?;
            } else if !marker.symlink_metadata()?.is_file()
                || fs::read(&marker)? != db.as_os_str().as_encoded_bytes()
            {
                // 即便副本退出，原库也无法核对副本独有的附件引用。
                let shared = home.join(".shared");
                if !shared.try_exists()? {
                    File::create_new(shared)?;
                }
            }
        }
        for entry in fs::read_dir(&drafts)?.flatten() {
            if !uuid(&entry.file_name().to_string_lossy())
                || !entry.file_type().is_ok_and(|t| t.is_dir())
            {
                continue;
            }
            let dir = entry.path();
            let path = dir.join(".lock");
            if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                continue;
            }
            let Ok(lock) = File::open(&path) else {
                continue;
            };
            if lock.try_lock().is_err() {
                continue;
            }
            for file in fs::read_dir(&dir)?.flatten() {
                if image_name(&file.file_name().to_string_lossy())
                    && file.file_type().is_ok_and(|t| t.is_file())
                {
                    let _ = fs::remove_file(file.path());
                }
            }
            let _ = fs::remove_file(path);
            let _ = fs::remove_dir(dir);
        }
        fs::create_dir(&run)?;
        let lock = File::create_new(run.join(".lock"))?;
        lock.lock()?;
        Ok(Arc::new(Self {
            root,
            home,
            run,
            _lock: lock,
            _temporary: temporary,
            db_path,
            gate: RwLock::new(()),
            scan: Mutex::default(),
        }))
    }

    fn check_dirs(&self, dir: &Path, create: bool) -> io::Result<()> {
        directory(&self.root, false)?;
        let mut path = self.root.clone();
        for part in dir
            .strip_prefix(&self.root)
            .map_err(io::Error::other)?
            .components()
        {
            let std::path::Component::Normal(name) = part else {
                return Err(io::Error::other("无效附件路径"));
            };
            path.push(name);
            directory(&path, create)?;
        }
        Ok(())
    }

    fn regular(&self, path: &Path) -> bool {
        path.parent()
            .is_some_and(|dir| self.check_dirs(dir, false).is_ok())
            && path.symlink_metadata().is_ok_and(|m| m.is_file())
    }

    pub fn stage(
        self: &Arc<Self>,
        bytes: &[u8],
        mime_type: &str,
        name: Option<String>,
    ) -> io::Result<Arc<ManagedDraftFile>> {
        self.check_dirs(&self.run, false)?;
        let path = self
            .run
            .join(format!("{}.{}", Uuid::new_v4(), extension(mime_type)?));
        let mut file = File::create_new(&path)?;
        let draft = Arc::new(ManagedDraftFile {
            store: self.clone(),
            image: ImageAttachment {
                path,
                mime_type: mime_type.into(),
                name,
            },
        });
        file.write_all(bytes)?;
        Ok(draft)
    }

    fn remove(&self, rel: &str) {
        let Some((session, name)) = rel.split_once('/') else {
            return;
        };
        if !uuid(session) || !image_name(name) {
            return;
        }
        let dir = self.home.join("sessions").join(session);
        let path = dir.join(name);
        if self.regular(&path) {
            let _ = fs::remove_file(path);
            let _ = fs::remove_dir(dir);
        }
    }

    pub fn registered(
        self: &Arc<Self>,
        store: &SqliteStore,
        id: &str,
    ) -> Result<Vec<String>, StoreError> {
        let mut stmt = store
            .db
            .prepare_cached("SELECT rel_path FROM session_attachments WHERE session_id=?1")?;
        let paths = stmt
            .query_map([id], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        if paths.iter().any(|p| {
            !p.split_once('/')
                .is_some_and(|(s, n)| s == id && uuid(s) && image_name(n))
        }) {
            return Err(io::Error::other("附件索引路径无效").into());
        }
        Ok(paths)
    }

    pub fn remove_files(&self, files: Vec<String>) {
        for rel in files {
            self.remove(&rel);
        }
    }
}

// 公开过路径的队列项和插话可能已经被借用。析构只释放清单，显式撤回时由运行时复核引用。
pub(crate) struct PendingFiles {
    pub paths: Vec<String>,
}

impl PendingFiles {
    pub fn check_queued_files(&self, store: &AttachmentStore) -> Result<(), crate::RuntimeError> {
        for rel in &self.paths {
            let path = store.home.join("sessions").join(rel);
            if !store.regular(&path) {
                return Err(crate::RuntimeError::InvalidAttachment(path));
            }
        }
        Ok(())
    }
}

// 仅在路径尚未发布时，失败回滚可以直接删除本次新建文件。
pub(crate) struct UnpublishedFiles {
    store: Arc<AttachmentStore>,
    pub paths: Vec<String>,
}

impl Drop for UnpublishedFiles {
    fn drop(&mut self) {
        self.store.remove_files(std::mem::take(&mut self.paths));
    }
}

impl UnpublishedFiles {
    pub fn new(store: Arc<AttachmentStore>) -> Self {
        Self {
            store,
            paths: vec![],
        }
    }

    pub fn publish(mut self) -> PendingFiles {
        PendingFiles {
            paths: std::mem::take(&mut self.paths),
        }
    }

    pub fn ingest(
        &mut self,
        session: &str,
        source: PromptImageSource,
    ) -> io::Result<ImageAttachment> {
        let (mime_type, name, mut input): (_, _, Box<dyn io::Read>) = match source {
            PromptImageSource::Borrowed(image) => return Ok(image),
            PromptImageSource::Draft(draft) => {
                if !Arc::ptr_eq(&draft.store, &self.store) || !self.store.regular(&draft.path) {
                    return Err(io::Error::other("图片草稿不可用"));
                }
                (
                    draft.mime_type.clone(),
                    draft.name.clone(),
                    Box::new(File::open(&draft.path)?),
                )
            }
            PromptImageSource::Inline {
                bytes,
                mime_type,
                name,
            } => (mime_type, name, Box::new(io::Cursor::new(bytes))),
        };
        if !uuid(session) {
            return Err(io::Error::other("会话 ID 无效"));
        }
        let rel = format!("{session}/{}.{}", Uuid::new_v4(), extension(&mime_type)?);
        let path = self.store.home.join("sessions").join(&rel);
        self.store.check_dirs(path.parent().unwrap(), true)?;
        let mut output = File::create_new(&path)?;
        self.paths.push(rel);
        io::copy(&mut input, &mut output)?;
        Ok(ImageAttachment {
            path,
            mime_type,
            name,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct AttachmentScan {
    pub token: String,
    pub count: usize,
    pub bytes: u64,
    pub legacy: usize,
    pub unregistered: usize,
    pub note: String,
}

#[derive(Debug, Default, Serialize)]
pub struct AttachmentCleanup {
    pub count: usize,
    pub bytes: u64,
    pub skipped: usize,
    pub reasons: Vec<String>,
}

type Candidates = HashMap<PathBuf, (u64, std::time::SystemTime)>;

impl AttachmentStore {
    pub fn read_references(
        &self,
        db: &rusqlite::Connection,
        refs: &mut HashSet<PathBuf>,
    ) -> Result<(), StoreError> {
        let id: String = db.query_row(
            "SELECT value FROM runtime_settings WHERE key='attachment_store_id'",
            [],
            |row| row.get(0),
        )?;
        if self.home.file_name() != Some(std::ffi::OsStr::new(&id)) {
            return Err(io::Error::other("附件库身份已变化，请重新打开数据库").into());
        }
        let mut stmt = db.prepare("SELECT kind FROM session_events")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let SessionEventKind::Prompt { images, .. } =
                serde_json::from_str(row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?)?
            {
                refs.extend(images.into_iter().map(|i| i.path));
            }
        }
        let mut stmt = db.prepare("SELECT rel_path FROM session_attachments")?;
        for rel in stmt.query_map([], |row| row.get::<_, String>(0))? {
            refs.insert(self.home.join("sessions").join(rel?));
        }
        Ok(())
    }

    pub fn disk_references(&self, refs: &mut HashSet<PathBuf>) -> Result<bool, StoreError> {
        let Some(path) = &self.db_path else {
            return Ok(false);
        };
        let db = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        self.read_references(&db, refs)?;
        Ok(true)
    }

    // 与启动互斥，另一个实例可能持有仅内存可见的队列或正在写入。
    pub fn maintenance(&self) -> io::Result<File> {
        let stores = self.root.join("stores");
        self.check_dirs(&self.home, false)?;
        let lock = File::open(&stores)?;
        lock.lock()?;
        let marker = self.home.join(".database");
        if let Some(path) = &self.db_path {
            if !matches!(self.home.join(".shared").symlink_metadata(), Err(e) if e.kind()==io::ErrorKind::NotFound)
                || !self.regular(&marker)
                || fs::read(marker)? != path.as_os_str().as_encoded_bytes()
            {
                return Err(io::Error::other(
                    "数据库路径与附件库记录不同，无法确认文件归属",
                ));
            }
        }
        let drafts = self.home.join("drafts");
        self.check_dirs(&drafts, false)?;
        for entry in fs::read_dir(drafts)? {
            let entry = entry?;
            if entry.path() != self.run
                && entry.file_type()?.is_dir()
                && uuid(&entry.file_name().to_string_lossy())
            {
                let path = entry.path().join(".lock");
                if self.regular(&path) && File::open(path)?.try_lock().is_err() {
                    return Err(io::Error::other("另一实例正在使用附件库，请稍后再试"));
                }
            }
        }
        Ok(lock)
    }

    // 未升级的旧库还没有 stores/<id>。只检查同目录文件头，不打开或迁移其他数据库。
    fn flat_is_exclusive(&self) -> io::Result<bool> {
        for entry in fs::read_dir(self.root.join("stores"))? {
            let entry = entry?;
            if entry.path() != self.home && uuid(&entry.file_name().to_string_lossy()) {
                return Ok(false);
            }
        }
        let Some(db) = &self.db_path else {
            return Ok(true);
        };
        if let Some(home) = std::env::home_dir() {
            let default = home.join(".local/share/tether/tether.db");
            if self.root == home.join("Library/Application Support/Tether/attachments")
                && default.try_exists()?
                && default.canonicalize()? != *db
            {
                return Ok(false);
            }
        }
        let companions = ["-wal", "-shm", "-journal"].map(|suffix| {
            let mut name = db.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        });
        for entry in fs::read_dir(db.parent().unwrap())? {
            let entry = entry?;
            let path = entry.path();
            if path == *db || companions.contains(&path) || !entry.file_type()?.is_file() {
                continue;
            }
            let mut header = [0; 16];
            match File::open(path)?.read_exact(&mut header) {
                Ok(()) if &header == b"SQLite format 3\0" => return Ok(false),
                Err(e) if e.kind() != io::ErrorKind::UnexpectedEof => return Err(e),
                _ => {}
            }
        }
        Ok(true)
    }

    pub fn referenced_names(refs: HashSet<PathBuf>) -> HashSet<std::ffi::OsString> {
        let mut names = HashSet::new();
        for path in refs {
            if let Some(name) = path.file_name() {
                names.insert(name.to_owned());
            }
            if let Ok(real) = path.canonicalize() {
                if let Some(name) = real.file_name() {
                    names.insert(name.to_owned());
                }
            }
        }
        names
    }

    fn candidates(
        &self,
        names: HashSet<std::ffi::OsString>,
    ) -> io::Result<(Candidates, usize, bool)> {
        let mut files = HashMap::new();
        let mut legacy = 0;
        let flat = self.flat_is_exclusive()?;
        let mut dirs = Vec::new();
        if flat {
            dirs.push(self.root.clone());
        }
        let sessions = self.home.join("sessions");
        if sessions.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            for entry in fs::read_dir(sessions)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() && uuid(&entry.file_name().to_string_lossy()) {
                    dirs.push(entry.path());
                }
            }
        }
        for dir in dirs {
            self.check_dirs(&dir, false)?;
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let name = entry.file_name();
                if names.contains(&name)
                    || !image_name(&name.to_string_lossy())
                    || !entry.file_type()?.is_file()
                {
                    continue;
                }
                let meta = entry.metadata()?;
                files.insert(entry.path(), (meta.len(), meta.modified()?));
                legacy += usize::from(dir == self.root);
            }
        }
        Ok((files, legacy, flat))
    }

    pub fn scan(&self, refs: HashSet<std::ffi::OsString>) -> io::Result<AttachmentScan> {
        let (files, legacy, flat) = self.candidates(refs)?;
        let result = AttachmentScan {
            token: Uuid::new_v4().to_string(),
            count: files.len(),
            bytes: files.values().map(|v| v.0).sum(),
            legacy,
            unregistered: files.len() - legacy,
            note: if flat {
                "清理前会重新核对引用。排除插件目录、其他库和归属不明的文件。"
            } else {
                "检测到同目录存在其他数据库，已跳过历史扁平附件扫描。清理前会重新核对引用。"
            }
            .into(),
        };
        *self.scan.lock().unwrap() = Some((result.token.clone(), files));
        Ok(result)
    }

    pub fn cleanup(
        &self,
        token: &str,
        refs: HashSet<std::ffi::OsString>,
    ) -> io::Result<AttachmentCleanup> {
        let (current, _, _) = self.candidates(refs)?;
        let (_, files) = self
            .scan
            .lock()
            .unwrap()
            .take_if(|(id, _)| id == token)
            .ok_or_else(|| io::Error::other("扫描结果已过期，请重新扫描"))?;
        let mut result = AttachmentCleanup::default();
        for (path, info) in files {
            if current.get(&path) != Some(&info) || !self.regular(&path) {
                result
                    .reasons
                    .push("文件已被引用、已变化或不再可清理".into());
                continue;
            }
            #[cfg(target_os = "macos")]
            let moved = if !cfg!(test) && self.db_path.is_some() {
                use objc2_foundation::{NSFileManager, NSURL};
                NSURL::from_file_path(&path)
                    .ok_or_else(|| io::Error::other("附件路径无效"))
                    .and_then(|url| {
                        NSFileManager::defaultManager()
                            .trashItemAtURL_resultingItemURL_error(&url, None)
                            .map_err(|e| io::Error::other(e.to_string()))
                    })
            } else {
                fs::remove_file(&path)
            };
            #[cfg(not(target_os = "macos"))]
            let moved = fs::remove_file(&path);
            match moved {
                Ok(()) => {
                    result.count += 1;
                    result.bytes += info.0;
                }
                Err(e) => result.reasons.push(e.to_string()),
            }
        }
        result.skipped = result.reasons.len();
        Ok(result)
    }
}
