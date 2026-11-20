# Tether 架构设计 (`ARCHITECTURE.md`)

> 版本：M0 初始基线（2026-11-20）

## 1. 总体拓扑

```text
          ┌──────────────────────────────────────────────────────────┐
          │         【层 1：Brain Adapters（可插拔大脑层）】            │
          │  • OpenAI Dot 插件  (tunnel-client + Streamable MCP)     │
          │  • Grok Bot 插件    (Cloudflare/Tailscale + HTTP/MCP)    │
          │  • 未来任意大脑     (Telegram / Slack / 自定义入口)        │
          └────────────────────────────┬─────────────────────────────┘
                                       │ 统一内部协议 (Command / Event Bus)
                                       ▼
┌────────────────────────────────────────────────────────────────────────────┐
│               【层 2：tether-core + tether-app (Rust + GPUI)】              │
│  • 统一 Session 列表（本地 / Dot / Grok 同屏实时可见，支持随时输入框接管）    │
│  • 轻量 SQLite 存储结构化事件流（不篡改各 CLI 自身历史）                      │
│  • 工作区白名单 + 极简执行模式（只读 / 自动执行）+ macOS Keychain 托管密钥    │
│  • 4 个固定 UI 槽位 + 声明式 JSON 插件宿主 (tether-plugins)                 │
└──────────────────────────────────────┬─────────────────────────────────────┘
                                       │ AgentRunner Trait
                                       ▼
          ┌──────────────────────────────────────────────────────────┐
          │        【层 3：Worker / Runner 层（可插拔手脚）】           │
          │  • Antigravity (`agy -p --output-format stream-json`)    │
          │  • Codex (`codex app-server` JSON-RPC / `codex exec`)    │
          │  • Pi / 本地 Shell / 本机既有 MCP Tools                   │
          └──────────────────────────────────────────────────────────┘
```

## 2. 核心设计决策

### 2.1 统一会话模型（解决“远程大脑发起的任务看不见记录”）

所有任务——无论是用户在 Tether 输入框发起，还是 OpenAI Dot / Grok Bot 远程触发——都创建或续接同一个 `Session` 实体：

- `origin`: `Local` | `Brain(brain_id)`（UI 用徽标清晰区分 `[本地]`、`[Dot]`、`[Grok]`）
- `runner`: `agy` | `codex` | `pi` | 其他扩展 Runner
- `external_session_id`: 底层 CLI 原生会话 ID（如 `agy --conversation <id>` 或 Codex thread ID），用于多轮续聊与「一键在系统终端接管」
- `status`: `Idle` | `Running` | `Completed` | `Failed` | `Cancelled`
- `events`: 结构化时间线（用户/大脑原始指令、思考摘要、折叠工具调用、最终输出、文件变更摘要）

当远程大脑通过 MCP 发起任务时：
1. 立即创建或定位 `Session`，返回 `request_id` + `session_id` + `running`（避免 HTTP/MCP 超时）；
2. `tether-core` 向事件总线广播 `SessionEvent`，GPUI 左侧列表立刻亮起运行态呼吸灯并实时流式渲染内容；
3. 任务完成/失败后，通过大脑适配器（如 MCP Events 或回调）通知云端大脑；
4. 用户在电脑前随时可以在该会话底部直接输入新指令，无缝接管同一个底层 CLI 会话。

### 2.2 可插拔大脑层 (`tether-brains`)

所有云端大脑只需实现统一的 `BrainAdapter` 契约，负责两件事：
- **下行（Brain → Tether）**：将外部协议请求转换为核心指令（`ListWorkspaces`、`StartSession`、`SendMessage`、`GetRequestResult`、`CancelRequest`）；
- **上行（Tether → Brain）**：订阅核心事件总线，将完成/错误/进度异步推回大脑。

首批规划两个适配器：
1. **`dot`（OpenAI Dot）**：
   - 本地监听 `127.0.0.1` Streamable HTTP (`/mcp`)；
   - 复用官方 `tunnel-client`，启动时自动继承 macOS 系统代理、回环通信保持直连，并以云端轮询成功作为“已连接”判定（借鉴已有 `DSHDot` 实践）；
   - Tunnel ID 与运行密钥通过 macOS Keychain 持久化，实现一键开关与断线自动恢复。
2. **`grok`（Grok Bot）**：
   - 复用同一套 Streamable HTTP (`/mcp`) + Bearer Token 鉴权端点；
   - 配合 Cloudflare Tunnel / Tailscale Funnel 对 Grok Bot 云端环境暴露受控工具与异步回调。

### 2.3 本地执行器层 (`tether-core::runner`)

- **Antigravity (`agy`)**：
  - 启动：`agy -p "<prompt>" --output-format stream-json`
  - 续聊：`agy --conversation <id> -p "<prompt>" --output-format stream-json`
  - 需注意处理子进程组清理与 stdin/stdout 管道兼容性（参考 `tphakala/agy-mcp`）。
- **Codex (`codex`)**：
  - 优先采用 `codex app-server --listen unix://...`（JSON-RPC 2.0 持久会话）；
  - 轻量一次性任务可降级 `codex exec`。

### 2.4 路线 1 声明式 UI 插件协议 (`tether-plugins`)

- **插件发现**：扫描 `~/.config/tether/plugins/*/plugin.toml` 与仓库 `plugins/` 目录。
- **进程隔离**：每个插件为独立子进程（Python / Node / Go / Shell / Rust 均可），通过 `stdin/stdout` 传输 **NDJSON**。
- **4 个固定 UI 槽位**：`left_rail`、`right_panel`、`status_bar`、`settings_section`。
- **受限但够用的声明式原语**：
  - 布局：`Row`、`Column`、`Card`、`Tabs`
  - 展示：`Text`、`Badge`、`Markdown`、`Table`、`LogList`
  - 交互：`Button`、`Input`、`Select`
- **热重载**：点击 Reload 仅重启插件子进程并刷新视图树，**无需重新编译 Rust 主程序**。

## 3. 界面布局约定（GPUI + `gpui-component`）

- 极简三栏（右侧插件槽默认收起）：
  1. 最左图标条依次进入指挥台、大脑网页、大脑桥接、插件和设置。
  2. 会话列表：按项目分组，清晰显示 `[来源 · 引擎]` 徽标与状态灯
  3. 主会话区：结构化消息流 + 折叠工具步骤 + 底部输入框 + 「终端打开」按钮
  4. 右侧插件槽：按需展开，承载声明式插件视图
- 进入「大脑网页」时，原生 `WKWebView` 铺满单行工具栏下方的主区，会话列表可收起。切换视图时隐藏并保留各大脑的网页实例。

## 4. 开源参考实现与选型基线（少蹚水、优先复用）

| 对应模块 / 阶段 | 参考项目 / 依赖 | 借鉴或直接复用点 |
| :--- | :--- | :--- |
| **`tether-app`（M0/M1 基础 UI）** | [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)（原 `gpui-component`） | **直接作为依赖**：单依赖内置锁定兼容版 GPUI，提供三栏/Dock、侧边栏、Input、Markdown、Table、Tabs、Theme 等 75+ 组件，避免手配 Zed 上游 GPUI 版本冲突。 |
| **`tether-app`（M1 AI 对话区）** | [labcoder/gpui-ai](https://github.com/labcoder/gpui-ai) | 参考或复用流式正文、思考链折叠（Thinking trace）、工具调用卡片（ToolCall）、输入框与 Diff 展示组件。 |
| **`tether-app` + `tether-plugins`（M1/M3）** | [bytesbay/pi-gpui](https://github.com/bytesbay/pi-gpui) | 最接近 Tether 形态的 macOS 原生 GPUI 多会话客户端：参考按项目/会话分组侧栏、流式会话区、变更面板与任意语言外部插件通信机制。 |
| **`tether-core` + `tether-app`（M1 多 Agent 交互）** | [zeronsh/zeron](https://github.com/zeronsh/zeron)、[iAmCorey/Wake](https://github.com/iAmCorey/Wake)、[penso/arbor](https://github.com/penso/arbor) | 参考多 Agent 控制面状态机、多工作区状态呼吸灯与 macOS「一键在系统终端恢复/接管」交互（仍严格遵守铁律：不篡改 CLI 原生历史库）。 |
| **`tether-core::runner`（M1 `agy` 执行器）** | [tphakala/agy-mcp](https://github.com/tphakala/agy-mcp) | 避坑 `agy -p` 的 `stdin` 管道挂起（必须 `Stdio::null()`），参考 `--output-format stream-json` 事件流解码（`init` / `step_update` / 结果与 `session_id` 提取）及进程组清理；模型探测可直接调用 `agy models`。 |
| **`tether-core::runner`（M1 `codex` 执行器）** | [openai/codex](https://github.com/openai/codex)（`codex-rs/app-server`） | 参考官方 Rust `app-server` JSON-RPC 协议；通过本机 `codex app-server generate-json-schema` 导出精确协议定义。 |
| **`tether-brains`（M2/M3 远程 MCP）** | [modelcontextprotocol/rust-sdk](https://github.com/modelcontextprotocol/rust-sdk) (`rmcp`) | **直接作为依赖**：基于 `axum` + `StreamableHttpService` 搭建 `/mcp`（参考 `counter_streamhttp.rs` 与 `simple_auth_streamhttp.rs`），供 Dot 与 Grok Bot 复用。 |
| **`tether-brains` + `tether-plugins`（M2/M3 协同）** | [sailry/sailry-harness](https://github.com/sailry/sailry-harness) | 参考原生桌面、远程无头宿主、MCP 与插件槽协同的架构组织。 |
