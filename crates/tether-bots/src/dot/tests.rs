use super::*;
use crate::{mcp::tests::TestClient, BotManager, MemorySecretStore};
use std::{fs, os::unix::fs::PermissionsExt, time::Instant};
use tether_core::SqliteStore;

const WAIT: Duration = Duration::from_secs(10);
const TOKEN: &str = "synthetic-dot-bearer";

#[test]
fn dot_web_defaults_to_home_with_a_presentation() {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let adapter = DotBotAdapter::new(runtime);
    let descriptor = adapter.descriptor();
    let home = "https://chatgpt.com/dots/home";
    assert_eq!(descriptor.web_url.as_deref(), Some(home));
    assert_eq!(
        descriptor
            .fields
            .iter()
            .find(|field| field.id == "web_url")
            .and_then(|field| field.default.as_ref()),
        Some(&BotConfigValue::Text(home.into()))
    );
    assert_eq!(
        descriptor.web_presentation,
        Some(BotWebPresentation {
            route_prefix: Some(Cow::Borrowed("/dots/")),
            excluded_routes: Cow::Borrowed(&[
                Cow::Borrowed("/login"),
                Cow::Borrowed("/settings"),
                Cow::Borrowed("/dots/login"),
                Cow::Borrowed("/dots/settings"),
            ]),
            target: Cow::Borrowed("aside.app-shell-left-panel"),
            content: Cow::Borrowed("main[data-app-shell-main-surface]"),
            required: Cow::Borrowed(&[
                Cow::Borrowed("aside.app-shell-left-panel #app-shell-sidebar"),
                Cow::Borrowed("#app-shell-sidebar nav[data-app-navigation-rail='true']"),
            ]),
            flush_overlay: None,
            collapse_variable: Some(Cow::Borrowed("--app-shell-left-panel-width")),
        })
    );
}

const TUNNEL_FIXTURE: &str = r#"#!/bin/sh
root=$(/usr/bin/dirname "$0")
action=$1
shift
case "$action" in
run)
    test "$CONTROL_PLANE_API_KEY" = synthetic-dot-runtime || exit 3
    test "$TETHER_MCP_AUTHORIZATION" = 'Bearer synthetic-dot-bearer' || exit 4
    case "$*" in *synthetic-dot-runtime*|*synthetic-dot-bearer*) exit 5 ;; esac
    for host in 127.0.0.1 localhost ::1; do
        case ",$NO_PROXY," in *",$host,"*) ;; *) exit 6 ;; esac
        case ",$no_proxy," in *",$host,"*) ;; *) exit 7 ;; esac
    done
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --config) config=$2 ;;
            --control-plane.tunnel-id) tunnel_id=$2 ;;
            --control-plane.api-key) key_source=$2 ;;
            --mcp.server-url) mcp=$2 ;;
            --health.listen-addr) listen=$2 ;;
            --health.url-file) health=$2 ;;
            --mcp.extra-headers) request_header=$2 ;;
            --mcp.discovery-extra-headers) discovery_header=$2 ;;
            *) exit 8 ;;
        esac
        shift 2
    done
    test "$(/bin/cat "$config")" = '{}' || exit 9
    test "$tunnel_id" = tunnel_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa || exit 10
    test "$key_source" = env:CONTROL_PLANE_API_KEY || exit 11
    test "$listen" = 127.0.0.1:0 || exit 12
    test "$request_header" = Authorization:env:TETHER_MCP_AUTHORIZATION || exit 13
    test "$discovery_header" = Authorization:env:TETHER_MCP_AUTHORIZATION || exit 14
    case "$mcp" in channel=main,url=http://127.0.0.1:*/mcp) ;; *) exit 15 ;; esac

    count=1
    while [ -f "$root/run-$count" ]; do count=$((count + 1)); done
    /bin/sleep 90 &
    descendant=$!
    printf '%s\n' http://HEALTH_ADDR > "$health"
    printf '%s\n%s\n%s\n%s\n' "$$" "$descendant" "$mcp" "$health" > "$root/staging"
    /bin/mv "$root/staging" "$root/run-$count"
    while [ ! -f "$root/exit-$count" ]; do /bin/sleep 0.02; done
    exit 17
    ;;
*) exit 30 ;;
esac
"#;

#[tokio::test]
async fn connects_at_first_successful_poll_without_mcp_traffic_and_retries() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let binary = root.join("tunnel-client");
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let poll = root.join("poll");
    let admin = axum::Router::new()
        .route("/healthz", axum::routing::get(|| async { "ok" }))
        .route("/readyz", axum::routing::get(|| async { "ready" }))
        .route("/metrics", axum::routing::get(move || async move {
            let at = if poll.exists() { "1.78e+09" } else { "0" };
            format!("# TYPE commands_poll_last_successful_timestamp_seconds gauge\ncommands_poll_last_successful_timestamp_seconds{{channel=\"main\"}} {at}\n")
        }));
    let server = tokio::spawn(async move { axum::serve(listener, admin).await.unwrap() });
    fs::write(
        &binary,
        TUNNEL_FIXTURE.replace("HEALTH_ADDR", &address.to_string()),
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let adapter: Arc<dyn BotAdapter> = Arc::new(DotBotAdapter::with_binary(runtime, binary));
    let manager = BotManager::open(
        root.join("bots.json"),
        Arc::new(MemorySecretStore::default()),
        [adapter],
    )
    .unwrap();
    let mut status = manager.subscribe_status("dot").unwrap();
    assert_eq!(status.borrow().state, BotConnectionState::Disconnected);
    assert!(manager.connect("dot").await.is_err());
    for (key, value) in [
        ("tunnel_id", "tunnel_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ("runtime_key", "synthetic-dot-runtime"),
        ("bearer_token", TOKEN),
    ] {
        manager
            .set_config_value("dot", key, Some(BotConfigValue::Text(value.into())))
            .unwrap();
    }

    manager.connect("dot").await.unwrap();
    assert_eq!(status.borrow().state, BotConnectionState::LocalReady);
    let first = attempt(root, 1).await;
    wait_status(&mut status, |status| {
        status.state == BotConnectionState::LocalReady
            && status.detail.as_deref() == Some("等待 OpenAI 控制面成功轮询")
    })
    .await;
    fs::write(root.join("poll"), "").unwrap();
    let detail = format!("已连接控制面 · 隧道面板 http://{address}/ui");
    wait_status(&mut status, |status| {
        status.state == BotConnectionState::Connected && status.detail.as_ref() == Some(&detail)
    })
    .await;

    fs::remove_file(root.join("poll")).unwrap();
    assert!(tokio::time::timeout(
        PROBE_INTERVAL + Duration::from_secs(1),
        status.wait_for(|status| status.state == BotConnectionState::LocalReady),
    )
    .await
    .is_err());
    tokio::time::timeout(
        CONNECTED_PROBE_INTERVAL,
        status.wait_for(|status| status.state == BotConnectionState::LocalReady),
    )
    .await
    .unwrap()
    .unwrap();
    fs::write(root.join("poll"), "").unwrap();
    wait_status(&mut status, |status| {
        status.state == BotConnectionState::Connected
    })
    .await;

    let exit = Instant::now();
    fs::write(root.join("exit-1"), "").unwrap();
    wait_status(&mut status, |status| {
        status.state == BotConnectionState::LocalReady
            && status
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("0.5 秒后重连（1/5）"))
    })
    .await;
    let second = attempt(root, 2).await;
    assert!(exit.elapsed() >= RETRY_DELAY);
    assert_eq!(second.endpoint, first.endpoint);
    wait_gone(&first).await;
    wait_status(&mut status, |status| {
        status.state == BotConnectionState::Connected
    })
    .await;
    let mut client = TestClient::new(second.endpoint.clone(), Some(TOKEN));
    client.initialize().await;
    assert_eq!(
        client.call("list_workspaces", serde_json::json!({})).await["workspaces"],
        serde_json::json!([])
    );
    assert_eq!(status.borrow().state, BotConnectionState::Connected);

    let exit = Instant::now();
    fs::write(root.join("exit-2"), "").unwrap();
    wait_status(&mut status, |status| {
        status
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("1.0 秒后重连（2/5）"))
    })
    .await;
    let third = attempt(root, 3).await;
    assert!(exit.elapsed() >= RETRY_DELAY * 2);
    wait_gone(&second).await;
    manager.disconnect("dot").await.unwrap();
    assert_eq!(status.borrow().state, BotConnectionState::Disconnected);
    wait_gone(&third).await;
    server.abort();
    assert!(!third.health_path.exists());
    assert!(!root.join("run-4").exists());
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(1))
        .build()
        .unwrap();
    assert!(http
        .get(third.endpoint)
        .send()
        .await
        .unwrap_err()
        .is_connect());
}

struct Attempt {
    pid: libc::pid_t,
    descendant: libc::pid_t,
    endpoint: String,
    health_path: PathBuf,
}

async fn attempt(root: &Path, number: usize) -> Attempt {
    let path = root.join(format!("run-{number}"));
    let contents = tokio::time::timeout(WAIT, async {
        loop {
            match tokio::fs::read_to_string(&path).await {
                Ok(contents) => break contents,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => panic!("无法读取测试隧道进程记录: {error}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("测试隧道未启动第 {number} 次"));
    let mut lines = contents.lines();
    Attempt {
        pid: lines.next().unwrap().parse().unwrap(),
        descendant: lines.next().unwrap().parse().unwrap(),
        endpoint: lines
            .next()
            .unwrap()
            .strip_prefix("channel=main,url=")
            .unwrap()
            .into(),
        health_path: lines.next().unwrap().into(),
    }
}

async fn wait_status(
    status: &mut watch::Receiver<BotStatus>,
    predicate: impl Fn(&BotStatus) -> bool,
) {
    let result = tokio::time::timeout(WAIT, status.wait_for(predicate))
        .await
        .map(|result| result.map(drop));
    assert!(
        matches!(result, Ok(Ok(()))),
        "等待隧道状态失败，当前状态 {:?}",
        status.borrow()
    );
}

async fn wait_gone(attempt: &Attempt) {
    tokio::time::timeout(WAIT, async {
        for pid in [attempt.pid, attempt.descendant] {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    })
    .await
    .unwrap();
}
