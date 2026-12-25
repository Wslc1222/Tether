// V2 本地演示数据。刷新页面还原。
const state = {
  activeHostId: 'mbp-studio',
  activeSessionId: 'sess-reconnect',
  globalPermission: 'cli_default',
  hosts: [
    {
      id: 'mbp-studio',
      name: 'MacBook Pro · 工作室',
      shortName: 'MacBook Pro',
      status: 'online',
      transport: '局域网直连',
      latencyMs: 12,
      os: 'macOS 15.3 · M4 Max',
      quotas: [
        {
          id: 'codex',
          name: 'Codex · GPT-5.4',
          usedPct: 38,
          remainLabel: '62% 剩余',
          resetIn: '3 小时后重置',
          tint: '#10B981',
        },
        {
          id: 'agy',
          name: 'Antigravity · Gemini 3.1',
          usedPct: 24,
          remainLabel: '76% 剩余',
          resetIn: '今日配额充裕',
          tint: '#3B82F6',
        },
      ],
    },
    {
      id: 'mini-lab',
      name: 'Mac mini · 家庭实验室',
      shortName: 'Mac mini',
      status: 'online',
      transport: '自建中继',
      latencyMs: 46,
      os: 'macOS 15.2 · M2 Pro',
      quotas: [
        {
          id: 'codex',
          name: 'Codex · GPT-5.4',
          usedPct: 71,
          remainLabel: '29% 剩余',
          resetIn: '42 分钟后重置',
          tint: '#F59E0B',
        },
        {
          id: 'agy',
          name: 'Antigravity · Gemini 3.1',
          usedPct: 19,
          remainLabel: '81% 剩余',
          resetIn: '今日配额充裕',
          tint: '#3B82F6',
        },
      ],
    },
    {
      id: 'studio-render',
      name: 'Mac Studio · 编译节点',
      shortName: 'Mac Studio',
      status: 'offline',
      transport: '休眠中',
      latencyMs: null,
      os: 'macOS 15.1 · M2 Ultra',
      quotas: [
        {
          id: 'codex',
          name: 'Codex · GPT-5.4',
          usedPct: 0,
          remainLabel: '离线',
          resetIn: '需唤醒宿主',
          tint: '#94A3B8',
        },
      ],
    },
  ],
  workspaces: [
    {
      id: 'Tether',
      name: 'Tether',
      path: '~/Developer/Tether',
      branch: 'feat/mobile-lan-v2',
      dirtyCount: 4,
    },
    {
      id: 'mobile-relay',
      name: 'mobile-relay',
      path: '~/Developer/Tether/mobile/relay',
      branch: 'main',
      dirtyCount: 1,
    },
    {
      id: 'docs',
      name: 'docs',
      path: '~/Developer/Tether/docs',
      branch: 'docs/v3-contract',
      dirtyCount: 2,
    },
  ],
  runners: [
    {
      id: 'codex',
      name: 'Codex',
      badge: 'GPT-5.4',
      models: ['GPT-5.4', 'GPT-5.4-mini', 'o3-pro'],
      efforts: ['低', '中', '高'],
    },
    {
      id: 'agy',
      name: 'Antigravity',
      badge: 'Gemini 3.1 Pro',
      models: ['Gemini 3.1 Pro', 'Gemini Neon', 'Gemini Flash'],
      efforts: ['低', '中', '高', '极高'],
    },
    {
      id: 'claude',
      name: 'Claude Code',
      badge: 'Sonnet 4.6',
      models: ['Sonnet 4.6', 'Opus 4.6'],
      efforts: ['中', '高'],
    },
  ],
  permissions: [
    { id: 'cli_default', label: '跟随 CLI 原生' },
    { id: 'read_only', label: '只读' },
    { id: 'auto_execute', label: '自动执行' },
    { id: 'full_access', label: '完全访问' },
  ],
  sessions: [
    {
      id: 'sess-reconnect',
      title: '优化局域网断线回退',
      workspace: 'Tether',
      hostId: 'mbp-studio',
      runnerId: 'codex',
      model: 'GPT-5.4',
      effort: '高',
      permission: 'cli_default',
      status: 'done',
      notification: true,
      progress: 100,
      pendingApproval: null,
      pendingQuestion: null,
      messages: [
        {
          role: 'user',
          origin: 'local',
          time: '10:58',
          text: '检查手机从 Wi-Fi 切到 5G 时，为什么会卡住十几秒。',
        },
        {
          role: 'assistant',
          time: '11:01',
          text: '从握手日志看，直连探测一直等到 TCP 超时才尝试中继。切换后还会从头请求一遍历史事件。\n\n- 局域网连接超时约 15 秒。\n- 重连时没有传递 `last_seq`。',
        },
        {
          id: 'm1',
          role: 'user',
          origin: 'mobile',
          time: '11:04',
          text: '把直连超时缩短到 3 秒，切换到中继时别重复拉取消息。',
        },
        {
          id: 'm2',
          role: 'assistant',
          time: '11:05',
          thinkingDuration: '思考 4.2s · 查阅 3 个文件',
          thinkingText: '连接使用了系统默认超时。切换网络时需要保留最后确认的事件序号。',
          tools: [
            {
              name: 'read_file',
              target: 'mobile/bridge/src/transport.rs',
              status: 'done',
              meta: '184 行',
            },
            {
              name: 'edit_file',
              target: 'mobile/bridge/src/transport.rs',
              status: 'done',
              meta: '+42 -11',
            },
            {
              name: 'edit_file',
              target: 'mobile/PROTOCOL.md',
              status: 'done',
              meta: '+14 -2',
            },
          ],
          text: '已更新 **2 个文件**。直连握手超过 `3 秒` 会自动回退到中继，并从上次确认的位置继续接收消息。',
          code: {
            lang: 'rust',
            filename: 'transport.rs',
            content:
              'const TIMEOUT: Duration =\n    Duration::from_millis(3000);\n\nlet resume = HandshakeResume {\n    last_seq: cursor.last_acked_seq(),\n    prefer_lan: true,\n};',
          },
          fileSummary: [
            {
              file: 'transport.rs',
              add: 42,
              del: 11,
            },
            {
              file: 'PROTOCOL.md',
              add: 14,
              del: 2,
            },
          ],
        },
      ],
    },
    {
      id: 'sess-relay-bench',
      title: '中继心跳帧压测与 8MiB 限流校验',
      workspace: 'mobile-relay',
      hostId: 'mbp-studio',
      runnerId: 'agy',
      model: 'Gemini 3.1 Pro',
      effort: '极高',
      permission: 'auto_execute',
      status: 'running',
      progress: 64,
      pendingApproval: null,
      pendingQuestion: null,
      messages: [
        {
          id: 'rb1',
          role: 'user',
          origin: 'mobile',
          time: '10:50',
          text: '给 tether-relay 补一组心跳 ping/pong 延迟与 8MiB 超限帧拒收压测脚本。',
        },
        {
          id: 'rb2',
          role: 'assistant',
          time: '10:52',
          streaming: true,
          thinkingDuration: '正在流式分析 · 已耗时 14s',
          thinkingText:
            '正在构造 8,388,609 字节边界帧测试 payload，同时校验 relay.pong 返回的 relay_ts 单调性...',
          tools: [
            {
              name: 'read_file',
              target: 'mobile/relay/src/ws.rs',
              status: 'done',
              meta: '312 行',
            },
            {
              name: 'write_file',
              target: 'mobile/relay/tests/frame_limit.rs',
              status: 'running',
              meta: '写入中',
            },
          ],
          text: '已生成 `frame_limit.rs` 边界用例，正在补充高并发心跳延迟统计。可以插话调整采样间隔。',
        },
      ],
    },
    {
      id: 'approve',
      title: '验证中继回退与游标续传',
      workspace: 'mobile-relay',
      hostId: 'mbp-studio',
      runnerId: 'codex',
      model: 'GPT-5.4',
      effort: '高',
      permission: 'cli_default',
      status: 'approval',
      progress: 78,
      pendingApproval: {
        id: 'appr-1',
        tool: 'run_command',
        risk: '中风险 · 网络集成测试',
        command: 'cargo test -p tether-mobile-bridge lan_fallback_to_relay',
        cwd: '~/Developer/Tether/mobile/bridge',
        reason: '验证 3 秒 LAN 握手超时后无缝切回 WSS 中继并保持游标连续。',
      },
      pendingQuestion: null,
      messages: [
        {
          id: 'm3',
          role: 'user',
          origin: 'dot',
          time: '11:12',
          text: '顺便跑一下 `lan_fallback_to_relay` 集成测试确认不会丢帧。',
        },
        {
          id: 'm4',
          role: 'assistant',
          time: '11:13',
          thinkingDuration: '思考 1.8s · 准备执行测试',
          thinkingText: '已补齐回退游标断言，需要执行 cargo test 验证实际重放缓冲行为，请求用户审批执行命令。',
          tools: [
            {
              name: 'run_command',
              target: 'cargo test -p tether-mobile-bridge ...',
              status: 'pending',
              meta: '待审批',
            },
          ],
          text: '回退断言已经补齐。测试会启动本地桥接进程，需要你确认后执行。',
        },
      ],
    },
    {
      id: 'question',
      title: '确认压测参数',
      workspace: 'mobile-relay',
      hostId: 'mbp-studio',
      runnerId: 'agy',
      model: 'Gemini 3.1 Pro',
      effort: '极高',
      permission: 'auto_execute',
      status: 'question',
      progress: 64,
      pendingApproval: null,
      pendingQuestion: {
        id: 'q-1',
        title: '压测目标并发数确认',
        prompt: '检测到当前中继运行在单核测试容器，是否限制并发客户端上限以避免触发本地 ulimit？',
        options: [
          {
            id: 'opt-200',
            label: '200 并发（推荐）',
            desc: '覆盖常规多设备场景且稳定不抖动',
          },
          {
            id: 'opt-1000',
            label: '1000 并发极限压测',
            desc: '测试背压与 8MiB 单帧拒绝逻辑',
          },
        ],
      },
      messages: [
        {
          role: 'user',
          origin: 'local',
          time: '11:18',
          text: '把本周的中继压测加入夜间任务。',
        },
      ],
    },
    {
      id: 'sess-docs-v3',
      title: '同步插件 v3 契约与移动端槽位文档',
      workspace: 'docs',
      hostId: 'mini-lab',
      runnerId: 'agy',
      model: 'Gemini Neon',
      effort: '中',
      permission: 'cli_default',
      status: 'done',
      notification: true,
      progress: 100,
      pendingApproval: null,
      pendingQuestion: null,
      messages: [
        {
          id: 'd1',
          role: 'user',
          origin: 'local',
          time: '10:20',
          text: '更新 PLUGIN_CONTRACT.md 中移动端声明式卡片渲染的字段说明。',
        },
        {
          id: 'd2',
          role: 'assistant',
          time: '10:24',
          thinkingDuration: '思考 2.5s · 校验 Schema 一致性',
          thinkingText:
            '对比了 schemas/plugin-protocol-v3.schema.json 与 PLUGIN_CONTRACT.md，补充了 mobile_slot 降级规则。',
          tools: [
            {
              name: 'edit_file',
              target: 'PLUGIN_CONTRACT.md',
              status: 'done',
              meta: '+38 -4',
            },
          ],
          text: '已完成 `PLUGIN_CONTRACT.md` 与 `plugin-protocol-v3.schema.json` 的对齐，并通过了 `cargo test -p tether-plugins`。',
          fileSummary: [
            {
              file: 'PLUGIN_CONTRACT.md',
              add: 38,
              del: 4,
            },
          ],
        },
      ],
    },
    {
      id: 'sess-ui-gesture',
      title: '重构 Android 审批卡防键盘遮挡',
      workspace: 'Tether',
      hostId: 'mbp-studio',
      runnerId: 'claude',
      model: 'Sonnet 4.6',
      effort: '高',
      permission: 'read_only',
      status: 'idle',
      progress: 100,
      pendingApproval: null,
      pendingQuestion: null,
      messages: [
        {
          id: 'ug1',
          role: 'user',
          origin: 'mobile',
          time: '昨天 21:14',
          text: '排查软键盘弹起时，审批确认按钮和输入框重叠的根因。',
        },
        {
          id: 'ug2',
          role: 'assistant',
          time: '昨天 21:16',
          thinkingDuration: '思考 3.1s · 只读诊断完成',
          thinkingText: '检查了 Compose imePadding 与 Scaffold contentWindowInsets 的叠加顺序。',
          tools: [
            {
              name: 'read_file',
              target: 'ChatScreen.kt',
              status: 'done',
              meta: '只读',
            },
          ],
          text: '根因是底部审批栏使用了绝对浮层而未参与 `imePadding()` 测量。建议将审批卡收束为输入框正上方的粘性弹性插槽，随软键盘同步上推。',
        },
      ],
    },
    {
      id: 'docs2',
      title: '更新移动端槽位说明',
      workspace: 'docs',
      hostId: 'mbp-studio',
      runnerId: 'agy',
      model: 'Gemini Neon',
      effort: '中',
      permission: 'cli_default',
      status: 'done',
      notification: true,
      progress: 100,
      pendingApproval: null,
      pendingQuestion: null,
      messages: [
        {
          id: 'd1',
          role: 'user',
          origin: 'local',
          time: '10:20',
          text: '更新 PLUGIN_CONTRACT.md 中移动端声明式卡片渲染的字段说明。',
        },
        {
          id: 'd2',
          role: 'assistant',
          time: '10:24',
          thinkingDuration: '思考 2.5s · 校验 Schema 一致性',
          thinkingText:
            '对比了 schemas/plugin-protocol-v3.schema.json 与 PLUGIN_CONTRACT.md，补充了 mobile_slot 降级规则。',
          tools: [
            {
              name: 'edit_file',
              target: 'PLUGIN_CONTRACT.md',
              status: 'done',
              meta: '+38 -4',
            },
          ],
          text: '已完成 `PLUGIN_CONTRACT.md` 与 `plugin-protocol-v3.schema.json` 的对齐，并通过了 `cargo test -p tether-plugins`。',
          fileSummary: [
            {
              file: 'PLUGIN_CONTRACT.md',
              add: 38,
              del: 4,
            },
          ],
        },
      ],
    },
  ],
  plugins: [
    {
      id: 'agent-group',
      name: '智能体群聊',
      shortName: '群聊',
      icon: 'users',
      desc: '多 Agent 并行协作消息流与话题调度',
      badge: '3 条新消息',
      accent: '#6366F1',
      pinned: true,
    },
    {
      id: 'workspace-diff',
      name: '代码变更 Diff',
      shortName: 'Diff',
      icon: 'diff',
      desc: '实时审阅工作区改动与行级增删',
      badge: '+94 -17',
      accent: '#10B981',
      pinned: false,
    },
    {
      id: 'usage-panel',
      name: '用量分析',
      shortName: '用量',
      icon: 'gauge',
      desc: '调用趋势与 Token 消耗明细',

      accent: '#F59E0B',
      pinned: false,
    },
    {
      id: 'file-preview',
      name: '文件预览',
      shortName: '文件',
      icon: 'file',
      desc: '只读浏览宿主机工作区源码与文档',
      badge: 'Tether',
      accent: '#0EA5E9',
      pinned: false,
    },
  ],
  agentGroup: {
    members: [
      {
        id: 'planner',
        name: '规划者',
        role: 'Lead',
        color: '#6366F1',
        state: '在线',
      },
      {
        id: 'codex-1',
        name: 'Codex执行者-1',
        role: '后端/协议',
        color: '#10B981',
        state: '运行中',
      },
      {
        id: 'qa-1',
        name: '验收者-1',
        role: '自动验证',
        color: '#F59E0B',
        state: '待命',
      },
    ],
    messages: [
      {
        id: 'ag1',
        sender: '规划者',
        role: 'Lead',
        color: '#6366F1',
        time: '11:02',
        text: '本轮先跑通断线回退，再把真机切网测试交给验收组。@Codex执行者-1 同步一下进度。',
      },
      {
        id: 'ag2',
        sender: 'Codex执行者-1',
        role: '后端/协议',
        color: '#10B981',
        time: '11:08',
        text: '已修改 `transport.rs` 与 `PROTOCOL.md`，正在等待用户放行 `lan_fallback_to_relay` 集成测试。完成后立刻回传基准延迟数据。',
      },
      {
        id: 'ag3',
        sender: '验收者-1',
        role: '自动验证',
        color: '#F59E0B',
        time: '11:11',
        text: '收到。我来验证弱网切换，重点检查消息游标是否连续。',
      },
      {
        id: 'ag1',
        sender: '规划者',
        role: 'Lead',
        color: '#6366F1',
        time: '11:16',
        text: '@你 切网压测用 200 并发还是 1000 并发？请在待办确认参数。',
      },
      {
        id: 'ag2',
        sender: 'Codex执行者-1',
        role: '后端/协议',
        color: '#10B981',
        time: '11:20',
        text: '补充了单帧超过 8 MiB 的拒收用例，变更已经可以审阅。',
      },
    ],
  },
  diffs: [
    {
      repo: 'Tether',
      file: 'mobile/bridge/src/transport.rs',
      add: 42,
      del: 11,
      status: 'M',
      hunks: [
        {
          type: 'hunk',
          text: '@@ -84,9 +84,15 @@ impl LanProbeState {',
        },
        {
          type: 'ctx',
          text: '     pub async fn dial_with_fallback(&mut self) -> Result<Channel> {',
        },
        {
          type: 'del',
          text: '-        let timeout = Duration::from_secs(15);',
        },
        {
          type: 'add',
          text: '+        let timeout = Duration::from_millis(3000);',
        },
        {
          type: 'add',
          text: '+        let resume_seq = self.cursor.last_acked_seq();',
        },
        {
          type: 'ctx',
          text: '         match tokio::time::timeout(timeout, self.dial_lan()).await {',
        },
        {
          type: 'add',
          text: '+            Ok(Ok(ch)) => Ok(ch.with_resume_seq(resume_seq)),',
        },
        {
          type: 'del',
          text: '-            _ => self.connect_relay().await,',
        },
        {
          type: 'add',
          text: '+            _ => self.connect_relay_with_cursor(resume_seq).await,',
        },
        {
          type: 'ctx',
          text: '         }',
        },
      ],
    },
    {
      repo: 'Tether',
      file: 'mobile/PROTOCOL.md',
      add: 14,
      del: 2,
      status: 'M',
      hunks: [
        {
          type: 'hunk',
          text: '@@ -12,4 +12,9 @@',
        },
        {
          type: 'ctx',
          text: ' 两条通道共用设备令牌、快照、事件序号和重放缓冲。',
        },
        {
          type: 'add',
          text: '+LAN 握手探测超时默认收敛至 3000ms，超时立即回退自建中继。',
        },
        {
          type: 'add',
          text: '+回退握手携带 `last_seq`，宿主机仅重放增量事件帧。',
        },
      ],
    },
    {
      repo: 'mobile-relay',
      file: 'tests/frame_limit.rs',
      add: 38,
      del: 4,
      status: 'A',
      hunks: [
        {
          type: 'hunk',
          text: '@@ -0,0 +1,8 @@',
        },
        {
          type: 'add',
          text: '+const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;',
        },
        {
          type: 'add',
          text: '+#[tokio::test]',
        },
        {
          type: 'add',
          text: '+async fn rejects_oversized_relay_frame_cleanly() {',
        },
        {
          type: 'add',
          text: "+    let payload = vec![b'x'; MAX_FRAME_BYTES + 1];",
        },
        {
          type: 'add',
          text: '+    assert_eq!(send_frame(payload).await, Err(FrameError::TooLarge));',
        },
        {
          type: 'add',
          text: '+}',
        },
      ],
    },
    {
      repo: 'Tether',
      file: 'mobile/bridge/src/probe_old.rs',
      status: 'D',
      add: 0,
      del: 22,
      hunks: [
        { type: 'hunk', text: '@@ -1,22 +0,0 @@' },
        { type: 'del', text: '-pub const TIMEOUT_SECS: u64 = 15;' },
        { type: 'del', text: '-pub fn reset_cursor() {' },
        { type: 'del', text: '-    cursor.clear();' },
        { type: 'del', text: '-}' },
      ],
    },
    {
      repo: 'mobile-relay',
      file: 'src/ws.rs',
      status: 'M',
      add: 17,
      del: 6,
      hunks: [
        { type: 'hunk', text: '@@ -33,6 +33,9 @@ relay_message' },
        { type: 'ctx', text: ' pub async fn handle(frame: Frame) {' },
        { type: 'del', text: '-    forward(frame).await;' },
        { type: 'add', text: '+    if frame.len() > MAX_FRAME_BYTES {' },
        { type: 'add', text: '+        return reject(frame);' },
        { type: 'add', text: '+    }' },
        { type: 'add', text: '+    forward(frame).await;' },
        { type: 'ctx', text: ' }' },
      ],
    },
    {
      repo: 'mobile-relay',
      file: 'tests/legacy_ping.rs',
      status: 'D',
      add: 0,
      del: 16,
      hunks: [
        { type: 'hunk', text: '@@ -1,16 +0,0 @@' },
        { type: 'del', text: '-#[test]' },
        { type: 'del', text: '-fn ping_once() {' },
        { type: 'del', text: '-    assert!(ping().is_ok());' },
        { type: 'del', text: '-}' },
      ],
    },
  ],
  files: [
    {
      workspace: 'Tether',
      path: 'mobile/PROTOCOL.md',
      size: '32.8 KB',
      lang: 'markdown',
      updated: '刚刚',
      content:
        '# Tether Mobile LAN, Relay & Client Protocol (v1)\n\n1. 手机优先尝试已固定证书的局域网直连（超时 3000ms）。\n2. 不可用时自动回退自建中继，复用 last_seq 游标不丢帧。\n3. 单帧严格限制 8 MiB，中继零业务明文落盘。',
    },
    {
      workspace: 'Tether',
      path: 'mobile/bridge/src/transport.rs',
      size: '6.4 KB',
      lang: 'rust',
      updated: '4 分钟前',
      content:
        'pub const LAN_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(3000);\n\npub struct TransportCoordinator {\n    pub host_id: String,\n    pub cursor: ReplayCursor,\n    pub prefer_lan: bool,\n}',
    },
    {
      workspace: 'Tether',
      path: 'ARCHITECTURE.md',
      size: '18.2 KB',
      lang: 'markdown',
      updated: '2 小时前',
      content:
        '# Tether 架构设计\n\n- tether-core：零 UI 依赖会话状态机与事件总线\n- tether-bots：Dot / Grok Bot 适配器\n- tether-plugins：声明式 UI + 子进程隔离宿主\n- tether-app：GPUI 极简桌面宿主',
    },
    {
      workspace: 'mobile-relay',
      path: 'src/ws.rs',
      size: '5.1 KB',
      lang: 'rust',
      updated: '15 分钟前',
      content:
        'pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;\n\npub async fn handle(frame: Frame) {\n    if frame.len() > MAX_FRAME_BYTES {\n        return reject(frame);\n    }\n    forward(frame).await;\n}',
    },
    {
      workspace: 'mobile-relay',
      path: 'tests/frame_limit.rs',
      size: '1.2 KB',
      lang: 'rust',
      updated: '刚刚',
      content:
        '#[tokio::test]\nasync fn rejects_large_frames() {\n    let payload = vec![0; MAX_FRAME_BYTES + 1];\n    assert!(send_frame(payload).await.is_err());\n}',
    },
    {
      workspace: 'docs',
      path: 'guides/pairing.md',
      size: '2.5 KB',
      lang: 'markdown',
      updated: '昨天',
      content:
        '# 配对新设备\n\n在手机「主机」页选择扫码配对，用手机扫描桌面端显示的配对码。\n\n配对成功后，设备列表会显示连接方式和延迟。',
    },
    {
      workspace: 'docs',
      path: 'PLUGIN_CONTRACT.md',
      size: '8.2 KB',
      lang: 'markdown',
      updated: '昨天',
      content:
        '# 插件协议 v3\n\n- 插件进程独立运行。\n- 宿主负责渲染声明式视图。\n- 远端仅接收经过授权的界面。',
    },
  ],
  quickPrompts: [
    {
      label: '检查当前测试失败',
      text: '跑一下本工作区单元测试，只汇报失败项和根因。',
    },
    {
      label: '总结未提交改动',
      text: '总结当前 git diff 的核心改动和潜在回归风险。',
    },
    {
      label: '检查 LAN 延迟',
      text: '排查当前手机到 MacBook Pro 的直连延迟与重连日志。',
    },
    {
      label: '发起多 Agent 协作',
      text: '在智能体群聊中同步当前进度并请求验收者复核。',
    },
  ],
}

// 每个话题有独立的消息、未读标志与草稿键。
const rooms = [
  ['Tether', 'Tether 迭代', ['Android 重构', '交互验收', '桌面端同步']],
  ['Tether', '插件研发', ['插件协议', 'WebView 预览']],
  ['mobile-relay', '中继研发', ['心跳压测', '弱网回退']],
  ['mobile-relay', '部署值班', ['节点巡检', '灰度发布']],
  ['docs', '文档协作', ['配对指南', '接口校对']],
  ['docs', '版本发布', ['更新日志', '发布检查']],
].map(([workspace, name, titles], id) => ({
  workspace,
  name,
  id,
  members: id % 2 ? state.agentGroup.members.slice(1) : state.agentGroup.members,
  topics: titles.map((title, i) => ({
    title,
    unread: (id === 0 && i === 1) || (id === 2 && i === 0) || (id === 4 && i === 1),
    list:
      id === 0 && i === 0
        ? state.agentGroup.messages
        : [
            {
              ...state.agentGroup.messages[id % 2],
              text: '「' + title + '」本轮改动已整理好，讨论范围限定在 ' + workspace + '。',
            },
            { ...state.agentGroup.messages[2], text: '我来核对这次的变更。@你 有需要优先验证的场景吗？' },
          ],
  })),
}))

// 演示账本与会话树分离，清除通知不会改写历史消耗。
const ledger = state.sessions.map((s, index) => ({
  workspace: s.workspace,
  hostId: s.hostId,
  runner: s.runnerId,
  title: s.title,
  days: Array.from({ length: 30 }, (_, i) => {
    const calls = ((i * 17 + index * 13 + i * index * 7 + i * i * 3) % 47) + 4
    return { calls, tokens: calls * (285 + ((index * 73 + i * 17) % 301)) }
  }),
}))
