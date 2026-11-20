# Tether

把云端大脑安全锚定到本机电脑的极简原生 **Rust + GPUI** 多 Agent 指挥台。

## 定位与核心理念

- **前台指挥台 + 远程桥接一体**：你在电脑前可以直接在 Tether 里给本地 CLI（Antigravity `agy` / OpenAI `codex` / `pi`）派活并行干活；在手机或网页上，云端大脑（OpenAI Dot、未来的 Grok Bot 等）也能通过桥接远程调起本机会话。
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

## 里程碑路线图

- **M0（当前：初始化与环境验证）**：完成 4-Crate Workspace 骨架与协议契约；准备 Rust 工具链，拉起最小原生 GPUI 窗口。
- **M1（前台指挥台可用）**：自动探测 `agy` 与 `codex`，支持多项目、多会话并行流式对话、SQLite 持久化记录与一键系统终端接管。
- **M2（首个大脑接入：OpenAI Dot）**：复用 `tunnel-client` 系统代理继承与云端轮询检测，Keychain 托管密钥，实现“Dot 发任务 → Tether 同屏实时可见 → 随时接管”。
- **M3（插件热重载 + 第二大脑 Grok Bot）**：打通声明式 UI 插件槽热重载，并补充 Grok Bot 适配器。

## 本地环境要求（macOS Apple Silicon）

- macOS（已验证具备完整 Xcode 与 Metal 编译器）
- Rust 工具链（`rustup` / `cargo`）
- 本机已登录的 CLI：
  - `codex`（已安装于 `/opt/homebrew/bin/codex`）
  - `agy`（Antigravity CLI，待确认安装路径）
  - `tunnel-client`（OpenAI Dot 隧道客户端，已安装于 `/opt/homebrew/bin/tunnel-client`）
