use super::{PluginChange, PluginState, PluginView, LOG_MESSAGE_BYTES};
use crate::{
    bridge::HostBridge,
    core_rpc::dispatch_core,
    mcp::{RegisteredMcp, ResourceSpec, ToolSpec},
    rpc::{RpcClient, RpcError, RpcFrame, RpcId},
    runner::{PluginTurnEvent, RegisteredRunners},
    settings::PluginSettingsStore,
    ui::{BadgeState, PluginSlot, SetPopoverParams, StatusItem, UiNode},
    PluginManifest,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet, future::Future, io, path::Path, process::Stdio, sync::Arc,
    time::Duration,
};
use tether_core::TetherRuntime;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::mpsc,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

// 六张 20 MiB 附件以 Base64 回传，另留 2 MiB 给文本和帧元数据。
const MAX_IMAGE_LINE_BYTES: usize = 162 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 2 * 1024 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const SHUTDOWN_GRACE: Duration = Duration::from_millis(350);

pub(super) struct PluginChild {
    child: Child,
    #[cfg(unix)]
    group: Option<u32>,
}

impl PluginChild {
    pub(super) fn spawn(path: &Path, argv: &[String]) -> io::Result<Self> {
        let (program, args) = argv.split_first().expect("清单已校验启动命令");
        let directory = path.parent().expect("清单位于已发现的插件目录");
        let program = Path::new(program);
        let executable = if program.is_relative() && program.components().count() > 1 {
            directory.join(program)
        } else {
            program.to_path_buf()
        };
        let mut command = Command::new(executable);
        command
            .args(args)
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let child = command.spawn()?;
        Ok(Self {
            #[cfg(unix)]
            group: child.id(),
            child,
        })
    }

    pub(super) fn pid(&self) -> u32 {
        self.child.id().expect("新创建的插件进程尚未回收")
    }

    pub(super) async fn supervise(
        mut self,
        dispatcher: RpcDispatcher,
        (init, inbox, rpc, runners, mcp): (
            RpcFrame,
            mpsc::Receiver<RpcFrame>,
            Arc<RpcClient>,
            Arc<RegisteredRunners>,
            Arc<RegisteredMcp>,
        ),
        stop: CancellationToken,
    ) {
        let stdin = self.child.stdin.take().expect("已配置 stdin 管道");
        let stdout = self.child.stdout.take().expect("已配置 stdout 管道");
        let stderr = self.child.stderr.take().expect("已配置 stderr 管道");
        let exited = CancellationToken::new();
        let mut tail = Vec::new();
        let lifecycle = async {
            let writer = write_frames(stdin, inbox, init, &stop);
            tokio::pin!(writer);
            let (exit, write_error) = tokio::select! {
                biased;
                _ = stop.cancelled() => {
                    let result = timeout(SHUTDOWN_GRACE, async {
                        let _ = (&mut writer).await;
                        self.child.wait().await
                    }).await;
                    (result.ok(), None)
                }
                exit = self.child.wait() => (Some(exit), None),
                written = &mut writer => {
                    (timeout(SHUTDOWN_GRACE, self.child.wait()).await.ok(), written.err())
                }
            };
            self.kill_group();
            if self.child.id().is_some() {
                let _ = self.child.kill().await;
            }
            exited.cancel();
            (exit, write_error)
        };
        let dispatcher_runtime = dispatcher.runtime.clone();
        let view = dispatcher.view.clone();
        let host = dispatcher.host.clone();
        let remote = dispatcher
            .manifest
            .remote_surface
            .then(|| (dispatcher.host.clone(), dispatcher.manifest.id.clone()));
        let ctx = ProcessContext {
            dispatcher,
            rpc: rpc.clone(),
            runners: runners.clone(),
            mcp: mcp.clone(),
            stop: stop.clone(),
        };
        let (result, stdout, _) = tokio::join!(
            lifecycle,
            drain_after_exit(&exited, read_stdout(stdout, ctx)),
            drain_after_exit(&exited, read_stderr(stderr, &mut tail)),
        );
        view.data.lock().unwrap().invalidate(&dispatcher_runtime);
        rpc.close();
        if let Some((host, id)) = remote {
            if let Some(inner) = host.upgrade() {
                super::PluginHost(inner).disconnect(&id, None);
            }
        }
        drop(mcp);
        drop(runners);
        if let Some(Err(error)) = stdout {
            view.log("error", format!("无法读取插件 stdout（{error}）"));
        }
        let (exit, write_error) = result;
        let failure = match exit {
            Some(Ok(exit)) if exit.success() => None,
            Some(Ok(exit)) => Some(format!("插件进程已退出（{exit}）")),
            Some(Err(error)) => Some(format!("无法等待插件退出（{error}）")),
            None => write_error.map(|error| format!("无法写入插件 stdin（{error}）")),
        };
        match failure.filter(|_| !stop.is_cancelled()) {
            Some(mut message) => {
                let stderr = String::from_utf8_lossy(&tail);
                if !stderr.trim().is_empty() {
                    message.push_str(" · stderr：");
                    message.push_str(stderr.trim());
                }
                view.finish(PluginState::Crashed { message });
            }
            None => view.finish(PluginState::Stopped),
        }
        if let Some(inner) = host.upgrade() {
            super::PluginHost(inner).refresh_focus();
        }
    }

    fn kill_group(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            unsafe { libc::killpg(group as libc::pid_t, libc::SIGKILL) };
        }
    }
}

impl Drop for PluginChild {
    fn drop(&mut self) {
        self.kill_group();
    }
}

#[derive(Clone)]
pub(super) struct RpcDispatcher {
    pub(super) webview_origin: Option<super::remote::ActionOrigin>,
    pub(super) host: std::sync::Weak<super::HostInner>,
    pub(super) manifest: Arc<PluginManifest>,
    pub(super) view: Arc<PluginView>,
    pub(super) runtime: Arc<TetherRuntime>,
    pub(super) bridge: Arc<dyn HostBridge>,
    pub(super) settings: Arc<PluginSettingsStore>,
}

#[derive(Clone)]
struct ProcessContext {
    dispatcher: RpcDispatcher,
    rpc: Arc<RpcClient>,
    runners: Arc<RegisteredRunners>,
    mcp: Arc<RegisteredMcp>,
    stop: CancellationToken,
}

async fn write_frames(
    mut stdin: ChildStdin,
    mut inbox: mpsc::Receiver<RpcFrame>,
    init: RpcFrame,
    stop: &CancellationToken,
) -> io::Result<()> {
    write_frame(&mut stdin, &init).await?;
    loop {
        let frame = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            frame = inbox.recv() => match frame {
                Some(frame) => frame,
                None => break,
            },
        };
        write_frame(&mut stdin, &frame).await?;
    }
    write_frame(&mut stdin, &RpcFrame::event("host.shutdown", json!({}))).await
}

async fn write_frame(stdin: &mut ChildStdin, frame: &RpcFrame) -> io::Result<()> {
    let mut line = serde_json::to_vec(frame)?;
    line.push(b'\n');
    timeout(WRITE_TIMEOUT, stdin.write_all(&line)).await?
}

async fn drain_after_exit<T>(
    exited: &CancellationToken,
    reader: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(reader);
    tokio::select! {
        result = &mut reader => Some(result),
        _ = exited.cancelled() => timeout(SHUTDOWN_GRACE, reader).await.ok(),
    }
}

async fn read_stderr(mut stderr: ChildStderr, tail: &mut Vec<u8>) {
    let mut chunk = [0; 1024];
    while let Ok(n) = stderr.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        tail.extend_from_slice(&chunk[..n]);
        tail.drain(..tail.len().saturating_sub(LOG_MESSAGE_BYTES));
    }
}

// 超长行按块丢弃。只解析顶层请求头，避免为返回错误而缓存整条图片载荷。
fn oversized_request_id(prefix: &[u8]) -> Option<RpcId> {
    use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
    struct Header<'a>(&'a mut Option<RpcId>);
    impl<'de> Visitor<'de> for Header<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("RPC 请求头")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            let mut id = None;
            let mut method = false;
            while let Some(field) = map.next_key::<String>()? {
                match field.as_str() {
                    "id" => id = Some(map.next_value()?),
                    "method" => {
                        map.next_value::<String>()?;
                        method = true;
                    }
                    _ => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                if method && id.is_some() {
                    *self.0 = id;
                    break;
                }
            }
            Ok(())
        }
    }
    let mut id = None;
    let _ = serde_json::Deserializer::from_slice(prefix).deserialize_map(Header(&mut id));
    id
}

// 按到达顺序应用视口所有权和业务焦点变更，保证后续查询读到最新上报。
fn ordered_surface_call(method: &str) -> bool {
    matches!(
        method,
        "ui.set_session_notifications"
            | "app.set_view_scope"
            | "app.get_view_scope"
            | "app.set_view_context"
            | "app.get_focus_context"
            | "plugins.dispatch_action"
            | "plugins.set_slot_visible"
            | "plugins.webview_activate"
            | "plugins.release_surface"
            | "plugins.respond_dialog"
    )
}

async fn read_stdout(stdout: ChildStdout, ctx: ProcessContext) -> io::Result<()> {
    let mut stdout = BufReader::new(stdout);
    let mut line = Vec::new();
    let mut discarding = false;
    loop {
        line.clear();
        let count = (&mut stdout)
            .take((MAX_IMAGE_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .await?;
        if count == 0 {
            return Ok(());
        }
        if discarding || count > MAX_IMAGE_LINE_BYTES {
            if !discarding {
                ctx.dispatcher
                    .view
                    .log("error", "插件 NDJSON 行超过 162 MiB");
                if let Some(id) = oversized_request_id(&line) {
                    let _ = ctx
                        .rpc
                        .send_frame(RpcFrame::err(
                            id,
                            RpcError::new("payload_too_large", "插件 NDJSON 行超过 162 MiB"),
                        ))
                        .await;
                }
            }
            discarding = !line.ends_with(b"\n");
            line = Vec::new();
            continue;
        }
        if !line.ends_with(b"\n") {
            return Ok(());
        }
        let frame = serde_json::from_slice::<RpcFrame>(&line);
        if line.capacity() > 256 * 1024 {
            line = Vec::new();
        }
        if count > MAX_LINE_BYTES {
            let method = match &frame {
                Ok(RpcFrame::Request { method, .. } | RpcFrame::Event { event: method, .. }) => {
                    method.as_str()
                }
                _ => "",
            };
            if !matches!(
                method,
                "core.send_prompt"
                    | "core.submit_follow_up"
                    | "ui.render"
                    | "ui.render_patch"
                    | "webview.grant_html_preview"
                    | "plugins.dispatch_action"
            ) {
                if let Ok(RpcFrame::Request { id, .. }) = frame {
                    let _ = ctx
                        .rpc
                        .send_frame(RpcFrame::err(
                            id,
                            RpcError::new("payload_too_large", "插件 NDJSON 行超过 2 MiB"),
                        ))
                        .await;
                } else {
                    ctx.dispatcher.view.log("error", "插件 NDJSON 行超过 2 MiB");
                }
                continue;
            }
        }
        match frame {
            Ok(RpcFrame::Response {
                id,
                ok,
                result,
                error,
            }) => {
                ctx.rpc.resolve(&id, ok, result, error);
            }
            Ok(RpcFrame::Event { event, params }) => {
                if !ctx.stop.is_cancelled() {
                    let ctx = ctx.clone();
                    let ordered = ordered_surface_call(&event);
                    let dispatch = async move {
                        if let Err(error) = handle_method(&ctx, &event, params).await {
                            ctx.dispatcher.view.log(
                                "warning",
                                format!("事件 {event} 处理失败：{}", error.message),
                            );
                        }
                    };
                    if ordered {
                        dispatch.await;
                    } else {
                        tokio::spawn(dispatch);
                    }
                }
            }
            Ok(RpcFrame::Request { id, method, params }) => {
                if !ctx.stop.is_cancelled() {
                    let ordered = ordered_surface_call(&method);
                    let dispatch = dispatch_request(ctx.clone(), id, method, params);
                    if ordered {
                        dispatch.await;
                    } else {
                        tokio::spawn(dispatch);
                    }
                }
            }
            Err(_) => ctx.dispatcher.view.log("error", "无效的插件 JSON-RPC 帧"),
        }
    }
}

async fn dispatch_request(ctx: ProcessContext, id: RpcId, method: String, params: Value) {
    let reply = match handle_method(&ctx, &method, params).await {
        Ok(result) => RpcFrame::ok(id, result),
        Err(error) => RpcFrame::err(id, error),
    };
    let _ = ctx.rpc.send_frame(reply).await;
}

pub(super) fn parse<T: for<'de> Deserialize<'de>>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|error| RpcError::invalid_params(error.to_string()))
}

#[derive(Deserialize)]
pub(super) struct SubscribeParams {
    pub(super) topics: BTreeSet<String>,
}

pub(super) fn webview_message_payload(params: Value) -> Result<Value, RpcError> {
    match params {
        Value::Object(mut params) => params.remove("payload"),
        _ => None,
    }
    .ok_or_else(|| RpcError::invalid_params("webview.post_message 需要对象参数和 payload 字段"))
}

async fn handle_method(
    ctx: &ProcessContext,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        _ if method.starts_with("plugins.") => {
            if !ctx.dispatcher.manifest.remote_surface {
                return Err(RpcError::new("forbidden", "清单未声明 remote_surface"));
            }
            let host = ctx
                .dispatcher
                .host
                .upgrade()
                .ok_or_else(|| RpcError::unavailable("宿主已退出"))?;
            super::PluginHost(host)
                .remote_rpc(&ctx.dispatcher.manifest.id, &ctx.rpc, method, params)
                .await
        }
        // ---- 事件主题订阅 ----
        "events.subscribe" => {
            let SubscribeParams { topics } = parse(params)?;
            let mut data = ctx.dispatcher.view.data.lock().unwrap();
            data.topics = topics.clone();
            ctx.dispatcher.view.webviews.subscribe_remote(&data);
            Ok(json!({ "topics": topics }))
        }

        // ---- 执行器事件回报 ----
        "runner.turn_event" => {
            #[derive(Deserialize)]
            struct Params {
                runner_id: String,
                session_id: String,
                request_id: String,
                event: PluginTurnEvent,
            }
            // v3 其余事件用 type，只有无载荷的 activity 也接受 kind 简写。
            let mut params = params;
            if params["event"] == json!({"kind":"activity"}) {
                params["event"] = json!({"type":"activity"});
            }
            let p: Params = parse(params)?;
            if ctx
                .runners
                .turn_event(&p.runner_id, &p.session_id, &p.request_id, p.event)
            {
                Ok(json!({ "accepted": true }))
            } else {
                Err(RpcError::not_found("未找到对应的运行中执行器轮次"))
            }
        }

        // ---- MCP 注册与进度 ----
        "mcp.register_tools" => {
            #[derive(Deserialize)]
            struct Params {
                tools: Vec<ToolSpec>,
            }
            let p: Params = parse(params)?;
            let count = p.tools.len();
            ctx.mcp
                .replace_tools(p.tools)
                .map_err(RpcError::invalid_params)?;
            Ok(json!({ "count": count }))
        }
        "mcp.register_events" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Params {
                events: Vec<crate::mcp::EventSpec>,
            }
            let p: Params = parse(params)?;
            let count = p.events.len();
            ctx.mcp
                .replace_events(p.events)
                .map_err(RpcError::invalid_params)?;
            Ok(json!({"count":count}))
        }
        "mcp.emit_event" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Params {
                name: String,
                event_id: Option<String>,
                timestamp_ms: Option<i64>,
                data: tether_core::bot_tools::Arguments,
            }
            let p: Params = parse(params)?;
            let event_id = ctx
                .mcp
                .emit_event(&p.name, p.event_id, p.timestamp_ms, p.data)
                .map_err(RpcError::invalid_params)?;
            Ok(json!({"event_id":event_id}))
        }
        "mcp.register_resources" => {
            #[derive(Deserialize)]
            struct Params {
                resources: Vec<ResourceSpec>,
            }
            let p: Params = parse(params)?;
            let count = p.resources.len();
            ctx.mcp
                .replace_resources(p.resources)
                .map_err(RpcError::invalid_params)?;
            Ok(json!({ "count": count }))
        }
        "mcp.tool_progress" => {
            #[derive(Deserialize)]
            struct Params {
                call_id: String,
                progress: f64,
                #[serde(default)]
                total: Option<f64>,
                #[serde(default)]
                message: Option<String>,
            }
            let p: Params = parse(params)?;
            if let Some(message) = p.message {
                ctx.dispatcher.view.log(
                    "debug",
                    format!(
                        "MCP 进度 {} ({}/{}): {}",
                        p.call_id,
                        p.progress,
                        p.total.map(|t| t.to_string()).unwrap_or_else(|| "?".into()),
                        message
                    ),
                );
            }
            Ok(json!({ "ok": true }))
        }

        // ---- 纯 GPUI 声明式视图与微位 ----
        "ui.set_session_notifications" => {
            if !ctx.dispatcher.manifest.entries.session_notifications {
                return Err(RpcError::new(
                    "forbidden",
                    "插件未声明 entries.session_notifications",
                ));
            }
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Params {
                items: Vec<crate::SessionNotificationRoute>,
            }
            // Serde 也允许用位置数组反序列化结构体，协议仅接受对象。
            if !params.is_object()
                || !params["items"]
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_object))
            {
                return Err(RpcError::invalid_params("参数须为对象，items 须为对象数组"));
            }
            let p: Params = parse(params)?;
            let mut routes = std::collections::BTreeMap::new();
            for mut route in p.items {
                route.session_id = route.session_id.trim().to_owned();
                route.request_id = route.request_id.map(|s| s.trim().to_owned());
                route.action_id = route.action_id.map(|s| s.trim().to_owned());
                route.subtitle = route.subtitle.map(|s| s.trim().to_owned());
                if route.session_id.is_empty()
                    || route.request_id.as_deref() == Some("")
                    || route.action_id.as_deref() == Some("")
                    || route.subtitle.as_deref() == Some("")
                {
                    return Err(RpcError::invalid_params(
                        "session_id、request_id、action_id 和 subtitle 提供时须非空",
                    ));
                }
                for (i, event) in route.suppress_events.iter().enumerate() {
                    if route.suppress_events[..i].contains(event) {
                        return Err(RpcError::invalid_params("suppress_events 中的事件重复"));
                    }
                }
                if route.action_id.is_none() && route.suppress_events.len() != 4 {
                    return Err(RpcError::invalid_params(
                        "仅抑制全部四种事件时可省略 action_id",
                    ));
                }
                if routes.insert(route.session_id.clone(), route).is_some() {
                    return Err(RpcError::invalid_params("session_id 重复"));
                }
            }
            ctx.dispatcher
                .view
                .update(PluginChange::SessionNotifications, |data| {
                    data.snapshot.session_notifications = routes;
                });
            Ok(json!({"ok":true}))
        }
        "ui.render" => {
            #[derive(Deserialize)]
            struct Params {
                slot: PluginSlot,
                root: UiNode,
            }
            let p: Params = parse(params)?;
            if ctx.dispatcher.manifest.webview_owns(p.slot) {
                return Err(RpcError::invalid_params("该槽位由 WebView 独占"));
            }
            if !ctx.dispatcher.manifest.slots.contains(&p.slot) {
                return Err(RpcError::invalid_params(format!(
                    "清单未声明槽位 {:?}",
                    p.slot
                )));
            }
            p.root
                .validate_render(None)
                .map_err(RpcError::invalid_params)?;
            ctx.dispatcher
                .view
                .update(PluginChange::Render(p.slot), |data| {
                    ctx.dispatcher
                        .view
                        .webviews
                        .publish("plugins.view_updated", || {
                            json!({
                                "plugin_id": ctx.dispatcher.manifest.id,
                                "slot": p.slot,
                                "root": p.root
                            })
                        });
                    data.snapshot.views.insert(p.slot, p.root);
                    *data.snapshot.render_generations.entry(p.slot).or_default() += 1;
                });
            Ok(json!({ "ok": true }))
        }
        "ui.render_patch" => {
            #[derive(Deserialize)]
            struct Params {
                slot: PluginSlot,
                key: String,
                node: UiNode,
            }
            let p: Params = parse(params)?;
            if ctx.dispatcher.manifest.webview_owns(p.slot) {
                return Err(RpcError::invalid_params("该槽位由 WebView 独占"));
            }
            if p.node.key() != Some(p.key.as_str()) {
                return Err(RpcError::invalid_params(
                    "补丁节点的 key 必须与参数 key 一致",
                ));
            }
            ctx.dispatcher
                .view
                .try_update(PluginChange::Render(p.slot), |data| {
                    let missing =
                        || RpcError::not_found(format!("槽位 {:?} 中未找到 key={}", p.slot, p.key));
                    let root = data.snapshot.views.0.get_mut(&p.slot).ok_or_else(missing)?;
                    if !root
                        .validate_render(Some((&p.key, &p.node)))
                        .map_err(RpcError::invalid_params)?
                    {
                        return Err(missing());
                    }
                    let node = Arc::make_mut(root)
                        .find_by_key_mut(&p.key)
                        .ok_or_else(missing)?;
                    *node = p.node;
                    *data.snapshot.render_generations.entry(p.slot).or_default() += 1;
                    ctx.dispatcher
                        .view
                        .webviews
                        .publish("plugins.view_patched", || {
                            json!({
                                "plugin_id": ctx.dispatcher.manifest.id,
                                "slot": p.slot,
                                "key": p.key,
                                "node": node
                            })
                        });
                    Ok(())
                })?;
            Ok(json!({ "patched": true }))
        }
        "webview.grant_html_preview" | "webview.grant_file_url" | "webview.revoke_file_url" => {
            if ctx.dispatcher.manifest.webview.is_none() {
                return Err(RpcError::new("forbidden", "插件未声明 webview"));
            }
            dispatch_shared(&ctx.dispatcher, method, params).await
        }
        "webview.post_message" => {
            if ctx.dispatcher.manifest.webview.is_none() {
                return Err(RpcError::invalid_params("插件未声明 webview"));
            }
            let payload = webview_message_payload(params)?;
            // 同一插件同时挂载在桌面和手机时，桌面 HTML 句柄不能随普通消息广播。
            fn desktop_preview(value: &Value) -> bool {
                match value {
                    Value::String(s) => s.contains("tether-plugin://") && s.contains("/_html/"),
                    Value::Array(items) => items.iter().any(desktop_preview),
                    Value::Object(fields) => fields.values().any(desktop_preview),
                    _ => false,
                }
            }
            let webviews = &ctx.dispatcher.view.webviews;
            let id = Some(ctx.dispatcher.manifest.id.as_str());
            let params = || json!({"payload":payload});
            let delivered = if desktop_preview(&payload) {
                webviews.notify_desktop(id, &[], "webview.message", params)
            } else {
                webviews.notify(id, &[], "webview.message", params)
            };
            Ok(json!({ "delivered": delivered }))
        }

        _ => dispatch_shared(&ctx.dispatcher, method, params).await,
    }
}

pub(super) async fn dispatch_shared(
    ctx: &RpcDispatcher,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    if method.starts_with("core.") {
        let runtime = ctx.runtime.clone();
        let plugin_id = ctx.manifest.id.clone();
        let data_dir = ctx.settings.data_dir.join(&plugin_id);
        let method = method.to_owned();
        return tokio::task::spawn_blocking(move || {
            dispatch_core(&runtime, &plugin_id, &data_dir, &method, params)
        })
        .await
        .map_err(|_| RpcError::internal("内核调用任务异常退出"))?;
    }

    if method.starts_with("bots.") {
        return ctx.bridge.call_bots(&ctx.manifest.id, method, params).await;
    }

    match method {
        "app.set_view_scope"
        | "app.get_view_scope"
        | "app.set_view_context"
        | "app.get_focus_context" => {
            let inner = ctx
                .host
                .upgrade()
                .ok_or_else(|| RpcError::unavailable("宿主已退出"))?;
            super::PluginHost(inner).focus_rpc(ctx, method, params)
        }
        "webview.revoke_file_url" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Revoke {
                #[serde(default, deserialize_with = "required_url")]
                url: Option<String>,
            }
            // 缺省表示全部撤销。显式 null 不能误撤销其他正在播放的资源。
            fn required_url<'de, D: serde::Deserializer<'de>>(
                d: D,
            ) -> Result<Option<String>, D::Error> {
                let url = String::deserialize(d)?;
                if !url
                    .strip_prefix("tether-plugin://")
                    .and_then(|s| {
                        s.split_once("/_file/")
                            .or_else(|| s.strip_suffix("/index.html")?.split_once("/_html/"))
                    })
                    .is_some_and(|(id, token)| {
                        crate::manifest::valid_id(id) && !token.is_empty() && !token.contains('/')
                    })
                {
                    return Err(serde::de::Error::custom("需要受控文件 URL"));
                }
                Ok(Some(url))
            }
            if !params.is_object() {
                return Err(RpcError::invalid_params("需要对象参数"));
            }
            let revoke: Revoke = parse(params)?;
            let params = revoke
                .url
                .map_or_else(|| json!({}), |url| json!({"url":url}));
            ctx.bridge.call_app(&ctx.manifest.id, method, params).await
        }
        "webview.grant_html_preview" | "webview.grant_file_url" | "app.quick_look" => {
            let html = method == "webview.grant_html_preview";
            if html && ctx.remote_only() {
                return Err(RpcError::unavailable("HTML 预览仅供桌面 WebView 使用"));
            }
            let mut params = params;
            let draft = if html {
                params
                    .as_object_mut()
                    .and_then(|p| p.remove("draft_content"))
            } else {
                None
            };
            if draft.as_ref().is_some_and(|value| !value.is_string()) {
                return Err(RpcError::invalid_params("draft_content 需要字符串"));
            }
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct FileParams {
                path: String,
            }
            if !params.is_object() {
                return Err(RpcError::invalid_params("需要对象参数"));
            }
            let FileParams { path } = parse(params)?;
            let path = Path::new(&path);
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
            {
                return Err(RpcError::invalid_params("需要普通文件的绝对路径"));
            }
            let path = path
                .canonicalize()
                .ok()
                .filter(|p| p.is_file())
                .ok_or_else(|| RpcError::invalid_params("需要普通文件的绝对路径"))?;
            let workspaces = ctx
                .runtime
                .list_workspaces()
                .map_err(|error| RpcError::internal(error.to_string()))?;
            if html
                && !path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "html" | "htm"))
            {
                return Err(RpcError::invalid_params("需要 HTML 文件"));
            }
            let workspace = workspaces.iter().find(|w| path.starts_with(&w.path));
            let delivered = {
                let data = ctx.view.data.lock().unwrap();
                if !data.snapshot.enabled {
                    return Err(RpcError::unavailable("插件未启用"));
                }
                let image = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "png"
                                | "jpg"
                                | "jpeg"
                                | "webp"
                                | "gif"
                                | "avif"
                                | "bmp"
                                | "ico"
                                | "svg"
                                | "heic"
                                | "heif"
                        )
                    });
                data.opened_files.iter().any(|file| {
                    file == &path || image && file.parent().is_some_and(|dir| path.starts_with(dir))
                })
            };
            let host = ctx
                .host
                .upgrade()
                .ok_or_else(|| RpcError::unavailable("宿主已退出"))?;
            let scope = if let Some(workspace) = workspace {
                let mut grants = host.workspace_grants.lock().unwrap();
                Some(Arc::downgrade(
                    grants.entry(workspace.id.clone()).or_default(),
                ))
            } else if delivered {
                None
            } else {
                let scope = host.scope.lock().unwrap();
                if !scope.allows_file(&ctx.runtime, &path) {
                    return Err(RpcError::new(
                        "forbidden",
                        "文件未获工作区、交付或当前视图授权",
                    ));
                }
                Some(Arc::downgrade(&scope.lifetime))
            };
            let mut params = json!({"path":path});
            if html {
                params["workspace"] = json!(workspace.is_some());
                if let Some(draft) = draft {
                    params["draft_content"] = draft;
                }
            }
            ctx.bridge
                .call_scoped_file(&ctx.manifest.id, method, params, scope)
                .await
        }
        "ui.set_status_items" => {
            #[derive(Deserialize)]
            struct Params {
                items: Vec<StatusItem>,
            }
            let p: Params = parse(params)?;
            let mut ids = BTreeSet::new();
            if p.items.len() > 6
                || p.items
                    .iter()
                    .any(|item| item.id.trim().is_empty() || !ids.insert(&item.id))
            {
                return Err(RpcError::invalid_params("状态项最多 6 个，id 须非空且唯一"));
            }
            ctx.view.update(PluginChange::StatusItems, |data| {
                data.snapshot.status_items = p.items;
            });
            Ok(json!({ "ok": true }))
        }
        "ui.set_session_tags" => {
            #[derive(Deserialize)]
            struct TagEntry {
                session_id: String,
                item: StatusItem,
            }
            #[derive(Deserialize)]
            struct Params {
                tags: Vec<TagEntry>,
            }
            let p: Params = parse(params)?;
            ctx.view.update(PluginChange::SessionTags, |data| {
                data.snapshot.session_tags = p
                    .tags
                    .into_iter()
                    .map(|entry| (entry.session_id, entry.item))
                    .collect();
            });
            Ok(json!({ "ok": true }))
        }
        "ui.set_turn_annotations" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
                request_id: String,
                items: Vec<StatusItem>,
            }
            let p: Params = parse(params)?;
            if p.items.len() > 4 {
                return Err(RpcError::invalid_params("单轮注释最多 4 项"));
            }
            ctx.view.update(PluginChange::TurnAnnotations, |data| {
                let key = (p.session_id, p.request_id);
                if p.items.is_empty() {
                    data.snapshot.turn_annotations.remove(&key);
                } else {
                    data.snapshot.turn_annotations.insert(key, p.items);
                }
            });
            Ok(json!({ "ok": true }))
        }
        "ui.set_badge" => {
            #[derive(Deserialize)]
            struct Params {
                target: String,
                #[serde(default)]
                action_id: Option<String>,
                #[serde(flatten)]
                badge: BadgeState,
            }
            let p: Params = parse(params)?;
            let badge = p.badge;
            if badge
                .tooltip
                .as_deref()
                .is_some_and(|text| text.trim().is_empty())
            {
                return Err(RpcError::invalid_params("tooltip 不能为空"));
            }
            match p.target.as_str() {
                "rail" => {
                    ctx.view.update(PluginChange::Badge, |data| {
                        data.snapshot.rail_badge = (!badge.is_empty()).then_some(badge);
                    });
                }
                "header" => {
                    let action_id = p
                        .action_id
                        .ok_or_else(|| RpcError::invalid_params("header 角标需要 action_id"))?;
                    ctx.view.update(PluginChange::Badge, |data| {
                        if badge.is_empty() {
                            data.snapshot.header_badges.remove(&action_id);
                        } else {
                            data.snapshot.header_badges.insert(action_id, badge);
                        }
                    });
                }
                _ => return Err(RpcError::invalid_params("target 必须为 rail 或 header")),
            }
            Ok(json!({ "ok": true }))
        }
        "ui.set_surface" => {
            if !params.is_object() {
                return Err(RpcError::invalid_params("形态参数必须为对象"));
            }
            let mut request: crate::SetSurfaceParams = parse(params)?;
            let entry = ctx.manifest.resolve_surface(&request)?;
            request.entry_id = Some(entry.id.clone());
            let mode = request
                .mode
                .unwrap_or_else(|| entry.surface_modes(&ctx.manifest.slots)[0]);
            ctx.surface_event(
                method,
                mode.kind_in(entry.surface_slot(mode)),
                json!(request),
            )
            .await
        }
        "ui.set_command_tab" if !ctx.manifest.slots.contains(&PluginSlot::CommandTab) => {
            Err(RpcError::new("forbidden", "插件未声明 command_tab 槽位"))
        }
        "ui.set_right_panel" if !ctx.manifest.slots.contains(&PluginSlot::RightPanel) => {
            Err(RpcError::unavailable("插件未声明 right_panel 槽位"))
        }
        "ui.set_modal" if !ctx.manifest.slots.contains(&PluginSlot::Modal) => {
            Err(RpcError::new("forbidden", "插件未声明 modal 槽位"))
        }
        "ui.set_popover" => {
            if !ctx.manifest.slots.contains(&PluginSlot::Popover) {
                return Err(RpcError::new("forbidden", "插件未声明 popover 槽位"));
            }
            if !params.is_object() {
                return Err(RpcError::invalid_params("浮卡参数必须为对象"));
            }
            let mut params: SetPopoverParams = parse(params)?;
            if params.open || params.action_id.is_some() {
                let action = ctx
                    .manifest
                    .entries
                    .header_actions
                    .iter()
                    .find(|action| {
                        action
                            .surface_modes(&ctx.manifest.slots)
                            .contains(&crate::SurfaceMode::Card)
                            && params.action_id.as_ref().is_none_or(|id| &action.id == id)
                    })
                    .ok_or_else(|| RpcError::invalid_params("未找到本插件对应的浮卡动作"))?;
                params.action_id = Some(action.id.clone());
            }
            ctx.surface_event(method, "popover", json!(params)).await
        }
        "ui.set_command_tab" | "ui.set_right_panel" | "ui.set_modal" | "app.toast" => {
            if !params.is_object() {
                return Err(RpcError::invalid_params("浮层参数必须为对象"));
            }
            let kind = match method {
                "ui.set_command_tab" => {
                    parse::<crate::ui::SetCommandTabParams>(params.clone())?;
                    "command_tab"
                }
                "ui.set_right_panel" => {
                    parse::<crate::ui::SetRightPanelParams>(params.clone())?;
                    "right_panel"
                }
                "ui.set_modal" => {
                    parse::<crate::ui::SetModalParams>(params.clone())?;
                    "modal"
                }
                _ => {
                    if !params["message"].is_string() {
                        return Err(RpcError::invalid_params("缺少 message"));
                    }
                    "toast"
                }
            };
            ctx.surface_event(method, kind, params).await
        }
        "app.get_state" => ctx.app_state(params).await,
        "app.navigate" => ctx.navigate(params).await,
        "ui.show_dialog" => ctx.show_dialog(params).await,
        "ui.pick_path" => ctx.bridge.call_app(&ctx.manifest.id, method, params).await,

        // ---- 宿主运行时密钥与日志 ----
        "app.log" => {
            #[derive(Deserialize)]
            struct Params {
                level: String,
                message: String,
            }
            let p: Params = parse(params)?;
            ctx.view.log(p.level, p.message);
            Ok(json!({ "ok": true }))
        }
        "app.secrets_get" => {
            #[derive(Deserialize)]
            struct Params {
                key: String,
            }
            let p: Params = parse(params)?;
            let value = ctx
                .settings
                .runtime_secret_get(&ctx.manifest.id, &p.key)
                .map_err(|error| RpcError::internal(error.to_string()))?;
            Ok(json!({ "value": value }))
        }
        "app.secrets_set" => {
            #[derive(Deserialize)]
            struct Params {
                key: String,
                value: String,
            }
            let p: Params = parse(params)?;
            ctx.settings
                .runtime_secret_set(&ctx.manifest.id, &p.key, &p.value)
                .map_err(|error| RpcError::internal(error.to_string()))?;
            Ok(json!({ "ok": true }))
        }
        "app.secrets_delete" => {
            #[derive(Deserialize)]
            struct Params {
                key: String,
            }
            let p: Params = parse(params)?;
            ctx.settings
                .runtime_secret_delete(&ctx.manifest.id, &p.key)
                .map_err(|error| RpcError::internal(error.to_string()))?;
            Ok(json!({ "ok": true }))
        }
        "app.secrets_list" => {
            let keys = ctx
                .settings
                .runtime_secret_list(&ctx.manifest.id)
                .map_err(|error| RpcError::internal(error.to_string()))?;
            Ok(json!({ "keys": keys }))
        }

        // ---- 其余 app.* 全部委托 HostBridge ----
        _ if method.starts_with("app.") => {
            ctx.bridge.call_app(&ctx.manifest.id, method, params).await
        }

        _ => Err(RpcError::not_found(format!("未知方法 {method}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oversized_header_retains_only_top_level_request_ids() {
        assert_eq!(
            oversized_request_id(
                br#"{"id":"r1","method":"plugins.dispatch_action","params":{"payload":"..."#
            ),
            Some(RpcId::String("r1".into()))
        );
        assert_eq!(
            oversized_request_id(br#"{"event":"ui.render","params":{"id":42,"method":"inner""#),
            None
        );
    }
}
