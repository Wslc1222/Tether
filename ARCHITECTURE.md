# Tether 架构设计

> 实现基线为 `bbc6d52`，对应 Workspace 版本 `0.1.0`。M0–M3 已落地，桌面宿主已接入原生大脑网页、系统提醒和富内容渲染。真实账号验证范围见第 5 节。

## 1. 总体拓扑

```text
层 1  tether-brains
      BrainAdapter · BrainManager · 回环 MCP · 隧道 · Keychain
                              ↕ TetherRuntime / RuntimeEvent
层 2  tether-core
      工作区 · Session · SQLite · EventBus
      tether-app
      GPUI 指挥台 · 大脑网页 WKWebView · RichBlockRegistry · UNUserNotificationCenter
                              ↕ AgentRunner / NDJSON 声明式 UI
层 3  tether-core::runner / tether-core::runners
      AgentRunner 契约 · agy · codex
      tether-plugins
      清单发现 · NDJSON 协议 · 子进程宿主
```

| Crate | 实现与边界 |
| --- | --- |
| `tether-core` | `runtime` 协调工作区白名单、会话状态与请求执行。通过 `session`、`event`、`storage` 持久化统一记录，通过 `bus` 发布 `RuntimeEvent`。依赖范围排除 UI、HTTP 框架与特定大脑 SDK。 |
| `tether-brains` | `manager` 管理适配器描述符、配置及连接生命周期，`dot` 和 `grok` 实现传输适配，`mcp` 将远程工具调用映射到同一个 `TetherRuntime`。状态和事件由宿主订阅。 |
| `tether-plugins` | `manifest` 发现并验证清单，`host` 管理独立插件进程、生命周期和视图快照，`lib.rs` 定义声明式协议。 |
| `tether-app` | `state` 将内核事件投影为界面状态，`ui` 负责指挥台、设置及声明式插件渲染。大脑网页由 `webview` 承载，交互 HTML 由 `embed_webview` 承载，`notifications` 负责 macOS 原生交付。执行器和隧道的启动分别由 `tether-core` 和 `tether-brains` 负责。 |

## 2. 核心设计

### 2.1 统一会话模型

- `Session` 记录 `workspace_id`、`runner_id`、`origin`、`has_brain_prompt`、`external_session_id`、`model`、`thinking_level`、状态及时间戳。`origin` 为 `Local` 或 `Brain { brain_id }`，状态为 `Idle`、`Running`、`Completed`、`Failed` 或 `Cancelled`。
- 侧栏与会话顶栏用执行器提供的 `RunnerBrand` 渲染彩色线条图标。有大脑来源或收到过大脑指令的会话还显示通用大脑图标。会话列表同时提供运行指示及会话未读状态。
- Tether 只在本地 SQLite 记录自身会话及 `SessionEvent`，包括指令、图片引用、思考摘要、正文增量、工具步骤和终态结果。CLI 原生会话由各 CLI 管理，Tether 通过 `external_session_id` 续聊，或经「在系统终端打开」交回 CLI。
- 本地输入框把模型作为显式必选项。所选模型提供思考档位时，思考程度也是必选项。新会话复用最近的有效选择，启动后可从最近的本地会话回填。远程 MCP 发起会话可省略 `model` 和 `thinking_level`，使用探测到的默认值，Runner 报告实际配置时可回填。
- 侧栏按工作区分组，支持「最近更新」「最近创建」「按名称」「手动排序」。同工作区内拖拽会话自动进入手动排序，排序模式与工作区内的顺序保存在 macOS `NSUserDefaults`。悬停时长标题横向滚动并显示三点入口，右键打开同一菜单，可复制会话 ID、已有的 CLI 原生 ID 或删除会话。删除会级联清除 SQLite 中的会话事件，运行中的会话受内核保护。
- `ImageAttachment` 在指令事件中保存本地文件路径与 MIME 类型。桌面输入框支持选择、拖入和粘贴图片，`agy` 与 `codex` 均支持本地图片输入。当前 MCP 发起与续聊工具接收文本指令。

### 2.2 可插拔大脑层（`tether-brains`）

`BrainAdapter` 提供描述符、状态订阅、连接与断开、终态事件推送契约。`BrainManager` 默认注册 OpenAI Dot 和 Grok Bot。非凭据配置与自动连接偏好保存在 `brains.json`，密钥字段由 macOS Keychain 托管。

`BrainDescriptor` 是宿主渲染「大脑桥接」和「大脑网页」的声明式输入。宿主通过描述符与适配器状态复用同一套 UI。

| 字段 | 职责 |
| --- | --- |
| `id`、`display_name` | 稳定标识与显示名称。 |
| `fields` | 桥接设置字段的 `id`、`label`、`kind`、`secret`、`required` 和 `default`。 |
| `web_url` | 可选的默认网页入口。设置中的同名字段可覆盖为不含账号或密码的 HTTP(S) URL。网页入口独立于桥接连接状态。 |
| `web_presentation` | 可选的侧栏精简规则。`route_prefix` 和 `excluded_routes` 限制同源适用路由，`target`、`content`、`required`、`flush_overlay` 和 `collapse_variable` 描述布局和折叠方式。OpenAI Dot 提供规则，Grok Bot 沿用原网页布局。 |
| `web_notification` | 可选的网页通知规则。`busy_selectors` 识别生成状态，`latest_message_selectors` 提取最新回复，`incoming_message_selectors` 与 `outgoing_message_selectors` 区分收发方向，`message_container_selectors` 按优先顺序定位主消息区。 |

两个适配器共享基于 `axum` 和 `rmcp` 的 Streamable HTTP 服务，在 `127.0.0.1` 暴露 `/mcp`。

- **OpenAI Dot（`dot`）**。启动本地 MCP 后由 `tunnel-client` 建立隧道。必填 `tunnel_id` 和 `runtime_key`，可选 `local_port`、`bearer_token` 和 `web_url`。以健康探针报告控制面轮询成功作为 `Connected` 判定。隧道异常退出等故障由监督任务限次退避重连。
- **Grok Bot（`grok`）**。本地 MCP 必须配置 `bearer_token`，可选 `local_port`、`public_base_url`、`tunnel_command` 和 `web_url`。公网入口可由 Cloudflare Tunnel 或 Tailscale Funnel 等外部转发提供。`tunnel_command` 启动的子进程通过 `TETHER_MCP_BASE_URL` 获得回环地址。通过鉴权且成功处理的 GET 或 POST 请求会将状态推进到 `Connected`，本机回环请求也可满足这一条件。
- **代理边界**。启动隧道子进程时读取系统代理，代理环境只应用于其子进程，回环地址保持直连。系统代理配置由系统设置管理。

MCP 工具提供工作区、执行器和会话列表，以及新建、续聊、查询结果与历史、取消请求。`start_session` 和 `send_message` 接单后立即返回 `session_id`、`request_id` 和 `status: "running"`。内核事件驱动本地界面实时刷新，远端可通过 `get_request_result` 轮询。相关请求终态也可通过 MCP `notifications/message` 日志通知交付给已初始化且允许 Info 级日志的客户端。

### 2.3 本地执行器层（`tether-core::runner`）

`AgentRunner` 统一提供探测、品牌、图片能力、流式执行与终端接管命令。内核默认注册 `agy` 和 `codex`。工作区策略随每个请求传给执行器，会话运行中可取消。未来可通过实现并注册 `AgentRunner` 接入 `pi` 等执行器。

- **Antigravity（`agy`）**。用 `agy --output-format json models` 探测模型，按基础模型归并可用思考档位，并从本机 Antigravity CLI 设置读取默认模型。纯文本轮次使用 `agy -p "<prompt>" --output-format stream-json`，续聊追加 `--conversation <id>`。含图片轮次使用 `agy acp --stdio --sandbox`，通过 ACP `session/new` 或 `session/resume` 建立上下文，在 `session/prompt` 中传送图片数据与 MIME 类型。只读和自动执行分别映射为 `plan` 与 `auto`。终端接管使用 `agy --conversation <id>`。
- **Codex（`codex`）**。从 `CODEX_HOME`（默认 `~/.codex`）下的 `config.toml` 和 `models_cache.json` 探测默认选择、可用模型和思考档位。每轮通过 `codex app-server --listen stdio://` 使用 JSON-RPC，`thread/start` 创建持久线程，`thread/resume` 按线程 ID 续聊，`turn/start` 将图片作为 `localImage` 路径传入。轮次结束后收尾子进程，后续请求沿用持久线程。只读和自动执行分别使用 `read-only` 与 `workspace-write` 沙箱策略，终端接管使用 `codex resume -- <id>`。

### 2.4 路线 1 声明式 UI 插件协议（`tether-plugins`）

- **发现**。扫描各根目录下的 `<id>/plugin.toml`。优先级依次为 `~/.config/tether/plugins/`、当前工作目录的 `plugins/`、macOS 应用包的 `Contents/Resources/plugins/`。同 ID 保留首个有效清单。非空的 `TETHER_PLUGINS_DIR` 将扫描范围改为指定的唯一目录。
- **进程与协议**。每个插件以独立子进程运行，通过 `stdin/stdout` 交换 NDJSON。宿主发送 `init`、`session_event`、`action`、`shutdown`，插件返回 `render`、`start_session`、`log`。清单的 `slots` 限定可渲染的位置，`permissions` 中的 `read_sessions` 与 `start_sessions` 分别授权宿主侧的会话事件订阅与任务发起。隔离边界是进程与宿主协议，子进程仍以当前用户权限运行。
- **渲染与生命周期**。宿主使用 GPUI 渲染 `Row`、`Column`、`Card`、`Tabs`、`Text`、`Badge`、`Markdown`、`Table`、`LogList`、`Button`、`Input` 和 `Select`，插件视图保持在这套声明式原语内。插件页支持单独启停、热重载、全部热重载和重新发现。热重载重启插件进程并更新视图，插件崩溃由宿主记录为该插件的状态。

| 槽位 | 界面落点 |
| --- | --- |
| `left_rail` | 最左导航栏中，顶部三个入口下方、底部「设置」上方。 |
| `right_panel` | 窗口右侧的可收起插件面板，可在插件页预览。 |
| `status_bar` | 「插件」页工具栏下方的插件状态区。 |
| `settings_section` | 「设置」页底部的「插件设置」区。 |

插件能力的 v1 演进草案与机器可读 Schema 见 [PLUGIN_CONTRACT.md](PLUGIN_CONTRACT.md)、[schemas/plugin-manifest-v1.schema.json](schemas/plugin-manifest-v1.schema.json) 和 [schemas/plugin-protocol-v1.schema.json](schemas/plugin-protocol-v1.schema.json)，现已记入 [TODO.md](TODO.md) 暂缓开发。当前代码库仍运行本节所述的 M3 原型。

### 2.5 桌面宿主原生扩展（`tether-app`）

**大脑网页。** 宿主按 `brain_id` 懒加载原生 `WKWebView`，使用 WebKit 默认网站数据存储。切换大脑或离开页面时隐藏并保留已加载实例。网页持有焦点时，`performKeyEquivalent:` 护栏将按键留给 WebKit 原生编辑，方向键可正常移动光标。离开网页时恢复 GPUI 的 AppKit 第一响应者，以便输入框继续接收 IME 输入。

`webViewWebContentProcessDidTerminate:` 在滑动窗口内限次自动重载原视图。用户点击「刷新」时，宿主先在隔离内容世界向主框架发起 `tetherProbe` 探测。有回包则重载，超时无回包则关闭旧视图并用同一网站数据存储重建，保留登录态和精简模式开关，优先恢复当前 URL，缺失时回到配置入口。

**网页通知和未读。** 宿主同时接收页面世界的 `window.Notification` 桥接事件和隔离内容世界的 DOM 观测事件，校验主框架及入口同源，并在短窗口内抑制同一 URL 的跨通道重复通知。DOM 观测器既监测停止按钮等生成状态由忙转闲，也在 IM 消息区建立初始基线，增量识别底部出现且已稳定的新收到气泡。观测会排除历史气泡、用户自发消息和发送回显。

启用系统提醒后，窗口未激活或用户正在查看其他内容时，`UNUserNotificationCenter` 交付 CLI 完成、失败或网页回复提醒。点击提醒可打开对应的会话或大脑网页。原生通知需要从具有 Bundle ID 的 `.app` 启动并获得系统授权。「设置 → 系统提醒」提供开关和测试入口。网页未读与系统提醒开关独立，宿主按 `brain_id` 记录未读，只要还有未读大脑就在左侧「大脑网页」图标上显示红点。窗口激活并查看对应网页时清除该大脑的未读。

**富内容对话。** Markdown 通过 `RichBlockRegistry` 匹配 `RichBlockRenderer`，新增渲染器可注册到同一分派入口。内置 Mermaid 使用原生 GPUI 绘制流程图、状态图、类图、实体关系图和时序图。HTML 渲染器接受本地 HTML 文件的 `<agent-embed>` 引用、含本地路径的 `visualize` 内联指令、`html-widget` 与 `generative-ui` 代码块，以及带文档和交互标记的 `html` / `htm` 代码块。普通 HTML 示例保持代码显示。

交互 HTML 使用独立的非持久化 `WKWebView`。CSP 禁用任意连接和表单提交，仅放行限定的脚本、样式和字体资源，以及数据或 Blob 图片。卡片支持亮暗主题变量同步、自动测高、随对话视口裁剪、独立放大窗。GPUI 弹出菜单打开时暂时隐藏原生卡片容器，菜单关闭后恢复原视图。两类 WebKit 集成均属于 `tether-app` 主宿主能力，路线 1 插件宿主继续使用 NDJSON 和 GPUI 声明式渲染。

## 3. 界面布局约定（GPUI + `gpui-kit`）

- **最左导航栏**。顶部三个固定槽默认依次放置「指挥台」「大脑网页」「插件」，可拖拽重排并持久化。底部「设置」固定。「大脑桥接」位于设置页内。
- **会话列表**。位于导航栏右侧，按工作区分组。选择会话进入指挥台。在大脑网页工具栏可收起或展开列表。
- **主区**。指挥台包含会话顶栏、消息时间线和输入框，时间线左侧的轮次缩略条与滚动联动，点击可定位轮次并按需展开分页历史。大脑网页使用单行工具栏，提供大脑切换、前进后退、刷新、在浏览器中打开等操作。可用的网页精简模式由描述符启用。
- **顶栏**。指挥台顶栏、大脑网页工具栏、最左导航栏顶边与右侧插件面板顶栏均使用 `CHROME_TOP = 40px`。插件页的工具栏和设置页的各区块位于各自的滚动内容中。
- **右侧插件面板**。默认收起，可从「插件」页展开。进入大脑网页时自动隐藏。

## 4. 开源参考实现与选型基线

| 对应模块 | 参考项目或依赖 | 采用方式 |
| --- | --- | --- |
| `tether-app` 原生 UI | [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)（原 `gpui-component`） | 直接依赖 `gpui-kit = "=0.10.0"`，提供 GPUI 与通用 UI 组件。测试使用同版本 `gpui-component` 的 `test-support`。 |
| `tether-app` 对话区 | [labcoder/gpui-ai](https://github.com/labcoder/gpui-ai) | 参考流式正文、思考摘要、工具调用与输入框交互。 |
| `tether-app` 与 `tether-plugins` | [bytesbay/pi-gpui](https://github.com/bytesbay/pi-gpui) | 参考分组会话侧栏、流式会话区和外部插件通信。 |
| 多 Agent 与终端接管 | [zeronsh/zeron](https://github.com/zeronsh/zeron)、[iAmCorey/Wake](https://github.com/iAmCorey/Wake)、[penso/arbor](https://github.com/penso/arbor) | 参考多工作区会话状态、运行指示与在系统终端恢复会话的交互。 |
| `agy` 执行器 | [tphakala/agy-mcp](https://github.com/tphakala/agy-mcp) | 参考 `stream-json` 解码、`agy -p` 的 stdin 行为和进程组清理。 |
| `codex` 执行器 | [openai/codex](https://github.com/openai/codex) | 遵循官方 `codex app-server` JSON-RPC 协议，可用 `codex app-server generate-json-schema` 查看本机版本的定义。 |
| `tether-brains` MCP | [modelcontextprotocol/rust-sdk](https://github.com/modelcontextprotocol/rust-sdk)（`rmcp`） | 直接依赖 `rmcp`，配合 `axum` 和 `StreamableHttpService` 提供共用的 `/mcp` 端点。 |
| 远程桥接与插件槽协同 | [sailry/sailry-harness](https://github.com/sailry/sailry-harness) | 参考原生桌面、远程无头宿主、MCP 与插件槽的组织方式。 |

## 5. 验证边界

- `cargo clippy --workspace --all-targets -- -D warnings` 检查所有 Workspace target 的 lint。
- `cargo test --workspace` 覆盖 SQLite、会话与执行器、MCP 回环及合成隧道、插件协议与子进程、桌面界面状态。
- `cargo test -p tether-app --test webview_focus` 在 macOS 的 AppKit 主线程上验证真实 WebKit 的方向键、焦点恢复、WebContent 终止与刷新卡死恢复、隐藏网页 IM 增量通知，以及交互 HTML 的沙箱、测高、遮挡与放大窗生命周期。
- **OpenAI Dot** 的本机与合成测试通过，另已使用真实账号验证云端桥接、大脑网页和 IM 新消息气泡触发 macOS 系统通知。
- **Grok Bot** 已完成本机回环与合成测试，真实 Grok 账号的云端端到端验证待完成。
