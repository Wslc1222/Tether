# Tether Mobile Relay & Client Protocol (v1)

本协议是以下三个组件的唯一契约源：
1. **自建中继服务器**：`mobile/relay`（`tether-relay`，部署在 VPS，Caddy/Nginx 提供 HTTPS/WSS 443）
2. **Mac 端 Tether v3 插件**：`mobile/bridge` → 安装产出 `plugins/mobile-bridge`
3. **Android 远控端**：`mobile/android`（原生 Kotlin + Jetpack Compose）

---

## 1. 传输拓扑

```text
Android App ──WSS──▶ tether-relay (/ws/client) ◀──WSS── Mac 插件 mobile-bridge (/ws/host)
```

- 双方均**主动出站**建立 WebSocket 连接，无需公网 IP 或端口映射。
- 中继服务器仅按 `host_id` 与 `conn_id` 转发 JSON 帧，不存储业务会话或明文密钥。
- 支持可选全局中继访问令牌 `RELAY_ACCESS_TOKEN`（查询参数 `?access=<token>` 或 `Authorization: Bearer <token>`）。

---

## 2. 中继服务器 HTTP / WebSocket 接口

### 2.1 健康检查
- `GET /healthz`
- 响应：`200 OK`
```json
{"ok": true, "service": "tether-relay", "version": "0.1.0"}
```

### 2.2 Mac 宿主机上行通道
- `GET /ws/host?host_id=<host_id>&host_key=<host_key>[&access=<relay_access_token>]`
- `host_id`：长度 6–64，仅 `[a-zA-Z0-9_-]`。
- `host_key`：Mac 插件生成的随机密钥（存 macOS Keychain），同 `host_id` 重连时新连接替换旧连接（若 `host_key` 不匹配则拒绝 `403`）。
- 中继连接建立后向 Mac 发送：
```json
{"type": "relay.host_ready", "host_id": "mac-studio-01"}
```

### 2.3 手机客户端通道
- `GET /ws/client?host_id=<host_id>[&access=<relay_access_token>]`
- 中继为该客户端分配唯一 `conn_id`（UUID）。
- 立即向客户端发送宿主在线状态：
```json
{"type": "relay.host_status", "host_id": "mac-studio-01", "online": true}
```
- 若宿主在线，中继向 Mac 发送：
```json
{"type": "relay.client_connected", "conn_id": "c-123"}
```
- 客户端断开时，中继向 Mac 发送：
```json
{"type": "relay.client_disconnected", "conn_id": "c-123"}
```
- 宿主上下线变化时，中继向当前挂载在该 `host_id` 下的所有客户端广播 `relay.host_status`。

### 2.4 中继层通用帧
1. **心跳测速（客户端/宿主 ↔ 中继）**：
   - 发送：`{"type": "relay.ping", "ts": 1733000000000}`
   - 响应：`{"type": "relay.pong", "ts": 1733000000000, "relay_ts": 1733000000012}`
2. **点对点转发（客户端 → 中继 → 宿主，以及宿主 → 中继 → 指定客户端）**：
   - 客户端发给中继：`{"type": "relay.forward", "payload": { ...应用帧... }}`
   - 中继补全 `conn_id` 后转给宿主：`{"type": "relay.forward", "conn_id": "c-123", "payload": { ...应用帧... }}`
   - 宿主发给中继（定向回复）：`{"type": "relay.forward", "conn_id": "c-123", "payload": { ...应用帧... }}`
   - 中继转给对应客户端：`{"type": "relay.forward", "payload": { ...应用帧... }}`
3. **宿主广播（宿主 → 中继 → 该 host 下全部已连接客户端；或宿主按已认证 conn_id 逐个转发）**：
   - 宿主发给中继：`{"type": "relay.broadcast", "conn_ids": ["c-123"], "payload": { ...应用帧... }}`
   - 中继将 `{"type": "relay.forward", "payload": ...}` 转发给 `conn_ids`（若省略 `conn_ids` 则发给该 `host_id` 下全部客户端）。
4. **单帧大小上限**：中继与客户端默认支持至少 **8 MiB** WebSocket 帧（用于压缩后截图上传）。

---

## 3. 扫码配对 URI 格式

Mac 插件生成一次性 6–8 位配对码（有效期 5 分钟，使用后立即失效），拼接为 URI（供扫码或复制粘贴）：

```text
tether://pair?relay=wss%3A%2F%2Frelay.example.com&host_id=mac-xxxx&code=A7K9P2&name=MacBook%20Pro&access=optional_token
```

字段说明：
- `relay`（必填）：中继根地址（`wss://...` 或开发期 `ws://...`），无末尾斜杠
- `host_id`（必填）：Mac 宿主唯一 ID
- `code`（必填）：一次性配对码
- `name`（可选）：Mac 显示名（如 `MacBook Pro · 工作室`）
- `access`（可选）：中继服务器访问令牌

---

## 4. 应用层帧（位于 `relay.forward.payload` 内）

### 4.1 首次配对（`auth.pair`）
- 手机 → Mac：
```json
{
  "type": "auth.pair",
  "pair_code": "A7K9P2",
  "device_id": "android-uuid",
  "device_name": "Pixel 9 Pro"
}
```
- Mac → 手机（成功）：
```json
{
  "type": "auth.paired",
  "device_id": "android-uuid",
  "device_token": "hex-32-bytes",
  "host_info": {
    "host_id": "mac-xxxx",
    "host_name": "MacBook Pro · 工作室",
    "os_version": "macOS 15.3",
    "tether_version": "0.1.0",
    "transport": "自建中继"
  }
}
```
- 失败返回：
```json
{"type": "auth.error", "code": "invalid_pair_code", "message": "配对码无效或已过期"}
```

### 4.2 令牌握手与断线补拉（`auth.hello`）
- 手机 → Mac：
```json
{
  "type": "auth.hello",
  "device_id": "android-uuid",
  "device_token": "hex-32-bytes",
  "since_seq": 42
}
```
- Mac 校验通过后标记该 `conn_id` 已认证，返回：
```json
{
  "type": "auth.ok",
  "host_info": {
    "host_id": "mac-xxxx",
    "host_name": "MacBook Pro · 工作室",
    "os_version": "macOS 15.3",
    "tether_version": "0.1.0",
    "transport": "自建中继"
  },
  "latest_seq": 58,
  "snapshot": {
    "workspaces": [],
    "workspace_groups": [],
    "sessions": [],
    "runners": [],
    "accounts": [],
    "brains": [],
    "brain_statuses": [],
    "pending_approvals": [],
    "pending_questions": [],
    "usages": {},
    "permission_mode": "cli_default"
  },
  "missed_events": []
}
```
> 若 `since_seq == 0` 或超出 Mac 插件环形缓冲范围，客户端以 `snapshot` 覆盖重建状态；否则按序重放 `missed_events`。

### 4.3 RPC 请求与响应（`rpc.req` / `rpc.res`）
- 手机 → Mac：
```json
{"type": "rpc.req", "id": "req-1", "method": "core.respond_approval", "params": {"session_id": "s1", "approval_id": "a1", "option_id": "allow_once"}}
```
- Mac → 手机：
```json
{"type": "rpc.res", "id": "req-1", "ok": true, "result": {"ok": true}}
```
或失败：
```json
{"type": "rpc.res", "id": "req-1", "ok": false, "error": {"code": "not_found", "message": "未找到审批请求"}}
```

**支持的 RPC 方法**：
- `mobile.get_snapshot`：拉取完整快照（结构同 `auth.ok.snapshot` + `host_info` + `latest_seq`）
- `mobile.ping`：`{"ts": 1733000000000}` → `{"ts": 1733000000000, "host_ts": 1733000000018}`
- `mobile.upload_image`：`{"filename": "shot.jpg", "mime_type": "image/jpeg", "data_base64": "..."}` → `{"path": "/abs/path/to/file.jpg", "mime_type": "image/jpeg", "name": "shot.jpg"}`
- 透传 Tether v3 内核方法（参数与返回严格遵循 `PLUGIN_CONTRACT.md`）：
  - `core.list_workspaces`、`core.list_workspace_groups`
  - `core.list_sessions`、`core.list_session_changes`、`core.get_session`、`core.create_session`、`core.update_session`、`core.delete_session`
  - `core.list_session_events`、`core.session_timeline`、`core.session_usage`、`core.all_session_usages`
  - `core.send_prompt`、`core.submit_follow_up`、`core.cancel_session`、`core.cancel_request`
  - `core.list_pending_approvals`、`core.respond_approval`
  - `core.list_pending_questions`、`core.answer_question`
  - `core.list_runners`、`core.detect_runners`、`core.list_accounts`、`core.refresh_account`
  - `core.get_permission_mode`、`core.set_permission_mode`
  - `brains.list`

### 4.4 实时增量事件（`event`）
Mac 插件将来自 Tether 宿主的主题事件附加单调递增 `seq` 转发给全部已认证手机：
```json
{
  "type": "event",
  "seq": 59,
  "event": "core.session_event",
  "data": { ...原样透传 Tether v3 宿主事件 params... }
}
```
涵盖事件名：`core.session_updated`、`core.session_deleted`、`core.session_event`、`core.usage_updated`、`core.account_updated`、`core.runners_updated`、`core.workspace_changed`、`core.queue_updated`、`core.question_updated`、`core.approval_updated`、`brains.status_changed`。
