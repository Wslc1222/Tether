use super::binary_path;
use crate::{
    process::CliProcess, proxy::child_proxy_environment, storage::now_ms, AccountLimit,
    AccountState, CancellationToken, RunnerAccountInfo,
};
use serde_json::Value;
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const ACCOUNT_PROBE_TIMEOUT: Duration = Duration::from_secs(45);
const MINUTES_PER_HOUR: u64 = 60;
const MINUTES_PER_DAY: u64 = 24 * MINUTES_PER_HOUR;
const MINUTES_PER_WEEK: u64 = 7 * MINUTES_PER_DAY;

enum ProbeError {
    Spawn,
    Timeout,
}

pub(super) fn probe() -> RunnerAccountInfo {
    let Some(binary) = binary_path() else {
        return error_info("未检测到 Antigravity CLI");
    };
    probe_with_binary(&binary, ACCOUNT_PROBE_TIMEOUT)
}

pub(super) fn probe_with_binary(binary: &Path, timeout: Duration) -> RunnerAccountInfo {
    let mut command = Command::new(binary);
    command
        .envs(child_proxy_environment())
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .args(["-p", "/usage", "--output-format", "json"]);

    match run_probe(command, timeout) {
        Ok((output, success)) => {
            if let Some(info) = parse_usage_output(&output) {
                return info;
            }
            let text = String::from_utf8_lossy(&output);
            if looks_signed_out(&text) {
                return signed_out_info();
            }
            if success {
                error_info("Antigravity 未返回额度数据")
            } else {
                error_info("获取 Antigravity 额度失败")
            }
        }
        Err(ProbeError::Timeout) => error_info("获取 Antigravity 额度超时"),
        Err(ProbeError::Spawn) => error_info("无法启动 Antigravity CLI"),
    }
}

fn run_probe(command: Command, timeout: Duration) -> Result<(Vec<u8>, bool), ProbeError> {
    let start = Instant::now();
    let cancellation = CancellationToken::default();
    let mut process = CliProcess::spawn(command, &cancellation, Duration::ZERO)
        .ok()
        .flatten()
        .ok_or(ProbeError::Spawn)?;
    let mut stdout = process.stdout.take().ok_or(ProbeError::Spawn)?;
    let (send, receive) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            let mut output = Vec::new();
            let result = stdout.read_to_end(&mut output).map(|_| output);
            let _ = send.send(result);
        })
        .map_err(|_| ProbeError::Spawn)?;

    let output = match receive.recv_timeout(timeout.saturating_sub(start.elapsed())) {
        Ok(Ok(output)) => output,
        Ok(Err(_)) => return Err(ProbeError::Spawn),
        Err(mpsc::RecvTimeoutError::Timeout) => return Err(ProbeError::Timeout),
        Err(mpsc::RecvTimeoutError::Disconnected) => return Err(ProbeError::Spawn),
    };
    let status = process
        .wait_for_exit(timeout.saturating_sub(start.elapsed()))
        .map_err(|_| ProbeError::Spawn)?
        .ok_or(ProbeError::Timeout)?;
    Ok((output, status.success()))
}

pub(super) fn parse_usage_output(output: &[u8]) -> Option<RunnerAccountInfo> {
    let starts = std::iter::once(0).chain(
        output
            .iter()
            .enumerate()
            .filter_map(|(index, byte)| (*byte == b'\n').then_some(index + 1)),
    );
    let mut error_fallback = None;
    for start in starts {
        let Some(Ok(result)) = serde_json::Deserializer::from_slice(&output[start..])
            .into_iter::<Value>()
            .next()
        else {
            continue;
        };
        if let Some(limits) = parse_structured_groups(&result) {
            return Some(ok_info(limits));
        }
        if let Some(limits) = parse_response_table(&result) {
            return Some(ok_info(limits));
        }
        if let Some(status) = result["status"].as_str() {
            if !status.eq_ignore_ascii_case("SUCCESS") {
                let detail = result["error"]
                    .as_str()
                    .or_else(|| result["message"].as_str())
                    .or_else(|| result["response"].as_str())
                    .unwrap_or(status);
                error_fallback = Some(if looks_signed_out(detail) {
                    signed_out_info()
                } else {
                    error_info("获取 Antigravity 额度失败")
                });
            }
        }
    }
    error_fallback
}

struct ParsedBucket {
    id: String,
    window: Option<String>,
    name: Option<String>,
    remaining_fraction: f64,
    resets_at_ms: Option<i64>,
}

fn parse_structured_groups(result: &Value) -> Option<Vec<AccountLimit>> {
    let groups = result.pointer("/command/data/groups")?.as_array()?;
    let mut parsed_groups = Vec::new();
    for (group_index, group) in groups.iter().enumerate() {
        let group_name = group["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("Antigravity");
        let Some(buckets) = group["buckets"].as_array() else {
            continue;
        };
        let mut parsed_buckets = Vec::new();
        for (bucket_index, bucket) in buckets.iter().enumerate() {
            let Some(remaining_fraction) = bucket["remaining_fraction"].as_f64() else {
                continue;
            };
            if !remaining_fraction.is_finite() {
                continue;
            }
            let id = bucket["id"]
                .as_str()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("group-{group_index}-bucket-{bucket_index}"));
            let resets_at_ms = bucket["reset_time"]
                .as_str()
                .and_then(parse_rfc3339_utc_ms)
                .filter(|&ms| ms > 0);
            parsed_buckets.push(ParsedBucket {
                id,
                window: bucket["window"].as_str().map(str::to_owned),
                name: bucket["name"].as_str().map(str::to_owned),
                remaining_fraction: remaining_fraction.clamp(0.0, 1.0),
                resets_at_ms,
            });
        }
        if !parsed_buckets.is_empty() {
            parsed_groups.push((group_name.to_owned(), parsed_buckets));
        }
    }
    build_limits(parsed_groups)
}

fn parse_response_table(result: &Value) -> Option<Vec<AccountLimit>> {
    let response = result["response"].as_str()?;
    let mut groups: Vec<(String, Vec<ParsedBucket>)> = Vec::new();
    for (index, line) in response.lines().enumerate() {
        let columns: Vec<_> = line.split('\t').map(str::trim).collect();
        if columns.len() < 3 {
            continue;
        }
        let group_name = columns[0];
        let bucket_name = columns[1];
        let Some(percent_text) = columns[2].strip_suffix('%') else {
            continue;
        };
        let Ok(remaining_percent) = percent_text.trim().parse::<f64>() else {
            continue;
        };
        if group_name.is_empty() || !remaining_percent.is_finite() {
            continue;
        }
        let resets_at_ms = columns
            .get(3)
            .copied()
            .and_then(parse_rfc3339_utc_ms)
            .filter(|&ms| ms > 0);
        let bucket = ParsedBucket {
            id: format!("response-{index}"),
            window: None,
            name: (!bucket_name.is_empty()).then(|| bucket_name.to_owned()),
            remaining_fraction: (remaining_percent / 100.0).clamp(0.0, 1.0),
            resets_at_ms,
        };
        if let Some((_, existing)) = groups.iter_mut().find(|(name, _)| name == group_name) {
            existing.push(bucket);
        } else {
            groups.push((group_name.to_owned(), vec![bucket]));
        }
    }
    build_limits(groups)
}

fn build_limits(groups: Vec<(String, Vec<ParsedBucket>)>) -> Option<Vec<AccountLimit>> {
    let multiple_groups = groups.len() > 1;
    let mut limits = Vec::new();
    for (group_name, buckets) in groups {
        let short_group = short_group_name(&group_name);
        let mut ordered: Vec<_> = buckets
            .into_iter()
            .enumerate()
            .map(|(index, bucket)| {
                let window_minutes =
                    parse_window_minutes(bucket.window.as_deref(), bucket.name.as_deref());
                (index, window_minutes, bucket)
            })
            .collect();
        ordered.sort_by_key(|(index, window_minutes, _)| {
            (window_minutes.unwrap_or(u64::MAX), *index)
        });
        for (_, window_minutes, bucket) in ordered {
            let used_percent = ((1.0 - bucket.remaining_fraction) * 100.0).clamp(0.0, 100.0);
            let win_label = window_label(
                bucket.window.as_deref(),
                window_minutes,
                bucket.name.as_deref(),
            );
            let label = if multiple_groups {
                format!("{short_group} · {win_label}")
            } else {
                win_label
            };
            limits.push(AccountLimit {
                id: bucket.id,
                label,
                used_percent: Some(used_percent),
                used: None,
                limit: None,
                unit: None,
                window_minutes,
                resets_at_ms: bucket.resets_at_ms,
                reached: bucket.remaining_fraction <= 0.0,
            });
        }
    }
    (!limits.is_empty()).then_some(limits)
}

fn short_group_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("Gemini Models") {
        return "Gemini".into();
    }
    if trimmed.eq_ignore_ascii_case("Claude and GPT models") {
        return "Claude / GPT".into();
    }
    for suffix in [" models", " Models"] {
        if let Some(prefix) = trimmed.strip_suffix(suffix) {
            let prefix = prefix.trim();
            if !prefix.is_empty() {
                return prefix.into();
            }
        }
    }
    trimmed.into()
}

fn parse_window_minutes(window: Option<&str>, name: Option<&str>) -> Option<u64> {
    if let Some(raw) = window.map(str::trim).filter(|value| !value.is_empty()) {
        let lower = raw.to_ascii_lowercase();
        if lower == "weekly" || lower == "week" {
            return Some(MINUTES_PER_WEEK);
        }
        if lower == "daily" || lower == "day" {
            return Some(MINUTES_PER_DAY);
        }
        if lower == "hourly" || lower == "hour" {
            return Some(MINUTES_PER_HOUR);
        }
        if let Some(hours) = lower
            .strip_suffix('h')
            .and_then(|value| value.parse::<u64>().ok())
        {
            return hours.checked_mul(MINUTES_PER_HOUR);
        }
        if let Some(days) = lower
            .strip_suffix('d')
            .and_then(|value| value.parse::<u64>().ok())
        {
            return days.checked_mul(MINUTES_PER_DAY);
        }
        if let Some(weeks) = lower
            .strip_suffix('w')
            .and_then(|value| value.parse::<u64>().ok())
        {
            return weeks.checked_mul(MINUTES_PER_WEEK);
        }
        if let Some(minutes) = lower
            .strip_suffix('m')
            .and_then(|value| value.parse::<u64>().ok())
        {
            return Some(minutes);
        }
    }
    let lower_name = name?.to_ascii_lowercase();
    if lower_name.contains("five hour") || lower_name.contains("5 hour") || lower_name.contains("5h")
    {
        return Some(5 * MINUTES_PER_HOUR);
    }
    if lower_name.contains("weekly") {
        return Some(MINUTES_PER_WEEK);
    }
    if lower_name.contains("daily") {
        return Some(MINUTES_PER_DAY);
    }
    None
}

fn window_label(window: Option<&str>, window_minutes: Option<u64>, name: Option<&str>) -> String {
    if let Some(minutes) = window_minutes {
        return format_duration_zh(minutes);
    }
    name.or(window)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("额度窗口")
        .into()
}

fn format_duration_zh(minutes: u64) -> String {
    let days = minutes / MINUTES_PER_DAY;
    let remainder = minutes % MINUTES_PER_DAY;
    let hours = remainder / MINUTES_PER_HOUR;
    let mins = remainder % MINUTES_PER_HOUR;
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days} 天"));
    }
    if hours > 0 {
        parts.push(format!("{hours} 小时"));
    }
    if mins > 0 {
        parts.push(format!("{mins} 分"));
    }
    if parts.is_empty() {
        "0 分".into()
    } else {
        parts.join(" ")
    }
}

fn looks_signed_out(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "not authenticated",
        "unauthenticated",
        "not logged in",
        "not signed in",
        "please sign in",
        "please log in",
        "login required",
        "sign in required",
        "no credentials",
        "missing credentials",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn ok_info(limits: Vec<AccountLimit>) -> RunnerAccountInfo {
    RunnerAccountInfo {
        runner_id: "agy".into(),
        state: AccountState::Ok,
        plan: None,
        limits,
        updated_at_ms: Some(now_ms()),
        message: None,
    }
}

fn signed_out_info() -> RunnerAccountInfo {
    RunnerAccountInfo {
        runner_id: "agy".into(),
        state: AccountState::SignedOut,
        updated_at_ms: Some(now_ms()),
        ..RunnerAccountInfo::default()
    }
}

fn error_info(message: &str) -> RunnerAccountInfo {
    RunnerAccountInfo {
        runner_id: "agy".into(),
        state: AccountState::Error,
        updated_at_ms: Some(now_ms()),
        message: Some(message.into()),
        ..RunnerAccountInfo::default()
    }
}

pub(super) fn parse_rfc3339_utc_ms(text: &str) -> Option<i64> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: u32 = text.get(5..7)?.parse().ok()?;
    let day: u32 = text.get(8..10)?.parse().ok()?;
    let hour: u32 = text.get(11..13)?.parse().ok()?;
    let minute: u32 = text.get(14..16)?.parse().ok()?;
    let second: u32 = text.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }

    let mut rest = text.get(19..)?;
    let mut millis: i64 = 0;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits_len = after_dot
            .bytes()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits_len == 0 {
            return None;
        }
        let frac = &after_dot[..digits_len];
        let mut scale = 100i64;
        for byte in frac.bytes().take(3) {
            millis += i64::from(byte - b'0') * scale;
            scale /= 10;
        }
        rest = &after_dot[digits_len..];
    }

    let offset_seconds: i64 = if rest == "Z" || rest == "z" {
        0
    } else if rest.len() == 6 && rest.as_bytes()[3] == b':' {
        let sign = match rest.as_bytes()[0] {
            b'+' => 1i64,
            b'-' => -1i64,
            _ => return None,
        };
        let off_h: i64 = rest.get(1..3)?.parse().ok()?;
        let off_m: i64 = rest.get(4..6)?.parse().ok()?;
        if off_h > 23 || off_m > 59 {
            return None;
        }
        sign * (off_h * 3600 + off_m * 60)
    } else {
        return None;
    };

    let days = days_from_civil(year, month, day);
    let secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))?
        .checked_sub(offset_seconds)?;
    secs.checked_mul(1000)?.checked_add(millis)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant 算法：将公历日期换算为距 1970-01-01 的有符号天数。
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
