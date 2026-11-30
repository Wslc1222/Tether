use std::borrow::Cow;
use std::{sync::Arc, time::Duration};

use tether_brains::{
    BrainAdapter, BrainConfig, BrainConfigField, BrainConfigFieldKind, BrainConfigValue,
    BrainConnectionState, BrainDescriptor, BrainError, BrainManager, BrainStatus,
    MemorySecretStore, SecretStore,
};
use tether_core::SessionEvent;
use tokio::sync::watch;

use super::{
    BrainWorker, BridgeStartup, BridgeUpdate, ConnectionAction, FieldChange, SavedFieldValue,
};

static TEST_BRAIN: BrainDescriptor = BrainDescriptor {
    id: Cow::Borrowed("test-bridge"),
    display_name: Cow::Borrowed("测试大脑"),
    web_url: None,
    web_presentation: None,
    web_notification: None,
    fields: Cow::Borrowed(&[
        BrainConfigField {
            id: Cow::Borrowed("address"),
            label: Cow::Borrowed("服务地址"),
            kind: BrainConfigFieldKind::Text,
            secret: false,
            required: false,
            default: None,
        },
        BrainConfigField {
            id: Cow::Borrowed("port"),
            label: Cow::Borrowed("端口"),
            kind: BrainConfigFieldKind::Port,
            secret: false,
            required: false,
            default: Some(BrainConfigValue::Port(0)),
        },
        BrainConfigField {
            id: Cow::Borrowed("credential"),
            label: Cow::Borrowed("凭据"),
            kind: BrainConfigFieldKind::Text,
            secret: true,
            required: false,
            default: None,
        },
    ]),
};

struct TestBrain(watch::Sender<BrainStatus>);

impl TestBrain {
    fn new() -> Self {
        Self(
            watch::channel(BrainStatus {
                brain_id: TEST_BRAIN.id.to_string(),
                display_name: TEST_BRAIN.display_name.to_string(),
                state: BrainConnectionState::Disconnected,
                detail: None,
            })
            .0,
        )
    }
}

#[async_trait::async_trait]
impl BrainAdapter for TestBrain {
    fn descriptor(&self) -> &'static BrainDescriptor {
        &TEST_BRAIN
    }

    fn subscribe_status(&self) -> watch::Receiver<BrainStatus> {
        self.0.subscribe()
    }

    async fn connect(self: Arc<Self>, _: BrainConfig) -> Result<(), BrainError> {
        self.0
            .send_modify(|status| status.state = BrainConnectionState::LocalReady);
        Ok(())
    }

    async fn disconnect(&self) -> Result<(), BrainError> {
        self.0
            .send_modify(|status| status.state = BrainConnectionState::Disconnected);
        Ok(())
    }

    fn push_event(&self, _: &SessionEvent) -> Result<(), BrainError> {
        Ok(())
    }
}

#[test]
fn bridge_form_validates_ports_and_saves_public_config() {
    let directory = tempfile::tempdir().unwrap();
    let manager = BrainManager::open(
        directory.path().join("brains.json"),
        Arc::new(MemorySecretStore::default()),
        [Arc::new(TestBrain::new()) as Arc<dyn BrainAdapter>],
    )
    .unwrap();
    let [address, port, _] = TEST_BRAIN.fields.as_ref() else {
        unreachable!()
    };
    let id = TEST_BRAIN.id.as_ref();
    let snapshot = manager.config(id).unwrap();
    let saved_address = SavedFieldValue::from_snapshot(address, &snapshot);
    let saved_port = SavedFieldValue::from_snapshot(port, &snapshot);
    assert_eq!(saved_address.input_text(), "");
    assert_eq!(saved_port.input_text(), "0");

    for input in ["-1", "+3", "65536", "12.5", "１２", "端口"] {
        assert!(FieldChange::from_input(port, &saved_port, input).is_err());
    }
    assert!(FieldChange::from_input(port, &saved_port, "0")
        .unwrap()
        .is_none());
    FieldChange::from_input(address, &saved_address, "localhost")
        .unwrap()
        .unwrap()
        .save(&manager, id)
        .unwrap();
    let saved_port = FieldChange::from_input(port, &saved_port, " 65535 ")
        .unwrap()
        .unwrap()
        .save(&manager, id)
        .unwrap();
    let snapshot = manager.config(id).unwrap();
    assert_eq!(
        snapshot.values[address.id.as_ref()],
        BrainConfigValue::Text("localhost".into())
    );
    assert_eq!(
        snapshot.values[port.id.as_ref()],
        BrainConfigValue::Port(65535)
    );
    FieldChange::from_input(port, &saved_port, "")
        .unwrap()
        .unwrap()
        .save(&manager, id)
        .unwrap();
    assert_eq!(
        manager.config(id).unwrap().values[port.id.as_ref()],
        BrainConfigValue::Port(0)
    );
}

#[test]
fn bridge_form_keeps_blank_secrets_and_only_clears_them_explicitly() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("brains.json");
    let secrets = Arc::new(MemorySecretStore::default());
    let manager = BrainManager::open(
        &path,
        secrets.clone(),
        [Arc::new(TestBrain::new()) as Arc<dyn BrainAdapter>],
    )
    .unwrap();
    let id = TEST_BRAIN.id.as_ref();
    let field = &TEST_BRAIN.fields[2];
    let account = format!("{id}.{}", field.id);
    secrets.set(&account, "previous").unwrap();
    let snapshot = manager.config(id).unwrap();
    let saved = SavedFieldValue::from_snapshot(field, &snapshot);
    assert!(matches!(
        saved,
        SavedFieldValue::Secret { configured: true }
    ));
    assert_eq!(saved.input_text(), "");
    assert!(!snapshot.values.contains_key(field.id.as_ref()));
    for input in ["", "  "] {
        assert!(FieldChange::from_input(field, &saved, input)
            .unwrap()
            .is_none());
    }
    assert_eq!(secrets.get(&account).unwrap().as_deref(), Some("previous"));

    let saved = FieldChange::from_input(field, &saved, "replacement")
        .unwrap()
        .unwrap()
        .save(&manager, id)
        .unwrap();
    assert!(matches!(
        saved,
        SavedFieldValue::Secret { configured: true }
    ));
    assert_eq!(saved.input_text(), "");
    assert_eq!(
        secrets.get(&account).unwrap().as_deref(),
        Some("replacement")
    );
    assert!(!path.exists());

    let cleared = FieldChange::clear(field).save(&manager, id).unwrap();
    assert!(matches!(
        cleared,
        SavedFieldValue::Secret { configured: false }
    ));
    assert_eq!(secrets.get(&account).unwrap(), None);
    assert!(!manager
        .config(id)
        .unwrap()
        .configured_secrets
        .contains(field.id.as_ref()));
}

#[tokio::test]
async fn bridge_worker_restarts_saved_connections_and_persists_explicit_disconnect() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("brains.json");
    let id = TEST_BRAIN.id.as_ref();
    let settings = |auto_connect| serde_json::json!({ id: {"auto_connect": auto_connect, "address": "localhost"} });
    std::fs::write(
        &path,
        serde_json::json!({ id: {"address": "localhost"} }).to_string(),
    )
    .unwrap();
    let adapter = Arc::new(TestBrain::new());
    let secrets = Arc::new(MemorySecretStore::default());
    secrets
        .set(&format!("{id}.credential"), "测试密钥")
        .unwrap();
    let open = || {
        BrainManager::open(
            &path,
            secrets.clone(),
            [adapter.clone() as Arc<dyn BrainAdapter>],
        )
        .unwrap()
    };
    let read_settings =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
    let manager = open();
    assert!(!manager.auto_connect(id));
    let BridgeStartup {
        worker,
        updates,
        stopped,
    } = BrainWorker::start(manager).unwrap();
    assert!(worker.request(id, ConnectionAction::Connect));
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let BridgeUpdate::Finished(status, ConnectionAction::Connect, result) =
                updates.recv().await.unwrap()
            {
                result.unwrap();
                assert_eq!(status.state, BrainConnectionState::LocalReady);
                break;
            }
        }
        assert_eq!(read_settings(), settings(true));

        adapter.0.send_modify(|status| {
            status.state = BrainConnectionState::Connected;
            status.detail = Some("测试连接就绪".into());
        });
        loop {
            if let BridgeUpdate::Status(status) = updates.recv().await.unwrap() {
                if status.state == BrainConnectionState::Connected {
                    assert_eq!(status.detail.as_deref(), Some("测试连接就绪"));
                    break;
                }
            }
        }

        drop(worker);
        stopped.await.unwrap();
        assert_eq!(adapter.status().state, BrainConnectionState::Disconnected);
        assert_eq!(read_settings(), settings(true));

        let manager = open();
        assert!(manager.auto_connect(id));
        let BridgeStartup {
            worker,
            updates,
            stopped,
        } = BrainWorker::start(manager).unwrap();
        loop {
            if let BridgeUpdate::Finished(status, ConnectionAction::Reconnect, result) =
                updates.recv().await.unwrap()
            {
                result.unwrap();
                assert_eq!(status.state, BrainConnectionState::LocalReady);
                break;
            }
        }
        assert!(worker.request(id, ConnectionAction::Disconnect));
        loop {
            if let BridgeUpdate::Finished(status, ConnectionAction::Disconnect, result) =
                updates.recv().await.unwrap()
            {
                result.unwrap();
                assert_eq!(status.state, BrainConnectionState::Disconnected);
                break;
            }
        }
        assert_eq!(read_settings(), settings(false));
        assert!(!open().auto_connect(id));
        drop(worker);
        stopped.await.unwrap();
    })
    .await
    .unwrap();
}
