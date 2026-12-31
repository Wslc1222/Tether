# Tether Agent 协作规范 (`AGENTS.md`)

本文件为所有参与本仓库开发的 AI Agent（Antigravity / Codex / 其他）及维护者本人的共同约束。改动代码前请先阅读本文件、[ARCHITECTURE.md](ARCHITECTURE.md) 与 [PLUGIN_CONTRACT.md](PLUGIN_CONTRACT.md)。

## 1. 语言与交互约定

- 所有与用户的沟通、文档、界面文案、提交信息默认使用**简体中文**。
- 保留技术术语、模型名、CLI 命令名、协议字段和错误原文（如 `GPUI`、`MCP`、`agy`、`codex`、`tunnel-client`）。

## 2. 不可违背的 6 条架构铁律

1. **绝不再造重型聊天历史客户端**
   - Tether 只用本地 SQLite 记录通过 Tether 或云端 Bot 发起的统一会话事件流，确保“本地发起”和“Dot/Grok 发起”同屏透明可见、可随时续聊。
   - **禁止**去解析、篡改、迁移或接管 `agy` / `codex` / `pi` 的原生历史数据库；需要深度终端交互时提供「在系统终端打开」接管。
2. **严格三层解耦（Bot 可换 / 宿主极简 / 手脚可换）**
   - `tether-core` 零 UI 依赖、零特定 Bot 依赖。
   - `tether-app` 中**禁止**出现针对具体 Bot 或执行器的硬编码业务分支（如 `if bot == "dot"` 或 `if runner == "agy"` 专属界面逻辑）。
   - 新增 Bot（如 Grok Bot）只需在 `tether-bots` 实现 `BotAdapter`；新增本地 CLI 只需实现 `AgentRunner`。
3. **极简配置优先，拒绝劝退式设置项**
   - 启动时自动探测本机 CLI 与可用模型，尽量不让用户手填底层 Provider ID 或模型原始字符串。
   - 凭据使用 macOS Keychain 托管，不落明文配置或日志，也不要求每次重启重新粘贴。
   - 执行器采用全局默认权限，可选「跟随 CLI 原生」「只读」「自动执行」，运行中可随时取消。CLI 请求审批时，在输入框上方显示行内轻卡片，**不要**引入阻塞式审批弹窗队列。
4. **插件以「路线 1：声明式 UI + 进程隔离」为默认轻量轨道**
   - 插件通过 `plugins/<id>/plugin.toml` 接入。微位、侧栏、浮卡和弹窗等由宿主渲染声明式 UI，插件后端在独立子进程中运行。
   - 插件仅可在 `main_view`、`command_tab`、`right_panel` 通过 `[webview]` 启用受控的原生 `WKWebView` 扩展。桌面宿主复用单一插件 WebView，跨槽位迁移同页时复用实例，通过 `tether-plugin://` 加载插件目录内的文件和临时授权的只读文件，施加严格的本地 CSP。离开所有可见槽位后闲置自动回收。WebView 崩溃仅重建插件 WebView，插件进程和 WebView 的故障均不得影响主程序及正在运行的 CLI 会话。
   - `tether-app` 仍可在「Bot 网页」分栏承载 Bot 描述符提供的网页，并在对话消息中使用独立沙箱预览交互式 HTML。
5. **真实边界与诚实验证**
   - 区分“本机单元/合成检查通过”与“真实账号/云端隧道端到端通过”，不得将合成测试结果写成云端已验证。
   - 不在未授权情况下修改系统网络/代理配置；隧道进程仅在启动时继承系统代理，本机回环通信保持直连。
6. **新功能默认同步暴露给插件（Plugin-First 能力对齐）**
   - 新增面向内核、执行器、Bot、MCP 或桌面宿主的用户可见/可编排能力时，**默认必须同步暴露给 v3 插件协议**，保持插件与主宿主的一等能力对齐。
   - 仅当触发安全/架构红线（如明文暴露 Keychain 密钥、绕过插件进程隔离或插件 WebView 的受控边界、擅自修改系统网络/代理）或纯内部实现细节时才可豁免，且须在变更说明中明确给出不暴露理由。涉及 `TetherRuntime` / `BotManager` 公开方法时，须在 [surface_parity.rs](crates/tether-plugins/tests/surface_parity.rs) 的豁免表显式登记理由。
   - 插件能力变更必须同步更新 [PLUGIN_CONTRACT.md](PLUGIN_CONTRACT.md)、`schemas/plugin-manifest-v3.schema.json` / `schemas/plugin-protocol-v3.schema.json` 与对应测试。

## 3. 代码组织边界

| Crate | 职责 | 禁止事项 |
| :--- | :--- | :--- |
| `tether-core` | 会话状态机、工作区白名单、事件总线、Runner Trait | 禁止依赖 GPUI、HTTP 框架或特定 Bot SDK |
| `tether-bots` | Dot / Grok Bot 等远程 Bot 适配器与协议转换 | 禁止直接操作 UI 状态，统一通过 `tether-core` 总线交互 |
| `tether-plugins` | 插件 manifest 解析、NDJSON 声明式协议与子进程宿主 | 禁止把插件业务逻辑写死进宿主 |
| `tether-app` | GPUI 界面、状态展示、快捷键、通用声明式 UI 渲染器 | 禁止直接 `spawn` 原始 CLI 或拼装隧道命令行 |

## 4. 新功能插件暴露同步清单

新增功能时按受影响层级同步检查以下暴露面：

| 变更层级 | 默认同步暴露点 |
| :--- | :--- |
| `tether-core` 内核能力与事件 | `TetherRuntime` 公开方法 → [core_rpc.rs](crates/tether-plugins/src/core_rpc.rs)（必要时补充 [host.rs](crates/tether-plugins/src/host.rs) `host.init` 快照）；`RuntimeEvent` → [host.rs](crates/tether-plugins/src/host.rs) `push_runtime_event`；`AgentRunner` 能力/事件 → [runner.rs](crates/tether-plugins/src/runner.rs) 与 [manifest.rs](crates/tether-plugins/src/manifest.rs) |
| `tether-bots` Bot 与 MCP | `BotManager` / `BotDescriptor` 能力 → [bridge.rs](crates/tether-app/src/plugin_worker/bridge.rs) 与 [manifest.rs](crates/tether-plugins/src/manifest.rs)；MCP 能力 → [mcp.rs](crates/tether-plugins/src/mcp.rs) 及 `bots` / `mcp_audit` 事件 |
| `tether-app` 桌面宿主与 UI | 通用状态、导航、草稿、通知、系统交互 → [rpc.rs](crates/tether-app/src/ui/plugin/rpc.rs)（`PluginAppState` / `app.*` / `ui.*`）；声明式原语与槽位 → [ui.rs](crates/tether-plugins/src/ui.rs) 与 [plugin.rs](crates/tether-app/src/ui/plugin.rs) |
| 契约、Schema 与验证 | 同步更新 [PLUGIN_CONTRACT.md](PLUGIN_CONTRACT.md) 与 `schemas/plugin-*-v3.schema.json`，并运行 `cargo test -p tether-plugins`、`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings` |

## 5. 插件与界面本地沙箱预览及 AI 自动验收

开发插件或修改 `tether-app` 界面后，**不要**要求用户先打包安装 `/Applications/Tether.app` 再人工验收；AI 应先完成两层本地自验：

1. **无头协议与 UI 状态验收**
   - 插件逻辑与声明式协议：`cargo test -p tether-plugins`
   - 宿主与 GPUI 无头窗口测试：`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`
2. **隔离沙箱真窗口预览与视觉验收**
   - 直接使用 [dev-preview.sh](scripts/dev-preview.sh) 拉起隔离实例（自动隔离 `TETHER_DB_PATH`、附件目录、`TETHER_PLUGIN_SETTINGS_PATH`、插件数据/缓存与 `TETHER_BOTS_CONFIG_PATH`，不会污染用户的正式数据与配置）：
     - 仅测单个插件并展开右侧面板：`./scripts/dev-preview.sh --plugin <插件名或目录> --open-plugins`
     - 加载仓库全部插件并直达插件页：`./scripts/dev-preview.sh --view plugins`
     - 改动了 Rust 代码时加 `--build` 重新编译：`./scripts/dev-preview.sh --build --plugin <插件名或目录> --open-plugins`
     - 需要跨重启验证持久化状态时加 `--sandbox /tmp/tether-qa`（否则退出自动清理临时目录）
   - 预览默认使用内存密钥存储隔离 macOS Keychain，密钥仅在当前进程中有效。需要实测真实钥匙串时可加 `--use-keychain`。
   - 默认会直接复用本机最新的 `target/release/tether-app` 或 `target/debug/tether-app`；**只改 `plugins/` 下的插件脚本时无需重新编译 Rust**。
   - 窗口启动后，可配合本机桌面观察/操作工具（如 Peekaboo 截图与点击）核对真实布局、文本截断、主题对比度与交互反馈，验收完成后结束该预览进程。
3. **控制 Rust 编译缓存体积**
   - 根目录 [Cargo.toml](Cargo.toml) 已通过 `[profile.dev]`（`line-tables-only`）与 `[profile.dev.package."*"]`（`debug = 0`）压缩开发构建体积；不要为预览额外新建独立宿主 crate 或自定义 profile。
   - 构建 `release` 时保持 `MACOSX_DEPLOYMENT_TARGET=14.0`（与 [package-macos.sh](scripts/package-macos.sh) 一致），避免重复编译缓存；`target` 或 `mobile/bridge/target` 的过期 hash 产物可通过 `./scripts/prune-target.sh` 自动修剪（默认仅修剪 `debug` 并保留每个目标分组最新 1 份，可用 `--dry-run` 预览或 `--keep <N>` 调整）；若需彻底清空开发缓存，可执行 `cargo clean --profile dev` 而不影响 `target/release`。
   - `mobile/bridge/Cargo.toml` 与根 [Cargo.toml](Cargo.toml) 保持相同的 `[profile.dev]` / `[profile.dev.package."*"]` 配置，以控制测试与开发构建体积。

## 6. 验收完成后的交付收尾（提交、推送与本地安装）

完成一项新功能、插件或改动，并通过本地测试与验收后（除非用户明确指示暂不提交/安装），应默认完成以下收尾动作：

1. **提交并推送代码**
   - 检查 `git status` / `git diff` 确认仅包含本次预期改动，使用简体中文提交信息 `git commit`，并执行 `git push` 推送到远端仓库。
   - 提交前须按第 7 节复核敏感信息、个人基础设施地址与提交作者邮箱。
2. **直接安装到 `/Applications/Tether.app`**
   - 执行 `./scripts/package-macos.sh --install` 将最新版本直接安装到 `/Applications/Tether.app`。安装收尾会自动调用 `./scripts/prune-target.sh --quiet` 修剪主仓库与 `mobile/bridge` 的过期 `debug` 构建产物（保留 `release` 与最新一份 `debug` 缓存）；清理失败仅打印警告不影响安装，如需临时跳过可设置 `TETHER_SKIP_TARGET_PRUNE=1`。
3. **严禁关闭或重启当前运行进程**
   - 安装前后**禁止**关闭、杀掉或重启用户当前正在运行的正式 `Tether` 进程（如禁止对其执行 `pkill`、`killall`、`osascript ... quit` 或自动 `open -a /Applications/Tether.app` 抢占重启），让用户在合适的时机自行重启生效。
   - （注：上述限制仅针对正式运行的 `Tether` 进程；第 5 节由 `dev-preview.sh` 启动的隔离沙箱预览进程仍应在验收完成后正常清理。）

## 7. 公开仓库安全与敏感信息红线

1. **严禁提交个人基础设施与敏感信息**
   - 本仓库为公开仓库；维护者的**个人中继服务**、**个人远程更新分发服务**、VPS/隧道节点均属于个人自用设施。
   - **严禁**将真实域名、公网 IP、私人地址、访问令牌、账号、私钥、证书、Keystore、`.env`、本地数据库或真实个人/公司邮箱写入源码、测试、脚本、文档或提交信息。
2. **个人配置与开源代码分离**
   - 开源代码中的中继与更新源默认不得硬编码维护者个人服务地址；默认留空并由用户运行时配置，或仅在维护者本机构建/发布时通过环境变量或 `.gitignore` 忽略的本地文件注入。
3. **测试与文档占位符规范**
   - 单元测试、示例与文档中的域名、IP 与本机路径统一使用保留占位符（如 `example.com`、`203.0.113.x`、`127.0.0.1`、`/Users/example/...`），不得写入真实个人地址或本机用户名路径。
4. **提交前强检**
   - 每次 `git commit` / `git push` 前必须核对 `git status`、`git diff` 与本地提交邮箱（须使用 GitHub noreply 邮箱），确认无任何敏感信息或个人服务地址后再提交。
