use super::{positive, Error, Version, APP_ID};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
};

// zip 按名称建索引，会合并重名项。先限制目录记录数，再核对实际条目数。
// 分发包上限远低于 ZIP64，拒绝分卷和 ZIP64 计数占位符。
pub(super) fn preflight(path: &Path) -> Result<(), Error> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let tail_len = len.min(22 + u16::MAX as u64);
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = vec![0; tail_len as usize];
    file.read_exact(&mut tail)?;
    let offset = tail
        .windows(4)
        .rposition(|b| b == b"PK\x05\x06")
        .ok_or(Error::Archive)?;
    let end = tail.get(offset..offset + 22).ok_or(Error::Archive)?;
    let count = u16::from_le_bytes([end[10], end[11]]) as usize;
    if !(1..=10_000).contains(&count) || end[4..8] != [0; 4] || end[8..10] != end[10..12] {
        return Err(Error::Archive);
    }
    file.rewind()?;
    let mut reader = file.try_clone()?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| Error::Archive)?;
    if archive.len() != count {
        return Err(Error::Archive);
    }
    let mut total = 0u64;
    for index in 0..count {
        let entry = archive.by_index_raw(index).map_err(|_| Error::Archive)?;
        let name = entry.name();
        if !(name.starts_with("Tether.app/") || name.starts_with("__MACOSX/"))
            || name.contains(['\\', '\0', ':'])
            || name.split('/').any(|p| p == "..")
            || entry.enclosed_name().is_none()
            || entry.is_symlink()
            || entry.unix_mode().is_some_and(|mode| {
                mode & 0o170000 != if entry.is_dir() { 0o040000 } else { 0o100000 }
            })
        {
            return Err(Error::Archive);
        }
        total = total
            .checked_add(entry.size())
            .filter(|n| *n <= 1024 * 1024 * 1024)
            .ok_or(Error::Archive)?;
        // ditto 也会读取本地头，不能只信任中央目录的文件名。
        reader.seek(SeekFrom::Start(entry.header_start()))?;
        let mut header = [0; 30];
        reader.read_exact(&mut header)?;
        let mut local = vec![0; u16::from_le_bytes([header[26], header[27]]) as usize];
        reader.read_exact(&mut local)?;
        if &header[..4] != b"PK\x03\x04" || local != name.as_bytes() || entry.name_raw() != local {
            return Err(Error::Archive);
        }
    }
    Ok(())
}

const CPU: u32 = if cfg!(target_arch = "aarch64") {
    0x0100_000c
} else {
    0x0100_0007
};

pub(super) fn supports_cpu(mut reader: impl Read + Seek) -> io::Result<bool> {
    let mut header = [0; 8];
    reader.read_exact(&mut header)?;
    let magic = u32::from_be_bytes(header[..4].try_into().unwrap());
    let little = matches!(magic, 0xcffaedfe | 0xbebafeca | 0xbfbafeca);
    let word = |bytes: &[u8]| {
        let b = bytes[..4].try_into().unwrap();
        if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let count = word(&header[4..]);
    let stride = match magic {
        0xfeedfacf | 0xcffaedfe => return Ok(count == CPU),
        0xcafebabe | 0xbebafeca => 20,
        0xcafebabf | 0xbfbafeca => 32,
        _ => return Ok(false),
    };
    if count > 64 {
        return Ok(false);
    }
    let mut arch = [0; 32];
    for _ in 0..count {
        reader.read_exact(&mut arch[..stride])?;
        if word(&arch) == CPU {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn verify_signature(app: &Path, team: &str) -> Result<(), Error> {
    let requirement = format!(
        r#"-R=identifier "{APP_ID}" and anchor apple generic and certificate leaf[subject.OU] = "{team}""#
    );
    Command::new("/usr/bin/codesign")
        // -R 的参数缺少前导 = 时，codesign 会把表达式解释为文件名。
        .args(["--verify", "--deep", "--strict", &requirement])
        .arg(app)
        .output()
        .ok()
        .filter(|r| r.status.success())
        .map(|_| ())
        .ok_or(Error::Signature)
}

pub(super) fn trusted_team(app: &Path) -> Option<String> {
    let output = Command::new("/usr/bin/codesign")
        .args(["-d", "--verbose=4"])
        .arg(app)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let details = String::from_utf8_lossy(&output.stderr);
    let team = details
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))?;
    if team.len() != 10
        || !team
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        || details.contains("Signature=adhoc")
    {
        return None;
    }
    verify_signature(app, team).ok()?;
    Some(team.to_owned())
}

fn os_version(s: &str) -> Option<[u32; 3]> {
    let mut numbers = [0; 3];
    for (i, n) in s.trim().split('.').enumerate() {
        *numbers.get_mut(i)? = n.parse().ok()?;
    }
    Some(numbers)
}

pub(super) fn check_bundle(app: &Path, code: u64) -> Result<(), Error> {
    let contents = app.join("Contents");
    let result = Command::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(contents.join("Info.plist"))
        .output()?;
    let info: serde_json::Value =
        serde_json::from_slice(&result.stdout).map_err(|_| Error::Bundle)?;
    if !result.status.success()
        || info["CFBundleIdentifier"] != APP_ID
        || info["CFBundleExecutable"] != "tether-app"
        || info["CFBundleVersion"].as_str().and_then(positive) != Some(code)
    {
        return Err(Error::Bundle);
    }
    let min = info["LSMinimumSystemVersion"]
        .as_str()
        .and_then(os_version)
        .ok_or(Error::System)?;
    let system = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()?;
    if !system.status.success()
        || os_version(&String::from_utf8_lossy(&system.stdout)).ok_or(Error::System)? < min
    {
        return Err(Error::System);
    }
    for path in [
        "MacOS/tether-app",
        "Resources/plugins/mobile-bridge/tether-mobile-bridge",
    ] {
        let binary = contents.join(path);
        let meta = binary.symlink_metadata().map_err(|_| Error::Architecture)?;
        if !meta.is_file()
            || meta.permissions().mode() & 0o111 == 0
            || !supports_cpu(File::open(binary)?).unwrap_or(false)
        {
            return Err(Error::Architecture);
        }
    }
    Ok(())
}

pub(super) fn verify(zip: &Path, code: u64, local: &Version) -> Result<Option<String>, Error> {
    if code <= local.code {
        return Err(Error::Bundle);
    }
    preflight(zip)?;
    let dest = zip.parent().unwrap().join("unpacked");
    fs::create_dir(&dest)?;
    if !Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(zip)
        .arg(&dest)
        .output()?
        .status
        .success()
    {
        return Err(Error::Archive);
    }
    let app = dest.join("Tether.app");
    for item in fs::read_dir(&dest)? {
        let item = item?;
        if !item.file_type()?.is_dir() || !(item.path() == app || item.file_name() == "__MACOSX") {
            return Err(Error::Archive);
        }
    }
    check_bundle(&app, code)?;
    let team = local.bundle.as_deref().and_then(trusted_team);
    if let Some(id) = &team {
        verify_signature(&app, id)?;
    }
    Ok(team)
}
