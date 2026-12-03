use gpui_kit::{App, ClipboardEntry, ImageFormat, PathPromptOptions};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tether_core::ImageAttachment;
use uuid::Uuid;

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
    sources: Vec<AttachmentSource>,
    remaining: usize,
) -> (Vec<ImageAttachment>, Option<String>) {
    let mut images = Vec::new();
    let mut warning = None;
    let directory = match directory() {
        Ok(directory) => directory,
        Err(error) => return (images, Some(error.to_string())),
    };
    for source in sources {
        if images.len() == remaining {
            warning.get_or_insert("每条消息最多添加 6 张图片".into());
            break;
        }
        match source.save(&directory) {
            Ok(image) => images.push(image),
            Err(error) => {
                warning.get_or_insert(error.to_string());
            }
        }
    }
    (images, warning)
}

pub(crate) fn directory() -> io::Result<PathBuf> {
    if let Some(database) = env::var_os("TETHER_DB_PATH").filter(|path| !path.is_empty()) {
        let database = std::path::absolute(database)?;
        if let Some(parent) = database.parent() {
            return Ok(parent.join("attachments"));
        }
    }
    env::home_dir()
        .map(|home| home.join("Library/Application Support/Tether/attachments"))
        .ok_or_else(|| io::Error::other("无法确定 Tether 附件目录"))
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
    pub(crate) fn save(self, directory: &Path) -> io::Result<ImageAttachment> {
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
        let (extension, mime_type) = format(&bytes, extension)
            .ok_or_else(|| io::Error::other("请选择有效的 PNG、JPEG、WebP 或 GIF 图片"))?;
        fs::create_dir_all(directory)?;
        let path = directory.join(format!("{}.{extension}", Uuid::new_v4()));
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        if let Err(error) = output.write_all(&bytes) {
            drop(output);
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        Ok(ImageAttachment {
            path,
            mime_type: mime_type.into(),
            name,
        })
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
mod tests;
