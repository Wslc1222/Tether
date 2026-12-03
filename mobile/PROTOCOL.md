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
  "since_seq": 42,
  "stream_id": "cc8cb489-a243-440d-932e-3cbcbc1938ce",
  "snapshot_mode": "compact"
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
  "stream_id": "cc8cb489-a243-440d-932e-3cbcbc1938ce",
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
    "permission_mode": "cli_default",
    "session_total": 0,
    "list_revision": 1,
    "workspace_session_totals": {},
    "workspace_activity": {}
  },
  "missed_events": []
}
```
`stream_id` 是桥接进程初始化时生成的 UUID v4。它在同一桥接进程内保持固定，进程重启后重新生成。客户端应保存快照返回的 `stream_id`，在重连时与 `since_seq` 一起传给 `auth.hello`。该请求字段可选，省略时沿用旧版按序号重放的行为。

若请求中的 `stream_id` 与当前实例不同，`missed_events` 返回空数组，客户端以当前 `snapshot`、`stream_id` 和 `latest_seq` 重建状态。`since_seq` 为 0 或超出 Mac 插件环形缓冲范围时也需从快照重建。其余情况按序重放 `missed_events`。
已有缓存的客户端在 `stream_id` 相同且 `since_seq == latest_seq == 0` 时，可保留本地缓存与分页状态。

`snapshot_mode` 可选，支持 `"full"`（默认）和 `"compact"`。`full` 包含完整会话及用量。`compact` 包含全部运行中、待审批或待回答的会话，并为默认展开的工作区补齐至多 5 条会话，按下文的会话列表顺序选取。默认展开的工作区包括含运行中或待处理会话的全部工作区，以及按最近活动取前 2 个工作区。活动时间相同时按工作区 ID 升序选取。运行中或待处理会话达到 5 条后不再补入历史会话，超过 5 条时仍保留全部运行中或待处理会话。其余工作区的历史从 `mobile.list_sessions` 拉取。快照中的会话内联 `usage`，`compact` 的 `usages` 只含本次返回的会话。工作区、分组、执行器、账号、大脑及其状态、待审批、待回答与权限模式在两种模式下均完整下发。

两种模式都汇总所有会话。`session_total` 是全局总数，`workspace_session_totals` 按工作区 ID 给出总数，`workspace_activity` 按工作区 ID 给出 `{pending, running, latest_updated_at_ms}`。同时待审批和待回答的会话在 `pending` 内只计一次。运行中且待处理的会话同时计入 `pending` 和 `running`。活动时间取会话的 `created_at_ms`、`updated_at_ms`、`last_attention_at_ms` 中的最大值，无会话时为 0。

`list_revision` 是当前桥接进程内的会话列表版本，初始值为 1。每次处理 `core.session_updated`、`core.session_deleted`、`core.approval_updated`、`core.question_updated` 或 `core.workspace_changed` 时递增，即使两次事件的活动时间相同。`auth.ok.snapshot` 和 `mobile.get_snapshot` 都包含此字段。

### 4.3 轻量主机探测（`auth.probe`）

```json
{"type":"auth.probe","device_id":"android-uuid","device_token":"hex-32-bytes"}
```

令牌有效时，Mac 根据当前状态定向回复主机信息、执行器 ID 和会话计数。

```json
{
  "type": "auth.probe_ok",
  "host_info": {
    "host_id": "mac-xxxx",
    "host_name": "MacBook Pro · 工作室",
    "os_version": "macOS 15.3",
    "tether_version": "0.1.0",
    "transport": "自建中继"
  },
  "runner_ids": ["codex", "agy"],
  "pending_count": 2,
  "running_count": 1,
  "session_total": 28
}
```

探测连接需要完成 `auth.hello` 才能调用 RPC 或订阅实时事件。无效或已吊销的令牌返回 `auth.error`，错误代码为 `invalid_device_token`。

### 4.4 RPC 请求与响应（`rpc.req` / `rpc.res`）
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
- `mobile.get_snapshot({mode?})` 在 RPC `result` 顶层返回快照字段以及 `host_info`、`latest_seq` 和 `stream_id`。`mode` 支持 `"full"`（默认）和 `"compact"`，快照结构同 `auth.ok.snapshot`。
- `mobile.list_sessions({workspace_id?,filter?,query?,offset?,limit?})` 从全部会话中分页查找，含 `compact` 快照省略的会话。`filter` 支持 `all`（默认）、`pending`（待审批或待回答）和 `running`。`query` 按标题、`runner_id`、模型、工作区名称或来源大脑显示名称进行不区分大小写的子串匹配。`offset` 默认 0，接受 0 到 2,147,483,647 的整数，超出范围或类型不符返回 `invalid_params`。`limit` 默认 10，非负整数会裁剪到 1–50，其中 0 裁剪为 1。会话依次按待处理优先、运行中优先、最大活动时间降序、`id` 升序排列。响应为 `{sessions,total,offset,next_offset,has_more,revision}`，每条会话内联 `usage`，`total` 是过滤和搜索后的总数，`next_offset` 为 `offset` 加上实际返回的会话数，`revision` 是生成该页时的 `list_revision`。客户端在 `has_more` 为 `true` 时用 `next_offset` 拉取下一页。若列表版本发生变化，从 `offset: 0` 重新拉取以合并同一版本的分页结果。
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

时间线首屏可调用 `core.list_session_events` 并传入 `limit`。向前翻页时传入本页首条事件 `id` 作为 `before_id`。分页响应中的 `events` 按 SQLite 写入顺序排列，`has_older` 指示页前还有事件，指定有效锚点时 `has_newer` 为 `true`。仅传 `session_id` 仍返回完整事件数组。

### 4.5 实时增量事件（`event`）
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

桥接在上述会推进列表版本的五类事件之后立即推送 `mobile.summary_updated`。它使用同一事件序列，占用紧随原事件的 `seq`，并可随 `auth.ok.missed_events` 一起重放。

```json
{
  "type": "event",
  "seq": 61,
  "event": "mobile.summary_updated",
  "data": {
    "session_total": 20,
    "list_revision": 42,
    "workspace_session_totals": {"ws-1": 14, "ws-2": 6},
    "workspace_activity": {
      "ws-1": {"pending": 1, "running": 1, "latest_updated_at_ms": 1733000000000},
      "ws-2": {"pending": 0, "running": 0, "latest_updated_at_ms": 1732999000000}
    }
  }
}
```

客户端收到该事件时，用 `data` 完整替换对应的汇总值和映射。这会反映轻快照之外的会话删除、工作区级联删除及删除最新会话后的最近活动时间。旧客户端按未知事件处理，事件游标继续推进。
