# Tether Plugin Contract v1

> **状态：v1 能力集草案（已记为待办，暂缓开发；开工前需先按 [TODO.md](TODO.md) 复核架构取舍并精简冻结；当前代码库仍运行 M3 原型协议）**

本文规定 Tether 插件的全部能力：清单、权限、界面挂载、双向协议、宿主数据模型、控制能力、声明式 UI、MCP 与 ACP 执行器贡献。v1 一次定全，后续开发插件只消费本文能力，不再为单个插件扩大宿主能力。当前实现范围见 [ARCHITECTURE.md](ARCHITECTURE.md)，迁移旧插件见第 11 节。

## 0. 文档构成与用语

- 契约由本文和两份机器可读 Schema 共同构成：[plugin-manifest-v1.schema.json](schemas/plugin-manifest-v1.schema.json)（`plugin.toml` 解析为 JSON 后的结构）与 [plugin-protocol-v1.schema.json](schemas/plugin-protocol-v1.schema.json)（单帧结构）。Schema 约束字段、类型、枚举和数量上限。语义、权限、引用关系、唯一性、限流及路径有效性以本文为准。
- 「必须」「禁止」为强制要求，「应」为强烈建议，「可」为可选能力。
- 「宿主」指 `tether-app` 与 `tether-plugins` 组成的插件宿主，「内核」指 `tether-core`，「大脑侧」指 `tether-brains`。

## 1. 原则、能力全景与冻结规则

### 1.1 设计原则

1. **进程隔离**。插件是独立子进程，经 `stdin/stdout` NDJSON 与宿主通信，可用任意语言编写。崩溃、卡死、重载只影响该插件，不影响主程序、其他插件和正在运行的 CLI 会话。
2. **宿主统绘**。插件只提交声明式数据，宿主用 GPUI 按 Tether 原生风格绘制。插件界面通道禁止 WebKit、ExtensionKit、自由原生绘制和注入宿主界面代码。
3. **能力按领域开放**。能力围绕 Tether 自身的领域对象（工作区、执行器、账号额度、会话、事件、大脑）以统一的读、订阅、驱动方式开放，不针对某个插件的需求定制。
4. **诚实数据**。用量、额度、上下文等数据只来自执行器上报，宿主只做单位归一化，不估算、不补造。执行器未上报的字段省略，插件应显示「未提供」。
5. **极简授权**。权限在清单中一次性声明，用户启用插件即视为授予。运行期没有逐条审批弹窗。可能打扰用户或改变用户视野的操作必须由用户手势触发（第 3.5 节）。

### 1.2 能力全景

| 面 | v1 开放能力 | 章节 |
| --- | --- | --- |
| 数据 | 应用状态、工作区、执行器及能力、执行器账号的套餐／额度、会话元数据与用量、会话事件流（实时与分页历史）、大脑状态与工具调用审计 | 5 |
| 控制 | 发起／续聊／插话／排队／取消会话，重命名与标记已读，刷新账号额度与执行器探测 | 5.11、6.1 |
| 交互效果 | Toast、原生通知（可点击）、剪贴板、导航、外跳浏览器／编辑器／终端／Finder、关闭浮卡、写输入框草稿、模态表单、文件选择 | 6.2–6.4 |
| 界面 | 左栏入口、顶栏按钮、输入框下方状态条、会话列表标签、每轮末尾注释、会话菜单与消息菜单、浮卡、右侧抽屉、中央主视图、设置区块，35 个声明式原语，局部补丁更新 | 3、7 |
| 设置与凭据 | 宿主托管设置表单（含动态工作区／执行器／大脑选择）、清单密钥项、运行时密钥存储 | 2.4、6.5 |
| 集成 | 向大脑与本地执行器会话提供 MCP 工具和资源（含进度、取消、结构化输出），以纯清单方式贡献 ACP 执行器 | 8、9 |
| 生命周期 | 启动或按需激活、可见性事件、私有数据与缓存目录、崩溃自动重启、配额 | 4、10 |

### 1.3 永久不做

| 能力 | 不做的理由与替代 |
| --- | --- |
| 插件网页／原生视图、自定义绘制、注入宿主界面 | 违反路线 1。网页交系统浏览器，丰富展示使用第 7 节原语。 |
| 读取原生 CLI 历史库、CLI 凭据文件、宿主数据库、非本插件 Keychain 条目，读写大脑网页 DOM | 违反架构铁律 1 与凭据边界。会话数据通过第 5 节读取，用量和额度由执行器上报。 |
| 改动主导航结构、会话列表与消息流内容、输入框内部按钮，接管输入框焦点与快捷键，自动发送草稿 | 宿主保护区。插件只能使用第 3.2 节的微位和第 6.4 节的草稿写入。 |
| 命令面板入口、插件注册全局或应用内快捷键 | 宿主不提供命令面板。插件入口限于左栏、顶栏、菜单和状态项。 |
| macOS 菜单栏常驻项（`NSStatusItem`） | 宿主不承担菜单栏职责。常驻信息放在 `composer_footer` 或角标中。 |
| 插件之间直接通信或互相读取状态 | 进程隔离边界。插件需要共享数据时各自从宿主读取。 |
| 插件作为大脑网页提供者、插件实现 `BrainAdapter` | 大脑适配器属于 `tether-brains`。远程控制类插件（如 IM 机器人）可组合 `drive_sessions` 与会话读取权限实现。 |
| 插件修改工作区白名单、执行模式、大脑连接或系统网络代理 | 授权与网络边界只由用户在宿主中修改。插件可通过 `navigate` 打开对应设置页。 |
| 宿主代插件执行任意命令或传入 CLI 参数、环境变量、工作目录 | 执行只走 `AgentRunner`。插件自身作为用户进程可以执行本地程序，但宿主不为此背书。 |
| 插件注册 URL Scheme 或深链回调 | OAuth 一类回调使用本机回环重定向（RFC 8252），由插件自己监听 `127.0.0.1`。 |
| MCP Prompts、Sampling、Elicitation | 大脑与执行器侧不消费这些能力。插件只提供第 8 节的工具与资源。 |
| 逐条审批队列 | 违反架构铁律 3。 |

### 1.4 冻结与兼容规则

- `protocol_version = 1` 冻结的范围为：消息类型、权限、挂载位、清单键、UI 原语、`UiEffect`、查询类型、错误码集合以及字段含义。宿主在 v1 内只做 bug 修复，不增加能力。新增能力只能通过新主版本，宿主届时声明对旧主版本的兼容期。
- **插件 → 宿主**：宿主严格校验。未知字段、重复键、类型不符、违反权限或配额的帧按第 10 节拒绝。
- **宿主 → 插件**：插件必须忽略未知字段，必须忽略未知 `type` 的消息，必须对第 1.5 节列出的开放枚举中的未知值按回退规则处理。这是防御性要求，宿主不得据此在 v1 中增加能力。
- 宿主只在执行器上报能力范围内填充可选字段。插件不得假定可选字段必然出现。
- 清单可声明 `min_host_version`。宿主版本低于该值时拒绝加载，并在插件页显示原因。

### 1.5 开放枚举

| 位置 | 已定义值 | 未知值回退 |
| --- | --- | --- |
| `ToolCallEvent.tool_kind` | `read`、`edit`、`delete`、`move`、`search`、`execute`、`fetch`、`think`、`mcp`、`other` | 按 `other` 处理 |
| `Limit.unit` | `percent`、`tokens`、`requests`、`credits`、`usd`、`messages` | 只显示数值与原文单位 |
| `NoticeEvent.code`、`FailedEvent.code` | 由执行器适配层产生的诊断码，见第 5.8 节 | 只显示 `message` |
| `Error.code`（`mcp_tool_result` 与 `mcp_resource_result` 中） | 插件自定义 | 宿主原样转给 MCP 调用方 |

其余枚举均为封闭枚举。

## 2. 插件发现、进程环境与清单

### 2.1 扫描和启动

宿主按下列优先级扫描各根目录的一层子目录，每个候选入口为 `<根目录>/<插件目录>/plugin.toml`。

1. `~/.config/tether/plugins/`
2. 宿主启动工作目录下的 `plugins/`
3. macOS 应用包内的 `Contents/Resources/plugins/`

非空的 `TETHER_PLUGINS_DIR` 指定唯一扫描根目录，覆盖以上三处。不存在的根目录或清单直接跳过，读取失败或无效清单记录诊断。同一根目录按清单路径排序。同一 `id` 保留首个有效清单，记录被覆盖的候选。插件目录名应与 `id` 一致，覆盖判断以清单为准。

```text
plugins/
└── usage-panel/
    ├── plugin.toml
    └── main.py       # entry 引用的启动文件
```

`entry` 采用 shell 风格的引号与转义拆分为程序及参数，再直接启动程序。宿主不执行 shell 拼接、管道、重定向、变量或波浪号展开。裸程序名通过 `PATH` 查找，带相对路径的程序名以插件目录为基准，绝对路径直接使用。省略 `entry` 的插件为**纯声明插件**，不启动子进程，只能贡献 `[[runners]]`（第 9 节）。

### 2.2 激活

- `activation = "startup"`（默认）：宿主启动、插件启用或重载后立即启动子进程。
- `activation = "on_demand"`：宿主在下列任一触发发生时才启动子进程：用户点击其左栏入口、顶栏按钮、会话菜单或消息菜单项，打开其设置区块，或其 `right_panel` / `main_view` 变为可见。触发动作在 `init` 之后作为首条 `action` 或 `slot_state` 送达。按需插件启动后持续运行，直到停用、重载或宿主退出。
- 声明了 `serve_mcp`、`session_tags`、`turn_annotations` 或 `composer_footer` 的插件必须使用 `startup`，否则清单无效。

### 2.3 进程环境

- 工作目录为清单所在目录。插件进程位于独立进程组，由宿主统一回收。
- 宿主按 `id` 准备两个可写目录，并在 `init` 中下发绝对路径：
  - `data_dir`：持久数据，例如 `~/.local/share/tether/plugin-data/<id>/`。停用、重载、升级均保留。
  - `cache_dir`：可再生缓存，例如 `~/.cache/tether/plugin-cache/<id>/`。用户可在插件页清除。

  目录创建失败时插件启动失败并记录诊断。插件禁止在宿主数据库中保存私有状态。
- 宿主设置的环境变量：`TETHER_PLUGIN_ID`、`TETHER_PLUGIN_DATA_DIR`、`TETHER_PLUGIN_CACHE_DIR`、`TETHER_PROTOCOL_VERSION=1`、`TETHER_HOST_VERSION`、`LANG`（按宿主界面语言）。代理变量与内核启动 CLI 时使用的相同（宿主启动时继承的系统代理，`NO_PROXY` 含本机回环）。宿主移除其余以 `TETHER_` 开头的变量，以及宿主自己注入的任何凭据变量。
- 插件进程以当前用户的系统权限运行。权限表只约束通过宿主取得的数据和执行的操作（第 10 节）。

### 2.4 `plugin.toml`

点号表示 TOML 嵌套层级。清单必须为 UTF-8。未知键、类型不符、重复槽位或权限、未支持的版本、关联目标缺失或违反本节约束均使清单无效。

#### 顶层键

| 键 | 类型与规则 |
| --- | --- |
| `id` | 必填，完整匹配 `[a-zA-Z0-9_-]+`，长度 1–64，区分大小写。发现、持久化、Keychain、MCP 命名空间与执行器命名空间共用此 ID。 |
| `name` | 必填，去除首尾空白后非空，最长 64 字符，用于宿主显示。 |
| `version` | 必填非空白字符串，由插件自行管理。 |
| `protocol_version` | 必填 TOML 整数，固定为 `1`。 |
| `entry` | 可选。拆分后必须含非空白的程序名，程序及参数均不得含 NUL。省略时为纯声明插件：`slots` 必须为 `[]`，不得声明 `entries`、`menus`、`permissions`、`settings`、`mcp`、`popover_size`、`activation`，且必须声明至少一个 `[[runners]]`。 |
| `description` | 可选字符串，最长 280 字符，显示于插件页。 |
| `author` | 可选非空白字符串。 |
| `homepage` | 可选，绝对 `http(s)` URL，插件页以外跳链接展示。 |
| `icon` | 可选内置图标名（第 7.4 节），用于插件页、抽屉 Tab 和设置区块标题。省略时用 `blocks`。 |
| `min_host_version` | 可选 `MAJOR.MINOR.PATCH` 字符串。 |
| `activation` | 可选，`"startup"` 或 `"on_demand"`，默认 `"startup"`，约束见第 2.2 节。 |
| `slots` | 必填数组，取值 `"popover"`、`"right_panel"`、`"main_view"`、`"settings_section"`，可为 `[]`。声明 `popover` 必须至少有一个 `mode = "popover"` 的顶栏按钮。声明 `main_view` 必须有指向它的左栏入口。 |
| `popover_size` | 可选，`"sm"`（280px）、`"md"`（360px）或 `"lg"`（480px），默认 `"md"`。仅在声明 `popover` 时允许。 |
| `permissions` | 可选字符串数组，默认 `[]`，取值见第 2.5 节。 |
| `entries` | 可选表，见下文。 |
| `menus` | 可选表，见下文。 |
| `settings` | 可选表数组（`[[settings]]`），最多 32 项，见下文。 |
| `mcp` | 可选表。声明 `serve_mcp` 时必填，否则禁止。 |
| `runners` | 可选表数组（`[[runners]]`），最多 4 项，见第 9 节。 |

#### `[entries]`

所有入口由宿主统一绘制，`label` 用于提示与无障碍名称。

| 键 | 类型与规则 |
| --- | --- |
| `entries.rail` | 可选表，最多一个。必填 `icon`、`label`、`target`（`"main_view"` 或 `"right_panel"`，且必须在 `slots` 中）。 |
| `entries.header_actions` | 可选表数组，最多 2 项，声明顺序即按钮顺序。每项必填 `id`、`icon`、`label`、`mode`（`"action"` 或 `"popover"`）。`"popover"` 需要声明 `popover` 槽位，同一插件的浮卡按钮共用其 `popover` 槽位。 |
| `entries.composer_footer` | 可选布尔值，默认 `false`。为 `true` 才允许 `set_status_items`。 |
| `entries.session_tags` | 可选布尔值，默认 `false`。为 `true` 才允许 `set_session_tags`，且必须声明 `read_sessions`。 |
| `entries.turn_annotations` | 可选布尔值，默认 `false`。为 `true` 才允许 `set_turn_annotations`，且必须声明 `read_sessions`。 |

#### `[menus]`

| 键 | 类型与规则 |
| --- | --- |
| `menus.session` | 可选表数组，最多 3 项。每项必填 `id`、`label`，可选 `icon`。出现在会话列表的右键菜单和会话顶栏的「更多」菜单中，宿主按插件分组。 |
| `menus.message` | 可选表数组，最多 3 项。每项必填 `id`、`label`，可选 `icon`、`requires_selection`（布尔值，默认 `false`，为 `true` 时仅在消息内有文本选区时显示）。出现在消息的右键菜单中。 |

一个清单内，所有 `entries.header_actions[].id`、`menus.session[].id`、`menus.message[].id` 必须互不相同，完整匹配 `[a-zA-Z0-9_-]+`。这些 ID 即对应的 `action_id`。

#### `[[settings]]`

宿主在「设置 → 插件设置 → <插件名>」按声明顺序渲染托管表单，无需声明 `settings_section` 槽位。字段规格 `FieldSpec` 与第 6.3 节的对话框字段共用。

| 字段 | 类型与规则 |
| --- | --- |
| `key` | 必填，完整匹配 `[a-zA-Z0-9_-]+`，同插件内唯一，区分大小写。 |
| `label` | 必填非空白字符串。 |
| `kind` | 必填：`text`（单行文本）、`textarea`（多行文本）、`number`、`boolean`、`select`（单选）、`multi_select`（多选）、`path`（本地路径）、`workspace`（已授权工作区）、`runner`（已探测执行器）、`brain`（已配置大脑）。后三种的选项由宿主实时提供，值为对应 ID，插件无需声明读取权限。 |
| `description` | 可选字符串，辅助说明。 |
| `group` | 可选非空白字符串。相同 `group` 的连续项由宿主归入同一小节。 |
| `secret` | 可选布尔值，默认 `false`，仅 `kind = "text"` 可为 `true`。宿主以密码框渲染，按 `plugin:<plugin_id>:<key>` 存入 macOS Keychain，只显示「已配置」与「清除」，不回显原值。 |
| `required` | 可选布尔值，默认 `false`。保存时校验存在有效值，字符串必须非空白，`multi_select` 至少一项。`false` 与 `0` 视为有效值。 |
| `default` | 可选。`text`、`textarea`、`path`、`select` 为字符串，`number` 为有限数值，`boolean` 为布尔值，`multi_select` 为字符串数组。`select`／`multi_select` 的默认值必须取自 `options`。`secret = true` 与动态选择类型（`workspace`、`runner`、`brain`）禁止声明 `default`。 |
| `options` | `select`、`multi_select` 必填，其他类型禁止。非空 `{ value, label }` 数组，`value` 唯一且非空白，最多 64 项。 |
| `placeholder` | 可选，适用于 `text`、`textarea`、`number`、`path`、`select`、`workspace`、`runner`、`brain`。 |
| `min`、`max`、`step` | 可选有限数值，仅 `number`。`min ≤ max`，`step > 0`。宿主保存时校验。 |
| `path_kind` | 可选，`"file"` 或 `"directory"`，默认 `"file"`，仅 `path`。宿主用系统选择面板采集。 |

已保存的值在停用、重载、宿主重启后保留。「清除」独立于保存，删除对应已保存值：普通项回到默认值（如有），密钥项删除 Keychain 条目。

#### `[mcp]`

| 键 | 类型与规则 |
| --- | --- |
| `mcp.targets` | 必填非空数组，取值 `"brains"`（全部已连接的大脑）和 `"runners"`（支持 MCP 注入的本地执行器会话），不得重复。用户可在插件页逐项关闭，关闭后宿主不再向该目标暴露本插件的工具与资源。 |

### 2.5 权限

| 权限 | 授予的协议能力 |
| --- | --- |
| `read_workspaces` | `Workspace` 资源与 `App.active_workspace_id`。 |
| `read_runners` | `Runner` 资源（含模型、思考档位、能力标记）。 |
| `read_accounts` | `Account` 资源（执行器账号的套餐、额度窗口、余额），`refresh` 中的账号目标。 |
| `read_sessions` | `Session` 资源（元数据与最新用量）、`App.active_session_id`、`list_usage` 查询。 |
| `read_session_content` | 全部会话事件的实时推送与 `list_session_events` 查询，消息菜单载荷中的选中文本。必须同时声明 `read_sessions`。 |
| `read_brains` | `Brain` 资源与 `brain_activity` 推送。 |
| `drive_sessions` | `start_session`、`send_message`、`cancel_session`、`update_session`，以及本插件所发起请求的会话事件推送（不需要 `read_session_content`）。 |
| `ui_effects` | `ui_effect`、`show_dialog`、`pick_path`（不含 `compose_draft`）。 |
| `compose_draft` | `ui_effect` 中的 `compose_draft`。 |
| `serve_mcp` | 第 8 节的 MCP 工具与资源注册及调用。 |
| `store_secrets` | 第 6.5 节的运行时密钥存储。 |

以下能力无需声明权限：`render`、`render_patch`、`set_badge`、已在 `entries` 中启用的微位消息、`query` 中的 `get_app`、`log`，以及接收 `settings_updated`、`action`、`slot_state`。宿主在插件页列出该插件声明的全部权限、入口、执行器贡献和 MCP 目标。

### 2.6 完整清单示例

```toml
id = "usage-panel"
name = "用量面板"
version = "1.0.0"
entry = "python3 main.py"
protocol_version = 1
description = "显示当前会话的上下文占用、缓存命中率和执行器套餐额度。"
icon = "gauge"
slots = ["popover", "right_panel"]
popover_size = "md"
permissions = ["read_runners", "read_accounts", "read_sessions", "ui_effects"]

[entries]
composer_footer = true
session_tags = true
turn_annotations = true

[entries.rail]
icon = "gauge"
label = "用量"
target = "right_panel"

[[entries.header_actions]]
id = "usage_summary"
icon = "chart_pie"
label = "用量摘要"
mode = "popover"

[[menus.session]]
id = "export_usage"
label = "导出本会话用量"
icon = "download"

[[settings]]
key = "warn_context_percent"
label = "上下文告警阈值（%）"
kind = "number"
default = 80
min = 1
max = 100
step = 1

[[settings]]
key = "default_runner"
label = "默认显示的执行器"
kind = "runner"
```

## 3. 界面挂载区

### 3.1 布局

```text
+------------+-------------------+--------------------------------------------------+---------------+
| 左导航栏   | 会话列表          | 指挥台会话顶栏（CHROME_TOP = 40px）              | 右侧抽屉 Tab  |
|            |                   | [header_actions] [更多▾ session 菜单] [终端打开] |               |
| rail_entry | 会话标题 [tags]   | ------------------------------------------------ | right_panel   |
| 32×32 图标 | 右键：session 菜单| 消息流（宿主管理）               +-------------+ | 默认收起      |
|            |                   |   消息右键：message 菜单         | popover     | |               |
|            |                   |   每轮末尾：[turn_annotations]   | 锚定顶栏按钮| |               |
|            |                   |                                  +-------------+ |               |
|            |                   | ------------------------------------------------ |               |
|            |                   | 输入框内部：宿主管理，无插件按钮                 |               |
| [设置]     |                   | composer_footer（输入框正下方）                  |               |
+------------+-------------------+--------------------------------------------------+---------------+
                                 中央区也可切换为 main_view（与指挥台／大脑网页平级）
                                 设置页底部为「插件设置」；模态对话框居中覆盖整个窗口
```

### 3.2 宿主统绘微位

微位只接收 `StatusItem` 或清单声明的菜单项，禁止传入 `UiNode`。

`StatusItem = { id, label, icon?, tone?, tooltip?, action_id?, payload? }`。`id` 在所在数组内唯一，`label` 非空白且最长 48 字符，`tooltip` 最长 200 字符。`tone` 取 `Tone`，默认 `default`。有 `action_id` 时可点击并发送 `action`，仅此时可声明 `payload`。

| 微位 | 规格与交互 |
| --- | --- |
| `rail_entry` | 最左栏 `32×32` 图标按钮，可用 `set_badge` 显示红点或数字角标。点击进入该插件的 `main_view`，或展开抽屉并选中其 `right_panel` Tab。 |
| `header_actions` | 指挥台顶栏右侧，紧邻宿主按钮左侧，每插件最多 2 个。`action` 按钮点击时发送 `action`。`popover` 按钮由宿主控制显隐，打开时高亮并发送一次 `action`，关闭时清除高亮。可用 `set_badge` 显示角标。 |
| `composer_footer` | 输入框正下方单行细条。`set_status_items` 整体替换该插件的状态项，每插件最多 4 项。宿主按插件启用顺序拼接为单行胶囊，超宽省略，无有效项时高度为 `0px`。 |
| `session_tags` | 会话列表中标题之后的小胶囊。`set_session_tags` 整体替换该插件的全部标签，每个会话每插件最多 1 个。宿主每个会话最多显示 2 个插件标签，超出的折叠为 `+N`，用户可在插件页隐藏某插件的标签。 |
| `turn_annotations` | 消息流中每轮回复末尾的元信息行，与宿主自身的耗时等信息同行。`set_turn_annotations` 替换指定轮次上该插件的注释，每轮每插件最多 3 项。只在内存中保存，插件重启后清空，由插件重新下发。 |
| `session_menu` | 清单 `menus.session` 声明的菜单项。点击发送 `action`，载荷为 `{ "session_id": string }`。 |
| `message_menu` | 清单 `menus.message` 声明的菜单项。点击发送 `action`，载荷为 `{ "session_id": string, "request_id": string \| null, "role": "user" \| "assistant", "selected_text": string \| null }`。只有声明了 `read_session_content` 时 `selected_text` 才可能非空，最长 65,536 字符，超出部分截断。 |

### 3.3 展示区

| 展示区 | 位置与打开方式 |
| --- | --- |
| `popover` | 指挥台右上角，锚定 `mode = "popover"` 的顶栏按钮。宽度由 `popover_size` 决定，圆角加阴影，高度受窗口限制，超出时内部滚动。点击外部、按 `Esc`、再次点击同一按钮、切换视图或插件发送 `dismiss_popover` 均会关闭。 |
| `right_panel` | 窗口右侧伴随抽屉，默认收起。宿主的抽屉入口、指向它的左栏按钮或 `navigate` 可展开。多个插件由抽屉顶部 Tab 单选切换，宿主记忆宽度。 |
| `main_view` | 中央宽屏主视图，与指挥台和大脑网页平级，通过左栏入口或 `navigate` 进入，共用 `CHROME_TOP = 40px` 的宿主顶栏。 |
| `settings_section` | 「设置 → 插件设置 → <插件名>」中托管表单下方的自定义区域，用于诊断信息与操作按钮。 |
| 模态对话框 | 由 `show_dialog` 打开，宿主居中绘制并覆盖全窗口，内容仅限字段表单（第 6.3 节）。全窗口同一时刻最多一个。 |

### 3.4 互斥、显隐与快照

- `popover` 与 `right_panel` 严格互斥：打开浮卡前收起抽屉，打开抽屉前关闭浮卡。全窗口同一时刻最多一个浮卡。
- 浮卡和模态对话框打开时必须登记在 `open_overlays`，关闭、切换视图、插件停用和退出时清除登记。宿主据此让消息中的交互式 HTML `WKWebView` 让位，防止原生视图遮挡。
- 进入「大脑网页」时关闭浮卡并收起抽屉，大脑网页可见期间二者保持关闭。
- 槽位可见性每次变化时，宿主向所属插件发送 `slot_state`。插件启动时所有槽位视为不可见。插件应在不可见时降低刷新频率。
- `render` 整体替换槽位快照，隐藏时也可更新。未收到快照时显示空内容，用 `{"kind":"column","children":[]}` 清空。`render_patch` 按 `key` 替换快照中的单个节点（第 7.1 节）。
- 插件重载或退出时，宿主清除该进程的全部快照、角标、状态项、会话标签、轮次注释、MCP 注册，并直接关闭其打开的对话框与路径选择面板，不再回复。

### 3.5 用户手势

- 宿主发送的每条 `action` 都携带一个 `gesture_id`，表示一次真实的用户交互。`gesture_id` 自签发起 `10s` 内有效，可在有效期内被同一插件多次使用，插件重启后全部失效。
- 下列操作必须携带有效的 `gesture_id`：`navigate`、`open_external_url`、`open_external_editor`、`open_in_terminal`、`reveal_in_finder`、`compose_draft`、`show_dialog`、`pick_path`。缺失、过期或不属于本插件的 `gesture_id` 按权限不足处理。
- 由 MCP 调用、定时器或会话事件触发的逻辑没有手势，只能使用 Toast、通知、角标与微位提示用户。用户点击通知或 Toast 上的按钮后，插件会收到带新 `gesture_id` 的 `action`，可据此继续上表中的操作。

## 4. 双向 NDJSON 协议

### 4.1 帧、生命周期与记法

- 每帧为一个 UTF-8 JSON 对象，单独成行，以 LF（`\n`）结尾，无 BOM。接收方也接受 CRLF。单行最多 `1,048,576` 字节（含行尾），双向适用。插件应在每帧后刷新 `stdout`，并持续读取 `stdin`。`stdout` 只承载协议帧，诊断写 `log` 或 `stderr`。双方必须完整、顺序写入帧，禁止并行任务交错写入。
- 宿主启动插件后先发送一次 `init`。插件核对 `protocol_version` 后才可输出协议帧，版本不符时写 `stderr` 并退出。收到 `shutdown` 或读到 EOF 后，插件停止接收新工作，结束本地任务并退出。EOF 前没有行尾的残帧丢弃。重启后插件必须重新发送所需的视图、角标、状态项、标签、注释和 MCP 注册。
- 表中 `?` 表示可省略，`T[]` 表示数组，`JSON` 表示任意 JSON 值，`A | B` 表示其一。`type` 为消息判别字段。未标记为可省略的字段必须出现。只有显式允许 `null` 的字段及任意 JSON 值可取 `null`。时间一律为 Unix 毫秒整数，字段名以 `_ms` 结尾。
- `Identifier` 指含至少一个非空白字符、最长 256 字符的字符串。

### 4.2 Host → Plugin（13 条）

| `type` | 其余字段 | 发送条件与含义 |
| --- | --- | --- |
| `init` | `protocol_version: 1`，`plugin_id`，`host: { version }`，`data_dir`，`cache_dir`，`app: App`，`snapshot: Snapshot`，`settings: Settings` | 首帧。`Snapshot` 依权限包含 `workspaces?`、`runners?`、`accounts?`、`brains?` 四个数组，未授权的键省略。会话不在快照中，按需用 `query` 获取。 |
| `app_changed` | `app: App` | `App` 任一可见字段变化时发送完整新值。 |
| `resource_changed` | `resource`，`op: "upsert" \| "remove"`，`id`，`value?` | `resource` 取 `workspace`、`runner`、`account`、`session`、`brain`，仅在拥有对应读取权限时发送。`upsert` 必须带完整的 `value`，`remove` 不带。同一会话的 `upsert` 最多每 `500ms` 合并发送一次，流式增量本身不触发会话 `upsert`。 |
| `session_event` | `event: SessionEvent` | 拥有 `read_session_content` 时推送全部会话事件。只有 `drive_sessions` 时，只推送 `request_id` 属于本插件所发起请求的事件。 |
| `brain_activity` | `activity: BrainActivity` | 仅 `read_brains`，见第 5.9 节。 |
| `settings_updated` | `settings: Settings` | 插件声明了设置项，且用户成功保存或清除设置后发送完整新快照。 |
| `action` | `action_id`，`payload: JSON`，`gesture_id`，`source`，`slot?` | 用户与本插件的控件或入口交互后发送，见第 4.6 节。 |
| `slot_state` | `slot: Slot`，`visible: boolean` | 已声明槽位的可见性变化。 |
| `request_result` | `request_key`，`ok: boolean`，`data?: JSON`，`error?: Error` | 对带 `request_key` 请求的唯一回复。`ok: true` 必须带 `data`，`ok: false` 必须带 `error`，两者互斥。 |
| `mcp_tool_call` | `call_id`，`caller: McpCaller`，`tool_name`，`arguments: object`，`progress_supported: boolean` | 仅 `serve_mcp`，见第 8 节。 |
| `mcp_tool_cancel` | `call_id`，`reason: "caller_cancelled" \| "timeout" \| "shutdown"` | 调用方取消或宿主超时。插件应停止该调用，之后的结果被丢弃。 |
| `mcp_resource_read` | `call_id`，`caller: McpCaller`，`uri` | 仅 `serve_mcp`，读取本插件注册的资源。 |
| `shutdown` | `reason: "disable" \| "reload" \| "exit"` | 宿主请求插件终止，发送后结束写入。 |

### 4.3 Plugin → Host（22 条）

| `type` | 其余字段 | 权限与效果 |
| --- | --- | --- |
| `render` | `slot: Slot`，`root: UiNode` | `slot` 必须已声明，整体替换快照。 |
| `render_patch` | `slot: Slot`，`key`，`node: UiNode` | 按 `key` 替换当前快照中的节点，`node.key` 必须等于 `key`，见第 7.1 节。 |
| `set_badge` | `target: "rail" \| "header"`，`action_id?`，`dot?: boolean`，`count?: integer` | `rail` 需要声明 `entries.rail`，不得带 `action_id`。`header` 必须带已声明的顶栏入口 ID。`dot` 默认 `false`，`count` 默认 `0`，取值 `0`–`9,007,199,254,740,991`，两者不得同时启用，均未启用时清除角标。 |
| `set_status_items` | `items: StatusItem[]` | 需要 `entries.composer_footer = true`，最多 4 项。 |
| `set_session_tags` | `tags: { session_id, item: StatusItem }[]` | 需要 `entries.session_tags = true`，整体替换，`session_id` 不重复，最多 1,000 项。不存在的会话忽略。 |
| `set_turn_annotations` | `session_id`，`request_id`，`items: StatusItem[]` | 需要 `entries.turn_annotations = true`，替换该轮注释，最多 3 项，`[]` 清除。宿主每插件最多保留 2,000 个轮次，超出时淘汰最旧的。 |
| `query` | `request_key`，`query: Query` | 见第 5.10 节，按查询类型校验权限。 |
| `refresh` | `request_key?`，`target: RefreshTarget` | 见第 5.11 节。 |
| `start_session` | `request_key?`，`workspace_id`，`runner_id`，`prompt`，`images?`，`model?`，`thinking_level?`，`title?` | 需要 `drive_sessions`，见第 6.1 节。 |
| `send_message` | `request_key?`，`session_id`，`prompt`，`images?`，`when_busy?` | 需要 `drive_sessions`。 |
| `cancel_session` | `request_key?`，`session_id` | 需要 `drive_sessions`。 |
| `update_session` | `request_key?`，`session_id`，`title?`，`unread?` | 需要 `drive_sessions`，至少带一个可选字段。 |
| `ui_effect` | `request_key?`，`effect: UiEffect` | 需要 `ui_effects`（`compose_draft` 需要 `compose_draft`），见第 6.2 节。 |
| `show_dialog` | `request_key`，`gesture_id`，`dialog: Dialog` | 需要 `ui_effects`，见第 6.3 节。 |
| `pick_path` | `request_key`，`gesture_id`，`path_kind: "file" \| "directory"`，`multiple?`，`extensions?`，`default_path?` | 需要 `ui_effects`，见第 6.3 节。 |
| `secret` | `request_key`，`op: "get" \| "set" \| "delete" \| "list"`，`key?`，`value?` | 需要 `store_secrets`，见第 6.5 节。 |
| `register_mcp_tools` | `tools: Tool[]` | 需要 `serve_mcp`，整体替换工具注册。 |
| `register_mcp_resources` | `resources: Resource[]` | 需要 `serve_mcp`，整体替换资源注册。 |
| `mcp_tool_progress` | `call_id`，`progress: number`，`total?: number`，`message?` | 需要 `serve_mcp`，仅针对本进程未结束的调用。 |
| `mcp_tool_result` | `call_id`，`ok: boolean`，`content?: McpContent[]`，`structured_content?: object`，`error?: Error` | 需要 `serve_mcp`。`ok: true` 必须带 `content`（可为 `[]`），`ok: false` 必须带 `error`。 |
| `mcp_resource_result` | `call_id`，`ok: boolean`，`contents?: McpResourceContents[]`，`error?: Error` | 需要 `serve_mcp`。`ok: true` 必须带 `contents`。 |
| `log` | `level: "debug" \| "info" \| "warning" \| "error"`，`message` | 写入所属插件的诊断日志，`message` 最长 16,384 字符。 |

### 4.4 请求、回复与错误

- `request_key` 由插件生成，在同一进程的未完成请求中唯一，仅用于关联回复。重复的在途键：新请求丢弃并记日志，原请求继续。进程退出后，未完成的回复不重放。
- 带键且通过 Schema 校验的请求恰好收到一条 `request_result`，包括权限不足、手势无效、限流和业务失败。未带键的请求失败时只记插件日志。无法通过 Schema 校验的帧不产生回复（第 10 节）。
- 回复顺序不保证与请求顺序一致。插件不得依赖 `request_result` 与相关 `session_event`、`resource_changed` 的到达先后。
- `Error = { code, message, retry_after_ms? }`。`message` 为非空白诊断文本，供展示，程序分支使用 `code`。`request_result.error.code` 为封闭枚举：

| `code` | 含义 |
| --- | --- |
| `invalid_request` | 参数无效、引用的模型或档位不属于该执行器、字段组合不合法。 |
| `permission_denied` | 未声明所需权限、入口未启用、`gesture_id` 缺失或过期。 |
| `not_found` | 工作区、会话、执行器、密钥键等不存在。 |
| `unavailable` | 执行器不可用、大脑未连接、宿主暂时无法服务。 |
| `unsupported` | 执行器缺少所需能力（如插话、图片、只读模式）。 |
| `busy` | 会话已有运行中的请求且 `when_busy = "reject"`，或已有其他模态对话框。 |
| `rate_limited` | 超出第 4.5 节配额，`retry_after_ms` 给出建议等待时间。 |
| `timeout` | 宿主在规定时间内未完成请求。 |
| `internal_error` | 宿主或内核内部失败。 |

### 4.5 配额

配额按插件进程计算。超额时，带键请求回 `rate_limited`，其他消息丢弃并记日志。合并类消息不报错，只保留最后一个值。

| 对象 | 配额 |
| --- | --- |
| `render`、`render_patch`、`set_badge` 及各微位消息 | 按目标合并，宿主每个目标最多每秒绘制 30 次，只取最新值。 |
| UI 树 | 单个快照最多 5,000 个节点，嵌套深度不超过 32。`chart` 每个系列最多 1,000 点，最多 8 个系列。`table` 最多 2,000 行。`log_list` 最多 5,000 条。 |
| `toast` | 每 10 秒最多 3 条。 |
| `notify` | 每 5 秒最多 1 条，每小时最多 30 条。用户可在插件页静音某个插件。 |
| `query` | 同时在途最多 8 个。 |
| `refresh` | 账号目标：同一执行器在所有插件间至少间隔 60 秒，未到间隔时返回 `ok: true`，带当前值和 `refreshed: false`。执行器目标：至少间隔 30 秒。 |
| `start_session`、`send_message` | 合计每分钟最多 10 次。 |
| `show_dialog`、`pick_path` | 全窗口同一时刻最多一个，否则回 `busy`。 |
| `secret` | 每插件最多 64 个键，单值最多 16 KiB。 |
| MCP | 工具最多 64 个，资源最多 256 个，同时在途调用最多 16 个，超出时宿主向调用方返回工具错误。 |

### 4.6 `action`

| `source` | 触发与载荷 |
| --- | --- |
| `slot` | 槽位内的控件交互，带 `slot` 字段。载荷按第 7 节各原语规则生成。 |
| `header_action` | 顶栏按钮，`action_id` 为清单 `id`，载荷为 `null`。浮卡按钮在打开时发送一次。 |
| `status_item` | 输入框下方的状态项，载荷为其 `payload`，省略时为 `null`。 |
| `session_tag` | 会话标签，载荷为其 `payload`，省略时为 `null`。 |
| `turn_annotation` | 轮次注释，载荷为其 `payload`，省略时为 `null`。 |
| `session_menu`、`message_menu` | 清单菜单项，载荷见第 3.2 节。 |
| `notification`、`toast` | 用户点击通知或 Toast 上的按钮，载荷为效果中声明的 `payload`，省略时为 `null`。 |

`action_id` 由插件自定，按插件路由。按需激活的插件被某个交互唤起时，该 `action` 作为 `init` 后的首条消息送达。

## 5. 宿主数据模型

### 5.1 资源总览

| 资源 | 主键 | 读取权限 | 初始获取 | 变化推送 |
| --- | --- | --- | --- | --- |
| `App` | 单例 | 无（部分字段依权限） | `init.app` | `app_changed` |
| `Workspace` | `id` | `read_workspaces` | `init.snapshot.workspaces` | `resource_changed` |
| `Runner` | `id` | `read_runners` | `init.snapshot.runners` | `resource_changed` |
| `Account` | `runner_id` | `read_accounts` | `init.snapshot.accounts` | `resource_changed` |
| `Session` | `id` | `read_sessions` | `query`（`list_sessions`、`get_session`） | `resource_changed` |
| `SessionEvent` | `sequence` | `read_session_content`（或 `drive_sessions` 限本插件请求） | `query`（`list_session_events`） | `session_event` |
| `Brain` | `brain_id` | `read_brains` | `init.snapshot.brains` | `resource_changed` |
| `BrainActivity` | 无 | `read_brains` | 无历史 | `brain_activity` |

全部数据来自 Tether 自己的 SQLite 与内存状态，不读取原生 CLI 历史。

### 5.2 `App`

| 字段 | 结构 |
| --- | --- |
| `theme` | `"light" \| "dark"`。 |
| `locale` | BCP 47 语言标签，如 `"zh-CN"`。 |
| `focused` | 布尔值，宿主窗口是否为前台焦点窗口。 |
| `active_view` | `"commander" \| "brain_web" \| "plugins" \| "plugin_view" \| "settings"`。`plugins` 指宿主内置「插件」页，`plugin_view` 指任一插件的 `main_view`。 |
| `active_workspace_id` | `string \| null`，仅 `read_workspaces`，否则省略。 |
| `active_session_id` | `string \| null`，仅 `read_sessions`，否则省略。 |

`null` 表示当前没有选中项，省略表示未授权。

### 5.3 `Workspace`

`{ id, name, path, access_mode: "read_only" | "auto_execute", default_runner: string | null }`。`path` 为授权的绝对本地路径。

### 5.4 `Runner`

| 字段 | 结构 |
| --- | --- |
| `id`、`display_name` | 执行器 ID 与显示名。插件贡献的执行器 ID 为 `<plugin_id>.<local_id>`（第 9 节）。 |
| `source` | `{ "type": "builtin" }` 或 `{ "type": "plugin", "plugin_id": string }`。 |
| `available` | 布尔值。`false` 时可带 `unavailable_reason: string`。 |
| `version` | 可选字符串，CLI 自报的版本。 |
| `detected_models` | 字符串数组。`default_model?` 为其一。 |
| `thinking_levels`、`model_thinking_levels`、`default_thinking_level?` | 档位数组、按模型的档位映射、默认档位。优先使用 `model_thinking_levels[model]`，键不存在时使用 `thinking_levels`，显式空数组表示该模型无可选档位。 |
| `capabilities` | `RunnerCapabilities`，各项均为必填布尔值：`images`（可附图片）、`steer`（运行中插话）、`read_only`（能强制只读）、`terminal_takeover`（可在系统终端接管）、`usage`（上报 token 用量）、`context_usage`（上报上下文占用）、`account_limits`（上报账号额度）、`mcp_injection`（可注入插件的 MCP 工具）。 |

模型与档位为执行器提供的原样字符串，插件按原样传递。

### 5.5 `Account`

`Account` 描述某个执行器当前登录账号的套餐与额度，主键为 `runner_id`。

| 字段 | 结构 |
| --- | --- |
| `runner_id` | 执行器 ID。 |
| `state` | `"ok"`（有数据）、`"signed_out"`（CLI 未登录）、`"unsupported"`（执行器不提供账号数据）、`"error"`（读取失败）、`"unknown"`（尚未获取）。 |
| `plan` | 可选 `{ id: string, label: string }`。`id` 为执行器原文（如 Codex 的 `planType`），`label` 为宿主显示名。 |
| `limits` | `Limit[]`，可为空。 |
| `credits` | 可选 `{ balance?: number, unlimited: boolean, unit?: string }`。 |
| `updated_at_ms` | `integer \| null`，最近一次成功获取的时间。 |
| `message` | 可选，`error` 或 `signed_out` 时的诊断文本，不含凭据。 |

`Limit = { id, label, used_percent?, used?, limit?, unit?, window_minutes?, resets_at_ms?, reached: boolean }`。`used_percent` 取 `0`–`100`。`used`、`limit` 为非负数值，`unit` 为开放枚举（第 1.5 节）。`window_minutes` 为额度窗口长度，`resets_at_ms` 为下次重置时间。`reached` 表示已触顶。

宿主不保存账号凭据的任何部分，也不向插件提供账号邮箱、组织 ID 等身份信息。

### 5.6 `Session`

| 字段 | 结构 |
| --- | --- |
| `id`、`title` | 会话 ID 与标题。 |
| `workspace_id`、`runner_id` | 所属工作区与执行器。 |
| `model`、`thinking_level` | `string \| null`，会话当前生效的配置。 |
| `origin` | `Origin`：`{ "type": "local" }`、`{ "type": "brain", "brain_id": string }` 或 `{ "type": "plugin", "plugin_id": string }`。 |
| `has_brain_prompt` | 布尔值，历史中存在大脑发送的指令。 |
| `status` | `"idle" \| "running" \| "completed" \| "failed" \| "cancelled"`。 |
| `active_request_id` | `string \| null`，运行中请求的 ID。 |
| `queued_count` | 非负整数，排队待发送的消息数。 |
| `unread` | 布尔值。 |
| `takeover_available` | 布尔值，是否存在可在系统终端接管的原生会话。 |
| `usage` | `Usage \| null`，最近一次上报的用量。 |
| `created_at_ms`、`updated_at_ms` | 时间戳。 |

### 5.7 `Usage`

所有字段均为执行器上报值，宿主只做单位与口径归一化，不估算。

```text
Usage = {
  model?: string,                       // 产生该用量的模型
  context?: { used_tokens: integer, window_tokens?: integer },
  last_turn?: TokenBreakdown,           // 最近一轮
  session_total?: TokenBreakdown,       // 会话累计
  cost?: { amount: number, currency: string },   // 执行器上报的费用，ISO 4217 或执行器原文
  updated_at_ms: integer
}
TokenBreakdown = {
  input_tokens?, cached_input_tokens?, cache_write_tokens?,
  output_tokens?, reasoning_tokens?, total_tokens?      // 均为非负整数
}
```

- 统一口径：`input_tokens` 为全部输入 token，**包含**缓存命中部分。`cached_input_tokens` 为其中命中缓存的部分。`cache_write_tokens` 为写入缓存的部分。`reasoning_tokens` 为 `output_tokens` 中的推理部分。上游口径与此不同时（如输入不含缓存部分），由执行器适配层换算。无法确定口径时省略相应字段，不得猜测。
- 插件计算指标的约定公式：上下文占用 = `context.used_tokens / context.window_tokens`；缓存命中率 = `cached_input_tokens / input_tokens`（分母为 0 或任一项缺失时不显示）。
- 内置执行器的映射（规范性，实现时对照所装版本的上游 Schema）：

| 来源 | 映射 |
| --- | --- |
| Codex `thread/tokenUsage/updated` | `last` → `last_turn`，`total` → `session_total`，`inputTokens`／`cachedInputTokens`／`cacheWriteInputTokens`／`outputTokens`／`reasoningOutputTokens`／`totalTokens` 依次对应。`context.window_tokens` 取 `modelContextWindow`，`context.used_tokens` 采用与 Codex 上游 TUI 相同的口径。 |
| Codex `account/rateLimits/updated`、`account/rateLimits/read` | `planType` → `plan.id`。`primary`／`secondary` → `Limit`（`usedPercent` → `used_percent`，`windowDurationMins` → `window_minutes`，`resetsAt` → `resets_at_ms`）。`rateLimitReachedType` 非空 → `reached`。`credits` → `credits`。这两条通知不带 `threadId`，适配层不得按会话过滤丢弃。 |
| ACP `usage_update`（会话更新） | `used` → `context.used_tokens`，`size` → `context.window_tokens`，`cost` → `cost`。 |
| ACP `session/prompt` 返回的 `usage` | 按上述口径换算为 `last_turn`，并累加到 `session_total`。 |

### 5.8 `SessionEvent`

`SessionEvent = { id, sequence, session_id, request_id: string | null, timestamp_ms, kind }`。`sequence` 为宿主数据库内全局单调递增的正整数，用于去重、检测缺口和分页补发。`kind` 为带 `type` 判别字段的对象：

| `kind.type` | 其余字段 |
| --- | --- |
| `prompt` | `sender`，`origin: Origin`，`text`，`images?: Attachment[]`，`delivery: "turn" \| "steer"`，`queued_id?`。排队消息在实际送达时才产生此事件，`queued_id` 对应 `send_message` 的排队回执。 |
| `turn_started` | `model: string \| null`，`thinking_level: string \| null`。 |
| `thought_delta` | `text`，思考摘要增量。 |
| `assistant_delta` | `text`，正文增量。 |
| `tool_call` | `tool_call_id`，`tool_name`，`tool_kind?`，`title`，`summary`，`status: "pending" \| "in_progress" \| "completed" \| "failed"`，`locations?: { path, line? }[]`。同一 `tool_call_id` 会多次出现，以最新一条为准。 |
| `file_change` | `path`，`change: "added" \| "modified" \| "deleted" \| "renamed"`，`old_path?`，`diff?`（统一 diff 文本，最多 262,144 字符），`diff_truncated?: boolean`。 |
| `plan` | `entries: { content, status: "pending" \| "in_progress" \| "completed", priority?: "high" \| "medium" \| "low" }[]`，整体替换该会话的计划。 |
| `usage` | `usage: Usage`。 |
| `notice` | `level: "info" \| "warning" \| "error"`，`code?`，`message`。例如重试、额度预警。 |
| `completed` | `summary`，`changed_files: string[]`，`duration_ms?`，本轮成功终态。 |
| `failed` | `message`，`code?`，本轮失败终态。 |
| `cancelled` | 无，本轮取消终态。 |

`Attachment = { path, mime_type, name? }`，`path` 为本地绝对路径，`mime_type` 取 `image/png`、`image/jpeg`、`image/gif`、`image/webp`。

执行器未上报的事件类型不会出现。宿主持久化全部事件，宿主界面与插件看到的是同一份事件流。

### 5.9 `Brain` 与 `BrainActivity`

- `Brain = { brain_id, display_name, state: "disconnected" | "local_ready" | "connected" | "error", message?, web_available: boolean, connected_at_ms: integer | null }`。`local_ready` 表示本地服务就绪，`connected` 表示适配器报告连接成功，`message` 为不含凭据的状态说明。
- `BrainActivity = { brain_id, timestamp_ms, tool, ok: boolean, duration_ms }`，表示大脑经本地 `/mcp` 完成了一次工具调用。`tool` 为完整的工具名（含命名空间），**不含**参数与结果。

### 5.10 查询

`query.query` 是带 `type` 判别字段的对象。分页游标为宿主生成的不透明字符串。

| `query.type` | 参数 | `data` | 权限 |
| --- | --- | --- | --- |
| `get_app` | 无 | `App` | 无 |
| `list_workspaces` | 无 | `{ items: Workspace[] }` | `read_workspaces` |
| `list_runners` | 无 | `{ items: Runner[] }` | `read_runners` |
| `list_accounts` | 无 | `{ items: Account[] }` | `read_accounts` |
| `list_brains` | 无 | `{ items: Brain[] }` | `read_brains` |
| `list_sessions` | `workspace_id?`，`runner_id?`，`statuses?`，`origin_type?: "local" \| "brain" \| "plugin"`，`updated_after_ms?`，`cursor?`，`limit?`（1–200，默认 50） | `{ items: Session[], next_cursor: string \| null }`，按 `updated_at_ms` 降序 | `read_sessions` |
| `get_session` | `session_id` | `Session` | `read_sessions` |
| `list_usage` | `session_id`，`after_sequence?`，`limit?`（1–500，默认 200） | `{ items: { sequence, request_id, timestamp_ms, usage: Usage }[], has_more: boolean }`，按 `sequence` 升序 | `read_sessions` |
| `list_session_events` | `session_id`，`after_sequence?` 或 `before_sequence?`（互斥），`kinds?`，`limit?`（1–500，默认 200） | `{ items: SessionEvent[], has_more: boolean }`。用 `after_sequence` 时升序，用 `before_sequence` 时降序，都不带时返回最新一页（降序） | `read_session_content` |

插件发现 `session_event.sequence` 有缺口，或重启后需要补齐数据时，应使用 `list_session_events` 或 `list_usage` 补发。

### 5.11 刷新

`refresh.target` 取下列之一：

| `target` | 效果与 `data` | 权限 |
| --- | --- | --- |
| `{ "type": "account", "runner_id": string }` | 宿主通过该执行器的适配层主动读取一次账号额度（如 Codex 的 `account/rateLimits/read`），不依赖会话是否在运行。`data = { account: Account, refreshed: boolean }`。 | `read_accounts` |
| `{ "type": "runners" }` | 重新探测本机执行器及模型。`data = { items: Runner[], refreshed: boolean }`。 | `read_runners` |

宿主自身也会在合适时机（会话结束、宿主窗口获得焦点）刷新账号数据，结果都通过 `resource_changed` 推送。

## 6. 控制能力

### 6.1 会话驱动

- `start_session` 必须引用已授权的工作区 ID 和当前可用的执行器 ID。`prompt` 去除首尾空白后须非空（带图片时可为空），内核接收原始文本。`model` 与 `thinking_level` 必须来自该执行器及模型，省略时使用探测到的默认值，无默认值时交给执行器决定。`title` 可选，最长 120 字符，省略时由宿主生成标题。工作区为 `read_only` 而执行器 `capabilities.read_only = false` 时返回 `unsupported`。
- `send_message` 复用会话已有的工作区、执行器与配置。`when_busy` 决定会话正在运行时的处理方式：`"reject"`（默认，回 `busy`）、`"queue"`（在本轮结束后自动发送）、`"steer"`（插入运行中的一轮，需要 `capabilities.steer`，否则回 `unsupported`）。
- `images` 为 `Attachment[]`，最多 8 项。每项必须是存在且可读的本地绝对路径，单个文件不超过 20 MiB，需要执行器 `capabilities.images`。宿主在接单时复制附件，插件之后删除原文件不影响会话。
- 宿主禁止接受裸 CLI 参数、命令、环境变量、工作目录或权限覆盖。执行仍由 `tether-core` 和 `AgentRunner` 完成，工作区授权与执行模式由内核强制。
- 插件发起的会话与消息，`origin` 为 `{ "type": "plugin", "plugin_id": <id> }`，`sender` 为插件 `name`，在宿主界面中与本地、大脑发起的消息同屏可见。
- `cancel_session` 请求取消运行中的一轮，并清空该会话的排队消息。无运行请求时为成功的空操作。终态由 `session_event` 通知。
- `update_session` 可修改 `title`（非空白，最长 120 字符）和 `unread`。

回复的 `data`：

| 请求 | `data` |
| --- | --- |
| `start_session` | `{ session_id, request_id, delivery: "turn" }` |
| `send_message` | `{ session_id, delivery: "turn" \| "steer" \| "queued", request_id: string \| null, queued_id: string \| null }`。`queued` 时 `request_id` 为 `null`，消息送达后由 `prompt` 事件的 `queued_id` 关联。 |
| `cancel_session`、`update_session` | `{ session_id }` |

`request_result` 只表示内核已接单。完成、失败或取消由同一 `request_id` 的终态事件表示。

### 6.2 `UiEffect`

`effect` 是带 `type` 判别字段的对象。除 `copy_text.text` 外，字符串字段必须非空白。带 `request_key` 时，成功回复 `data = {}`。

| `effect.type` | 其余字段 | 手势 | 宿主行为 |
| --- | --- | --- | --- |
| `toast` | `message`，`tone?`，`action?: { label, action_id, payload? }` | 否 | 显示宿主 Toast。按钮被点击时发送 `source = "toast"` 的 `action`。 |
| `notify` | `title`，`body`，`action_id?`，`payload?` | 否 | macOS 原生通知，受宿主设置、插件静音与系统授权约束。用户点击通知时宿主前置窗口，若带 `action_id` 则发送 `source = "notification"` 的 `action`。 |
| `copy_text` | `text` | 否 | 写系统剪贴板，接受空字符串，最多 1 MiB。 |
| `dismiss_popover` | 无 | 否 | 关闭本插件当前打开的浮卡，未打开时为空操作。 |
| `navigate` | `gesture_id`，`target: NavigateTarget` | 是 | 见下表。 |
| `open_external_url` | `gesture_id`，`url` | 是 | 只接受有效的绝对 `http://` 或 `https://` URL，交给系统默认浏览器。其他协议、缺少主机或含控制字符的 URL 拒绝。 |
| `open_external_editor` | `gesture_id`，`path`，`line?`，`column?` | 是 | 用用户配置的外部编辑器打开存在的本地绝对路径，行列号从 1 开始。由宿主按用户设置构造参数数组，路径与行列号仅作为参数数据，禁止 shell 拼接。未配置编辑器时回 `unavailable`。 |
| `open_in_terminal` | `gesture_id`，`session_id` | 是 | 复用该会话的终端接管，由宿主和执行器生成接管指令。没有可接管的原生会话时回 `unsupported`。 |
| `reveal_in_finder` | `gesture_id`，`path` | 是 | 在 Finder 中选中存在的本地绝对路径。 |
| `compose_draft` | `gesture_id`，`text`，`mode: "insert" \| "replace" \| "append"`，`session_id?` | 是 | 见第 6.4 节。 |

`NavigateTarget`：

| `target.type` | 字段 | 行为 |
| --- | --- | --- |
| `session` | `session_id` | 在指挥台打开 Tether 已知会话。 |
| `brain_web` | `brain_id` | 打开该大脑已配置的网页入口，应用第 3.4 节的互斥规则。 |
| `plugin_view` | `slot: "main_view" \| "right_panel"` | 打开本插件的主视图或抽屉 Tab，该槽位必须已声明。 |
| `host_page` | `page: "plugin_settings" \| "workspaces" \| "runners" \| "brains" \| "notifications"` | 打开宿主设置的对应页。`plugin_settings` 定位到本插件的设置区块。 |

### 6.3 对话框与路径选择

`Dialog = { title, body?, fields?, confirm_label?, cancel_label?, tone?: "default" | "danger" }`。`body` 按 `markdown` 原语渲染。`fields` 为 `FieldSpec[]`，最多 16 项，规则与 `[[settings]]` 相同，区别在于：`secret = true` 只表示用密码框输入、明文返回给插件，宿主不保存；动态选择类型（`workspace`、`runner`、`brain`）可用。

- 用户确认：`data = { confirmed: true, values: Settings }`，宿主先按字段规则校验再返回。
- 用户取消或按 `Esc`：`data = { confirmed: false, values: {} }`，不作为错误。
- 插件停止时，未关闭的对话框直接关闭，不再回复。

`pick_path` 打开系统选择面板。`extensions` 为不带点的扩展名数组，仅 `file` 时有效。`default_path` 为初始目录的绝对路径。`data = { paths: string[] }`，取消时为空数组。

### 6.4 输入框草稿

- `compose_draft` 只能修改指挥台输入框的草稿文本，不发送消息，不提交附件，不改变执行器、模型和档位。
- `session_id` 省略或为 `null` 时作用于当前输入框。带 `session_id` 时宿主先打开该会话，再写入它的草稿。
- `insert` 在光标处插入（输入框没有光标时追加到末尾），`replace` 替换整段草稿，`append` 追加到末尾。`text` 最多 65,536 字符。
- 写入后由宿主决定焦点，默认把光标放到插入内容之后。插件不能以其他方式移动焦点或注册快捷键。正在输入法组字时，宿主等组字结束后再写入。

### 6.5 运行时密钥

- `secret` 让插件在自己的 Keychain 命名空间中保存运行时获得的凭据（如 OAuth 刷新令牌）。条目按 `plugin:<plugin_id>:runtime:<key>` 隔离，与清单密钥项（`plugin:<plugin_id>:<key>`）互不可见。
- `key` 完整匹配 `[a-zA-Z0-9_.-]+`，长度 1–64。`get`、`set`、`delete` 必须带 `key`，`set` 必须带 `value`（字符串，最多 16 KiB），`list` 不带 `key` 与 `value`。
- 回复：`get` → `{ value: string | null }`；`set`、`delete` → `{}`；`list` → `{ keys: string[] }`。
- 插件停用时保留条目。用户在插件页可「清除全部凭据」，删除该插件的全部清单与运行时条目。插件卸载由用户手动删除目录，宿主下次扫描发现插件已不存在时，在插件页提示可清理残留凭据。

## 7. 声明式 UI

### 7.1 通用规则

- 每个 `UiNode` 是带 `kind` 的对象。`children` 可为空，数组顺序即展示顺序。样式、主题、裁剪、滚动、无障碍和焦点由宿主负责。
- 所有节点可带两个通用字段：`key?`（`Identifier`，在同一槽位快照内唯一）和 `grow?`（布尔值，在 `row`／`column`／`grid` 中占据剩余空间，默认 `false`）。
- `render_patch` 用 `key` 定位节点，整体替换该节点及其子树。目标 `key` 不存在时记日志并忽略。替换后快照中出现重复 `key` 时，整条补丁无效。
- **本地交互状态**：输入、选择、开关、滑块、标签页、折叠和树的展开状态由宿主维护。节点有 `key` 时以 `key` 识别；没有时以「层级位置 + `kind` + 动作 ID」识别。识别结果不变且声明值未变时，重复下发保留本地状态（含输入法组字、焦点和选区）；声明值改变时应用新值。插件应为交互节点提供稳定的 `key`。
- 可见文本、`label`、`title` 必须为非空白字符串（另有说明的除外）。`payload` 可为任意 JSON 值。
- 控件只因用户交互产生 `action`，每条 `action` 都带 `gesture_id`。

### 7.2 公共类型

| 类型 | 定义 |
| --- | --- |
| `Tone` | `default \| info \| success \| warning \| danger` |
| `TextTone` | `Tone` 加 `muted` |
| `ActionTone` | `default \| primary \| danger \| ghost` |
| `Gap` | `none \| xs \| sm \| md \| lg` |
| `Height` | `xs \| sm \| md \| lg \| xl`，分别约为 64、120、200、320、480px |
| `IconAction` | `{ icon, label, action_id, payload? }`，`label` 用作提示与无障碍名称 |
| `ButtonSpec` | `{ label, action_id, payload?, tone?: ActionTone, icon? }` |
| `BadgeSpec` | `{ label, tone?, icon? }` |
| `SelectOption` | `{ value, label, description?, icon? }`，`value` 同组唯一且非空白 |
| `MenuItem` | `{ "type": "item", label, action_id, payload?, icon?, tone?: "default" \| "danger", disabled? }` 或 `{ "type": "divider" }` |
| `ImageSource` | `{ "type": "data", mime_type, data }`（Base64，`mime_type` 取 `image/png`、`image/jpeg`、`image/gif`、`image/webp`）或 `{ "type": "file", path }`（绝对路径，规范化后必须位于插件目录、`data_dir` 或 `cache_dir` 内）。禁止 SVG 与远程 URL。 |

### 7.3 原语（35 个）

**布局与结构**

| `kind` | 字段 | 渲染与交互 |
| --- | --- | --- |
| `row` | `children`，`gap?`（默认 `sm`），`align?: start \| center \| end \| stretch \| baseline`（默认 `center`），`justify?: start \| center \| end \| between`（默认 `start`），`wrap?`（默认 `false`） | 横向排列。 |
| `column` | `children`，`gap?`（默认 `sm`），`align?: start \| center \| end \| stretch`（默认 `stretch`） | 纵向排列。 |
| `grid` | `children`，`columns`（1–6），`min_column_width?: sm \| md \| lg`（约 160／240／320px），`gap?` | 网格。可用宽度不足时宿主减少列数，保证每列不窄于 `min_column_width`。 |
| `card` | `children`，`title?`，`subtitle?`，`tone?: Tone`，`actions?: IconAction[]`（最多 3 个） | 带框容器，`tone` 显示为强调边。`actions` 显示在标题行右侧。 |
| `section` | `title`，`children`，`action?: IconAction` | 小标题加可选的右侧图标按钮。 |
| `tabs` | `tabs: { id, label, icon?, children }[]`，`active_tab?`，`action_id?` | 点击标签在本地切换。带 `action_id` 时切换后发送 `{"value": tab_id}`。`active_tab` 必须引用现有项，初次省略时选第一项。 |
| `collapsible` | `title`，`children`，`expanded?`（默认 `false`），`action_id?` | 可折叠区域。带 `action_id` 时切换后发送 `{"expanded": boolean}`。 |
| `divider` | 无 | 分隔线。 |
| `spacer` | `size?: xs \| sm \| md \| lg` | 固定空白。带 `grow: true` 时用于把同行的后续元素推到末端。 |

**展示**

| `kind` | 字段 | 渲染与交互 |
| --- | --- | --- |
| `text` | `value`（可为空字符串），`style?: body \| caption \| label \| title \| heading \| mono`（默认 `body`），`tone?: TextTone`，`selectable?`（默认 `false`），`max_lines?`（1–100） | 纯文本。超过 `max_lines` 时省略显示。 |
| `badge` | `label`，`tone?`，`icon?` | 胶囊标签。 |
| `markdown` | `content`，`selectable?`（默认 `true`） | GPUI 渲染 Markdown。HTML、脚本、交互 HTML、外部及本地图片不执行、不嵌入、不加载。用户点击 `http(s)` 链接时由宿主直接交给系统浏览器，其他协议的链接只显示文本。 |
| `code` | `content`，`language?`，`wrap?`（默认 `false`），`line_numbers?`（默认 `false`），`max_lines?`，`copyable?`（默认 `true`） | 等宽代码块，按 `language` 语法高亮（宿主不认识的语言按纯文本显示），可选复制按钮。 |
| `diff` | `content`（统一 diff），`path?`，`max_lines?` | 增删行着色显示，超出时可展开。 |
| `image` | `source: ImageSource`，`alt`，`fit?: contain \| cover`（默认 `contain`），`height?: Height`（默认 `md`），`action_id?`，`payload?` | 图片。解码后不超过 4096×4096。带 `action_id` 时可点击。 |
| `key_value` | `items: { key, value, tone?: TextTone, mono?, copyable? }[]` | 两列键值表，`copyable` 项悬停时出现复制按钮。 |
| `stat` | `label`，`value`，`unit?`，`delta?: BadgeSpec`，`hint?`，`tone?`，`icon?` | 指标卡：大号数值、单位、变化量与说明。 |
| `progress` | `value: number \| null`，`label?`，`value_label?`，`tone?`，`size?: sm \| md` | 进度条或占用条，`value` 取 `0`–`1`，`null` 为不确定进度。`value_label` 是插件自定的显示文本，如 `"72%"`。 |
| `chart` | `chart_type: line \| area \| bar \| sparkline`，`series: { label, points: (number \| null)[], tone? }[]`，`x_labels?`，`y_format?: number \| percent \| compact`，`height?: Height`（默认 `sm`），`stacked?`，`legend?` | 数据图表，`null` 点表示缺口。给出 `x_labels` 时，每个系列的点数必须与其长度相同。`percent` 把 `0`–`1` 格式化为百分比，`compact` 使用 `1.2k`、`3.4M` 这类简写。悬停显示数值，不产生 `action`。 |
| `table` | `columns: { id, label, align?: start \| center \| end, width?: auto \| xs \| sm \| md \| lg, mono? }[]`（至少 1 列），`rows: { id, cells: Cell[], action_id?, payload? }[]`，`sortable?`（默认 `false`），`empty_label?`，`max_height?: Height` | 每行单元格数与列数相同。`Cell = string \| { text, tone?, badge?, mono?, sort_value? }`。`sortable` 时点击表头在本地排序，优先按 `sort_value`。带 `action_id` 的行可点击。 |
| `list_item` | `title`，`icon?`，`subtitle?`，`badge?: BadgeSpec`，`action?: IconAction`，`action_id?`，`payload?`，`selected?`，`tone?` | 列表行，标题与副标题超长省略。尾部依次为 `badge` 和 `action`。带 `action_id` 时整行可点击，右侧图标按钮只触发自身动作。 |
| `tree` | `nodes: TreeNode[]`，`selected?`，`action_id?` | `TreeNode = { id, label, icon?, subtitle?, badge?: BadgeSpec, expanded?, children? }`，`id` 在整棵树内唯一，深度不超过 16。展开与折叠在本地切换。带 `action_id` 时点击节点发送 `{"value": node_id}`。 |
| `log_list` | `entries: (string \| { text, tone?: TextTone, timestamp_ms? })[]`，`follow_tail?`（默认 `false`），`max_height?: Height` | 等宽日志列表。`follow_tail` 时自动滚到最新，用户上滚后暂停跟随。 |
| `empty_state` | `title`，`icon?`，`description?`，`action?: ButtonSpec` | 空状态与引导。 |
| `spinner` | `label?` | 加载指示。 |

**交互**

| `kind` | 字段 | 交互与载荷 |
| --- | --- | --- |
| `button` | `label`，`action_id`，`payload?`，`tone?: ActionTone`，`icon?`，`disabled?`，`loading?` | 点击发送 `payload`（省略时为 `null`）。`disabled` 或 `loading` 时不发送。 |
| `icon_button` | `icon`，`label`，`action_id`，`payload?`，`tone?: ActionTone`，`disabled?` | 只显示图标的按钮，`label` 用作提示。 |
| `menu_button` | `label`，`items: MenuItem[]`（1–32 项），`icon?`，`icon_only?`，`tone?: ActionTone`，`disabled?` | 下拉菜单，选中某项时发送该项的 `action_id` 与 `payload`。`icon_only` 时只显示图标，此时必须提供 `icon`。 |
| `link` | `label`，以及 `action_id?` 加 `payload?`，或 `url?`（两者必须且只能选一种） | 文本链接。`url` 必须是 `http(s)`，由宿主直接打开，不经插件。 |
| `input` | `value`，`name?`，`action_id?`，`label?`，`placeholder?`，`input_type?: text \| number \| search \| password`，`multiline?`，`rows?`（2–20），`submit_on_enter?`（默认 `true`），`required?`，`disabled?` | 发送 `{"value": 当前文本}`。单行且 `submit_on_enter` 时，在输入法组字之外按 Enter 发送。多行时 Enter 换行，`submit_on_enter` 改为 ⌘Enter 发送。`submit_on_enter = false` 时在文本变更提交后（包括完成组字、粘贴）发送。`number` 类型的值仍为字符串。 |
| `select` | `options: SelectOption[]`，`name?`，`action_id?`，`label?`，`selected?: string \| string[]`，`multiple?`，`placeholder?`，`searchable?`，`required?`，`disabled?` | 单选发送 `{"value": string}`，多选发送 `{"values": string[]}`。`selected` 必须引用现有项，单选为字符串，多选为数组。空选项数组时禁用。 |
| `switch` | `label`，`checked`，`name?`，`action_id?`，`payload?`，`disabled?` | 发送 `{"checked": boolean}`。声明了 `payload` 时，在该对象中追加 `payload` 键原样传回（包括显式 `null`）。 |
| `segmented` | `options: SelectOption[]`（2–6 项），`name?`，`action_id?`，`selected?`，`disabled?` | 分段单选，发送 `{"value": string}`。 |
| `slider` | `min`，`max`，`value`，`step?`，`name?`，`action_id?`，`label?`，`value_format?: number \| percent`，`disabled?` | 释放滑块时发送 `{"value": number}`。 |

**表单**

| `kind` | 字段 | 交互与载荷 |
| --- | --- | --- |
| `form` | `children`，`submit: ButtonSpec`，`secondary?: ButtonSpec[]`（最多 2 个），`reset_on_submit?`（默认 `false`） | 收集子树中带 `name` 的 `input`、`select`、`switch`、`segmented`、`slider` 的当前值，在点击 `submit` 时发送 `{"values": {name: value}, "payload": submit.payload 或 null}`。值类型：`input` 为字符串，单选 `select` 与 `segmented` 为 `string \| null`，多选 `select` 为字符串数组，`switch` 为布尔值，`slider` 为数值。`required` 项为空时宿主阻止提交并标出。`secondary` 按钮按普通按钮发送，不收集值。`name` 在同一表单内唯一，禁止嵌套 `form`。 |

不在 `form` 内的 `input`、`select`、`switch`、`segmented`、`slider` 必须带 `action_id`。在 `form` 内且带 `action_id` 时，既参与表单收集，也单独发送自身变更。

### 7.4 图标

全部 `icon` 字段使用宿主捆绑的 [Lucide](https://lucide.dev/icons/) 全量图标集，名称为 Lucide 名称把 `-` 换成 `_` 后的 snake_case 形式（如 `square_terminal`、`chart_pie`）。宿主在仓库中锁定 Lucide 版本，升级时只增不删，上游重命名的图标保留旧名作为别名。未知名称回退到 `blocks`，省略可选图标时不显示。禁止以路径、SVG、图片数据或 URL 提供宿主绘制的图标。

## 8. MCP 工具与资源

### 8.1 暴露目标

- 宿主在 `tether-brains` 的本机回环 `/mcp` 上以 `<plugin_id>.<name>` 注册插件工具，资源 URI 必须以 `tether-plugin://<plugin_id>/` 开头。插件注册中使用局部名称，宿主负责加前缀。
- `mcp.targets` 含 `brains` 时，向所有已连接和随后连接的大脑暴露（Dot、Grok 及其他适配器），不写特定大脑分支，调用沿用现有大脑连接与鉴权边界。
- `mcp.targets` 含 `runners` 时，宿主在为 `capabilities.mcp_injection = true` 的执行器启动会话时注入同一个回环端点：ACP 执行器通过 `session/new`／`session/resume` 的 `mcpServers` 参数，其他执行器通过单次运行的配置覆盖项。**不修改任何原生 CLI 配置文件**。注入端点使用宿主为每个会话签发的一次性令牌，令牌随会话结束失效。
- `read_only` 工作区中的会话只能看到 `annotations.read_only = true` 的工具，以及全部资源。
- 用户在插件页关闭某个目标后立即生效。已连接的调用方会收到 `notifications/tools/list_changed` 与 `notifications/resources/list_changed`。

### 8.2 工具

- `Tool = { name, title?, description, input_schema, output_schema?, annotations?, timeout_ms?, targets? }`。
  - `name` 完整匹配 `[a-zA-Z0-9_-]+`，长度 1–64，同批唯一，区分大小写。`description` 非空白，最长 2,048 字符。
  - `input_schema` 为根 `type` 等于 `"object"` 的 JSON Schema Draft 2020-12 对象 Schema，`output_schema` 规则相同。引用限于同一 Schema 文档内，宿主不拉取远程引用。
  - `annotations = { read_only?, destructive?, idempotent?, open_world? }`，依次映射为 MCP 的 `readOnlyHint`、`destructiveHint`、`idempotentHint`、`openWorldHint`。
  - `timeout_ms` 取 1,000–600,000，默认 30,000。
  - `targets` 为 `mcp.targets` 的非空子集，省略时等于 `mcp.targets`。
- 每条 `register_mcp_tools` 整体替换该插件的工具注册，`[]` 撤销全部工具。整批通过校验才生效，失败时保留旧注册并记日志。
- 宿主按 `input_schema` 校验参数，不符时向调用方返回 MCP 无效参数错误，不转发。转发时分配不透明的 `call_id`，携带 `caller`、局部 `tool_name` 和已校验的 `arguments`。插件可并发处理，回复顺序不限。
- `McpCaller = { "type": "brain", "brain_id": string }` 或 `{ "type": "session", "session_id": string, "runner_id": string }`。插件可据此拒绝某些调用方。
- `progress_supported` 为 `true` 时，调用方提供了 MCP 进度令牌，`mcp_tool_progress` 会转为 `notifications/progress`。为 `false` 时宿主丢弃进度消息。进度不延长超时。
- `mcp_tool_result.content` 为 MCP 内容块数组，支持 `text`、`image`、`audio`、`resource_link`、`resource`，字段保留 MCP 的拼写（如 `mimeType`），二进制为 Base64。声明了 `output_schema` 的工具在 `ok: true` 时必须带符合该 Schema 的 `structured_content`，宿主校验失败时向调用方返回工具错误。
- 宿主从接受转发起按工具的 `timeout_ms` 计时，只接收第一条有效结果。`ok: false`、超时、插件停止或崩溃时，宿主通过 MCP 返回 `isError: true` 的结果，`content` 至少含一条文本诊断，超时诊断为「插件工具调用超时」。超时与调用方取消都会向插件发送 `mcp_tool_cancel`。逾期、重复和不匹配的 `call_id` 静默丢弃并记日志。

### 8.3 资源

- `Resource = { uri, name, title?, description?, mime_type?, size? }`。`uri` 以 `tether-plugin://<plugin_id>/` 开头，同批唯一，最长 2,048 字符。
- `register_mcp_resources` 整体替换资源注册，生效后宿主向调用方发送 `notifications/resources/list_changed`。
- 调用方读取资源时，宿主发送 `mcp_resource_read`，插件以 `mcp_resource_result` 回复 `McpResourceContents[]`（`{ uri, mimeType?, text }` 或 `{ uri, mimeType?, blob }`）。超时固定 30 秒，失败处理与工具相同。v1 不支持资源模板与订阅。

### 8.4 边界

- 插件及插件错误消息不得向调用方披露应保留在本机的数据，包括其他插件的数据、宿主配置与凭据。
- 停止或重载撤销本进程的全部工具与资源注册，重启后由新进程重新注册。

## 9. ACP 执行器贡献

插件可以纯声明的方式向 Tether 增加本地执行器。宿主使用 `tether-core` 的通用 ACP `AgentRunner` 驱动该 CLI，插件不编写 Rust，也不需要插件进程运行。

### 9.1 `[[runners]]`

| 键 | 类型与规则 |
| --- | --- |
| `id` | 必填，完整匹配 `[a-zA-Z0-9_-]+`，长度 1–32，同清单内唯一。对外的执行器 ID 为 `<plugin_id>.<id>`。 |
| `display_name` | 必填非空白字符串，最长 48 字符。 |
| `protocol` | 必填，固定为 `"acp"`。 |
| `command` | 必填，启动 ACP 代理的命令，拆分规则与 `entry` 相同，裸程序名经 `PATH` 查找，相对路径以插件目录为基准。 |
| `icon` | 可选内置图标名，默认 `square_terminal`。 |
| `accent_light`、`accent_dark` | 可选 `#RRGGBB` 颜色，用作执行器的品牌重点色。 |
| `read_only_mode`、`auto_execute_mode` | 可选，ACP 会话模式 ID（`session/set_mode`）。未声明 `read_only_mode` 时 `capabilities.read_only = false`，宿主拒绝在只读工作区中使用该执行器。 |
| `default_model` | 可选字符串，代理未报告默认模型时使用。 |
| `fallback_models` | 可选字符串数组，代理未报告可用模型时使用。 |
| `resume_command` | 可选，系统终端接管命令的参数数组，元素中**完整等于** `"{session_id}"` 的项替换为 ACP 会话 ID，其他位置不做替换。例如 `["my-agent", "--resume", "{session_id}"]`。工作目录为会话所属工作区。未声明时 `capabilities.terminal_takeover = false`。 |

### 9.2 宿主行为

- **探测**：宿主在启动和 `refresh runners` 时解析 `command`，在 10 秒内完成 ACP `initialize` 即视为可用。`version` 取代理在 `initialize` 中报告的 `agentInfo.version`。
- **能力映射**：`promptCapabilities.image` → `images`；代理声明支持 HTTP MCP 服务器 → `mcp_injection`；收到过 `usage_update` 或 `session/prompt` 的 `usage` → `usage`／`context_usage`；`steer` 恒为 `false`（排队由宿主实现）；`account_limits` 恒为 `false`。
- **模型与档位**：取自 ACP 会话返回的模型列表，以及 `category` 为 `model`、`thought_level` 的配置项。宿主可在探测时于宿主临时目录创建一次探测会话并随即关闭，也可在首个真实会话后更新。
- **执行模式**：会话开始时按工作区执行模式设置 `read_only_mode` 或 `auto_execute_mode`。对 `session/request_permission`，只读工作区选择拒绝类选项，自动执行工作区选择允许类选项，没有匹配选项时回 `cancelled`。
- **事件映射**：`agent_message_chunk` → `assistant_delta`，`agent_thought_chunk` → `thought_delta`，`tool_call`／`tool_call_update` → `tool_call`（`kind` → `tool_kind`），`plan` → `plan`，编辑类工具内容中的 diff → `file_change`，`usage_update` 与 `usage` → `usage`（第 5.7 节）。
- 插件停用后，其执行器在探测结果中消失，已有会话保留在历史中，状态显示为执行器不可用。宿主不向 ACP 代理传入插件设置或密钥，代理自行管理凭据。

## 10. 安全、故障隔离与运维

- **进程**：插件子进程与宿主、其他插件和内核启动的 CLI 进程各自独立。停用、崩溃和重载只清理该插件的进程组及宿主注册，不终止运行中的 CLI 会话。
- **崩溃重启**：`startup` 插件意外退出后，宿主分别在 1 秒、5 秒、15 秒后自动重启，5 分钟内累计 3 次失败后停止，标记为已崩溃，等待用户在插件页手动重启。按需插件不自动重启，等待下一次触发。
- **管道与停止**：宿主写插件 `stdin` 单帧超过 `1s` 视为管道故障，回收进程组。正常停止从发起起最多等待 `350ms`（包括尝试发送 `shutdown` 和等待退出），超时回收进程组。插件必须及时读取管道，耗时工作不得阻塞读取循环。
- **帧校验**：超长帧丢弃到下一个行分隔符，记诊断后继续。无效 UTF-8、无效 JSON、未知消息类型、Schema 不符的帧静默拒绝并记入插件日志，不产生副作用、Toast 或 `request_result`。通过 Schema 校验但违反权限、入口、手势或配额的消息按第 4.4 节处理。宿主生成的帧超长时丢弃并记诊断，`init` 超限时启动失败，MCP 转发超限时向调用方返回工具错误。
- **凭据**：宿主按 `plugin_id` 隔离托管设置与 Keychain 条目，只向对应插件进程下发其声明的值。宿主禁止向插件提供宿主、大脑、执行器或其他插件的配置与凭据，禁止把密钥值或含密钥的原始帧写入日志。插件禁止直接读取 Keychain，禁止把收到的凭据写入清单、日志（含 `stderr`）、UI、工具结果或对外错误消息。
- **信任模型**：插件以当前用户的系统权限运行，进程隔离提供的是故障隔离和宿主协议边界，不是沙箱。只应安装用户信任的本地插件。插件不得访问宿主数据库、原生 CLI 历史数据库、大脑网页 DOM 或宿主保护区。ACP 执行器贡献同样以用户权限启动外部程序，插件页必须清晰列出其 `command`。
- **插件页职责**：宿主插件页至少展示：清单信息、权限、入口与菜单、执行器贡献（含 `command`）、MCP 目标及逐项开关、已注册的工具与资源、运行状态与崩溃次数、诊断日志、通知静音、隐藏会话标签、清除缓存、清除全部凭据、启停、重载与重新发现。

## 11. M3 → v1 迁移对照

| M3 原型 | v1 迁移方式 |
| --- | --- |
| 清单无 `protocol_version`。 | 增加 `protocol_version = 1`，按第 2.4 节验证入口、槽位与权限。v1 宿主拒绝无版本清单。 |
| `left_rail`、`status_bar` 接受任意 `UiNode`。 | 删除这两个槽位。左栏改用 `[entries.rail]` 导航，内容放到 `right_panel` 或 `main_view`。状态条设置 `entries.composer_footer = true`，改用 `set_status_items`。 |
| `right_panel`、`settings_section` 接受原型树。 | 槽位名保留，按第 7 节更新节点字段：`text.muted` 改为 `tone = "muted"`，`input` 必须带 `value`，交互节点建议补 `key`。常规配置迁入 `[[settings]]`，凭据项声明 `secret = true`。 |
| `start_sessions` 权限。 | 改用 `drive_sessions`。需要关联回复时增加 `request_key`，处理 `request_result`，按 `request_id` 跟踪终态。 |
| `read_sessions` 订阅全部事件。 | 只需要元数据与用量时保留 `read_sessions`。需要消息正文、思考和工具调用时增加 `read_session_content`。 |
| `init` 只有 `plugin_id`。 | 校验 `protocol_version`，读取 `host`、`data_dir`、`cache_dir`、`app`、`snapshot`、`settings`，处理 `app_changed`、`resource_changed`、`settings_updated` 与 `slot_state`。 |

对 `plugins/hello-status`：保留 `right_panel` 卡片、`refresh` 动作和事件计数。清单添加 `protocol_version = 1`，改为 `slots = ["right_panel"]`、`permissions = ["read_sessions", "read_session_content"]`，启用 `entries.composer_footer = true`。把发往 `status_bar` 的 `render` 改成下列消息。

```ndjson
{"type":"set_status_items","items":[{"id":"session-events","label":"1 条会话事件","tone":"info"}]}
```

## 12. NDJSON 示例

以下各行分别展示帧格式，均已用附带的 Schema 校验。使用前须在清单中声明对应的槽位、入口和权限。

宿主 → 插件：

```ndjson
{"type":"init","protocol_version":1,"plugin_id":"usage-panel","host":{"version":"0.9.0"},"data_dir":"/Users/example/.local/share/tether/plugin-data/usage-panel","cache_dir":"/Users/example/.cache/tether/plugin-cache/usage-panel","app":{"theme":"dark","locale":"zh-CN","focused":true,"active_view":"commander","active_session_id":"sess-1"},"snapshot":{"runners":[{"id":"codex","display_name":"Codex","source":{"type":"builtin"},"available":true,"version":"0.171.0","detected_models":["example-model"],"default_model":"example-model","thinking_levels":["low","high"],"model_thinking_levels":{"example-model":["low","high"]},"default_thinking_level":"high","capabilities":{"images":true,"steer":true,"read_only":true,"terminal_takeover":true,"usage":true,"context_usage":true,"account_limits":true,"mcp_injection":true}}],"accounts":[{"runner_id":"codex","state":"ok","plan":{"id":"pro","label":"Pro"},"limits":[{"id":"primary","label":"5 小时","used_percent":42.5,"unit":"percent","window_minutes":300,"resets_at_ms":1763900000000,"reached":false},{"id":"secondary","label":"每周","used_percent":18,"unit":"percent","window_minutes":10080,"resets_at_ms":1764400000000,"reached":false}],"updated_at_ms":1763890000000}]},"settings":{"warn_context_percent":80}}
{"type":"app_changed","app":{"theme":"light","locale":"zh-CN","focused":true,"active_view":"commander","active_session_id":"sess-2"}}
{"type":"resource_changed","resource":"session","op":"upsert","id":"sess-1","value":{"id":"sess-1","title":"重构插件宿主","workspace_id":"ws-1","runner_id":"codex","model":"example-model","thinking_level":"high","origin":{"type":"local"},"has_brain_prompt":false,"status":"running","active_request_id":"req-7","queued_count":0,"unread":false,"takeover_available":true,"usage":{"model":"example-model","context":{"used_tokens":91234,"window_tokens":272000},"last_turn":{"input_tokens":48210,"cached_input_tokens":41000,"output_tokens":1820,"reasoning_tokens":640,"total_tokens":50030},"session_total":{"input_tokens":402118,"cached_input_tokens":351900,"output_tokens":15230,"total_tokens":417348},"updated_at_ms":1763890100000},"created_at_ms":1763880000000,"updated_at_ms":1763890100000}}
{"type":"resource_changed","resource":"account","op":"upsert","id":"codex","value":{"runner_id":"codex","state":"ok","plan":{"id":"pro","label":"Pro"},"limits":[{"id":"primary","label":"5 小时","used_percent":44,"unit":"percent","window_minutes":300,"resets_at_ms":1763900000000,"reached":false}],"updated_at_ms":1763890200000}}
{"type":"session_event","event":{"id":"evt-9","sequence":1042,"session_id":"sess-1","request_id":"req-7","timestamp_ms":1763890100000,"kind":{"type":"tool_call","tool_call_id":"call-3","tool_name":"shell","tool_kind":"execute","title":"cargo test","summary":"运行测试","status":"in_progress"}}}
{"type":"session_event","event":{"id":"evt-10","sequence":1043,"session_id":"sess-1","request_id":"req-7","timestamp_ms":1763890101000,"kind":{"type":"usage","usage":{"context":{"used_tokens":93001,"window_tokens":272000},"updated_at_ms":1763890101000}}}}
{"type":"brain_activity","activity":{"brain_id":"dot","timestamp_ms":1763890102000,"tool":"usage-panel.summary","ok":true,"duration_ms":38}}
{"type":"settings_updated","settings":{"warn_context_percent":90,"default_runner":"codex"}}
{"type":"action","action_id":"usage_summary","payload":null,"gesture_id":"g-31","source":"header_action"}
{"type":"action","action_id":"export_usage","payload":{"session_id":"sess-1"},"gesture_id":"g-32","source":"session_menu"}
{"type":"action","action_id":"filter","payload":{"values":{"runner":"codex","range":"7d"},"payload":null},"gesture_id":"g-33","source":"slot","slot":"right_panel"}
{"type":"slot_state","slot":"right_panel","visible":true}
{"type":"request_result","request_key":"q-1","ok":true,"data":{"items":[],"has_more":false}}
{"type":"request_result","request_key":"send-2","ok":false,"error":{"code":"busy","message":"会话已有运行中的请求"}}
{"type":"mcp_tool_call","call_id":"call-1","caller":{"type":"session","session_id":"sess-1","runner_id":"codex"},"tool_name":"summary","arguments":{},"progress_supported":false}
{"type":"mcp_tool_cancel","call_id":"call-1","reason":"timeout"}
{"type":"mcp_resource_read","call_id":"call-2","caller":{"type":"brain","brain_id":"dot"},"uri":"tether-plugin://usage-panel/today"}
{"type":"shutdown","reason":"reload"}
```

插件 → 宿主：

```ndjson
{"type":"render","slot":"popover","root":{"kind":"column","children":[{"kind":"progress","key":"ctx","label":"上下文","value":0.34,"value_label":"34%","tone":"info"},{"kind":"grid","columns":2,"children":[{"kind":"stat","label":"缓存命中","value":"85%","tone":"success"},{"kind":"stat","label":"本轮输出","value":"1.8k","unit":"tokens"}]},{"kind":"chart","chart_type":"sparkline","series":[{"label":"上下文","points":[0.12,0.2,0.27,null,0.34]}],"y_format":"percent"}]}}
{"type":"render_patch","slot":"popover","key":"ctx","node":{"kind":"progress","key":"ctx","label":"上下文","value":0.36,"value_label":"36%","tone":"info"}}
{"type":"set_badge","target":"rail","dot":true}
{"type":"set_status_items","items":[{"id":"ctx","icon":"gauge","label":"上下文 34%","tone":"info","action_id":"usage_open"}]}
{"type":"set_session_tags","tags":[{"session_id":"sess-1","item":{"id":"ctx","label":"34%","tone":"info","tooltip":"上下文占用"}}]}
{"type":"set_turn_annotations","session_id":"sess-1","request_id":"req-7","items":[{"id":"cache","label":"缓存 85%","tone":"success"},{"id":"tokens","label":"50k tokens"}]}
{"type":"query","request_key":"q-1","query":{"type":"list_usage","session_id":"sess-1","limit":100}}
{"type":"query","request_key":"q-2","query":{"type":"list_sessions","statuses":["running"],"limit":20}}
{"type":"refresh","request_key":"r-1","target":{"type":"account","runner_id":"codex"}}
{"type":"start_session","request_key":"send-1","workspace_id":"ws-1","runner_id":"codex","prompt":"列出当前目录的文件。","model":"example-model","thinking_level":"high","title":"目录巡检"}
{"type":"send_message","request_key":"send-2","session_id":"sess-1","prompt":"总结目录结构。","when_busy":"queue"}
{"type":"cancel_session","session_id":"sess-1"}
{"type":"update_session","session_id":"sess-1","unread":false}
{"type":"ui_effect","effect":{"type":"notify","title":"上下文即将用尽","body":"重构插件宿主 已占用 92%","action_id":"open_session","payload":{"session_id":"sess-1"}}}
{"type":"ui_effect","request_key":"e-1","effect":{"type":"navigate","gesture_id":"g-31","target":{"type":"session","session_id":"sess-1"}}}
{"type":"ui_effect","effect":{"type":"compose_draft","gesture_id":"g-31","text":"请先压缩上下文再继续。","mode":"insert"}}
{"type":"show_dialog","request_key":"d-1","gesture_id":"g-32","dialog":{"title":"导出用量","fields":[{"key":"format","label":"格式","kind":"select","options":[{"value":"csv","label":"CSV"},{"value":"json","label":"JSON"}],"default":"csv"}],"confirm_label":"导出"}}
{"type":"pick_path","request_key":"p-1","gesture_id":"g-32","path_kind":"directory"}
{"type":"secret","request_key":"s-1","op":"set","key":"oauth.refresh_token","value":"example-refresh-token"}
{"type":"register_mcp_tools","tools":[{"name":"summary","description":"返回当前会话的用量摘要","input_schema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"read_only":true}}]}
{"type":"register_mcp_resources","resources":[{"uri":"tether-plugin://usage-panel/today","name":"今日用量","mime_type":"application/json"}]}
{"type":"mcp_tool_progress","call_id":"call-1","progress":1,"total":3,"message":"读取用量"}
{"type":"mcp_tool_result","call_id":"call-1","ok":true,"content":[{"type":"text","text":"上下文 34%，缓存命中 85%"}],"structured_content":{"context_percent":34}}
{"type":"mcp_resource_result","call_id":"call-2","ok":true,"contents":[{"uri":"tether-plugin://usage-panel/today","mimeType":"application/json","text":"{\"tokens\":417348}"}]}
{"type":"log","level":"info","message":"插件初始化完成"}
```

## 附录 A. 一致性检查清单

宿主实现 v1 时逐项确认：

- [ ] 清单校验覆盖第 2.4 节全部约束，未知键与关联缺失使清单无效，并在插件页显示原因。
- [ ] 协议帧按 [plugin-protocol-v1.schema.json](schemas/plugin-protocol-v1.schema.json) 校验，权限、入口、手势、配额按正文执行，带键请求恰好回复一次。
- [ ] 内核 `SessionEventKind` 覆盖第 5.8 节 12 种事件并持久化，`sequence` 全局单调。
- [ ] Codex 与 agy 适配层按第 5.7 节上报 `Usage` 与 `Account`，未上报的能力在 `RunnerCapabilities` 中为 `false`。
- [ ] `tether-app` 中没有针对具体大脑、执行器或插件的业务分支，所有插件界面经通用渲染器绘制。
- [ ] MCP 注入不修改任何原生 CLI 配置文件，只读工作区只暴露只读工具。
- [ ] 区分「本机单元／合成检查通过」与「真实账号／云端端到端通过」，账号额度与大脑调用的端到端验证单独记录。
