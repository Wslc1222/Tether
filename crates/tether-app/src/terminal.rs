#[cfg(any(target_os = "macos", test))]
fn script_arguments(command: &str) -> [&str; 4] {
    // 核心已处理 shell 转义。把命令作为 argv 传递，AppleScript 无需再解析字符串字面量。
    [
        "-e",
        r#"on run argv
    set sessionCommand to item 1 of argv
    tell application id "com.apple.Terminal"
        do script sessionCommand
        activate
    end tell
end run"#,
        "--",
        command,
    ]
}

#[cfg(target_os = "macos")]
pub(crate) fn open(command: &str) -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/osascript")
        .args(script_arguments(command))
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    if detail.is_empty() {
        return Err(format!("osascript 退出状态：{}", output.status));
    }
    Err(detail.into())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn open(_: &str) -> Result<(), String> {
    Err("系统终端接管仅支持 macOS".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_passes_shell_command_as_one_argument_without_interpolating_it() {
        let plain = script_arguments("cd '/tmp' && worker resume 'thread'");
        for command in [
            "cd '/含 空格/a'\\''b' && worker resume 'id\"\\\\$()'",
            "cd '/项目\n子目录' && worker resume 'thread\r\t终端'",
            "-e \"end tell\"",
        ] {
            let args = script_arguments(command);
            assert_eq!(&args[..3], &plain[..3]);
            assert_eq!(args[2], "--");
            assert_eq!(args[3], command);
        }
        assert!(plain[1].contains("set sessionCommand to item 1 of argv"));
        assert!(plain[1].contains("do script sessionCommand"));
    }
}
