mod wire;

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{
        Query, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, Utf8Bytes, WebSocket, close_code},
    },
    http::{HeaderMap, Method, Request, StatusCode, header},
    response::Response,
    routing::get,
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch},
    time::timeout,
};
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use uuid::Uuid;
use wire::{FrameType, Incoming, Outgoing};

const MAX_MESSAGE_SIZE: usize = 8 * 1024 * 1024;
const OUTBOX_CAPACITY: usize = 16;
// Allow a maximum-sized frame, its added conn_id, and small membership updates.
const OUTBOX_BYTES: usize = MAX_MESSAGE_SIZE + 4096;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

type KeyDigest = [u8; 32];
type Rooms = HashMap<String, Room>;

#[derive(Clone)]
struct Relay {
    rooms: Arc<Mutex<Rooms>>,
    access_token: Option<KeyDigest>,
}

#[derive(Default)]
struct Room {
    host_key: Option<KeyDigest>,
    pending_hosts: usize,
    host: Option<Host>,
    clients: HashMap<Uuid, Peer>,
}

struct Host {
    id: Uuid,
    peer: Peer,
}

struct Peer {
    outbox: mpsc::Sender<(Utf8Bytes, OwnedSemaphorePermit)>,
    outbox_bytes: Arc<Semaphore>,
    close: watch::Sender<Option<(u16, &'static str)>>,
}

impl Peer {
    fn send(&self, text: Utf8Bytes) {
        if let Ok(permit) = self
            .outbox_bytes
            .clone()
            .try_acquire_many_owned(text.len() as u32)
        {
            match self.outbox.try_send((text, permit)) {
                Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => return,
                Err(mpsc::error::TrySendError::Full(_)) => {}
            }
        }
        self.close
            .send_replace(Some((close_code::AGAIN, "outbound queue full")));
    }
}

// Reserve the key during the HTTP handshake, even before the first socket is active.
// Axum drops this guard on a failed upgrade and leaves the active host untouched.
struct HostPermit {
    relay: Relay,
    host_id: String,
}

impl Drop for HostPermit {
    fn drop(&mut self) {
        let mut rooms = self.relay.rooms.lock().unwrap();
        rooms.get_mut(&self.host_id).unwrap().pending_hosts -= 1;
        prune_room(&mut rooms, &self.host_id);
    }
}

fn prune_room(rooms: &mut Rooms, host_id: &str) {
    let room = rooms.get_mut(host_id).unwrap();
    if room.host.is_none() && room.pending_hosts == 0 {
        room.host_key = None;
        if room.clients.is_empty() {
            rooms.remove(host_id);
        }
    }
}

#[derive(Deserialize)]
struct ConnectQuery {
    host_id: String,
    host_key: Option<String>,
    access: Option<String>,
}

pub fn router(access_token: Option<String>) -> Router {
    let relay = Relay {
        rooms: Arc::default(),
        access_token: access_token.as_deref().map(digest),
    };
    Router::new()
        .route("/healthz", get(healthz))
        .route("/ws/host", get(connect_host))
        .route("/ws/client", get(connect_client))
        .layer(
            CorsLayer::new()
                .allow_origin(tower_http::cors::Any)
                .allow_methods([Method::GET])
                .allow_headers([header::AUTHORIZATION]),
        )
        // The WebSocket query string can contain both host and access credentials.
        .layer(TraceLayer::new_for_http().make_span_with(|request: &Request<_>| {
            tracing::debug_span!("http", method = %request.method(), path = request.uri().path())
        }))
        .with_state(relay)
}

async fn healthz() -> Json<serde_json::Value> {
    Json(json!({"ok": true, "service": "tether-relay", "version": env!("CARGO_PKG_VERSION")}))
}

fn digest(value: &str) -> KeyDigest {
    Sha256::digest(value.as_bytes()).into()
}

impl Relay {
    fn authorize(&self, query: &ConnectQuery, headers: &HeaderMap) -> Result<(), StatusCode> {
        let id = query.host_id.as_bytes();
        if !(6..=64).contains(&id.len())
            || !id
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(StatusCode::BAD_REQUEST);
        }

        if let Some(expected) = &self.access_token {
            let bearer = headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|header| header.split_once(' '))
                .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
                .map(|(_, token)| token.trim_start_matches(' '));
            if ![query.access.as_deref(), bearer]
                .into_iter()
                .flatten()
                .any(|token| bool::from(digest(token).ct_eq(expected)))
            {
                return Err(StatusCode::UNAUTHORIZED);
            }
        }
        Ok(())
    }

    fn reserve_host(&self, host_id: &str, host_key: &str) -> Result<HostPermit, StatusCode> {
        let key = digest(host_key);
        let mut rooms = self.rooms.lock().unwrap();
        let room = rooms.entry(host_id.to_owned()).or_default();
        if room
            .host_key
            .is_some_and(|expected| !bool::from(key.ct_eq(&expected)))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        room.host_key = Some(key);
        room.pending_hosts += 1;
        Ok(HostPermit {
            relay: self.clone(),
            host_id: host_id.to_owned(),
        })
    }
}

fn configure_ws(ws: WebSocketUpgrade) -> WebSocketUpgrade {
    ws.read_buffer_size(4096)
        .max_message_size(MAX_MESSAGE_SIZE)
        .max_frame_size(MAX_MESSAGE_SIZE)
}

async fn connect_host(
    State(relay): State<Relay>,
    Query(query): Query<ConnectQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    relay.authorize(&query, &headers)?;
    let key = query
        .host_key
        .as_deref()
        .filter(|key| !key.is_empty())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let permit = relay.reserve_host(&query.host_id, key)?;
    Ok(configure_ws(ws)
        .on_upgrade(move |socket| run_socket(socket, relay, query.host_id, Some(permit))))
}

async fn connect_client(
    State(relay): State<Relay>,
    Query(query): Query<ConnectQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    relay.authorize(&query, &headers)?;
    Ok(configure_ws(ws).on_upgrade(move |socket| run_socket(socket, relay, query.host_id, None)))
}

async fn run_socket(
    mut socket: WebSocket,
    relay: Relay,
    host_id: String,
    permit: Option<HostPermit>,
) {
    let is_host = permit.is_some();
    let id = Uuid::new_v4();
    let (outbox, mut outbound) = mpsc::channel(OUTBOX_CAPACITY);
    let (close, mut closed) = watch::channel(None);
    let peer = Peer {
        outbox,
        outbox_bytes: Arc::new(Semaphore::new(OUTBOX_BYTES)),
        close,
    };

    // Register and enqueue membership updates under one lock so they stay in order.
    let (initial, existing_clients) = {
        let mut rooms = relay.rooms.lock().unwrap();
        let room = rooms.entry(host_id.clone()).or_default();
        if is_host {
            if let Some(old) = room.host.replace(Host { id, peer }) {
                old.peer
                    .close
                    .send_replace(Some((close_code::NORMAL, "host connection replaced")));
            }
            let status = Outgoing::HostStatus {
                host_id: &host_id,
                online: true,
            }
            .text();
            for client in room.clients.values() {
                client.send(status.clone());
            }
            (
                Outgoing::HostReady { host_id: &host_id },
                room.clients.keys().copied().collect::<Vec<_>>(),
            )
        } else {
            let online = room.host.is_some();
            room.clients.insert(id, peer);
            if let Some(host) = &room.host {
                host.peer
                    .send(Outgoing::ClientConnected { conn_id: id }.text());
            }
            (
                Outgoing::HostStatus {
                    host_id: &host_id,
                    online,
                },
                Vec::new(),
            )
        }
    };
    drop(permit);

    let run = async {
        socket.send(Message::Text(initial.text())).await?;
        for conn_id in existing_clients {
            socket
                .send(Message::Text(Outgoing::ClientConnected { conn_id }.text()))
                .await?;
        }
        loop {
            tokio::select! {
                message = socket.recv() => match message {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(pong) = relay.handle_message(&host_id, is_host, id, text.as_str()) {
                            socket.send(Message::Text(pong)).await?;
                        }
                    }
                    Some(Ok(Message::Close(_))) => {
                        // Poll once more so tungstenite flushes its automatic close reply.
                        let _ = timeout(CLOSE_TIMEOUT, socket.recv()).await;
                        break;
                    }
                    None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                Some((text, _permit)) = outbound.recv() => socket.send(Message::Text(text)).await?,
            }
        }
        Ok::<(), axum::Error>(())
    };
    let close = tokio::select! {
        biased;
        _ = closed.changed() => *closed.borrow(),
        _ = run => None,
    };
    drop(outbound);

    {
        let mut rooms = relay.rooms.lock().unwrap();
        if let Some(room) = rooms.get_mut(&host_id) {
            if !is_host {
                room.clients.remove(&id);
                if let Some(host) = &room.host {
                    host.peer
                        .send(Outgoing::ClientDisconnected { conn_id: id }.text());
                }
            } else if room.host.as_ref().is_some_and(|host| host.id == id) {
                room.host = None;
                let status = Outgoing::HostStatus {
                    host_id: &host_id,
                    online: false,
                }
                .text();
                for client in room.clients.values() {
                    client.send(status.clone());
                }
            }
            prune_room(&mut rooms, &host_id);
        }
    }

    if let Some((code, reason)) = close {
        let _ = timeout(CLOSE_TIMEOUT, async {
            socket
                .send(Message::Close(Some(CloseFrame {
                    code,
                    reason: reason.into(),
                })))
                .await?;
            while let Some(Ok(message)) = socket.recv().await {
                if matches!(message, Message::Close(_)) {
                    break;
                }
            }
            Ok::<(), axum::Error>(())
        })
        .await;
    }
}

enum Destination {
    Host,
    Client(Uuid),
    Broadcast(Option<HashSet<Uuid>>),
}

impl Relay {
    fn handle_message(
        &self,
        host_id: &str,
        is_host: bool,
        id: Uuid,
        text: &str,
    ) -> Option<Utf8Bytes> {
        let frame: Incoming<'_> = serde_json::from_str(text).ok()?;
        let destination = match frame.kind {
            FrameType::Ping => {
                let relay_ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis();
                return Some(
                    Outgoing::Pong {
                        ts: frame.ts?,
                        relay_ts,
                    }
                    .text(),
                );
            }
            FrameType::Forward if !is_host => Destination::Host,
            FrameType::Forward => {
                Destination::Client(serde_json::from_str(frame.conn_id?.get()).ok()?)
            }
            FrameType::Broadcast if is_host => {
                let targets = match frame.conn_ids {
                    Some(ids) => Some(
                        serde_json::from_str::<Vec<String>>(ids.get())
                            .ok()?
                            .iter()
                            .filter_map(|id| Uuid::parse_str(id).ok())
                            .collect(),
                    ),
                    None => None,
                };
                Destination::Broadcast(targets)
            }
            FrameType::Broadcast => return None,
        };

        let outgoing = Outgoing::Forward {
            conn_id: (!is_host).then_some(id),
            payload: frame.payload?,
        };
        let rooms = self.rooms.lock().unwrap();
        let room = rooms.get(host_id)?;
        if is_host && room.host.as_ref().is_none_or(|host| host.id != id) {
            return None;
        }
        match destination {
            Destination::Host => room.host.as_ref()?.peer.send(outgoing.text()),
            Destination::Client(id) => room.clients.get(&id)?.send(outgoing.text()),
            Destination::Broadcast(Some(ids)) => {
                let text = outgoing.text();
                for client in ids.iter().filter_map(|id| room.clients.get(id)) {
                    client.send(text.clone());
                }
            }
            Destination::Broadcast(None) => {
                let text = outgoing.text();
                for client in room.clients.values() {
                    client.send(text.clone());
                }
            }
        }
        None
    }
}
