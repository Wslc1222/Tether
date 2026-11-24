# Tether 待办清单

记录暂缓排期的演进项与开工前需确认的架构决策。

## 插件能力 v1 升级（暂缓开发）

### 现状与参考文档

当前代码库仍运行 M3 原型插件宿主。v1 完整能力草案与机器可读 Schema 待精简定稿后再实施。两份 Schema 已通过 JSON Schema Draft 2020-12 校验，35 条协议消息示例均通过 Schema 校验（35/35）。见 [PLUGIN_CONTRACT.md](PLUGIN_CONTRACT.md)、[schemas/plugin-manifest-v1.schema.json](schemas/plugin-manifest-v1.schema.json) 和 [schemas/plugin-protocol-v1.schema.json](schemas/plugin-protocol-v1.schema.json)。

### 目标能力摘要

- 宿主统绘微位，包括左栏、顶栏、输入框下方状态条、会话标签、轮次末尾注释和会话／消息菜单。
- 展示区包括 `popover`、`right_panel`、`main_view`、`settings_section`、模态表单和文件选择。
- 支持声明式 UI 与托管设置，密钥由 macOS Keychain 托管。
- 开放领域数据，包括 `Account` 套餐额度、`Usage` 上下文用量与缓存命中数据，以及 `SessionEvent` 会话事件。
- 提供会话控制，并对需要用户手势触发的交互施加约束。
- 支持扩展 MCP 工具与资源，以及 ACP 执行器。

### 开工前需先拍板的 4 项架构取舍

- [ ] **精简 UI 原语边界**。评估将 35 个 UI 原语压缩至约 20 个高频原语，并决定是否延后或移除 `render_patch`、`tree`、`diff`、`slider` 和复杂多系列 `chart`，避免宿主演变为重型前端框架。
- [ ] **理顺 MCP 暴露与回环服务归属**。决定 `serve_mcp` 首期是仅面向 `brains` 并复用 `tether-brains` 现有 `/mcp`，还是独立拆分公共本机回环 MCP 服务，避免 `tether-core`、`tether-brains` 与 `tether-plugins` 之间的反向耦合。同时评估 `agy` 纯文本模式接入 MCP、`codex` 无需修改配置即可注入 MCP 的可行性。
- [ ] **明确 `[[runners]]` 归属**。决定外部 ACP 执行器是作为无进程的纯声明插件保留在 `plugin.toml`，还是归回 `tether-core` 作为独立声明式执行器配置（如 `~/.config/tether/runners/*.toml`）。
- [ ] **消解 3 处内核语义冲突**。
  - 拆分 `Session` 的完成排序时间戳 `completed_at_ms` 与增量变更时间戳 `updated_at_ms`，保留「仅完成时置顶」的排序语义。
  - 确定 `refresh account` 在没有运行中会话时查询 Codex 额度所用的 `codex app-server` 生命周期策略。
  - 约定流式 `usage` 仅通过内存推送，并在轮次进入终态时写入 SQLite，避免高频写入和大体积 `diff` 导致本地数据库膨胀。

### 建议实施顺序

- [ ] 按上述 4 项取舍精简修订并冻结 [PLUGIN_CONTRACT.md](PLUGIN_CONTRACT.md) 和 [`schemas/`](schemas/) 下的两份 v1 Schema。
- [ ] 在 `tether-core` 补齐 `Usage` / `Account` 上报与事件 `sequence`，并拆分时间戳。
- [ ] 在 `tether-plugins` 升级 v1 清单校验、托管设置与 Keychain 集成，以及协议分发。
- [ ] 在 `tether-app` 落地微位、`popover`（含 `open_overlays` 联动）、精简后的声明式原语与插件页运维项。
- [ ] 实现首个标杆插件，展示当前会话上下文占用、缓存命中率与套餐额度，并迁移 `plugins/hello-status`。
