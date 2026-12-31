use super::*;
use uuid::Uuid;

const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0,
    0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 248, 223, 193, 0, 0, 4, 17,
    1, 136, 113, 160, 56, 171, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[test]
fn identifies_supported_magic_and_rejects_misleading_extensions() {
    assert_eq!(format(PNG, Some("PNG")), Some(("png", "image/png")));
    assert_eq!(
        format(b"\xff\xd8\xff\xe0", Some("JPEG")),
        Some(("jpg", "image/jpeg"))
    );
    assert_eq!(
        format(b"RIFF\x00\x00\x00\x00WEBP", None),
        Some(("webp", "image/webp"))
    );
    for gif in [b"GIF87a", b"GIF89a"] {
        assert_eq!(format(gif, Some("gif")), Some(("gif", "image/gif")));
    }
    assert_eq!(format(PNG, Some("tmp")), Some(("png", "image/png")));
    assert_eq!(format(PNG, Some("jpg")), None);
    assert_eq!(format("普通文本".as_bytes(), Some("png")), None);
    assert_eq!(format(b"RIFF\x00\x00\x00\x00WAVE", Some("webp")), None);
}

#[test]
fn persists_a_normalized_copy_and_rejects_invalid_and_oversized_sources() {
    let directory = tempfile::tempdir().unwrap();
    let storage = TetherRuntime::new(tether_core::SqliteStore::open_in_memory().unwrap()).unwrap();
    let original = directory.path().join("截图.PNG");
    fs::write(&original, PNG).unwrap();
    let attachment = AttachmentSource::File(original.clone())
        .save(&storage)
        .unwrap();
    fs::remove_file(&original).unwrap();
    assert_eq!(fs::read(&attachment.path).unwrap(), PNG);
    let run = attachment.path.parent().unwrap();
    assert_eq!(run.parent().unwrap().file_name().unwrap(), "drafts");
    assert_eq!(attachment.path.extension().unwrap(), "png");
    assert!(Uuid::parse_str(attachment.path.file_stem().unwrap().to_str().unwrap()).is_ok());
    assert_eq!(attachment.name.as_deref(), Some("截图.PNG"));
    assert_eq!(attachment.mime_type, "image/png");

    fs::write(&original, b"invalid").unwrap();
    assert!(AttachmentSource::File(original.clone())
        .save(&storage)
        .is_err());
    let oversized = fs::OpenOptions::new().write(true).open(&original).unwrap();
    oversized.set_len(MAX_BYTES as u64 + 1).unwrap();
    assert!(AttachmentSource::File(original)
        .save(&storage)
        .unwrap_err()
        .to_string()
        .contains("20 MiB"));
    assert!(AttachmentSource::Bytes(vec![0; MAX_BYTES + 1])
        .save(&storage)
        .unwrap_err()
        .to_string()
        .contains("20 MiB"));
    let path = attachment.path.clone();
    drop(attachment);
    assert!(!path.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn normalizes_native_tiff_clipboard_data_to_png() {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_foundation::{NSData, NSDictionary};

    let runtime = TetherRuntime::new(tether_core::SqliteStore::open_in_memory().unwrap()).unwrap();
    let original = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(PNG)).unwrap();
    let tiff = unsafe {
        original
            .representationUsingType_properties(NSBitmapImageFileType::TIFF, &NSDictionary::new())
    }
    .unwrap();
    let attachment = AttachmentSource::Bitmap(tiff.to_vec())
        .save(&runtime)
        .unwrap();
    assert_eq!(attachment.mime_type, "image/png");
    assert_eq!(
        format(&fs::read(&attachment.path).unwrap(), None),
        Some(("png", "image/png"))
    );
}

#[cfg(target_os = "macos")]
pub(crate) fn animated_gif() -> Vec<u8> {
    let mut gif = b"GIF89a\x40\x01\xf0\x00\x80\x00\x00\xff\x00\x00\x00\xff\x00".to_vec();
    for frame in 0..25 {
        let delay = if frame % 2 == 0 { 4 } else { 16 };
        gif.extend([0x21, 0xf9, 4, 4, delay, 0, 0, 0]);
        gif.extend([0x2c, 0, 0, 0, 0, 0x40, 0x01, 0xf0, 0, 0, 2]);
        // 每四个像素用三字节编码。每个像素前重置 GIF LZW 字典。
        let pixel = 4 | ((frame % 2) << 3);
        let four = (pixel | (pixel << 6) | (pixel << 12) | (pixel << 18)) as u32;
        let bytes = four.to_le_bytes();
        let (blocks, remainder) = (320usize * 240 * 3 / 4 / 252, 320usize * 240 * 3 / 4 % 252);
        for len in std::iter::repeat_n(252, blocks).chain([remainder]) {
            if len != 0 {
                gif.push(len as u8);
                for _ in 0..len / 3 {
                    gif.extend(&bytes[..3]);
                }
            }
        }
        gif.extend([1, 5, 0]);
    }
    gif.push(0x3b);
    gif
}

#[cfg(target_os = "macos")]
#[test]
fn gif_frames_are_cropped_with_delays_and_visible_images_are_never_evicted() {
    let dir = tempfile::tempdir().unwrap();
    let key = |index| ThumbnailKey {
        path: dir.path().join(format!("{index}.gif")),
        size: ThumbnailSize::Chat,
    };
    fs::write(&key(0).path, animated_gif()).unwrap();
    let renderer = SvgRenderer::new(Arc::new(()));
    let image = load_thumbnail(&key(0), renderer).unwrap();
    let (render_image, first_index) = image.frame(false);
    assert_eq!(first_index, 0);
    assert_eq!(render_image.frame_count(), 25);
    assert_eq!(image.frame(true).0.id, render_image.id);
    assert_eq!(image.bytes, 240 * 180 * 4 * 25);
    assert_eq!(image.frame_ends[0], Duration::from_millis(40));
    assert_eq!(image.frame_ends[1], Duration::from_millis(200));
    for i in 0..render_image.frame_count() {
        assert_eq!(
            render_image.size(i),
            gpui_kit::size(240u32.into(), 180u32.into())
        );
        assert_eq!(
            &render_image.as_bytes(i).unwrap()[..4],
            if i % 2 == 0 {
                &[0, 0, 255, 255]
            } else {
                &[0, 255, 0, 255]
            }
        );
    }

    let mut cache = ThumbnailCache::default();
    let now = Instant::now();
    // 即便可见图片自身超过离屏预算，也不允许异步插入时淘汰它们。
    for index in 0..8 {
        assert!(cache.request(&key(index), now));
        assert!(!cache.request(&key(index), now));
        assert!(cache.finish_frame().is_empty());
        assert!(cache
            .insert(key(index), Some(image.clone()), now)
            .is_empty());
        for existing in 0..=index {
            assert!(cache.image(&key(existing)).is_some());
            assert!(!cache.request(&key(existing), now));
        }
    }
    assert!(8 * image.bytes > THUMBNAIL_BYTES);
    assert!(cache.finish_frame().is_empty());

    for first_visible in [1, 2] {
        for index in first_visible..8 {
            assert!(!cache.request(&key(index), now));
        }
        assert!(cache.finish_frame().is_empty());
    }
    for index in 8..14 {
        cache.insert(key(index), Some(image.clone()), now);
    }
    assert!(cache.image(&key(0)).is_none());
    assert!(cache.image(&key(1)).is_some());
    for index in 2..8 {
        assert!(cache.image(&key(index)).is_some());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn extreme_aspect_ratios_keep_cover_resolution_and_center_detail() {
    let runtime = TetherRuntime::new(tether_core::SqliteStore::open_in_memory().unwrap()).unwrap();
    let renderer = SvgRenderer::new(Arc::new(()));
    for (width, height) in [(1920u32, 240u32), (240, 1920)] {
        let mut bitmap = vec![0; 54 + width as usize * height as usize * 4];
        bitmap[0..2].copy_from_slice(b"BM");
        let len = bitmap.len() as u32;
        bitmap[2..6].copy_from_slice(&len.to_le_bytes());
        bitmap[10..14].copy_from_slice(&54u32.to_le_bytes());
        bitmap[14..18].copy_from_slice(&40u32.to_le_bytes());
        bitmap[18..22].copy_from_slice(&width.to_le_bytes());
        bitmap[22..26].copy_from_slice(&height.to_le_bytes());
        bitmap[26..28].copy_from_slice(&1u16.to_le_bytes());
        bitmap[28..30].copy_from_slice(&32u16.to_le_bytes());
        for (index, pixel) in bitmap[54..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (index as u32 % width, index as u32 / width);
            let position = if width > height { x } else { y };
            pixel.copy_from_slice(if (770..1150).contains(&position) {
                if position % 2 == 0 {
                    &[0, 0, 255, 255]
                } else {
                    &[0, 255, 0, 255]
                }
            } else {
                &[255, 0, 0, 255]
            });
        }
        let original = AttachmentSource::Bitmap(bitmap).save(&runtime).unwrap();
        for target in [ThumbnailSize::Chat, ThumbnailSize::Composer] {
            let key = ThumbnailKey {
                path: original.path.clone(),
                size: target,
            };
            let image = load_thumbnail(&key, renderer.clone()).unwrap();
            let (w, h) = target.pixels();
            let (frame, index) = image.frame(false);
            assert_eq!(frame.size(index), gpui_kit::size(w.into(), h.into()));
            if target == ThumbnailSize::Chat {
                let pixels = frame.as_bytes(index).unwrap();
                let stride = if width > height { 4 } else { w * 4 };
                assert_ne!(&pixels[..4], &pixels[stride..stride + 4]);
                assert!(pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| pixel[0] == 0 && pixel[3] == 255));
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_restored_attachment_retries_after_the_failure_ttl() {
    let dir = tempfile::tempdir().unwrap();
    let key = ThumbnailKey {
        path: dir.path().join("restored.png"),
        size: ThumbnailSize::Chat,
    };
    let renderer = SvgRenderer::new(Arc::new(()));
    let now = Instant::now();
    let mut cache = ThumbnailCache::default();
    assert!(cache.request(&key, now));
    assert!(cache.finish_frame().is_empty());
    let missing = load_thumbnail(&key, renderer.clone());
    assert!(missing.is_none());
    cache.insert(key.clone(), missing, now);
    assert!(cache.failed(&key));
    assert!(!cache.request(&key, now));
    fs::write(&key.path, PNG).unwrap();
    assert!(!cache.request(&key, now + THUMBNAIL_RETRY / 2));
    let retry = now + THUMBNAIL_RETRY;
    assert!(cache.request(&key, retry));
    let thumbnail = load_thumbnail(&key, renderer).unwrap();
    cache.insert(key.clone(), Some(thumbnail), retry);
    assert!(!cache.failed(&key));
    assert!(cache.image(&key).is_some());
}
