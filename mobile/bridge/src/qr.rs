#[cfg(target_os = "macos")]
pub(crate) fn encode(link: &str) -> Option<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};

    unsafe extern "C" {
        fn mobile_qr_png(link: *const u8, length: usize, output: *mut u8, capacity: usize)
            -> usize;
    }

    let mut png = vec![0; 256 * 1024];
    // 两个切片在同步调用期间有效，Core Image 包装层只写入容量以内的 PNG。
    let size = unsafe { mobile_qr_png(link.as_ptr(), link.len(), png.as_mut_ptr(), png.len()) };
    (size > 0).then(|| STANDARD.encode(&png[..size]))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn encode(_: &str) -> Option<String> {
    None
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn core_image_decodes_pairing_png() {
    use std::process::Command;
    let link = "tether://pair?relay=wss%3A%2F%2Frelay.example.com&host_id=mac-12345678901234567890123456789012&code=K7M94X&name=%E5%BC%80%E5%8F%91+Mac&access=a+b%3Fc";
    let png = encode(link).unwrap();
    assert!(png.starts_with("iVBORw0KGgo"));
    let decoded = Command::new("/usr/bin/swift")
        .args([
            "-e",
            r#"
        import CoreImage
        let image = CIImage(data: Data(base64Encoded: CommandLine.arguments[1])!)!
        let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: nil)!
        let feature = detector.features(in: image).first as? CIQRCodeFeature
        print(feature?.messageString ?? "")
    "#,
            &png,
        ])
        .output()
        .unwrap();
    assert!(
        decoded.status.success(),
        "{}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&decoded.stdout).trim(), link);
}
