# Tether

把云端大脑安全锚定到本机电脑的极简原生 **Rust + GPUI** 多 Agent 指挥台。

## 定位与核心理念

- **前台指挥台 + 远程桥接一体**：你在电脑前可以直接在 Tether 里给本地 CLI（Antigravity `agy` / OpenAI `codex` / `pi`）派活并行干活。在手机或网页上，OpenAI Dot 与 Grok Bot 可以通过桥接远程调起本机会话。
- **本地与远程同屏透明**：由 Dot / Grok Bot 发起的任务和会话，实时出现在 Tether 左侧会话列表中，完整展示原始指令、工具调用步骤与结果，并支持你在电脑前随时在输入框无缝接管续聊。
- **极简配置，开箱即用**：启动自动探测本机 CLI 与模型，常用项目目录一次添加长期复用，凭据托管于 macOS Keychain，不做繁琐的逐条审批弹窗。
- **三层彻底解耦**：
  1. **大脑层 (`tether-brains`)**：可插拔云端大脑适配器（OpenAI Dot / Grok Bot / 未来任意入口）。
  2. **极简内核与原生壳 (`tether-core` + `tether-app`)**：统一会话状态机、SQLite 轻量记录、原生 macOS GPUI 界面。
  3. **执行与扩展层 (`tether-core::runner` + `tether-plugins`)**：可插拔本地 CLI 执行器 + 声明式 JSON UI 插件槽（独立进程隔离、不重编译主程序即可试错新能力）。

## 目录结构

```text
Tether/
├── Cargo.toml                  # Rust Workspace
├── AGENTS.md                   # AI 协作规范与架构铁律
├── ARCHITECTURE.md             # 三层解耦与插件协议设计
├── crates/
│   ├── tether-core/            # 纯内核：统一会话模型、工作区、事件总线、Runner Trait
│   ├── tether-brains/          # 大脑插件层：OpenAI Dot / Grok Bot 等远程桥接适配
│   ├── tether-plugins/         # 轻量声明式 UI 插件协议与宿主运行时
│   └── tether-app/             # 原生 macOS GPUI 桌面应用入口
└── plugins/
    └── hello-status/           # 路线 1 声明式插件示例（Python NDJSON）
```

## 里程碑进展

M0–M3 均已完成本机实现与本地或合成验收。

- **M0 初始化与环境验证**：建立四个 crate 的 Workspace、协议契约和原生 GPUI 窗口。
- **M1 前台指挥台**：自动探测 `agy` 与 `codex`，支持多项目、多会话并行流式对话、SQLite 记录与系统终端接管。
- **M2 OpenAI Dot 桥接**：接入 `tunnel-client` 与 Keychain，远程请求进入统一会话，可在指挥台查看和续聊。
- **M3 插件宿主与 Grok Bot**：GPUI 接入独立插件进程，支持 12 种声明式原语、四个槽位、插件管理与热重载。大脑桥接页提供 OpenAI Dot 与 Grok Bot 两个适配器。

真实 OpenAI Dot 和 Grok Bot 的云端端到端验收需要在「大脑桥接」中配置个人凭据后实测。

## 本地环境要求（macOS Apple Silicon）

- macOS（已验证具备完整 Xcode 与 Metal 编译器）
- Rust 工具链（`rustup` / `cargo`）
- Python 3（用于仓库中的示例插件）
- 本机已登录的 CLI：
  - `codex`（已安装于 `/opt/homebrew/bin/codex`）
  - `agy`（Antigravity CLI，已安装于 `~/.local/bin/agy`）
  - `tunnel-client`（OpenAI Dot 隧道客户端，已安装于 `/opt/homebrew/bin/tunnel-client`）

从仓库根目录运行 `cargo run -p tether-app` 时，应用会扫描 `plugins/` 和 `~/.config/tether/plugins/`，同 ID 优先使用用户目录的清单。可用 `TETHER_PLUGINS_DIR` 指定唯一的扫描目录，或用 `TETHER_OPEN_PLUGINS=1` 在启动时展开右侧插件面板。
