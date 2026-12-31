# Tether 架构设计

> 实现基线为 Workspace `0.1.0` 的批次 3B。桌面宿主已接入原生 Bot 网页、统一问答、权限审批、富内容和插件宿主。当前插件协议为 v3。验证范围见第 5 节。

## 1. 总体拓扑

```text
层 1  tether-bots
      BotAdapter · BotManager · 回环 MCP · 隧道 · Keychain
                              ↕ TetherRuntime / RuntimeEvent
层 2  tether-core
      工作区 · Session · SQLite · EventBus
      tether-app
      GPUI 指挥台 · Bot 网页 WKWebView · RichBlockRegistry · UNUserNotificationCenter
                              ↕ AgentRunner / NDJSON 声明式 UI
层 3  tether-core::runner / tether-core::runners
      AgentRunner 契约 · agy · codex
      tether-plugins
      清单发现 · NDJSON 协议 · 子进程宿主
```

| Crate | 实现与边界 |
| --- | --- |
| `tether-core` | `runtime` 协调工作区白名单、会话状态与请求执行。通过 `session`、`event`、`storage` 持久化统一记录，通过 `bus` 发布 `RuntimeEvent`。依赖范围排除 UI、HTTP 框架与特定 Bot SDK。 |
| `tether-bots` | `manager` 管理适配器描述符、配置及连接生命周期，`dot` 和 `grok` 实现传输适配，`mcp` 将远程工具调用映射到同一个 `TetherRuntime`。状态和事件由宿主订阅。 |
| `tether-plugins` | `manifest` 发现并验证清单，`host` 管理独立插件进程、生命周期、视图快照和活跃插件 WebView 的 v3 RPC 与事件投递，`rpc` 定义双向帧，`ui` 定义声明式视图。 |
| `tether-app` | `state` 将内核事件投影为界面状态，`ui` 负责指挥台、设置及声明式插件渲染。Bot 网页由 `webview` 承载，交互 HTML 由 `embed_webview` 承载，`notifications` 负责 macOS 原生交付。执行器和隧道的启动分别由 `tether-core` 和 `tether-bots` 负责。 |

## 2. 核心设计

### 2.1 统一会话模型

- `Session` 记录 `workspace_id`、`runner_id`、`origin`、`has_bot_prompt`、`external_session_id`、`model`、`thinking_level`、状态及时间戳。`origin` 为 `Local` 或 `Bot { bot_id }`，状态为 `Idle`、`Running`、`Completed`、`Failed` 或 `Cancelled`。
- 侧栏与会话顶栏用执行器提供的 `RunnerBrand` 渲染彩色线条图标。有 Bot 来源或收到过 Bot 指令的会话在顶栏显示「来源 → 执行器」，侧栏仅在鼠标悬停于该会话行或打开该行菜单时显示 13px 的 Bot 来源图标。会话列表还显示运行、未读、待回答和待确认状态。
- Tether 只在本地 SQLite 记录自身会话及 `SessionEvent`，包括指令、图片引用、思考摘要、正文增量、工具步骤和终态结果。CLI 原生会话由各 CLI 管理，Tether 通过 `external_session_id` 续聊，或经「在系统终端打开」交回 CLI。
- 本地输入框把模型作为显式必选项。所选模型提供思考档位时，思考程度也是必选项。新会话复用最近的有效选择，启动后可从最近的本地会话回填。远程 MCP 发起会话可省略 `model` 和 `thinking_level`，使用探测到的默认值，Runner 报告实际配置时可回填。
- 侧栏以顶层工作区和可折叠的单层分组组织会话。工作区可跨组拖拽，工作区与分组顺序均保存在 SQLite。 工作区与工作区分组的折叠状态保存在 macOS `NSUserDefaults`，启动恢复当前会话时保留侧栏折叠状态。会话支持「最近完成」「最近创建」「按名称」「手动排序」。完成、失败、新提问和新审批推进内核的会话时间戳，并将该会话移至手动顺序首位。同工作区内拖拽会话自动进入手动排序，排序模式与手动会话顺序保存在 macOS `NSUserDefaults`。「定位当前会话」展开必要分组和分页，在侧栏滚动并短暂高亮目标，主区维持当前视图。工作区和会话的右键菜单提供所在层级的管理操作。
- SQLite 的 `runtime_settings.attachment_store_id` 隔离各库的 `attachments/stores/<id>`。桌面草稿在 `drafts/<run_id>` 由引用计数持有，启动时仅回收可取得运行锁的旧草稿。发送时锁外复制草稿或写入插件内联字节到 `sessions/<session_id>`，未公开的提交产物失败时自动回滚。每条排队指令和插话单独持有路径清单，运行时退出只释放清单，遗留文件由显式孤儿扫描复核。Prompt 与相对路径索引 `session_attachments` 同事务写入。桌面在后台执行会话删除与工作区移除，事务提交并更新内存后立即发布删除事件。撤队同步更新并发布队列，仅附件回收在后台执行。无待回收文件时跳过复核，否则在删除成功后于运行时状态锁外复核数据库身份、独占归属、剩余事件、队列与插话引用。只有确认未被借用的文件才回收，核对失败时保留文件。最后一个借用者删除后可显式扫描清理。
- 设置与插件共用显式扫描和确认清理。仅扫描 UUID 图片文件，排除活跃提交、已登记路径及全部历史引用。多库共用根目录或数据库同目录存在其他 SQLite 文件（包括未升级库）时跳过扁平文件，同库多实例运行时暂停扫描。发现同一附件库 ID 对应不同数据库路径时，保留共享标记并停止扫描，避免遗漏已关闭副本的引用。不会自动清扫会话目录，也不清扫插件目录。
- `ImageAttachment` 在指令事件中保存本地文件路径与 MIME 类型。桌面输入框支持选择、拖入和粘贴图片，`agy` 与 `codex` 均支持本地图片输入。当前 MCP 发起与续聊工具接收文本指令。
- 执行器将结构化问答与权限请求分别通过 `RunnerControl` 交给内核，指挥台在输入框上方呈现行内轻卡片。统一问答支持选项和自定义答复，按执行器能力处理多选、跳过与密钥输入。
- `SessionUsage` 保存执行器实际报告的上下文、本轮用量及累计 Token。流式更新只写内存并发布 `UsageUpdated`，在轮次结束时写入 SQLite。可选字段保留缺失状态。

- `owner_plugin` 独立于 `origin`，插件只可通过 `core.create_session` 的 `managed: true` 创建自身托管会话。首次升级在同一 SQLite 事务内按最早有效 `plugin:<id>` 或 `plugin:<id>:…` 的 Prompt 回填历史会话及变更表，迁移后不再根据发送者认领。删除前记录归属，增量查询在 SQL 分页前过滤。升级后清空旧列表并从 0 重同步，按 `workspace_id + scope + owner_plugin` 分开维护游标。范围为 `main`、`plugin`、`all`，内核及插件默认全部，Bot MCP 默认仅发现主会话。按已知 ID 操作不受发现范围限制。

### 2.2 可插拔 Bot 层（`tether-bots`）

`BotAdapter` 提供描述符、状态订阅、连接与断开、终态事件推送契约。`BotManager` 默认注册 OpenAI Dot、Grok Bot 和 Gemini Agent。非凭据配置与自动连接偏好保存在 `bots.json`，密钥字段由 macOS Keychain 托管。

默认配置不存在时，宿主从同目录的 `brains.json` 载入旧配置，下一次保存写入 `bots.json`，保留旧文件。显式配置路径优先使用 `TETHER_BOTS_CONFIG_PATH`，其次使用 `TETHER_BRAINS_CONFIG_PATH`，两者均跳过同目录回退。Keychain 写入 `dev.tether.bots`，仅在条目不存在时读取 `dev.tether.brains`，删除时清理两个服务中的同名条目。

`BotDescriptor` 是宿主渲染「Bot 桥接」和「Bot 网页」的声明式输入。宿主通过描述符与适配器状态复用同一套 UI。

| 字段 | 职责 |
| --- | --- |
| `id`、`display_name` | 稳定标识与显示名称。 |
| `fields` | 桥接设置字段的 `id`、`label`、`kind`、`secret`、`required` 和 `default`。 |
| `web_url` | 可选的默认网页入口。设置中的同名字段可覆盖为不含账号或密码的 HTTP(S) URL。网页入口独立于桥接连接状态。 |
| `web_presentation` | 可选的侧栏精简规则。`route_prefix` 和 `excluded_routes` 限制同源适用路由，`target`、`content`、`required`、`flush_overlay` 和 `collapse_variable` 描述布局和折叠方式。OpenAI Dot 和 Gemini Agent 提供规则，Grok Bot 沿用原网页布局。 |
| `web_notification` | 可选的网页通知规则。`busy_selectors` 识别生成状态，`latest_message_selectors` 提取最新回复，`incoming_message_selectors` 与 `outgoing_message_selectors` 区分收发方向，`message_container_selectors` 按优先顺序定位主消息区。 |

内置适配器共享基于 `axum` 和 `rmcp` 的 Streamable HTTP 服务，在 `127.0.0.1` 暴露 `/mcp`。

- **OpenAI Dot（`dot`）**。启动本地 MCP 后由 `tunnel-client` 建立隧道。必填 `tunnel_id` 和 `runtime_key`，可选 `local_port`、`bearer_token` 和 `web_url`。以健康探针报告控制面轮询成功作为 `Connected` 判定。隧道异常退出等故障由监督任务限次退避重连。
- **Grok Bot（`grok`）**。本地 MCP 必须配置 `bearer_token`，可选 `local_port`、`public_base_url`、`tunnel_command` 和 `web_url`。公网入口可由 Cloudflare Tunnel 或 Tailscale Funnel 等外部转发提供。`tunnel_command` 启动的子进程通过 `TETHER_MCP_BASE_URL` 获得回环地址。通过鉴权且成功处理的 GET 或 POST 请求会将状态推进到 `Connected`，本机回环请求也可满足这一条件。
- **Gemini Agent（`gemini`）**。必填 HTTPS 公网入口 `public_base_url` 和配对口令 `auth_passcode`。入口接受站点根地址或其 `/mcp` 地址。可选 `local_port`、`tunnel_command` 和 `web_url`。默认网页入口为 `https://gemini.google.com/agent`，精简布局同时覆盖历史对话。与 Grok 共用外置隧道监督、回环地址注入和进程组清理。监听后为 `LocalReady`，仅成功处理带有效访问令牌的 `/mcp` GET 或 POST 后转为 `Connected`。发现、注册和授权均不会触发该状态。
- **代理边界**。启动隧道子进程时读取系统代理，代理环境只应用于其子进程，回环地址保持直连。系统代理配置由系统设置管理。

Gemini 的反代需要将 `/mcp`、`/.well-known/*` 和 `/oauth/*` 转发至同一回环监听器。公网入口的主机和 Origin 加入 MCP 白名单。未授权的 MCP 请求通过 `WWW-Authenticate` 提供受保护资源元数据地址。授权服务支持动态注册，也可成对配置 `oauth_client_id` 和 `oauth_client_secret`。动态客户端仅可使用已登记的精确回调地址，静态客户端也受 Google 回调及测试回环地址白名单限制。配对需要一次性表单、浏览器 Cookie 和口令，授权码限 60 秒内一次使用，兑换时校验 PKCE S256。授权请求仅在动态客户端登记了唯一回调地址时允许省略 `redirect_uri`。换码请求可省略 `redirect_uri`，提供时必须与本次授权的回调地址逐字匹配。

`SecretStore` 的 `gemini.oauth_state` 保存动态客户端登记信息、客户端密钥摘要及令牌摘要和有效期。访问令牌有效期为 1 小时，每次成功刷新都签发新访问令牌，并将刷新令牌有效期从本次刷新起顺延 90 天。机密客户端（静态预配或机密动态注册）保留原刷新令牌，允许丢包后重试。公共客户端每次刷新都轮换刷新令牌。服务保留仍有效令牌族的旧刷新令牌摘要，同一客户端重放旧令牌时，先持久化撤销本次授权的全部访问和刷新令牌，再返回 `invalid_grant`。同一客户端的其他独立授权不受影响。普通断开和重启保留绑定，写入或清除密钥会撤销旧授权并断开。入口或静态客户端变更后重连时丢弃不匹配的绑定。v3 插件沿用 `bots.*` 配置与状态接口及 MCP 审计事件。OAuth 凭据、令牌和内部授权状态不通过插件协议返回。

内置 MCP 工具通过注解区分六项只读查询与三项写操作。MCP 工具提供工作区、执行器和会话列表，以及新建、续聊、查询结果与历史、取消请求。`start_session` 和 `send_message` 接单后立即返回 `session_id`、`request_id` 和 `status: "running"`。内核事件驱动本地界面实时刷新，远端可通过 `get_request_result` 轮询。相关请求终态也可通过 MCP `notifications/message` 日志通知交付给已初始化且允许 Info 级日志的客户端。

**MCP Events**。面向绑定了可信 `SubscriptionPrincipal` 的 Bot MCP 端点开放（一期不持久化事件队列或提供重放）：

- **能力发现与方法**。在 `initialize` 与 `server/discover` 两代发现响应中注入 `capabilities.events = {}`，通过自定义请求提供 `events/list`、`events/subscribe` 与 `events/unsubscribe`。
- **隔离与托管存储**。订阅按 `(bot_id, principal_id)` 隔离；所有适配器共享 `SubscriptionStore`，非敏感元数据以 `0600` 权限原子写入本地 JSON，回调 URL 与 `whsec_` 签名密钥（含轮换宽限期旧密钥）由 `SecretStore` 托管并支持写失败回滚与启动对账。授权失效、Bot 解绑或 `410` 响应时自动清理对应订阅。
- **出站安全与代理策略**。回调地址限定为公网 HTTPS URL（解析后校验 IP，禁止内网/回环/保留段），禁用重定向，沿用隧道系统代理环境（跨协议显式代理优先并尊重 `NO_PROXY`），按 Standard Webhooks 签名投递且限制单条消息不超过 256 KiB。
- **脱敏审计**。订阅、验证、投递、丢弃与清理统一写入 `BotAuditEvent` 并经 `mcp_audit` 广播，仅记录结果、状态码与原因码，不落盘或广播回调 URL、密钥和载荷明文。

### 2.3 本地执行器层（`tether-core::runner`）

`AgentRunner` 统一提供探测、品牌、图片能力、命令发现、流式执行、额度探测与终端接管命令。桌面输入框在空白字符后的 `/` 提示当前执行器和工作区所支持的命令，由 Runner 解析和路由，工作区路径和句首的 `/` 按普通文本发送。内核默认注册 `agy` 和 `codex`。全局默认权限支持跟随 CLI 原生、只读、自动执行，随新轮次请求传入，运行中可随时取消。桌面偏好存入 macOS `NSUserDefaults`，SQLite 的工作区权限字段保留兼容读写。未来可通过实现并注册 `AgentRunner` 接入 `pi` 等执行器。

- **Antigravity（`agy`）**。用 `agy --output-format json models` 探测模型，按基础模型归并思考档位，并从本机 CLI 设置读取默认模型。每轮使用 `agy acp --stdio`，由 `session/new` 或 `session/resume` 建立上下文。`session/prompt` 支持文本及含 MIME 类型的图片数据。只读模式使用 `--sandbox` 与 `plan`，自动执行使用 `auto`。从 `usage_update` 与 `result.usage` 采集实际用量。终端接管命令为 `agy --conversation <id>`。
- **Codex（`codex`）**。从 `CODEX_HOME`（默认 `~/.codex`）下的 `config.toml` 和 `models_cache.json` 探测默认选择、可用模型和思考档位。每轮通过 `codex app-server --listen stdio://` 使用 JSON-RPC，`thread/start` 创建持久线程，`thread/resume` 按线程 ID 续聊，`turn/start` 将图片作为 `localImage` 路径传入。轮次结束后收尾子进程，后续请求沿用持久线程。只读和自动执行分别使用 `read-only` 与 `workspace-write`。从 `thread/tokenUsage/updated` 采集实际用量，从 `account/rateLimits/updated` 与 `account/rateLimits/read` 采集账号套餐和额度。终端接管命令为 `codex resume -- <id>`。
- **账号额度**。启动时在后台探测执行器与账号额度，由 `RunnerListUpdated` 和 `AccountUpdated` 广播。账号探测复用执行器的会话外查询入口，同一执行器合并并发查询并短时缓存。宿主按执行器返回的账号状态和限额窗口展示结果。

**执行器活跃信号。** 执行器收到真实协议进展后可发出 `RunnerEvent::Activity`，覆盖仅有工具原始输出、展示预算耗尽或快照重复的情况。内核按请求用单调时钟节流，普通进度和用量同步刷新基准，5 秒内不重复广播 `RuntimeEvent::SessionActivity`。该事件只在总线与插件 `session_events` 订阅中传递会话和请求 ID，不落库、不影响计时指标。群聊按运行中轮次匹配信号，也按宿主提供的 MCP 调用会话刷新活跃时间。模型和工具无进展提醒默认分别为 180 秒与 1800 秒，支持群内覆盖。

### 2.4 声明式 UI 与插件协议（`tether-plugins`）

- **发现**。按优先级扫描 `~/.config/tether/plugins/`、工作目录的 `plugins/`、macOS 应用包的 `Contents/Resources/plugins/` 中的 `<id>/plugin.toml`。同 ID 取首个有效清单。非空的 `TETHER_PLUGINS_DIR` 可指定唯一根目录。
- **生命周期**。启动期加载已启用的 `startup` 插件并注册 Bot 描述符。`on_demand` 插件在动作或富内容请求时按需启动。ZIP 导入完成后默认为停用。桌面串行执行管理操作，启停即时生效，只有静态 `[[bots]]` 描述符变更需要重启。插件生命周期锁串行化启动、停止与卸载，按需启动在锁内复核偏好。工具和资源发布与实例失效共用插件状态锁，按实例序号清理。宿主按实际端点绑定 `caller_target`（`bots` 或 `runners`）。
- **卸载边界**。启停和卸载会改变本机进程和文件，属于宿主专属权限，不向插件开放 RPC。发现根与删除授权分离，默认仅允许可信用户安装目录下的直接子目录，卸载前复核原始目录项、规范化父目录和清单 ID。卸载清除注册、设置与安装文件，保留独立数据，向远程及 WebView 发送 `plugins.changed` 的 `removed` 事件。
- **数据与控制**。子进程以当前用户身份运行，stdin/stdout 交换 v3 Request、Response、Event 三种 NDJSON 帧。初始化快照包含工作区、工作区分组、会话、执行器和账号。`RuntimeEvent` 按主题推送，流式事件需订阅 `session_events` 或 `*`。
- **扩展边界**。插件执行器映射到 `AgentRunner` 的动态探测、命令发现、轮次、插话、取消、问答、审批、额度及终端接管。MCP 工具、资源与事件（`mcp.register_events` / `mcp.emit_event`）可面向 Bot 与执行器注册，事件按实例生命周期绑定、经 `payload_schema` 校验后发布到内核事件总线。`HostBridge` 接收清单中的 Bot 描述符，转发 Bot 调用和桌面操作。
- **设置与呈现**。托管表单由清单描述，普通值写入配置文件，密钥交给密钥存储。9 个槽位复用 47 个 GPUI 原语，支持整树渲染和按 key 更新。node_style 通过宿主 Palette 和动效偏好解析，chart 与 vector 使用 GPUI 原生画布和受限的类型化数据。插件还可提供会话标签、轮次注释、角标与富内容节点。
- **多槽位 WebView 扩展**。默认使用路线 1 的声明式 UI。插件以 `[webview]` 声明本地 HTML 入口后，WebView 独占 `webview.slots` 指定的主视图、指挥台标签页或右侧面板，省略时为主视图。纯前端插件仅可使用主视图。同页面板与标签页原子迁移，保留 DOM 和文件授权。注册预停用钩子的页面在离开前异步确认草稿，拒绝或超时保留原编辑页。WebView 和子进程复用 v3 初始化载荷及公共 RPC，各自维护主题订阅，混合插件可用 `webview.post_message` 双向通信。

| 入口或槽位 | 界面落点 |
| --- | --- |
| `entries.rail`、`left_sidebar`、`main_view` | 导航入口选择插件主区或右侧面板，`sidebar_mode` 决定次级侧栏内容。 |
| `header_tools` | 插件主视图的顶栏工具区，与主顶栏共用一次性上下文动作占位。 |
| `main_header` | 插件主区顶部的声明式通栏，跨越停靠浮卡和主内容。 |
| `entries.header_actions`、`popover` | 业务动作按 `requires` 匹配指挥台及开启 `context_actions` 的主视图顶栏，系统动作在左栏设置上方。两种视图中的业务浮卡都在宽窗停靠、窄窗悬浮，与右栏互斥。宽窗自动展开符合条件的业务浮卡，优先恢复当前视图上次打开的动作。主动关闭后保持收起，直到再次打开或窗口从不可停靠变为可停靠。系统浮卡仅在左下角向上悬浮，独立于业务浮卡、持久辅栏和检视器。每个视图分别记录活动入口、首选形态、最近入口和自动展开抑制状态。 |
| `entries.composer_footer` | 输入框下方的状态胶囊。 |
| `command_tab` | 指挥台内可关闭的插件标签页，激活时占用会话主区。 |
| `right_panel` | 右侧物理区域容纳持久辅栏和最多一层临时 Inspector，关闭检视器恢复原辅栏。 |
| `settings_section` | 自定义设置默认位于托管表单下方，可用 `settings_section_position = "top"` 调到表单上方。 |
| `modal` | 由 `ui.set_modal` 控制的居中弹窗，支持可滚动内容与叠加确认框。 |

内置用量面板消费会话用量和账号额度；示例状态面板与示例网页插件仅保留在仓内用于测试，macOS 打包脚本将其排除，不打入应用资源目录。具体帧、参数和方向见[插件契约](PLUGIN_CONTRACT.md)。

**插件协作。** `tether-plugins` 维护独立于键盘焦点的 `FocusContext`，按主视图保存上报快照，显式 `focus` 订阅只推送有效变化。指挥台沿用会话或草稿来源，其他视图不借用后台会话。文件点击携带来源与呈现建议，消息 `source_turn` 优先，授权仍由宿主单独校验。工作区和会话删除时，前后台视图关联一起失效。外部工具从其他插件主视图打开右栏时使用单层 Inspector，宿主为从主视图放大的全宽标签记住来源，关闭或缩回时返回仍有效的主视图。系统浮卡及声明式 Inspector 只隐藏底层原生网页，保留 DOM 和授权。

### 2.5 桌面宿主原生扩展（`tether-app`）

**应用更新。** `tether-app::updater` 独立处理 macOS v1 清单，以应用束的构建号判新。开源构建不预设更新源。打包时可通过环境变量 `TETHER_DEFAULT_UPDATE_URL` 注入对应架构的 HTTPS 清单地址，用户保存的自定义源优先。未配置时跳过启动检查，已配置并启用自动检查时在启动 5 秒后检查。用户在「设置 → 通用与对话」决定下载和安装。偏好保存在 `~/Library/Application Support/dev.tether.app/updater.json`，缓存位于 `~/Library/Caches/dev.tether.app/updates`。预览用 `TETHER_UPDATE_CONFIG_PATH`、`TETHER_UPDATE_CACHE_DIR` 隔离。切源取消任务，按来源代次和任务号丢弃过期回调。插件只收到脱敏的 `updates` 事件，详见[插件契约](PLUGIN_CONTRACT.md)。

更新请求继承系统代理与 NO_PROXY，禁用重定向，仅显式回环 HTTP 源允许回环 HTTP 下载。清单限 128 KiB，安装包限 512 MiB。核对大小及 SHA-256，预检 ZIP（最多一万项、解压 1 GiB），再由 ditto 解压到私有目录。检查应用标识、构建号、最低系统、宿主和移动桥接的 Mach-O 架构。当前宿主缺少 Apple 可信团队签名时只能在 Finder 显示安装包。原地安装要求同团队 Apple 签名，草稿确认通过后才在目标同卷暂存并复验。独立进程组的助手最多等待旧进程 30 秒，原子交换应用束，注册并启动新版，跟踪新 PID 存活 5 秒。启动失败换回旧版，日志在更新缓存的 logs 子目录，成功备份留待后续启动清理。

**Bot 网页。** 宿主按 `bot_id` 懒加载原生 `WKWebView`，使用 WebKit 默认网站数据存储。切换 Bot 或离开页面时隐藏并保留已加载实例。网页持有焦点时，`performKeyEquivalent:` 护栏将按键留给 WebKit 原生编辑，方向键可正常移动光标。离开网页时恢复 GPUI 的 AppKit 第一响应者，以便输入框继续接收 IME 输入。跨源新标签链接点击交由系统浏览器打开，避免劫持当前 Bot 网页；若已进入跨源页面，支持 `window.close()` 返回上一页或入口页，并在工具栏和菜单提供「回到入口」。Bot 切换按钮仅在桥接非断开时显示状态点，提示文案明确区分 MCP 桥接状态与网页登录态。

**插件网页。** 桌面对接使用单一复用的原生 `WKWebView`，同一时间只激活一个插件。`tether-plugin://` 解析到当前插件根目录，静态资源须留在目录内。同插件通过标签、导航或右栏入口切换网页时，先确定目标槽位再同步原生挂载，保留页面和授权。子进程还可申请 `/_file/<token>` 临时只读文件流，工作区及近期文件授权在插件宿主校验，桌面维护每插件的句柄和 Range 分片，Quick Look 共用路径边界。PDF 由 CoreGraphics 在后台从已授权描述符按页绘制为 PNG，HTML 使用独立沙箱。严格的本地 CSP 限制资源加载，页面桥接仅接受活跃插件的本地主框架。离开所有可见槽位时停发 WebView 事件，闲置后回收实例。WebContent 终止时仅重建插件 WebView，插件子进程、主程序及运行中的 CLI 会话继续运行。

`webViewWebContentProcessDidTerminate:` 在滑动窗口内限次自动重载原视图。用户点击「刷新」时，宿主先在隔离内容世界向主框架发起 `tetherProbe` 探测。有回包则重载，超时无回包则关闭旧视图并用同一网站数据存储重建，保留登录态和精简模式开关，优先恢复当前 URL，缺失时回到配置入口。

**网页通知和未读。** 宿主同时接收页面世界的 `window.Notification` 桥接事件和隔离内容世界的 DOM 观测事件，校验主框架及入口同源，并在短窗口内抑制同一 URL 的跨通道重复通知。DOM 观测器既监测停止按钮等生成状态由忙转闲，也在 IM 消息区建立初始基线，增量识别底部出现且已稳定的新收到气泡。观测会排除历史气泡、用户自发消息和发送回显。

启用系统提醒后，窗口未激活或用户正在查看其他内容时，`UNUserNotificationCenter` 交付 CLI 等待回答、等待确认、完成、失败及网页回复提醒。点击提醒可打开对应的会话或 Bot 网页。原生通知需要从具有 Bundle ID 的 `.app` 启动并获得系统授权。「设置 → 通用与对话」提供开关和测试入口，「执行器与权限」提供 macOS 权限检查和系统设置跳转。网页未读与系统提醒开关独立，宿主按 `bot_id` 记录未读，只要还有未读 Bot 就在左侧「Bot 网页」图标上显示红点。窗口激活并查看对应网页时清除该 Bot 的未读。

**富内容对话。** Markdown 通过 `RichBlockRegistry` 匹配 `RichBlockRenderer`，新增渲染器可注册到同一分派入口。内置 Mermaid 使用原生 GPUI 绘制流程图、状态图、类图、实体关系图和时序图。HTML 渲染器接受本地 HTML 文件的 `<agent-embed>` 引用、含本地路径的 `visualize` 内联指令、`html-widget` 与 `generative-ui` 代码块，以及带文档和交互标记的 `html` / `htm` 代码块。普通 HTML 示例保持代码显示。

会话中的 HTTP(S) 与邮件链接交给系统处理。现有本地文件与目录默认在 Finder 中定位，匹配的插件文件处理器可接管打开或在声明式 UI 中预览。精确扩展名优先于通配处理器。轮次的改动文件使用同一文件打开流程，对话图片未被接管时通过系统打开。

四列及以内的 Markdown 表格使用阅读区宽度，单元格可折行。五列及以上保留横向滚动，便于查看超出阅读区的列。

交互 HTML 使用独立的非持久化 `WKWebView`。CSP 禁用任意连接和表单提交，仅放行限定的脚本、样式和字体资源，以及数据或 Blob 图片。卡片支持亮暗主题变量同步、自动测高、随对话视口裁剪、独立放大窗。GPUI 弹出菜单打开时暂时隐藏原生卡片容器，菜单关闭后恢复原视图。

### 聊天展示模式的挂载边界

指挥台与声明式插件共用 Chat Kit 的消息、输入区和时间线。插件 `chat_timeline` 描述条目、分页、阅读锚点和跳转索引，独立于窗口与像素布局。指挥台继续持久化会话阅读位置，插件宿主按槽位与 `anchor_key` 保留近期的滚动状态。两端的结构化视图都消费相同的内核消息语义。

当前 `structured` 和预留的 `terminal` 都可显示结构化时间线；`terminal` 指定有效的 `terminal_session_id` 时，桌面可经现有 Runner 契约交给系统终端。后续非 GUI / TUI 可用同一协议渲染语义条目与导航。未来内嵌原生终端应在宿主的独立显示适配层挂载受控 PTY，显式管理连接、输入、大小、退出和权限；插件节点仅声明展示意图，执行器继续拥有原生会话和历史。

## 3. 界面布局约定（GPUI + `gpui-kit`）

- **最左导航栏**。顶部三个固定槽默认依次放置「指挥台」「Bot 网页」「插件」，可拖拽重排并持久化。底部「设置」固定。「Bot 桥接」位于设置页内。
- **左侧次级侧栏**。位于最左导航栏与主区之间。指挥台使用按工作区分组的会话列表，Bot 网页可收起列表。设置页在这里呈现设置分区导航，主区呈现选中的设置内容。插件主区使用 `main_view`；`sidebar_mode = "plugin"` 时次级侧栏显示 `left_sidebar`，`sessions` 保留会话列表，`none` 收起。省略该字段时按清单是否声明 `left_sidebar` 选择插件侧栏或会话列表。
- **主区**。指挥台包含会话顶栏、消息时间线和输入框，指挥台与插件 `chat_timeline` 共用时间线。正文溢出时，右侧常驻淡色滑块。指挥台将每条提问和相邻的回答分别设为锚点，分页仍按轮次计算。至少有两个锚点时，悬停右缘或用 Tab 聚焦「对话轮次跳转」可在滑块左边展开垂直居中的锚点列，超出可用高度后可独立滚动。悬停或聚焦锚点时左侧即时预览，点击或按 Enter 可定位轮次并按需加载历史。拖动滑块时隐藏锚点和预览，Escape 将焦点移回正文。插件可在顶栏打开辅助标签页，切回会话时恢复草稿和阅读位置，有未读消息时定位最新消息。Bot 网页使用单行工具栏，提供 Bot 切换、前进后退、刷新、在浏览器中打开等操作。可用的网页精简模式由描述符启用。
- **顶栏**。指挥台顶栏、Bot 网页工具栏、最左导航栏顶边与右侧插件面板顶栏均使用 `CHROME_TOP = 40px`。插件页的工具栏和设置页的各区块位于各自的滚动内容中。
- **右侧插件面板**。默认收起，可从「插件」页展开。切换一级视图时记住持久辅栏，返回时恢复仍可用的面板。进入 Bot 网页时自动隐藏。

## 4. 开源参考实现与选型基线

| 对应模块 | 参考项目或依赖 | 采用方式 |
| --- | --- | --- |
| `tether-app` 原生 UI | [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)（原 `gpui-component`） | 直接依赖 `gpui-kit = "=0.13.0"` 并启用 `syntect`，提供 GPUI 与通用 UI 组件。测试使用同版本 `gpui-component` 的 `test-support`。 |
| `tether-app` 对话区 | [labcoder/gpui-ai](https://github.com/labcoder/gpui-ai) | 参考流式正文、思考摘要、工具调用与输入框交互。 |
| `tether-app` 与 `tether-plugins` | [bytesbay/pi-gpui](https://github.com/bytesbay/pi-gpui) | 参考分组会话侧栏、流式会话区和外部插件通信。 |
| 多 Agent 与终端接管 | [zeronsh/zeron](https://github.com/zeronsh/zeron)、[iAmCorey/Wake](https://github.com/iAmCorey/Wake)、[penso/arbor](https://github.com/penso/arbor) | 参考多工作区会话状态、运行指示与在系统终端恢复会话的交互。 |
| `agy` 执行器 | [tphakala/agy-mcp](https://github.com/tphakala/agy-mcp) | 参考 `stream-json` 解码、`agy -p` 的 stdin 行为和进程组清理。 |
| `codex` 执行器 | [openai/codex](https://github.com/openai/codex) | 遵循官方 `codex app-server` JSON-RPC 协议，可用 `codex app-server generate-json-schema` 查看本机版本的定义。 |
| `tether-bots` MCP | [modelcontextprotocol/rust-sdk](https://github.com/modelcontextprotocol/rust-sdk)（`rmcp`） | 直接依赖 `rmcp`，配合 `axum` 和 `StreamableHttpService` 提供共用的 `/mcp` 端点。 |
| 远程桥接与插件槽协同 | [sailry/sailry-harness](https://github.com/sailry/sailry-harness) | 参考原生桌面、远程无头宿主、MCP 与插件槽的组织方式。 |

## 5. 验证边界

- `cargo clippy --workspace --all-targets -- -D warnings` 检查所有 Workspace target 的 lint。
- `cargo test --workspace` 覆盖 SQLite、会话与执行器、MCP 回环及合成隧道、插件协议与子进程、桌面界面状态。
- `cargo test -p tether-app --test webview_focus` 在 macOS 的 AppKit 主线程上验证真实 WebKit 的方向键、焦点恢复、WebContent 终止与刷新卡死恢复、隐藏网页 IM 增量通知，以及交互 HTML 的沙箱、测高、遮挡与放大窗生命周期。
- 插件界面与 Python 子进程测试使用本机合成会话、用量和额度数据。账号额度未纳入真实 CLI 账号端到端验证。
- **OpenAI Dot** 的本机与合成测试通过，另已使用真实账号验证云端桥接、Bot 网页和 IM 新消息气泡触发 macOS 系统通知。
- **Grok Bot** 已完成本机回环与合成测试，真实 Grok 账号的云端端到端验证待完成。
- **Gemini Agent** 的本机 HTTP 回环与合成隧道测试通过，覆盖服务发现、动态与静态客户端、长 `state`、PKCE、令牌轮换、内存凭据存储重建适配器后的授权恢复、凭据清除和进程清理；另已按实测的 `/agent` DOM 结构更新通知选择器（`vega-turn-list` / `vega-response-bubble` / `user-query`）并通过真实 WebKit 回归验证。真实 Gemini 账号、公网反代、macOS Keychain 持久化及云端 MCP 端到端链路仍待验证。
