use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::{interval_at, sleep, timeout, Instant, MissedTickBehavior};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_with_config, WebSocketStream};
use url::Url;

pub(crate) const MAX_WIRE_BYTES: usize = 8 * 1024 * 1024; // 中继接收上限。
const MAX_INCOMING_BYTES: usize = MAX_WIRE_BYTES + 4096; // 中继转给宿主时会补充 conn_id。
pub(crate) const OUTGOING_CAPACITY: usize = 64;
pub(crate) const IO_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Config {
    pub url: Url,
    pub host_id: String,
    pub host_key: String,
    pub access: String,
}

impl Config {
    fn endpoint(&self) -> Url {
        let mut url = self.url.clone();
        url.set_path("/ws/host");
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("host_id", &self.host_id)
                .append_pair("host_key", &self.host_key);
            if !self.access.is_empty() {
                query.append_pair("access", &self.access);
            }
        }
        url
    }
}

pub(crate) fn parse_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    let scheme_allowed = matches!(url.scheme(), "wss" | "ws") && url.host().is_some();
    (scheme_allowed
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ConnKey {
    Relay(String),
    Lan(u64),
}

pub(crate) enum Event {
    LanReady {
        id: u64,
        outgoing: crate::lan::Outgoing,
    },
    Ready {
        outgoing: mpsc::Sender<Value>,
    },
    Disconnected,
    ClientDisconnected {
        conn_id: ConnKey,
    },
    Forward {
        conn_id: ConnKey,
        payload: Value,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum RelayFrame {
    #[serde(rename = "relay.host_ready")]
    Ready { host_id: String },
    #[serde(rename = "relay.client_disconnected")]
    ClientDisconnected { conn_id: String },
    #[serde(rename = "relay.forward")]
    Forward {
        conn_id: Option<String>,
        payload: Value,
    },
    #[serde(rename = "relay.ping")]
    Ping { ts: u64 },
    #[serde(other)]
    Other,
}

pub(crate) async fn run(config: Config, incoming: mpsc::Sender<Event>) {
    let endpoint = config.endpoint();
    let websocket = WebSocketConfig::default()
        .max_message_size(Some(MAX_INCOMING_BYTES))
        .max_frame_size(Some(MAX_INCOMING_BYTES));
    let mut retry = Duration::from_secs(1);

    while !incoming.is_closed() {
        let connection = timeout(IO_TIMEOUT, async {
            let (mut socket, _) =
                connect_async_with_config(endpoint.as_str(), Some(websocket), false)
                    .await
                    .ok()?;
            while let Some(Ok(frame)) = socket.next().await {
                match frame {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<RelayFrame>(&text),
                            Ok(RelayFrame::Ready { host_id }) if host_id == config.host_id)
                        {
                            return Some(socket);
                        }
                        return None;
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            None
        });

        if let Ok(Some(socket)) = connection.await {
            let (outgoing, queued) = mpsc::channel(OUTGOING_CAPACITY);
            if incoming.send(Event::Ready { outgoing }).await.is_err() {
                return;
            }
            serve(socket, queued, &incoming, None, encode).await;
            if incoming.send(Event::Disconnected).await.is_err() {
                return;
            }
            retry = Duration::from_secs(1);
        }

        tokio::select! {
            _ = incoming.closed() => return,
            _ = sleep(retry) => {}
        }
        retry = (retry * 2).min(Duration::from_secs(30));
    }
}

pub(crate) async fn serve<T, S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    mut queued: mpsc::Receiver<T>,
    incoming: &mpsc::Sender<Event>,
    lan: Option<u64>,
    encode_queued: impl Fn(T) -> Option<String>,
) {
    let mut last_received = Instant::now();
    let mut heartbeats = interval_at(last_received + HEARTBEAT_INTERVAL, HEARTBEAT_INTERVAL);
    heartbeats.set_missed_tick_behavior(MissedTickBehavior::Delay);

    let started = last_received;
    let reason = loop {
        let frame = tokio::select! {
            _ = incoming.closed() => break "host_closed",
            _ = heartbeats.tick() => {
                if last_received.elapsed() >= HEARTBEAT_TIMEOUT {
                    break "idle_timeout";
                }
                json!({"type": "relay.ping", "ts": timestamp_ms()}).to_string()
            }
            value = queued.recv() => {
                let Some(value) = value else { break "queue_closed" };
                if queued.is_closed() {
                    break "queue_closed";
                }
                let Some(text) = encode_queued(value) else { break "frame_too_large" };
                text
            }
            message = socket.next() => {
                let Some(Ok(message)) = message else { break "peer_closed" };
                last_received = Instant::now();
                let event = match message {
                    Message::Text(text) => match serde_json::from_str(&text) {
                        Ok(RelayFrame::Forward { conn_id, payload }) => {
                            let conn_id = match (lan, conn_id) {
                                (Some(id), _) => ConnKey::Lan(id),
                                (None, Some(id)) => ConnKey::Relay(id),
                                _ => continue,
                            };
                            Event::Forward { conn_id, payload }
                        }
                        Ok(RelayFrame::ClientDisconnected { conn_id }) if lan.is_none() => Event::ClientDisconnected { conn_id: ConnKey::Relay(conn_id) },
                        Ok(RelayFrame::Ping { ts }) => {
                            let pong = json!({"type": "relay.pong", "ts": ts, "relay_ts": timestamp_ms()});
                            if let Err(reason) = send(&mut socket, pong.to_string()).await {
                                break reason;
                            }
                            continue;
                        }
                        _ => continue,
                    },
                    Message::Ping(_) => {
                        match timeout(IO_TIMEOUT, socket.flush()).await {
                            Ok(Ok(())) => {},
                            Ok(Err(_)) => break "peer_closed",
                            Err(_) => break "write_timeout",
                        }
                        continue;
                    }
                    Message::Close(_) => {
                        let _ = timeout(IO_TIMEOUT, socket.flush()).await;
                        break "peer_closed";
                    }
                    _ => continue,
                };
                match timeout(IO_TIMEOUT, incoming.send(event)).await {
                    Ok(Ok(())) => {},
                    Ok(Err(_)) => break "host_closed",
                    Err(_) => break "queue_full",
                }
                continue;
            }
        };

        if let Err(reason) = send(&mut socket, frame).await {
            break reason;
        }
    };
    let kind = if lan.is_some() { "lan" } else { "relay" };
    eprintln!(
        "{kind} id={} {reason} elapsed_ms={} depth={}",
        lan.unwrap_or_default(),
        started.elapsed().as_millis(),
        queued.len()
    );
}

pub(crate) fn encode(mut frame: Value) -> Option<String> {
    // 按带中继信封的实际 UTF-8 字节数计量，Base64 后的文件可能超过单帧上限。
    let mut text = frame.to_string();
    if text.len() > MAX_WIRE_BYTES {
        let payload = &mut frame["payload"];
        let message = "响应超过 8 MiB 单帧上限";
        match payload["type"].as_str() {
            Some("rpc.res") => {
                *payload = json!({"type":"rpc.res","id":payload["id"],"ok":false,
                    "error":{"code":"payload_too_large","message":message}});
            }
            Some("event") if payload["seq"] == 0 => {
                *payload = json!({"type":"event","seq":0,"event":"plugins.surface_event",
                    "data":{"plugin_id":payload["data"]["plugin_id"],"kind":"toast","params":{"message":message}}});
            }
            Some("auth.ok") => payload["missed_events"] = json!([]),
            _ => return None,
        }
        text = frame.to_string();
        if text.len() > MAX_WIRE_BYTES {
            return None;
        }
    }
    Some(text)
}

pub(crate) async fn send<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    text: String,
) -> Result<(), &'static str> {
    match timeout(IO_TIMEOUT, socket.send(Message::Text(text.into()))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err("peer_closed"),
        Err(_) => Err("write_timeout"),
    }
}

pub(crate) fn timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    #[test]
    fn endpoint_escapes_credentials_and_uses_the_relay_origin() {
        let config = Config {
            url: parse_url(" wss://relay.example:8443/ ").unwrap(),
            host_id: "mac-test".into(),
            host_key: "a b&c".into(),
            access: "x/+?=".into(),
        };
        assert_eq!(
            config.endpoint().as_str(),
            "wss://relay.example:8443/ws/host?host_id=mac-test&host_key=a+b%26c&access=x%2F%2B%3F%3D"
        );
        assert!(parse_url("ws://[::1]:9000").is_some());
        assert!(parse_url("ws://203.0.113.10:8787").is_some());
        assert!(parse_url("http://relay.example").is_none());
        assert!(parse_url("wss://alice:pass@relay.example").is_none());
        assert!(parse_url("wss://relay.example/path").is_none());
        assert!(parse_url("wss://relay.example?access=abc").is_none());
    }

    #[tokio::test]
    async fn reconnect_drops_the_old_outgoing_channel() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tx, mut events) = mpsc::channel(8);
        let worker = tokio::spawn(run(
            Config {
                url: parse_url(&format!("ws://{}", listener.local_addr().unwrap())).unwrap(),
                host_id: "mac-test".into(),
                host_key: "test-key".into(),
                access: String::new(),
            },
            tx,
        ));

        timeout(Duration::from_secs(8), async {
            let mut old_outgoing: Option<mpsc::Sender<Value>> = None;
            for reply in ["first", "second"] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut relay = accept_async(stream).await.unwrap();
                let ready = json!({"type": "relay.host_ready", "host_id": "mac-test"});
                relay.send(Message::Text(ready.to_string().into())).await.unwrap();
                let Some(Event::Ready { outgoing }) = events.recv().await else {
                    panic!("expected ready on the new socket");
                };
                if let Some(old) = old_outgoing.as_ref() {
                    assert!(!outgoing.same_channel(old));
                    assert!(old.is_closed());
                }
                let request = json!({"type": "relay.forward", "conn_id": "conn", "payload": {"request": reply}});
                relay.send(Message::Text(request.to_string().into())).await.unwrap();
                let Some(Event::Forward { conn_id, payload }) = events.recv().await else {
                    panic!("expected a forwarded payload");
                };
                assert_eq!(conn_id, ConnKey::Relay("conn".into()));
                assert_eq!(payload, json!({"request": reply}));
                let response = json!({"type": "relay.forward", "conn_id": "conn", "payload": {"response": reply}});
                outgoing.send(response.clone()).await.unwrap();
                assert_eq!(relay.next().await.unwrap().unwrap().into_text().unwrap(), response.to_string());
                relay.send(Message::Close(None)).await.unwrap();
                assert!(matches!(events.recv().await, Some(Event::Disconnected)));
                assert!(outgoing.send(response).await.is_err());
                old_outgoing = Some(outgoing);
            }
        })
        .await
        .expect("relay did not reconnect");

        worker.abort();
    }
}

#[cfg(test)]
#[test]
fn wire_limit_includes_envelope_and_multibyte_text() {
    let frame =
        json!({"type":"relay.forward","payload":{"type":"rpc.res","id":"r","ok":true,"result":""}});
    let remaining = MAX_WIRE_BYTES - frame.to_string().len();
    let mut full = frame;
    full["payload"]["result"] = Value::String("a".repeat(remaining));
    let text = encode(full).unwrap();
    assert_eq!(text.len(), MAX_WIRE_BYTES);
    let large = "字".repeat(MAX_WIRE_BYTES / 3);
    for payload in [
        json!({"type":"rpc.res","id":"r","result":large}),
        json!({"type":"auth.ok","missed_events":[large]}),
        json!({"type":"event","seq":0,"data":{"plugin_id":"demo","view":large}}),
    ] {
        let text = encode(json!({"type":"relay.forward","payload":payload})).unwrap();
        let result: Value = serde_json::from_str(&text).unwrap();
        let small = &result["payload"];
        match payload["type"].as_str().unwrap() {
            "rpc.res" => assert_eq!(small["error"]["code"], "payload_too_large"),
            "auth.ok" => assert_eq!(small["missed_events"], json!([])),
            _ => assert_eq!(small["data"]["kind"], "toast"),
        }
    }
}
