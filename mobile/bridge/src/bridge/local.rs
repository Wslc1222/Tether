use super::*;
use tokio_rustls::TlsAcceptor;

const TLS_KEY: &str = "lan_tls_identity";

#[derive(Default)]
pub(super) struct Local {
    pub outgoing: HashMap<u64, lan::Outgoing>,
    pub visible: HashSet<String>,
    pub fingerprint: String,
    pub requests: Vec<pairing::Request>,
    pub next_request: u64,
    pub phones: bonjour::Phones,
    pub error: Option<&'static str>,
    pub dns_failed: bool,
    pub port: Option<u16>,
    loading: bool,
    tls: Option<TlsAcceptor>,
    listener: Option<JoinHandle<()>>,
    advertiser: Option<bonjour::Service>,
    advertised_name: String,
    browser: Option<bonjour::Service>,
    pub browse_poll: Option<Instant>,
}

impl Bridge {
    pub(super) fn tls_loaded(&mut self, result: Result<Option<lan::Identity>, ()>) {
        match result {
            Ok(Some(identity)) => self.tls_saved(Some(identity)),
            Ok(None) => match lan::Identity::generate() {
                Ok(identity) => {
                    let value = serde_json::to_string(&identity).unwrap();
                    self.call(
                        "app.secrets_set",
                        json!({"key":TLS_KEY,"value":value}),
                        Call::SaveTls(identity),
                    );
                }
                Err(_) => self.tls_saved(None),
            },
            Err(()) => self.tls_saved(None),
        }
    }

    pub(super) fn tls_saved(&mut self, identity: Option<lan::Identity>) {
        self.local.loading = false;
        if !self.settings.lan_enabled.unwrap_or(true) {
            return;
        }
        match identity.and_then(|i| i.tls().ok()) {
            Some((tls, fp)) => {
                self.local.tls = Some(tls);
                self.local.fingerprint = fp;
                self.local.next_request = uuid::Uuid::new_v4().as_u64_pair().0;
                self.update_lan();
            }
            None => {
                self.local.error =
                    Some("无法读取或保存局域网证书，请检查钥匙串权限后重新开启直连。")
            }
        }
        self.render();
    }

    pub(super) fn update_lan(&mut self) {
        if !self.settings.lan_enabled.unwrap_or(true) {
            self.local.advertiser = None;
            if let Some(task) = self.local.listener.take() {
                task.abort();
            }
            self.local.port = None;
            self.local.error = None;
            self.local.dns_failed = false;
            self.local.tls = None;
            self.lan_events = mpsc::channel(1).1;
            self.invites.abort_all();
            self.update_browser();
            for id in self.local.outgoing.keys().copied().collect::<Vec<_>>() {
                self.connection_closed(&ConnKey::Lan(id));
            }
            return;
        }
        if self.local.loading || self.local.error.is_some() {
            return;
        }
        let Some(tls) = self.local.tls.as_ref() else {
            self.local.loading = true;
            self.load_secret(TLS_KEY, Call::LoadTls);
            return;
        };
        let (Some(identity), Some(_)) = (&self.identity, &self.devices) else {
            return;
        };
        if self.local.listener.is_none() {
            let bind = std::net::TcpListener::bind("[::]:0")
                .or_else(|_| std::net::TcpListener::bind("0.0.0.0:0"))
                .and_then(|listener| {
                    let port = listener.local_addr()?.port();
                    listener.set_nonblocking(true)?;
                    Ok((tokio::net::TcpListener::from_std(listener)?, port))
                });
            let Ok((listener, port)) = bind else {
                self.local.error = Some("无法启动局域网加密监听，请重新开启直连。");
                return;
            };
            let (tx, rx) = mpsc::channel(128);
            self.lan_events = rx;
            self.local.port = Some(port);
            self.local.listener = Some(tokio::spawn(lan::run(
                listener,
                tls.clone(),
                identity.host_id.clone(),
                tx,
            )));
        }
        let name = bonjour::short_name(self.host_name()).to_owned();
        if self.local.advertiser.is_none() || self.local.advertised_name != name {
            self.local.advertiser = None;
            self.local.advertiser = Some(bonjour::Service::advertise(
                self.local.port.unwrap(),
                &identity.host_id,
                &name,
                &self.local.fingerprint,
            ));
            self.local.advertised_name = name;
        }
        self.update_browser();
    }

    pub(super) fn update_browser(&mut self) {
        if self.local.visible.is_empty() || self.local.port.is_none() {
            self.local.browser = None;
            self.local.browse_poll = None;
            self.local.phones.clear();
        } else if self.local.browser.is_none() {
            self.local.browser = Some(bonjour::Service::browse());
            self.local.browse_poll = Some(Instant::now());
        }
    }

    pub(super) fn poll_bonjour(&mut self) {
        let Some(service) = &self.local.advertiser else {
            return;
        };
        let mut phones = bonjour::Phones::new();
        let failed = !service.snapshot(&mut phones)
            || self
                .local
                .browser
                .as_ref()
                .is_some_and(|b| !b.snapshot(&mut phones));
        if failed != self.local.dns_failed || phones != self.local.phones {
            self.local.phones = phones;
            self.local.dns_failed = failed;
            self.render();
        }
    }

    pub(super) fn invite(&mut self, id: &str) {
        let (Some(phone), Some(port), Some(identity)) =
            (self.local.phones.get(id), self.local.port, &self.identity)
        else {
            return;
        };
        let body = json!({"v":1,"host_id":identity.host_id,"host_name":self.host_name(),"lan_port":port,
            "cert_fp_prefix":&self.local.fingerprint[..16],"os_version":self.os_version,"tether_version":self.host_version});
        self.invites.spawn(lan::invite(phone.addr, body));
    }

    pub(crate) fn invite_result(&mut self, ok: bool) {
        let toast = if ok {
            json!({"message":"已发送邀请，请在手机上确认。","tone":"success"})
        } else {
            json!({"message":"邀请失败，请保持手机配对页打开后重试。","tone":"warning"})
        };
        self.outbox.push(Frame::event("app.toast", toast));
    }
}
