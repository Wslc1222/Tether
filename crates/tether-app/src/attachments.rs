use gpui_kit::{
    App, ClipboardEntry, Image, ImageFormat, PathPromptOptions, RenderImage, SvgRenderer,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tether_core::{ManagedDraftFile, TetherRuntime};
pub(crate) type DraftImage = Arc<ManagedDraftFile>;

pub(crate) const MAX_IMAGES: usize = 6;
const MAX_BYTES: usize = 20 * 1024 * 1024;

pub(crate) enum AttachmentSource {
    File(PathBuf),
    Bytes(Vec<u8>),
    #[cfg(target_os = "macos")]
    Bitmap(Vec<u8>),
}

pub(crate) fn picker_options() -> PathPromptOptions {
    PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("添加图片".into()),
    }
}

pub(crate) fn save_images(
    runtime: &TetherRuntime,
    sources: Vec<AttachmentSource>,
    remaining: usize,
) -> (Vec<DraftImage>, Option<String>) {
    let mut images = Vec::new();
    let mut warning = None;
    for source in sources {
        if images.len() == remaining {
            warning.get_or_insert("每条消息最多添加 6 张图片".into());
            break;
        }
        match source.save(runtime) {
            Ok(image) => images.push(image),
            Err(error) => {
                warning.get_or_insert(error.to_string());
            }
        }
    }
    (images, warning)
}

fn format(bytes: &[u8], extension: Option<&str>) -> Option<(&'static str, &'static str)> {
    let detected = match bytes {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => ("png", "image/png"),
        [0xff, 0xd8, 0xff, ..] => ("jpg", "image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => ("webp", "image/webp"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => ("gif", "image/gif"),
        _ => return None,
    };
    let extension = extension.map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("jpeg" | "jpe" | "jpg") if detected.0 != "jpg" => None,
        Some(extension @ ("png" | "webp" | "gif")) if detected.0 != extension => None,
        _ => Some(detected),
    }
}

impl AttachmentSource {
    pub(crate) fn save(self, runtime: &TetherRuntime) -> io::Result<DraftImage> {
        let (bytes, name) = match self {
            Self::File(path) => {
                let metadata = path.metadata()?;
                if !metadata.is_file() {
                    return Err(io::Error::other("请选择图片文件"));
                }
                if metadata.len() > MAX_BYTES as u64 {
                    return Err(io::Error::other("单张图片不能超过 20 MiB"));
                }
                let mut bytes = Vec::with_capacity(metadata.len() as usize);
                fs::File::open(&path)?
                    .take(MAX_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)?;
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned());
                (bytes, name)
            }
            Self::Bytes(bytes) => (bytes, None),
            #[cfg(target_os = "macos")]
            Self::Bitmap(bytes) => {
                use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
                use objc2_foundation::{NSData, NSDictionary};

                let data = NSData::with_bytes(&bytes);
                let bitmap = NSBitmapImageRep::imageRepWithData(&data)
                    .ok_or_else(|| io::Error::other("无法读取剪贴板图片"))?;
                // 空字典使用 AppKit 的默认 PNG 编码选项。
                let png = unsafe {
                    bitmap.representationUsingType_properties(
                        NSBitmapImageFileType::PNG,
                        &NSDictionary::new(),
                    )
                }
                .ok_or_else(|| io::Error::other("无法转换剪贴板图片"))?;
                if png.len() > MAX_BYTES {
                    return Err(io::Error::other("单张图片不能超过 20 MiB"));
                }
                (png.to_vec(), None)
            }
        };
        if bytes.len() > MAX_BYTES {
            return Err(io::Error::other("单张图片不能超过 20 MiB"));
        }
        let extension = name
            .as_deref()
            .and_then(|name| Path::new(name).extension()?.to_str());
        let (_, mime_type) = format(&bytes, extension)
            .ok_or_else(|| io::Error::other("请选择有效的 PNG、JPEG、WebP 或 GIF 图片"))?;
        runtime.stage_draft_image(&bytes, mime_type, name)
    }
}

pub(crate) fn from_clipboard(cx: &App) -> Vec<AttachmentSource> {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL};
        use objc2_foundation::NSString;

        let clipboard = NSPasteboard::generalPasteboard();
        if let Some(items) = clipboard.pasteboardItems() {
            let files: Vec<_> = items
                .iter()
                .filter_map(|item| {
                    let url = item.stringForType(unsafe { NSPasteboardTypeFileURL })?;
                    url::Url::parse(&url.to_string())
                        .ok()?
                        .to_file_path()
                        .ok()
                        .map(AttachmentSource::File)
                })
                .collect();
            if !files.is_empty() {
                return files;
            }
        }
        // GPUI 检查纯文本后才读取图片。系统提供多种表示时，优先读取图片表示。
        if let Some(types) = clipboard.types() {
            for (kind, convert) in [
                ("public.png", false),
                ("public.jpeg", false),
                ("org.webmproject.webp", false),
                ("com.compuserve.gif", false),
                ("public.tiff", true),
                ("com.microsoft.bmp", true),
                ("public.heic", true),
                ("public.heif", true),
            ] {
                let kind = NSString::from_str(kind);
                if types.containsObject(&kind) {
                    if let Some(data) = clipboard.dataForType(&kind) {
                        return vec![if convert {
                            AttachmentSource::Bitmap(data.to_vec())
                        } else {
                            AttachmentSource::Bytes(data.to_vec())
                        }];
                    }
                }
            }
        }
    }

    cx.read_from_clipboard()
        .into_iter()
        .flat_map(|item| item.into_entries())
        .flat_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => {
                paths.0.into_iter().map(AttachmentSource::File).collect()
            }
            ClipboardEntry::Image(image) => match image.format {
                ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Webp | ImageFormat::Gif => {
                    vec![AttachmentSource::Bytes(image.bytes)]
                }
                #[cfg(target_os = "macos")]
                _ => vec![AttachmentSource::Bitmap(image.bytes)],
                #[cfg(not(target_os = "macos"))]
                _ => Vec::new(),
            },
            ClipboardEntry::String(_) => Vec::new(),
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests;

const THUMBNAIL_LIMIT: usize = 64;
const THUMBNAIL_BYTES: usize = 32 * 1024 * 1024;
#[cfg(target_os = "macos")]
const ANIMATED_THUMBNAIL_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const THUMBNAIL_RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ThumbnailSize {
    Chat,
    Composer,
}

impl ThumbnailSize {
    pub(crate) fn pixels(self) -> (usize, usize) {
        match self {
            Self::Chat => (240, 180),
            Self::Composer => (112, 112),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ThumbnailKey {
    pub(crate) path: PathBuf,
    pub(crate) size: ThumbnailSize,
}

pub(crate) fn pixel_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .filter_map(|index| image.as_bytes(index))
        .map(<[u8]>::len)
        .sum()
}

pub(crate) struct Thumbnail {
    image: Arc<RenderImage>,
    frame_ends: Vec<Duration>,
    started: Instant,
    bytes: usize,
}

impl Thumbnail {
    fn new(image: Arc<RenderImage>, delays: impl Iterator<Item = Duration>) -> Self {
        let mut end = Duration::ZERO;
        let frame_ends = delays
            .map(|delay| {
                end += delay.max(Duration::from_millis(10));
                end
            })
            .collect();
        let bytes = pixel_bytes(&image);
        Self {
            image,
            frame_ends,
            started: Instant::now(),
            bytes,
        }
    }

    pub(crate) fn drop_from_window(&self, window: &mut gpui_kit::Window) {
        let _ = window.drop_image(self.image.clone());
    }

    pub(crate) fn animated(&self) -> bool {
        self.image.frame_count() > 1
    }

    pub(crate) fn frame(&self, animate: bool) -> (Arc<RenderImage>, usize) {
        let index = if animate && self.animated() {
            let elapsed =
                self.started.elapsed().as_nanos() % self.frame_ends.last().unwrap().as_nanos();
            self.frame_ends
                .partition_point(|end| end.as_nanos() <= elapsed)
        } else {
            0
        };
        (self.image.clone(), index)
    }
}

enum ThumbnailEntry {
    Ready(Arc<Thumbnail>),
    Failed(Instant),
}

#[derive(Default)]
pub(crate) struct ThumbnailCache {
    entries: HashMap<ThumbnailKey, ThumbnailEntry>,
    // 只有离屏项进入 LRU。上一帧的可见项一直保留到新帧完成绘制。
    visible: HashSet<ThumbnailKey>,
    painting: HashSet<ThumbnailKey>,
    recent: VecDeque<ThumbnailKey>,
    loading: HashSet<ThumbnailKey>,
}

impl ThumbnailCache {
    pub(crate) fn image(&self, key: &ThumbnailKey) -> Option<Arc<Thumbnail>> {
        match self.entries.get(key) {
            Some(ThumbnailEntry::Ready(image)) => Some(image.clone()),
            _ => None,
        }
    }

    pub(crate) fn failed(&self, key: &ThumbnailKey) -> bool {
        matches!(self.entries.get(key), Some(ThumbnailEntry::Failed(_)))
    }

    pub(crate) fn is_visible(&self, key: &ThumbnailKey) -> bool {
        self.visible.contains(key)
    }

    /// 在预绘制标记可见性，同时限制并发解码和失败重试频率。
    pub(crate) fn request(&mut self, key: &ThumbnailKey, now: Instant) -> bool {
        self.painting.insert(key.clone());
        match self.entries.get(key) {
            Some(ThumbnailEntry::Ready(_)) => false,
            Some(ThumbnailEntry::Failed(retry_at)) if now < *retry_at => false,
            _ => self.loading.len() < 2 && self.loading.insert(key.clone()),
        }
    }

    pub(crate) fn finish_frame(&mut self) -> Vec<Arc<Thumbnail>> {
        for key in self.visible.drain() {
            if !self.painting.contains(&key) && self.entries.contains_key(&key) {
                self.recent.push_back(key);
            }
        }
        self.recent.retain(|key| !self.painting.contains(key));
        std::mem::swap(&mut self.visible, &mut self.painting);
        self.trim_offscreen()
    }

    pub(crate) fn insert(
        &mut self,
        key: ThumbnailKey,
        image: Option<Arc<Thumbnail>>,
        now: Instant,
    ) -> Vec<Arc<Thumbnail>> {
        self.loading.remove(&key);
        if !self.visible.contains(&key) && !self.entries.contains_key(&key) {
            self.recent.push_back(key.clone());
        }
        let entry = image.map_or(
            ThumbnailEntry::Failed(now + THUMBNAIL_RETRY),
            ThumbnailEntry::Ready,
        );
        self.entries.insert(key, entry);
        self.trim_offscreen()
    }

    fn trim_offscreen(&mut self) -> Vec<Arc<Thumbnail>> {
        let mut bytes = self
            .recent
            .iter()
            .filter_map(|key| match &self.entries[key] {
                ThumbnailEntry::Ready(image) => Some(image.bytes),
                ThumbnailEntry::Failed(_) => None,
            })
            .sum::<usize>();
        let mut evicted = Vec::new();
        while self.recent.len() > THUMBNAIL_LIMIT || bytes > THUMBNAIL_BYTES {
            let key = self.recent.pop_front().unwrap();
            if let Some(ThumbnailEntry::Ready(image)) = self.entries.remove(&key) {
                bytes -= image.bytes;
                evicted.push(image);
            }
        }
        evicted
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn load_thumbnail(
    key: &ThumbnailKey,
    svg_renderer: SvgRenderer,
) -> Option<Arc<Thumbnail>> {
    decode_preview(
        PreviewSource::File(&key.path),
        key.size.pixels(),
        true,
        svg_renderer,
    )
}

#[cfg(target_os = "macos")]
pub(crate) enum PreviewSource<'a> {
    File(&'a Path),
    Bytes(&'a [u8]),
}

#[cfg(target_os = "macos")]
pub(crate) fn decode_preview(
    input: PreviewSource<'_>,
    (width, height): (usize, usize),
    cover: bool,
    svg_renderer: SvgRenderer,
) -> Option<Arc<Thumbnail>> {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2_foundation::{
        NSData, NSDictionary, NSMutableData, NSNumber, NSObject, NSPoint, NSRect, NSSize, NSString,
        NSURL,
    };
    use std::{
        ffi::c_void,
        ptr::{self, NonNull},
    };

    #[link(name = "ImageIO", kind = "framework")]
    extern "C" {
        static kCGImageSourceCreateThumbnailFromImageAlways: *const NSString;
        static kCGImageSourceCreateThumbnailWithTransform: *const NSString;
        static kCGImageSourceThumbnailMaxPixelSize: *const NSString;
        static kCGImageSourceShouldCache: *const NSString;
        static kCGImagePropertyPixelWidth: *const NSString;
        static kCGImagePropertyPixelHeight: *const NSString;
        static kCGImagePropertyOrientation: *const NSString;
        static kCGImagePropertyGIFDictionary: *const NSString;
        static kCGImagePropertyGIFUnclampedDelayTime: *const NSString;
        static kCGImagePropertyGIFDelayTime: *const NSString;
        static kCGImagePropertyWebPDictionary: *const NSString;
        static kCGImagePropertyWebPUnclampedDelayTime: *const NSString;
        static kCGImagePropertyWebPDelayTime: *const NSString;
        fn CGImageSourceGetCount(source: NonNull<c_void>) -> usize;
        fn CGImageSourceGetType(source: NonNull<c_void>) -> *const NSString;
        fn CGImageSourceCopyPropertiesAtIndex(
            source: NonNull<c_void>,
            index: usize,
            options: *const c_void,
        ) -> *mut NSDictionary<NSString, NSObject>;
        fn CGImageSourceCreateWithData(
            data: &NSData,
            options: &NSDictionary<NSString, NSNumber>,
        ) -> *mut c_void;
        fn CGImageSourceCreateWithURL(
            url: &NSURL,
            options: &NSDictionary<NSString, NSNumber>,
        ) -> *mut c_void;
        fn CGImageSourceCreateThumbnailAtIndex(
            source: NonNull<c_void>,
            index: usize,
            options: &NSDictionary<NSString, NSNumber>,
        ) -> *mut c_void;
        fn CGImageDestinationCreateWithData(
            data: &NSMutableData,
            kind: &NSString,
            count: usize,
            options: *const c_void,
        ) -> *mut c_void;
        fn CGImageDestinationAddImage(
            destination: NonNull<c_void>,
            image: NonNull<c_void>,
            properties: *const c_void,
        );
        fn CGImageDestinationFinalize(destination: NonNull<c_void>) -> bool;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        static kCGColorSpaceSRGB: *const NSString;
        fn CGColorSpaceCreateWithName(name: &NSString) -> *mut c_void;
        fn CGImageGetWidth(image: NonNull<c_void>) -> usize;
        fn CGImageGetHeight(image: NonNull<c_void>) -> usize;
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            color_space: NonNull<c_void>,
            bitmap_info: u32,
        ) -> *mut c_void;
        fn CGContextSetInterpolationQuality(context: NonNull<c_void>, quality: i32);
        fn CGContextDrawImage(context: NonNull<c_void>, rect: NSRect, image: NonNull<c_void>);
        fn CGBitmapContextCreateImage(context: NonNull<c_void>) -> *mut c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(value: NonNull<c_void>);
    }

    struct OwnedCf(NonNull<c_void>);
    impl OwnedCf {
        fn new(value: *mut c_void) -> Option<Self> {
            NonNull::new(value).map(Self)
        }
    }
    impl Drop for OwnedCf {
        fn drop(&mut self) {
            // SAFETY: 只包装 ImageIO / CoreGraphics Create 返回的非空对象。
            unsafe { CFRelease(self.0) };
        }
    }

    autoreleasepool(|_| unsafe {
        // Foundation 的 URL、字典和可变数据与 ImageIO 的 CF 参数桥接兼容。
        let no = NSNumber::new_bool(false);
        let source_options = NSDictionary::from_slices(&[&*kCGImageSourceShouldCache], &[&*no]);
        let source = OwnedCf::new(match input {
            PreviewSource::File(path) => {
                CGImageSourceCreateWithURL(&*NSURL::from_file_path(path)?, &source_options)
            }
            PreviewSource::Bytes(bytes) => {
                CGImageSourceCreateWithData(&NSData::with_bytes(bytes), &source_options)
            }
        })?;
        let kind = CGImageSourceGetType(source.0).as_ref()?;
        let timings = if kind == &*NSString::from_str("com.compuserve.gif") {
            Some((
                kCGImagePropertyGIFDictionary,
                kCGImagePropertyGIFUnclampedDelayTime,
                kCGImagePropertyGIFDelayTime,
            ))
        } else if kind == &*NSString::from_str("org.webmproject.webp") {
            Some((
                kCGImagePropertyWebPDictionary,
                kCGImagePropertyWebPUnclampedDelayTime,
                kCGImagePropertyWebPDelayTime,
            ))
        } else {
            None
        };
        let frame_count = if timings.is_some() {
            CGImageSourceGetCount(source.0)
        } else {
            1
        };
        if frame_count == 0 {
            return None;
        }

        // 特长动图按输出帧预算同比缩小，保留所有帧与延时。
        let scale = if cover {
            (ANIMATED_THUMBNAIL_BYTES as f64
                / (frame_count as f64 * width as f64 * height as f64 * 4.))
                .sqrt()
                .min(1.)
        } else {
            1.
        };
        let width = (width as f64 * scale).max(1.) as usize;
        let height = (height as f64 * scale).max(1.) as usize;
        let color_space = OwnedCf::new(CGColorSpaceCreateWithName(&*kCGColorSpaceSRGB))?;
        let animated = frame_count > 1;
        let output = NSMutableData::new();
        let kind = NSString::from_str(if animated {
            "com.compuserve.gif"
        } else {
            "public.png"
        });
        let destination = OwnedCf::new(CGImageDestinationCreateWithData(
            &output,
            &kind,
            frame_count,
            ptr::null(),
        ))?;
        let yes = NSNumber::new_bool(true);
        let mut delays = Vec::with_capacity(frame_count);

        for index in 0..frame_count {
            autoreleasepool(|_| {
                let properties = Retained::from_raw(CGImageSourceCopyPropertiesAtIndex(
                    source.0,
                    index,
                    ptr::null(),
                ))?;
                let number =
                    |key: &NSString| properties.objectForKey(key)?.downcast::<NSNumber>().ok();
                let mut source_width = number(&*kCGImagePropertyPixelWidth)?.as_usize();
                let mut source_height = number(&*kCGImagePropertyPixelHeight)?.as_usize();
                let orientation =
                    number(&*kCGImagePropertyOrientation).map_or(1, |value| value.as_usize());
                if (5..=8).contains(&orientation) {
                    std::mem::swap(&mut source_width, &mut source_height);
                }
                if source_width == 0 || source_height == 0 {
                    return None;
                }
                // 未超过显示上限的图片直接走 GPUI 原格式解码，保留动画颜色和精确帧延迟。
                if !cover && source_width <= width && source_height <= height {
                    return None;
                }
                // 解码时保留 Cover 所需的短边像素，避免极端长宽比被先缩糊。
                let x = width as f64 / source_width as f64;
                let y = height as f64 / source_height as f64;
                let scale = if cover { x.max(y) } else { x.min(y) }.min(1.);
                let max_side = (source_width.max(source_height) as f64 * scale).ceil() as usize;
                let max_side = NSNumber::new_usize(max_side);
                let options = NSDictionary::from_slices(
                    &[
                        &*kCGImageSourceCreateThumbnailFromImageAlways,
                        &*kCGImageSourceCreateThumbnailWithTransform,
                        &*kCGImageSourceThumbnailMaxPixelSize,
                    ],
                    &[&*yes, &*yes, &*max_side],
                );
                let decoded = OwnedCf::new(CGImageSourceCreateThumbnailAtIndex(
                    source.0, index, &options,
                ))?;
                let cropped = if !cover {
                    decoded
                } else {
                    let decoded_width = CGImageGetWidth(decoded.0) as f64;
                    let decoded_height = CGImageGetHeight(decoded.0) as f64;
                    let scale = (width as f64 / decoded_width).max(height as f64 / decoded_height);
                    let drawn_width = decoded_width * scale;
                    let drawn_height = decoded_height * scale;
                    let rect = NSRect::new(
                        NSPoint::new(
                            (width as f64 - drawn_width) / 2.,
                            (height as f64 - drawn_height) / 2.,
                        ),
                        NSSize::new(drawn_width, drawn_height),
                    );
                    // CoreGraphics 的 kCGImageAlphaPremultipliedLast = 1，kCGInterpolationHigh = 3。
                    let bitmap = OwnedCf::new(CGBitmapContextCreate(
                        ptr::null_mut(),
                        width,
                        height,
                        8,
                        0,
                        color_space.0,
                        1,
                    ))?;
                    CGContextSetInterpolationQuality(bitmap.0, 3);
                    CGContextDrawImage(bitmap.0, rect, decoded.0);
                    OwnedCf::new(CGBitmapContextCreateImage(bitmap.0))?
                };
                let delay = timings
                    .and_then(|(dictionary, unclamped, clamped)| {
                        let properties = properties
                            .objectForKey(&*dictionary)?
                            .downcast::<NSDictionary>()
                            .ok()?;
                        let seconds = properties
                            .objectForKey(&*unclamped)
                            .or_else(|| properties.objectForKey(&*clamped))?
                            .downcast::<NSNumber>()
                            .ok()?
                            .as_f64();
                        Duration::try_from_secs_f64(seconds).ok()
                    })
                    .unwrap_or(Duration::from_millis(100));
                if animated {
                    let seconds = NSNumber::new_f64(delay.as_secs_f64());
                    let gif =
                        NSDictionary::from_slices(&[&*kCGImagePropertyGIFDelayTime], &[&*seconds]);
                    let properties =
                        NSDictionary::from_slices(&[&*kCGImagePropertyGIFDictionary], &[&*gif]);
                    CGImageDestinationAddImage(
                        destination.0,
                        cropped.0,
                        ptr::from_ref(&*properties).cast(),
                    );
                } else {
                    CGImageDestinationAddImage(destination.0, cropped.0, ptr::null());
                }
                delays.push(delay);
                Some(())
            })?;
        }
        if !CGImageDestinationFinalize(destination.0) {
            return None;
        }
        let format = if animated {
            ImageFormat::Gif
        } else {
            ImageFormat::Png
        };
        let image = Image::from_bytes(format, output.to_vec())
            .to_image_data(svg_renderer)
            .ok()?;
        if image.frame_count() != frame_count {
            return None;
        }
        Some(Arc::new(Thumbnail::new(image, delays.into_iter())))
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn load_thumbnail(
    key: &ThumbnailKey,
    svg_renderer: SvgRenderer,
) -> Option<Arc<Thumbnail>> {
    let bytes = fs::read(&key.path).ok()?;
    let (_, mime_type) = format(&bytes, None)?;
    let image = Image::from_bytes(ImageFormat::from_mime_type(mime_type)?, bytes)
        .to_image_data(svg_renderer)
        .ok()?;
    let delays: Vec<_> = (0..image.frame_count())
        .map(|index| {
            let (numerator, denominator) = image.delay(index).numer_denom_ms();
            Duration::from_secs_f64(f64::from(numerator) / f64::from(denominator) / 1000.)
        })
        .collect();
    Some(Arc::new(Thumbnail::new(image, delays.into_iter())))
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn animated_thumbnail_shares_one_image_id_and_keeps_frame_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let key = ThumbnailKey {
        path: dir.path().join("animation.gif"),
        size: ThumbnailSize::Chat,
    };
    fs::write(&key.path, tests::animated_gif()).unwrap();
    let thumbnail = load_thumbnail(&key, SvgRenderer::new(Arc::new(()))).unwrap();
    let (image, first) = thumbnail.frame(false);
    assert_eq!(first, 0);
    assert_eq!(image.frame_count(), 25);
    assert_eq!(thumbnail.frame(true).0.id, image.id);
    assert_eq!(thumbnail.bytes, 25 * 240 * 180 * 4);
    assert_eq!(thumbnail.frame_ends[1], Duration::from_millis(200));
    for i in 0..25 {
        assert_eq!(
            &image.as_bytes(i).unwrap()[..4],
            if i % 2 == 0 {
                &[0, 0, 255, 255]
            } else {
                &[0, 255, 0, 255]
            }
        );
    }
}
