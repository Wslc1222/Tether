//! MCP Events 只对绑定了可信主体的 Bot 开放。一期不持久化消息或重放。
mod store;
mod transport;
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, SecondsFormat, Utc};
use rmcp::{model::ErrorCode, ErrorData};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
pub(crate) use store::SubscriptionStore;
use store::{Credentials, Metadata};
use subtle::ConstantTimeEq;
use tether_core::bot_tools::{
    Arguments, BotAuditEvent, BotTools, PublishedBotEvent, ToolTarget::Bots,
};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubscriptionPrincipal {
    pub bot_id: String,
    pub principal_id: String,
}
pub type PrincipalValidator = Arc<dyn Fn(&SubscriptionPrincipal) -> bool + Send + Sync>;
pub(crate) fn hash(value: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(value))
}
fn now() -> i64 {
    Utc::now().timestamp_millis()
}
fn iso(ms: i64) -> Option<String> {
    DateTime::from_timestamp_millis(ms).map(|v| v.to_rfc3339_opts(SecondsFormat::AutoSi, true))
}
fn decode(secret: &str) -> Option<Vec<u8>> {
    let encoded = secret.strip_prefix("whsec_")?;
    if encoded.len() > 88 {
        return None;
    }
    STANDARD
        .decode(encoded)
        .ok()
        .filter(|v| (24..=64).contains(&v.len()))
}
fn invalid() -> ErrorData {
    ErrorData::invalid_params("事件参数无效", None)
}
fn endpoint_error(reason: &str) -> ErrorData {
    ErrorData::new(
        ErrorCode(-32015),
        "CallbackEndpointError",
        Some(json!({"reason":reason})),
    )
}
fn storage_error(message: &'static str) -> ErrorData {
    ErrorData::internal_error(message, None)
}

struct Delivery {
    id: String,
    instance_id: String,
    event: Arc<PublishedBotEvent>,
    body: Arc<Vec<u8>>,
}
pub(crate) struct Events {
    bot: String,
    tools: Arc<BotTools>,
    store: Arc<SubscriptionStore>,
    valid: PrincipalValidator,
    verified: Mutex<BTreeMap<String, Instant>>,
    stop: CancellationToken,
}
impl Events {
    pub(crate) async fn prepare(
        bot: String,
        tools: Arc<BotTools>,
        store: Arc<SubscriptionStore>,
        valid: PrincipalValidator,
        stop: CancellationToken,
    ) -> Result<Arc<Self>, crate::BotError> {
        let engine = Arc::new(Self {
            bot,
            tools,
            store,
            valid,
            verified: Mutex::default(),
            stop,
        });
        let active = engine.clone();
        engine
            .store
            .update(move |state| {
                state
                    .entries
                    .retain(|_, m| m.owner.bot_id != active.bot || active.allowed(&m.owner));
                Ok(())
            })
            .await
            .map_err(|e| crate::BotError::ConfigStorage(e.into()))?;
        Ok(engine)
    }
    pub(crate) fn spawn(self: Arc<Self>) -> tokio::task::JoinHandle<()> {
        let receiver = self.tools.subscribe_events();
        tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = self.stop.cancelled() => {}
                _ = self.run(receiver) => {}
            }
        })
    }
    pub(crate) fn allowed(&self, p: &SubscriptionPrincipal) -> bool {
        p.bot_id == self.bot && !p.principal_id.is_empty() && (self.valid)(p)
    }
    fn audit(&self, op: &str, ok: bool, summary: &str) {
        self.tools.record_audit(BotAuditEvent {
            bot_id: self.bot.clone(),
            tool_name: format!("events/{op}"),
            ok,
            summary: summary.into(),
            timestamp_ms: now(),
        });
    }
    pub(crate) async fn request(
        self: &Arc<Self>,
        p: SubscriptionPrincipal,
        method: &str,
        params: Value,
    ) -> Result<Value, ErrorData> {
        if self.stop.is_cancelled() || !self.allowed(&p) {
            return Err(invalid());
        }
        match method {
            "events/list" => {
                if params
                    .get("cursor")
                    .is_some_and(|c| !c.is_null() && !c.is_string())
                {
                    return Err(invalid());
                }
                let events = self
                    .tools
                    .list_events_for(Bots)
                    .into_iter()
                    .map(|e| {
                        json!({
                            "name":e.name, "description":e.description, "delivery":["webhook"],
                            "inputSchema":&*e.input_schema, "payloadSchema":&*e.payload_schema
                        })
                    })
                    .collect::<Vec<_>>();
                Ok(json!({"events":events}))
            }
            "events/subscribe" | "events/unsubscribe" => {
                let result = tokio::select! {
                    _ = self.stop.cancelled() => Err(invalid()),
                    r = self.change(p, params, method == "events/subscribe") => r,
                };
                self.audit(
                    &method[7..],
                    result.is_ok(),
                    if result.is_ok() { "成功" } else { "拒绝" },
                );
                result
            }
            _ => Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                "未知方法",
                None,
            )),
        }
    }
    async fn change(
        self: &Arc<Self>,
        owner: SubscriptionPrincipal,
        params: Value,
        subscribe: bool,
    ) -> Result<Value, ErrorData> {
        let name = params["name"].as_str().ok_or_else(invalid)?.to_owned();
        let delivery = &params["delivery"];
        if delivery["mode"] != "webhook" {
            return Err(invalid());
        }
        let raw = delivery["url"]
            .as_str()
            .ok_or_else(|| endpoint_error("invalid_url"))?;
        let url = transport::callback(raw).map_err(endpoint_error)?;
        let mut args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        args.sort_all_objects();
        let canonical = args.to_string();
        let Value::Object(arguments) = args else {
            return Err(invalid());
        };
        let digest = hash([&owner.bot_id, &owner.principal_id, raw, &name, &canonical].join("\0"));
        let id = format!("sub_{}", &digest[..32]);
        if !subscribe {
            self.store
                .update(move |s| {
                    if s.entries.get(&id).is_some_and(|m| m.owner == owner) {
                        s.entries.remove(&id);
                    }
                    Ok(())
                })
                .await
                .map_err(storage_error)?;
            return Ok(json!({}));
        }
        // 验证回调前拒绝超过限额的新订阅，提交时在写锁内再核对并发请求。
        {
            let records = self.store.records.read().unwrap();
            let time = now();
            if !records.entries.contains_key(&id)
                && records
                    .entries
                    .values()
                    .filter(|m| m.owner == owner && m.refresh_before_ms > time)
                    .count()
                    >= 64
            {
                return Err(storage_error("订阅已达上限"));
            }
        }
        let event = self.tools.get_event_for(Bots, &name).ok_or_else(invalid)?;
        let schema = Value::Object((*event.input_schema).clone());
        if !jsonschema::draft202012::new(&schema)
            .map_err(|_| invalid())?
            .is_valid(&Value::Object(arguments.clone()))
        {
            return Err(invalid());
        }
        let secret = delivery["secret"]
            .as_str()
            .filter(|s| decode(s).is_some())
            .ok_or_else(invalid)?;
        const DAY: u64 = 86400000;
        let ttl = match params.get("ttlMs") {
            None => 7 * DAY,
            Some(Value::Null) => 30 * DAY,
            Some(v) => v
                .as_u64()
                .filter(|v| *v > 0)
                .ok_or_else(invalid)?
                .clamp(60000, 30 * DAY),
        };
        let mut key = Credentials {
            callback_url: raw.into(),
            secret: secret.into(),
            previous_secret: None,
            version: 1,
        };
        let cache_key = hash(
            [
                owner.bot_id.as_str(),
                &owner.principal_id,
                raw,
                &hash(secret),
            ]
            .join("\0"),
        );
        let hit = self
            .verified
            .lock()
            .unwrap()
            .get(&cache_key)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(600));
        if !hit {
            let challenge = Uuid::new_v4().to_string();
            let body = json!({"type":"verification","challenge":challenge}).to_string();
            let reply = self
                .post(
                    &key,
                    &id,
                    &format!("evt_{}", Uuid::new_v4()),
                    body.as_bytes(),
                    Some(&challenge),
                )
                .await;
            self.audit(
                "verify",
                reply.is_ok(),
                reply.as_ref().err().copied().unwrap_or("成功"),
            );
            reply.map_err(endpoint_error)?;
            let mut cache = self.verified.lock().unwrap();
            if cache.len() >= 256 {
                cache.pop_first();
            }
            cache.insert(cache_key, Instant::now());
        } else {
            self.audit("verify", true, "验证缓存命中");
        }
        let time = now();
        let mut meta = Metadata {
            id: id.clone(),
            instance_id: Uuid::new_v4().to_string(),
            owner,
            event_name: name,
            arguments,
            arguments_canonical: canonical,
            callback_host: url.host_str().unwrap().into(),
            callback_url_hash: hash(raw),
            version: 1,
            refresh_before_ms: time + ttl as i64,
            created_at_ms: time,
            updated_at_ms: time,
        };
        let refresh = iso(meta.refresh_before_ms);
        let engine = self.clone();
        self.store
            .update(move |s| {
                if engine.stop.is_cancelled()
                    || !engine.allowed(&meta.owner)
                    || engine.tools.get_event_for(Bots, &meta.event_name).is_none()
                {
                    return Err("授权或事件已失效");
                }
                if let Some(old) = s.entries.get(&meta.id) {
                    meta.instance_id.clone_from(&old.instance_id);
                    meta.version = old.version.checked_add(1).ok_or("订阅版本溢出")?;
                    key.version = meta.version;
                    meta.created_at_ms = old.created_at_ms;
                    let before = &s.keys[&meta.id];
                    key.previous_secret = if before.secret != key.secret {
                        Some((before.secret.clone(), time + 300000))
                    } else {
                        before.previous_secret.clone()
                    };
                } else if s.entries.values().filter(|m| m.owner == meta.owner).count() >= 64 {
                    return Err("订阅已达上限");
                }
                s.keys.insert(meta.id.clone(), key);
                s.entries.insert(meta.id.clone(), meta);
                Ok(())
            })
            .await
            .map_err(storage_error)?;
        Ok(json!({"id":id,"refreshBefore":refresh,"cursor":null,"truncated":false}))
    }

    async fn run(self: &Arc<Self>, mut receiver: broadcast::Receiver<PublishedBotEvent>) {
        let (tx, mut rx) = mpsc::channel::<Delivery>(256);
        let mut tasks = JoinSet::new();
        let mut cleanup = tokio::time::interval(Duration::from_secs(60));
        cleanup.tick().await;
        loop {
            tokio::select! {
                _ = cleanup.tick() => {
                    let engine = self.clone();
                    let result = self.store.update(move |s| {
                        s.entries.retain(|_, m| m.owner.bot_id != engine.bot || engine.allowed(&m.owner));
                        Ok(())
                    }).await;
                    if result.is_err() {
                        self.audit("cleanup", false, "存储失败");
                    }
                }
                _ = tasks.join_next(), if !tasks.is_empty() => {}
                Some(delivery) = rx.recv(), if tasks.len() < 8 => {
                    let engine = self.clone();
                    tasks.spawn(async move { engine.deliver(delivery).await });
                }
                incoming = receiver.recv() => match incoming {
                    Ok(event) => self.enqueue(event, &tx),
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        self.audit("drop", false, &format!("事件总线滞后 {n}"));
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        }
    }

    fn enqueue(&self, event: PublishedBotEvent, tx: &mpsc::Sender<Delivery>) {
        if !event.targets.is_empty() && !event.targets.contains(&Bots) {
            return;
        }
        let Some(timestamp) = iso(event.timestamp_ms) else {
            self.audit("drop", false, "时间戳超出范围");
            return;
        };
        let body = Arc::new(
            json!({
                "eventId":event.event_id,"timestamp":timestamp,"name":event.name,
                "data":event.data,"cursor":null
            })
            .to_string()
            .into_bytes(),
        );
        if body.len() > 262144 {
            self.audit("drop", false, "消息超限");
            return;
        }
        let event = Arc::new(event);
        let records = self.store.records.read().unwrap();
        for m in records
            .entries
            .values()
            .filter(|m| m.owner.bot_id == self.bot && m.event_name == event.name)
        {
            if tx
                .try_send(Delivery {
                    id: m.id.clone(),
                    instance_id: m.instance_id.clone(),
                    event: event.clone(),
                    body: body.clone(),
                })
                .is_err()
            {
                self.audit("drop", false, "队列已满");
            }
        }
    }
    async fn deliver(&self, delivery: Delivery) {
        let Delivery {
            id,
            instance_id,
            event,
            body,
        } = delivery;
        // 队列和重试始终绑定原代际。每次请求使用该代际最新的密钥和对应版本。
        for attempt in 0..=4 {
            if self.tools.get_event_for(Bots, &event.name).is_none() {
                self.audit("drop", false, "事件已停用");
                return;
            }
            let (meta, key) = {
                let state = self.store.records.read().unwrap();
                let Some(meta) = state
                    .entries
                    .get(&id)
                    .filter(|m| m.instance_id == instance_id)
                else {
                    self.audit("drop", false, "订阅已移除");
                    return;
                };
                (meta.clone(), state.keys[&id].clone())
            };
            if meta.refresh_before_ms <= now() || !self.allowed(&meta.owner) {
                self.audit("drop", false, "订阅或授权失效");
                if self
                    .store
                    .remove_if_matches(id, instance_id, meta.version)
                    .await
                    .is_err()
                {
                    self.audit("cleanup", false, "存储失败");
                }
                return;
            }
            if !meta
                .arguments
                .iter()
                .all(|(k, v)| event.data.get(k) == Some(v))
            {
                self.audit("drop", true, "参数未匹配");
                return;
            }
            let result = self.post(&key, &id, &event.event_id, &body, None).await;
            let mut delay = 1 << attempt;
            match result {
                Ok(reply) => {
                    if reply.status == 410 {
                        if self
                            .store
                            .remove_if_matches(id, instance_id, meta.version)
                            .await
                            .is_err()
                        {
                            self.audit("cleanup", false, "存储失败");
                        }
                        self.audit("deliver", false, "HTTP 410");
                        return;
                    }
                    self.audit(
                        "deliver",
                        (200..300).contains(&reply.status),
                        &format!("HTTP {}", reply.status),
                    );
                    match reply.status {
                        429 => delay = reply.retry_after.unwrap_or(delay).min(60),
                        500..=599 => {}
                        _ => return,
                    }
                }
                Err(reason) => {
                    self.audit("deliver", false, reason);
                    if !matches!(reason, "network_error" | "timeout") {
                        return;
                    }
                }
            }
            if attempt < 4 {
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
        }
    }
}
