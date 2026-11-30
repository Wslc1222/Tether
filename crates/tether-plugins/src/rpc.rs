//! 双向 NDJSON JSON-RPC 3 帧协议与挂起调用管理。
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    String(String),
    Number(i64),
}

impl RpcId {
    pub fn as_key(&self) -> String {
        match self {
            Self::String(value) => format!("s:{value}"),
            Self::Number(value) => format!("n:{value}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: String,
    pub message: String,
}

impl RpcError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new("invalid_params", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("not_found", message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new("unavailable", message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("internal_error", message)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new("timeout", message)
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

/// 顶层仅 3 种帧：请求、响应、单向事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcFrame {
    Request {
        id: RpcId,
        method: String,
        #[serde(default)]
        params: Value,
    },
    Response {
        id: RpcId,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<RpcError>,
    },
    Event {
        event: String,
        #[serde(default)]
        params: Value,
    },
}

impl RpcFrame {
    pub fn request(id: impl Into<String>, method: impl Into<String>, params: Value) -> Self {
        Self::Request {
            id: RpcId::String(id.into()),
            method: method.into(),
            params,
        }
    }

    pub fn ok(id: RpcId, result: Value) -> Self {
        Self::Response {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: RpcId, error: RpcError) -> Self {
        Self::Response {
            id,
            ok: false,
            result: None,
            error: Some(error),
        }
    }

    pub fn event(event: impl Into<String>, params: Value) -> Self {
        Self::Event {
            event: event.into(),
            params,
        }
    }
}

/// 宿主向单个插件子进程发起 RPC 调用与发送事件的客户端。
pub(crate) struct RpcClient {
    sender: mpsc::Sender<RpcFrame>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, RpcError>>>>,
    next_id: AtomicU64,
    stopped: CancellationToken,
}

impl RpcClient {
    pub(crate) fn new(sender: mpsc::Sender<RpcFrame>, stop: &CancellationToken) -> Self {
        Self {
            sender,
            pending: Mutex::default(),
            next_id: AtomicU64::new(1),
            stopped: stop.child_token(),
        }
    }

    pub(crate) fn is_alive(&self) -> bool {
        !self.stopped.is_cancelled() && !self.sender.is_closed()
    }

    pub(crate) fn try_notify(&self, event: impl Into<String>, params: Value) -> bool {
        if self.stopped.is_cancelled() {
            return false;
        }
        self.sender
            .try_send(RpcFrame::event(event, params))
            .is_ok()
    }

    pub(crate) async fn send_frame(&self, frame: RpcFrame) -> Result<(), RpcError> {
        if self.stopped.is_cancelled() {
            return Err(RpcError::unavailable("插件已停止"));
        }
        self.sender
            .send(frame)
            .await
            .map_err(|_| RpcError::unavailable("插件消息通道已关闭"))
    }

    pub(crate) fn blocking_notify(&self, event: impl Into<String>, params: Value) -> Result<(), RpcError> {
        if self.stopped.is_cancelled() {
            return Err(RpcError::unavailable("插件已停止"));
        }
        self.sender
            .blocking_send(RpcFrame::event(event, params))
            .map_err(|_| RpcError::unavailable("插件消息通道已关闭"))
    }

    pub(crate) async fn call(
        &self,
        method: impl Into<String>,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        if self.stopped.is_cancelled() {
            return Err(RpcError::unavailable("插件已停止"));
        }
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id = RpcId::String(format!("host-{seq}"));
        let key = id.as_key();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(key.clone(), tx);
        let frame = RpcFrame::Request {
            id,
            method: method.into(),
            params,
        };
        if self.sender.send(frame).await.is_err() {
            self.pending.lock().unwrap().remove(&key);
            return Err(RpcError::unavailable("插件无法接收请求"));
        }
        let result = tokio::select! {
            biased;
            _ = self.stopped.cancelled() => Err(RpcError::unavailable("插件已停止")),
            reply = rx => reply.unwrap_or_else(|_| Err(RpcError::unavailable("插件已退出"))),
            _ = tokio::time::sleep(timeout) => Err(RpcError::timeout("插件调用超时")),
        };
        self.pending.lock().unwrap().remove(&key);
        result
    }

    pub(crate) fn blocking_call(
        &self,
        method: impl Into<String>,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        if self.stopped.is_cancelled() {
            return Err(RpcError::unavailable("插件已停止"));
        }
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id = RpcId::String(format!("host-{seq}"));
        let key = id.as_key();
        let (tx, mut rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(key.clone(), tx);
        let frame = RpcFrame::Request {
            id,
            method: method.into(),
            params,
        };
        if self.sender.blocking_send(frame).is_err() {
            self.pending.lock().unwrap().remove(&key);
            return Err(RpcError::unavailable("插件无法接收请求"));
        }
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if self.stopped.is_cancelled() {
                self.pending.lock().unwrap().remove(&key);
                return Err(RpcError::unavailable("插件已停止"));
            }
            match rx.try_recv() {
                Ok(result) => {
                    self.pending.lock().unwrap().remove(&key);
                    return result;
                }
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.pending.lock().unwrap().remove(&key);
                    return Err(RpcError::unavailable("插件已退出"));
                }
                Err(oneshot::error::TryRecvError::Empty) => {
                    let now = std::time::Instant::now();
                    if now >= deadline {
                        self.pending.lock().unwrap().remove(&key);
                        return Err(RpcError::timeout("插件调用超时"));
                    }
                    std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
                }
            }
        }
    }

    pub(crate) fn resolve(&self, id: &RpcId, ok: bool, result: Option<Value>, error: Option<RpcError>) {
        if let Some(tx) = self.pending.lock().unwrap().remove(&id.as_key()) {
            let reply = if ok {
                Ok(result.unwrap_or(Value::Null))
            } else {
                Err(error.unwrap_or_else(|| RpcError::internal("插件返回失败但未附带错误详情")))
            };
            let _ = tx.send(reply);
        }
    }

    pub(crate) fn close(&self) {
        self.stopped.cancel();
        let mut pending = self.pending.lock().unwrap();
        for (_, tx) in pending.drain() {
            let _ = tx.send(Err(RpcError::unavailable("插件已停止")));
        }
    }
}
