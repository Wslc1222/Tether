use super::{cache, Error, Job, Manifest, Outcome, Package, Version, APP_ID, MAX_PACKAGE};
use reqwest::{Client, NoProxy, Proxy};
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    io::Write,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedSender;
use url::Url;

const MANIFEST_LIMIT: usize = 128 * 1024;

pub(super) fn url(raw: &str) -> Result<Url, Error> {
    let parsed = Url::parse(raw).map_err(|_| Error::Source)?;
    let authority = raw
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap())
        .filter(|host| !host.is_empty() && !host.contains('@'))
        .ok_or(Error::Source)?;
    let authority = authority.to_ascii_lowercase();
    let local = ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
        parsed.host_str() == Some(*host)
            && authority
                .strip_prefix(host)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    });
    if !(parsed.scheme() == "https" || parsed.scheme() == "http" && local)
        || !parsed.has_host()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
        || raw.contains(['\\', '\n', '\r', '\t', ' '])
    {
        return Err(Error::Source);
    }
    Ok(parsed)
}

pub(super) fn download_url<'de, D: Deserializer<'de>>(d: D) -> Result<Url, D::Error> {
    url(&String::deserialize(d)?).map_err(|_| serde::de::Error::custom("downloadUrl"))
}

pub(super) fn parse(bytes: &[u8], source: &Url) -> Result<Manifest, Error> {
    let m: Manifest = serde_json::from_slice(bytes).map_err(|_| Error::Manifest)?;
    if m.schema_version != 1
        || m.application_id != APP_ID
        || m.platform != "macos"
        || !(1..=9_007_199_254_740_991).contains(&m.version_code)
        || m.version_name.trim().is_empty()
        || m.version_name.chars().count() > 80
        || m.version_name.contains(['/', '\\', '\r', '\n'])
        || m.notes.chars().count() > 8000
        || m.file_size == 0
        || m.sha256.len() != 64
        || !m.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || m.download_url.scheme() == "http" && source.scheme() != "http"
    {
        return Err(Error::Manifest);
    }
    if m.file_size > MAX_PACKAGE {
        return Err(Error::Size);
    }
    Ok(m)
}

fn client(local: &Version) -> Result<Client, Error> {
    let mut builder = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("Tether-macOS/{} ({})", local.name, local.code))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30));
    let env = tether_core::proxy::child_proxy_environment();
    let exclusions = NoProxy::from_string(&env["NO_PROXY"]);
    for (key, https) in [("HTTPS_PROXY", true), ("HTTP_PROXY", false)] {
        if let Some(value) = env.get(key).filter(|v| !v.is_empty()) {
            let proxy = if https {
                Proxy::https(value)
            } else {
                Proxy::http(value)
            }
            .map_err(|_| Error::Network)?
            .no_proxy(exclusions.clone());
            builder = builder.proxy(proxy);
        }
    }
    builder.build().map_err(|_| Error::Network)
}

async fn check(client: &Client, source: &Url, local: u64) -> Result<Outcome, Error> {
    let mut response = client
        .get(source.clone())
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| Error::Network)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(Error::Network);
    }
    let mut bytes = vec![];
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Network)? {
        if chunk.len() > MANIFEST_LIMIT - bytes.len() {
            return Err(Error::Manifest);
        }
        bytes.extend_from_slice(&chunk);
    }
    let m = parse(&bytes, source)?;
    Ok(Outcome::Checked(
        (m.version_code > local).then(|| Arc::new(m)),
    ))
}

pub(super) async fn download(
    client: &Client,
    manifest: &Manifest,
    local: &Version,
    progress: UnboundedSender<u64>,
    root: &std::path::Path,
) -> Result<Outcome, Error> {
    let mut response = client
        .get(manifest.download_url.clone())
        .send()
        .await
        .map_err(|_| Error::Network)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(Error::Network);
    }
    if response
        .content_length()
        .is_some_and(|size| size != manifest.file_size || size > MAX_PACKAGE)
    {
        return Err(Error::Size);
    }
    fs::create_dir_all(root)?;
    let dir = tempfile::Builder::new()
        .prefix("tether-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(root)?;
    let part = dir.path().join("Tether.zip.part");
    let mut file = fs::File::create_new(&part)?;
    let mut digest = Sha256::new();
    let mut received = 0;
    let mut last = Instant::now();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Network)? {
        received += chunk.len() as u64;
        if received > manifest.file_size || received > MAX_PACKAGE {
            return Err(Error::Size);
        }
        digest.update(&chunk);
        file.write_all(&chunk)?;
        if last.elapsed() >= Duration::from_millis(250) || received == manifest.file_size {
            let _ = progress.send(received);
            last = Instant::now();
        }
    }
    drop(file);
    if received != manifest.file_size {
        return Err(Error::Size);
    }
    if !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(&manifest.sha256) {
        return Err(Error::Digest);
    }
    let zip = dir.path().join("Tether.zip");
    fs::rename(part, &zip)?;
    let team = super::package::verify(&zip, manifest.version_code, local)?;
    Ok(Outcome::Downloaded(Package { dir, team }))
}

impl Job {
    pub fn run(self, progress: UnboundedSender<u64>) -> Result<Outcome, Error> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async move {
            let client = client(&self.local)?;
            tokio::select! {
                biased;
                _ = self.cancel => Err(Error::Network),
                result = async {
                    match self.download {
                        Some(m) => download(&client, &m, &self.local, progress, &cache()).await,
                        None => check(&client, &self.id.source_url, self.local.code).await,
                    }
                } => result,
            }
        })
    }
}
