use std::{env, fs, io, net::Ipv4Addr, net::Ipv6Addr};

const MAX_CODE: u64 = 9_007_199_254_740_991;

fn valid_update_url(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("https://") else {
        return false;
    };
    if raw.contains(['\\', '#']) || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    // 构建脚本仅依赖标准库。接受 DNS 主机、IPv4 或带方括号的 IPv6，禁止内嵌凭据。
    let authority = rest.split(['/', '?']).next().unwrap();
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !authority.ends_with(']') => (host, Some(port)),
        _ => (authority, None),
    };
    if port.is_some_and(|p| !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().is_err()) {
        return false;
    }
    if let Some(ip) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return ip.parse::<Ipv6Addr>().is_ok();
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    if host
        .rsplit('.')
        .next()
        .is_some_and(|label| label.bytes().all(|b| b.is_ascii_digit()))
    {
        return host.parse::<Ipv4Addr>().is_ok();
    }
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn main() {
    println!("cargo:rerun-if-changed=../../BUILD_NUMBER");
    println!("cargo:rerun-if-env-changed=TETHER_VERSION_CODE");
    println!("cargo:rerun-if-env-changed=TETHER_DEFAULT_UPDATE_URL");
    let raw = match env::var("TETHER_VERSION_CODE") {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => match fs::read_to_string("../../BUILD_NUMBER") {
            Ok(mut value) => {
                if value.ends_with('\n') {
                    value.pop();
                    if value.ends_with('\r') {
                        value.pop();
                    }
                }
                value
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => "1".into(),
            Err(e) => panic!("无法读取 BUILD_NUMBER：{e}"),
        },
        Err(_) => panic!("TETHER_VERSION_CODE 编码无效"),
    };
    assert!(
        !raw.starts_with('0')
            && raw.bytes().all(|b| b.is_ascii_digit())
            && raw
                .parse::<u64>()
                .is_ok_and(|n| (1..=MAX_CODE).contains(&n)),
        "TETHER_VERSION_CODE / BUILD_NUMBER 必须是单行正整数，且不超过 {MAX_CODE}"
    );
    println!("cargo:rustc-env=TETHER_COMPILED_VERSION_CODE={raw}");

    let url = env::var_os("TETHER_DEFAULT_UPDATE_URL")
        .unwrap_or_default()
        .into_string()
        .expect("TETHER_DEFAULT_UPDATE_URL 编码无效");
    assert!(
        url.is_empty() || valid_update_url(&url),
        "TETHER_DEFAULT_UPDATE_URL 必须是无空白、控制字符、凭据或片段的 HTTPS 地址"
    );
    println!("cargo:rustc-env=TETHER_COMPILED_DEFAULT_UPDATE_URL={url}");
}
