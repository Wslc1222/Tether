//! 保留打开的文件描述符，授权后不再通过路径重新打开文件。
use super::*;
use objc2_foundation::NSOperationQueue;
use std::{
    ops::Range,
    os::unix::fs::{FileExt, MetadataExt},
    sync::{mpsc, Mutex},
};

type Scope = Option<std::sync::Weak<()>>;

const MAX_GRANTS: usize = 256;
pub(super) const FILE_CSP: &str =
    "default-src 'none'; base-uri 'none'; form-action 'none'; sandbox";

pub(super) struct Grant {
    plugin: String,
    route: String,
    file: Arc<fs::File>,
    lease: Arc<()>,
    mime: &'static str,
    size: u64,
    html: Option<HtmlPreview>,
    scope: Scope,
}

struct HtmlPreview {
    base: Option<PathBuf>,
    draft: Option<Arc<str>>,
}

impl Grant {
    fn live(&self) -> bool {
        self.scope.as_ref().is_none_or(|s| s.strong_count() > 0)
    }
}

impl PluginWebViewHost {
    #[cfg(test)]
    pub(crate) fn has_grant(&self, plugin: &str, url: &str) -> bool {
        url.strip_prefix(&format!("{SCHEME}://{plugin}"))
            .is_some_and(|route| self.file_response(plugin, route, None).is_ok())
    }

    #[cfg(test)]
    pub(crate) fn grant_file(&mut self, plugin: &str, path: &Path) -> Result<Value, RpcError> {
        self.grant_scoped_file(plugin, path, None)
    }
    pub(crate) fn grant_scoped_file(
        &mut self,
        plugin: &str,
        path: &Path,
        scope: Scope,
    ) -> Result<Value, RpcError> {
        self.grant(plugin, path, None, scope)
    }

    pub(crate) fn grant_html(
        &mut self,
        plugin: &str,
        path: &Path,
        draft: Option<&str>,
        workspace: bool,
        scope: Scope,
    ) -> Result<Value, RpcError> {
        if !mime_type(path).starts_with("text/html") {
            return Err(RpcError::invalid_params("需要 HTML 文件"));
        }
        self.grant(
            plugin,
            path,
            Some(HtmlPreview {
                // 上游已按规范路径判定工作区。文档所在目录是工作区的子集。
                base: path.parent().filter(|_| workspace).map(Path::to_owned),
                draft: draft.map(Arc::from),
            }),
            scope,
        )
    }

    fn grant(
        &mut self,
        plugin: &str,
        path: &Path,
        html: Option<HtmlPreview>,
        scope: Scope,
    ) -> Result<Value, RpcError> {
        // 公共 RPC 分发器已经根据工作区和 ui.open_file 的交付记录授权真实路径。
        if !path.is_absolute()
            || !path.is_file()
            || path.canonicalize().as_deref().ok() != Some(path)
        {
            return Err(RpcError::invalid_params("需要规范的绝对普通文件路径"));
        }
        let file = fs::File::open(path).map_err(|e| RpcError::unavailable(e.to_string()))?;
        let meta = file
            .metadata()
            .map_err(|e| RpcError::unavailable(e.to_string()))?;
        if !meta.is_file() {
            return Err(RpcError::invalid_params("只能预览常规文件"));
        }
        let token = uuid::Uuid::new_v4();
        let route = if html.is_some() {
            format!("/_html/{token}/index.html")
        } else {
            format!("/_file/{token}")
        };
        let mime = if html.is_some() {
            mime_type(path)
        } else {
            match mime_type(path) {
                "text/javascript; charset=utf-8"
                | "text/html; charset=utf-8"
                | "text/css; charset=utf-8" => "text/plain; charset=utf-8",
                mime => mime,
            }
        };
        let size = html
            .as_ref()
            .and_then(|h| h.draft.as_ref())
            .map_or(meta.len(), |s| s.len() as u64);
        let url = format!("{SCHEME}://{plugin}{route}");
        let entries = &mut self.files;
        let previous = entries.len();
        entries.retain(Grant::live);
        if entries.iter().filter(|g| g.plugin == plugin).count() >= MAX_GRANTS {
            if let Some(i) = entries.iter().position(|g| g.plugin == plugin) {
                entries.remove(i);
            }
        }
        if entries.len() != previous {
            self.pdf_cache.lock().unwrap().prune();
        }
        entries.push_back(Grant {
            plugin: plugin.into(),
            route,
            file: Arc::new(file),
            lease: Arc::new(()),
            mime,
            size,
            html,
            scope,
        });
        Ok(json!({"url":url,"mime_type":mime,"size":size}))
    }

    pub(crate) fn revoke_files(&mut self, plugin: &str, url: Option<&str>) {
        self.files.retain(|g| {
            g.plugin != plugin
                || url.is_some_and(|url| url != format!("{SCHEME}://{plugin}{}", g.route))
        });
        self.pdf_cache.lock().unwrap().prune();
    }

    pub(super) fn html_document(&self, plugin: &str, route: &str) -> bool {
        self.files
            .iter()
            .any(|g| g.live() && g.plugin == plugin && g.html.is_some() && g.route == route)
    }

    pub(super) fn html_response(&self, plugin: &str, route: &str) -> Result<FileResponse, i32> {
        let (grant, html, prefix) = self
            .files
            .iter()
            .find_map(|g| {
                let html = g.html.as_ref()?;
                let prefix = g.route.strip_suffix("index.html")?;
                (g.live() && g.plugin == plugin && route.starts_with(prefix))
                    .then_some((g, html, prefix))
            })
            .ok_or(404)?;
        let mut response = FileResponse {
            status: 200,
            region: 0..grant.size,
            content_range: None,
            mime: grant.mime,
            file: grant.file.clone(),
            lease: Arc::downgrade(&grant.lease),
            scope: grant.scope.clone(),
            draft: None,
            header: Vec::new(),
            csp: None,
        };
        if route == grant.route {
            let source = format!("{SCHEME}://{plugin}{prefix}");
            let mut csp = crate::embed_webview::CSP.replace(
                "script-src ",
                &format!("script-src {source} https://cdn.tailwindcss.com "),
            );
            for directive in ["style-src", "font-src", "img-src"] {
                csp = csp.replace(&format!("{directive} "), &format!("{directive} {source} "));
            }
            response.header=format!(r#"<!DOCTYPE html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="{csp}">"#).into_bytes();
            response.csp = Some(format!("{csp}; sandbox allow-scripts"));
            response.region.end += response.header.len() as u64;
            response.draft = html.draft.clone();
        } else {
            let base = html.base.as_ref().ok_or(403)?;
            let relative = &route[prefix.len()..];
            if relative.contains(['\\', '\0'])
                || relative.split('/').any(|s| matches!(s, "" | "." | ".."))
            {
                return Err(403);
            }
            let path = base.join(relative).canonicalize().map_err(|_| 404)?;
            if !path.starts_with(base) || !path.is_file() {
                return Err(403);
            }
            let mime = mime_type(&path);
            if !["text/javascript", "text/css", "image/", "font/"]
                .iter()
                .any(|kind| mime.starts_with(kind))
            {
                return Err(403);
            }
            let file = fs::File::open(path).map_err(|_| 404)?;
            response.region.end = file.metadata().map_err(|_| 404)?.len();
            response.mime = mime;
            response.file = Arc::new(file);
        }
        Ok(response)
    }

    pub(super) fn file_response(
        &self,
        plugin: &str,
        route: &str,
        range: Option<&str>,
    ) -> Result<FileResponse, i32> {
        let grant = self
            .files
            .iter()
            .find(|g| g.live() && g.plugin == plugin && g.html.is_none() && g.route == route)
            .ok_or(404)?;
        let size = grant.size;
        let (status, region, content_range) = match range {
            None => (200, 0..size, None),
            Some(header) => match byte_range(header, size) {
                Some(r) => (
                    206,
                    r.clone(),
                    Some(format!("bytes {}-{}/{size}", r.start, r.end - 1)),
                ),
                None => (416, 0..0, Some(format!("bytes */{size}"))),
            },
        };
        Ok(FileResponse {
            status,
            region,
            content_range,
            mime: grant.mime,
            file: grant.file.clone(),
            lease: Arc::downgrade(&grant.lease),
            scope: grant.scope.clone(),
            draft: None,
            header: Vec::new(),
            csp: None,
        })
    }
}

fn byte_range(header: &str, size: u64) -> Option<Range<u64>> {
    let (unit, value) = header.trim_matches([' ', '\t']).split_once('=')?;
    let (start, end) = value.split_once('-')?;
    if !unit.eq_ignore_ascii_case("bytes")
        || !start.bytes().chain(end.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let range = if start.is_empty() {
        size.saturating_sub(end.parse().ok()?)..size
    } else {
        let start = start.parse::<u64>().ok()?;
        let end = if end.is_empty() {
            size
        } else {
            end.parse::<u64>().ok()?.saturating_add(1).min(size)
        };
        start..end
    };
    (!range.is_empty()).then_some(range)
}

pub(super) struct FileResponse {
    pub status: i32,
    pub region: Range<u64>,
    pub content_range: Option<String>,
    pub mime: &'static str,
    file: Arc<fs::File>,
    lease: std::sync::Weak<()>,
    scope: Scope,
    draft: Option<Arc<str>>,
    header: Vec<u8>,
    pub csp: Option<String>,
}

// NSOperationQueue 拷贝 block，闭包只捕获 Send 数据；每次提交最多执行一次。
pub(super) fn enqueue(queue: &NSOperationQueue, job: impl FnOnce() + Send + 'static) {
    let pending = Mutex::new(Some(job));
    let block = RcBlock::new(move || {
        let job = pending.lock().unwrap().take();
        if let Some(job) = job {
            job();
        }
    });
    // SAFETY: Mutex 保护一次性的 Send 闭包，符合 addOperationWithBlock 的跨线程要求。
    unsafe { queue.addOperationWithBlock(&block) };
}

static READ_QUEUE: LazyLock<Retained<NSOperationQueue>> = LazyLock::new(|| {
    let queue = NSOperationQueue::new();
    queue.setMaxConcurrentOperationCount(2);
    queue
});

impl FileResponse {
    fn live(&self) -> bool {
        self.lease.strong_count() != 0 && self.scope.as_ref().is_none_or(|s| s.strong_count() != 0)
    }

    pub(super) fn read_next(mut self, delivery: Delivery) {
        enqueue(&READ_QUEUE, move || {
            if delivery.cancelled.load(Ordering::Relaxed) {
                return;
            }
            let chunk = self.chunk(self.region.start);
            delivery.complete(move |delivery, delegate, task| {
                // SAFETY: complete 在主队列重新取得未取消的 WebKit 任务。
                unsafe {
                    if let Some(bytes) = chunk.ok().filter(|_| self.live()) {
                        self.region.start += bytes.len() as u64;
                        task.didReceiveData(&NSData::from_vec(bytes));
                        if delivery.cancelled.load(Ordering::Relaxed) {
                            return;
                        }
                        if !self.region.is_empty() {
                            self.read_next(delivery);
                            return;
                        }
                        task.didFinish();
                    } else {
                        task.didFailWithError(&NSError::errorWithDomain_code_userInfo(
                            &NSString::from_str("NSURLErrorDomain"),
                            -1100,
                            None,
                        ));
                    }
                }
                delegate.ivars().tasks.borrow_mut().remove(&delivery.key);
            });
        });
    }

    fn chunk(&self, position: u64) -> std::io::Result<Vec<u8>> {
        if !self.live() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let length = (self.region.end - position).min(256 * 1024) as usize;
        if position < self.header.len() as u64 {
            return Ok(self.header[position as usize..].to_vec());
        }
        let offset = position - self.header.len() as u64;
        if let Some(draft) = &self.draft {
            let start = offset as usize;
            return Ok(draft.as_bytes()[start..start + length].to_vec());
        }
        let mut bytes = vec![0; length];
        self.file.read_exact_at(&mut bytes, offset)?;
        Ok(bytes)
    }
}
pub(super) fn mime_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "avif" => "image/avif",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "bmp" => "image/bmp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "mov" => "video/quicktime",
        "m4v" => "video/x-m4v",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

pub(super) fn page_number(query: &str) -> Result<Option<usize>, i32> {
    let mut page = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if key != "page" {
            continue;
        }
        if page.is_some() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(422);
        }
        page = Some(value.parse::<usize>().ok().filter(|n| *n > 0).ok_or(422)?);
    }
    Ok(page)
}

struct PdfJob {
    cancelled: Arc<AtomicBool>,
    draw: Box<dyn FnOnce() + Send>,
}

// 两个绘制线程各自最多持有一张解码位图。主线程不等待入队，也不为排队任务分配位图。
static PDF_QUEUE: LazyLock<mpsc::SyncSender<PdfJob>> = LazyLock::new(|| {
    let (send, recv) = mpsc::sync_channel::<PdfJob>(8);
    let recv = Arc::new(Mutex::new(recv));
    for _ in 0..2 {
        let recv = recv.clone();
        std::thread::spawn(move || loop {
            let job = recv.lock().unwrap().recv();
            let Ok(job) = job else { break };
            if !job.cancelled.load(Ordering::Relaxed) {
                (job.draw)();
            }
        });
    }
    send
});

const PDF_EDGE: usize = 2048;
const PDF_CACHE_BYTES: usize = 16 * 1024 * 1024;
const PDF_CACHE_PAGES: usize = 4;

#[derive(PartialEq, Eq)]
struct PdfKey {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    page: usize,
    edge: usize,
}

impl PdfKey {
    fn new(file: &fs::File, page: usize) -> Option<Self> {
        let meta = file.metadata().ok()?;
        Some(Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            page,
            edge: PDF_EDGE,
        })
    }
}

struct CachedPage {
    key: PdfKey,
    lease: std::sync::Weak<()>,
    scope: Scope,
    count: usize,
    png: Arc<Vec<u8>>,
}

#[derive(Default)]
pub(super) struct PdfCache(VecDeque<CachedPage>);

impl PdfCache {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    fn prune(&mut self) {
        self.0.retain(|entry| {
            entry.lease.strong_count() != 0
                && entry.scope.as_ref().is_none_or(|s| s.strong_count() != 0)
        });
    }

    fn get(&mut self, source: &FileResponse, key: &PdfKey) -> Option<(usize, Arc<Vec<u8>>)> {
        self.prune();
        let index = self
            .0
            .iter()
            .position(|entry| entry.lease.ptr_eq(&source.lease) && entry.key == *key)?;
        let entry = self.0.remove(index)?;
        let result = (entry.count, entry.png.clone());
        self.0.push_back(entry);
        Some(result)
    }

    fn insert(&mut self, source: &FileResponse, key: PdfKey, count: usize, png: Vec<u8>) {
        if !source.live() || png.len() > PDF_CACHE_BYTES {
            return;
        }
        self.prune();
        self.0
            .retain(|entry| !entry.lease.ptr_eq(&source.lease) || entry.key != key);
        self.0.push_back(CachedPage {
            key,
            lease: source.lease.clone(),
            scope: source.scope.clone(),
            count,
            png: Arc::new(png),
        });
        while self.0.len() > PDF_CACHE_PAGES
            || self.0.iter().map(|entry| entry.png.len()).sum::<usize>() > PDF_CACHE_BYTES
        {
            self.0.pop_front();
        }
    }
}

#[derive(Default)]
struct PdfPage {
    count: usize,
    png: Option<Vec<u8>>,
}

// 文档解析成功就保留页数，单页绘制失败时仍可跳过该页。
fn pdf_page(file: fs::File, number: usize) -> Option<PdfPage> {
    use objc2_core_graphics::{CGDataProvider, CGDataProviderDirectCallbacks, CGPDFDocument};
    use std::{ffi::c_void, ptr::NonNull};

    unsafe extern "C-unwind" fn read(
        info: *mut c_void,
        buffer: NonNull<c_void>,
        offset: i64,
        size: usize,
    ) -> usize {
        // SAFETY: provider 在 release 之前持有文件。CoreGraphics 提供可写的 size 字节缓冲区。
        unsafe {
            let file = &*info.cast::<fs::File>();
            buffer.as_ptr().cast::<u8>().write_bytes(0, size);
            let bytes = std::slice::from_raw_parts_mut(buffer.as_ptr().cast::<u8>(), size);
            file.read_at(bytes, offset as u64).unwrap_or(0)
        }
    }
    unsafe extern "C-unwind" fn release(info: *mut c_void) {
        unsafe { drop(Box::from_raw(info.cast::<fs::File>())) };
    }
    let callbacks = CGDataProviderDirectCallbacks {
        version: 0,
        getBytePointer: None,
        releaseBytePointer: None,
        getBytesAtPosition: Some(read),
        releaseInfo: Some(release),
    };
    let length = file.metadata().ok()?.len().try_into().ok()?;
    let info = Box::into_raw(Box::new(file)).cast();
    // SAFETY: 回调和文件的生命周期由 provider 持有。
    let provider = unsafe { CGDataProvider::new_direct(info, length, &callbacks) }?;
    let doc = CGPDFDocument::with_provider(Some(&provider))?;
    let count = CGPDFDocument::number_of_pages(Some(&doc));
    let png = (1..=count)
        .contains(&number)
        .then(|| CGPDFDocument::page(Some(&doc), number))
        .flatten()
        .and_then(|page| draw_pdf_page(&page));
    Some(PdfPage { count, png })
}

// 网页只接收当前页的 PNG，避免 WKWebView 在自定义 scheme 的 PDF 子框架绘制白底。
fn draw_pdf_page(page: &objc2_core_graphics::CGPDFPage) -> Option<Vec<u8>> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGPDFBox,
        CGPDFPage,
    };
    let mut size = CGPDFPage::box_rect(Some(page), CGPDFBox::CropBox).size;
    if CGPDFPage::rotation_angle(Some(page)) % 180 != 0 {
        std::mem::swap(&mut size.width, &mut size.height);
    }
    let scale = PDF_EDGE as f64 / size.width.max(size.height);
    let width = (size.width * scale).round() as usize;
    let height = (size.height * scale).round() as usize;
    if !(1..=PDF_EDGE).contains(&width) || !(1..=PDF_EDGE).contains(&height) {
        return None;
    }
    let space = CGColorSpace::with_name(Some(unsafe { objc2_core_graphics::kCGColorSpaceSRGB }))?;
    // SAFETY: CoreGraphics 为 8 位预乘 RGBA 分配有界缓冲区。
    let context = unsafe {
        CGBitmapContextCreate(std::ptr::null_mut(), width, height, 8, 0, Some(&space), 1)
    }?;
    let mut rect = NSRect::ZERO;
    rect.size.width = width as f64;
    rect.size.height = height as f64;
    CGContext::set_rgb_fill_color(Some(&context), 1., 1., 1., 1.);
    CGContext::fill_rect(Some(&context), rect);
    // drawing_transform 保持纵横比时不会放大小页面，先显式把页面坐标映射到像素。
    CGContext::scale_ctm(Some(&context), scale, scale);
    rect.size = size;
    CGContext::concat_ctm(
        Some(&context),
        CGPDFPage::drawing_transform(Some(page), CGPDFBox::CropBox, rect, 0, true),
    );
    CGContext::draw_pdf_page(Some(&context), Some(page));
    let image = CGBitmapContextCreateImage(Some(&context))?;
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(png.to_vec())
}

impl Delegate {
    pub(super) fn start_pdf(
        &self,
        task: &ProtocolObject<dyn WKURLSchemeTask>,
        delivery: Delivery,
        source: FileResponse,
        page: usize,
    ) {
        let Some(host) = self.ivars().host.upgrade() else {
            return;
        };
        let cache = host.borrow().pdf_cache.clone();
        let key = delivery.key;
        let cancelled = delivery.cancelled.clone();
        let queued = PDF_QUEUE.try_send(PdfJob {
            cancelled: cancelled.clone(),
            draw: Box::new(move || {
                let result = objc2::rc::autoreleasepool(|_| {
                    if !source.live() {
                        return None;
                    }
                    let key = PdfKey::new(&source.file, page)?;
                    let hit = cache.lock().unwrap().get(&source, &key);
                    if let Some((count, png)) = hit {
                        return Some(PdfPage {
                            count,
                            png: Some((*png).clone()),
                        });
                    }
                    let result = pdf_page(source.file.try_clone().ok()?, page)?;
                    if let Some(png) = &result.png {
                        if !delivery.cancelled.load(Ordering::Relaxed) {
                            let copy = png.clone();
                            cache
                                .lock()
                                .unwrap()
                                .insert(&source, key, result.count, copy);
                        }
                    }
                    Some(result)
                });
                delivery.complete(move |delivery, delegate, task| {
                    let page = result.filter(|_| source.live()).unwrap_or_default();
                    delegate.finish_pdf(
                        task,
                        delivery.key,
                        &delivery.cancelled,
                        Some(&source),
                        page,
                    );
                });
            }),
        });
        if queued.is_err() {
            // 队列已满，沿用原有的 422 响应，避免阻塞主线程。
            self.finish_pdf(task, key, &cancelled, None, PdfPage::default());
        }
    }

    fn finish_pdf(
        &self,
        task: &ProtocolObject<dyn WKURLSchemeTask>,
        key: usize,
        cancelled: &AtomicBool,
        source: Option<&FileResponse>,
        page: PdfPage,
    ) {
        let PdfPage { count, png } = page;
        // SAFETY: 只在 WebKit 的主线程回调或主队列完成回调中交付。
        unsafe {
            let url = task.request().URL().expect("启动时已校验 URL");
            let status = if png.is_some() { 200 } else { 422 };
            let headers = NSDictionary::from_slices(
                &[
                    &*NSString::from_str("Content-Type"),
                    &*NSString::from_str("X-PDF-Pages"),
                    &*NSString::from_str("Content-Security-Policy"),
                    &*NSString::from_str("Cache-Control"),
                ],
                &[
                    &*NSString::from_str("image/png"),
                    &*NSString::from_str(&count.to_string()),
                    &*NSString::from_str(FILE_CSP),
                    &*NSString::from_str("no-store"),
                ],
            );
            if let Some(response) =
                NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
                    NSHTTPURLResponse::alloc(),
                    &url,
                    status,
                    Some(&NSString::from_str("HTTP/1.1")),
                    Some(&headers),
                )
            {
                task.didReceiveResponse(&response);
                if let Some(bytes) = png.filter(|_| {
                    !cancelled.load(Ordering::Relaxed) && source.is_some_and(FileResponse::live)
                }) {
                    task.didReceiveData(&NSData::from_vec(bytes));
                }
                if !cancelled.load(Ordering::Relaxed) {
                    task.didFinish();
                }
            } else {
                task.didFailWithError(&NSError::errorWithDomain_code_userInfo(
                    &NSString::from_str("NSURLErrorDomain"),
                    -1011,
                    None,
                ));
            }
        }
        self.ivars().tasks.borrow_mut().remove(&key);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn background_range_chunks_are_ordered_and_revocation_invalidates_pending_bytes() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("movie.mov");
        let bytes: Vec<u8> = (0..600_000).map(|i| (i % 251) as u8).collect();
        fs::write(&path, &bytes).unwrap();
        let mut host = PluginWebViewHost::default();
        let grant = host.grant_file("preview", &path).unwrap();
        let url = grant["url"].as_str().unwrap();
        let route = url.strip_prefix("tether-plugin://preview").unwrap();
        let stream = host
            .file_response("preview", route, Some("bytes=17-550000"))
            .unwrap();
        let (tx, rx) = mpsc::channel();
        enqueue(&READ_QUEUE, move || {
            let mut output = Vec::new();
            let mut lengths = Vec::new();
            while stream.region.start + (output.len() as u64) < stream.region.end {
                let chunk = stream
                    .chunk(stream.region.start + output.len() as u64)
                    .unwrap();
                lengths.push(chunk.len());
                output.extend(chunk);
            }
            let _ = tx.send((stream, output, lengths, std::thread::current().id()));
        });
        let (stream, output, lengths, reader) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_ne!(reader, std::thread::current().id());
        assert_eq!(output, bytes[17..=550_000]);
        assert_eq!(lengths, [262144, 262144, 25696]);
        assert!(stream.live());
        host.revoke_files("preview", Some(url));
        assert!(!stream.live());
        assert!(stream.chunk(17).is_err());
    }

    #[test]
    fn pdf_cache_bounds_lru_and_respects_version_and_grants() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("preview.pdf");
        fs::write(&path, b"initial").unwrap();
        let mut host = PluginWebViewHost::default();
        let grant = host.grant_file("preview", &path).unwrap();
        let url = grant["url"].as_str().unwrap();
        let stream = host
            .file_response(
                "preview",
                url.trim_start_matches("tether-plugin://preview"),
                None,
            )
            .unwrap();
        let other = host.grant_file("preview", &path).unwrap();
        let other = host
            .file_response(
                "preview",
                other["url"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches("tether-plugin://preview"),
                None,
            )
            .unwrap();
        let key = |page| PdfKey::new(&stream.file, page).unwrap();
        {
            let mut cache = host.pdf_cache.lock().unwrap();
            for number in 1..=4 {
                cache.insert(&stream, key(number), 8, vec![number as u8]);
            }
            assert_eq!(cache.get(&stream, &key(1)).unwrap().0, 8);
            cache.insert(&stream, key(5), 8, vec![5]);
            assert!(cache.get(&stream, &key(2)).is_none());
            assert_eq!(cache.get(&stream, &key(1)).unwrap().1.as_slice(), [1]);
            assert!(cache.get(&other, &key(1)).is_none());
            let mut smaller = key(1);
            smaller.edge /= 2;
            assert!(cache.get(&stream, &smaller).is_none());
            fs::write(&path, b"revised version").unwrap();
            assert!(cache.get(&stream, &key(1)).is_none());
            cache.insert(&stream, key(6), 8, vec![0; PDF_CACHE_BYTES]);
            assert_eq!(cache.0.len(), 1);
            cache.insert(&stream, key(7), 8, vec![0; PDF_CACHE_BYTES + 1]);
            assert!(cache.get(&stream, &key(7)).is_none());
            assert!(cache.get(&stream, &key(6)).is_some());
        }
        host.revoke_files("preview", Some(url));
        let mut cache = host.pdf_cache.lock().unwrap();
        assert!(cache.0.is_empty());
        cache.insert(&stream, key(1), 8, vec![1]);
        assert!(cache.0.is_empty(), "撤销授权后返回的绘制结果不可重新入缓存");
    }

    #[test]
    fn absent_pdf_page_is_distinct_from_bad_page() {
        use super::page_number;
        assert_eq!(page_number("download=1"), Ok(None));
        assert_eq!(page_number("other=1&page=2"), Ok(Some(2)));
        for query in [
            "page=-1",
            "page=0",
            "page=abc",
            "page=99999999999999999999999999",
            "page",
            "page=",
            "page=+2",
            "page=2&page=3",
        ] {
            assert_eq!(page_number(query), Err(422), "{query}");
        }
    }

    #[test]
    fn cancelled_pdf_work_is_skipped_while_workers_are_busy() {
        use super::*;
        let (started, events) = mpsc::channel();
        let mut gates = Vec::new();
        for _ in 0..2 {
            let (gate, wait) = mpsc::channel::<()>();
            gates.push(gate);
            let start = started.clone();
            PDF_QUEUE
                .try_send(PdfJob {
                    cancelled: Arc::new(AtomicBool::new(false)),
                    draw: Box::new(move || {
                        start.send(()).unwrap();
                        let _ = wait.recv_timeout(Duration::from_secs(5));
                    }),
                })
                .unwrap();
        }
        for _ in 0..2 {
            events.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        PDF_QUEUE
            .try_send(PdfJob {
                cancelled: cancelled.clone(),
                draw: Box::new(move || {
                    let _ = started.send(());
                }),
            })
            .unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        cancelled.store(true, Ordering::Relaxed);
        drop(gates);
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn scope_expiry_stops_open_streams_and_drafts() {
        use super::*;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("page.html");
        fs::write(&path, "disk").unwrap();
        let scope = Arc::new(());
        let mut host = PluginWebViewHost::default();
        let plain = host
            .grant_scoped_file("preview", &path, Some(Arc::downgrade(&scope)))
            .unwrap();
        let html = host
            .grant_html(
                "preview",
                &path,
                Some("draft"),
                false,
                Some(Arc::downgrade(&scope)),
            )
            .unwrap();
        let plain = plain["url"]
            .as_str()
            .unwrap()
            .trim_start_matches("tether-plugin://preview");
        let html = html["url"]
            .as_str()
            .unwrap()
            .trim_start_matches("tether-plugin://preview");
        let stream = host.file_response("preview", plain, None).unwrap();
        let draft = host.html_response("preview", html).unwrap();
        assert_eq!(stream.chunk(0).unwrap(), b"disk");
        assert_eq!(draft.chunk(draft.header.len() as u64).unwrap(), b"draft");
        drop(scope);
        assert!(stream.chunk(0).is_err() && draft.chunk(0).is_err());
        assert!(!host.html_document("preview", html));
        assert!(host.html_response("preview", html).is_err());
        assert!(host.file_response("preview", plain, None).is_err());
    }

    #[test]
    fn file_handles_are_bounded_isolated_and_revocable() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("movie.mov");
        fs::write(&path, b"0123456789").unwrap();
        let mut host = PluginWebViewHost::default();
        assert!(host.grant_file("preview", dir.path()).is_err());
        let info = host.grant_file("preview", &path).unwrap();
        assert_eq!(info["mime_type"], "video/quicktime");
        let url = info["url"].as_str().unwrap();
        let route = url.strip_prefix("tether-plugin://preview").unwrap();
        assert!(host.file_response("other", route, None).is_err());
        let partial = host
            .file_response("preview", route, Some("bytes=2-4"))
            .unwrap();
        assert_eq!(partial.status, 206);
        assert_eq!(partial.content_range.as_deref(), Some("bytes 2-4/10"));
        assert_eq!(partial.chunk(partial.region.start).unwrap(), b"234");
        assert_eq!(byte_range("Bytes=1-2", 10), Some(1..3));
        assert_eq!(byte_range("bytes=8-", 10), Some(8..10));
        assert_eq!(byte_range("bytes=-3", 10), Some(7..10));
        for header in [
            "bytes=+1-2",
            "bytes=1-+2",
            "bytes=-+2",
            "bytes=１-2",
            "bytes=10-",
            "bytes=3-2",
            "bytes=-0",
            "bytes=1-2,4-5",
        ] {
            let r = host.file_response("preview", route, Some(header)).unwrap();
            assert_eq!(r.status, 416);
            assert_eq!(r.content_range.as_deref(), Some("bytes */10"));
        }
        host.revoke_files("other", Some(url));
        assert!(host.file_response("preview", route, None).is_ok());
        host.revoke_files("preview", Some(url));
        assert!(partial.chunk(2).is_err());
        assert!(host.file_response("preview", route, None).is_err());
        for _ in 0..=MAX_GRANTS {
            host.grant_file("preview", &path).unwrap();
        }
        assert_eq!(host.files.len(), MAX_GRANTS);
        host.revoke_files("preview", None);
        assert!(host.files.is_empty());
    }
}
