use super::*;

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
    let storage = directory.path().join("attachments");
    let original = directory.path().join("截图.PNG");
    fs::write(&original, PNG).unwrap();
    let attachment = AttachmentSource::File(original.clone())
        .save(&storage)
        .unwrap();
    fs::remove_file(&original).unwrap();
    assert_eq!(fs::read(&attachment.path).unwrap(), PNG);
    assert_eq!(attachment.path.parent(), Some(storage.as_path()));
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
    assert_eq!(fs::read_dir(storage).unwrap().count(), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn normalizes_native_tiff_clipboard_data_to_png() {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_foundation::{NSData, NSDictionary};

    let directory = tempfile::tempdir().unwrap();
    let original = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(PNG)).unwrap();
    let tiff = unsafe {
        original
            .representationUsingType_properties(NSBitmapImageFileType::TIFF, &NSDictionary::new())
    }
    .unwrap();
    let attachment = AttachmentSource::Bitmap(tiff.to_vec())
        .save(directory.path())
        .unwrap();
    assert_eq!(attachment.mime_type, "image/png");
    assert_eq!(
        format(&fs::read(&attachment.path).unwrap(), None),
        Some(("png", "image/png"))
    );
}
