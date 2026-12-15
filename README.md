# Tether

Tether 是基于 Rust 和 GPUI 的原生 macOS 多 Agent 指挥台。它把本机 CLI 和云端 Bot 桥接到同一套工作区与会话。

## 核心能力

- **多工作区指挥台**。自动探测本机 Antigravity（`agy`）、OpenAI Codex（`codex`）及其可用模型，在不同会话中并行派活、查看流式进度、取消任务或在系统终端接管。未来可通过 `AgentRunner` 接入 `pi` 等执行器。
- **本地与云端会话同屏**。本地和远程 Bot 发起的任务都进入 Tether 的 SQLite 会话时间线，可直接在指挥台查看指令、工具调用和结果，并续接同一个 CLI 会话。在「设置 → Bot 桥接」管理连接，凭据由 macOS Keychain 托管。
- **原生 Bot 网页与提醒**。在内置 `WKWebView` 中打开 Bot 网页，切换页面时保留网页实例。CLI 完成或失败、网页收到新回复时，可由 macOS 系统通知提醒。左侧「Bot 网页」图标以红点标记网页未读。
- **富内容与插件**。对话支持图片附件、原生 GPUI Mermaid 和沙箱内嵌交互式 HTML 卡片。插件通过独立子进程和 NDJSON 提供声明式视图，由 GPUI 渲染。

## 目录结构

```text
Tether/
├── Cargo.toml                  # Rust Workspace
├── README.md
├── AGENTS.md                   # 协作约定与架构边界
├── ARCHITECTURE.md             # 实现架构与协议边界
├── crates/
│   ├── tether-core/            # 会话、工作区、事件总线、SQLite 与 Runner
│   ├── tether-bots/          # Bot 适配器、MCP 桥接、隧道与凭据
│   ├── tether-plugins/         # 声明式 UI 协议与子进程宿主
│   └── tether-app/             # GPUI 桌面界面与 macOS 原生集成
├── plugins/
│   ├── hello-status/           # Python NDJSON 示例插件
│   └── usage-panel/            # 上下文、缓存命中率和账号额度
└── scripts/
    ├── dev-preview.sh          # 隔离沙箱快速预览（插件与界面自验，免打包安装）
    └── package-macos.sh        # macOS .app 打包、签名与安装
```

## 里程碑与现状

- **M0 原生桌面基础**。建立四个 crate 的 Workspace、共享协议和 GPUI 窗口。
- **M1 前台指挥台**。接入 `agy` 和 `codex`，实现工作区白名单、并行流式会话、SQLite 事件记录和系统终端接管。
- **M2 OpenAI Dot 桥接**。通过 `tunnel-client` 接入统一会话，支持远程派活、查询和本地续聊。
- **M3 插件宿主与 Grok Bot**。v3 插件宿主提供五个声明式 UI 槽位、启动期加载、按需激活与 ZIP 安装，并接入 Grok Bot 的回环 MCP 与可选外置隧道。

工作区内的会话支持排序、拖拽和删除。悬停时长标题横向滚动，三点按钮和右键均可打开会话菜单。轮次缩略条可跳转到指定轮次并展开所需的分页历史。Bot 网页可在 WebContent 异常退出后自动重载，手动刷新时可探测卡死并重建。

| Bot | 本机与真实账号验证 |
| --- | --- |
| OpenAI Dot | 本机与合成测试通过。已用真实账号完成云端桥接、Bot 网页和 IM 新消息气泡触发 macOS 系统通知的实机验证。 |
| Grok Bot | 已完成本机回环与合成测试。真实 Grok 账号的云端端到端验证待完成。 |

插件 ZIP 支持将 `plugin.toml` 与程序放在根目录或同一一级目录。导入的插件默认停用；启用偏好持久化后，重启 Tether 会按清单的 `startup` 或 `on_demand` 策略加载。v3 插件可提供执行器、Bot 描述符、面向 Bot 与执行器的 MCP 工具和资源，以及由 GPUI 绘制的侧栏与主区视图。[插件开发与迁移说明](PLUGIN_CONTRACT.md)

插件验证可单独运行 `cargo clippy -p tether-plugins --all-targets -- -D warnings` 和 `cargo test -p tether-plugins`。测试实际启动两个内置 Python 插件，会话、账号、桌面桥接与密钥存储使用本机测试数据或替身。桌面交互、系统 Keychain 与真实云端账号另行验证。

## 运行、验证与安装

在 macOS 上准备 Rust 工具链、Xcode 与 Metal 编译器。按需安装并登录 `agy` 或 `codex`，配置 OpenAI Dot 桥接时安装 `tunnel-client`。示例插件和打包脚本需要 Python 3。

从仓库根目录开发运行。

```sh
cargo run -p tether-app
```

使用隔离沙箱快速预览插件或界面（不污染正式数据库与插件配置，默认复用现有二进制；改动了 Rust 代码时加 `--build`）：

```sh
./scripts/dev-preview.sh --plugin hello-status --open-plugins
./scripts/dev-preview.sh --view plugins
./scripts/dev-preview.sh --build --plugin usage-panel --open-plugins
```

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p tether-app --test webview_focus
```

前两条命令检查工作区 lint 和测试，覆盖会话持久化、执行器协议、MCP 回环与合成隧道、插件协议和界面状态。第三条在 macOS 上使用真实 AppKit 与 WebKit，覆盖方向键和焦点恢复、网页异常恢复、隐藏网页的 IM 增量通知、HTML 卡片沙箱与自动测高。

```sh
./scripts/package-macos.sh --install
```

脚本以 macOS 14.0 为部署目标，随包附带 `Contents/Resources/plugins/` 并自动验签。直接运行会生成 `dist/Tether.app`；传入 `--install` 会在临时目录打包并直接同步到 `/Applications/Tether.app`，同时清理历史残留的 `dist/Tether.app`，避免 Spotlight 搜索出现重复应用。签名身份可用 `TETHER_CODESIGN_IDENTITY` 指定，默认依次选择本机的 `Developer ID Application`、`Apple Development` 和其他有效代码签名身份，找不到证书时使用 ad-hoc 签名。从 `Tether.app` 启动后，可在「设置 → 系统提醒」点击「测试提醒」。

| 环境变量 | 用途 |
| --- | --- |
| `TETHER_PLUGINS_DIR` | 非空时指定唯一插件扫描目录。默认依次扫描 `~/.config/tether/plugins/`、工作目录的 `plugins/`、应用包的 `Contents/Resources/plugins/`，同 ID 采用首个有效清单。 |
| `TETHER_PLUGIN_SETTINGS_PATH` | 覆盖插件设置与启停状态 JSON 路径，并将插件数据与缓存隔离到同级 `plugin-data/`、`plugin-cache/`。 |
| `TETHER_OPEN_PLUGINS=1` | 启动时展开右侧插件面板。进入 Bot 网页时面板自动隐藏。 |
| `TETHER_DB_PATH` | 覆盖 SQLite 路径，并将导入图片保存在数据库同级的 `attachments/`。默认数据库为 `~/.local/share/tether/tether.db`，设置绝对路径 `XDG_DATA_HOME` 时使用其下的 `tether/tether.db`。 |
| `TETHER_BOTS_CONFIG_PATH` | 覆盖 Bot 的非凭据配置文件，默认为 `~/.local/share/tether/bots.json`。 |
| `TETHER_INITIAL_VIEW` | 指定启动页面，常用值为 `command`、`bot_web`、`plugins`、`settings`。未指定有效页面时，`TETHER_OPEN_BOT_WEB=1` 可直接打开 Bot 网页。 |
| `TETHER_BOT_WEB_URL` | 开发时为首个创建的 Bot 网页指定一次性预览 URL。 |
| `TETHER_WEB_DIAG_OUT` | 指定 Bot 网页结构诊断的输出文件，采样不包含消息正文。 |

实现细节见 [ARCHITECTURE.md](ARCHITECTURE.md)。
