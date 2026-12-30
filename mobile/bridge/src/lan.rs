use crate::relay::{self, ConnKey, Event};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{mpsc, OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::{
    rustls::{pki_types::PrivatePkcs8KeyDer, ServerConfig},
    TlsAcceptor,
};
use tokio_tungstenite::{
    accept_hdr_async_with_config,
    tungstenite::{
        handshake::server::{Callback, ErrorResponse, Request, Response},
        protocol::WebSocketConfig,
    },
};

pub(crate) const LAN_OUTGOING_CAPACITY: usize = 192;
const LAN_QUEUE_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct Outgoing {
    tx: mpsc::Sender<Queued>,
    budget: Arc<Semaphore>,
}

pub(crate) struct Queued {
    pub text: Box<str>,
    _bytes: OwnedSemaphorePermit,
}

impl Outgoing {
    pub fn channel() -> (Self, mpsc::Receiver<Queued>) {
        let (tx, rx) = mpsc::channel(LAN_OUTGOING_CAPACITY);
        (
            Self {
                tx,
                budget: Arc::new(Semaphore::new(LAN_QUEUE_BYTES)),
            },
            rx,
        )
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    pub fn try_send(&self, frame: Value) -> Result<(), &'static str> {
        let text = relay::encode(frame).ok_or("frame_too_large")?;
        let bytes = self
            .budget
            .clone()
            .try_acquire_many_owned(text.len() as u32)
            .map_err(|_| "queue_full")?;
        self.tx
            .try_send(Queued {
                text: text.into_boxed_str(),
                _bytes: bytes,
            })
            .map_err(|err| match err {
                mpsc::error::TrySendError::Full(_) => "queue_full",
                mpsc::error::TrySendError::Closed(_) => "peer_closed",
            })
    }

    pub fn depth(&self) -> usize {
        self.tx.max_capacity() - self.tx.capacity()
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Identity {
    cert: Vec<u8>,
    key: Vec<u8>,
}

impl Identity {
    pub fn generate() -> Result<Self, rcgen::Error> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let cert =
            rcgen::CertificateParams::new(vec!["tether.local".to_owned()])?.self_signed(&key)?;
        Ok(Self {
            cert: cert.der().to_vec(),
            key: key.serialize_der(),
        })
    }

    pub fn tls(self) -> Result<(TlsAcceptor, String), tokio_rustls::rustls::Error> {
        let fingerprint = hex::encode(Sha256::digest(&self.cert));
        let config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![self.cert.into()],
                PrivatePkcs8KeyDer::from(self.key).into(),
            )?;
        Ok((TlsAcceptor::from(Arc::new(config)), fingerprint))
    }
}

pub(crate) fn sas(fp: &str, host: &str, device: &str, nonce: &str) -> String {
    let digest = Sha256::digest(format!(
        "tether-lan-pair-v1\n{fp}\n{host}\n{device}\n{nonce}"
    ));
    let n = u32::from_be_bytes(digest[..4].try_into().unwrap()) % 1_000_000;
    format!("{:03}-{:03}", n / 1000, n % 1000)
}

struct LanEndpoint;

impl Callback for LanEndpoint {
    fn on_request(self, req: &Request, response: Response) -> Result<Response, ErrorResponse> {
        if req.uri() == "/ws/lan" {
            Ok(response)
        } else {
            Err(Response::builder().status(404).body(None).unwrap())
        }
    }
}

pub(crate) async fn run(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    host: String,
    tx: mpsc::Sender<Event>,
) {
    static CONNECTION: AtomicU64 = AtomicU64::new(1);
    let mut clients = JoinSet::new();
    let status = json!({"type":"relay.host_status","host_id":host,"online":true});
    let config = WebSocketConfig::default()
        .max_frame_size(Some(relay::MAX_WIRE_BYTES))
        .max_message_size(Some(relay::MAX_WIRE_BYTES));
    loop {
        let stream = tokio::select! {
            _ = tx.closed() => break,
            Some(_) = clients.join_next() => continue,
            result = listener.accept() => match result {
                Ok((stream,_)) => stream,
                Err(_) => { tokio::time::sleep(Duration::from_secs(1)).await; continue; }
            },
        };
        let tx = tx.clone();
        let acceptor = acceptor.clone();
        let status = status.clone();
        clients.spawn(async move {
            let id = CONNECTION.fetch_add(1, Ordering::Relaxed);
            let started = tokio::time::Instant::now();
            let handshake = async {
                let tls = acceptor.accept(stream).await.ok()?;
                accept_hdr_async_with_config(tls, LanEndpoint, Some(config))
                    .await
                    .ok()
            };
            let mut socket = match timeout(relay::IO_TIMEOUT, handshake).await {
                Ok(Some(socket)) => socket,
                failure => {
                    let reason = if failure.is_err() {
                        "handshake_timeout"
                    } else {
                        "handshake_failed"
                    };
                    eprintln!(
                        "lan id={id} {reason} elapsed_ms={}",
                        started.elapsed().as_millis()
                    );
                    return;
                }
            };
            if let Err(reason) = relay::send(&mut socket, status.to_string()).await {
                eprintln!(
                    "lan id={id} {reason} elapsed_ms={}",
                    started.elapsed().as_millis()
                );
                return;
            }
            let (outgoing, queued) = Outgoing::channel();
            if tx.send(Event::LanReady { id, outgoing }).await.is_err() {
                return;
            }
            relay::serve(socket, queued, &tx, Some(id), |queued| {
                Some(queued.text.into_string())
            })
            .await;
            let _ = tx
                .send(Event::ClientDisconnected {
                    conn_id: ConnKey::Lan(id),
                })
                .await;
        });
    }
}

fn invite_accepted(status: &str) -> bool {
    let Some(line) = status.strip_suffix("\r\n") else {
        return false;
    };
    let mut parts = line.splitn(3, ' ');
    matches!(parts.next(), Some("HTTP/1.0" | "HTTP/1.1"))
        && parts.next() == Some("202")
        && parts
            .next()
            .is_none_or(|reason| reason.bytes().all(|b| b == b'\t' || !b.is_ascii_control()))
}

pub(crate) async fn invite(addr: SocketAddr, body: Value) -> bool {
    let request = async {
        let mut stream = TcpStream::connect(addr).await?;
        let body = body.to_string();
        stream.write_all(format!("POST /tether/lan-invite HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await?;
        let mut status = String::new();
        use tokio::io::AsyncReadExt;
        BufReader::new(stream.take(1024))
            .read_line(&mut status)
            .await?;
        Ok::<_, std::io::Error>(invite_accepted(&status))
    };
    matches!(timeout(Duration::from_secs(3), request).await, Ok(Ok(true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_rustls::{
        rustls::{ClientConfig, RootCertStore},
        TlsConnector,
    };
    use tokio_tungstenite::{client_async, tungstenite::Message};

    #[test]
    fn queued_wire_bytes_are_bounded_and_released_on_dequeue() {
        let (outgoing, mut queued) = Outgoing::channel();
        let frame =
            json!({"type":"relay.forward","payload":"字".repeat(relay::MAX_WIRE_BYTES / 3 - 32)});
        outgoing.try_send(frame.clone()).unwrap();
        outgoing.try_send(frame.clone()).unwrap();
        assert_eq!(outgoing.try_send(frame.clone()), Err("queue_full"));
        drop(queued.try_recv().unwrap());
        outgoing.try_send(frame).unwrap();
        drop(queued);
        assert_eq!(outgoing.try_send(json!({})), Err("peer_closed"));
    }

    #[test]
    fn invite_requires_a_complete_http_1_status_with_exact_code_202() {
        for line in [
            "HTTP/1.1 202 Accepted\r\n",
            "HTTP/1.0 202\r\n",
            "HTTP/1.0 202 Accepted\r\n",
        ] {
            assert!(invite_accepted(line), "{line:?}");
        }
        for line in [
            "HTTP/1.1 400 Bad Request\r\n",
            "HTTP/1.1 409 Conflict\r\n",
            "HTTP/1.1 429 Too Many Requests\r\n",
            "HTTP/1.1 200 OK\r\n",
            "HTTP/1.1 204 No Content\r\n",
            "HTTP/2 202 Accepted\r\n",
            "invalid 202\r\n",
            "HTTP/1.1 2\r\n",
            "HTTP/1.1 2020\r\n",
            "HTTP/1.1 202OK\r\n",
            "HTTP/1.1 202 Accepted",
            "HTTP/1.1 202\n",
            "HTTP/1.1 202 \rbroken\r\n",
        ] {
            assert!(!invite_accepted(line), "{line:?}");
        }
    }

    #[test]
    fn sas_keeps_leading_zero_and_big_endian_order() {
        assert_eq!(
            sas(
                &"ab".repeat(32),
                "mac-test",
                "pixel",
                "00000000000000000000000000000003"
            ),
            "091-301"
        );
    }

    #[tokio::test]
    async fn loopback_tls_uses_saved_identity_and_client_envelopes() {
        let identity = Identity::generate().unwrap();
        let stored = serde_json::to_string(&identity).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(identity.cert.clone().into()).unwrap();
        let (acceptor, fp) = serde_json::from_str::<Identity>(&stored)
            .unwrap()
            .tls()
            .unwrap();
        assert_eq!(fp, identity.tls().unwrap().1);
        let connector = TlsConnector::from(Arc::new(
            ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        let worker = tokio::spawn(run(listener, acceptor, "mac-test".into(), tx));
        timeout(Duration::from_secs(5),async {
            for path in ["/ws/client","/ws/lan"] {
                let tls=connector.connect("tether.local".try_into().unwrap(),TcpStream::connect(addr).await.unwrap()).await.unwrap();
                let result=client_async(format!("wss://{addr}{path}"),tls).await;
                if path!="/ws/lan" {assert!(result.is_err());continue;}
                let (mut ws,_)=result.unwrap();
                let decode=|m:Message|serde_json::from_str::<Value>(m.to_text().unwrap()).unwrap();
                assert_eq!(decode(ws.next().await.unwrap().unwrap()),json!({"type":"relay.host_status","host_id":"mac-test","online":true}));
                let Some(Event::LanReady{id,outgoing})=rx.recv().await else {panic!()};
                for message in [
                    json!({"type":"relay.ping","ts":123}),
                    json!({"type":"relay.client_disconnected","conn_id":"a"}),
                    json!({"type":"relay.forward","payload":{"type":"auth.lan_request"}}),
                ] {ws.send(Message::Text(message.to_string().into())).await.unwrap();}
                let pong=decode(ws.next().await.unwrap().unwrap());
                assert_eq!(pong["type"],"relay.pong");
                assert_eq!(pong["ts"],123);
                let Some(Event::Forward{conn_id,payload})=rx.recv().await else {panic!()};
                assert_eq!(conn_id,ConnKey::Lan(id));
                assert_eq!(payload["type"],"auth.lan_request");
                let reply=json!({"type":"relay.forward","payload":{"type":"auth.lan_pending"}});
                outgoing.try_send(reply.clone()).unwrap();
                assert_eq!(decode(ws.next().await.unwrap().unwrap()),reply);
                ws.close(None).await.unwrap();
                assert!(matches!(rx.recv().await,Some(Event::ClientDisconnected{conn_id:key}) if key==conn_id));
            }
        }).await.unwrap();
        worker.abort();
    }
}
