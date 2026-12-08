use std::{collections::BTreeMap, env, net::Ipv6Addr};

const LOOPBACK: [&str; 3] = ["127.0.0.1", "localhost", "::1"];
const PROXY_KEYS: [&str; 8] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SystemProxy {
    pub http: Option<String>,
    pub https: Option<String>,
    pub socks: Option<String>,
}

/// 解析 scutil --proxy 的全局代理配置。HTTP 和 HTTPS 均使用 HTTP 代理协议。
pub fn parse_scutil_proxy(output: &str) -> SystemProxy {
    let mut fields = BTreeMap::new();
    let mut depth: usize = 0;
    for line in output.lines().map(str::trim) {
        if depth == 1 {
            if let Some((key, value)) = line.split_once(':') {
                fields.insert(key.trim(), value.trim());
            }
        }
        if line.ends_with('{') {
            depth += 1;
        } else if line == "}" {
            depth = depth.saturating_sub(1);
        }
    }

    let proxy_url = |prefix: &str, scheme: &str| -> Option<String> {
        if fields.get(format!("{prefix}Enable").as_str()) != Some(&"1") {
            return None;
        }
        let host = *fields.get(format!("{prefix}Proxy").as_str())?;
        let port = fields
            .get(format!("{prefix}Port").as_str())?
            .parse::<u16>()
            .ok()?;
        if port == 0 || host.is_empty() {
            return None;
        }
        let ipv6 = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host);
        if let Ok(address) = ipv6.parse::<Ipv6Addr>() {
            Some(format!("{scheme}://[{address}]:{port}"))
        } else if host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte))
        {
            Some(format!("{scheme}://{host}:{port}"))
        } else {
            None
        }
    };
    SystemProxy {
        http: proxy_url("HTTP", "http"),
        https: proxy_url("HTTPS", "http"),
        socks: proxy_url("SOCKS", "socks5"),
    }
}

/// 生成子进程专用环境。显式代理优先，回环例外合并到两个变量。
pub fn proxy_environment(
    system: &SystemProxy,
    inherited: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let explicit_all = inherited
        .get("ALL_PROXY")
        .or_else(|| inherited.get("all_proxy"))
        .filter(|proxy| !proxy.is_empty());
    let mut child = BTreeMap::new();
    for (upper, lower, fallback) in [
        (
            "HTTP_PROXY",
            "http_proxy",
            explicit_all
                .or(system.http.as_ref())
                .or(system.socks.as_ref()),
        ),
        (
            "HTTPS_PROXY",
            "https_proxy",
            explicit_all
                .or(system.https.as_ref())
                .or(system.socks.as_ref()),
        ),
        ("ALL_PROXY", "all_proxy", system.socks.as_ref()),
    ] {
        let upper_value = inherited.get(upper);
        let lower_value = inherited.get(lower);
        let shared = upper_value.or(lower_value).or(fallback);
        if let Some(value) = upper_value.or(shared) {
            child.insert(upper.into(), value.clone());
        }
        if let Some(value) = lower_value.or(shared) {
            child.insert(lower.into(), value.clone());
        }
    }
    let mut exclusions = Vec::new();
    for host in ["NO_PROXY", "no_proxy"]
        .into_iter()
        .filter_map(|key| inherited.get(key))
        .flat_map(|value| value.split(',').map(str::trim))
        .chain(LOOPBACK)
    {
        if !host.is_empty() && !exclusions.contains(&host) {
            exclusions.push(host);
        }
    }
    let no_proxy = exclusions.join(",");
    child.insert("NO_PROXY".into(), no_proxy.clone());
    child.insert("no_proxy".into(), no_proxy);
    child
}

/// 读取系统代理与显式环境变量，供即将启动的子进程使用。
pub fn child_proxy_environment() -> BTreeMap<String, String> {
    let inherited = PROXY_KEYS
        .into_iter()
        .filter_map(|key| env::var(key).ok().map(|value| (key.into(), value)))
        .collect();
    #[cfg(target_os = "macos")]
    {
        use std::{
            process::Command,
            sync::Mutex,
            time::{Duration, Instant},
        };

        const SYSTEM_PROXY_TTL: Duration = Duration::from_secs(5);
        static SYSTEM_PROXY: Mutex<Option<(Instant, SystemProxy)>> = Mutex::new(None);

        let mut cached = SYSTEM_PROXY.lock().unwrap();
        if cached
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() >= SYSTEM_PROXY_TTL)
        {
            *cached = Command::new("/usr/sbin/scutil")
                .arg("--proxy")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| {
                    let system = parse_scutil_proxy(&String::from_utf8_lossy(&output.stdout));
                    (Instant::now(), system)
                });
        }
        if let Some((_, system)) = cached.as_ref() {
            return proxy_environment(system, &inherited);
        }
    }
    proxy_environment(&SystemProxy::default(), &inherited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_enabled_global_proxies_and_ignores_scoped_or_invalid_values() {
        let output = "+<dictionary> {
  HTTPEnable : 1
  HTTPPort : 8080
  HTTPProxy : localhost
  HTTPSEnable : 1
  HTTPSPort : 8443
  HTTPSProxy : proxy.local
  SOCKSEnable : 1
  SOCKSPort : 1080
  SOCKSProxy : ::1
  __SCOPED__ : <dictionary> {
    en0 : <dictionary> {
      HTTPProxy : scoped.local
    }
  }
}";
        assert_eq!(
            parse_scutil_proxy(output),
            SystemProxy {
                http: Some("http://localhost:8080".into()),
                https: Some("http://proxy.local:8443".into()),
                socks: Some("socks5://[::1]:1080".into()),
            }
        );
        let invalid = output
            .replace("HTTPEnable : 1", "HTTPEnable : 0")
            .replace("HTTPSPort : 8443", "HTTPSPort : 65536")
            .replace("SOCKSProxy : ::1", "SOCKSProxy : bad/path");
        assert_eq!(parse_scutil_proxy(&invalid), SystemProxy::default());
    }

    #[test]
    fn preserves_explicit_proxies_and_merges_both_loopback_exclusion_lists() {
        let system = SystemProxy {
            http: Some("http://system:8080".into()),
            https: Some("http://system:8443".into()),
            socks: Some("socks5://system:1080".into()),
        };
        let inherited = [
            ("http_proxy", "http://explicit:3128"),
            ("ALL_PROXY", "socks5://explicit:1080"),
            ("NO_PROXY", "example.com,localhost"),
            ("no_proxy", " localhost, internal.example "),
        ]
        .map(|(key, value)| (key.into(), value.into()))
        .into();
        let child = proxy_environment(&system, &inherited);
        assert_eq!(child["HTTP_PROXY"], "http://explicit:3128");
        assert_eq!(child["http_proxy"], child["HTTP_PROXY"]);
        assert_eq!(child["HTTPS_PROXY"], "socks5://explicit:1080");
        assert_eq!(child["https_proxy"], child["HTTPS_PROXY"]);
        assert_eq!(child["all_proxy"], child["ALL_PROXY"]);
        assert_eq!(
            child["NO_PROXY"],
            "example.com,localhost,internal.example,127.0.0.1,::1"
        );
        assert_eq!(child["no_proxy"], child["NO_PROXY"]);
        let child = proxy_environment(&system, &BTreeMap::new());
        assert_eq!(child["HTTPS_PROXY"], "http://system:8443");
        assert_eq!(child["ALL_PROXY"], "socks5://system:1080");
        assert_eq!(child["NO_PROXY"], "127.0.0.1,localhost,::1");
    }

    #[test]
    fn adds_only_loopback_exclusions_when_no_proxy_is_configured() {
        let child = proxy_environment(&SystemProxy::default(), &BTreeMap::new());
        assert_eq!(
            child,
            BTreeMap::from([
                ("NO_PROXY".into(), "127.0.0.1,localhost,::1".into()),
                ("no_proxy".into(), "127.0.0.1,localhost,::1".into()),
            ])
        );
    }
}
