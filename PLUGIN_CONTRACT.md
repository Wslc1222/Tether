# Tether 插件协议 v3

插件位于独立目录，由 `plugin.toml` 描述。桌面宿主负责 GPUI 渲染，`tether-plugins` 管理子进程、双向 RPC 和执行器注册，`HostBridge` 提供大脑管理与桌面操作的注入点。开发时可对 TOML 转换后的 JSON 和每一行消息执行 Draft 2020-12 校验。跨字段引用、ID 唯一性和设置默认值还由清单加载器检查。[清单 Schema](schemas/plugin-manifest-v3.schema.json) · [协议 Schema](schemas/plugin-protocol-v3.schema.json)

## 清单与生命周期

```toml
protocol_version = 3
id = "notes"
name = "会话笔记"
version = "1.0.0"
entry = "python3 main.py"
activation = "on_demand"
subscribe = ["sessions"]
slots = ["left_sidebar", "main_view"]

[entries.rail]
icon = "list"
label = "笔记"
target = "main_view"
sidebar_mode = "plugin"
```

启动期依次扫描用户配置目录、工作目录和应用资源中的 `plugins/`，同 ID 取首个有效清单。`TETHER_PLUGINS_DIR` 可指定唯一根目录。进程以当前用户身份运行，工作目录为清单所在目录。`entry` 按命令和参数拆分。仅声明非托管网页大脑、无槽位、执行器和 MCP 声明时可省略入口。

默认激活方式为 `startup`。`start_enabled_plugins` 启动已启用的启动期插件，并登记已启用插件的 `[[brains]]`。`on_demand` 插件在动作投递、富内容渲染或显式调用 `ensure_started` 时启动。`set_slot_visible` 只更新可见性。`set_plugin_enabled` 保存启停偏好，现有进程继续运行，下次启动按保存值加载。

`install_plugin` 从 ZIP 根目录或一个一级目录读取清单，先在首个扫描根目录暂存并校验，再按插件 ID 安装。宿主拒绝越界路径、符号链接和已有 ID，新安装的插件默认为停用。迁移 v2 插件时移除 `permissions`，将版本改为 3，并改写消息收发。更新插件文件后重启 Tether 以加载新版本。

## 消息与启动快照

stdin 接收宿主帧，stdout 每行写一个完整 JSON 对象并刷新。请求 ID 支持字符串与有符号 64 位整数，响应原样返回 ID。两端均可发请求。单向事件只携带名称和参数，无响应。宿主并发处理收到的请求和事件，需要按序执行的变更应等前一请求成功再发送下一请求。

```jsonl
{"id":1,"method":"events.subscribe","params":{"topics":["sessions","controls"]}}
{"id":1,"ok":true,"result":{"topics":["controls","sessions"]}}
{"id":"read","ok":false,"error":{"code":"not_found","message":"未找到会话"}}
{"event":"ui.render","params":{"slot":"main_view","root":{"kind":"text","key":"title","value":"会话笔记"}}}
```

首个事件 `host.init` 提供 `protocol_version`、`plugin_id`、`host_version`、`data_dir`、`cache_dir`、`settings`、`app` 和 `snapshot`。快照始终包含 `sessions`、`runners`、`accounts`、`workspaces` 四个数组。会话摘要含可选原生会话 ID 和用量。宿主用 `app.changed` 同步主题及活动视图、工作区、会话，用 `settings.updated` 交付有效设置，停止时发送 `host.shutdown`。

## 内核调用与订阅

下表列出 `core.` 后的全部方法名。插件可以操作同一内核中的任意会话，包括由本地用户、其他插件或大脑创建的会话。

| 对象 | 方法 |
| --- | --- |
| 工作区 | `list_workspaces`、`add_workspace`、`remove_workspace`、`set_workspace_access_mode`、`set_workspace_default_runner` |
| 会话 | `list_sessions`、`get_session`、`create_session`、`update_session`、`delete_session` |
| 历史与用量 | `list_session_events`、`session_timeline`、`session_usage`、`all_session_usages` |
| 轮次与队列 | `send_prompt`、`submit_follow_up`、`list_queue`、`remove_queued`、`resume_queue`、`cancel_session`、`cancel_request` |
| 用户控制 | `list_pending_questions`、`answer_question`、`list_pending_approvals`、`respond_approval` |
| 执行环境 | `get_permission_mode`、`set_permission_mode`、`terminal_handoff_command`、`list_runners`、`detect_runners`、`list_accounts`、`refresh_account` |

创建会话传入 `workspace_id`、`runner_id`、`title`，可同时传 `origin`、`external_session_id`、`model`、`thinking_level`。更新时将 `title`、`model`、`thinking_level`、`unread` 中需要修改的字段与 `session_id` 平铺。`send_prompt` 返回 `request_id`。追加指令可带图片，`submit_follow_up` 支持 `steer` 和 `queue`，返回的 `outcome` 区分启动、实时插话与排队。问答按 `session_id + question_id` 提交 `answers`，传 null 表示关闭。审批按 `session_id + approval_id` 提交 `option_id`，传 null 表示拒绝。

清单 `subscribe` 设置初始主题。`events.subscribe({topics})` 整体替换订阅，空数组停止推送主题事件，`*` 接收全部。初始化快照独立于订阅。

| 主题 | 推送事件 |
| --- | --- |
| `sessions` | `core.session_updated`、`core.session_deleted`、`core.request_persistence_failed` |
| `session_events` | `core.session_event`，含流式正文、思考和工具步骤 |
| `usage` | `core.usage_updated`。宿主能读取该会话时还向 `sessions` 订阅者推送更新后的摘要 |
| `accounts`、`runners`、`workspaces` | 分别为 `core.account_updated`、`core.runners_updated`、`core.workspace_changed` |
| `queues` | `core.queue_updated`、`core.queue_start_failed` |
| `controls` | `core.question_updated`、`core.approval_updated` |
| `brains`、`mcp_audit` | 分别为 `brains.status_changed`、`brains.mcp_audit` |

## 执行器、大脑与宿主

每项 `[[runners]]` 注册为 `<插件 ID>.<执行器 ID>`。清单可声明模型与默认模型、图片、实时插话和账号探测能力。

| 方向及帧 | 方法或事件 | 数据 |
| --- | --- | --- |
| 宿主请求 | `runner.detect` | 接收 `runner_id`，返回 `RunnerInfo`，含模型、默认思考档位与 `model_thinking_levels`。探测失败时回退至清单信息 |
| 宿主事件 | `runner.run_turn` | `runner_id` 和完整 `request`，含会话、请求、工作区、权限、指令、图片及模型选项 |
| 宿主事件 | `runner.steer`、`runner.cancel_turn` | 按执行器、会话、请求定位轮次。插话包含 `steer`，插件可回报 `steer_accepted` |
| 插件请求或事件 | `runner.turn_event` | 三个定位 ID 加带 `type` 的 `event`，可报告原生会话 ID、模型选项、流式内容、工具、用量、账号、问答、审批和终态 |
| 宿主事件 | `runner.control_response` | `response.type` 为 `question` 或 `approval`，附对应 ID 和答复 |
| 宿主请求 | `runner.probe_account`、`runner.terminal_handoff` | 分别返回账号信息或 null、接管命令字符串或含 `command` 的对象。接管请求包含 `external_session_id` |

`[[brains]]` 描述 `id`、`display_name`、配置字段及可选网页入口、网页布局和通知规则。`managed = true` 时，宿主注册连接和断开钩子，通过 `brains.connect`、`brains.disconnect` 调用运行中的插件。插件发起的 `brains.*` 交给 `HostBridge::call_brains`。

`app.secrets_set({key,value})`、`app.secrets_get({key})`、`app.secrets_delete({key})`、`app.secrets_list({})` 按插件 ID 隔离运行时密钥；读取返回 `{value}`，枚举返回 `{keys}`。托管设置 `[[settings]]` 支持文本、多行文本、数字、开关、选项、执行器、工作区和大脑。密钥值交给密钥存储，设置文件记录普通设置与运行时密钥的键名。插件应避免向 `app.log` 或 stderr 输出密钥。

`app.log({level,message})` 进入插件日志。其余 `app.*`（如内置面板调用的 `app.toast`）以及 `ui.show_dialog`、`ui.pick_path` 交给 `HostBridge::call_app`。具体桌面动作由注入的桥接实现决定，默认桥接返回 `unavailable`。

## MCP 工具与资源

`mcp.register_tools({tools})` 和 `mcp.register_resources({resources})` 分别替换本插件的工具和资源目录。每项可指定 `targets`，缺省继承清单 `[mcp].targets`，默认同时面向 `brains` 和 `runners`。进程退出时宿主撤销注册。

工具声明包含 `name`、`description`、对象类型的 `input_schema` 和可选 `timeout_ms`（1000 至 600000，默认 30000）。外部名称为 `<插件 ID>.<name>`。宿主校验参数后发送 `mcp.call_tool`，携带 `call_id`、`caller`、局部 `tool_name`、`arguments`。插件返回 `content` 和可选 `structured_content`。调用被放弃时宿主通过 `mcp.cancel_tool({call_id})` 通知插件，可用 `mcp.tool_progress` 回报进度。

资源按 URI 定位，声明包含 `uri`、`name` 和可选的说明、MIME 类型、目标。宿主请求 `mcp.read_resource({caller,uri})`，响应包含 `contents` 数组，内容项提供 `uri` 及可选 `mime_type`、`text` 或 `blob`。资源读取超时为 15 秒。

## GPUI 视图与微型入口

五个槽位是 `left_sidebar`、`main_view`、`popover`、`right_panel` 和 `settings_section`。`entries.rail.target` 指向主区或右侧面板；`sidebar_mode` 可取 `plugin`、`sessions`、`none`，缺省时有 `left_sidebar` 槽位即使用插件侧栏，否则使用会话列表。左右栏与主区均由宿主绘制。`menus.session` 和 `menus.message` 可声明上下文菜单。

- `ui.render({slot,root})` 替换已声明槽位的整棵树。`ui.render_patch({slot,key,node})` 替换首次匹配的子树，替换节点必须带相同的 key。找不到节点时返回 `not_found`。
- 27 个原语使用蛇形 `kind`。布局包括 `row`、`column`、`grid`、`scroll`、`collapsible`、`list`、`card`、`section`、`tabs`、`divider`、`spacer`。内容包括 `text`、`badge`、`stat`、`progress`、`key_value`、`markdown`、`code`、`table`、`log_list`、`empty_state`。交互包括 `button`、`input`、`textarea`、`select`、`switch`、`segmented`。
- `ui.set_status_items({items})` 更新输入区状态项，最多 6 个。`ui.set_session_tags({tags})` 替换会话标签集合。`ui.set_turn_annotations({session_id,request_id,items})` 更新指定轮次的注释，最多 4 项，空数组清除。`ui.set_badge` 设置 `rail` 或 `header` 的点状或计数角标，后者需要 `action_id`。
- 宿主事件 `ui.slot_state({slot,visible})` 反映可见性变化。`ui.action` 提供 `action_id`、`source`、`slot`、`payload`。对于 `rich_blocks` 声明的语言，宿主可请求 `ui.render_block({language,code})`，插件返回 `{node,label?}`。
