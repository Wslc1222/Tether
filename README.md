<div align="center">

<img src="docs/assets/tether-logo.svg" alt="Tether Logo" width="108" height="108" />

# Tether

**基于 Rust + GPUI 的原生 macOS 多 Agent 指挥台，打通本地 CLI、云端 Bot、插件生态与手机远控。**

[![GitHub Releases](https://img.shields.io/badge/Releases-GitHub-29364A?style=flat-square&logo=github&logoColor=8FF2DE)](https://github.com/Wslc1222/Tether/releases)
![macOS 14.0+](https://img.shields.io/badge/macOS-14.0%2B-121724?style=flat-square&logo=apple&logoColor=white)
![Rust + GPUI](https://img.shields.io/badge/Rust%20%2B%20GPUI-Native-29364A?style=flat-square&logo=rust&logoColor=8FF2DE)
![Plugin v3](https://img.shields.io/badge/Plugin-v3-29364A?style=flat-square)
![Android Companion](https://img.shields.io/badge/Android-Companion-29364A?style=flat-square&logo=android&logoColor=8FF2DE)
![License: MIT](https://img.shields.io/badge/License-MIT-121724?style=flat-square)

[核心能力](#核心能力) · [内置插件](#内置插件生态plugin-v3) · [手机远控](#手机远控与自托管中继mobile) · [系统架构](#系统架构) · [验证边界](#验证边界) · [快速上手](#快速上手预览与打包安装) · [文档索引](#延伸文档与许可证)

</div>

---

## 设计理念

Tether 面向同时驾驭多个本地 Coding CLI 与云端 Bot 的 macOS 开发者，聚焦于统一编排、低摩擦接入与原生桌面性能：

- **不重造历史数据库**：本地 SQLite 仅记录通过 Tether 或云端 Bot 发起的统一会话事件流；`agy` / `codex` 原生历史保持独立，需要深度交互时可一键交回系统终端。
- **严格三层解耦**：`tether-core` 零 UI 与 Bot 依赖，`tether-app` 不写死具体 Bot 或执行器业务分支；新增 Bot 只需实现 `BotAdapter`，新增 CLI 只需实现 `AgentRunner`。
- **本地与云端会话同屏**：桌面端与远程 Bot 发起的指令、思考摘要、工具调用和终态结果进入同一条会话时间线，支持随时续聊与实时状态追踪。
- **Plugin-First 一等扩展**：内核、Bot、MCP 与宿主能力默认同步暴露给 Plugin v3 协议；轻量化任务走进程隔离的声明式 GPUI UI，重交互场景可选受控单实例 `WKWebView`。

## 核心能力

### 多工作区原生指挥台

- **自动探测执行器与模型**：开箱探测本机 Antigravity（`agy`）、OpenAI Codex（`codex`）及插件提供的执行器，支持模型与思考档位选择，也可通过 `/` 触发执行器命令。
- **多工作区编排**：支持单层工作区分组、跨组拖拽与折叠状态持久化；会话支持「最近完成 / 最近创建 / 按名称 / 手动排序」、定位当前会话及右键菜单管理。
- **透明执行与轻量审批**：并行流式会话展示思考摘要、工具步骤、上下文与累计用量；执行器发起问答或权限审批时，在输入框上方呈现行内轻卡片（无阻塞弹窗队列）。
- **权限与接管**：全局默认权限支持「跟随 CLI 原生」「只读」「自动执行」，运行中可随时取消；通过轮次锚点快速跳转历史消息，或经「在系统终端打开」直接恢复原生会话。

### 本地 × 云端 Bot 统一桥接与原生网页

- **统一 `BotAdapter` 抽象**：内置 **OpenAI Dot**（`dot`）、**Grok Bot**（`grok`）与 **Gemini Agent**（`gemini`）；共用基于 `axum` + `rmcp` 的回环 Streamable HTTP `/mcp` 端点，凭据统一由 macOS Keychain 托管。
- **安全授权与外置隧道**：Gemini Agent 支持 HTTPS 公网入口、OAuth2 + PKCE S256、动态/静态客户端注册与刷新令牌轮换；Grok Bot 与 Gemini Agent 共用外置隧道监督与 `TETHER_MCP_BASE_URL` 注入，代理环境仅作用于隧道子进程，回环通信保持直连。
- **MCP Events 实时订阅**：支持 `events/list`、`events/subscribe` 与 `events/unsubscribe` 能力发现及 Standard Webhooks 签名出站投递（公网 HTTPS 校验、禁用重定向、脱敏审计日志）。
- **原生 `WKWebView` Bot 网页**：独立于桥接连接状态，按 `bot_id` 懒加载并保留实例；支持描述符驱动的侧栏精简、WebContent 崩溃自动重载与卡死探测重建；通过隐藏态 DOM 增量观测与 `window.Notification` 桥接推送 macOS 系统通知，左侧「Bot 网页」图标以红点标记未读。

### 富内容与桌面原生体验

- **图片与文档交互**：输入框支持选择、拖入与粘贴本地图片；本地文件与目录默认在 Finder 中定位，也可由匹配的插件文件处理器接管预览。
- **原生图表与沙箱卡片**：内置原生 GPUI 绘制 Mermaid 图表（流程图、状态图、类图、ER 图、时序图）；交互式 HTML 使用独立非持久化 `WKWebView` 沙箱，支持亮暗主题变量同步、自动测高、视口裁剪与独立放大窗。
- **阅读与更新体验**：四列以内 Markdown 表格自适应折行，五列及以上横向滚动；内置安全验签的应用内更新框架（开源构建不预设个人更新源，按架构经环境变量注入）。

## 内置插件生态（Plugin v3）

Tether 插件以「路线 1：声明式 UI + 进程隔离」为默认轨道：子进程通过 stdin/stdout 交换 NDJSON 帧，由宿主使用 **47 个 GPUI 原语**渲染到 **9 个声明式槽位**（支持整树渲染与按 `key` 增量更新），同时支持在 `main_view`、`command_tab` 与 `right_panel` 启用受控的单实例原生 `WKWebView` 扩展、ZIP 导入、托管设置表单与 Keychain 隔离。

| 插件 ID | 名称 | 形态与槽位 | 简介 |
| --- | --- | --- | --- |
| `agent-group` | 智能体群聊 | 声明式 UI（Python）· `left_sidebar` / `main_view` / `main_header` / `header_tools` / `right_panel` / `command_tab` / `popover` | 多智能体群聊协作工作区，支持群内派活、MCP 工具暴露、未读角标与无进展提醒。 |
| `file-preview` | 文件预览 | 混合 WebView（Python + `web/index.html`）· `popover` / `right_panel` / `command_tab` | 查看本会话产出、预览文件、对比工作区 Git Diff，支持在右侧面板或全宽标签页编辑保存。 |
| `task-board` | 任务面板 | 声明式 UI（Python）· `left_sidebar` / `main_view` | 面向 Bot 与本地协作的任务看板，支持 MCP 增删改查、四列看板 / 列表双视图及一键跳转关联会话。 |
| `usage-panel` | 用量与额度 | 声明式 UI（Python）· `popover` / `command_tab` / `composer_footer` | 展示当前会话的上下文占用、缓存命中率、轮次性能及执行器套餐额度，支持浮卡、底栏胶囊与全屏用量视图。 |
| `mobile-bridge` | 手机远控 | 原生 Rust 二进制（`tether-mobile-bridge`）· `popover` / `settings_section` | 通过局域网加密直连或自托管中继将配对手机连接到当前 Mac（同时注册 `mobile` Bot 描述符）。 |
| `geminidock` | Gemini Task | 执行器扩展（Python）· `settings_section` / `right_panel` | 通过本机 GeminiDock 调用 Gemini.app 任务模式，可在群聊或指挥台中作为 `task` 执行器选用。 |
| `hello-status` | 示例状态面板 | 声明式 UI 示例（Python）· `right_panel` / `composer_footer` | 演示订阅 `session_events` 流式事件并向右侧面板和输入框底栏输出状态的最小插件。 |
| `hello-webview` | WebView 示例 | 纯前端 WebView 示例（`web/index.html`）· `main_view` | 演示纯前端 WebView 插件的宿主 RPC 调用、主题同步与事件订阅。 |

> 协议帧、槽位约束与迁移说明见 [PLUGIN_CONTRACT.md](PLUGIN_CONTRACT.md)，JSON Schema 位于 [schemas/](schemas/)。

## 手机远控与自托管中继（`mobile/`）

`mobile/` 目录提供完整的移动端配套组件，遵循统一契约 [mobile/PROTOCOL.md](mobile/PROTOCOL.md)：

| 组件 | 技术栈 | 职责 |
| --- | --- | --- |
| `mobile/android` | 原生 Kotlin + Jetpack Compose | Android 远控客户端，支持局域网发现配对、会话浏览与指令交互。 |
| `mobile/bridge` | Rust v3 插件（产出 `tether-mobile-bridge`） | Mac 端桥接守护进程，提供 `/ws/lan` 局域网直连、中继上行与状态快照重放。 |
| `mobile/relay` | Rust（`tether-relay`，可选自托管） | 轻量 WSS 转发服务，仅按 `host_id` / `conn_id` 路由 JSON 帧，不落盘业务会话与明文密钥。 |

- **双通道无缝切换**：优先通过 Bonjour/NSD（`_tether-mobile._tcp` / `_tether-phone._tcp`）建立证书固定的局域网 WSS 直连，不可用时自动回退已配置的中继。
- **隐私与零硬编码**：开源代码不内置任何个人中继地址，运行时由用户在「手机远控」设置中自行填写 `relay_url` 与访问令牌（令牌由 Keychain 托管）。

## 系统架构

```mermaid
flowchart TB
  BOT["层 1 · tether-bots：Dot / Grok / Gemini · 回环 /mcp · Events · OAuth2 · 隧道"]
  CORE["层 2 · tether-core：工作区 · Session · SQLite · EventBus"]
  APP["层 2 · tether-app：GPUI 指挥台 · WKWebView · 通知 / 更新"]
  RUN["层 3 · AgentRunner：agy · codex · 插件执行器"]
  PLG["层 3 · tether-plugins：Plugin v3 · NDJSON · 单实例 WebView"]
  MOB["移动端 · mobile/：mobile-bridge ⇄ LAN WSS / 可选 tether-relay ⇄ Android App"]

  BOT <-->|"TetherRuntime / Event"| CORE
  CORE <-->|"状态 / 动作"| APP
  CORE <-->|"Runner"| RUN
  CORE <-->|"core.* / events"| PLG
  APP <-->|"声明式 UI"| PLG
  PLG <-->|"Plugin v3"| MOB
```

| 模块 | 职责边界 | 禁止事项 |
| --- | --- | --- |
| `crates/tether-core` | 会话状态机、工作区白名单、SQLite 持久化、附件引用隔离、事件总线与 `AgentRunner` | 禁止依赖 GPUI、HTTP 框架或特定 Bot SDK |
| `crates/tether-bots` | `BotAdapter` / `BotManager`、Dot / Grok / Gemini 适配器、回环 MCP、OAuth2 与隧道监督 | 禁止直接操作 UI 状态，统一经 `tether-core` 总线交互 |
| `crates/tether-plugins` | Plugin v3 清单发现与校验、NDJSON 协议、子进程生命周期、权限与焦点上下文 | 禁止把具体插件业务逻辑写死进宿主 |
| `crates/tether-app` | GPUI 原生界面、声明式渲染器、`WKWebView` 宿主、通知与验签更新器 | 禁止直接 `spawn` 原始 CLI 或拼装隧道命令行 |
| `mobile/` | Android 客户端、`mobile-bridge` Mac 插件与可选 `tether-relay` 中继 | 中继禁止持久化业务会话或明文密钥 |

## 验证边界

遵循诚实验证原则，下表严格区分「本机 / 合成测试通过」与「真实账号 / 云端端到端状态」（与 [ARCHITECTURE.md](ARCHITECTURE.md) 第 5 节保持一致）：

| 模块 | 本机 / 合成验证 | 真实账号 / 云端端到端状态 |
| --- | --- | --- |
| **OpenAI Dot（`dot`）** | 通过（MCP 回环、合成隧道与单元/集成测试） | **已验证**：真实账号完成云端桥接、Bot 网页及 IM 新消息气泡触发 macOS 系统通知 |
| **Grok Bot（`grok`）** | 通过（回环鉴权、外置隧道合成测试与进程清理） | **待验证**：真实 Grok 账号云端端到端链路 |
| **Gemini Agent（`gemini`）** | 通过（服务发现、动态/静态客户端、长 `state`、PKCE、令牌轮换、适配器重建授权恢复、实测 `/agent` DOM 通知选择器回归） | **待验证**：真实 Gemini 账号、公网反代、macOS Keychain 持久化与云端 MCP 端到端链路 |
| **桌面宿主 / WebKit** | 通过（`webview_focus` 实机验证方向键、焦点恢复、崩溃/卡死恢复、隐藏态 IM 通知、HTML 沙箱与测高） | 原生系统通知需从带 Bundle ID 的 `.app` 启动并授予系统权限 |
| **Plugin v3 宿主** | 通过（本机合成会话/用量/额度数据与真实子进程通信） | 真实 CLI 账号额度端到端探测未纳入自动化测试 |
| **移动端配套（`mobile/`）** | 独立协议契约与桥接/中继组件维护 | 真实设备配对与公网中继部署按自托管环境单独验证 |

## 快速上手、预览与打包安装

### 预编译安装包（GitHub Releases）

发布正式版本后，可在 [GitHub Releases](https://github.com/Wslc1222/Tether/releases) 获取各平台预编译产物与 `SHA256SUMS.txt` 校验和（当前尚未发布首个正式包时，请参考下方源码构建，或由维护者推送 `v*` 标签触发自动构建）：

- **macOS（Apple Silicon）**：`Tether-<version>-macos-arm64.zip`
- **Android 远控端**：`Tether-<version>-android.apk`
- **自托管中继（Linux）**：`tether-relay-<version>-linux-x86_64.tar.gz` / `tether-relay-<version>-linux-arm64.tar.gz`

所有 Release 均由 GitHub Actions 基于公开源码干净构建，**不含任何个人更新源或中继配置**。

- **macOS 安装与校验**：
  1. 确认下载来源为本仓库官方 GitHub Releases 页面，并使用 `grep -E '  Tether-.*-macos-arm64\.zip$' SHA256SUMS.txt | shasum -a 256 -c -` 校验对应安装包哈希，确认终端输出对应文件显示 `OK` 后再继续解压安装；
  2. 解压后将 `Tether.app` 拖入 `/Applications`；因未接入 Apple 公证，确认信任后按 [Apple 官方指引](https://support.apple.com/en-us/102445) 在「系统设置 → 隐私与安全性」中选择「仍要打开」以放行运行。
- **触发自动发版**：推送 `v*` 标签（如 `git tag v0.1.0 && git push origin v0.1.0`）自动构建并发布 Release；也可在 GitHub Actions 页面手动触发 `Release` 工作流干跑验证三端产物。

### 环境要求

- **操作系统**：macOS 14.0+（`MACOSX_DEPLOYMENT_TARGET=14.0`）
- **工具链**：Rust（stable）、Xcode 与 Metal 编译器、Python 3（用于内置插件与打包脚本）
- **按需依赖**：`agy`（Antigravity CLI）、`codex`（OpenAI Codex CLI）、`tunnel-client`（OpenAI Dot 桥接）

### 开发运行

```sh
cargo run -p tether-app
```

### 隔离沙箱预览（免打包安装）

`scripts/dev-preview.sh` 会自动隔离数据库、附件目录、插件设置、Bot 配置、更新缓存与偏好设置，并默认使用内存密钥存储（`TETHER_SECRET_STORE=memory`），不会污染正式数据或 macOS Keychain：

```sh
# 仅加载单个插件并自动展开右侧面板（复用现有二进制，仅改 Python/前端脚本无需重编）
./scripts/dev-preview.sh --plugin hello-status --open-plugins

# 加载仓库全部插件并直达插件页
./scripts/dev-preview.sh --view plugins

# 改动了 Rust 代码时加 --build 重新编译并预览
./scripts/dev-preview.sh --build --plugin usage-panel --open-plugins

# 需要跨重启验证持久化时复用固定沙箱目录；如需实测 Keychain 可加 --use-keychain
./scripts/dev-preview.sh --sandbox /tmp/tether-qa --view settings
```

### 打包、签名与安装

```sh
# 生成 dist/Tether.app（自动编译 tether-app 与 mobile-bridge、生成 AppIcon.icns、打包 plugins/ 并验签）
./scripts/package-macos.sh

# 打包并直接安装到 /Applications/Tether.app（自动清理残留 dist/Tether.app）
./scripts/package-macos.sh --install

# 发布归档模式（强签名守卫：仅允许 Developer ID Application / Apple Development 证书）
./scripts/package-macos.sh --archive /Users/example/Tether.zip
```

- 签名身份可通过 `TETHER_CODESIGN_IDENTITY` 指定；非归档模式未找到证书时回退为 `ad-hoc` 签名。

### 移动端与中继构建入口

```sh
# 构建 Mac 端移动桥接二进制（package-macos.sh 会自动构建并嵌入应用包）
cargo build --release --manifest-path mobile/bridge/Cargo.toml

# 构建可选自托管 WSS 中继服务器
cargo build --release --manifest-path mobile/relay/Cargo.toml

# 构建 Android 客户端（需安装 JDK 与 Android SDK）
cd mobile/android && ./gradlew assembleDebug
```

## 进阶参考

<details>
<summary><strong>完整目录结构</strong></summary>

```text
Tether/
├── .github/
│   └── workflows/
│       └── release.yml         # GitHub Actions 三端自动发版与干跑工作流
├── Cargo.toml                  # Rust Workspace（MIT License，dev 精简 debuginfo 配置）
├── BUILD_NUMBER                # 单源构建号（可由 TETHER_VERSION_CODE 覆盖）
├── README.md
├── AGENTS.md                   # 协作规范与 6 条架构铁律
├── ARCHITECTURE.md             # 架构设计、协议细节与验证边界
├── PLUGIN_CONTRACT.md          # Plugin v3 协议完整契约
├── TODO.md                     # 演进记录与待办
├── docs/
│   └── assets/
│       └── tether-logo.svg     # 官方矢量 Logo
├── crates/
│   ├── tether-core/            # 会话、工作区、SQLite、EventBus、AgentRunner (agy/codex)
│   ├── tether-bots/            # BotAdapter、BotManager、MCP、OAuth2、隧道监督
│   ├── tether-plugins/         # Plugin v3 清单解析、NDJSON 宿主与声明式 UI 原语
│   └── tether-app/             # GPUI 桌面宿主、WKWebView、富内容、通知与验签更新器
├── plugins/
│   ├── agent-group/            # 智能体群聊
│   ├── file-preview/           # 文件预览（混合 WebView）
│   ├── task-board/             # 任务面板
│   ├── usage-panel/            # 用量与额度
│   ├── mobile-bridge/          # 手机远控插件清单与运行入口
│   ├── geminidock/             # Gemini Task 执行器扩展
│   ├── hello-status/           # 声明式 UI 示例插件
│   └── hello-webview/          # 纯前端 WebView 示例插件
├── mobile/
│   ├── PROTOCOL.md             # 局域网 / 中继 / 客户端 v1 协议契约
│   ├── android/                # Android 客户端（Kotlin + Jetpack Compose）
│   ├── bridge/                 # Mac 端 Rust 桥接程序源码
│   ├── relay/                  # 可选自托管 WSS 中继服务器（tether-relay）
│   └── prototypes/             # 移动端原型
├── schemas/
│   ├── plugin-manifest-v3.schema.json
│   └── plugin-protocol-v3.schema.json
├── prototypes/                 # 桌面端原型
└── scripts/
    ├── dev-preview.sh          # 隔离沙箱预览脚本
    └── package-macos.sh        # macOS .app 打包、签名、归档与安装脚本
```

</details>

<details>
<summary><strong>测试与静态检查命令</strong></summary>

```sh
# 工作区全量 Clippy 静态检查
cargo clippy --workspace --all-targets -- -D warnings

# 工作区单元与集成测试（SQLite、执行器、MCP 回环、插件协议、UI 状态）
cargo test --workspace

# 单独测试插件宿主与声明式协议
cargo clippy -p tether-plugins --all-targets -- -D warnings
cargo test -p tether-plugins

# macOS AppKit / WebKit 主线程真实浏览器回归（焦点、崩溃恢复、隐藏态通知、HTML 沙箱）
cargo test -p tether-app --test webview_focus
```

</details>

<details>
<summary><strong>环境变量参考</strong></summary>

| 环境变量 | 默认值 / 行为 | 用途 |
| --- | --- | --- |
| `TETHER_DB_PATH` | `~/.local/share/tether/tether.db`（若设绝对路径 `XDG_DATA_HOME` 则在其下 `tether/tether.db`） | 覆盖 SQLite 数据库路径，附件目录跟随数据库同级的 `attachments/`。 |
| `TETHER_PLUGINS_DIR` | 依次扫描 `~/.config/tether/plugins/`、工作目录 `plugins/`、应用包 `Contents/Resources/plugins/` | 非空时指定唯一插件扫描目录。 |
| `TETHER_PLUGIN_SETTINGS_PATH` | 默认插件配置路径 | 覆盖插件设置与启停状态 JSON，并将插件数据/缓存隔离至同级目录。 |
| `TETHER_BOTS_CONFIG_PATH` | `~/.local/share/tether/bots.json` | 覆盖 Bot 非凭据配置文件（兼容回退旧变量 `TETHER_BRAINS_CONFIG_PATH`）。 |
| `TETHER_SECRET_STORE` | macOS Keychain | 设为 `memory` 时使用进程内内存密钥存储（`dev-preview.sh` 默认启用）。 |
| `TETHER_PREFS_ISOLATED` | 未设置（读写 `NSUserDefaults`） | 设为 `1` 时隔离桌面偏好设置，避免预览实例改动正式设置。 |
| `TETHER_INITIAL_VIEW` | `command` | 指定启动一级视图：`command`、`bot_web`、`plugins`、`settings`。 |
| `TETHER_OPEN_BOT_WEB` | 未设置 | 未指定有效 `TETHER_INITIAL_VIEW` 时，设为 `1` 可直接打开 Bot 网页。 |
| `TETHER_OPEN_PLUGINS` | 未设置 | 设为 `1` 时启动后自动展开右侧插件面板（进入 Bot 网页时自动隐藏）。 |
| `TETHER_BOT_WEB_URL` | 未设置 | 开发时为首个创建的 Bot 网页指定一次性预览 URL。 |
| `TETHER_WEB_DIAG_OUT` | 未设置 | 指定 Bot 网页结构诊断输出路径（采样不含消息正文）。 |
| `TETHER_UPDATE_CONFIG_PATH` | `~/Library/Application Support/dev.tether.app/updater.json` | 覆盖应用更新器配置文件路径。 |
| `TETHER_UPDATE_CACHE_DIR` | `~/Library/Caches/dev.tether.app/updates` | 覆盖应用更新下载缓存与日志目录。 |
| `TETHER_DEFAULT_UPDATE_URL` | 空（跳过自动检查） | 构建/打包时注入对应架构的默认 HTTPS 更新清单地址。 |
| `TETHER_VERSION_CODE` | 读取根目录 `BUILD_NUMBER` | 构建/打包时覆盖单源构建号（单行正整数）。 |
| `TETHER_CODESIGN_IDENTITY` | 自动按优先级挑选本机有效证书 | 指定 `package-macos.sh` 的代码签名身份（归档模式禁止 `ad-hoc`）。 |
| `TETHER_MCP_BASE_URL` | 运行时自动注入 | 宿主启动外置隧道子进程时注入的本地回环基地址，仅含协议、主机与端口（如 `http://127.0.0.1:<port>`）；`/mcp` 为请求路径。 |

</details>

## 延伸文档与许可证

- [ARCHITECTURE.md](ARCHITECTURE.md) — 实现架构、三层解耦边界、Bot/执行器协议与验证状态详情
- [PLUGIN_CONTRACT.md](PLUGIN_CONTRACT.md) — Plugin v3 清单、NDJSON 消息帧、槽位与 WebView 扩展契约
- [mobile/PROTOCOL.md](mobile/PROTOCOL.md) — 手机远控局域网直连、中继与客户端 v1 协议
- [AGENTS.md](AGENTS.md) — 仓库协作规范、架构铁律与安全红线
- [schemas/](schemas/) — Plugin v3 清单与协议 JSON Schema

本项目基于 [MIT License](Cargo.toml) 开源。
