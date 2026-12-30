# Tether Mobile LAN, Relay & Client Protocol (v1)

本协议是以下三个组件的唯一契约源：
1. **自建中继服务器**：`mobile/relay`（`tether-relay`，部署在 VPS，Caddy/Nginx 提供 HTTPS/WSS 443）
2. **Mac 端 Tether v3 插件**：`mobile/bridge` → 安装产出 `plugins/mobile-bridge`
3. **Android 远控端**：`mobile/android`（原生 Kotlin + Jetpack Compose）

---

## 1. 传输拓扑

```text
Android App ──WSS──▶ Mac 插件 mobile-bridge (/ws/lan)
Android App ──WSS──▶ tether-relay (/ws/client) ◀──WSS── Mac 插件 mobile-bridge (/ws/host)
```

- 手机优先尝试已固定证书的局域网直连。不可用时自动回退已配置的中继。中继模式双方均主动出站，无需公网 IP 或端口映射。
- 同一台手机可以先建立 LAN，再关闭旧中继连接。两条通道共用设备令牌、快照、事件序号和重放缓冲。客户端以新连接的握手结果恢复游标，避免重复消费。Mac 暂停或未配置中继时，仍可使用局域网配对和直连。
- `host_info.transport` 按当前连接填写 `局域网直连` 或 `自建中继`，适用于配对、握手、探测和快照。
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
4. **单帧大小上限**：中继收取的 WebSocket 消息和单帧均不得超过 **8 MiB**（8,388,608 字节），按 UTF-8 编码后含中继信封的完整 JSON 计量。Base64 和信封均占用额度。

---

### 2.5 Bonjour / Android NSD

Mac 的 `lan_enabled` 默认开启。Mac 首次启动直连时生成长期自签 ECDSA P-256 证书，证书及私钥经插件运行时密钥 `lan_tls_identity` 保存到 macOS Keychain。仅在条目不存在时创建，读取、解析或保存失败时停止 LAN 监听与广播，在插件界面告警，中继独立运行。关闭直连停止监听、广播、浏览及已有直连。

| 发布方 | DNS-SD 类型 | 端口 | TXT 字段 |
| --- | --- | --- | --- |
| Mac | `_tether-mobile._tcp` | WSS 监听端口 | `v=1`、`host_id=<host_id>`、`name=<显示名>`、`fp=<证书指纹前16位>` |
| 手机前台受邀页 | `_tether-phone._tcp` | HTTP 邀请端口 | `v=1`、`device_id=<device_id>`、`name=<显示名>` |

两个 `name` 均沿 UTF-8 字符边界截断至最多 64 字节。证书指纹是服务端叶证书 DER 的 SHA-256 小写 hex。Mac 仅在 `popover` 或 `settings_section` 可见时浏览手机服务，最后一个槽位隐藏即停。按服务所属接口解析地址，排除回环、未指定地址和无效地址。TXT 和邀请中的指纹前缀仅供发现，不能据此信任证书或发送设备凭据。

### 2.6 局域网直连

手机主动连接 `wss://<ip>:<port>/ws/lan`，IPv6 地址加方括号。禁止明文回退。Mac 立即发送以下状态。

```json
{"type":"relay.host_status","host_id":"mac-test","online":true}
```

双方沿用 2.4 节的 `relay.ping`、`relay.pong` 和 `{"type":"relay.forward","payload":{...}}`。客户端无需发送 `conn_id`。每个 LAN 连接由 Mac 分配内部编号，客户端不能指定目标或上报其他客户端断开。LAN 消息及单帧同样按含信封的 UTF-8 字节数限制为 8 MiB，超限降级见文末。

直连使用应用层 JSON 心跳。Mac 每 15 秒发送一次 `relay.ping`，在心跳检查时连续至少 45 秒没有收到任何帧才判空闲超时。正常业务流量同样证明连接存活，单次 Pong 延迟不应导致断开。WebSocket 控制帧 Ping/Pong 与应用层心跳独立。握手、写入错误和连接关闭另行处理。

### 2.7 Mac 邀请手机

方向 A 由手机发现 Mac 后直接发起配对。方向 B 由 Mac 发现手机后向解析出的 IP 和端口发送 HTTP `POST /tether/lan-invite`，超时 3 秒，`Content-Type: application/json`。请求不带授权头、设备令牌、中继凭据或私钥。

```json
{"v":1,"host_id":"mac-test","host_name":"工作室","lan_port":52401,"cert_fp_prefix":"abababababababab","os_version":"macOS 15.3","tether_version":"0.1.0"}
```

`lan_port` 是 Mac 的非零 u16 WSS 端口。Mac 只接受 HTTP/1.0 或 HTTP/1.1 的完整状态行，状态码必须恰为 `202`。其他状态码（包括其他 2xx）、格式错误或超时均视为邀请失败。

| HTTP 响应 | 含义 |
| --- | --- |
| `202 Accepted` | 手机已受理邀请，等待用户确认，尚未配对。 |
| `400 Bad Request` | 请求格式或参数无效，手机拒绝受理。 |
| `409 Conflict` | 当前状态冲突，手机无法受理新邀请。 |
| `429 Too Many Requests` | 邀请过于频繁，请稍后重试。 |

HTTP 请求仅唤醒邀请界面。手机确认后向来源 Mac 主动拨号，按 4.1.1 节发起 `initiated_by="host"` 的请求。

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

#### 4.1.1 首次局域网配对与老设备固定证书

方向 A、方向 B 和已持有中继设备令牌但尚无 LAN Pin 的手机使用同一握手。首次连接不发送已有令牌。手机只在 LAN 的 `relay.forward.payload` 中发送以下请求，`initiated_by` 取 `phone`（默认）或 `host`，`nonce` 是新生成的 16 字节随机数编码为 32 位小写 hex。中继收到该请求时返回 `auth.error`，`code="forbidden"`。

```json
{"type":"auth.lan_request","device_id":"pixel","device_name":"Pixel","nonce":"00000000000000000000000000000003","initiated_by":"phone"}
```

Mac 返回待审状态并展示确认码。请求 ID 采用 `lan-req-<u64>`，绑定当前连接代次，单次有效。每个设备只保留最新请求，全局最多 5 条，满额返回 `unavailable`。断开即撤销。拒绝、超时和被新请求替换各返回 `auth.error`，错误码依次为 `lan_request_rejected`、`lan_request_expired`、`lan_request_superseded`。

```json
{"type":"auth.lan_pending","request_id":"lan-req-42","expires_in_sec":60}
```

**SAS 确认码**由双方独立计算。手机使用本次 TLS 握手实际收到的证书计算完整指纹。拼接以下五行，以单个 LF 分隔，末尾无换行，按 UTF-8 求 SHA-256。取摘要前四字节作大端无符号 u32，对 1,000,000 取余，左补零至六位，再以 `XXX-XXX` 显示。

```text
tether-lan-pair-v1
{server_cert_sha256_lower_hex}
{host_id}
{device_id}
{nonce_lower_hex}
```

固定向量使用 `ab` 重复 32 次作为指纹、`mac-test`、`pixel` 和上例 nonce。摘要前四字节为 `2b568865`，确认码为 `091-301`。两端显示一致且 Mac 用户同意后，写入设备记录并在原连接上回复。

```json
{
  "type":"auth.paired",
  "device_id":"pixel",
  "device_token":"<32 字节随机令牌的 hex>",
  "host_info":{"host_id":"mac-test","host_name":"工作室","os_version":"macOS 15.3","tether_version":"0.1.0","transport":"局域网直连"},
  "cert_fingerprint":"abababababababababababababababababababababababababababababababab",
  "relay_config":{"relay_url":"wss://relay.example.com","relay_access_token":null}
}
```

手机核对 `cert_fingerprint` 与本次证书的 64 位小写 hex 指纹一致后保存完整 Pin 和新令牌。后续直连必须先校验完整 Pin 才能静默发出 `auth.hello` 或 `auth.probe`。不匹配时禁止向该连接发送旧凭据，重新固定须显式配对。

扫码、LAN 同意、吊销串行更新设备记录。变更排队、写入和回滚期间，旧令牌继续有效，已认证连接照常接收事件和 RPC 回复。写入失败时保留旧记录。写入完成时若新配对连接已断开，Mac 先回滚到写入前的记录，再处理下一项变更。仅在吊销写入成功，或重配写入成功且新凭据已加入原配对连接的发送队列时，Mac 才撤销旧令牌，并向两条通道上的旧认证会话及等待握手的连接发送 `auth.error`（`invalid_device_token`）。

#### 4.1.2 可选中继配置

LAN 的 `auth.paired` 和已认证 TLS 连接的 `auth.ok`（LAN WSS 或 WSS 中继）可含 `relay_config`。明文 `ws://` 通道不下发配置，`ws://` 地址也绝不自动同步。

| 值 | 手机处理 |
| --- | --- |
| `{"relay_url":"wss://relay.example.com","relay_access_token":"<token>"}` | 保存有效的 WSS 中继根地址及访问令牌。令牌为 `null` 表示该中继无需令牌。 |
| 字段缺省或为 `null` | 保留已有配置。 |
| `{"cleared":true}` | Mac 曾配置有效 WSS 中继且用户显式清空地址，删除本机保存的对应中继配置。 |

`auth.ok` 不携带 `lan_cert_fingerprint` 或 `cert_fingerprint`，不得用它静默新增或替换证书 Pin。

### 4.2 令牌握手与断线补拉（`auth.hello`）
- 手机 → Mac：
```json
{
  "type": "auth.hello",
  "device_id": "android-uuid",
  "device_token": "hex-32-bytes",
  "since_seq": 42,
  "stream_id": "cc8cb489-a243-440d-932e-3cbcbc1938ce",
  "snapshot_mode": "compact",
  "capabilities": ["bots", "snapshot_sync"]
}
```
- Mac 校验设备令牌后返回以下回复。只有回复成功入队后才将该连接标为已认证。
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
    "bots": [],
    "plugins": [],
    "bot_statuses": [],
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
`capabilities` 是可选的字符串数组。每次 `auth.hello` 都为当前连接协商协议格式。声明 `"bots"` 时，桥接按下文的 Bot 格式返回快照、RPC 结果、补拉事件和实时事件。若客户端省略该数组或数组不包含 `"bots"`，新版桥接为该客户端沿用旧格式。同一对象只发送一套字段。

| 内容 | 声明 `"bots"` | 未声明 `"bots"` |
| --- | --- | --- |
| 快照中的描述符和状态 | `bots`、`bot_statuses` | `brains`、`brain_statuses` |
| 会话来源 `origin` | `{"type":"bot","bot_id":"dot"}` | `{"type":"brain","brain_id":"dot"}` |
| 会话指令标记 | `has_bot_prompt` | `has_brain_prompt` |
| 状态对象中的标识 | `bot_id` | `brain_id` |
| 列表 RPC 及响应字段 | `bots.list` 返回 `bots`、`statuses` | `brains.list` 返回 `brains`、`statuses` |
| 状态事件 | `bots.status_changed` | `brains.status_changed` |

旧版桥接忽略 `capabilities`，始终使用旧格式。新版 Android 可解码两种格式，刷新列表时先调用 `bots.list`。仅当主机返回 `not_found`、`method_not_found` 或 `unknown_method` 时，Android 才向同一主机改用 `brains.list` 重试一次。

#### 快照同步与恢复

`"snapshot_sync"` 与 `"bots"` 独立协商，表示客户端支持第 4.5 节的快照失效通知。已配对设备仍需在每条连接上验证令牌。局域网证书固定和首次配对确认流程不变。

- 桥接在 `host.init` 后预热 Bot、插件、待审批、待回答、会话用量及权限模式。只有同一轮六项宿主查询全部成功且能重放查询期间的变更，快照才完整。失败或超时后按 1、2、4、8、16、30 秒退避重试，间隔最多 30 秒。
- 已有完整快照时立即回复 `auth.ok`。上次成功刷新距今至少 30 秒时可在回复后异步刷新，刷新期间仍使用上一份完整基线及实时变更。
- 冷启动或刷新失败待恢复时，支持 `"snapshot_sync"` 的连接最多等待 3 秒，其他连接最多等待约 8 秒。期限届满仍未就绪时，桥接先返回当前快照。重复握手、断开、重配成功或吊销会清除旧等待记录，每次有效握手只回复一次。
- 如果曾下发降级快照，下一次完整收敛时桥接更换 `stream_id`，保持正序号连续。即使降级连接已断开，持旧标识重连的客户端也必须使用新快照重建。仍在线且支持同步的降级连接会收到失效通知。未声明能力的连接不接收该通知，可主动刷新或重连取得完整状态。

`stream_id` 是桥接进程初始化时生成的 UUID v4，进程重启或上述降级恢复时重新生成。客户端应保存快照返回的 `stream_id`，在重连时与 `since_seq` 一起传给 `auth.hello`。该请求字段可选，省略时沿用旧版按序号重放的行为。

若请求中的 `stream_id` 与当前实例不同，`missed_events` 返回空数组，客户端以当前 `snapshot`、`stream_id` 和 `latest_seq` 重建状态。`since_seq` 为 0 或超出 Mac 插件环形缓冲范围时也需从快照重建。其余情况按序重放 `missed_events`。
已有缓存的客户端在 `stream_id` 相同且 `since_seq == latest_seq == 0` 时，可保留本地缓存与分页状态。

`snapshot.permission_mode` 表示 Mac 的全局默认执行权限，可选值为 `cli_default`（跟随 CLI 原生）、`read_only`（只读）、`auto_execute`（自动执行）和 `full_access`（完全访问）。Android 收到未知模式或 null 时按 `cli_default` 显示，不回写主机。

`snapshot_mode` 可选，支持 `"full"`（默认）和 `"compact"`。`full` 包含完整会话及用量。`compact` 包含全部运行中、待审批或待回答的会话，并为默认展开的工作区补齐至多 5 条会话，按下文的会话列表顺序选取。默认展开的工作区包括含运行中或待处理会话的全部工作区，以及按最近活动取前 2 个工作区。活动时间相同时按工作区 ID 升序选取。运行中或待处理会话达到 5 条后不再补入历史会话，超过 5 条时仍保留全部运行中或待处理会话。其余工作区的历史从 `mobile.list_sessions` 拉取。快照中的会话内联 `usage`，`compact` 的 `usages` 只含本次返回的会话。工作区、分组、执行器、账号、Bot 及其状态、待审批、待回答与权限模式在两种模式下均完整下发。

两种模式都汇总所有会话。`session_total` 是全局总数，`workspace_session_totals` 按工作区 ID 给出总数，`workspace_activity` 按工作区 ID 给出 `{pending, running, latest_updated_at_ms}`。同时待审批和待回答的会话在 `pending` 内只计一次。运行中且待处理的会话同时计入 `pending` 和 `running`。活动时间取会话的 `created_at_ms`、`updated_at_ms`、`last_attention_at_ms` 中的最大值，无会话时为 0。

`list_revision` 是当前桥接进程内的会话列表版本，初始值为 1。每次处理 `core.session_updated`、`core.session_deleted`、`core.approval_updated`、`core.question_updated` 或 `core.workspace_changed` 时递增，即使两次事件的活动时间相同。`auth.ok.snapshot` 和 `mobile.get_snapshot` 都包含此字段。

快照的 `bots` 是 BotDescriptor 数组，每项形如 `{"id":"dot","display_name":"OpenAI Dot"}`。`bot_statuses` 是 BotStatus 数组，每项形如 `{"bot_id":"dot","display_name":"OpenAI Dot","state":"connected","detail":null}`。`state` 可取 `disconnected`、`local_ready`、`connected` 或 `error`，`detail` 为可选的状态说明。

由 Bot 发起的会话使用 `"origin":{"type":"bot","bot_id":"dot"}`，其中 `bot_id` 对应 BotDescriptor 的 `id`。会话的布尔字段 `has_bot_prompt` 独立表示该会话是否收到过 Bot 指令。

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
- `mobile.get_snapshot({mode?})` 在 RPC `result` 顶层返回快照字段以及 `host_info`、`latest_seq` 和 `stream_id`。`mode` 支持 `"full"`（默认）和 `"compact"`，快照结构同 `auth.ok.snapshot`。该 RPC 发起或复用一轮宿主刷新，成功后返回完整快照。刷新失败或处于失败退避期时返回 `unavailable`，客户端应保留当前状态并退避重试。
- `mobile.list_sessions({workspace_id?,filter?,query?,offset?,limit?})` 从全部会话中分页查找，含 `compact` 快照省略的会话。`filter` 支持 `all`（默认）、`pending`（待审批或待回答）和 `running`。`query` 按标题、`runner_id`、模型、工作区名称或来源 Bot 的显示名称进行不区分大小写的子串匹配。`offset` 默认 0，接受 0 到 2,147,483,647 的整数，超出范围或类型不符返回 `invalid_params`。`limit` 默认 10，非负整数会裁剪到 1–50，其中 0 裁剪为 1。会话依次按待处理优先、运行中优先、最大活动时间降序、`id` 升序排列。响应为 `{sessions,total,offset,next_offset,has_more,revision}`，每条会话内联 `usage`，`total` 是过滤和搜索后的总数，`next_offset` 为 `offset` 加上实际返回的会话数，`revision` 是生成该页时的 `list_revision`。客户端在 `has_more` 为 `true` 时用 `next_offset` 拉取下一页。若列表版本发生变化，从 `offset: 0` 重新拉取以合并同一版本的分页结果。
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
  - `bots.list` 返回 `{"bots":[...],"statuses":[...]}`，两个数组分别对应快照中的 `bots` 和 `bot_statuses`。
- 已认证连接可调用第 4.6 节列出的十一个 `plugins.*` 方法。

时间线首屏可调用 `core.list_session_events` 并传入 `limit`。向前翻页时传入本页首条事件 `id` 作为 `before_id`。分页响应中的 `events` 按 SQLite 写入顺序排列，`has_older` 指示页前还有事件，指定有效锚点时 `has_newer` 为 `true`。仅传 `session_id` 仍返回完整事件数组。

### 4.5 实时增量事件（`event`）
Mac 插件为可重放事件分配连续递增的正整数 `seq`，转发给全部已认证手机。同一连接严格按 FIFO 发送所有正序号事件，包括每条 `mobile.summary_updated`。不得跳号、合并或丢弃后继续发送。LAN 每连接发送队列最多 192 帧且编码后总计不超过 16 MiB。达到任一上限而无法入队时关闭该连接，客户端按最后已应用的游标重连补拉，无法连续重放时从快照恢复。接收端发现序号缺口时不得越过缺口推进游标。

本节的快照失效通知与第 4.6 节的四类临时事件使用保留值 `0`。桥接仅向已认证并声明 `"snapshot_sync"` 的连接发送以下控制事件。

```json
{"type":"event","seq":0,"event":"mobile.snapshot_invalidated","data":{}}
```

降级快照完整收敛时通知需要同步的连接。后台刷新在重放并发事件后发现六项数据有新增、修改或删除时，也通知支持同步的在线连接。此事件不写入重放缓冲，不改变 `latest_seq`，不能按普通正序号事件去重。客户端应在当前认证代次调用 `mobile.get_snapshot`，应用完整快照及其 `stream_id`、`latest_seq`，保留更新的连续事件，丢弃旧连接的迟到回复。

普通有序事件示例如下。
```json
{
  "type": "event",
  "seq": 59,
  "event": "core.session_event",
  "data": { ...原样透传 Tether v3 宿主事件 params... }
}
```
涵盖事件名：`core.session_updated`、`core.session_deleted`、`core.session_event`、`core.usage_updated`、`core.account_updated`、`core.runners_updated`、`core.workspace_changed`、`core.queue_updated`、`core.question_updated`、`core.approval_updated`、`core.permission_mode_updated`、`bots.status_changed`。

`bots.status_changed` 的 `data` 为 `{"status": BotStatus}`。客户端按 `status.bot_id` 新增或更新对应的 Bot 状态。

全局默认权限改变时，`core.permission_mode_updated` 的 `data` 形如 `{"mode":"full_access"}`。桥接和手机同步更新默认权限。该事件参与重放，不改变 `list_revision`。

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

### 4.6 远程插件视口

`mobile-bridge` 通过 v3 清单 `remote_surface = true` 和 `subscribe = ["*", "plugins"]` 接入宿主。通配符不包含 `plugins`。手机沿用第 4.4 节的 RPC 信封，参数为 JSON 对象。仅 `auth.hello` 成功后的连接可用，配对和探测不会建立已认证会话。未认证时返回 `unauthorized`，未开放的方法返回 `not_found`，无效参数返回 `invalid_params`。宿主的 `forbidden`、`not_found`、`unavailable` 等错误保留原始 `code` 和 `message`。

#### 快照和摘要

`auth.ok.snapshot.plugins` 和 `mobile.get_snapshot` 的 `result.plugins` 在 full、compact 两种模式下都包含完整摘要数组。旧客户端可忽略新增字段，连接旧桥接时缺省视为空数组。视图树由客户端按需获取。每个摘要包含以下字段。

| 字段 | 类型与语义 |
| --- | --- |
| `id`、`name`、`version` | 字符串 |
| `description`、`icon`、`error_message` | 字符串或 null |
| `enabled`、`has_entry` | 布尔值 |
| `state` | stopped、running 或 crashed |
| `slots`、`entries`、`webview` | v3 槽位名数组、入口对象、WebView 入口对象或 null |
| `view_context` | 当前插件主视图上报的 `{view,workspace_id,session_id,runner_ids}`，未上报、停用或停止时为 null。会话或工作区删除后相应 ID 随摘要更新清除。 |
| `panel_header` | 布尔值，旧宿主省略时按 true 处理。false 表示插件自行提供右侧面板标题与关闭入口。Android 在声明式内容就绪或当前槽位的 WebView 页面加载完成后隐藏宿主顶栏，加载中、失败、崩溃或网页位于其他槽位时保留宿主关闭入口。 |
| `popover_header` | 布尔值，旧宿主省略时按 true 处理。false 表示插件提供浮卡首行和关闭入口，入口提示仍使用动作 label。 |
| `right_panel_width`、`popover_size` | 可空像素宽度及 sm、md、lg 之一。入口根据 entries 中的 placement、requires 与主视图的 context_actions 展示，主视图不借用指挥台的业务焦点。 |
| `rail_badge`、`header_badges`、`status_items`、`session_tags` | 可空角标、按 action_id 索引的角标、状态项数组、按 session_id 索引的状态项 |

顶栏和抽屉按同一规则筛选动作。主视图仅用自身 `view_context` 判断能力，外部工具须获 `context_actions` 接纳并满足全部 `requires`。抽屉保留独立导航入口，动作型入口仅派发首个匹配动作，无匹配则隐藏。系统入口不要求业务上下文。

摘要不包含启动命令、设置值、密钥或日志。UiNode、槽位和状态项沿用 Tether v3 的声明式结构。

#### RPC

| 方法及 params | result 与行为 |
| --- | --- |
| `plugins.list({})` | `{plugins:[...摘要]}` |
| `plugins.get_views({plugin_id,slots?,ensure_started?})` | `{plugin_id,views,rail_badge,header_badges,status_items}`。views 按槽位名映射到 UiNode。省略 slots 返回全部。ensure_started 默认 false，传 true 时按需启动已启用的插件。 |
| `plugins.set_slot_visible({plugin_id,slot,visible})` | `{visible,merged_visible}`。显示已声明槽位时按需启动已启用插件。各端独立持有引用，merged_visible 表示桌面或任一远端仍可见。 |
| `plugins.dispatch_action({plugin_id,action_id,payload?,source?,slot?})` | `{ok:true}`。source 默认 slot，payload 和 slot 默认 null。客户端无需传 origin。宿主向插件派发 `ui.action` 时强制写入 `params.origin = "remote"`，忽略请求中伪造的 origin，并将已有的 `payload.origin` 覆盖为 `"remote"`。只有桌面本机动作的来源为 `"desktop"`，插件不可从 source 或载荷推断来源。 |
| `plugins.respond_dialog({request_id,submitted,values?})` | 用当前认证会话回复表单。values 为字段键到值的对象，默认 `{}`。成功返回 `{ok:true}`。其他连接、已结束的请求或过期请求返回 `not_found`。 |
| `plugins.set_context({active_workspace_id?,active_session_id?})` | `{ok:true}`。省略保留、null 清除、字符串替换。V1 共用宿主上下文和视图树，各端选择会相互影响。 |
| `plugins.read_local_image({plugin_id,path})` | `{mime_type,data_base64,filename}`。相对路径按当前工作区解析。允许插件数据、缓存和白名单工作区内的图片。目录外仅限当前视图显式引用的绝对文件路径，拒绝越界相对路径或符号链接。引用包括 `image.path`、`chat_message.images[].path`、`avatar.src`、`chat_message.sender.avatar_src` 和 `textarea` / `chat_composer` 的 `completions[].items[].avatar_src`。宿主上限 10 MiB，另受下文中继限制。 |
| `plugins.webview_activate({plugin_id})` | `{active_plugin_id}`。每条连接只有一个活跃 WebView，激活时使用目标清单的初始订阅。显式传 null 注销。 |
| `plugins.webview_init({plugin_id})` | 返回 v3 host.init 的 params。初始化和 settings.updated 均剔除 secret 设置键。 |
| `plugins.webview_rpc({plugin_id,method,params?})` | 返回内层 WebView RPC 结果。events.subscribe 只替换当前连接的订阅。禁止转发 app.secrets_* 和 plugins.*。 |
| `plugins.read_asset({plugin_id,path})` | `{mime_type,data_base64}`。仅 WebView 插件目录内不超过 4 MiB 的常规文件。拒绝绝对路径、父目录、NUL 和越界链接。 |

**v3 头像字段**。节点 `avatar` 新增可选 `shape`、`src`、`seed`、`variant`，`size` 支持 `xs`、`sm`、`md`、`lg` 或 18 到 96 的整数像素。消息发送者与补全项使用 `avatar_shape`、`avatar_src`、`avatar_seed`、`avatar_variant`。省略或 null 沿用原显示。形状为 `circle` 或 `squircle`。图片通过 `plugins.read_local_image` 读取并居中裁切，失败时按种子、消息图标、首字母顺序回退。生成风格为 `face`（默认）、`bauhaus`、`pixel`，UTF-8 FNV-1a 与 Mulberry32 的取样顺序见 `PLUGIN_CONTRACT.md`。旧客户端可以忽略新增头像字段。

手机不可通过 `plugins.*` 操作 `mobile-bridge` 自身的配对管理界面。Mac 按挂载可见范围、传输通道和需要转换的 `bots` 能力分组，跳过空集合。仅中继使用 `relay.broadcast`，其中 `conn_ids` 及定向回复的 `conn_id` 均保留中继原始 UUID。LAN 为每个目标单独发出 `relay.forward`。中继断线或更换不清理 LAN，单个 LAN 断开不清理其他连接。

每次认证成功分配递增的 `session_gen`。桥接在 `set_slot_visible`、`webview_activate`、`webview_rpc`、`dispatch_action`、`respond_dialog` 上强制注入内部 `surface_id`（`relay:{conn_id}:{session_gen}` 或 `lan:{编号}:{session_gen}`），忽略手机自填的同名字段。收到 `relay.client_disconnected`、设备被吊销或重新配对、同一连接重新握手、中继断开或更换时，桥接只释放旧代次的槽位、活跃 WebView、动作来源、面板状态及待处理表单。迟到的回复不能修改新代次。内部 `plugins.release_surface` 由桥接发送，手机无权调用。桥接进程退出由宿主统一回收。

#### 事件和游标

所有事件均使用 `{type:"event",seq,event,data}` 信封。

| event | data | 投递与重放 |
| --- | --- | --- |
| `plugins.changed` | `{plugin_id,change,plugin}`，change 为 enabled、state、badge、status_items、session_tags 或 view_context，plugin 为完整摘要 | 更新快照并广播给所有已认证连接。与核心事件共享正整数 seq 和最近 2,000 条的重放缓冲，不改变会话 list_revision。 |
| `plugins.view_updated` | `{plugin_id,slot,root}` | 仅挂载该插件和槽位的连接，替换整棵树。 |
| `plugins.view_patched` | `{plugin_id,slot,key,node}` | 仅挂载该插件和槽位的连接，按 key 替换节点。 |
| `plugins.surface_event` | `{plugin_id,kind,params}` | 定向事件只发给对应代次的已认证连接，即使尚未挂载槽位。桥接剥离内部 surface_id。明确远端动作产生的 toast 只发给发起手机。未定向的 toast 和 command_tab 广播，其他未定向浮层按插件挂载转发。navigate 和 dialog 必须有明确的目标视口。 |
| `plugins.webview_event` | `{plugin_id,event,params}` | 仅向 surface_id 对应的已认证连接投递。手机不可见内部 surface_id。 |

桌面 v3 的 `ui.set_surface` 在宿主内转换为现有 `kind`。card 对应 popover，panel 对应 right_panel，tab 对应 command_tab。跨形态迁移先向同一视口发旧槽位的 `open:false`，再发新槽位的 `open:true`。面板 mode 仍只表示 overlay 或 docked。桥接丢弃未知 kind，定向消息和广播执行同一规则。

后四类事件固定 `seq = 0`，按连接实时处理，不参与去重、游标推进或重放。只有正序号事件更新 `latest_seq` 和重连使用的 `since_seq`。客户端重连成功后丢弃旧视图基线，重新挂载可见槽位并调用 `plugins.get_views`，重新激活 WebView。挂载时可先收到首帧。若补丁缺少基线，可重新拉取该槽位。旧客户端忽略零序号事件即可。

`modal` 的 `size` 支持 `sm`、`md`（默认）、`lg` 和 `full`。桌面 `full` 使用接近全屏的固定布局，移动端可按视口适配。

动作首次触发 `right_panel`、`command_tab`、`popover` 或 `modal` 时，由最近的动作来源决定接收视口。宿主维护同一视口的面板状态，供插件后续调用 `app.get_state` 判断开关。客户端显示或关闭面板时仍须同步槽位可见性。Mac 主动操作时读取和更新桌面面板，不改变手机面板。只有来源未知时才按挂载关系回退。

`kind="navigate"` 表示插件响应手机动作调用了 `app.navigate`。仅发给该认证代次，外层 plugin_id 表示调用插件。params 中的 view 是 `command`、`plugins`、`settings`、`bot_web` 或 `plugin:<id>`，plugin_id 为目标插件 ID 或 null，session_id 为指定会话 ID 或 null。`bot_web` 是桌面内置视图。Android 暂不提供独立的 Bot 网页视图，因此忽略该跳转。目标插件必须已启用且提供 main_view。会话标签跳转群聊、任务面板打开会话均使用此事件。

```json
{"type":"event","seq":0,"event":"plugins.surface_event","data":{"plugin_id":"example","kind":"navigate","params":{"view":"command","plugin_id":null,"session_id":"s1"}}}
```

`kind="dialog"` 的 `params` 包含字符串 `request_id` 和 v3 表单 `dialog={title,description?,submit_label?,cancel_label?,fields?}`。字段沿用 v3 SettingFieldSpec。`kind="bot"` 从 `bots` 读取选项，显示 `display_name`，选中后提交 `id`。宿主投递前校验 default 的类型，允许省略或 null。select 的选项非空、值唯一且非空白，标签非空白，非 null 默认值必须在选项内。提交时回传 `submitted=true` 和字段值，取消时回传 `submitted=false`。原插件收到 `{submitted,values}`。客户端断连、重握手、吊销、桥接退出或等待超过 10 分钟时，宿主自动以 `{"submitted":false,"values":{}}` 结束请求。表单事件不重放。

插件 UI 使用 `tone="bot"` 显示 Bot 强调色，使用 `icon="bot"` 显示机器人图标。

#### 传输边界

含图片的 `plugins.dispatch_action` 在宿主 NDJSON 通道可使用 162 MiB 大帧。手机仍须遵守直连和中继的 8 MiB 单帧上限。

Base64 编码前恰好 6 MiB 的图片会在编码后占满 8 MiB，无法再容纳 JSON 信封。桥接按实际序列化大小检查，超限 RPC 返回同一请求 ID 和 `payload_too_large`，连接保持可用。超限的临时事件改为向原接收方发送 toast。若认证回复因重放记录超限，桥接清空 missed_events，客户端按第 4.2 节从快照恢复。单独的快照也必须能装入一帧。
