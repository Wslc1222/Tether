# Tether 插件协议 v3

插件位于独立目录，由 `plugin.toml` 描述。桌面宿主默认以 GPUI 渲染声明式界面，`main_view`、`command_tab` 和 `right_panel` 可选用本地 WebView。`tether-plugins` 管理子进程、双向 RPC 和执行器注册，`HostBridge` 提供 Bot 管理与桌面操作的注入点。开发时可对 TOML 转换后的 JSON 和 v3 消息执行 Draft 2020-12 校验。跨字段引用、ID 唯一性和设置默认值还由清单加载器检查。[清单 Schema](schemas/plugin-manifest-v3.schema.json) · [协议 Schema](schemas/plugin-protocol-v3.schema.json)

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
main_layout = "scroll"
```

启动期依次扫描用户配置目录、工作目录和应用资源中的 `plugins/`，同 ID 取首个有效清单。`TETHER_PLUGINS_DIR` 可指定唯一根目录。进程以当前用户身份运行，工作目录为清单所在目录。顶层 `entry` 按命令和参数拆分。纯声明网页 Bot 和纯前端 WebView 插件可省略顶层 `entry`。

默认激活方式为 `startup`。`start_enabled_plugins` 启动已启用的启动期插件，并登记已启用插件的 `[[bots]]`。`on_demand` 插件在动作投递、富内容渲染、匹配的文件打开请求、接收 WebView 消息或显式调用 `ensure_started` 时启动。`set_slot_visible` 只更新可见性。桌面启用 `startup` 进程插件时立即启动，停用时立即撤销 MCP 工具、资源和执行器，停止子进程并关闭相关视图。仅静态 `[[bots]]` 描述符的注册与移除需要重启 Tether。每次启动分配新实例序号，宿主拒绝过期注册，旧进程退出不会清除新实例的目录。按需启动不会改变停用偏好。

启停、安装和卸载属于宿主专属管理权限，涉及本地代码执行和目录删除，不向插件、WebView 或远程 RPC 开放。默认仅允许卸载从可信用户安装目录 `~/.config/tether/plugins` 直接发现且经复核的插件。仓库、应用内置和自定义发现目录（含 `TETHER_PLUGINS_DIR`）不自动取得删除授权。卸载保留独立数据目录、会话及其归属。

`install_plugin` 从 ZIP 根目录或一个一级目录读取清单，先在首个扫描根目录暂存并校验，再按插件 ID 安装。宿主拒绝越界路径、符号链接和已有 ID，新安装的插件默认为停用。迁移 v2 插件时移除 `permissions`，将版本改为 3，并改写消息收发。更新插件文件后重启 Tether 以加载新版本。

## 消息与启动快照

stdin 接收宿主帧，stdout 每行写一个完整 JSON 对象并刷新。请求 ID 支持字符串与有符号 64 位整数，响应原样返回 ID。两端均可发请求。单向事件只携带名称和参数，无响应。宿主并发处理收到的请求和事件，需要按序执行的变更应等前一请求成功再发送下一请求。

```jsonl
{"id":1,"method":"events.subscribe","params":{"topics":["sessions","controls"]}}
{"id":1,"ok":true,"result":{"topics":["controls","sessions"]}}
{"id":"read","ok":false,"error":{"code":"not_found","message":"未找到会话"}}
{"event":"ui.render","params":{"slot":"main_view","root":{"kind":"text","key":"title","value":"会话笔记"}}}
```

首个事件 `host.init` 提供 `protocol_version`、`plugin_id`、`host_version`、`capabilities`、`data_dir`、`cache_dir`、`settings`、`app` 和 `snapshot`。`params.capabilities` 是宿主能力名数组，当前为 `["turn_stream_segment"]`。旧宿主缺省时按空数组处理，插件应忽略未知能力名。当前宿主在快照中发送 `sessions`、`runners`、`accounts`、`workspaces` 和 `workspace_groups` 数组。读取旧版 v3 帧时，缺省 `workspace_groups` 表示空数组。会话摘要的 `last_attention_at_ms` 在完成、失败或产生待回答问题、待审批时推进，尚未发生上述事件时为 null。宿主用 `app.changed` 同步主题及活动视图、工作区、会话，用 `settings.updated` 交付有效设置，停止时发送 `host.shutdown`。

## 多槽位 WebView

```toml
protocol_version = 3
id = "notes-web"
name = "笔记"
version = "1.0.0"
slots = ["main_view"]
subscribe = ["sessions"]

[entries.rail]
icon = "list"
label = "笔记"
target = "main_view"
sidebar_mode = "sessions"

[webview]
entry = "dist/index.html"
```

- 可选 `webview.slots` 取顶层 `slots` 中的 `main_view`、`command_tab`、`right_panel`，不得重复，省略或空数组等同于 `["main_view"]`。仅网页包含 `main_view` 时需要 `target = "main_view"` 的 `entries.rail`。`webview.entry` 是以 `/` 分隔的插件目录相对路径，禁止绝对路径、`..` 段和 NUL。扩展名为 `.html` 或 `.htm`，忽略大小写。宿主校验真实路径严格位于插件目录内并指向常规文件。ZIP 可携带前端文件，继续沿用越界路径和符号链接拒绝规则。
- 纯前端插件只声明 `main_view`，侧栏可用 `sessions` 或 `none`，支持 `subscribe`、`settings` 和非托管 `bots`。声明执行器、MCP、文件处理器、富内容、托管 Bot、会话或消息菜单、顶栏动作、输入区状态、会话标签或轮次注释时，必须同时提供顶层 `entry`。混合插件可声明其他 GPUI 槽位。其子进程对 WebView 独占的任一槽位调用 `ui.render` 或 `ui.render_patch` 返回 `invalid_params`。
- 桌面对接复用单一原生 `WKWebView`，通过 `tether-plugin://<插件 ID>/<路径>` 加载同一插件目录内的资源，使用严格的本地 CSP。同页在槽位间移动保留页面状态，选中同插件的网页标签或主视图时收起共享网页的右栏，打开右栏时共享网页的标签退到后台。离开可见槽位后停止 WebView 事件投递并在闲置时回收实例。WebContent 终止时仅重建插件 WebView。
- `PluginHost::webview_init_payload` 创建插件数据和缓存目录，返回 `host.init` 的 `params`，含该插件的有效设置。`PluginHost::call_webview_rpc` 复用 `core.*`、`bots.*`、`app.*` 与通用 `ui.*` 处理。`runner.turn_event`、`mcp.register_tools`、`mcp.register_events`、`mcp.emit_event`、`mcp.register_resources`、`mcp.tool_progress`、`ui.set_session_notifications`、`ui.render`、`webview.grant_html_preview`、`webview.grant_file_url`、`webview.revoke_file_url`、`ui.render_patch` 在 WebView 中返回 `forbidden`。
- `PluginHost::set_active_webview(Some(id))` 激活已启用且声明 `[webview]` 的插件，并从清单 `subscribe` 初始化订阅。传 `None` 清空活跃状态。活跃 WebView 的 `events.subscribe` 仅替换自身订阅，子进程订阅独立维护。`PluginHost::subscribe_webview_events` 提供带 `plugin_id` 的事件。`app.changed`、本插件的 `settings.updated` 和 `ui.slot_state` 始终发送给相应的活跃 WebView，其余主题事件按订阅匹配。

| 方向 | 请求及结果 |
| --- | --- |
| WebView → 子进程 | `webview.post_message({payload})` 按需启动同插件子进程并排入 `webview.message({payload})` 事件，返回 `{ok:true}`。纯前端插件返回 `unavailable`。 |
| 子进程 → WebView | `webview.post_message({payload})` 向同插件的活跃 WebView 发送 `webview.message({payload})`，返回 `{delivered:true}`。WebView 未激活时返回 `{delivered:false}`，插件未声明 `[webview]` 时返回 `invalid_params`。 |

`payload` 为任意 JSON 值，包括 null。`webview.message` 由请求直接触发，独立于主题订阅。

仅声明 WebView 的插件子进程能调用 `webview.grant_file_url({path})` 和 `webview.revoke_file_url({url?})`，页面直接调用返回 `forbidden`。授权返回 `GrantFileUrlResult`（`{url,mime_type,size}`）。URL 为 `tether-plugin://<plugin_id>/_file/<UUID v4>`，只读 GET / HEAD。GET 支持单段 Range（bytes 单位忽略大小写，偏移量仅接受 ASCII 十进制数字，成功 206，范围无效为 416），HEAD 忽略 Range 并返回完整文件的响应头。每插件保留最近 256 个句柄，撤销指定 URL 或省略 URL 全部撤销（显式 null 被拒绝），成功返回 `{ok:true}`，停用、重启及页面回收时失效。禁止将文件 URL 作为桥接主页面。HTML 使用无同源权限的沙箱 iframe。文件 RPC 均拒绝未声明的参数。

`webview.grant_html_preview({path,draft_content?})` 仅供声明 `[webview]` 的插件子进程在桌面调用。页面调用或无能力时返回 `forbidden`，远端来源或来源未知且仅远端挂载时返回 `unavailable`。要求已授权的 .htm/.html 常规文件，返回 `GrantHtmlPreviewResult`（`{url,mime_type,size}`，size 为注入前字节数）。把 `tether-plugin://<plugin_id>/_html/<UUID v4>/index.html` 赋给 `<iframe sandbox="allow-scripts">` 的 src，禁止 allow-same-origin。宿主分片读取磁盘文档。传入 UTF-8 字符串 draft_content 时预览内存草稿，不落盘。更新时申请新句柄，切换 iframe 后用 `webview.revoke_file_url({url})` 撤销旧句柄。两类句柄共用数量和回收规则。WebView 向子进程发消息时记录来源，子进程通过 webview.post_message 回传含 HTML 句柄的载荷时仅投递给桌面。

子文档独立 CSP 允许内联脚本与样式、Tailwind、Google Fonts、cdnjs、jsdelivr、unpkg、esm.sh 等内嵌 HTML 白名单，图片支持 data: 和 blob:。禁用 connect、表单和同源访问。工作区内只允许同一 URL 前缀下相对文档目录的 CSS、JS、图片和字体，拒绝父目录和越界链接。工作区外不加载任何本地邻接资源。文档只可导航到子框架，静态资源不能作为导航目标。插件主页面 CSP 不变。普通文件 URL 仍将 HTML、JS、CSS 降为纯文本。

macOS 预览 PDF 时可在已授权的 PDF URL 后追加 `?page=N` 发起 GET（页码从 1 开始）。未指定 `page` 时按原文件响应。指定时只接受单个正整数，空值、零、负数、非数字、溢出和越界均返回 422，不回退为原始 PDF。宿主通过 CoreGraphics 从授权句柄按页绘制，返回最长边 2048 像素的 PNG，`X-PDF-Pages` 响应头为总页数。最多同时绘制两页，等待队列最多 8 项，已取消请求在绘制前跳过。队列满或无法绘制时返回 422。若已解析出文档总页数，失败响应仍通过 `X-PDF-Pages` 返回总页数，便于跳过损坏页。未能解析总页数时可重试或使用系统快速查看。

`app.quick_look({path})` 由桌面调用 macOS QLPreviewPanel，成功返回 `{ok:true}`，不支持返回 `unavailable`。与文件授权共用路径规则。只接受不含父目录段的绝对普通文件，真实路径须位于已注册工作区内、属于宿主最近交给该插件的 256 个文件之一，为这些文件所在目录树内的图片，或属于当前视图已验证的 artifact_paths。

桌面宿主在页面脚本执行前注入 `window.tether`。

| 接口 | 行为 |
| --- | --- |
| `ready()` | 返回 Promise，解析为 `host.init` 的 `params`。同一页面复用初始化结果。 |
| `invoke(method, params = {})` | 调用 v3 RPC。Promise 成功时返回 RPC 结果，失败时以带有 `code` 和 `message` 的 `Error` 拒绝。 |
| `subscribe(topics)` | 调用 `events.subscribe({topics})` 替换当前 WebView 的订阅。Promise 返回实际生效的 `{topics}`。 |
| `postMessage(payload)` | 调用 `webview.post_message({payload})` 向同插件的子进程发送消息。纯前端插件的 Promise 以 `unavailable` 拒绝。 |
| `on(event, listener)` | 注册宿主事件监听器。监听器接收该事件的 `params`，调用返回的函数可取消监听。 |

宿主在页面根元素上同步 `--tether-*` CSS 变量、`html.light` 或 `html.dark`，以及 `html[data-motion="crisp"|"lively"]`。亮暗主题变化时，宿主在 `window` 派发 `themechange` 事件，`event.detail.theme` 为 `light` 或 `dark`。动画偏好变化时，插件 WebView 和对话内 HTML 预览均在 `window` 派发 `motionchange`，`event.detail` 包含 `motion_mode` 和 `reduce_motion`。布局和样式可使用 `--tether-duration-fast`、`--tether-duration-normal`、`--tether-duration-slow`、`--tether-ease-enter`、`--tether-ease-exit` 和 `--tether-ease-move`。简洁档的三个时长为 `0ms`。

插件页可用 `window.tether.onBeforeDeactivate(handler)` 注册停用前同步函数，返回注销函数。同页 Panel 与 Tab 迁移复用页面和授权，无需同步。离开当前页面时等待已注册函数的 Promise。返回 false、抛错、拒绝或 3 秒超时会取消切换、保留编辑页并提示重试。等待期间拒绝新的切换操作，普通 RPC 仍可用于同步。未注册钩子时直接切换。

## 远程插件宿主（Remote Surface）

仅受信任的桥接插件可在清单顶层设置 `remote_surface = true`（默认 `false`，必须提供顶层 `entry`）。只有此类插件的子进程能调用 `plugins.*`，其他调用方收到 `forbidden`。接收事件还须在清单或 `events.subscribe` 中显式订阅 `plugins`，通配符 `*` 不含此主题。桥接方须限制客户端访问，隔离不同插件的网页，保持本地资源和 CSP 边界，禁止直接向网页开放宿主级 `plugins.*`。

V1 共用一个插件进程、视图树和应用上下文。各端的选择、动作和补丁会相互影响。可选的 `surface_id` 默认为 `"default"`，以调用方插件 ID 隔离。桌面与各远端分别持有槽位，只有首个挂载和最后一次卸载向目标发送 `ui.slot_state`。客户端断开或重新握手时，桥接方必须调用 `plugins.release_surface` 释放旧视口，未挂载槽位的视口也要释放。桥接进程停止、退出或崩溃时宿主自动释放其全部视口。

| RPC 与参数 | 行为和结果 |
| --- | --- |
| `plugins.list({})` | 返回 `{plugins:[PluginRemoteSummary]}`。摘要包含 `id, name, version, description, icon, enabled, state, error_message, has_entry, slots, entries, webview, view_context, right_panel_width, popover_size, popover_header, panel_header, rail_badge, header_badges, status_items, session_tags`。状态为 `stopped / running / crashed`。不含启动命令、日志、设置值或密钥。 |
| `plugins.get_views({plugin_id,slots?,ensure_started?})` | 返回 `{plugin_id,views,rail_badge,header_badges,status_items}`，views 按槽位名映射到 UiNode。省略 slots 取全部，ensure_started 默认 false，启用时按需启动已启用的插件。启动后首帧可通过事件异步到达。 |
| `plugins.set_slot_visible({plugin_id,slot,visible,surface_id?})` | 仅接受目标声明的槽位。显示时按需启动已启用的插件，返回 `{visible,merged_visible}`。 |
| `plugins.dispatch_action({plugin_id,action_id,payload?,source?,slot?,surface_id?})` | 派发 `ui.action` 时宿主固定写入 `origin:"remote"`。忽略请求体伪造的 origin，若对象载荷中已有 `payload.origin` 也覆盖为 `"remote"`。source 默认 slot，payload 默认 null。返回 `{ok:true}`。 |
| `plugins.respond_dialog({request_id,submitted,values?,surface_id?})` | 回复当前调用方和视口的待处理表单。values 是对象，默认 `{}`。成功返回 `{ok:true}`，归属不符、已经处理或过期返回 `not_found`。 |
| `plugins.release_surface({surface_id})` | 撤销该视口的槽位、WebView、动作来源和面板状态，取消所有待处理表单。允许单向事件或 RPC，返回 `{ok:true}`。 |
| `plugins.set_context({active_workspace_id?,active_session_id?})` | 省略保留原值，null 清除，字符串替换。变更通过 app.changed 同步，后续桌面上下文更新也会覆盖共享值。返回 `{ok:true}`。 |
| `plugins.read_local_image({plugin_id,path})` | 返回 `{mime_type,data_base64,filename}`。允许该插件数据、缓存或已授权工作区目录内的文件。目录外允许当前 view_scope 的已验证产物、所列会话登记的 Prompt.images，以及当前视图显式引用的绝对文件路径，包括 `image.path`、`chat_message.images[].path`、`chat_message.blocks[kind=images].items[].path`、`avatar.src`、`chat_message.sender.avatar_src` 与 `textarea` / `chat_composer` 的 `completions[].items[].avatar_src`。越界符号链接和越界相对路径不能获得授权。相对路径按当前工作区解析。规范化后校验，限 10 MiB 内的 PNG、JPEG、WebP、GIF、BMP、SVG 常规文件，越界返回 forbidden。 |
| `plugins.webview_init({plugin_id})` | 对应 WebView 初始化载荷。远端初始化及 settings.updated 均删除 secret 设置键。 |
| `plugins.webview_activate({plugin_id,surface_id?})` | 激活已启用且声明 webview 的插件，从清单初始化订阅。plugin_id 为 null 时注销。返回 `{active_plugin_id}`。 |
| `plugins.webview_rpc({plugin_id,method,params?,surface_id?})` | 复用 WebView RPC，返回内层结果。events.subscribe 只替换该远程视口的订阅。禁止转发 app.secrets_* 与 plugins.*。 |
| `plugins.read_asset({plugin_id,path})` | 返回 `{mime_type,data_base64}`。仅 WebView 插件目录内不超过 4 MiB 的常规文件，禁止绝对路径、父目录、NUL 和越界链接。 |

普通操作按插件记录最近一次成功派发动作的来源（Unknown、Desktop、Remote）。远端动作在尚未挂载槽位时即可打开面板。明确的桌面动作优先使用桌面状态，面板和表单仅在桌面处理，即使手机仍挂载该插件。初始化、插件退出或原远端视口释放后恢复 Unknown，此时才按挂载判断归属。若最近来源为远端，或来源未知且仅有远端挂载，`app.get_state` 使用对应视口的 `right_panel`、`command_tabs`、`popover` 和 `modal`，其他字段沿用宿主基础状态。桌面不可用时以缓存的应用和动效状态为基础。面板指令与槽位可见性共同更新远端状态。多端仅挂载且没有明确远端动作来源时，读取状态和表单按调用方及视口 ID 排序选择首个适用视口。

远程控制时，`ui.show_dialog` 接受与桌面相同的 DialogSpec 或 `{dialog:DialogSpec}`，格式错误返回 `invalid_params`，不会投递表单。字段 default 可以省略或为 null。boolean 接受布尔值，number 接受有限数值，text、textarea、select、runner、workspace、bot 接受字符串。select 必须提供非空 options，label 和 value 均不能是空白，value 必须唯一，除 null 外的默认项须匹配其中一个 value。必填文本的初值允许为空字符串。宿主定向发送 `kind="dialog"` 和 `params={request_id,dialog}`，等待归属视口调用 `plugins.respond_dialog`，向原插件返回 `{submitted,values}`。视口释放、桥接进程退出或等待满 10 分钟时，原插件收到 `{"submitted":false,"values":{}}`。远程控制期间不会在桌面弹出同一表单。

明确的远端动作调用 `app.navigate({view,plugin_id?,session_id?})` 时，只向发起视口发送 `kind="navigate"`，成功返回 `{}`。内置视图为 `command`、`plugins`、`settings`、`bot_web`。传 `plugin` 时使用 plugin_id，缺省取调用插件自身。也接受裸插件 ID 和 `plugin:<id>`，统一规范化为 `plugin:<id>`。目标须存在、启用并声明 main_view，否则返回 `not_found`。事件外层 plugin_id 是调用插件，内层 params 为 `{view,plugin_id,session_id}`，其中 plugin_id 是目标插件 ID（内置视图为 null），缺省 session_id 为 null。其余来源沿用桌面导航。

事件及其 params 如下。

- `plugins.changed` 携带 `{plugin_id,change,plugin}`。change 为 enabled、state、badge、status_items、session_tags、view_context 或 removed，plugin 为上述摘要。`removed` 携带移除前的最后摘要，订阅方按 `plugin_id` 移除本地缓存和视图。每个主视图各自上报的 `view_context` 为完整 `FocusContext` 或 null，与当前桌面视图无关。上报值变化、会话或工作区失效时更新摘要，停用及进程停止时随 enabled 或 state 事件清空。
- `plugins.view_updated` 携带 `{plugin_id,slot,root}`。成功的补丁只投递 `plugins.view_patched`，载荷为 `{plugin_id,slot,key,node}`。缺失基线时可用 get_views 重新取得快照。
- `plugins.surface_event` 携带 `{plugin_id,surface_id,kind,params}`。kind 为 modal、right_panel、popover、command_tab、dialog、navigate 或 toast。明确的远端动作只投递给发起视口，`app.toast` 也遵循该规则。没有明确远端来源的 toast 使用 surface_id 为 null 的广播。远程来源或来源未知且仅远端挂载时不在桌面打开浮层。有远程目标时桌面返回 unavailable 按成功处理。
- `plugins.webview_event` 携带 `{plugin_id,surface_id,event,params}`，仅定向发给对应桥接方。桌面与远端 WebView 订阅互相独立，子进程 webview.post_message 在任一端投递成功时返回 `{delivered:true}`。

## 内核调用与订阅

下表列出全部内核方法。插件可以操作同一内核中的任意会话，包括由本地用户、其他插件或 Bot 创建的会话。

| 对象 | 方法 |
| --- | --- |
| 工作区 | `core.list_workspaces`、`core.add_workspace`、`core.remove_workspace`、`core.set_workspace_access_mode`、`core.set_workspace_default_runner`、`core.list_workspace_groups`、`core.create_workspace_group`、`core.rename_workspace_group`、`core.delete_workspace_group`、`core.move_workspace`、`core.reorder_workspaces`、`core.reorder_workspace_groups` |
| 会话 | `core.list_sessions`、`core.list_session_changes`、`core.get_session`、`core.create_session`、`core.update_session`、`core.delete_session` |
| 会话标题 | `core.get_title_generation_config`、`core.set_title_generation_config`、`core.generate_session_title` |
| 历史与用量 | `core.list_session_events`、`core.session_timeline`、`core.session_usage`、`core.all_session_usages` |
| 附件存储 | `core.scan_orphan_attachments`、`core.cleanup_orphan_attachments` |
| 轮次与队列 | `core.send_prompt`、`core.submit_follow_up`、`core.list_queue`、`core.remove_queued`、`core.resume_queue`、`core.cancel_session`、`core.cancel_request` |
| 用户控制 | `core.list_pending_questions`、`core.answer_question`、`core.list_pending_approvals`、`core.respond_approval` |
| 执行环境 | `core.get_permission_mode`、`core.set_permission_mode`、`core.terminal_handoff_command`、`core.list_runners`、`core.detect_runners`、`core.list_runner_commands`、`core.list_accounts`、`core.refresh_account` |

`core.list_workspace_groups({})` 返回按 `sort_order` 排列的 `{id,name,sort_order}` 数组。`core.create_workspace_group({name})` 返回新分组，`core.rename_workspace_group({group_id,name})` 改名，`core.delete_workspace_group({group_id})` 把成员移回顶层。工作区有可空的 `group_id` 和组内 `sort_order`。

`core.move_workspace({workspace_id,group_id?,before_workspace_id?})` 将工作区放到同组目标之前，省略目标或传 null 时追加到组尾。省略 `group_id` 或传 null 表示顶层。`core.reorder_workspaces({group_id?,workspace_ids})` 和 `core.reorder_workspace_groups({group_ids})` 接受对应范围内全部 ID 的有序排列。重命名、删除、移动和排序成功时返回 `{ok:true}`。`core.workspace_changed` 同时携带 `workspaces` 和 `workspace_groups`。

`core.list_runner_commands({runner_id,workspace_id,session_id?})` 查询指定工作区和可选现有会话的斜杠命令目录。每项包含 `name`（省略开头的 `/`）、`description`、`source` 及 `kind`（`command` 或 `skill`，默认 `command`）。

`core.create_session` 接受 `managed: bool`，默认 false。传 true 时宿主取调用方插件 ID 固定为 `owner_plugin`，插件不能指定其他归属或事后认领。`origin` 保持原有语义。`host.init`、`core.session_updated` 与会话查询中的 `owner_plugin` 为字符串，缺省或 null 表示主会话。

`core.list_sessions` 与 `core.list_session_changes` 支持 `workspace_id`、`scope`（`all` 全部、`main` 主会话、`plugin` 插件会话）及 `owner_plugin`。插件 RPC 默认 `all`。单传 `owner_plugin` 隐式筛选该插件，和 `main` 同传返回 `invalid_params`。变更按范围筛选后分页，删除墓碑沿用删除前的归属。Bot MCP 的 `list_sessions` 和 `list_session_changes` 默认 `main`，会话元数据始终带 `owner_plugin` 和 `unread`。已知 `session_id` 时仍可调用 `get_session_history`、`send_message` 和 `cancel_request`。

首次升级在 SQLite 事务内按事件顺序取首个符合 `plugin:<id>` 或 `plugin:<id>:…` 的 Prompt 发送者，回填历史会话与变更行。迁移后不再从 sender 推断归属。迁移前已删除且无事件的墓碑无法推断归属。升级后请清空旧列表缓存，从游标 0 重同步，按 `workspace_id + scope + owner_plugin` 独立保存游标。

`list_session_changes` 按递增游标分页返回新增、更新或删除的会话变更，支持可选 `cursor`（默认 0）、`limit`（1–100，默认 50）与 `workspace_id`。创建会话传入 `workspace_id`、`runner_id`、`title`，可同时传 `origin`、`external_session_id`、`model`、`thinking_level`、`service_tier`。更新时将 `title`、`model`、`thinking_level`、`service_tier`、`unread` 中需要修改的字段与 `session_id` 平铺。省略模型或档位字段时沿用现值，传 null 或空白字符串时清除。运行中的会话禁止更新模型和档位。会话摘要和 `core.session_updated` 携带可空的 `service_tier`。会话来源 `origin` 为 `{"type":"local"}` 或 `{"type":"bot","bot_id":"dot"}`。由 Bot 创建或已收到 Bot 指令的会话，其 `has_bot_prompt` 为 true。

子进程和主视图 WebView 均可调用标题接口。`host.init` 快照保持原有结构，初始配置通过 `core.get_title_generation_config({})` 读取。`core.set_title_generation_config({enabled,runner_id?,model?,thinking_level?,service_tier?})` 整体替换并持久化配置。布尔值 `enabled` 必填，其余四项为可空字符串，去除首尾空白后保存，省略、传 null 或空白字符串均清除该项。两个方法均返回生效的 `TitleGenerationConfig`，包含全部五个字段。

`enabled` 默认关闭。开启后，首条有正文的提示可触发自动生成，手动改名的会话受保护。`core.get_session` 返回的 `title_customized` 表示是否手动改名。`core.generate_session_title({session_id?,text?,messages?,runner_id?,model?,thinking_level?,service_tier?,prompt?,max_chars?,apply?})` 显式生成标题，不受开关限制，也不占用会话轮次。

- `messages` 是按顺序排列的 `{role,text}` 字符串对象数组，`text` 会追加为一条用户消息。未提供消息和有效正文时，按 `session_id` 读取最近的会话内容。`prompt` 自定义生成指令，`max_chars` 为正整数，默认 28。
- 优先采用请求指定的执行器，其次是配置的执行器。两者均未指定时优先使用会话执行器，再回退到可用执行器。模型和档位依次采用请求、匹配的配置、同一执行器的会话设置和执行器默认值。
- 返回 `GeneratedTitle` 对象 `{title,applied,runner_id,model}`，其中 `model` 可为 null。`apply` 默认 false。传入 `session_id` 且 `apply: true` 时可覆盖手动标题，成功写回后 `applied` 为 true，并通过 `core.session_updated` 同步新标题。
- 无有效内容或参数格式错误返回 `invalid_params`，会话或指定的执行器未找到返回 `not_found`，无可用执行器返回 `unavailable`，模型调用失败或生成结果为空返回 `internal_error`。

`PermissionMode` 支持 `cli_default`（跟随 CLI 原生）、`read_only`（只读）、`auto_execute`（自动执行）、`full_access`（完全访问）。`core.get_permission_mode` 和 `core.set_permission_mode({mode})` 读取和设置全局默认权限。`full_access` 在 Codex 中允许访问工作区外文件和网络，执行免审批。agy 沿用 `auto_execute` 的行为。系统权限由 macOS 管理，插件可用 `app.open_url({url})` 打开 `x-apple.systempreferences:com.apple.preference.security?Privacy_AppBundles` 引导用户确认「App 管理」授权。

`core.create_session` 和 `core.update_session` 接受可空的 `permission_mode`。创建时省略或传 null 会跟随全局默认权限。更新时省略该字段会保留现值，传 null 会清除覆盖，传 `cli_default` 会显式选用执行器原生权限。会话未运行时可修改权限覆盖。会话摘要、`core.session_updated` 和会话查询携带会话覆盖值，`runner.run_turn.request.permission_mode` 携带新轮次实际生效的权限。

`core.update_session` 显式传入 `unread` 时会同步更新桌面会话列表中的未读蓝点。即使存储中的值相同，宿主也会应用该更新。插件仍通过 `core.session_updated` 收到含 `unread` 的会话摘要。

可同时传入 `unread_request_id`，将未读更新限定在指定轮次。宿主优先比较正在运行的轮次，否则按会话事件的写入顺序取最近一个非空轮次 ID。轮次不匹配或 ID 去除首尾空白后为空时，跳过未读更新，仍处理其他字段并返回会话。省略该字段或传 null 时，直接应用 `unread`。

`core.list_session_events({session_id,before_id?,limit?})` 按 SQLite 写入顺序返回事件。`before_id` 和 `limit` 均省略或为 null 时，沿用完整事件数组。提供任一分页参数时，返回 `{events,has_older,has_newer}`。`limit` 默认 50，取值裁剪到 1–200。省略 `before_id` 时取最新一页，`has_newer` 为 `false`。向前翻页时使用当前页首条事件的 `id` 作为排他锚点，返回该事件之前的最近一页。`has_older` 表示页前还有事件。有效锚点计入页后的事件，即使返回空页，`has_newer` 仍为 `true`。锚点不存在或属于其他会话时返回 `not_found`。

`core.send_prompt({session_id,prompt,sender?,images?,thinking_level?,service_tier?})` 启动轮次并返回 `request_id`。`core.submit_follow_up({session_id,prompt,sender?,images?,mode?,thinking_level?,service_tier?})` 支持 `steer`（默认）和 `queue`，返回的 `outcome` 区分启动、实时插话与排队。`thinking_level` 和 `service_tier` 去除首尾空白后只覆盖该轮，省略、传 null 或空白字符串时沿用会话档位。会话档位为空时由执行器解析默认档位。活跃轮次收到带档位覆盖的追加指令时，指令进入队尾并在新轮次生效，即使 `mode` 为 `steer`。`core.list_queue` 的返回数组及 `core.queue_updated` 的 `queued` 数组中，每条排队指令包含 `id`、`session_id`、`sender`、`text`，并按需携带 `images` 和本轮的 `thinking_level` 和 `service_tier`。

`core.scan_orphan_attachments({})` 要求显式传入 `params: {}`，拒绝省略、null 和未知字段。只读返回 `{token,count,bytes,legacy,unregistered,note}`，后两项计数分别为历史扁平与本库未登记图片。仅在用户确认后调用 `core.cleanup_orphan_attachments({token})`。运行时只接受最近一次扫描的一次性令牌，复核事件、队列、插话、索引与文件变化后处理原候选的子集，返回 `{count,bytes,skipped,reasons}`。macOS 将图片移入废纸篓，bytes 是移入的字节数，清空废纸篓后才释放磁盘空间。检测到同目录其他 SQLite 库或共用默认附件目录的旧库时，跳过历史扁平附件并在 `note` 说明，仍扫描本库托管目录。插件自有目录及无法确认所属库的旧 prompt-attachments 不参与扫描。

问答按 `session_id + question_id` 提交 `answers`，传 null 表示关闭。审批按 `session_id + approval_id` 提交 `option_id`，传 null 表示拒绝。

清单 `subscribe` 设置初始主题。`events.subscribe({topics})` 整体替换订阅，空数组停止推送主题事件，`*` 接收除 `appearance`、`motion`、`focus`、`view_scope`、`updates` 和 `plugins` 外的主题。初始化快照独立于订阅。

| 主题 | 推送事件 |
| --- | --- |
| `updates` | `app.update_changed`（显式订阅） |
| `appearance` | `app.appearance_changed`（显式订阅） |
| `sessions` | `core.session_updated`、`core.session_deleted`、`core.request_persistence_failed` |
| `session_events` | `core.session_event`，含流式正文、思考和工具步骤。另推送 `core.session_activity` 活跃信号 |
| `usage` | `core.usage_updated`。宿主能读取该会话时还向 `sessions` 订阅者推送更新后的摘要 |
| `accounts`、`runners`、`workspaces` | 分别为 `core.account_updated`、`core.runners_updated`、`core.workspace_changed` |
| `queues` | `core.queue_updated`、`core.queue_start_failed` |
| `controls` | `core.question_updated`、`core.approval_updated`、`core.permission_mode_updated`、`core.title_generation_config_updated`。全局默认权限实际改变时发送 `{"mode": "<PermissionMode>"}`。每次成功保存标题配置后，标题事件的 `params` 直接使用与 `core.get_title_generation_config` 返回值相同的五字段对象。 |
| `bots`、`mcp_audit` | 分别为 `bots.status_changed`、`bots.mcp_audit` |

## 执行器、Bot 与宿主

每项 `[[runners]]` 注册为 `<插件 ID>.<执行器 ID>`。清单可声明模型与默认模型、图片、实时插话和账号探测能力，也可用 `commands` 声明静态斜杠命令，或通过 `supports_commands = true` 启用动态发现。

| 方向及帧 | 方法或事件 | 数据 |
| --- | --- | --- |
| 宿主请求 | `runner.detect` | 接收 `runner_id`，返回 `RunnerInfo`，含模型、默认思考档位与 `model_thinking_levels`，可附模型与档位元数据和 `commands` 数组。探测失败时回退至清单信息 |
| 宿主请求 | `runner.list_commands` | 接收 `runner_id`、`workspace_path` 和可选 `external_session_id`。返回该上下文的命令数组 |
| 宿主事件 | `runner.run_turn` | `runner_id` 和完整 `request`，含会话、请求、工作区、权限、原始指令、图片、模型选项及可选运行期环境变量 `request.env`（如 `TETHER_MCP_CONFIG`）。匹配本执行器已知命令时包含 `request.slash_command`，字段为 `{name,arguments,prefix}` |
| 宿主事件 | `runner.steer`、`runner.cancel_turn` | 按执行器、会话、请求定位轮次。插话包含 `steer`，插件可回报 `steer_accepted` |
| 插件请求或事件 | `runner.turn_event` | 三个定位 ID 加带 `type` 的 `event`，可报告原生会话 ID、模型选项、流式内容、工具、用量、账号、问答、审批和终态 |
| 宿主事件 | `runner.control_response` | `response.type` 为 `question` 或 `approval`，附对应 ID 和答复 |
| 宿主请求 | `runner.probe_account`、`runner.terminal_handoff` | 分别返回账号信息或 null、接管命令字符串或含 `command` 的对象。接管请求包含 `external_session_id` |

### 工具与计划快照

`runner.turn_event`、实时 `core.session_event` 和历史 `core.list_session_events` / `core.session_timeline` 共用以下事件数据。新宿主仍可读取只有 tool_name、summary、ok 的旧记录。

- `tool_call` 保留 tool_name、summary、ok，新增可选 call_id、kind、status、locations、content。ToolCallKind 接受 read、edit、delete、move、search、execute、think、fetch、other。内置执行器将未知种类映射为 other。ToolCallStatus 为 pending、in_progress、completed、failed。提供 status 时，前两者的 ok 为 null，后两者依次为 true、false。
- 同轮非空 call_id 标识一次调用。事件为完整快照，locations 是去重后的 ToolLocation 数组（path 和可选 u32 行号 line），content 整组替换。相同快照、终态后的非终态不再追加。无 ID 或空 ID 沿用旧计数和名称、摘要匹配规则。显式 ChatProcessItem 在 `kind: "tool_call"` 下用 **tool_kind** 表示工具类别，避免覆盖原语标签，其余字段相同。工具详情只在过程组展开区展示。
- ToolCallContent 用 type 区分 `text`（text）、`diff`（path、old_text?、new_text?、patch?）、`terminal`（command?、output、exit_code?）。三者均可附 truncated 和 original_bytes。执行器只能提交可展示的文本、文件变化与命令输出，禁止传入凭据、环境变量、原始协议包。不得为补齐输出重新执行命令或读取文件。Bot MCP 仅返回 tool_name、summary、ok，不返回工具详情。
- `plan` 的 entries 为完整 PlanEntry 数组。每项有 content、status（pending、in_progress、completed）和可选 priority（low、medium、high）。同轮只显示最新计划，空数组清空。计划计入首次活动，不计入首次正文，也不进入复制回复。
- 内核先按 UTF-8 边界保留首尾并标记截断，再以相同结果追加 SQLite 和广播。terminal.output 限 32 KiB，diff 各份原文和 patch 各限 64 KiB。工具快照按 JSON 转义后限 128 KiB、32 条正文、128 个位置。每轮正文累计限 1 MiB，超出后保留摘要和简短截断提示。计划最多 100 项。长历史应按页读取，单事件预算不保证任意多轮的整份响应小于 2 MiB。

### 轮次活跃信号

执行器通过 `runner.turn_event` 的 `event: {type: "activity"}` 上报真实协议或工具进展，也接受 `event: {kind: "activity"}`。仅携带外层的 runner_id、session_id、request_id，事件体禁止附带工具原文或其他字段。输出增量被裁剪、快照去重或无可展示内容时仍可上报。不得用定时器模拟活跃。

订阅 `session_events` 或 `*` 的子进程和 WebView 收到 `core.session_activity`，参数仅为 `{session_id,request_id}`。同一请求最多每 5 秒广播一次，正常进度和用量上报会刷新节流时间。该信号不进入 SQLite、历史回放或首字计时。消费者须核对会话和当前请求，不能将心跳间隔作为完成或失败的依据。

### 执行器计时

执行器将本轮指令送出后，可通过 `runner.turn_event` 上报 `event: {type: "turn_dispatched"}`，供宿主区分执行器准备耗时和模型响应耗时。宿主通过 `core.session_usage`、`core.all_session_usages` 和 `core.usage_updated` 提供可选的 `SessionUsage.last_turn_metrics`。各指标可缺省或为 null。执行器省略派发事件时，宿主从本轮开始计时，并省略 `startup_ms`。

| 指标 | 含义 |
| --- | --- |
| `startup_ms` | 内核开始本轮到执行器发出指令的毫秒数 |
| `ttft_ms`、`first_text_ms` | 指令发出到首段输出及首段正文的毫秒数 |
| `duration_ms` | 指令发出到轮次结束的毫秒数 |
| `generation_ms` | 首段输出到轮次结束的毫秒数，扣除工具和等待时间 |
| `tool_and_wait_ms`、`tool_calls` | 工具和等待的毫秒数及工具调用次数 |
| `output_tps` | 按本轮输出 token 和 `generation_ms` 估算的每秒输出 token 数 |
| `output_tokens`、`reasoning_tokens` | 执行器报告的本轮输出 token 数和思考 token 数 |

执行器可在清单 `[[runners]]` 或 `runner.detect` 返回的 `RunnerInfo` 声明以下可选字段。宿主在 `core.list_runners`、`core.detect_runners`、`core.runners_updated` 和 `host.init` 快照中透传这些元数据。

| 字段 | 格式与用途 |
| --- | --- |
| `model_display_names` | 模型 ID 到显示名称的映射。缺少名称时显示模型 ID。 |
| `service_tiers` | 执行器通用档位数组，每项包含字符串 `id`、`label` 及可选的 `description`。 |
| `model_service_tiers` | 模型 ID 到档位数组的映射。模型专属数组覆盖通用数组，空数组表示该模型没有档位可选。 |
| `default_service_tier`、`model_default_service_tiers` | 执行器通用默认档位 ID 和模型 ID 到默认档位 ID 的映射。优先使用模型默认值，默认值须在对应档位数组内。 |

`runner.run_turn.request.service_tier` 携带本轮生效的会话档位或单轮覆盖。值为 null 或字段缺省时由执行器决定。插件可用 `runner.turn_event` 的 `resolved_options` 事件回报 `service_tier`，宿主可回填尚未设定档位且本轮无覆盖的会话。Bot MCP 的 `start_session` 同样接受 `service_tier`，省略时使用所选模型的可用默认档位。MCP 的 `send_message` 接受同名字段作为单轮覆盖。

`[[bots]]` 描述 `id`、`display_name`、配置字段及可选网页入口、网页布局和通知规则。`managed = true` 时，宿主注册连接和断开钩子，通过 `bots.connect`、`bots.disconnect` 调用运行中的插件。托管回调均携带 `{bot_id}`。插件发起的 `bots.*` 交给 `HostBridge::call_bots`。

| 插件请求 | 桌面宿主的返回值 |
| --- | --- |
| `bots.list({})` | `{bots,statuses}`，通过描述符的 `id` 与状态的 `bot_id` 关联。 |
| `bots.connect({bot_id})`、`bots.disconnect({bot_id})` | 完成后返回 `{}`。 |
| `bots.get_config({bot_id})` | `{values,configured_secrets}`，密钥只返回已配置的字段名。 |
| `bots.set_config({bot_id,values})` | 保存后返回相同格式的配置快照。`values` 按字段提供文本、端口整数或用于清除配置的 null。 |

`bots.status_changed` 携带 `{status}`，其中 `status` 必须包含 `bot_id`、`display_name` 和 `state`，可选字段 `detail` 提供连接详情。`bots.mcp_audit` 携带 `{audit}`，其中包含 `bot_id`、`tool_name`、`ok`、`summary` 和 `timestamp_ms`。MCP 目标默认是 `["bots","runners"]`。

升级旧版 v3 插件时请同步替换 RPC、事件名与订阅主题。宿主仍能读取旧清单 `[[brains]]`、MCP 目标 `brains`、设置类型及色调 `brain`。旧图标 `brain` 显示为 `bot`，导航请求中的 `brain_web` 归一化为 `bot_web`。Schema 和新发出的协议帧使用新名称。

`app.secrets_set({key,value})`、`app.secrets_get({key})`、`app.secrets_delete({key})`、`app.secrets_list({})` 按插件 ID 隔离运行时密钥；读取返回 `{value}`，枚举返回 `{keys}`。托管设置 `[[settings]]` 支持文本、多行文本、数字、开关、选项、执行器、工作区和 Bot。密钥值交给密钥存储，设置文件记录普通设置与运行时密钥的键名。插件应避免向 `app.log` 或 stderr 输出密钥。

`app.log({level,message})` 进入插件日志。除远程视口路由外，其余 `app.*`（如内置面板调用的 `app.toast`）以及 `ui.show_dialog`、`ui.pick_path`、`ui.set_right_panel`、`ui.set_command_tab`、`ui.set_popover`、`ui.set_modal` 交给 `HostBridge::call_app`。具体桌面动作由注入的桥接实现决定，默认桥接返回 `unavailable`。

桌面宿主的 `app.open_url({url})` 仅接受 `http`、`https`、`mailto` 和 `x-apple.systempreferences` 协议。使用其他协议时返回 `invalid_params`。

`app.locate_active_session({})` 在侧栏展开并定位活动会话，主区维持当前视图。当前无活动会话时返回 `unavailable`。

`host.init.app` 和 `app.changed.app` 使用严格 v3 `AppState`，包含 `theme` 和可选的 `active_view`、`active_session_id`、`active_workspace_id`。桌面宿主的 `app.get_state({})` 额外返回 `motion_mode` 与 `reduce_motion`。默认档位为 `lively`（灵动），`reduce_motion` 为 `false`。选中 `crisp`（简洁）时为 `true`。

桌面外观使用独立快照，保持上述 v3 帧不变。

- `app.get_appearance({})` 返回 `AppearanceState`，包含 `reading_width`（standard / wide）、`theme_preference`（system / light / dark）、实际 `theme`（light / dark）、原始 `accent_hex`（大写 #RRGGBB）、`motion_mode`、`reduce_motion` 和 `tokens`（CSS 变量名到字符串值的映射）。
- `app.set_reading_width({mode})` 设置并保存桌面 Chat Kit 阅读宽度。默认 `standard` 弹性居中，双侧收起且主区至少 1150px 时放宽至 900px。`wide` 充分利用主区，最大 1180px。返回 `{}`，字段缺失、未知字段或非法值返回 `invalid_params`。变更经 `app.appearance_changed` 同步。
- `app.set_theme({mode})` 接受 `system`、`light`、`dark`。仅 system 跟随系统。`app.set_accent({hex})` 接受六位 #RRGGBB，传 null 恢复墨黑 `#111111`。深色模式下，墨黑和极暗中性色显示为浅银色，`accent_hex` 保留原始选色。渲染时请使用 `tokens` 中的实际颜色。两个设置方法返回 `{}`，字段缺失、未知字段或非法值返回 `invalid_params`。
- 清单或 `events.subscribe` 须显式订阅 `appearance`，子进程和活跃 WebView 分别接收 `app.appearance_changed`，参数与查询结果相同。初值请主动查询。拖动色板只在松手时提交。
- 插件 WebView、内嵌 HTML 和放大窗同步更新样式并在 window 派发 `appearancechange`，detail 为完整快照，独立于协议订阅。保留原有变量及事件。新增 `--tether-accent`、`--tether-accent-fg`、`--tether-accent-text`、`--tether-tint-canvas`、`--tether-tint-island`、`--tether-tint-soft`、`--tether-tint-selected`、`--tether-border-highlight` 和 `--tether-shadow-card` 等。主按钮和强调文字按合成底色校正对比度，可能与原始色值不同。

插件可通过 `app.set_motion_mode({mode})` 切换宿主动画档位。通过清单或 `events.subscribe` 显式订阅 `motion` 后，子进程与活跃 WebView 会收到 `app.motion_changed`，载荷为 `{motion_mode, reduce_motion}`。通配订阅 `*` 不包含此主题。初始值通过 `app.get_state({})` 读取。

桌面宿主的 `app.get_state({})` 还返回 `right_panel: {open, mode, plugin_id}`、`popover` 和 `modal`。`right_panel.open` 表示右侧面板当前是否可见，`mode` 为 `overlay` 或 `docked`，无选定插件时 `plugin_id` 为 null。`popover` 打开时为 `{plugin_id, action_id, mode, pinned}`，其中 `mode` 为 `docked` 或 `overlay`。`pinned` 是 v3 过渡兼容布尔字段，等价于 `mode == "docked"`。`modal` 打开时为 `{plugin_id, title, size}`。两者关闭时各自返回 null。

### macOS 应用更新

- `app.get_update_state({})` 查询当前状态。`app.check_for_updates({})` 启动异步检查，已有检查、下载或安装任务时返回 `unavailable`。`app.set_auto_check_updates({enabled})` 持久化布尔值，默认开启。三个方法均返回当前 `UpdateState`，参数缺失、类型不匹配或包含未知字段时返回 `invalid_params`。
- 没有自定义源时，`source_kind` 为 `default`。若构建时也未注入默认源，启动跳过自动检查。此时 `app.check_for_updates({})` 不发起网络请求，直接返回 `phase="idle"`、`error_code="invalid_source"` 和配置提示。
- 子进程与活跃 WebView 各自显式订阅 `updates` 后收到 `app.update_changed`，`params` 为同一快照，`*` 不含此主题。初值由查询取得。下载进度约每 250 毫秒推送一次，完成时立即更新。
- `UpdateState` 提供本地 `version_name`、`version_code`、`source_kind`（default 或 custom）、`auto_check`、`phase`（idle、checking、current、available、downloading、ready、installing）、可空的 `available_version_code` 和 `file_size`、已收字节数 `received`、`can_install`、可空的 `error_code` 和安全文案 `summary`。失败时检查回到 idle，下载回到 available，安装准备回到 ready。ready 且 can_install 为 false 时只提供手动核实入口。
- 安全豁免：`custom_url` 和 `effective_url` 可能含私有地址或访问参数，插件不能读取或改写更新源。快照省略下载地址、清单自由文本、本地路径与原始错误。下载、在 Finder 显示安装包、安装及重启仅由用户在桌面确认，避免插件替换运行中的宿主或触发退出。

## 系统提醒、会话点击路由与静默规则

桌面宿主接受 `app.notify({title,subtitle?,body?,action_id?,payload?,suppress_when_view_active?})`。标题必填，前四个字段均为字符串，正文默认空字符串，payload 可为任意 JSON。系统提醒开关关闭时返回 `unavailable`。可选的 `suppress_when_view_active` 默认为 `false`，非布尔值（包括 `null`）返回 `invalid_params`。设为 `true` 时，若桌面窗口已激活且当前主视图属于调用插件，宿主静默返回 `{}`。窗口在后台或正在查看其他主视图时照常请求发送。成功返回 `{}` 不保证系统授权或实际送达。省略 action_id 或仅含空白时点击无动作。否则点击向原插件派发 `ui.action`，携带 `{action_id,payload,source:"notification",slot:null}`，缺省 payload 为 null。插件不可用或派发失败时显示警告。这类通知无需声明会话路由。

具有顶层 `entry` 且使用 `activation = "startup"`（默认）的插件可设置 `entries.session_notifications = true`（默认 false）。只有该插件的子进程可以发送以下请求，未声明能力或从桌面、远程 WebView 直接调用均返回 `forbidden`。

```json
{"id":1,"method":"ui.set_session_notifications","params":{"items":[{"session_id":"s1","action_id":"open_topic","payload":{"topic_id":"t1"},"subtitle":"项目群"}]}}
```

- 请求按接收顺序全量替换本插件路由，返回 `{"ok":true}`。传入 `{"items":[]}` 清空。`session_id` 必填且同批唯一。`session_id`、`request_id`、`action_id`、`subtitle` 均按去除首尾空白后的字符串处理，不能传空白、空串或 `null`。`subtitle` 可省略，`payload` 可为任意 JSON。参数或条目含未知字段、字段无效或同批会话重复时返回 `invalid_params`，保留原表。
- 省略 `request_id` 时匹配该会话的所有请求，包括没有请求 ID 的事件。提供时只匹配请求 ID 完全相同的事件。等待回答和等待确认分别使用问题和审批记录的请求 ID。
- `suppress_events` 默认为空数组，可列出 `completed`（完成）、`failed`（失败）、`question`（等待回答）、`approval`（等待确认），不得重复。列出的事件不发送提醒。只有列全四种事件时才可省略 `action_id`。
- `suppress_when_view_active` 是可选布尔值，默认为 `false`。设为 `true` 时，窗口已激活且当前主视图属于命中插件就静默，与 `app.notify` 的视图判断一致。
- 路由只在进程内存中有效，停止、崩溃或重启时清空，启动后需重新上报。桌面停用时立即停止匹配，重启进程后需要重新上报。远程摘要 entries 仅公开能力声明，更新路由不会触发 `plugins.changed`，也不会广播明细。
- 会话完成、失败、等待回答、等待确认仍遵循原有提醒开关与可见性规则。宿主按插件 ID 字典序遍历已启用、运行中且声明能力的插件。会话或请求不匹配时继续查找。首个匹配项决定是否发送及点击动作，静默时也立即结束匹配。发送时若提供 `subtitle` 则替换副标题，其余文案不变。未命中时点击打开原会话。
- 点击使用发送时保存的插件、动作和 payload，冷启动等待首次目录同步。目标仍启用、运行且声明能力时按上述 notification 来源派发，无需等待路由重新上报。插件缺失、停用、退出、撤销声明、后台不可用或派发失败时打开原会话，原会话已删除时显示提示。派发成功仅表示动作已入队。

## 视图作用域

- 声明 main_view 的插件用 `app.set_view_scope({scope_id?,workspace_id?,session_ids?,artifact_paths?})` 完整替换自己的作用域，返回 `{ok:true}`。空对象清空。仅保留存在且与指定工作区一致的会话。任何插件或 WebView 使用 `app.get_view_scope({})` 获取当前 `{view,scope_id,workspace_id,session_ids,artifact_paths}`。两个单值 ID 可为 null，列表默认空。显式订阅 `view_scope` 后，有效快照变化时收到 `app.view_scope_changed`，params 直接是新快照。
- 指挥台 view 为 command，scope_id 为当前会话 ID，session_ids 仅含当前会话。无会话时分别为 null 和空数组。插件主视图 view 为 `plugin:<id>`，辅助标签不改变这个值。群聊按 `topic:<topic_id>` 合并该话题历史和执行会话，按最新顺序上报最多 256 个去重的持久图片路径。
- artifact_paths 仅保留规范绝对常规文件，来源限已注册工作区、所列会话持久化的 Prompt.images、上报方 data_dir。正文路径没有授权效力。当前作用域还可按需核验所列会话的 Prompt.images 原路径，不要求将这些路径重新广播。当前作用域为两个文件授权 RPC、app.quick_look、plugins.read_local_image 提供额外的单文件权限。切换作用域后旧临时授权失效，返回原视图可查询其最近上报并重新申请。删除会话或工作区时清理关联数据，停用、退出或重启清空上报。FocusContext、FileContext 和 PluginRemoteSummary.view_context 均不携带作用域产物。

## 业务焦点

`FocusContext` 为 `{view,workspace_id,session_id,runner_ids}`。workspace_id 和 session_id 可为 null，执行器列表缺省为空数组。业务焦点与键盘焦点分离，搜索、输入、临时检视器、浮卡和弹窗不改变业务焦点。保留 `PluginAppState` 及 `app.changed` 的原有含义和字段。

- `app.set_view_context({workspace_id?,session_id?,runner_ids?})` 仅允许声明 `main_view` 的调用方替换自己的业务上下文，返回 `{ok:true}`。省略字段清空相应值，空对象清空业务字段。会话存在时推导所属工作区，指定不一致的工作区返回 `invalid_params`，缺失对象返回 `not_found`。切走不影响其他视图，返回时使用最近上报，停用、停止、崩溃或重启时清除。删除会话时清除对应 session_id，删除工作区时同时清除 workspace_id 和关联 session_id，后台视图同样生效。
- `app.get_focus_context({})` 返回完整快照。指挥台使用活动会话与其所属工作区，无会话时使用草稿工作区。两种情况下 runner_ids 均列出当前所有可用执行器的 ID。插件主视图的 `view` 为 `plugin:<id>`，只使用自身上报值。未上报、设置、插件管理、Bot 网页均不借用指挥台业务字段。
- 子进程及活跃 WebView 显式订阅 `focus` 后，仅当有效快照改变时收到 `app.focus_changed`，其 `params` 直接为完整快照。初始值使用查询获取。远端仍遵循 V1 的共享应用上下文约定。

## MCP 工具、资源与事件

桌面宿主启用每会话凭据时，Runner 端点按每次请求的 Bearer 凭据确定调用方。`mcp.call_tool` 和 `mcp.read_resource` 的 `caller` 为调用方 Tether `session_id`，`caller_target` 仍为 `"runners"`。`mcp_audit` 主题中对应的 `audit.bot_id` 记录同一 `caller`。静态凭据端点和 Bot 端点继续使用服务配置的身份。会话归属和端点权限不提供同一 macOS UID 下进程间的系统级隔离。

`mcp.register_tools({tools})`、`mcp.register_resources({resources})` 和 `mcp.register_events({events})` 分别替换本插件的工具、资源和事件目录。每项可指定 `targets`，缺省或空数组继承清单 `[mcp].targets`，默认同时面向 `bots` 和 `runners`。进程退出或停用时宿主撤销注册并通知客户端刷新工具与资源列表；每次启动分配递增的 `instance_id`，宿主拒绝过期实例的注册与发射，旧进程退出不会清除新实例的目录。`mcp.call_tool` 和 `mcp.read_resource` 的 `caller_target` 由宿主按实际 MCP 端点绑定，值为 `bots` 或 `runners`，不能从 `caller` 名称或工具参数推断。

`mcp.register_tools` 中的每项工具声明（`ToolSpec`）包含 `name`、`description`、对象类型的 `input_schema`，可选 `targets`、`timeout_ms`（1000 至 600000，默认 30000）和行为提示对象 `annotations`。外部名称为 `<插件 ID>.<name>`。

`annotations` 仅接受下列可选布尔字段。Bot 和执行器的 MCP `tools/list` 只返回已声明的提示，保留显式的 `false`。省略整个对象时，结果也省略 `annotations`。提示由插件提供，不改变权限、审批或参数校验。

| 插件字段 | MCP 字段 | 设为 `true` 的含义 |
| --- | --- | --- |
| `read_only_hint` | `readOnlyHint` | 工具不会修改环境 |
| `destructive_hint` | `destructiveHint` | 写操作可能破坏已有数据 |
| `idempotent_hint` | `idempotentHint` | 以相同参数重复执行写操作不会产生额外影响 |
| `open_world_hint` | `openWorldHint` | 工具可能与外部系统交互 |

宿主校验参数后发送 `mcp.call_tool`，携带 `call_id`、`caller`、`caller_target`、局部 `tool_name`、`arguments`。插件返回 `content` 和可选 `structured_content`。调用被放弃时宿主通过 `mcp.cancel_tool({call_id})` 通知插件，可用 `mcp.tool_progress` 回报进度。

资源按 URI 定位，声明包含 `uri`、`name` 和可选的说明、MIME 类型、目标。宿主请求 `mcp.read_resource({caller,caller_target,uri})`，响应包含 `contents` 数组，内容项提供 `uri` 及可选 `mime_type`、`text` 或 `blob`。资源读取超时为 15 秒。

### 插件事件注册与发射

`mcp.register_events({events})` 和 `mcp.emit_event` 的参数均拒绝未声明字段（`deny_unknown_fields`）。

- `mcp.register_events({events})` 全量替换当前实例的事件目录，成功返回 `{count}`。每项事件声明（`EventSpec`）拒绝未声明字段，包含：
  - `name`：必填，长度 1 至 64 字节，仅允许 ASCII 字母、数字、`_` 和 `-`，同一批次内不得重复；对外暴露名称为 `<plugin_id>.<name>`。
  - `description`：必填，去除首尾空白后非空，最多 2048 个字符。
  - `input_schema`：必填，顶层 `type` 须为 `"object"` 的 Draft 2020-12 对象 Schema，用于校验订阅端 `events/subscribe` 传入的 `arguments`。
  - `payload_schema`：必填，顶层 `type` 须为 `"object"` 的 Draft 2020-12 对象 Schema，用于校验 `mcp.emit_event` 传入的 `data`。
  - `targets`：可选数组（元素为 `"bots"` 或 `"runners"`）或 `null`；省略、为 `null` 或为空数组时继承清单 `[mcp].targets`（默认 `["bots", "runners"]`）。
- `mcp.emit_event({name, event_id?, timestamp_ms?, data})` 向内核事件总线发布已注册事件，成功返回 `{event_id}`：
  - `name`：必填，须为当前实例已注册的局部事件名。
  - `event_id`：可选字符串或 `null`；长度 1 至 128 字节，仅允许 ASCII 字母、数字和 `.`、`_`、`:`、`-`；省略时宿主自动生成 `evt_<UUID>`。
  - `timestamp_ms`：可选 `i64` 毫秒时间戳或 `null`；省略时取宿主当前 UTC 毫秒时间戳。
  - `data`：必填 JSON 对象，须通过对应事件的 `payload_schema` 校验。
- 停用、停止、崩溃或被新实例替换后，旧实例立即失去事件注册与发射权限，且已有事件目录会被清理；已投递中的任务在每次发送前复核事件是否仍处于注册态。

### Bot MCP Events Webhook 线协议

Bot 侧面向绑定了可信 `SubscriptionPrincipal` 且 `target == "bots"` 的 MCP 服务开放 MCP Events（一期不持久化事件队列或提供游标重放）：

- **两代能力发现**：当请求主体通过鉴权且事件服务启用时，宿主在 `initialize`（兼容有限 SSE 响应并保留预热帧及分隔符）与 `server/discover` 的响应 `result.capabilities` 中注入 `events: {}`。
- **三大方法**：
  - `events/list`：接受可选 `cursor`（`null` 或字符串），返回 `{events}`，每项包含 `name`、`description`、`delivery: ["webhook"]`、`inputSchema`、`payloadSchema`。
  - `events/subscribe`：接受 `name`、`delivery: {mode: "webhook", url, secret}`、可选 `arguments`（按已注册 `inputSchema` 校验）和可选 `ttlMs`（缺省 7 天，`null` 为 30 天，数值限幅 60 秒至 30 天）。`url` 须为公网 HTTPS 地址（拒绝内网/回环/保留段、用户信息、fragment、反斜杠及控制字符）；`secret` 须为 `whsec_` 前缀的标准 Base64 编码密钥（解码后 24 至 64 字节）；单主体活跃订阅上限为 64 条。首次验证（缓存 TTL 10 分钟）会向回调发送 `{type: "verification", challenge}` 并要求在 16 KiB 响应体内回显一致的 `challenge`。成功返回 `{id, refreshBefore, cursor: null, truncated: false}`（`refreshBefore` 为 RFC 3339 时间戳）。
  - `events/unsubscribe`：接受 `name`、`delivery: {mode: "webhook", url}` 和可选 `arguments`，按调用方 `SubscriptionPrincipal` 与派生的订阅 ID 幂等移除，返回 `{}`。
- **Webhook 投递契约**：
  - 请求体 envelope 为 `{eventId, name, timestamp, data, cursor: null}`，其中 `timestamp` 为 RFC 3339 UTC 字符串；序列化后超过 **256 KiB（262144 字节）** 的事件会被丢弃并记录审计。
  - 请求头包含 `content-type: application/json`、`X-MCP-Subscription-Id` 及 Standard Webhooks 头：`webhook-id`、`webhook-timestamp`（秒级 Unix 时间戳）、`webhook-signature`（`v1,<Base64(HMAC-SHA256(secret, "{id}.{timestamp}.{body}"))>`；密钥轮换后 5 分钟宽限期内以空格分隔同时附带新旧签名）。
  - 出站请求禁用重定向与内置自动重试，单次超时 10 秒，并沿用系统代理策略（支持跨协议显式代理环境变量优先与 `NO_PROXY`）。投递失败按最多重试 4 次（总计 5 次）退避：`410` 立即按版本清理订阅，`429` 尊重 `Retry-After`（上限 60 秒），`5xx` / 网络错误 / 超时指数退避（1s、2s、4s、8s）。
- **脱敏审计**：`events/subscribe`、`events/unsubscribe`、`events/verify`、`events/deliver`、`events/drop`、`events/cleanup` 会写入 `BotAuditEvent` 并经 `mcp_audit` 主题广播；摘要仅记录结果、HTTP 状态或原因码，严禁写入回调 URL、签名密钥或事件载荷原文。

## GPUI 视图与微型入口

以下字段均为 v3 可选扩展。

- 桌面端 `app.navigate({view:"settings", section?, plugin_id?})` 支持 `general`、`runners`、`bots`、`plugins`。省略两个字段保留原位置。提供 `plugin_id` 时优先定位对应的插件设置卡。目标没有托管字段且当前没有自定义设置内容时返回 `not_found`，无效分区返回 `invalid_params`。
- 清单顶层 `settings_section_position = "top" | "bottom"` 决定 `settings_section` 在托管表单上方或下方，默认 `bottom`。
- `button.menu_items` 为单层菜单数组。每项必填 `label` 和 `action_id`，可选 `icon`、`tone`、`disabled`（默认 false）、`payload`。非空菜单取代按钮默认点击行为，选择可用项后以该项动作和载荷派发原槽位的 `ui.action`。按钮本身可省略 `action_id`。
- `box` 或 `row` 设置 `reveal_on_hover: true` 时，在父级 `box`、`row`、`column`、`card`、`section` 悬停时淡入，保留布局占位。缺省常显。
- `chat_message.card_tone` 复用 `ChatMessageTone` 语义色，绘制淡色底和 1px 边框。可选的 `card_tint` 用于指定强调色来源。`avatar` 优先取发送者图片的代表色，图片不可用时依次回退到生成头像配色和 `card_tone`，连续消息沿用同一取色规则。`accent` 使用当前主题重点色。`appearance` 或 `card_tone` 为 `danger` 或 `warning` 时忽略 `card_tint`。`actions_visibility: "hover" | "always"` 控制动作栏，默认常显，悬停模式在左下角显示。时间随发送者显示在卡片上方。
- `composer_footer` 的 `StatusItem.active` 默认 false，为 true 时使用选中色高亮。

九个槽位是 `left_sidebar`、`main_view`、`main_header`、`header_tools`、`command_tab`、`popover`、`right_panel`、`settings_section` 和 `modal`。`entries.rail.target` 指向主区或右侧面板。`sidebar_mode` 可取 `plugin`、`sessions`、`none`，缺省时有 `left_sidebar` 槽位即使用插件侧栏，否则使用会话列表。`main_layout` 和 `hide_host_header` 仅在 `target = "main_view"` 时允许配置。默认布局 `scroll` 由宿主提供外层滚动，`fixed` 让主内容铺满视口并由内部 `scroll` 节点管理滚动。`hide_host_header = true` 隐藏宿主的插件标题栏，配合 `fixed` 时同时移除外层内边距。省略或设为 `false` 时保留原有内边距，并在未声明 `main_header` 时显示宿主标题栏。`menus.session` 和 `menus.message` 可声明上下文菜单。

`main_header` 需要同时声明 `main_view` 和 `entries.rail.target = "main_view"`。该槽位随插件自己的主视图显示和隐藏，并接收对应的 `ui.slot_state`。宿主在主列顶部提供 40px 高、带底部分割线的通栏，内容由 `ui.render` 或 `ui.render_patch` 管理。槽位内容应能放入通栏高度，声明式内容可自行设置水平内边距。首帧到达前显示插件标题，混合 WebView 的紧凑提示在顶栏右侧显示。顶栏内的 `popover_trigger` 和 `right_panel_trigger` 参与宿主点击判定，动作以 `slot: "main_header"` 派发。该槽位可与 `hide_host_header = true` 和 `main_layout = "fixed"` 一起使用，主内容区的外层内边距仍由这两个字段控制。纯前端 WebView 插件继续只声明 `main_view`，混合 WebView 插件可通过子进程渲染 `main_header`。

`header_tools` 与 `main_header` 的主视图和导航声明要求相同。它随主视图挂载至顶栏右侧，事件携带实际来源槽位。插件可在 `header_tools` 中用 `button` 或可点击 `box` 的 `action_id` 对应自己的上下文入口 ID，宿主不再重复生成该入口按钮。每次渲染只消费一次 `context_actions`，按 header_tools、main_header、顶栏末尾的顺序回退。未声明该槽位的旧插件沿用原布局。

仅声明 `right_panel` 的插件可设置清单顶层整数 `right_panel_width`，范围 280 到 720px，缺省 280px。右侧面板贴齐窗口右缘，和窗口等高。左边缘可拖拽调宽，宿主在运行期间按插件记忆宽度，窗口较窄时限制实际宽度。声明了该槽位的插件的顶栏 `action` 按钮也计入面板触发区。扣除左侧导航、当前可见的次级侧栏和右侧面板后，主区至少剩 640px 时自动使用 `docked`，其余宽度使用 `overlay`。覆盖模式可通过点击面板、关联菜单和触发区之外的位置或按 Escape 收起。

声明 `command_tab` 的插件可调用 `ui.set_command_tab({open,title?,icon?,badge?,badge_tone?,focus?,target_view?})`。未声明时返回 `forbidden`。target_view 默认 command，保持指挥台打开与返回来源行为。current 优先使用当前支持辅助标签的视图，否则回退指挥台。open 为 true 打开或更新，标题默认插件名，图标用宿主图标名，角标颜色沿用 tab_strip。focus 默认 true，false 只更新标签。open 为 false 移除目标视图的标签，关闭后台标签不切换视图或活动标签。

指挥台和声明 `entries.rail.context_actions = true` 的插件主视图各自保存标签、顺序和激活状态。宿主升格与 `ui.set_surface({mode:"tab",open:true})` 优先在当前支持的视图打开，modal_full 仍优先原地弹窗。宿主将辅助标签追加在 main_header 首个 tab_strip 后，缺省时在工具区左侧显示紧凑标签条。辅助标签操作不触发插件话题事件，选中原话题先退出辅助页。激活时挂载 command_tab，收起业务浮卡与同插件共享网页右栏。可见性沿用 `ui.slot_state({slot:"command_tab",visible})`。桌面 `app.get_state({})` 的 command_tabs 仅返回当前视图的 `{plugin_id,title,active}` 数组，远端各 surface_id 独立。

`diff_editor` 为原生文本对比控件。必填 `path`（非空路径，只用于标识和语言推断）、`original` 和 `modified`（可为空的字符串）。可选 `key`、`language`、`revision`（非负整数）、`mode`（默认 `split`）、`read_only`（默认 false）、`soft_wrap`（默认 false）、`grow`（默认 true）。双栏左侧只读，右侧编辑，空白行用于对齐。`unified` 仅展示可编辑全文，删除处在行号旁提示。只读且修改后为空的删除文件显示标红原文。同一插件在不同槽位使用相同 `key` 时共享编辑器，跨槽位移动和切换模式保留本地编辑、光标、滚动位置及撤销历史。同帧同时展示时，第二个槽位使用独立实例。未指定 `key` 的控件只在当前槽位按节点位置复用。

同一编辑器的 `revision` 应跨槽位、跨文件单调递增。当两帧都有版本号时，较旧帧仅应用 `mode`、`soft_wrap` 和 `grow` 等布局属性，保留最新文档、已保存基准和动作载荷。同路径同版本的重绘不会覆盖本地编辑，也不会重复确认。切换路径时加载新文档。

可选 `sync_mode` 决定如何应用新版本。插件应在保存成功或主动重载时递增 `revision`。

- `auto`（默认）加载新版本的 `original` 和 `modified`，清除脏状态。
- `save_ack` 在同路径版本递增时确认保存。插件应回传实际写入的 `modified`。宿主更新已保存基准和原文，保留工作副本、光标、滚动和撤销历史，并立即向 `change_action_id` 报告一次新版本的脏状态，即使布尔值未变。需要据此切换工作区时，应等待匹配该路径和版本的 `reason: "save_ack"`，并检查 `dirty: false`。
- `reset` 用于放弃草稿并强制重载。新版本总是以 `modified` 替换工作副本并清除脏状态，即使它与此前某次保存请求的内容完全相同。

`change_action_id` 同时上报 `hunk_count`（最近一次完成计算的变更块数，首次计算前为 0）、`hunk_index`（从 1 开始，尚未跳转、编辑、手动移动光标或无变更时为 null）和 `reason`。脏状态翻转或放弃为 `dirty`，仅移动光标为 `cursor`，保存确认独占 `save_ack`，后台比对完成和变更块跳转为 `hunk`。旧宿主可能省略新增字段。等待保存时只允许同路径同版本的 `save_ack` 结束确认等待，不能用 `hunk`、`cursor` 或 `dirty` 解除等待。载荷见协议 Schema 的 `DiffChangePayload`。

`button` 可同时设置 `diff_action: "save" | "discard" | "next_hunk" | "prev_hunk"` 和 `diff_key`（同插件共享编辑器的 key），无需按钮 `action_id`。保存与 Cmd+S 共用编辑器的 `save_action_id` 及实时全文，放弃将工作副本恢复到最近确认的 `modified` 并报告状态。未挂载过的编辑器不执行操作。只读编辑器仅禁用保存和放弃。聚焦任一栏时可用 ⌥↓ / ⌥↑ 向后或向前循环跳转，首次从光标行（含）开始。相邻变更合并为一块，双栏纯删除定位左侧原文，单栏定位删除边界，整文件只读删除定位原文。软换行不改变块编号。

可选 `save_action_id` 在编辑区 Cmd+S 时派发 `ui.action`，槽位来源为 `source: "slot"`，载荷覆写 `path`、`content`（修改后的全文）、`revision`。可选 `change_action_id` 在相对已保存基准的脏状态翻转或编辑侧光标移动时立即派发，保存确认时也按新版本立即派发，覆写 `path`、`dirty`（布尔值）、`revision`、`line` 与 `column`（行列从 1 开始，列按 Unicode 标量计）。两者保留对象 `payload` 的其他字段，非对象按空对象处理，未给版本时发送 null。宿主不读取或写入该路径，插件负责保存。编辑后仅差异计算防抖约 100ms，后台计算超过预算或变更行过多时可省略词级高亮。可用图标包括 `file-diff`、`maximize-2`、`panel-right`、`columns-2`、`rows-2` 和 `wrap-text`（软换行，也接受 `text-wrap`）。

有主视图的插件管理自己的持久辅栏，无主视图的工具可在指挥台管理持久辅栏。在其他插件主视图打开右栏时，宿主自动将其作为检视器，保留原辅栏。

声明 `right_panel` 的插件可调用 `ui.set_right_panel({open, mode?, role?})`。默认以 `role = "panel"` 操作持久辅栏。`open: true` 选中调用方并打开面板。停用、未声明槽位或不适用的视图时返回 `unavailable`。`open: false` 在当前选中调用方或没有选定插件时关闭面板。兼容旧版调用中的可选 `mode` 字符串 `overlay` 或 `docked`，宿主统一按窗口宽度自动决定模式。

`role = "inspector"` 允许在 Bot 网页以外的视图临时借用右侧区域。最多同时有一个检视器，替换时不叠栈。调用方已占据打开的持久辅栏时，检视器请求直接复用该辅栏，单次关闭即可收起。已打开的 Inspector 不因业务焦点变化而被强制自动关闭，用户可继续查看当前内容或手动关闭。持久辅栏保留原有控件和滚动状态，恢复时必须仍有效。省略 role 关闭时优先关闭调用方自己的检视器，否则按原持久辅栏归属处理。显式 role 只关闭对应层。关闭按钮、覆盖模式下的 Escape 或外部点击仅关闭最上层。切换主视图清除检视器，按一级视图分别暂存持久辅栏。桌面 `app.get_state.right_panel` 反映物理上可见的一层，检视中附加 `role:"inspector"`。声明式检视器只遮挡底层 WebView，保留挂载、事件、DOM 与文件授权。仅当检视器需要其他插件的 WebView 时才切换单实例网页。关闭时不恢复与已激活网页标签或主视图冲突的持久辅栏。

打开或切换右侧面板的 `button` 和可点击 `box` 可声明 `right_panel_trigger: true`（默认 `false`）。宿主将该控件视为关联触发区，点击时保留右侧面板的当前状态，并照常向插件发出 `ui.action`。插件可在处理动作时调用 `ui.set_right_panel`。禁用的按钮和省略 `action_id` 的 `box` 按普通外部区域处理。

清单顶层 `panel_header` 默认为 `true`，宿主提供右侧面板标题、关闭按钮及声明式内容的外层滚动。设为 `false` 后，插件须自行提供关闭入口（如 `ui.set_right_panel({open:false})`）。桌面宿主在内容就绪后移除通用顶栏、外层内边距与外层滚动，插件可用 `grow: true` 的根容器组织固定顶栏和内部 `scroll`。边缘缩放与底部形态切换仍由宿主提供。占位、加载失败、崩溃或需要在 WebView 顶栏显示通知时保留宿主顶栏和关闭按钮。

桌面右侧业务浮卡 `popover` 的停靠和悬浮宽度统一为 340px，极窄视口仍限制最大宽度。清单 `popover_size` 保留兼容，桌面仅系统浮卡按 `sm`、`md`、`lg` 分别使用 260、288、340px。扣除左侧导航栏、可见的次级侧栏、卡片及右侧 12px 留白后，主区至少有 640px 时，卡片停靠在主内容区右侧，与主内容共享顶栏下方的宽度。指挥台顶栏、插件主顶栏、默认插件标题栏和独立 WebView 提示条均横跨主列，卡片顶部距离顶栏底部 6px。停靠与悬浮两种模式的卡片顶部均位于窗口内容区的 46px 处，隐藏顶栏的插件视图、插件管理页和设置页同样使用该位置。停靠态在窗口缩至阈值以下时关闭，点击外部或按 Escape 时保留。空间不足时打开浮卡会悬浮在右上角，可点击外部或按 Escape 关闭。触发区和槽位内的下拉控件可继续交互。拉宽到阈值时，已打开的业务浮卡自动停靠。卡片随内容定高且支持滚动。停靠态和悬浮态的高度上限分别为 560px 和 480px，随视口高度进一步收窄。

`[[entries.header_actions]]` 通过 `placement` 和 `requires` 声明入口，宿主统一渲染图标、提示、角标与选中态。

- `placement = "system"` 的入口固定在左导航栏设置按钮上方，不能声明 `requires`。系统浮卡在左下角紧邻入口向上展开。仅系统浮卡始终悬浮，不自动展开或停靠，不关闭持久辅栏或检视器，也不修改业务浮卡的停靠记忆。Bot 网页拒绝打开插件浮卡。
- `placement` 默认 `context`。有主视图且无需求的入口只属于自己的主视图。其余入口属于上下文工具，指挥台显示满足所有需求的工具。可选 `requires` 数组中 `workspace`、`session` 分别要求有效工作区、会话，`runners` 要求非空执行器列表，不能重复。
- 仅 `entries.rail.target = "main_view"` 可设置 `context_actions = true`，默认 false。开启后默认在主视图标题栏最右侧显示符合该视图业务焦点的外部工具。外部业务浮卡与指挥台遵循相同规则，宽窗停靠、窄窗悬浮，与持久辅栏和检视器互斥。业务焦点不再满足 `requires` 时，宿主关闭对应浮卡。设置、插件管理和 Bot 网页不显示业务工具。

可选的入口范围与形态字段保持协议版本 3。省略时沿用旧推导。

- `scope = "view_local"` 需要 main_view，只有 `plugin:<本插件 ID>` 可见。`context` 允许指挥台和接受上下文工具的主视图。`global` 仅限系统入口，仍排除 Bot 网页。`views` 是精确视图名白名单，只能收窄范围，不能跳过 requires。
- `surfaces` 是非空、无重复的形态列表。默认 card、panel、tab 依次要求 popover、right_panel、command_tab 槽位。系统浮卡仅支持 card。popover 动作须包含 card。旧清单按入口模式和已有槽位推导。action 仍只派发动作，由插件决定是否打开。
- 入口布尔字段 `auto_dock` 默认为 true，仅影响 placement 为 context 且支持 card 的浮卡。设为 false 后宽窗不自动展开，手动打开仍可停靠，系统浮卡不受影响。
- 入口字段 `fullscreen_mode` 默认为 `"command_tab"`。设为 `"modal_full"` 时必须显式设置 `scope = "view_local"`，在 `surfaces` 中包含 `tab`，在 slots 中同时声明 `main_view` 和 `modal`。该入口的 tab 在原主视图使用全尺寸 modal，无需 command_tab。旧 `ui.set_command_tab` 仍须声明真实 command_tab。
- 升格全屏时 `ui.surface_changed.mode` 和 `right_surface.mode` 为 `tab`，`ui.slot_state.slot`、内容渲染和动作来源槽位为 `modal`。桌面通过 Esc、遮罩、关闭按钮、`ui.set_modal` 或 `ui.set_surface` 关闭时恢复同一入口原有的 panel 或 card，直接打开则返回主视图。切换视图、入口失效、插件停用或退出时丢弃来源。普通 `ui.set_modal` 即使尺寸为 full 也不绑定入口。
- `ui.set_surface({entry_id?, open, mode?})` 只操作调用方声明的入口，按形态筛选后仍有多个候选或无匹配时返回 `invalid_params`。缺省 mode 优先沿用当前形态，桌面其次使用本视图该入口的形态偏好，最后按声明顺序选择。重复打开同一目标幂等，关闭只影响匹配目标。旧的三个槽位控制方法继续可用。
- `app.get_state.right_surface` 为 null 或 `{plugin_id,entry_id,mode,visible}`，没有关联入口的旧槽位 entry_id 为 null。检视器优先于持久辅栏，业务浮卡与当前标签按实际可见性投影。旧 popover 优先投影系统浮卡，关闭后显示业务浮卡。系统浮卡有独立触发区和覆盖层，Escape 在模态框之后、业务浮卡和面板之前处理。
- `ui.surface_changed({entry_id,mode,visible})` 是单向通知，插件据此刷新内容，不应回调打开方法。桌面按入口变化通知进程和当前页面。远程按来源视口向进程和对应活跃网页通知，不向其他页面转发。共享进程应以入口和当前操作来源处理，不能据此推断其他视口已关闭。`ui.slot_state` 仍按所有视口首次挂载和最后卸载聚合。
- 远程沿用 Desktop、Remote、Unknown 来源路由，按视口和入口映射物理槽位。`PluginRemoteSummary.entries.header_actions` 透传 auto_dock 和 fullscreen_mode。modal_full 升格向发起视口投递 `kind:"modal",params:{open:true,size:"full"}`，用 modal 回执可见性。迁移先关闭旧槽位再打开新槽位。`right_panel.mode` 保留 overlay / docked 布局语义。

宽窗首次进入视图或恢复停靠条件时，宿主从满足业务焦点和宽度要求的动作中自动展开一张业务浮卡，并派发一次对应的 `ui.action`。优先恢复当前视图最近打开的动作，其次选择该插件主视图的私有浮卡，同优先级按插件 ID 和清单顺序选择。已有浮卡、右侧面板、插件弹窗或表单可见时暂停自动展开。

支持辅助标签的视图激活任一插件 `command_tab` 时收起业务浮卡。活动插件标签页期间，跨视图返回或窗口拉宽均不自动恢复、展开或停靠业务浮卡，适用于同插件和其他插件。切回普通会话或原主视图后恢复原自动停靠策略。系统浮卡仍独立控制。

指挥台活动标签绑定的浮卡入口显式支持 `card` 时，再次点击同一高亮顶栏图标或调用 `ui.set_surface({open:true,mode:"card",entry_id})` 会退出活动标签并打开该入口的浮卡。由插件主视图升格时沿用原有来源返回规则。标签底部保留该插件匹配入口的状态胶囊和带 `popover_trigger: true` 的自定义胶囊，后者仍由插件响应动作并调用 `ui.set_popover` 或 `ui.set_surface`。

主动关闭业务浮卡后，宿主保留该视图的动作偏好并暂停自动展开。再次显式打开业务浮卡会解除当前视图的暂停状态。从不可停靠变为可停靠时，宿主清除所有视图的关闭记录并重新选择浮卡。当前视图没有候选动作时，按导航栏、次级侧栏和 340px 浮卡计算阈值。

显式声明 surfaces 的业务浮卡通过底部把手下拉，优先展开 panel，缺少 panel 时直达 tab。panel 上拉回缩到 card。没有对应目标时隐藏把手。松手阈值为 56px，双击也可切换。每次切换都会重新检查入口资格。

支持升格到 tab 的右侧面板左边缘拉过宽度上限 64px 后松手，优先按 modal_full 规则打开原地全屏弹窗，否则在支持辅助标签的当前视图打开标签。其余视图中的 Inspector 若声明了 `modal` 且 `command_tab` 未由 WebView 独占，松手后保留当前视图，收起 Inspector 并恢复有效的底层持久辅栏，在当前视图打开 `modal(full)`。插件通过 `ui.slot_state` 接收弹窗可见性，沿用原文档与草稿，不会收到新的 tab 升格通知。

顶栏图标打开对应浮卡页，再次点击同一入口可关闭。宿主不提供浮卡翻页，插件可自行组织内部内容。允许停靠的业务浮卡和右侧面板互斥。切换视图后按新视图的业务焦点和可用空间重新判断。

桌面隐藏宿主标题的浮卡和右栏使用 16px 圆角与柔和底色，可搭配插件内的 `$surface.elevated` 和 `$surface.island`。清单顶层 `popover_header` 默认为 `true`。设为 `false` 后，悬浮和停靠浮卡都隐藏宿主标题、关闭按钮及分隔线，顶栏入口仍以 `header_actions.label` 显示提示。插件应在内容区提供关闭入口，调用 `ui.set_popover({open:false})`。

声明 `popover` 的插件可调用 `ui.set_popover({open, action_id?})`。传 `open: true` 打开或保留指定浮卡，省略 `action_id` 时使用清单中第一个 `mode = "popover"` 动作。传 `open: false` 仅关闭调用方的浮卡。`app.dismiss_popover({})` 保留相同的关闭行为。未声明槽位返回 `forbidden`，指定的动作须为调用方清单中 `mode = "popover"` 的项，否则返回 `invalid_params`。入口不符合当前视图或业务焦点、插件已停用时返回 `unavailable`。

打开或切换浮卡的 `button` 和带 `action_id` 的 `box` 可声明 `popover_trigger: true`（默认 `false`）。点击这些控件时，悬浮卡片保留当前状态，宿主照常派发 `ui.action`，插件可调用 `ui.set_popover` 控制开关或切页。禁用的按钮和省略 `action_id` 的 `box` 按普通外部区域处理。

输入区 `StatusItem` 的 `action_id` 匹配本插件浮卡动作时，宿主切换对应浮卡并派发 `ui.action`。自定义动作的胶囊可设置 `popover_trigger: true`（默认 `false`），使点击保留浮卡当前状态。此时宿主派发 `source: "status_item"`、`slot: null` 的 `ui.action`，插件可读取 `app.get_state` 后调用 `ui.set_popover` 控制开关或切页。省略 `action_id` 的状态项按普通外部区域处理。

- `ui.render({slot,root})` 替换已声明槽位的整棵树。`ui.render_patch({slot,key,node})` 替换首次匹配的子树，替换节点必须带相同的 key。找不到节点时返回 `not_found`。
- 声明 `modal` 的插件可调用 `ui.set_modal({open,title?,size?})`。打开时关闭浮卡，并在窗口中央展示调用方的 `modal` 槽位。窗口同一时间展示一个插件弹窗。`sm`、`md`、`lg` 的目标宽度分别为 420、540、680px，随窗口缩小，最大高度为视口的 82%，内容可滚动。`full` 弹窗宽度为视口的 90%（上限 1360px），高度为视口的 88%。内容区采用固定布局，插件可用 `grow: true` 的容器、`scroll` 和 `diff_editor` 分配剩余高度并独立滚动。点击遮罩、关闭按钮或按 Esc 关闭后，插件收到 `ui.slot_state({slot:"modal",visible:false})`。默认尺寸为 `md`，标题缺省或为空白时取插件名。未声明槽位返回 `forbidden`。传 `open: false` 只关闭调用方的弹窗。
- 关闭按钮、遮罩、Escape、视图切换和插件停止、重启或禁用都会关闭弹窗。弹窗可见性变化会发送 `ui.slot_state`。弹窗内的下拉层可先关闭，`ui.show_dialog` 可叠在弹窗上方并优先响应 Escape。
- 47 个原语使用蛇形 `kind`。布局包括 `box`（通用弹性容器，支持 `direction`、`surface`、`padding`、`gap`、`radius`、`border`、`accent_bar`、`align`、`justify`、`grow`、`fit_content`、宽高与点击）、`row`、`column`、`grid`、`scroll`、`chat_timeline`、`collapsible`、`list`、`card`、`section`、`tabs`、`tab_strip`、`context_actions`、`divider`、`spacer`（支持 `size = "flex"`）。内容包括 `chart`、`vector`、`text`、`badge`、`dot`、`icon`、`alert`、`avatar`、`spinner`、`skeleton`、`kbd`、`link`、`stat`、`progress`、`key_value`、`markdown`、`image`、`code`、`table`、`log_list`、`empty_state`、`chat_message`。交互包括 `button`（支持 `primary`/`secondary`/`success`/`warning`/`info`/`danger`/`ghost`、`icon`、`size`、`full_width`）、`checkbox`、`input`、`textarea`、`diff_editor`、`chat_composer`、`select`、`switch`、`segmented`、`model_picker`。
- `context_actions` 是仅接受可选 `key` 的叶子节点。开启 `entries.rail.context_actions` 后，桌面宿主优先在 `header_tools`、其次在 `main_header` 中首个实际渲染的该节点处内联显示匹配业务上下文的外部工具。未声明或尚未渲染该节点时，工具仍追加到顶栏末尾。无可用工具、重复占位、其他槽位或使用独立顶栏的宿主（如 Android）会忽略该节点，不占容器间距。
- `tab_strip` 渲染单行浏览器式标签栏，可用于 `main_header` 等槽位。必填 `items` 数组可为空，必填 `select_action_id` 指定切换动作。可选 `key` 用于整栏补丁，`active_id` 由插件控制当前项，`grow` 默认 true，`tab_max_width` 默认 200px，范围 80 至 480px。标签溢出时横向滚动。可选 `add_action_id` 在标签末尾显示固定于滚动区外的新建按钮，提示 `add_tooltip` 默认「新建」，点击发送 `add_payload`，省略时发送 null。
- 可选 `tab_strip.reorder_action_id` 为非空白字符串。声明后桌面允许拖排，释放时按该动作发送 `ui.action`，载荷 `{id, target_id, ids}` 分别为被拖标签 ID、目标标签 ID 和重排后的完整 ID 数组。插件据此更新 `items` 并重新渲染，未声明时不启用拖排。
- 每项必填栏内唯一的非空字符串 `id` 和标题 `label`，可选左侧 `icon`、`tooltip`（默认完整标题）、状态点 `dot_tone`、呼吸效果 `dot_pulse`（默认 false）、角标 `badge` 和 `badge_tone`（默认 danger）。两种 tone 均支持 info、warning、success、danger、accent、muted。仅当该项 `closable` 为 true（默认 false）且栏配置了 `close_action_id` 时才提供关闭按钮，`close_icon` 默认 close，`close_tooltip` 默认「关闭」。
- 单击非激活标签立即发送 `select_action_id`。仅双击当前激活标签时，第二击发送可选的 `rename_action_id`。从非激活标签开始的连击只切换一次，第三击及后续点击不重复派发重命名。关闭仅发送 `close_action_id`。动作 ID 均须为非空字符串。三种动作均保留该项对象型 `payload` 的原字段并覆写 `id` 为标签 ID，其他载荷仅发送 `{"id": 标签 ID}`。标签项不含子节点，遍历及按键更新将整栏视为一个节点。
- `model_picker` 以执行器元数据联动选择执行器、模型、思考档位和服务档位。必填字符串 `action_id` 指定动作。可选字符串 `key` 用于按键更新，`runner_id`、`model`、`thinking_level`、`service_tier` 指定当前值，`placeholder` 指定未选择时的文案。`allow_runner_switch` 默认 `true`，`allow_default`、`disabled`、`full_width` 默认 `false`。布尔属性省略或传 null 时使用默认值。`allow_default` 允许由执行器决定模型和档位，`disabled` 禁用选择，`full_width` 让控件填满可用宽度。
- `model_picker` 的选择变更以一次 `ui.action` 原子派发。普通槽位的 `source` 为 `"slot"`，富内容节点的 `source` 为 `"rich_block"`。载荷同时包含 `{runner_id, model, thinking_level, service_tier}`，未选择的值为 null。使用默认模型时仍可独立设置思考档位和速度档位，`model` 保持 null。节点提供对象类型的 `payload` 时保留其原字段并覆写这四个字段，其余类型使用四字段载荷。
- `box` 设置 `max_width` 且省略 `width` 时，默认填满可用空间，最大为 `max_width`。`fit_content: true` 按内容确定宽度，显式宽度及宽度上下限继续生效。父容器可通过 `align: "center"` 居中子容器，用于宽度受限的阅读区。`accent_bar: true` 在容器左侧显示 3px 宽的竖条，优先使用 `tone`，缺省使用主题强调色。
- `box.padding_x` 和 `box.padding_y` 分别覆盖水平和垂直内边距，未设置的轴沿用 `padding`。启用 `accent_bar` 时，在实际左内边距上额外留出 7px。`divider.orientation` 默认 `horizontal`，设为 `vertical` 时绘制 1px 宽的分割线，在横排中拉伸至容器的内容高度。
- `skeleton` 接受可选的 `key`、`width`、`height`、`radius`、`lines` 和 `secondary`。宽、高、圆角以像素计，`height` 是每行高度，`lines` 默认 1，`secondary: true` 使用更浅的占位底色。
- `icon.name` 支持 `runner:<runner_id>`。桌面按执行器 ID 查找已注册的品牌 SVG，沿用模型选择器的主题配色，未注册时显示 `square-terminal`。尺寸沿用 `icon.size`，品牌图标不使用 `tone` 覆盖品牌色。
- `text.shimmer: true` 为非选择文本启用扫光。 `badge.pulse: true` 显示呼吸状态点，`dot.pulse: true` 为点启用相同的呼吸效果。循环动效按 24 FPS 采样，简洁档显示静态状态。
- 通用语义色 `tone: "neutral"` 跟随主题主文字色，浅色主题为深炭色，深色主题为亮白色。
- `progress.variant` 默认 `bar`，`circle` 显示居中的圆环卡片。`value` 范围为 0 至 1，省略或传 null 时显示未定态脉冲。可选 `color` 仅接受 `#RRGGBB` 六位十六进制颜色，优先于 `tone`。圆环的 `size` 可选 `sm`（40px）或默认的 `md`（48px），`value_label` 显示在环心，`label` 位于圆环下方。两种进度样式都支持底部辅助文案 `caption` 和整块悬停提示 `tooltip`。
- `box`、`card`、`alert` 和 `section` 支持 `enter: "none" | "fade" | "slide_up"`，默认 `none`。宿主在节点首次出现时播放入场，插件应为需要跨整树更新保留身份的节点填写稳定 `key`。可通过 `visible` 更新显示状态（默认 `true`），保留节点以完成展开或收起。简洁档直接应用最终状态。
- `box.surface` 可设为 `primary`。背景使用当前调色盘的重点色。默认前景色为 `on_primary`，浅色主题为 `#FFFFFF`，深色主题为 `#141414`。`text` 和 `icon` 也可通过 `tone: "on_primary"` 显式使用该前景色。
- `box`、`card` 可设置固定像素高度 `height` 和悬停提示 `tooltip`。`box.surface: "lane"` 配合 `tone: "muted" | "info" | "warning" | "success" | "accent" | "danger"` 使用淡色背景和语义边框，`border: false` 隐藏边框。
- `box`、`card` 同时提供 `drag_type`（字符串）和 `drag_payload`（任意 JSON）时可拖动。目标同时提供 `drop_accept`（字符串）和 `drop_action_id`（字符串）。同插件同槽位、类型匹配时高亮目标并派发 `ui.action`，`action_id` 取目标的 `drop_action_id`，`source` 为 `"slot"`，`slot` 为目标槽位，`payload` 为 `{"drag": <drag_payload>, "drop": <drop_payload>}`。省略可选的 `drop_payload` 时 `drop` 为 null。内层匹配目标接收一次，外层目标不再接收。
- `grid.grow: true` 让列拉伸至剩余高度。在 `main_layout = "fixed"` 下可在每个列容器中放置独立的 `scroll.grow: true` 区域。`text.max_lines` 为 0–255 的整数，最少渲染一行，超出设定行数的内容会被截断。
- `text.selectable: true` 允许拖选并用对应平台的复制快捷键复制纯文本，保留字体样式、颜色、对齐与换行。省略该字段或传入 `false` 时使用普通文本标签。
- `badge` 可提供 `action_id`、`payload` 和 `tooltip`。设置动作后点击派发 `ui.action` 并消费点击，悬停提示缺省使用 `label`。
- `button.icon_only: true` 配合可识别的 `icon` 显示方形纯图标按钮。无障碍名称取 `label`，悬停提示优先取可选的 `tooltip`，缺省取 `label`。新增图标名为 `pencil`、`pin`、`pin-off`、`reply`、`grip-vertical`。
- `markdown` 与主会话共用渲染器，支持高亮代码与复制、宽表横向滚动与 Markdown 源码复制、文本选择复制及链接。相对文件链接按当前工作区解析。
- `avatar` 保留必填 `name` 和可选 `key`、`tone`、`overlap`。`size` 可为 `xs`、`sm`、`md`、`lg`（默认 `sm`）或 18 到 96 的整数像素。`shape` 为 `circle`（默认）或 `squircle`。圆角方形在 18、22、28、34、44、64px 时半径分别为 5、6、8、10、12、16px，其他尺寸取 `round(size * 0.26)`。分隔环跟随形状。
- `src` 是本地图片的绝对路径或工作区相对路径，居中裁切。缺失或解码失败时使用 `seed` 字符串生成确定性头像，`variant` 为 `face`（默认）、`bauhaus` 或 `pixel`。没有种子时沿用图标或首字母。所有可选头像字段都支持省略或 null。
- `chat_message.sender` 和补全候选 `CompletionItem` 通过 `avatar_shape`、`avatar_src`、`avatar_seed`、`avatar_variant` 使用相同规则。消息默认沿用圆角方形，图片和种子优先于 `icon`。未声明头像字段的补全候选保留原色点布局。
- 生成算法使用 UTF-8 字节的 32 位 FNV-1a 作为 Mulberry32 初始状态，取样 `pick(n) = floor(u32 * n / 2^32)`。三种风格均先消费 `pick(12)`。小脸依次取样 8、23、7、5、7、6、6、3。包豪斯再选 6 套配色之一，按行遍历四个象限，先选旋转（4）再选图形（6）。像素图按行取 5×3 次 `pick(10)`，水平镜像到 5×5。
- `avatar.tone` 支持 `accent`、`success`、`bot`、`info`、`warning`、`danger`、`muted`。设定色调后，背景使用 0.18 不透明度的语义色，前景使用清晰可读的同色系文字。横向排列时，可在无间距的 `row` 中从第二个带色调的头像开始设置 `overlap: true`。头像向左叠放，1.5px 分隔环使用容器背景色，头像的布局尺寸由 `size` 决定。省略色调时沿用原有头像样式。
- `scroll.grow` 为 `true` 时占用父容器的剩余空间。在 `fixed` 主区内，根 `column` 或 `box` 和内部 `scroll` 均可设置 `grow: true`，让滚动区与固定控件共享视口。纵向 `scroll` 可设置 `stick_to_bottom` 为 `true`，首次显示时定位到底部，用户靠近底部时跟随内容增长，向上滚动查阅内容时暂停跟随，回到附近后恢复。
- `textarea.rows` 默认 3，至少为 1。`max_rows` 缺省时等于 `rows`，设置后可随内容增高至指定行数，下限为有效的 `rows`。`submit_on_enter` 默认 `false`，Cmd+Enter 沿用 `{"value":"当前文本"}` 载荷。启用后，Enter 或 Cmd+Enter 发送 `ui.action`，载荷为 `{"value":"当前文本","trigger":"submit"}`，Shift+Enter 插入换行。`emit_on_change` 默认 `true`，编辑时发送载荷 `{"value":"当前文本"}`，设为 `false` 可关闭编辑事件。
- `textarea.borderless: true` 隐藏编辑器自身的背景、边框和焦点环，由外层 `box` 提供输入区域的样式。
- `textarea.completions` 接收触发组数组。每组包含 `trigger`、可选 `title` 和 `items`。候选包含待插入的 `value`、显示用的 `label`，以及可选的 `detail`、`badge` 和 `tone`。输入框聚焦、无选区且输入法未在组字时，光标前以行首或空白字符分隔的触发词可打开候选。候选浮层贴在输入框上方，上方放不下一项时可贴在下方。候选按 `value`、`label`、`detail` 进行不区分大小写的匹配，完整匹配和前缀匹配优先于模糊匹配。
- 候选打开时，上下方向键移动选中项，Escape 关闭本次补全。Enter、Tab 或点击接受候选，将光标所在词原位替换为 `trigger` 和 `value`，并在文本末尾自动补一个空格。用于接受候选的 Enter 由补全处理，不会提交输入框。输入变化仍遵循 `emit_on_change`。
- `textarea.value` 或可选的无符号 64 位整数 `revision` 发生变化时，`ui.render` 和 `ui.render_patch` 都可同步声明值。两者保持相同时保留本地编辑。启用 `emit_on_change` 时只上报已上屏文本。同一 `revision` 内，变化后的声明值如果匹配最近尚未确认的编辑事件，宿主会确认该事件及此前的事件并保留当前编辑、光标和组字。插件主动设置曾上报过的值时应递增 `revision`，以明确覆盖本地编辑。提交后递增 `revision` 并声明 `value: ""` 可清空编辑器，即使上一次声明值也是空字符串。
- `button.include_input_keys` 接收键名数组。数组非空时，点击会按 `key` 优先读取同插件、同槽位当前渲染的 `input` 或 `textarea`，也可跨槽位读取同插件共享 `diff_editor` 可编辑侧的实时全文。覆盖保存时可用 `include_input_keys: ["review-editor"]` 取得冲突后继续编辑的内容。未找到的键会被略过。`ui.action.payload` 的 `inputs` 对象保存这些值。原载荷为对象时以采集结果覆盖其 `inputs` 字段，省略原载荷或传 null 时只发送 `inputs`，为其他类型时原载荷放入 `value` 字段。省略此属性或传空数组时直接使用原载荷。
- `textarea.allow_images` 默认 `false`。启用后，聚焦时可用 Cmd+V 粘贴图片，也可拖入本地图片文件。输入框上方显示可删除的缩略图。每个输入框可附 6 张图片，单张最大 20 MiB。同一输入框带图提交后，保持 `action_id` 并更新 `revision`、回显空值表示确认该批附件，期间新追加的图片会保留。派发失败时撤销该批次的确认标记，草稿保留供重试。无待确认批次时更新 `revision`、切换动作并更新 `revision` 或禁用图片会清空附件。
- `button.pick_images_for_key: "draft"` 打开系统文件选择器，选中的图片追加到同插件、同槽位中 `key: "draft"` 且允许图片的输入框。此按钮可省略 `action_id`。同时提供两字段时点击由宿主处理。
- 图片对象格式为 `{"media_type":"image/png","data_base64":"<标准 Base64>","filename":"图.png","width":640,"height":480,"path":"/本地/图.png"}`，仅 `media_type` 和 `data_base64` 必填。宿主生成的对象可直接传给 `core.send_prompt` 和 `core.submit_follow_up` 的 `images`。两种 RPC 同时兼容旧的 `{path,mime_type,name?}`。宿主输入框的 path 是临时路径，移除或清空草稿后可失效。含 data_base64 时只使用解码内容，按会话托管新副本。旧式路径仅借用，原件由提供方管理，删除会话时保留。插件传回内容较大的图片帧时，`core.send_prompt`、`core.submit_follow_up`、`plugins.dispatch_action`、`ui.render`、`ui.render_patch` 和 `webview.grant_html_preview` 的 NDJSON 行上限为 162 MiB，其余操作沿用 2 MiB。超限请求返回 `payload_too_large`。为使宿主在丢弃超长行时仍能识别请求，发送方应把 id 和 method 放在大载荷之前。
- Enter 提交有图片时发出 `{"value":"","trigger":"submit","images":[<图片对象>]}`，允许空文本。按钮采集有图片的输入框时发出 `{"inputs":{"draft":""},"input_images":{"draft":[<图片对象>]}}`。宿主只将有附件的键放进 `input_images`，无附件时省略该字段。原载荷中同名的 `input_images` 会被采集值替换，已有的 `images` 字段按原载荷透传。
- `chat_composer` 复用指挥台输入框和行内控制卡。可选的 `surface` 默认为 `elevated`，设置为 `tinted` 后常驻当前主题重点色淡底，聚焦时边框过渡到重点色。必填 `input_key`、`value` 和 `action_id`，可选 `key` 定位整棵节点。按钮用 `input_key` 采集草稿和图片或打开图片选择器。`placeholder`、`rows`、`max_rows`、`submit_on_enter`、`emit_on_change`、`revision`、`completions`、`allow_images` 及动作载荷沿用 `textarea`。同一插件槽位内为各输入框使用不同的输入键，并在需要保留草稿的刷新中保持该键稳定。
- `reply_to` 提供 `label`、`cancel_action_id` 和可选 `cancel_payload`。`queue` 提供 `title`、可选的头部 `resume` 动作与 `items`。队列项提供 `id`、`preview`、`remove_action_id`，可选 `target`、无符号 32 位整数 `image_count`、`paused_hint`、`resume` 和 `remove_payload`。`resume` 接收 `{label, action_id, payload?}`。
- `controls` 为待处理卡片数组。每张卡提供稳定的 `id`、`title`、可选 `actor` 与 `extra_actions` 子节点。`active_control_index` 默认 0，超出范围时显示最后一项。多张卡片配合 `next_control_action_id` 和可选 `next_control_payload` 显示「还有 N 项待处理」与切换按钮，插件处理动作后更新索引。
- 审批卡使用 `kind: "approval"`，可选 `detail` 显示为等宽滚动内容。`options` 元素为 `{id, label, allow, action_id, payload?}`，点击时透传对应动作与载荷。
- 问答卡使用 `kind: "question"`，提供可选 `message` 和 `questions`。每题提供 `id`、`prompt`，可选 `header`、`options: [{value,label,description?}]`、`multi_select`、`allow_custom`、`secret`。无预设选项时提供文本输入，`secret` 掩码显示文本。所有题均有回答后，宿主以 `submit_action_id` 派发 `ui.action`，把完整 `answers: [{id,selected,custom_text?}]` 数组写入 `submit_payload`。对象载荷的同名字段会被覆盖，其他非空载荷置入 `value`。可选 `skip_action_id` 和 `skip_payload` 跳过整张卡片并透传载荷。空题目数组显示提示，并保留已声明的跳过和额外操作。
- `leading_actions`、`trailing_actions` 和 `footer` 分别承载输入框左侧动作、右侧动作与底栏。可用 `ui.render_patch` 按 `key` 更新各插槽及控制卡的 `extra_actions`，保留其余节点及在用的输入状态。
- `chat_message` 与指挥台共用消息渲染。必填 `role: "user" | "assistant" | "system"`，可选 `key` 用于按键更新。`appearance` 接受 `plain`、`compact`、`danger`、`warning`。用户普通消息使用右对齐气泡，设置 `copy_text` 后显示悬浮复制按钮。可选 `sender` 包含 `name`、`avatar_tone`、`icon`、`subtitle`、`model` 和 `badges: [{label,tone?,dot?}]`。`directions` 提供指向文本，`reply_to: {label}` 提供引用摘要。
- `content_format` 接受 `plain` 与 `markdown`，助手正文默认 Markdown，用户正文默认可选择纯文本。`images: [{path,media_type?,alt?}]` 显示本地缩略图。`collapsed: true` 展示 `collapsed_preview` 的三行摘要，并隐藏过程、正文、图片和文件。插件通过 `actions` 声明展开或收起动作，宿主渲染 `timestamp`、`status_detail`、`status_tone` 与 `tags`。语义色接受 `muted`、`accent`、`info`、`success`、`warning`、`danger`、`bot`。
- `process_groups: [{id,live?,at_tail?,items}]` 显式声明过程组。过程项为 `{kind:"thought",id?,text}` 或 `{kind:"tool_call",id?,tool_name,summary,ok?}`。工具执行结果未确定时省略 `ok`。`changed_files` 提供路径数组。可同时使用 `source_turn: {session_id,request_id,segment?}` 引用已知本地会话。宿主分别为省略或传 null 的过程组、改动文件字段读取相应内核事件，显式空数组独立关闭该项投影。来源工作区优先用于解析相对文件路径。显式来源不可用时，绝对路径仍可使用，相对文件入口禁用。桌面端仅对运行中会话最新请求的未折叠助手消息补充思考占位。须省略过程组或传 null，且无可见过程、正文、引用、图片或变更文件。占位优先显示 `status_detail`，缺省为「正在思考…」。过程出现后默认占位消失，显式业务状态仍予保留。没有可见内容和动作的消息只保留头部、方向与标签。折叠的来源消息在展开时加载需要的历史。过程展开状态由宿主按消息与步骤键保留，消息移除或槽位隐藏后清理。
- `actions` 与 `tags` 接收任意声明式节点，可通过 `ui.render_patch` 按键更新各插槽及整条消息。引用会话事件由宿主直接读取，插件进程继续通过既有核心 RPC 获取其所需数据。
- `chat_timeline` 与指挥台共用聊天阅读区。必填 `items`，接收消息、日期分隔及其他声明式节点。可选 `header`、`footer` 接收分页或状态节点，`empty_state` 在没有条目时居中展示。可按 `key` 更新整条时间线、各插槽或其中的消息。
- 桌面宿主支持可选的 `chat_timeline.scroll_to_item`（目标条目的 `key`）和 `scroll_to_revision`（从 1 开始单调递增的 u64）。两者同时提供且版本高于该阅读键上次成功定位的版本时，取消旧的索引分页等待并优先定位。启用 `minimap` 时还需同名索引项且 `loaded` 不为 `false`。未命中时不消耗版本，插件应在后续页面中保留请求直至目标加载。再次定位同一条目需递增版本。
- 桌面宿主在 `chat_message.highlighted: true` 时显示强调色描边和淡色底，省略或设为 `false` 时取消。高亮由插件独立控制，定位不会自动改变高亮。移动端 `PluginChatKit.kt` 对 `scroll_to_item`、`scroll_to_revision` 和 `highlighted` 的支持后续按需跟进。
- 时间线按可用宽度将助手头像置于阅读列左侧或标题行内。相邻同名助手消息省略重复标题，告警和独立引用保留标题。空 `directions` 不占位。
- `anchor_key` 为阅读位置的语义键，例如群聊 ID 与当前话题 ID 的组合。宿主按插件、槽位、时间线及阅读键隔离卷动和跟随状态。`stick_to_bottom` 默认 `true`。滚离底部时保留在读条目，回到底部后恢复跟随。插件从 `false` 恢复为 `true` 时回到最新内容。
- `minimap` 提供时间线右侧的跳转索引。至少两项时，悬停右缘或用键盘聚焦「对话轮次跳转」即可展开，即使当前页不足一屏也可使用。展开后，索引未撑满可用高度时垂直居中，超出时可独立滚动。悬停或聚焦条目时在左侧即时显示预览。正文溢出时右侧常驻淡色滑块，拖拽期间收起索引与预览。设置 `stick_to_bottom: false` 时，拖到当前页底部仍保留浏览位置。每项的 `id` 对应 `items` 中某个条目的 `key`，`preview` 用于提示。可选 `loaded` 默认 `true`，`accent` 和 `substantial` 分别标明高亮及较长条目。未加载项可声明 `on_jump_unloaded_action_id` 与 `on_jump_unloaded_payload`，由插件分页加载。响应应保持同一阅读键及索引 ID，并为返回的目标条目使用该键，宿主在新布局中定位。替换时间线或槽位后目标仍缺失或尚未加载时，宿主结束本次跳转并保持浏览位置。消息子节点补丁不结束分页等待。
  - 索引项可选填 `role`（`user`、`assistant`、`system`）与 `length`（正文字数，`u32`，0 至 4294967295）。桌面宿主用主题重点色标记 `user`，按字数调节条宽，800 字起达到最大宽度。
  - 两个字段各自优先使用显式值。省略或传 `null` 时，从已加载的同键 `chat_message` 读取角色，并累加 `blocks` 内各 `text`、`markdown` 正文去除首尾空白后的 Unicode 字符数，忽略过程、引用、计划等块。无法推导时按非用户处理，宽度回退到 `substantial`。显式 `length: 0` 始终显示最短条。历史页加载后重新推导。
  - 旧插件可直接运行于新宿主。旧宿主拒绝含新增字段的索引项，兼容旧宿主时请省略这两个字段。
- `presentation` 默认为 `structured`。预留的 `terminal` 在当前 GUI 中继续显示结构化条目。提供有效的 `terminal_session_id` 时，可由用户点击系统终端接管。协议字段可供未来非 GUI / TUI 渲染器消费。原生终端展示由后续宿主在显式的 PTY 生命周期、输入、大小、退出与权限边界上挂载，插件声明仅表达展示意图。
- `image` 格式为 `{kind:"image",key?,path?,data_url?,media_type?,data_base64?,alt?,width?,height?,max_width?,max_height?,radius?}`。尺寸为像素，`radius` 接受像素数值或 `none`、`sm`、`md`、`lg`、`full`。图片来源可为现有本地 `path`、`data:<MIME>;base64,<数据>`，或 `media_type` 加 `data_base64`。宿主优先使用现有路径并支持点击打开。加载失败时显示含 `alt` 的占位。
- `ui.set_status_items({items})` 更新输入区状态项，最多 6 个。`ui.set_session_tags({tags})` 替换会话标签集合。`ui.set_turn_annotations({session_id,request_id,items})` 更新指定轮次的注释，最多 4 项，空数组清除。
- `ui.set_badge({target, action_id?, dot?, count?, tone?, tooltip?})` 全量替换入口角标。`target` 为 `rail` 或 `header`，后者需要 `action_id`，包含系统入口。`dot` 默认 false，非负整数 `count` 默认 0，正数优先于点。`tone` 接受 accent、success、warning、danger、info、muted，省略或 null 使用 `palette.unread_dot`。`tooltip` 为非空白字符串，省略或 null 恢复清单 label。可单独设置提示而不显示角标。无点、计数为零且无提示时清除。远端 `plugins.list`、`plugins.changed` 与 `plugins.get_views` 的 `rail_badge` 及按 action_id 索引的 `header_badges` 值为 `{dot,count,tone?,tooltip?}`，无角标时前者为 null，后者移除对应键。
- 入口和声明式控件新增图标名 `globe`、`wifi`、`network`、`folder`、`file-code`、`file-code-corner`、`database`、`eye`、`chevron-left`、`search`、`chevron-up`、`undo-2`、`triangle-alert`。
- 会话标签由 `{session_id,item}` 提供，`item` 为 `StatusItem`。会话行右侧将宿主识别的 `icon` 渲染为按 `tone` 着色的小图标。缺少图标或图标名无法识别时，显示限宽的 `label` 文字标签。悬停优先显示 `tooltip`，缺省时显示 `label`。点击带 `action_id` 的标签会派发 `source: "session_tag"`、`slot: null` 的 `ui.action`，透传 `payload`，并保持当前会话选择。
- 宿主事件 `ui.slot_state({slot,visible})` 反映可见性变化。`ui.action` 提供 `action_id`、`origin`、`source`、`slot`、`payload`。`params.origin` 由宿主按本次派发通道写入，桌面本机为 `"desktop"`，远端为 `"remote"`。仅在明确收到 `"desktop"` 时才应由该动作触发本机选图等桌面专属操作。旧宿主缺少 origin 时按来源未知处理。`source` 标识触发控件，不能通过它或载荷判断设备。对于 `rich_blocks` 声明的语言，宿主可请求 `ui.render_block({language,code})`，插件返回 `{node,label?}`。

带进程入口的插件可用 `[[file_handlers]]` 声明会话文件处理器。每项包含唯一的 `id`、`label` 和 `extensions`（如 `["md", "trace.json"]`，省略开头的点，匹配时忽略大小写）。桌面点击文件会将该插件本次操作来源设为桌面，后续打开槽位不沿用之前的远端操作来源。用户点击匹配的现有本地文件时，宿主先按插件 ID 和清单顺序选取首个已启用的精确扩展名匹配项，未匹配再按相同顺序选择 `extensions = ["*"]` 兜底（每份清单至多一个，含无后缀及点文件），发送 `ui.open_file({handler_id,path,anchor,context?,presentation?})`。其中 `path` 为绝对路径，`anchor` 为行列锚点或 null。可选 `context` 快照包含 `{view,workspace_id?,session_id?}`，优先取消息的 `source_turn` 会话和工作区（含 actions、tags 内的嵌套图片和 Markdown），仅在未指定来源时继承外层或取视图业务焦点，仅指挥台使用活动会话或草稿作为默认值。显式来源会话已失效时禁用相对路径，绝对路径仍可打开，两个 ID 均为 null。无关联时两个 ID 为空，按只读单文件处理。此信息不授予文件权限。`presentation` 可为 `inspector`、`panel` 或 `tab`，只表达建议。桌面在非指挥台或持久辅栏已由其他插件打开时建议 inspector，其余建议 panel。文件预览收到普通 panel 建议时复用已有槽位，尚未打开时遵循用户设置的默认位置。声明式 `image` 的本地文件也走此流程，未接管时由系统打开。插件可打开文件，也可用 `ui.render` 和 `app.navigate` 展示声明式预览，接管后返回 `{handled:true}`。插件拒绝、失败或超时时，对话图片交给系统打开，其他路径在 Finder 中定位。改动文件的右键菜单可直接在 Finder 中定位，插件也可调用 `app.reveal_in_finder({path})`。

### ChatMessageSurface 与 ChatMessageBlock

新宿主兼容旧插件。旧宿主会拒绝新增字段，发送前须确认宿主版本。省略 `surface` 沿用角色、appearance 和 card_tone 的原有推断。显式材质优先，card_tone 仅提供强调色。

- `elevated` 抬升、阴影，可带细色边。
- `tinted` 染色底和边框。
- `subtle` 柔和底色。
- `flat` 平面卡片。
- `plain` 无卡片装饰。

省略或传 null 的 `blocks` 使用原平铺字段。数组按顺序显示，空数组表示空主体。数组模式禁止同时设置非 null 的 content、content_format、reply_to、process_groups、changed_files、status_detail、status_tone 或非空 images。其余外壳字段继续有效，source_turn 仅指定正文和嵌入节点的文件来源与工作区。collapsed 隐藏全部块并显示 collapsed_preview。助手的 copy_text 为动作栏「复制回复」提供原文，插件应仅传正文。

每块以 kind 区分。除 custom 外均可带消息内唯一稳定字符串 key，未提供时按类型与位置定位。下表中 ? 表示可选。

| kind | 字段与行为 |
| --- | --- |
| `markdown` | text 字符串，支持正文文件链接 |
| `text` | text 纯文本 |
| `quote` | label 引用摘要 |
| `process_group` | group 为上文过程组，工具调用仍属于 ChatProcessItem |
| `diff` | path、old_text?、new_text?、patch?、summary?、collapsed?、truncated?、original_bytes?。优先显示 patch。old_text、new_text、patch 每份最多 64 KiB |
| `terminal` | command?、output、exit_code?（i32）、live?、collapsed?、truncated?、original_bytes?。只读，output 最多 32 KiB |
| `plan` | entries 数组，每项含 content、status（pending、in_progress、completed）、priority?（low、medium、high） |
| `images` | items 为原 images 格式的图片数组，沿用远程图片授权规则 |
| `changed_files` | files 为文件路径数组 |
| `status` | detail、tone?、thinking?（布尔值） |
| `turn_stream` | session_id、request_id、segment?、include?。按事件顺序筛选 process、content、plan、changed_files、status，省略或 null 为全部，空数组关闭，重复项不重复投影。过程内工具详情不单列。plan 只显示投影范围内的最新计划，末条为空时隐藏。文件仅绑定该块的来源，失效时不借用当前工作区 |
| `custom` | node 为轻量 UiNode，仅用节点自己的 key 寻址，须在视图内唯一 |

仅当 `host.init` 的 `capabilities` 包含 `turn_stream_segment` 时，插件才可在 `turn_stream` 或平铺消息的 `source_turn` 传入 `segment`。省略或传 null 投影整轮。非负整数按同一 `(session_id, request_id)` 的事件顺序选段，首个事件属于段 0，此后每条 `Prompt` 开启下一段。即使首个事件不是 `Prompt`，随后出现的第一条 `Prompt` 仍开启段 1。连续插话保留空段，越界段无内容。

分段时仅运行中会话最新请求的末段显示生成状态。工具完成快照仍更新调用开始所在段，计划在各段独立更新或清空。仅当整轮都没有非空正文时，`Completed` 所在段才以非空 `summary` 补正文。改动文件也归完成事件所在段。

custom 任意深度仅允许 box、row、column、grid、card、section、collapsible、text、badge、button、icon、avatar、image、dot、divider、progress、stat、key_value、select、switch、checkbox、spacer、spinner、kbd、link、alert、skeleton。禁止嵌套消息、时间线、输入区、编辑器和独立滚动容器。ui.render 与 ui.render_patch 对替换后的上下文执行相同校验。预算按 UTF-8 字节计，超限或违反上述约束返回 invalid_params，保留原视图及版本，不广播补丁。truncated 为布尔值，original_bytes 为截断前字节数。

### 节点样式、图表和矢量

`box`、`card`、`section`、`row`、`column`、`grid`、`text`、`badge`、`button`、`stat`、`progress`、`chart`、`vector` 可选 `node_style`。按宿主默认值、原有节点属性、`node_style`、`hover`、`active` 的顺序逐项覆盖。原 `text.style` 仍接受字符串，保留字号、字重等语义。以下例子可作为 `ui.render` 的 `root`。

```json
{
  "kind": "card",
  "node_style": {
    "padding": [12, 16], "radius": [10, 10, 6, 6], "elevation": "card",
    "gradient": {"from": "$surface.island", "to": "$tint.soft", "angle_deg": 90},
    "hover": {"elevation": "raised", "translate_y": -1},
    "transition": {"duration": "normal", "easing": "ease"}
  },
  "children": [
    {"kind": "text", "style": "heading", "value": "用量", "node_style": {"text_color": "$accent.text"}},
    {"kind": "chart", "variant": "sparkline", "key": "trend", "points": [2, 5, 3, 8], "color": "$accent", "area": true},
    {"kind": "vector", "width": 24, "height": 24, "view_box": [0, 0, 12, 12],
     "commands": [{"kind": "circle", "cx": 6, "cy": 6, "r": 4, "fill": "$status.ok"}]}
  ]
}
```

所有新增数值必须有限，区间含端点。未知样式、绘图指令和越界输入在反序列化时拒绝。

- `padding`、`margin` 为单值、`[纵,横]` 或 `[上,右,下,左]`。内边距、`gap`、`width`、`height`、`min_width`、`max_width`、`min_height`、`max_height`、`radius` 为 0 到 4096px。圆角也接受 `[左上,右上,右下,左下]`。外边距和偏移为 −4096 到 4096px。`flex_grow` 和 `flex_shrink` 为 0 到 100。
- `position` 为 `relative` 或 `absolute`，偏移字段为 `top/right/bottom/left`。`overflow` 为 `visible` 或 `hidden`，不能突破宿主槽位裁剪。无全局 `z_index` 或子树 `scale`。
- `bg`、`border_color`、`text_color` 和图形颜色均为 `ColorRef`。优先使用随主题和环境微染变化的 `$canvas`、`$surface.island`、`$surface.elevated`、`$surface.inset`、`$surface.soft`、`$tint.soft`、`$tint.selected`、`$accent`、`$accent.fg`、`$accent.text`、`$border.hairline`、`$border.highlight`、`$text.primary`、`$text.secondary`、`$status.ok`、`$status.warning`、`$status.error`。也接受完整明暗色对，例如 `{"light":"#1567A1","dark":"#70BCE5CC"}`，两色各自为 `#RRGGBB` 或 `#RRGGBBAA`。
- `gradient: {from, to, angle_deg}` 为两个 ColorRef 的线性渐变，优先于静态 `bg`，角度 −360 到 360 度。`elevation` 为 `none/card/raised/floating`，`border_width` 为 0 到 128px，`inner_highlight: true` 添加 1px 顶沿内高光，`opacity` 为 0 到 1。
- `hover` 和 `active` 可覆盖三种颜色、`elevation`、`opacity` 和偏移 `translate_x/translate_y`。`transition: {duration, easing}` 控制交互变化。时长 `fast/normal/slow` 分别为 120/200/320ms，缓动为 `ease/spring`。省略过渡或宿主为 `crisp` 时为 0ms。

`chart` 和 `vector` 由桌面 GPUI 原生绘制，均为可按 `key` 整体替换的叶节点。以下图形尺寸为 1 到 4096，比例为 0 到 1，每个数据数组最多 256 项。宿主还会校验单个柱图各组系列合计最多 256 项、单个矢量节点各路径的 points 合计最多 256 个。`chart.variant` 必填。

| variant | 字段与行为 |
| --- | --- |
| `ring` | 必填比例 `value` 和 `color`。可选 `size`（直径，默认 96）、`ring_width`（1 到 128，默认 8，最多半径）、`value_label`（默认百分比）、`subtitle`。 |
| `bar` | 非空 `groups: [{label, series: [{value, color, label?}]}]`，每组至少一个系列。值为 0 到 10⁹。默认并排，`stacked: true` 堆叠。可选 `height`（默认 112）、`max_value`（1 到 10⁹，默认取最大柱值或堆叠总高，超出截断）。 |
| `sparkline` | 必填 `points`（至少两点，每点 −10⁹ 到 10⁹）和 `color`，可选 `height`（默认 48）和 `area`（默认 false）。等值序列居中。 |
| `meter` | 非空 `items: [{title, value, color, value_label?, reset?}]`，比例 `value` 决定条长，标题行依次显示可截断的标题、可选重置说明 `reset` 和加粗的着色数值（默认百分比），下方为 6px 圆角进度条。 |

`vector` 必填 `width`、`height`、`commands`（最多 256 条）。`view_box: [x,y,width,height]` 默认 `[0,0,width,height]`，等比居中并裁剪。仅接受以下类型化指令，不接收 SVG 或任意路径字符串。坐标 −4096 到 4096，指令尺寸使用视框单位。各指令可选 `fill`、`stroke`、`stroke_width`（0 到 128，默认 1）与 `opacity`（默认 1），省略颜色即不绘制对应部分。

- `kind: "rect"` 需要 `x,y,width,height`，`round_rect` 另需 `radius`（0 到 4096）。
- `circle` 需要 `cx,cy,r`，`arc` 另需 `start_deg,end_deg`（−360 到 360，向右为零，顺时针为正，最多一圈）。填充弧线时以弦闭合。
- `line` 需要 `x1,y1,x2,y2`，只画描边。`polyline` 与 `polygon` 需要 `points: [[x,y], …]`，分别至少 2 点与 3 点，后者闭合描边。

## 能力对齐与演进约束

遵循 [AGENTS.md](AGENTS.md) 铁律 6：凡在 `tether-core`、`tether-bots`、`tether-app` 新增用户可见或可编排能力，默认须同步暴露到 v3 插件协议（`core.*` / `bots.*` / `app.*` / `runner.*` / `mcp.*` / `ui.*` 或事件主题），仅安全红线或纯内部实现可显式豁免。每次协议或清单扩展必须同步更新本契约文档、对应 Draft 2020-12 JSON Schema 及 `crates/tether-plugins/tests/` 中的契约与对齐测试。

## 本地沙箱预览与验收

开发插件时无需打包或覆盖安装 `/Applications/Tether.app`。先运行 `cargo test -p tether-plugins` 验证协议与行为，再用隔离沙箱脚本拉起真实窗口核对声明式 UI 与交互：

```sh
./scripts/dev-preview.sh --plugin <插件名或目录> --open-plugins
```

脚本默认复用现有 `tether-app` 二进制（只改插件脚本时无需重新编译 Rust），并通过 `TETHER_PREFS_ISOLATED=1` 使外观与动画偏好仅在当前进程有效，并自动隔离数据库、插件设置/数据/缓存与 Bot 配置。更多选项见 `./scripts/dev-preview.sh --help` 与 [AGENTS.md](AGENTS.md) 第 5 节。
