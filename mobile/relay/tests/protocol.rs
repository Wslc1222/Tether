use std::{
    net::{Ipv4Addr, SocketAddr},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::http::{StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::timeout,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Error, Message, client::IntoClientRequest},
};
use uuid::Uuid;

const DEADLINE: Duration = Duration::from_secs(5);
const HOST: &str = "mac-test_01";
const OTHER_HOST: &str = "mac-test_02";
const HOST_PATH: &str = "/ws/host?host_id=mac-test_01&host_key=test-key";
const CLIENT_PATH: &str = "/ws/client?host_id=mac-test_01";

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Relay {
    address: SocketAddr,
    server: JoinHandle<()>,
}

impl Relay {
    async fn start(access_token: Option<&str>) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = tether_relay::router(access_token.map(str::to_owned));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { address, server }
    }

    async fn connect(&self, path: &str, authorization: Option<&str>) -> Result<Socket, Error> {
        let mut request = format!("ws://{}{}", self.address, path)
            .into_client_request()
            .unwrap();
        if let Some(value) = authorization {
            request
                .headers_mut()
                .insert(header::AUTHORIZATION, value.parse().unwrap());
        }
        timeout(DEADLINE, connect_async(request))
            .await
            .expect("WebSocket upgrade timed out")
            .map(|(socket, _)| socket)
    }

    async fn reject(&self, path: &str, authorization: Option<&str>, status: StatusCode) {
        match self.connect(path, authorization).await {
            Err(Error::Http(response)) => assert_eq!(response.status(), status, "{path}"),
            result => panic!("expected HTTP {status} for {path}, got {result:?}"),
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn receive(socket: &mut Socket) -> Value {
    let message = timeout(DEADLINE, socket.next())
        .await
        .expect("relay frame timed out")
        .expect("WebSocket ended")
        .expect("WebSocket read failed");
    let Message::Text(text) = message else {
        panic!("expected relay JSON, got {message:?}");
    };
    serde_json::from_str(&text).unwrap()
}

async fn send(socket: &mut Socket, frame: Value) {
    timeout(
        DEADLINE,
        socket.send(Message::Text(frame.to_string().into())),
    )
    .await
    .expect("WebSocket write timed out")
    .unwrap();
}

async fn expect_host_status(socket: &mut Socket, host_id: &str, online: bool) {
    assert_eq!(
        receive(socket).await,
        json!({"type": "relay.host_status", "host_id": host_id, "online": online})
    );
}

async fn expect_host_ready(socket: &mut Socket, host_id: &str) {
    assert_eq!(
        receive(socket).await,
        json!({"type": "relay.host_ready", "host_id": host_id})
    );
}

async fn receive_connected(socket: &mut Socket) -> String {
    let frame = receive(socket).await;
    let conn_id = frame["conn_id"].as_str().expect("missing conn_id");
    Uuid::parse_str(conn_id).expect("conn_id must be a UUID");
    assert_eq!(
        frame,
        json!({"type": "relay.client_connected", "conn_id": conn_id})
    );
    conn_id.to_owned()
}

async fn expect_pong(socket: &mut Socket) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    send(socket, json!({"type": "relay.ping", "ts": ts})).await;
    let pong = receive(socket).await;
    let relay_ts = pong["relay_ts"].as_u64().expect("missing relay timestamp");
    assert_eq!(
        pong,
        json!({"type": "relay.pong", "ts": ts, "relay_ts": relay_ts})
    );
    assert!(
        (ts..=ts + DEADLINE.as_millis() as u64).contains(&relay_ts),
        "relay timestamp {relay_ts} differs from request timestamp {ts}"
    );
}

#[tokio::test]
async fn health_check_has_exact_service_metadata() {
    let relay = Relay::start(Some("test-token")).await;
    let mut tcp = TcpStream::connect(relay.address).await.unwrap();
    tcp.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    timeout(DEADLINE, tcp.read_to_string(&mut response))
        .await
        .unwrap()
        .unwrap();
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(headers.starts_with("HTTP/1.1 200 "), "{headers}");
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap(),
        json!({"ok": true, "service": "tether-relay", "version": "0.1.0"})
    );
}

#[tokio::test]
async fn validates_host_id_and_requires_nonempty_host_key() {
    let relay = Relay::start(None).await;
    for invalid in ["", "short", "bad.host", "bad%2Fhost", &"a".repeat(65)] {
        relay
            .reject(
                &format!("/ws/host?host_id={invalid}&host_key=test-key"),
                None,
                StatusCode::BAD_REQUEST,
            )
            .await;
        relay
            .reject(
                &format!("/ws/client?host_id={invalid}"),
                None,
                StatusCode::BAD_REQUEST,
            )
            .await;
    }
    for path in [
        "/ws/host?host_id=mac-test_01&host_key=",
        "/ws/host?host_id=mac-test_01",
        "/ws/client",
    ] {
        relay.reject(path, None, StatusCode::BAD_REQUEST).await;
    }

    for valid in ["a_B-12", &"Z".repeat(64)] {
        let mut host = relay
            .connect(&format!("/ws/host?host_id={valid}&host_key=k"), None)
            .await
            .unwrap();
        expect_host_ready(&mut host, valid).await;
        let mut client = relay
            .connect(&format!("/ws/client?host_id={valid}"), None)
            .await
            .unwrap();
        send(&mut client, json!({"type": "relay.ping", "ts": 7})).await;
        expect_host_status(&mut client, valid, true).await;
        assert_eq!(receive(&mut client).await["type"], "relay.pong");
        receive_connected(&mut host).await;
    }
}

#[tokio::test]
async fn host_status_and_membership_survive_same_key_takeover() {
    let relay = Relay::start(None).await;
    let mut first = relay.connect(CLIENT_PATH, None).await.unwrap();
    expect_host_status(&mut first, HOST, false).await;
    let mut old_host = relay.connect(HOST_PATH, None).await.unwrap();
    expect_host_ready(&mut old_host, HOST).await;
    expect_host_status(&mut first, HOST, true).await;
    let first_id = receive_connected(&mut old_host).await;

    let mut second = relay.connect(CLIENT_PATH, None).await.unwrap();
    expect_host_status(&mut second, HOST, true).await;
    let second_id = receive_connected(&mut old_host).await;
    assert_ne!(first_id, second_id);
    relay
        .reject(
            "/ws/host?host_id=mac-test_01&host_key=wrong",
            None,
            StatusCode::FORBIDDEN,
        )
        .await;
    expect_pong(&mut old_host).await;

    let mut new_host = relay.connect(HOST_PATH, None).await.unwrap();
    expect_host_ready(&mut new_host, HOST).await;
    assert!(matches!(
        timeout(DEADLINE, old_host.next()).await.unwrap(),
        Some(Ok(Message::Close(_)))
    ));
    old_host.flush().await.unwrap();
    expect_host_status(&mut first, HOST, true).await;
    expect_host_status(&mut second, HOST, true).await;
    let mut replayed = [
        receive_connected(&mut new_host).await,
        receive_connected(&mut new_host).await,
    ];
    replayed.sort();
    let mut existing = [first_id.clone(), second_id.clone()];
    existing.sort();
    assert_eq!(replayed, existing);

    send(
        &mut first,
        json!({"type": "relay.forward", "payload": {"after_takeover": true}}),
    )
    .await;
    assert_eq!(
        receive(&mut new_host).await,
        json!({"type": "relay.forward", "conn_id": first_id, "payload": {"after_takeover": true}})
    );
    expect_pong(&mut first).await;
    second.close(None).await.unwrap();
    assert_eq!(
        receive(&mut new_host).await,
        json!({"type": "relay.client_disconnected", "conn_id": second_id})
    );
    new_host.close(None).await.unwrap();
    expect_host_status(&mut first, HOST, false).await;
}

#[tokio::test]
async fn authenticates_both_websocket_routes_by_query_or_bearer() {
    let relay = Relay::start(Some("test-token")).await;
    for path in [HOST_PATH, CLIENT_PATH] {
        relay.reject(path, None, StatusCode::UNAUTHORIZED).await;
        relay
            .reject(
                &format!("{path}&access=wrong"),
                None,
                StatusCode::UNAUTHORIZED,
            )
            .await;
        for authorization in ["Bearer wrong", "Basic test-token"] {
            relay
                .reject(path, Some(authorization), StatusCode::UNAUTHORIZED)
                .await;
        }
    }

    let mut query_host = relay
        .connect(&format!("{HOST_PATH}&access=test-token"), None)
        .await
        .unwrap();
    expect_host_ready(&mut query_host, HOST).await;
    let mut header_client = relay
        .connect(CLIENT_PATH, Some("Bearer test-token"))
        .await
        .unwrap();
    expect_host_status(&mut header_client, HOST, true).await;
    receive_connected(&mut query_host).await;

    let mut header_host = relay
        .connect(HOST_PATH, Some("Bearer test-token"))
        .await
        .unwrap();
    expect_host_ready(&mut header_host, HOST).await;
    receive_connected(&mut header_host).await;
    let mut query_client = relay
        .connect(&format!("{CLIENT_PATH}&access=test-token"), None)
        .await
        .unwrap();
    expect_host_status(&mut query_client, HOST, true).await;
    receive_connected(&mut header_host).await;
}

#[tokio::test]
async fn forwards_and_broadcasts_only_to_the_intended_clients() {
    let relay = Relay::start(None).await;
    let mut host = relay.connect(HOST_PATH, None).await.unwrap();
    expect_host_ready(&mut host, HOST).await;
    let mut first = relay.connect(CLIENT_PATH, None).await.unwrap();
    expect_host_status(&mut first, HOST, true).await;
    let first_id = receive_connected(&mut host).await;
    let mut second = relay.connect(CLIENT_PATH, None).await.unwrap();
    expect_host_status(&mut second, HOST, true).await;
    let second_id = receive_connected(&mut host).await;

    let mut other_host = relay
        .connect("/ws/host?host_id=mac-test_02&host_key=other-key", None)
        .await
        .unwrap();
    expect_host_ready(&mut other_host, OTHER_HOST).await;
    let mut other_client = relay
        .connect("/ws/client?host_id=mac-test_02", None)
        .await
        .unwrap();
    expect_host_status(&mut other_client, OTHER_HOST, true).await;
    let other_id = receive_connected(&mut other_host).await;

    expect_pong(&mut host).await;
    expect_pong(&mut first).await;
    let request = json!({"type": "rpc.req", "params": {"conn_id": "inside-payload"}});
    send(
        &mut first,
        json!({"type": "relay.forward", "conn_id": second_id, "payload": request}),
    )
    .await;
    assert_eq!(
        receive(&mut host).await,
        json!({"type": "relay.forward", "conn_id": first_id, "payload": request})
    );
    send(
        &mut host,
        json!({"type": "relay.forward", "conn_id": first_id, "payload": {"reply": 1}}),
    )
    .await;
    assert_eq!(
        receive(&mut first).await,
        json!({"type": "relay.forward", "payload": {"reply": 1}})
    );
    send(
        &mut host,
        json!({"type": "relay.forward", "conn_id": other_id, "payload": {"invalid": true}}),
    )
    .await;
    send(
        &mut host,
        json!({"type": "relay.broadcast", "conn_ids": [second_id, other_id], "payload": {"selected": true}}),
    )
    .await;
    assert_eq!(
        receive(&mut second).await,
        json!({"type": "relay.forward", "payload": {"selected": true}})
    );
    send(
        &mut host,
        json!({"type": "relay.broadcast", "conn_ids": [], "payload": {"invalid": true}}),
    )
    .await;
    send(
        &mut host,
        json!({"type": "relay.broadcast", "conn_ids": null, "payload": {"invalid": true}}),
    )
    .await;
    send(
        &mut host,
        json!({"type": "relay.broadcast", "payload": {"all": true}}),
    )
    .await;
    let all = json!({"type": "relay.forward", "payload": {"all": true}});
    assert_eq!(receive(&mut first).await, all);
    assert_eq!(receive(&mut second).await, all);
    expect_pong(&mut other_client).await;
    assert!(
        timeout(Duration::from_millis(100), other_client.next())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn accepts_messages_at_eight_mib_and_rejects_larger_messages() {
    const MAX: usize = 8 * 1024 * 1024;
    let relay = Relay::start(None).await;
    let mut host = relay.connect(HOST_PATH, None).await.unwrap();
    expect_host_ready(&mut host, HOST).await;
    let mut client = relay.connect(CLIENT_PATH, None).await.unwrap();
    expect_host_status(&mut client, HOST, true).await;
    let conn_id = receive_connected(&mut host).await;

    let mut frame = r#"{"type":"relay.forward","payload":{"image":""#.to_owned();
    let end = r#""}}"#;
    let image_size = MAX - frame.len() - end.len();
    frame.extend(std::iter::repeat_n('a', image_size));
    frame.push_str(end);
    assert_eq!(frame.len(), MAX);
    timeout(DEADLINE, client.send(Message::Text(frame.clone().into())))
        .await
        .unwrap()
        .unwrap();
    let forwarded = receive(&mut host).await;
    assert_eq!(forwarded["type"], "relay.forward");
    assert_eq!(forwarded["conn_id"], conn_id);
    let image = forwarded["payload"]["image"].as_str().unwrap();
    assert_eq!(image.len(), image_size);
    assert!(image.bytes().all(|byte| byte == b'a'));

    frame.push(' ');
    assert_eq!(frame.len(), MAX + 1);
    let _ = timeout(DEADLINE, client.send(Message::Text(frame.into())))
        .await
        .expect("oversized WebSocket write timed out");
    assert!(matches!(
        timeout(DEADLINE, client.next()).await.unwrap(),
        Some(Ok(Message::Close(_))) | Some(Err(_)) | None
    ));
    assert_eq!(
        receive(&mut host).await,
        json!({"type": "relay.client_disconnected", "conn_id": conn_id})
    );
}
