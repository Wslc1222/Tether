use std::{io, sync::Arc, thread};

use gpui_kit::{
    base::async_util::{unbounded, Sender},
    App,
};
use tether_brains::{BrainError, BrainManager, BrainStatus};
use tokio::{runtime::Builder, sync::oneshot, task::JoinSet};

use super::BridgeStartup;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConnectionAction {
    Connect,
    Reconnect,
    Disconnect,
}

pub(super) enum BridgeUpdate {
    Registry,
    Status(BrainStatus),
    Finished(BrainStatus, ConnectionAction, Result<(), BrainError>),
}

pub(super) struct BrainWorker {
    pub(super) manager: Arc<BrainManager>,
    requests: Sender<(String, ConnectionAction)>,
}

impl BrainWorker {
    pub(super) fn start(manager: BrainManager) -> io::Result<BridgeStartup> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let manager = Arc::new(manager);
        let (requests, receive) = unbounded::<(String, ConnectionAction)>();
        let reconnect = requests.clone();
        let (send, updates) = unbounded();
        let (finished, stopped) = oneshot::channel();
        let background = manager.clone();
        thread::Builder::new()
            .name("tether-brains".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let mut statuses = background.status_events();
                    let mut adapters = background.subscribe_adapters();
                    adapters.mark_changed();
                    let mut known = std::collections::HashSet::new();
                    let mut transitions = JoinSet::new();
                    loop {
                        tokio::select! {
                            Ok(()) = adapters.changed() => {
                                for descriptor in background.descriptors() {
                                    let id = descriptor.id.into_owned();
                                    if known.insert(id.clone()) && background.auto_connect(&id) {
                                        let _ = reconnect.try_send((id,ConnectionAction::Reconnect));
                                    }
                                }
                                let _ = send.try_send(BridgeUpdate::Registry);
                            }
                            result = statuses.recv() => {
                                match result {
                                    Ok(status) => { let _ = send.try_send(BridgeUpdate::Status(status)); }
                                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => { let _ = send.try_send(BridgeUpdate::Registry); }
                                    Err(_) => break,
                                }
                            }
                            request = receive.recv() => {
                                let Ok((id, action)) = request else { break };
                                if receive.is_closed() {
                                    break;
                                }
                                let manager = background.clone();
                                let send = send.clone();
                                transitions.spawn(async move {
                                    let result = match action {
                                        ConnectionAction::Connect | ConnectionAction::Reconnect => {
                                            manager.connect(&id).await
                                        }
                                        ConnectionAction::Disconnect => manager.disconnect(&id).await,
                                    };
                                    let status = manager.subscribe_status(&id)
                                        .expect("已注册的大脑可以订阅状态");
                                    let snapshot = status.borrow().clone();
                                    let _ = send.try_send(BridgeUpdate::Finished(
                                        snapshot, action, result,
                                    ));
                                });
                            }
                            Some(_) = transitions.join_next() => {}
                        }
                    }

                    // 停止接收新连接，等待已开始的操作收尾后再并行断开。
                    while transitions.join_next().await.is_some() {}
                    background.disconnect_all_for_shutdown().await;
                });
                let _ = finished.send(());
            })?;
        Ok(BridgeStartup {
            worker: Self { manager, requests },
            updates,
            stopped,
        })
    }

    pub(super) fn request(&self, id: &str, action: ConnectionAction) -> bool {
        self.requests.try_send((id.to_owned(), action)).is_ok()
    }

    pub(super) fn observe_app_quit(&self, stopped: oneshot::Receiver<()>, cx: &App) {
        let requests = self.requests.clone();
        let mut stopped = Some(stopped);
        cx.on_app_quit(move |_| {
            requests.close();
            let stopped = stopped.take();
            async move {
                if let Some(stopped) = stopped {
                    let _ = stopped.await;
                }
            }
        })
        .detach();
    }
}

impl Drop for BrainWorker {
    fn drop(&mut self) {
        self.requests.close();
    }
}
