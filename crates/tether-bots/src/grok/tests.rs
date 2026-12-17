use super::*;
use crate::{BotConnectionState, BotManager, MemorySecretStore};
use std::{fs, io, path::Path, time::Duration};
use tether_core::SqliteStore;
use tokio::time::{sleep, timeout};

const WAIT: Duration = Duration::from_secs(5);

#[tokio::test]
async fn supervises_the_optional_tunnel_and_cleans_descendants() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let adapter: Arc<dyn BotAdapter> = Arc::new(GrokBotAdapter::new(runtime));
    let manager = BotManager::open(
        directory.path().join("bots.json"),
        Arc::new(MemorySecretStore::default()),
        [adapter],
    )
    .unwrap();
    manager
        .set_config_value(
            "grok",
            "bearer_token",
            Some(BotConfigValue::Text("synthetic-bearer".into())),
        )
        .unwrap();
    check_tunnel(&manager, directory.path(), "grok", "").await;
}

pub(crate) async fn check_tunnel(manager: &BotManager, directory: &Path, id: &str, suffix: &str) {
    let script = directory.join("tunnel fixture.sh");
    let state = directory.join("state");
    let exit = directory.join("exit");
    fs::write(
        &script,
        r#"
for host in 127.0.0.1 localhost ::1; do
    case ",$NO_PROXY," in *",$host,"*) ;; *) exit 2 ;; esac
    case ",$no_proxy," in *",$host,"*) ;; *) exit 3 ;; esac
done
test -z "$TETHER_MCP_AUTHORIZATION" || exit 4
case "$TETHER_MCP_BASE_URL" in http://127.0.0.1:*) ;; *) exit 5 ;; esac
/bin/sleep 90 &
printf '%s\n%s\n%s\n' "$$" "$!" "$TETHER_MCP_BASE_URL" > "$1.tmp"
/bin/mv "$1.tmp" "$1"
while [ ! -f "$2" ]; do /bin/sleep 0.02; done
exit 17
"#,
    )
    .unwrap();
    let argv = shlex::try_join([
        "/bin/sh",
        script.to_str().unwrap(),
        state.to_str().unwrap(),
        exit.to_str().unwrap(),
    ])
    .unwrap();
    manager
        .set_config_value(id, "tunnel_command", Some(BotConfigValue::Text(argv)))
        .unwrap();
    let mut status = manager.subscribe_status(id).unwrap();

    manager.connect(id).await.unwrap();
    let (pids, base_url) = wait_tunnel(&state).await;
    assert_eq!(status.borrow().state, BotConnectionState::LocalReady);
    assert_eq!(
        status.borrow().detail.as_deref(),
        Some(format!("本地 MCP 已监听 {base_url}/mcp{suffix}").as_str())
    );
    manager.disconnect(id).await.unwrap();
    assert_eq!(status.borrow().state, BotConnectionState::Disconnected);
    assert_gone(pids).await;

    fs::remove_file(&state).unwrap();
    manager.connect(id).await.unwrap();
    let (pids, _) = wait_tunnel(&state).await;
    fs::write(&exit, "").unwrap();
    let failed = timeout(
        WAIT,
        status.wait_for(|status| status.state == BotConnectionState::Error),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert!(failed
        .detail
        .as_deref()
        .unwrap()
        .contains("exit status: 17"));
    assert_gone(pids).await;
    manager.disconnect(id).await.unwrap();
}

async fn wait_tunnel(path: &Path) -> ([libc::pid_t; 2], String) {
    let record = timeout(WAIT, async {
        loop {
            match fs::read_to_string(path) {
                Ok(record) => break record,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    sleep(Duration::from_millis(20)).await
                }
                Err(error) => panic!("无法读取测试隧道状态（{error}）"),
            }
        }
    })
    .await
    .unwrap();
    let mut lines = record.lines();
    let pids = std::array::from_fn(|_| lines.next().unwrap().parse().unwrap());
    (pids, lines.next().unwrap().into())
}

async fn assert_gone(pids: [libc::pid_t; 2]) {
    timeout(WAIT, async {
        for pid in pids {
            while unsafe { libc::kill(pid, 0) } == 0 {
                sleep(Duration::from_millis(20)).await;
            }
        }
    })
    .await
    .unwrap();
}
