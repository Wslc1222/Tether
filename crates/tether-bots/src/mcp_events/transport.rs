use super::*;
use hmac::{Hmac, Mac};
use ipnet::IpNet;
use reqwest::{redirect::Policy, Client, Proxy};
use std::net::{IpAddr, SocketAddr};
use url::{Host, Url};

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_documentation()
                && a != 0
                && a < 224
                && !matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                )
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}
pub(super) fn callback(raw: &str) -> Result<Url, &'static str> {
    let url = Url::parse(raw).map_err(|_| "invalid_url")?;
    if url.scheme() != "https"
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
        || raw.split_once("://").is_none_or(|(_, s)| {
            s.starts_with('/') || s.split(['/', '?']).next().unwrap().contains('@')
        })
    {
        return Err("invalid_url");
    }
    let valid = match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name.contains('.')
                && ![".local", ".localhost", ".internal"]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
                && !name.split('.').any(str::is_empty)
        }
        Some(Host::Ipv4(v)) => public(v.into()),
        Some(Host::Ipv6(v)) => public(v.into()),
        None => false,
    };
    valid.then_some(url).ok_or("invalid_url")
}
fn proxy_for<'a>(
    env: &'a BTreeMap<String, String>,
    host: &str,
    port: u16,
) -> Result<Option<&'a str>, &'static str> {
    let host = host.trim_end_matches('.');
    if env.get("NO_PROXY").is_some_and(|entries| {
        entries.split(',').any(|item| {
            let entry = item.trim().to_ascii_lowercase();
            let item = entry.trim_start_matches("*.").trim_start_matches('.');
            let item = item
                .strip_suffix(&format!(":{port}"))
                .unwrap_or(item)
                .trim_matches(['[', ']']);
            item == "*"
                || host == item
                || host
                    .strip_suffix(item)
                    .is_some_and(|prefix| prefix.ends_with('.'))
                || item
                    .parse::<IpNet>()
                    .is_ok_and(|net| host.parse::<IpAddr>().is_ok_and(|ip| net.contains(&ip)))
        })
    }) {
        return Ok(None);
    }
    let Some(proxy) = [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ]
    .iter()
    .filter_map(|key| env.get(*key))
    .find(|v| !v.is_empty()) else {
        return Ok(None);
    };
    match Url::parse(proxy) {
        Ok(p)
            if matches!(p.scheme(), "http" | "https" | "socks5" | "socks5h")
                && p.host().is_some() =>
        {
            Ok(Some(proxy))
        }
        _ => Err("proxy_unsupported"),
    }
}

async fn client(url: &Url) -> Result<Client, &'static str> {
    let host = url.host_str().unwrap().trim_matches(['[', ']']);
    let port = url.port_or_known_default().unwrap();
    let mut env = crate::proxy::tunnel_proxy_environment().await;
    // tunnel_proxy_environment 按协议合并系统设置，Webhook 还需保证跨协议的显式代理优先。
    if let Some(explicit) = [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ]
    .iter()
    .filter_map(|k| std::env::var(k).ok())
    .find(|v| !v.is_empty())
    {
        env.insert("HTTPS_PROXY".into(), explicit);
    }
    let proxy = proxy_for(&env, host, port)?;
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| "network_error")?
        .collect();
    if addresses.is_empty() {
        return Err("network_error");
    }
    for address in &addresses {
        let fake = matches!(address.ip(),IpAddr::V4(v) if matches!(v.octets(),[198,18..=19,..]));
        if !(public(address.ip()) || proxy.is_some() && fake) {
            return Err("invalid_url");
        }
    }
    let builder = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .retry(reqwest::retry::never());
    let builder = if let Some(proxy) = proxy {
        builder.proxy(Proxy::https(proxy).map_err(|_| "proxy_unsupported")?)
    } else {
        builder.resolve_to_addrs(host, &addresses)
    };
    builder.build().map_err(|_| "network_error")
}

pub(super) struct Reply {
    pub status: u16,
    pub retry_after: Option<u64>,
}
impl Events {
    pub(super) async fn post(
        &self,
        key: &Credentials,
        sub: &str,
        id: &str,
        body: &[u8],
        challenge: Option<&str>,
    ) -> Result<Reply, &'static str> {
        let send = async {
            let url = callback(&key.callback_url)?;
            #[cfg(test)]
            let (client, url) = if let Some(local) = self.store.test_receiver.get() {
                (
                    Client::builder()
                        .no_proxy()
                        .redirect(Policy::none())
                        .build()
                        .unwrap(),
                    local.clone(),
                )
            } else {
                (client(&url).await?, url)
            };
            #[cfg(not(test))]
            let client = client(&url).await?;
            let seconds = now() / 1000;
            let sign = |secret: &str| {
                let raw = decode(secret).ok_or("invalid_secret")?;
                let mut mac = Hmac::<Sha256>::new_from_slice(&raw).map_err(|_| "invalid_secret")?;
                mac.update(format!("{id}.{seconds}.").as_bytes());
                mac.update(body);
                Ok::<_, &'static str>(format!(
                    "v1,{}",
                    STANDARD.encode(mac.finalize().into_bytes())
                ))
            };
            let mut signature = sign(&key.secret)?;
            if let Some((old, until)) = &key.previous_secret {
                if *until > now() {
                    signature.push(' ');
                    signature.push_str(&sign(old)?);
                }
            }
            let mut response = client
                .post(url)
                .header("content-type", "application/json")
                .header("webhook-id", id)
                .header("webhook-timestamp", seconds)
                .header("webhook-signature", signature)
                .header("X-MCP-Subscription-Id", sub)
                .body(body.to_owned())
                .send()
                .await
                .map_err(|_| "network_error")?;
            if let Some(expected) = challenge {
                if !response.status().is_success() {
                    return Err("http_error");
                }
                let mut bytes = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|_| "network_error")? {
                    if bytes.len() + chunk.len() > 16384 {
                        return Err("challenge_failed");
                    }
                    bytes.extend_from_slice(&chunk);
                }
                let value: Value =
                    serde_json::from_slice(&bytes).map_err(|_| "challenge_failed")?;
                let received = value["challenge"].as_str().ok_or("challenge_failed")?;
                if !bool::from(received.as_bytes().ct_eq(expected.as_bytes())) {
                    return Err("challenge_failed");
                }
            }
            Ok(Reply {
                status: response.status().as_u16(),
                retry_after: response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.parse().ok()),
            })
        };
        tokio::time::timeout(Duration::from_secs(10), send)
            .await
            .map_err(|_| "timeout")?
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_policy() {
        for value in [
            "127.0.0.1",
            "0.0.0.0",
            "10.1.2.3",
            "100.64.2.3",
            "172.31.0.1",
            "169.254.169.254",
            "198.19.0.1",
            "192.88.99.1",
            "224.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fe80::1",
            "fc00::1",
            "2001:db8::1",
            "2002::1",
            "3fff:1::1",
        ] {
            assert!(!public(value.parse().unwrap()), "{value}");
        }
        for url in [
            "http://foo.example",
            "https://user@foo.example",
            "https://@foo.example",
            "https://host",
            "https://foo.local.",
            "https://foo.internal",
            "https://foo.localhost",
            "https://foo.example/#x",
            "https://[::1]",
        ] {
            assert!(callback(url).is_err(), "{url}");
        }
        let env = BTreeMap::from([
            ("HTTPS_PROXY".into(), "ftp://bad".into()),
            ("NO_PROXY".into(), ".example.com".into()),
        ]);
        assert_eq!(proxy_for(&env, "a.example.com", 443), Ok(None));
        assert_eq!(
            proxy_for(&env, "badexample.com", 443),
            Err("proxy_unsupported")
        );
    }
}
