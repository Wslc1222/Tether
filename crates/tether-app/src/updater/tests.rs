use super::*;
use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read, Write},
    net::TcpListener,
    thread,
};

fn manifest() -> Value {
    json!({"schemaVersion":1,"applicationId":"dev.tether.app","platform":"macos",
        "versionCode":2,"versionName":"1.1","fileSize":3,"sha256":"a".repeat(64),
        "downloadUrl":"https://example.org/pkg.zip","notes":"改进","publishedAt":"2026-12-01T00:00:00Z"})
}

#[test]
fn manifest_identity_limits_and_transport_policy() {
    let source = Url::parse("https://updates.example.com/update.json").unwrap();
    let parse = |m: &Value| transfer::parse(&serde_json::to_vec(m).unwrap(), &source);
    assert!(parse(&manifest()).is_ok());
    for (key, value) in [
        ("schemaVersion", json!(2)),
        ("applicationId", json!("other")),
        ("platform", json!("android")),
        ("versionCode", json!(0)),
        ("versionCode", json!(9_007_199_254_740_992u64)),
        ("versionCode", json!(1.5)),
        ("versionName", json!("a/b")),
        ("versionName", json!("a\\b")),
        ("versionName", json!("a\rb")),
        ("versionName", json!("界".repeat(81))),
        ("versionName", json!("  ")),
        ("fileSize", json!(0)),
        ("fileSize", json!(MAX_PACKAGE + 1)),
        ("sha256", json!("z".repeat(64))),
        ("notes", json!("界".repeat(8001))),
        ("downloadUrl", json!("http://localhost/a")),
        ("downloadUrl", json!("https://a:b@example.com")),
        ("downloadUrl", json!("https://example.com/#x")),
    ] {
        let mut m = manifest();
        m[key] = value;
        assert!(parse(&m).is_err(), "{key}");
    }
    for url in [
        "http://localhost:3456/",
        "http://[::1]/",
        "http://127.0.0.1/",
    ] {
        let source = transfer::url(url).unwrap();
        let mut m = manifest();
        m["downloadUrl"] = json!("http://localhost/pkg");
        assert!(transfer::parse(m.to_string().as_bytes(), &source).is_ok());
        m["downloadUrl"] = json!("http://other.invalid/pkg");
        assert!(transfer::parse(m.to_string().as_bytes(), &source).is_err());
    }
    for u in [
        "http://localhost.example",
        "http://127.1",
        "http://127.0.0.2",
        "http://10.0.0.1",
        "file:///tmp/x",
        "https://@example.org",
        "https://a#fragment",
        "https:///example.org",
        "/pkg",
    ] {
        assert!(transfer::url(u).is_err(), "{u}");
    }
}

#[test]
fn unconfigured_source_is_idle_until_manual_check_and_recovers_on_save() {
    let root = tempfile::tempdir().unwrap();
    let mut updater = Updater::load(root.path().join("config.json"));
    assert_eq!(updater.source(), DEFAULT_SOURCE);
    assert_eq!(updater.phase, Phase::Idle);
    assert!(updater.snapshot()["error_code"].is_null());
    if DEFAULT_SOURCE.is_none() {
        assert_eq!(updater.summary(), "未配置更新源");
        assert!(updater.begin(false).is_none());
        let state = updater.snapshot();
        assert_eq!(state["phase"], "idle");
        assert_eq!(state["source_kind"], "default");
        assert_eq!(state["error_code"], "invalid_source");
        assert!(updater.summary().contains("自定义更新源"));
    } else {
        assert!(updater.begin(false).is_some());
    }
    updater
        .configure(true, Some("https://example.com/custom"))
        .unwrap();
    let job = updater.begin(false).unwrap();
    assert_eq!(job.id.source_url.as_str(), "https://example.com/custom");
    assert!(updater.snapshot()["error_code"].is_null());
    updater.configure(true, None).unwrap();
    assert_eq!(updater.source(), DEFAULT_SOURCE);
    assert_eq!(updater.phase, Phase::Idle);
    assert!(!updater.snapshot().to_string().contains("https://"));
}

#[test]
fn changing_source_invalidates_pending_and_ready_artifacts() {
    let root = tempfile::tempdir().unwrap();
    let mut updater = Updater::load(root.path().join("config.json"));
    updater
        .configure(true, Some("https://updates.example.com/update.json"))
        .unwrap();
    let mut old = updater.begin(false).unwrap();
    updater
        .configure(false, Some("http://localhost:1234/secret"))
        .unwrap();
    assert_eq!(
        old.cancel.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    );
    updater.finish(&old.id, Ok(Outcome::Checked(None)));
    assert_eq!(updater.phase, Phase::Idle);
    let check = updater.begin(false).unwrap();
    let parsed = transfer::parse(manifest().to_string().as_bytes(), &check.id.source_url).unwrap();
    updater.finish(&check.id, Ok(Outcome::Checked(Some(Arc::new(parsed)))));
    let download = updater.begin(true).unwrap();
    assert!(updater.begin(false).is_none());
    updater.cancel();
    let current = updater.begin(true).unwrap();
    updater.finish(&download.id, Err(Error::Network));
    assert!(updater.active(&current.id));
    let dir = tempfile::tempdir_in(&root).unwrap();
    let path = dir.path().to_owned();
    updater.finish(
        &current.id,
        Ok(Outcome::Downloaded(Package { dir, team: None })),
    );
    assert!(!updater.can_install());
    assert_eq!(updater.phase, Phase::Ready);
    updater.configure(true, None).unwrap();
    assert!(!path.exists());
    assert!(updater.available.is_none() && updater.archive().is_none());
}

#[test]
fn mach_o_thin_and_fat_architectures() {
    let cpu = if cfg!(target_arch = "aarch64") {
        0x0100000cu32
    } else {
        0x01000007u32
    };
    let test = |bytes: &[u8]| package::supports_cpu(Cursor::new(bytes)).unwrap_or(false);
    let mut thin = vec![0xcf, 0xfa, 0xed, 0xfe];
    thin.extend(cpu.to_le_bytes());
    assert!(test(&thin));
    thin[4] = 1;
    assert!(!test(&thin));
    for (magic, width) in [(0xcafebabeu32, 20), (0xcafebabfu32, 32)] {
        let mut fat = vec![0; 8 + 2 * width];
        fat[..4].copy_from_slice(&magic.to_be_bytes());
        fat[7] = 2;
        assert!(!test(&fat));
        fat[8 + width..12 + width].copy_from_slice(&cpu.to_be_bytes());
        assert!(test(&fat));
        assert!(!test(&fat[..10]));
    }
    assert!(!test(b"#!/bin/sh"));
}

#[test]
fn archive_rejects_unsafe_entries_before_ditto() {
    use zip::{write::SimpleFileOptions, ZipWriter};
    for (path, link, ok) in [
        ("Tether.app/Contents/file", false, true),
        ("__MACOSX/._Tether.app", false, true),
        ("Tether.app/../x", false, false),
        ("/Tether.app/x", false, false),
        ("Other.app/x", false, false),
        ("Tether.app/link", true, false),
        ("Tether.app/a\\..\\b", false, false),
    ] {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut zip = ZipWriter::new(file.as_file());
        if link {
            zip.add_symlink(path, "/tmp", SimpleFileOptions::default())
                .unwrap();
        } else {
            zip.start_file(path, SimpleFileOptions::default()).unwrap();
        }
        zip.finish().unwrap();
        assert_eq!(package::preflight(file.path()).is_ok(), ok, "{path}");
    }
}

fn serve(headers: &str, body: Vec<u8>) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let header = format!("HTTP/1.1 {headers}\r\nConnection: close\r\n\r\n");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut req = [0; 4096];
        let n = stream.read(&mut req).unwrap();
        stream.write_all(header.as_bytes()).unwrap();
        let _ = stream.write_all(&body);
        String::from_utf8_lossy(&req[..n]).to_lowercase()
    });
    (url, handle)
}

#[test]
fn loopback_manifest_is_bounded_without_redirect_or_credentials() {
    let root = tempfile::tempdir().unwrap();
    let mut u = Updater::load(root.path().join("config.json"));
    u.local.code = 2;
    u.local.name = "1.0".into();
    for (headers, body, expected) in [
        (
            "302 Found\r\nLocation: /redirect",
            vec![],
            Some(Error::Network),
        ),
        ("200 OK", vec![b' '; 128 * 1024 + 1], Some(Error::Manifest)),
        ("200 OK", manifest().to_string().into_bytes(), None),
    ] {
        let (url, server) = serve(headers, body);
        u.configure(false, Some(&url)).unwrap();
        let job = u.begin(false).unwrap();
        let id = job.id.clone();
        let result = job.run(tokio::sync::mpsc::unbounded_channel().0);
        assert_eq!(result.as_ref().err().copied(), expected);
        u.finish(&id, result);
        if expected.is_none() {
            assert_eq!(u.phase, Phase::Current);
        }
        let request = server.join().unwrap();
        assert!(request.contains("user-agent: tether-macos/1.0 (2)"));
        assert!(!request.contains("authorization:") && !request.contains("cookie:"));
    }
}

#[tokio::test]
async fn bad_downloads_are_removed_before_unpacking() {
    let root = tempfile::tempdir().unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for (bytes, error) in [
        (b"ab".as_slice(), Error::Size),
        (b"abcd", Error::Size),
        (b"abd", Error::Digest),
        (b"abc", Error::Archive),
    ] {
        let (url, server) = serve("200 OK", bytes.to_vec());
        let mut m = manifest();
        m["downloadUrl"] = json!(url);
        m["sha256"] = json!(format!("{:x}", Sha256::digest(b"abc")));
        let m = transfer::parse(m.to_string().as_bytes(), &Url::parse(&url).unwrap()).unwrap();
        let local = Version {
            code: 1,
            name: "test".into(),
            bundle: None,
        };
        let result = transfer::download(
            &client,
            &m,
            &local,
            tokio::sync::mpsc::unbounded_channel().0,
            root.path(),
        )
        .await;
        assert_eq!(result.err(), Some(error));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        server.join().unwrap();
    }
}

#[cfg(target_os = "macos")]
#[test]
fn ditto_package_matches_the_manifest_and_requires_a_trusted_host() {
    use std::process::Command;
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("Tether.app");
    for path in [
        "Contents/MacOS/tether-app",
        "Contents/Resources/plugins/mobile-bridge/tether-mobile-bridge",
    ] {
        let file = app.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::copy("/usr/bin/true", file).unwrap();
    }
    let plist = app.join("Contents/Info.plist");
    fs::write(
        plist,
        r#"<?xml version="1.0" encoding="UTF-8"?>
    <plist version="1.0"><dict>
    <key>CFBundleIdentifier</key><string>dev.tether.app</string>
    <key>CFBundleExecutable</key><string>tether-app</string>
    <key>CFBundleVersion</key><string>2</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    </dict></plist>"#,
    )
    .unwrap();
    let zip = root.path().join("Tether.zip");
    assert!(Command::new("/usr/bin/ditto")
        .args(["-c", "-k", "--keepParent", "--sequesterRsrc"])
        .arg(&app)
        .arg(&zip)
        .status()
        .unwrap()
        .success());
    assert_eq!(package::check_bundle(&app, 3), Err(Error::Bundle));
    let local = Version {
        code: 1,
        name: "1.0".into(),
        bundle: Some(app),
    };
    assert_eq!(package::verify(&zip, 2, &local), Ok(None));
}
