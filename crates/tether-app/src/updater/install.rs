//! 以当前已签名的宿主二进制作为一次性助手。只接收 PID、更新编号和构建号，
//! 目标与暂存位置始终由自身所在的应用束推导。
use super::{cache, package, Error, Version};
use std::{
    env,
    ffi::CString,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const HELPER: &str = "--tether-install-update";
const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

fn writable(parent: &Path) -> Result<(), Error> {
    if parent
        .components()
        .any(|p| p.as_os_str() == "AppTranslocation")
    {
        return Err(Error::Install);
    }
    let path = CString::new(parent.as_os_str().as_bytes()).map_err(|_| Error::Install)?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: path 为 NUL 结尾的路径，statfs 成功后才读取输出结构。
    unsafe {
        if libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) != 0
            || libc::statfs(path.as_ptr(), stat.as_mut_ptr()) != 0
            || stat.assume_init().f_flags & libc::MNT_RDONLY as u32 != 0
        {
            return Err(Error::Install);
        }
    }
    Ok(())
}

pub(super) fn stage_and_launch(
    target: &Path,
    dir: &Path,
    team: &str,
    code: u64,
) -> Result<(), Error> {
    let parent = target.parent().ok_or(Error::Install)?;
    writable(parent)?;
    let id = Uuid::new_v4();
    let stage = parent.join(format!(".Tether.update-{id}.app"));
    fs::create_dir(&stage).map_err(|_| Error::Install)?;
    let result = (|| {
        if !Command::new("/usr/bin/ditto")
            .arg(dir.join("unpacked/Tether.app"))
            .arg(&stage)
            .output()?
            .status
            .success()
        {
            return Err(Error::Install);
        }
        package::check_bundle(&stage, code)?;
        package::verify_signature(&stage, team)?;
        let logs = cache().join("logs");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&logs)?;
        let log = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(logs.join(format!("{id}.log")))?;
        let mut helper = Command::new(env::current_exe()?)
            .arg(HELPER)
            .arg(process::id().to_string())
            .arg(id.to_string())
            .arg(code.to_string())
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .map_err(|_| Error::Install)?;
        let mut ready = [0];
        if helper
            .stdout
            .take()
            .unwrap()
            .read_exact(&mut ready)
            .is_err()
            || ready != [1]
        {
            let _ = helper.wait();
            return Err(Error::Install);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(stage);
    }
    result
}

fn swap(a: &Path, b: &Path) -> io::Result<()> {
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: 两个字符串在系统调用期间均有效。RENAME_SWAP 在同卷上原子交换目录。
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn launch(target: &Path) -> bool {
    let _ = Command::new(LSREGISTER).arg("-f").arg(target).output();
    Command::new("/usr/bin/open")
        .arg("-n")
        .arg(target)
        .status()
        .is_ok_and(|s| s.success())
}

fn running(executable: &Path) -> Vec<i32> {
    let mut path = [0u8; 4096];
    // SAFETY: 两个 API 的缓冲区长度都以字节计，返回值分别为进程数和路径字节数。
    unsafe {
        let count = libc::proc_listallpids(std::ptr::null_mut(), 0).max(0) as usize;
        let mut pids = vec![0i32; count + 64];
        let n = libc::proc_listallpids(
            pids.as_mut_ptr().cast(),
            std::mem::size_of_val(&*pids) as i32,
        );
        pids.truncate(n.max(0) as usize);
        pids.retain(|&pid| {
            if pid == process::id() as i32 {
                return false;
            }
            let len = libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32);
            len > 0 && path[..len as usize] == *executable.as_os_str().as_bytes()
        });
        pids
    }
}

fn relaunch(target: &Path) -> bool {
    let exe = target
        .canonicalize()
        .unwrap_or_else(|_| target.to_owned())
        .join("Contents/MacOS/tether-app");
    let previous = running(&exe);
    if !launch(target) {
        return false;
    }
    let start = Instant::now();
    let mut seen = None;
    while start.elapsed() < Duration::from_secs(15) {
        thread::sleep(Duration::from_millis(250));
        let current = running(&exe);
        if let Some((pid, at)) = seen {
            if !current.contains(&pid) {
                return false;
            }
            if Instant::now().duration_since(at) >= Duration::from_secs(5) {
                return true;
            }
        } else if let Some(pid) = current.into_iter().find(|pid| !previous.contains(pid)) {
            seen = Some((pid, Instant::now()));
        }
    }
    false
}

fn replace(target: PathBuf, old: i32, id: Uuid, code: u64) -> Result<(), Error> {
    let parent = target.parent().ok_or(Error::Install)?;
    let stage = parent.join(format!(".Tether.update-{id}.app"));
    let backup = parent.join(format!(".Tether.backup-{id}.app"));
    let team = package::trusted_team(&target).ok_or(Error::Signature)?;
    let mut out = io::stdout().lock();
    out.write_all(&[1])?;
    out.flush()?;
    let start = Instant::now();
    // SAFETY: 信号 0 仅探测父进程是否还存在。
    while unsafe { libc::kill(old, 0) } == 0 {
        if start.elapsed() >= Duration::from_secs(30) {
            let _ = fs::remove_dir_all(&stage);
            eprintln!("等待旧进程退出超时，已放弃安装");
            return Err(Error::Install);
        }
        thread::sleep(Duration::from_millis(100));
    }
    let result = package::check_bundle(&stage, code)
        .and_then(|_| package::verify_signature(&stage, &team))
        .and_then(|_| swap(&target, &stage).map_err(|_| Error::Install));
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&stage);
        launch(&target);
        return Err(error);
    }
    if fs::rename(&stage, &backup).is_err() {
        swap(&target, &stage)?;
        launch(&target);
        return Err(Error::Install);
    }
    if !relaunch(&target) {
        eprintln!("新版启动失败，正在恢复旧版");
        swap(&target, &backup)?;
        launch(&target);
        return Err(Error::Install);
    }
    // 新版已经启动并稳定运行，本次保留备份，供下次成功启动时清理。
    fs::write(cache().join("installed"), id.to_string())?;
    Ok(())
}

pub(crate) fn run_helper() -> bool {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(HELPER.as_ref()) {
        return false;
    }
    let parsed = (|| {
        let old = args.next()?.to_str()?.parse::<i32>().ok()?;
        let id = args.next()?.to_str()?.parse::<Uuid>().ok()?;
        let code = args.next()?.to_str()?.parse::<u64>().ok()?;
        let version = Version::current();
        // SAFETY: getppid 无参数且仅返回当前父进程号。
        if old <= 1 || old != unsafe { libc::getppid() } || code <= version.code {
            return None;
        }
        Some((version.bundle?, old, id, code))
    })();
    if let Some((target, old, id, code)) = parsed {
        if let Err(error) = replace(target, old, id, code) {
            eprintln!("更新失败：{}", error.message());
        }
    }
    true
}

pub(super) fn cleanup_backup(target: &Path) {
    let marker = cache().join("installed");
    if let Some(id) = fs::read_to_string(&marker)
        .ok()
        .and_then(|s| s.parse::<Uuid>().ok())
    {
        let backup = target.with_file_name(format!(".Tether.backup-{id}.app"));
        if fs::remove_dir_all(backup).is_ok() {
            let _ = fs::remove_file(marker);
        }
    }
}

#[test]
fn atomic_swap_preserves_both_bundles_for_rollback() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("Tether.app");
    let stage = root.path().join(".Tether.update.app");
    let backup = root.path().join(".Tether.backup.app");
    for (dir, version) in [(&target, "old"), (&stage, "new")] {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("version"), version).unwrap();
    }
    writable(root.path()).unwrap();
    swap(&target, &stage).unwrap();
    fs::rename(&stage, &backup).unwrap();
    assert_eq!(fs::read_to_string(target.join("version")).unwrap(), "new");
    swap(&target, &backup).unwrap();
    assert_eq!(fs::read_to_string(target.join("version")).unwrap(), "old");
    assert_eq!(fs::read_to_string(backup.join("version")).unwrap(), "new");
}
