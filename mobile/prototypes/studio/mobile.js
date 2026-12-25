const v = Number(document.body.dataset.version)
const $ = (selector) => document.querySelector(selector)
const main = $('main'),
  overlay = $('#overlay')
const esc = (value) =>
  String(value)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
const btn = (act, body, cls = '', title = '') =>
  `<button type="button" data-act="${act}" class="${cls}" ${title ? 'aria-label="' + title + '" title="' + title + '"' : ''}>${body}</button>`
const ib = (act, name, title, cls = 'round') => btn(act, icon(name), cls, title)
const dot = '<i class="dot"></i>'
const plugins = { group: '智能体群聊', diff: '代码变更 Diff', usage: '用量面板', files: '文件预览' }
const short = { group: '群聊', diff: 'Diff', usage: '用量', files: '文件' }
const hosts = [
  { name: 'MacBook Pro', place: '工作室', link: '局域网', ms: 12, quota: [82, 64] },
  { name: 'Mac mini', place: '家中', link: '中继', ms: 48, quota: [53, 91] },
]
const spaces = ['Tether', 'mobile-relay', 'docs']
const states = {
  run: '运行中',
  ask: '待审批',
  question: '待回答',
  done: '已完成',
  stop: '已停止',
  deny: '已拒绝',
}
const options = {
  space: spaces,
  runner: ['Codex', 'Antigravity'],
  model: ['GPT-5.4', 'GPT-5.3 Codex'],
  depth: ['低', '中', '高', '极高'],
  permission: ['跟随 CLI 原生', '只读', '自动执行'],
}
const fields = { space: '工作区', runner: '执行器', model: '模型', depth: '思考强度', permission: '全局权限' }
let config = {
  space: spaces[0],
  runner: 'Codex',
  model: options.model[0],
  depth: '高',
  permission: options.permission[0],
}
const sample = [
  [
    '优化移动端重连策略',
    0,
    'run',
    '验证断线恢复逻辑',
    68,
    '手机',
    '切换网络时经常掉线，帮我优化重连策略，避免重复连接。',
  ],
  [
    '运行桥接集成测试',
    1,
    'ask',
    'cargo test -p tether-mobile-bridge',
    0,
    '本地',
    '跑一下桥接集成测试，确认握手和断线恢复正常。',
  ],
  ['补全插件协议文档', 2, 'run', '整理事件订阅示例', 42, 'Dot Bot', '把新增的事件订阅示例整理到插件协议里。'],
  ['选择日志保留周期', 0, 'question', '本地日志保留多久？', 0, '本地', '清理过期日志，控制本地磁盘占用。'],
  ['修复深色模式对比度', 0, 'done', '已更新主题变量', 100, '手机', '调高夜间模式下提示文本的对比度。'],
  ['精简握手流程', 1, 'done', '通过 12 项测试', 100, 'Dot Bot', '减少握手时的重复请求。'],
  ['更新快速上手指南', 2, 'done', '已更新 README.md', 100, '本地', '为安装步骤补充一段示例。'],
]
function workspace(i) {
  const sessions = sample.map(([name, space, status, step, progress, source, prompt], id) => ({
    id: String(id),
    name,
    space: spaces[space],
    status,
    step,
    progress,
    source,
    prompt,
    history: [],
    runner: id === 2 ? 'Antigravity' : 'Codex',
    model: id === 2 ? 'Gemini 3 Pro' : 'GPT-5.4',
    depth: '高',
  }))
  if (i) {
    sessions.splice(1, 2)
    sessions[0].name = '验证家庭网络重连'
    sessions[0].source = '本地'
  }
  return {
    sessions,
    tabs: [sessions[0].id, ...(i ? ['3'] : ['1']), 'group', 'diff', 'usage', 'files'],
    id: '0',
    messages: [],
    events: ['group', 'test', 'latency'],
  }
}
const machines = hosts.map((_, i) => workspace(i))
let machine = 0,
  data = machines[0],
  screen = v === 5 ? 'queue' : v === 8 ? 'tabs' : 'chat',
  dock = v === 6
let sheets = [],
  query = '',
  filter = '全部',
  scope = '全部',
  island = 'auto',
  file = 0,
  editing = false
const drafts = {}
const task = (id) => data.sessions.find((t) => t.id === id)
const active = () => task(data.id)
const pending = () => data.sessions.filter((t) => ['ask', 'question'].includes(t.status))
const host = () => hosts[machine]
const sheet = () => sheets.at(-1) || ''
const draftKey = () =>
  machine +
  '-' +
  (sheets.includes('new') || screen === 'new' ? 'new' : screen === 'group' ? 'group' : data.id)
const isDark = () => document.body.classList.contains('dark')
function theme(dark) {
  document.body.classList.toggle('dark', dark)
  if (parent !== window) parent.postMessage({ dark }, '*')
}
theme(location.hash === '#dark')
$('#system span').innerHTML =
  '<svg width="65" height="14" viewBox="0 0 65 14" fill="currentColor"><path d="M1 12h3V9H1zm4 0h3V6H5zm4 0h3V4H9zm4 0h3V1h-3zM21 4Q30 -2 39 4L30 13Z"/><rect x="44" y="2" width="18" height="10" rx="2.5" fill="none" stroke="currentColor"/><rect x="46" y="4" width="13" height="6" rx="1"/><path d="M64 5h1v4h-1z"/></svg>'
let noticeTimer
function toast(text) {
  const el = $('#notice')
  el.textContent = text
  el.classList.add('visible')
  clearTimeout(noticeTimer)
  noticeTimer = setTimeout(() => el.classList.remove('visible'), 2050)
}
function hostButton(detail = false) {
  const h = host()
  return btn(
    'hosts',
    icon('laptop', 19) +
      `<span>${h.name}${detail ? ' · ' + h.place : ''}</span>${dot}${h.ms} ms${icon('down', 14)}`,
    'host',
  )
}
function wave(width = 62) {
  return `<svg class="wave" width="${width}" height="30" viewBox="0 0 72 30">${[3, 6, 4, 9, 16, 10, 25, 14, 7, 10, 19, 27, 11, 6, 8, 16, 9, 4].map((h, i) => `<rect x="${i * 4}" y="${15 - h / 2}" width="2.5" height="${h}" rx="1.25" style="animation-delay:-${i * 0.21}s"/>`).join('')}</svg>`
}
function gate(t, compact = false) {
  const ask = t.status === 'ask'
  return `<article class="gate ${compact ? 'compact' : ''}" data-gate="${t.id}" data-kind="${t.status}">
 ${btn('session:' + t.id, icon(ask ? 'shield' : 'help', 20) + `<b>${ask ? '需要你拍板' : '需要你回答'}</b><small>${t.space}${icon('right', 14)}</small>`, 'gate-head')}
 ${!compact ? `<strong>${esc(t.name)}</strong>` : ''}
 <div class="command">${ask ? icon('terminal', 16) : ''}${t.step}</div>
 <div class="choices">${(ask ? ['拒绝', '始终允许', '允许本次'] : ['7 天', '14 天', '30 天']).map((label, i) => btn('decide:' + t.id + ':' + i, (i === 2 ? icon('check', 16) : '') + label)).join('')}</div></article>`
}
function tag(t) {
  return `<small class="state ${t.status}">${t.status === 'run' ? dot : ''}${states[t.status]}</small>`
}
function sessionRow(t) {
  return btn(
    'session:' + t.id,
    icon(t.status === 'question' ? 'help' : 'chat', 18) +
      `<span class="grow">${esc(t.name)}<small>${t.space} · ${t.runner}</small></span>${tag(t)}${icon('right', 14)}`,
    'row',
  )
}
function queue() {
  const running = data.sessions.filter((t) => t.status === 'run'),
    waiting = pending()
  return `<div class="scroll queue">
 <div class="top">${hostButton(true)}${ib('search', 'search', '搜索会话')}</div>
 <div class="line"><h1>任务队列</h1>${btn('inbox', icon('layers', 16) + '待处理 ' + waiting.length, 'sub')}</div>
 ${waiting.length ? gate(waiting[0]) : `<p class="quiet">${icon('check')} 暂无待处理请求</p>`}
 <div class="line"><h2>运行中 <em>${running.length}</em></h2>${btn('search:run', '查看全部' + icon('right', 14), 'sub')}</div>
 ${running.map((t, i) => btn('session:' + t.id, `<div class="line"><b>${esc(t.name)}</b>${wave()}</div><small>${t.space} <span>·</span> ${t.runner}<span class="push">${t.progress}%</span></small><div class="bar"><i style="width:${t.progress}%"></i></div><small>${esc(t.step)}</small>`, 'running ' + (i % 2 ? 'blue' : ''))).join('') || '<p class="quiet">任务已结束，点 + 派发新任务</p>'}
 <div class="line"><h2>最近会话</h2>${btn('search', '全部会话' + icon('right', 14), 'sub')}</div>
 ${spaces
   .map((space) => {
     const list = data.sessions.filter((t) => t.space === space && t.status !== 'run')
     return list.length
       ? `<div class="recent">${btn('scope:' + space, icon('folder', 18) + space + icon('right', 14), 'folder')}${list.map(sessionRow).join('')}</div>`
       : ''
   })
   .join('')}
 </div><nav class="queue-nav">${btn('queue', icon('pulse') + '队列', 'selected')}${btn('search', icon('chat') + '会话')}${btn('plugins', icon('grid') + '插件')}${btn('settings', icon('tune') + '设置')}</nav>${ib('new', 'plus', '快速派发', 'fab')}`
}
function islandView() {
  const t = pending()[0],
    open = island === 'auto' && t
  const event = data.events[0]
  return `<div class="island-wrap"><div class="island ${open ? 'expanded' : ''}">
 ${open ? gate(t, true) : btn('events', wave(30) + (t ? states[t.status] + ' · ' + pending().length : event ? eventLabels[event] : 'Tether 在线') + icon('down', 14), 'capsule')}
 ${open ? ib('fold', 'up', '收起实时岛', 'fold') : ''}</div></div>`
}
const eventLabels = { test: '单元测试通过', group: '群聊 @你', latency: '延迟波动' }
function topbar() {
  const title = plugins[screen] || esc(active().name)
  const n = pending().length
  if (v === 6) return `<div class="readonly">${dot}<b>${screen === 'steps' ? '执行步骤' : title}</b></div>`
  if (v === 7)
    return (
      islandView() +
      `<div class="reader-top">${ib('search', 'queue', '切换会话')}${btn('hosts', active().space + dot + host().ms + ' ms', 'sub')}${ib('new', 'plus', '新会话')}</div>`
    )
  return `<div class="top">${v === 5 ? ib('queue', 'back', '返回队列') : ib('tabs', 'layers', '总览')}<b class="grow">${title}</b>${n ? btn('inbox', icon('shield', 16) + n, 'alert') : ''}${ib('plugins', 'grid', '远程插件')}</div>
 ${v === 5 && ['chat', 'diff', 'steps'].includes(screen) ? `<div class="seg">${['chat', 'diff', 'steps'].map((key, i) => btn('view:' + key, ['对话流', '变更 Diff', '执行步骤'][i], screen === key ? 'selected' : '')).join('')}</div>` : ''}`
}
function parameters(cfg = config) {
  return ['space', 'runner', 'model', 'depth', 'permission']
    .map((key) =>
      btn(
        'choose:' + key,
        (key === 'depth' ? '思考 · ' : '') +
          esc(key === 'permission' ? config.permission : cfg[key]) +
          icon('down', 12),
        'chip',
      ),
    )
    .join('')
}
function dockPanel() {
  const t = active()
  return `<div class="panel"><div class="grip" data-act="toggleDock"></div>
 <div class="line">${hostButton()}${btn('view:usage', host().quota[0] + '%', 'quota', 'Codex 剩余额度')}${ib('search', 'search', '搜索与筛选')}${ib('settings', 'tune', '设置和额度')}${ib('new', 'plus', '新建会话', 'round primary')}</div>
 <div class="belt">${data.sessions.map((s) => btn('session:' + s.id, `<small>${s.space} ${tag(s)}</small><b>${esc(s.name)}</b>`, 'mini ' + (s === t ? 'current' : ''))).join('')}</div>
 <div class="tools">${Object.keys(plugins)
   .map((key) => btn('view:' + key, icon(key, 19) + short[key]))
   .join('')}</div>
 <div class="belt">${parameters(t)}</div></div>`
}
function composer(fresh = false) {
  const group = screen === 'group' && !fresh
  const running = !fresh && !group && active().status === 'run'
  const hint = fresh
    ? '描述你想完成的任务…'
    : group
      ? '发送群消息…'
      : running
        ? '插话，调整执行方向…'
        : '继续对话…'
  return `<form class="composer">
 ${!fresh && v === 6 ? btn('toggleDock', icon(dock ? 'down' : 'grid', 24), 'orb', '展开或收起操控台') : ''}
 <div class="input">${!fresh && v !== 6 ? ib(v === 7 ? 'tools' : 'settings', v === 7 ? 'plus' : 'tune', '会话工具') : ''}
 <textarea rows="1" aria-label="${hint}" placeholder="${hint}">${esc(drafts[draftKey()] || '')}</textarea>
 ${running ? ib('stop', 'stop', '停止执行', 'round halt') : ''}
 <button class="round primary" aria-label="${running ? '插话' : '发送'}">${icon('send')}</button></div></form>`
}
function footer() {
  const n = pending().length,
    run = active().status === 'run',
    write = ['chat', 'group'].includes(screen)
  if (v === 6)
    return `<div class="dock ${dock ? 'opened' : ''}">
 <div class="rail">${
   n
     ? btn(
         'inbox',
         icon('shield', 17) +
           pending()
             .map((t) => states[t.status])
             .join(' · ') +
           ' ' +
           n,
         'alert',
       )
     : ''
 }${screen === 'chat' ? btn('view:steps', (run ? wave(24) : icon('steps', 16)) + '执行步骤', 'sub') : btn('view:chat', '返回对话', 'sub')}${ib('toggleDock', dock ? 'down' : 'up', '操控台')}</div>
 ${dock ? dockPanel() : ''}${!dock && ['diff', 'files'].includes(screen) ? `<div class="belt">${changes.map(([name], i) => btn('file:' + i, name, 'chip')).join('')}</div>` : ''}${write ? composer() : btn('view:chat', icon('chat') + '返回会话', 'wide primary')}</div>`
  return `<footer>${v === 8 ? `<div class="tab-strip">${btn('tabs', icon('tabs', 18) + active().space + ' · ' + data.tabs.length + (n ? '<i class="badge"></i>' : ''), 'tab-switch')}</div>` : ''}
 ${v === 7 ? `<div class="rail">${btn('tools', icon('grid', 16) + '工具', 'sub')}${btn('events', icon('island', 16) + '动态 ' + (n + data.events.length), 'sub')}${btn('search', icon('layers', 16) + '会话', 'sub')}</div>` : ''}
 ${write ? composer() : btn('view:chat', icon('chat') + '返回对话', 'wide primary')}
 ${v === 5 ? ib('new', 'plus', '快速派发', 'fab') : ''}</footer>`
}
const changes = [
  [
    'Reconnect.kt',
    'private val retryDelay = 1000',
    'private val retryDelay = 1500',
    'if (isConnecting) return',
    'scheduleRetry(retryDelay)',
  ],
  ['HostLink.kt', 'socket.open()', 'socket.openOnce()', 'state = Connecting', 'observeLink()'],
  [
    'RetryTest.kt',
    'advanceTimeBy(1000)',
    'advanceTimeBy(1500)',
    'assertEquals(1, attempts)',
    'assertTrue(connected)',
  ],
]
function trace(t, full = false) {
  const steps =
    t.id === '0'
      ? ['检查网络监听与重试时序', '读取 HostLink.kt', '修改 Reconnect.kt']
      : ['分析任务范围', '检查工作区 ' + t.space, '整理执行计划']
  return `<details class="trace" ${full ? 'open' : ''}><summary>${icon('bulb', 17)} 思考与工具调用 · ${steps.length} 步 ${icon('down', 14)}</summary>
 ${steps.map((s) => `<p>${icon('check', 15)}${s}</p>`).join('')}
 <p>${t.status === 'run' ? wave(28) : icon('terminal', 16)}${esc(t.step)}</p></details>`
}
function message(source, body, mine = false) {
  return `<section class="message ${mine ? 'mine' : ''}"><small>${icon({ 手机: 'phone', 本地: 'laptop', 'Dot Bot': 'bot', 规划者: 'layers', 执行者: 'terminal', 验收者: 'check' }[source] || 'spark', 15)}${source}</small><div>${body}</div></section>`
}
function chat() {
  const t = active()
  const answer =
    t.id === '0'
      ? `<b>找到了两处重复连接的触发点。</b><p>网络恢复和定时重试会同时调用 <code>connect()</code>。我加了连接状态检查，并将重试间隔调整为 1.5 秒。</p>
 <pre><small>kotlin</small><span>if</span> (isConnecting) <span>return</span>
scheduleRetry(<i>1500L</i>)</pre>
 ${btn('view:diff', icon('diff', 18) + '3 个文件变更 <ins>+24</ins> <del>−8</del>' + icon('right', 16), 'change-link')}`
      : {
          1: '已检查测试环境。集成测试会启动本地桥接进程。',
          2: '已梳理 <code>events.subscribe</code> 的用法，正在补充订阅示例。',
          3: '清理任务将在主机空闲时运行。请选择日志保留周期。',
          4: '已调高辅助文本对比度，并检查了两种主题。',
          5: '已移除重复握手请求，12 项测试全部通过。',
          6: '已在 README.md 补充 Android 配对示例。',
        }[t.id]
  return `<div class="chat">
 ${v === 7 ? `<h1>${esc(t.name)}</h1><small>${t.runner} · ${t.model} · ${t.depth}强度思考</small>` : ''}
 ${t.prompt ? message(t.source, esc(t.prompt), true) + trace(t) + message(t.runner, answer) : ''}
 ${t.history.map((m) => message(m.from, esc(m.body), m.from === '手机')).join('')}
 ${pending().includes(t) ? (v === 6 || v === 7 ? btn('inbox', icon('shield') + states[t.status] + ' · ' + t.step, 'wide alert') : gate(t)) : ''}
 ${t.status === 'run' ? `<div class="live">${wave(40)} ${esc(t.step)}<span class="push">${t.progress}%</span></div>` : tag(t)}
 </div>`
}
function usage() {
  return `<div class="usage"><h2>${host().name} · 剩余额度</h2>${['Codex', 'Antigravity'].map((name, i) => `<div class="meter ${i ? 'blue' : ''}"><div class="line">${name}<b>${host().quota[i]}%</b></div><div class="bar"><i style="width:${host().quota[i]}%"></i></div><small>${i ? '明天 08:00' : '2 小时后'} 重置</small></div>`).join('')}</div>`
}
function bars() {
  return `<div class="bars">${[27, 42, 69, 48, 88, 75, 54].map((n, i) => `<span><i style="height:${n}%"></i>${'一二三四五六日'[i]}</span>`).join('')}</div>`
}
function content() {
  const t = active()
  if (screen === 'chat') return chat()
  const title = `<h1>${plugins[screen] || '执行步骤'}</h1>`
  switch (screen) {
    case 'steps':
      return (
        title +
        tag(t) +
        trace(t, true) +
        (t.id === '0' ? btn('view:diff', icon('diff') + '查看 3 个文件变更', 'wide') : '') +
        t.history.map((m) => message(m.from, esc(m.body))).join('')
      )
    case 'group':
      return (
        (v === 6 ? '' : btn('view:chat', icon('back', 15) + '返回对话', 'sub')) +
        title +
        `<small>Android 迭代 · 3 位智能体在线 ${dot}</small>` +
        message('规划者', '@执行者 请检查断线后两条重试路径。') +
        message('执行者', '已加互斥检查，变更在 <code>Reconnect.kt</code>。') +
        message('验收者', '12 项单测通过。<b>@你</b> 需要追加切网测试吗？') +
        data.messages.map((m) => message(m.from, esc(m.body), m.from === '手机')).join('')
      )
    case 'usage':
      return (
        title + usage() + '<h2>近 7 日调用量</h2>' + bars() + btn('hosts', '切换主机' + icon('right'), 'wide')
      )
    case 'diff':
      return (
        title +
        `<small>Tether / main · 3 个文件 <ins>+24</ins><del>−8</del></small>` +
        changes
          .map(
            (
              [name, minus, plus, line, end],
              i,
            ) => `<details open class="diff"><summary>${icon('down', 14)}${name}${ib('file:' + i, 'external', '预览文件')}</summary><pre>  ${line}
<del>− ${minus}</del>
<ins>+ ${plus}</ins>
  ${end}</pre></details>`,
          )
          .join('')
      )
    case 'files':
      return (
        title +
        `<small>Tether / mobile / src</small><div class="belt">${changes.map(([name], i) => btn('file:' + i, name, 'chip ' + (file === i ? 'primary' : ''))).join('')}</div><pre class="source"><span>package</span> xyz.tether.mobile

<span>class</span> ${changes[file][0].split('.')[0]} {
    ${changes[file][2]}

    <span>fun</span> start() {
        ${changes[file][3]}
        ${changes[file][4]}
    }
}</pre>` +
        btn('view:diff', '查看变更' + icon('diff'), 'wide')
      )
  }
}
function tabCard(key) {
  const t = task(key),
    wait = pending().includes(t),
    run = t?.status === 'run'
  const preview = t
    ? `<small>${t.space} · ${t.runner}</small><p>${esc(t.prompt || t.history[0]?.body || '')}</p>${wait ? `<code>${t.step}</code>` : run ? wave(75) : tag(t)}`
    : {
        group:
          '<p><b>规划者</b> 检查重试路径</p><p><b>执行者</b> 已加互斥检查</p><p><b>验收者</b> @你 追加测试？</p>',
        diff: '<small>Reconnect.kt</small><code>  fun retry() <del>− 1000</del><ins>+ 1500</ins></code><small>3 个文件 · +24 −8</small>',
        usage: bars(),
        files:
          '<small>Reconnect.kt</small><code>class Reconnect {<br>　fun start() {<br>　　retry()<br>　}<br>}</code>',
      }[key]
  return `<article class="leaf ${run ? 'glow' : ''}" data-tab="${key}">
 ${btn((t ? 'session:' : 'view:') + key, `<div class="leaf-title">${icon(t ? 'chat' : key, 17)}<b>${esc(t?.name || plugins[key])}</b></div><div class="miniature">${preview}</div>`, 'preview')}
 ${ib('closeTab:' + key, 'x', '关闭活页卡', 'close-tab')}
 ${wait ? btn('gate:' + key, icon('shield', 15) + states[t.status], 'flag') : run ? `<span class="flag">${dot}运行中 · ${t.progress}%</span>` : ''}</article>`
}
function tabs() {
  return `<div class="scroll stack">
 <div class="line"><h1>活页卡 <em>${data.tabs.length}</em></h1>${ib('search', 'search', '全部会话')}${ib('settings', 'tune', '设置')}</div>
 <div class="belt">${['全部', ...spaces, '插件'].map((s) => btn('filterTabs:' + s, s, 'chip ' + (s === scope ? 'primary' : ''))).join('')}</div>
 <div class="cards">${
   data.tabs
     .filter((key) => scope === '全部' || (task(key)?.space || '插件') === scope)
     .map(tabCard)
     .join('') || btn('search', '打开会话', 'wide')
 }</div>
 </div><div class="stack-nav">${hostButton()}${ib('inbox', 'shield', '待处理', 'round ' + (pending().length ? 'alert' : ''))}${ib('plugins', 'grid', '插件')}${ib('new', 'plus', '新开活页卡', 'round primary')}</div>`
}
function newTask() {
  return `<div class="dispatch"><h1>${v === 7 ? '想完成什么？' : v === 8 ? '新开活页卡' : '新建任务'}</h1>${composer(true)}
 <div class="params">${parameters()}</div>
 ${v === 8 ? pluginButtons() : ''}</div>`
}
function pluginButtons() {
  return `<div class="plugin-list">${Object.keys(plugins)
    .map((key) => btn('view:' + key, icon(key) + plugins[key] + icon('right', 16), 'row'))
    .join('')}</div>`
}
function searchResults() {
  return (
    data.sessions
      .filter(
        (t) =>
          (filter === '全部' || filter === t.status || filter === t.space) &&
          [t.name, t.space, t.runner, t.prompt].join(' ').toLowerCase().includes(query.toLowerCase()),
      )
      .map(sessionRow)
      .join('') || '<p class="quiet">没有匹配的会话，试试其他关键词</p>'
  )
}
function sheetBody() {
  const [type, key] = sheet().split(':')
  switch (type) {
    case 'new':
      return newTask()
    case 'plugins':
      return '<h2>远程插件</h2>' + pluginButtons()
    case 'tools':
      return (
        '<h2>会话工具</h2>' +
        pluginButtons() +
        btn('settings', icon('tune') + '主机与设置', 'row') +
        btn('new', icon('plus') + '新建会话', 'row')
      )
    case 'search':
      return `<h2>全部会话</h2><label class="search">${icon('search', 18)}<input value="${esc(query)}" placeholder="搜索会话、工作区或执行器"></label><div class="belt">${['全部', 'run', 'ask', 'question', ...spaces].map((x) => btn('filter:' + x, states[x] || x, 'chip ' + (filter === x ? 'primary' : ''))).join('')}</div><div class="results">${searchResults()}</div>${btn('new', icon('plus') + '新建会话', 'wide primary')}`
    case 'hosts':
      return (
        '<h2>切换主机</h2>' +
        hosts
          .map((h, i) =>
            btn(
              'host:' + i,
              icon('laptop') +
                `<span class="grow">${h.name} · ${h.place}<small>${dot} 在线 · ${h.link} · ${h.ms} ms</small></span>` +
                (machine === i ? icon('check') : ''),
              'row',
            ),
          )
          .join('') +
        btn('pair', icon('scan') + '扫码配对', 'wide') +
        usage() +
        btn('settings', icon('tune') + '主机设置', 'row')
      )
    case 'pair':
      return `<h2>扫码配对</h2><div class="scanner">${icon('scan', 110)}</div><p class="quiet">演示模式 · 扫描桌面端配对码</p>${btn('paired', '模拟扫码成功', 'wide primary')}`
    case 'settings':
      return `<h2>主机与设置</h2>${hostButton(true)} ${usage()}${btn('theme', icon(isDark() ? 'sun' : 'theme') + '切换' + (isDark() ? '浅色' : '深色') + '主题', 'row')}${btn('choose:permission', icon('shield') + '全局权限<span class="push">' + config.permission + '</span>' + icon('right', 15), 'row')}<h3>当前会话</h3><div class="params">${parameters(active())}</div>`
    case 'choose': {
      const cfg = editing ? active() : config
      const opts =
        key === 'model' && cfg.runner === 'Antigravity' ? ['Gemini 3 Pro', 'Gemini 3 Flash'] : options[key]
      return (
        `<h2>${fields[key]}</h2>` +
        opts
          .map((x, i) =>
            btn(
              'set:' + key + ':' + i,
              x + ((key === 'permission' ? config : cfg)[key] === x ? icon('check') : ''),
              'row',
            ),
          )
          .join('')
      )
    }
    case 'inbox':
    case 'events':
    case 'gate': {
      const list = key ? [task(key)] : pending()
      return (
        '<h2>' +
        (type === 'events' ? '实时动态' : '待处理') +
        '</h2>' +
        list.map((t) => gate(t)).join('') +
        (!list.length ? '<p class="quiet">请求已全部处理</p>' : '') +
        (type === 'events'
          ? data.events
              .map((k) =>
                btn(
                  'event:' + k,
                  icon({ group: 'group', test: 'check', latency: 'pulse' }[k]) +
                    eventLabels[k] +
                    ' · ' +
                    { group: '验收者', test: '12 / 12', latency: '86 → ' + host().ms + ' ms' }[k],
                  'row',
                ),
              )
              .join('')
          : '')
      )
    }
    case 'closeTab':
      return `<h2>${esc(task(key).name)}</h2>${btn('remove:' + key, '仅关闭活页卡', 'wide')}${btn('cancel:' + key, '停止任务并关闭', 'wide danger')}`
  }
}
function drawOverlay() {
  main.inert = Boolean(sheet())
  overlay.innerHTML = sheet()
    ? `<div class="shade" data-act="dismiss"></div><section class="sheet" role="dialog" aria-label="操作面板"><div class="grip"></div>${ib('dismiss', 'x', '关闭', 'dismiss')}${sheetBody()}</section>`
    : ''
  if (sheet() === 'new') {
    const input = $('.sheet textarea')
    input.style.height = Math.min(94, input.scrollHeight) + 'px'
    input.focus()
  }
}
function draw(mode = 'keep') {
  const beforeIsland = $('.island')?.getBoundingClientRect()
  const beforeDock = $('.dock')?.getBoundingClientRect()
  const prev = $('.scroll'),
    pos = prev?.scrollTop || 0,
    traceOpen = $('.trace')?.open
  const offsets = [...main.querySelectorAll('.belt')].map((el) => el.scrollLeft)
  const focus = main.querySelector('textarea:focus')
  main.className = screen
  main.innerHTML =
    screen === 'queue'
      ? queue()
      : screen === 'tabs'
        ? tabs()
        : screen === 'new'
          ? ib('view:chat', 'x', '取消新建', 'round cancel') + newTask()
          : topbar() + `<div class="scroll body">${content()}</div>` + footer()
  const next = $('.scroll')
  if (beforeIsland && $('.island')) {
    const box = $('.island').getBoundingClientRect()
    if (box.width !== beforeIsland.width || box.height !== beforeIsland.height) {
      animate(
        $('.island'),
        [
          { transform: `scale(${beforeIsland.width / box.width},${beforeIsland.height / box.height})` },
          { transform: 'none' },
        ],
        480,
      )
      animate(
        next,
        [{ transform: `translateY(${beforeIsland.height - box.height}px)` }, { transform: 'none' }],
        480,
      )
    }
  }
  if (beforeDock && $('.dock') && mode === 'keep') {
    const shift = beforeDock.top - $('.dock').getBoundingClientRect().top
    if (shift) animate($('.dock'), [{ transform: 'translateY(' + shift + 'px)' }, { transform: 'none' }], 420)
  }
  main.querySelectorAll('textarea').forEach((el) => (el.style.height = Math.min(94, el.scrollHeight) + 'px'))
  if (next && mode !== 'start') next.scrollTop = mode === 'end' ? next.scrollHeight : pos
  if (mode !== 'start') {
    main.querySelectorAll('.belt').forEach((el, i) => (el.scrollLeft = offsets[i] || 0))
    if (traceOpen && $('.trace')) $('.trace').open = true
    if (focus && $('main textarea')) $('main textarea').focus({ preventScroll: true })
  }
  drawOverlay()
  if (screen === 'new' && !sheet()) $('main textarea').focus()
}
const reduced = matchMedia('(prefers-reduced-motion: reduce)')
// Sample a damped spring for the dock, expanded cards and live island.
const spring =
  'linear(' +
  Array.from({ length: 51 }, (_, i) => {
    const t = i / 50
    return i === 50 ? 1 : (1 - Math.exp(-6 * t) * (Math.cos(9 * t) + (2 / 3) * Math.sin(9 * t))).toFixed(4)
  }).join(',') +
  ')'
function animate(el, frames, duration = 370) {
  if (!reduced.matches && el)
    return el.animate(frames, {
      duration,
      easing: CSS.supports('animation-timing-function', spring) ? spring : 'cubic-bezier(.2,.92,.3,1.1)',
    })
}
function navigate(page) {
  const origin =
    page === 'chat' && screen === 'queue'
      ? document.querySelector('.running[data-act="session:' + data.id + '"]')
      : screen === 'tabs'
        ? document.querySelector('.leaf[data-tab="' + (plugins[page] ? page : data.id) + '"]')
        : null
  const from = origin?.getBoundingClientRect()
  screen = page
  sheets = []
  dock = false
  scope = '全部'
  if (v === 8 && page !== 'tabs') {
    const key = plugins[page] ? page : data.id
    if (!data.tabs.includes(key)) data.tabs.unshift(key)
  }
  draw('start')
  if (from) {
    const to = main.getBoundingClientRect()
    animate(
      main,
      [
        {
          transform: `translate(${from.left + from.width / 2 - to.width / 2}px,${from.top + from.height / 2 - to.top - to.height / 2}px) scale(${from.width / to.width},${from.height / to.height})`,
          opacity: 0.35,
          borderRadius: '40px',
        },
        { transform: 'none', opacity: 1, borderRadius: '0' },
      ],
      410,
    )
  } else
    animate($('.body') || $('.cards') || main, [
      { opacity: 0.4, transform: 'translateY(12px) scale(.96)' },
      { opacity: 1, transform: 'none' },
    ])
}
function show(name) {
  if (sheet() === name) return
  sheets.push(name)
  drawOverlay()
}
function stream(t, response) {
  clearInterval(t.timer)
  t.status = 'run'
  t.step = '正在分析工作区'
  t.progress = 2
  const m = { from: t.runner, body: '正在思考…' }
  t.history.push(m)
  let count = 0
  t.timer = setInterval(() => {
    count++
    if (count < 6) return
    m.body = response.slice(0, count - 5)
    t.progress = Math.round((100 * m.body.length) / response.length)
    t.step = count < 16 ? '读取相关文件' : '整理执行结果'
    if (m.body === response) {
      clearInterval(t.timer)
      t.status = 'done'
      t.step = '执行完成'
    }
    if (!data.sessions.includes(t) || sheet()) return
    if (screen === 'queue') {
      const card = main.querySelector('.running[data-act="session:' + t.id + '"]')
      if (card) {
        card.querySelector('.push').textContent = t.progress + '%'
        card.querySelector('.bar i').style.width = t.progress + '%'
        card.querySelector('small:last-child').textContent = t.step
      }
    }
    if (screen === 'tabs') {
      const flag = main.querySelector('[data-tab="' + t.id + '"] span.flag')
      if (flag) flag.lastChild.textContent = '运行中 · ' + t.progress + '%'
    }
    if ((screen === 'chat' || screen === 'steps') && active() === t) {
      const scroll = $('.body'),
        end = scroll.scrollTop + scroll.clientHeight >= scroll.scrollHeight - 40
      const last = $('.message:last-of-type div')
      if (last) last.textContent = m.body
      if ($('.live')) {
        $('.live').childNodes[1].textContent = ' ' + t.step
        $('.live .push').textContent = t.progress + '%'
      }
      if (end) scroll.scrollTop = scroll.scrollHeight
    }
    if (t.status === 'done') {
      if (v === 7) {
        data.events = ['test', ...data.events.filter((k) => k !== 'test')]
      }
      draw()
      if (v !== 7) toast(t.name + ' · 已完成')
    }
  }, 115)
}
function stop(t) {
  clearInterval(t.timer)
  t.status = 'stop'
  t.step = '已停止执行'
  t.history.push({ from: '手机', body: '停止执行' })
}
function decide(id, index) {
  const t = task(id)
  if (!pending().includes(t)) return
  const ask = t.status === 'ask'
  const label = (ask ? ['已拒绝', '已始终允许', '已允许本次'] : ['保留 7 天', '保留 14 天', '保留 30 天'])[
    index
  ]
  t.history.push({ from: '手机', body: label + ' · ' + t.step })
  if (ask && index === 0) {
    t.status = 'deny'
    t.step = '未执行命令'
  } else
    stream(
      t,
      ask
        ? '桥接集成测试已完成。握手、断线恢复和并发重连共 12 项测试全部通过。'
        : label + '的日志。已更新清理计划，将在主机空闲时执行。',
    )
  island = 'auto'
  if (['gate', 'inbox', 'events'].includes(sheet().split(':')[0])) sheets = []
  draw()
  toast(label)
  animate($('.gate') || $('.island'), [
    { transform: 'scale(.92)', opacity: 0.45 },
    { transform: 'none', opacity: 1 },
  ])
}
function act(value) {
  const [a, k, index] = value.split(':')
  switch (a) {
    case 'dismiss':
      sheets.pop()
      draw()
      break
    case 'queue':
    case 'tabs':
      navigate(a)
      break
    case 'session':
      data.id = k
      navigate('chat')
      break
    case 'view':
      navigate(k)
      break
    case 'new':
      config.space = active().space
      if (v === 7) navigate('new')
      else show('new')
      break
    case 'search':
    case 'scope':
      query = ''
      filter = k || '全部'
      show('search')
      break
    case 'filter':
      filter = k
      drawOverlay()
      $('.sheet .primary')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
      break
    case 'filterTabs':
      scope = k
      draw()
      break
    case 'toggleDock':
      dock = !dock
      draw()
      break
    case 'theme':
      theme(!isDark())
      drawOverlay()
      break
    case 'paired':
      if (hosts.length === 2) {
        hosts.push({ name: 'Mac Studio', place: '办公室', link: '局域网', ms: 8, quota: [95, 90] })
        machines.push(workspace(2))
      }
      act('host:2')
      toast('已模拟配对 Mac Studio')
      break
    case 'host':
      machine = +k
      data = machines[machine]
      island = 'auto'
      navigate(v === 5 ? 'queue' : v === 8 ? 'tabs' : 'chat')
      toast('已连接 ' + host().name + ' · ' + host().link)
      break
    case 'choose':
      editing = k !== 'permission' && screen !== 'new' && !sheets.includes('new')
      show(value)
      break
    case 'set': {
      const cfg = editing ? active() : config
      cfg[k] =
        k === 'model' && cfg.runner === 'Antigravity'
          ? ['Gemini 3 Pro', 'Gemini 3 Flash'][index]
          : options[k][index]
      if (k === 'runner') cfg.model = cfg.runner === 'Codex' ? options.model[0] : 'Gemini 3 Pro'
      sheets.pop()
      draw()
      break
    }
    case 'file':
      file = +k
      navigate('files')
      break
    case 'stop':
      stop(active())
      draw('end')
      toast('已停止执行')
      break
    case 'decide':
      decide(k, +index)
      break
    case 'fold':
      island = 'fold'
      draw()
      break
    case 'event':
      data.events = data.events.filter((x) => x !== k)
      if (k === 'latency') {
        sheets = []
        show('hosts')
      } else navigate(k === 'group' ? 'group' : 'steps')
      break
    case 'closeTab':
      if (['run', 'ask', 'question'].includes(task(k)?.status)) show(value)
      else act('remove:' + k)
      break
    case 'cancel':
      stop(task(k))
      act('remove:' + k)
      break
    case 'remove':
      data.tabs = data.tabs.filter((x) => x !== k)
      sheets = []
      draw()
      toast('活页卡已关闭')
      break
    default:
      show(value)
  }
}
document.addEventListener('input', (e) => {
  if (e.target.matches('textarea')) {
    drafts[draftKey()] = e.target.value
    e.target.style.height = 'auto'
    e.target.style.height = Math.min(94, e.target.scrollHeight) + 'px'
  }
  if (e.target.matches('.search input')) {
    query = e.target.value
    $('.results').innerHTML = searchResults()
  }
})
document.addEventListener('keydown', (e) => {
  if (e.isComposing) return
  if (e.key === 'Enter' && e.target.matches('textarea') && !e.shiftKey) {
    e.preventDefault()
    e.target.form.requestSubmit()
  }
  if (e.key === 'Escape' && sheet()) act('dismiss')
})
document.addEventListener('submit', (e) => {
  e.preventDefault()
  const text = e.target.querySelector('textarea').value.trim()
  if (!text) {
    toast('先写一句任务描述')
    return
  }
  const fresh = sheet() === 'new' || screen === 'new'
  const group = screen === 'group' && !fresh
  if (!fresh && !group && pending().includes(active())) {
    show('inbox')
    return
  }
  delete drafts[draftKey()]
  if (group) {
    const target = data
    target.messages.push({ from: '手机', body: text })
    draw('end')
    setTimeout(() => {
      target.messages.push({ from: '执行者', body: '收到，我会在下一轮验证中跟进。' })
      if (data === target && screen === 'group' && !sheet()) draw('end')
    }, 1000)
    return
  }
  if (fresh) {
    const id = String(Date.now())
    data.sessions.unshift({ ...config, id, name: text.slice(0, 26), history: [], source: '手机' })
    data.id = id
  }
  const t = active(),
    steer = t.status === 'run'
  t.history.push({ from: '手机', body: (steer ? '插话 · ' : '') + text })
  stream(
    t,
    (steer ? '已调整执行方向。' : '收到任务。') +
      '我会在 ' +
      t.space +
      ' 中检查「' +
      text.slice(0, 18) +
      '」相关的实现，先定位受影响的文件，再整理验证步骤。',
  )
  navigate('chat')
  $('.body').scrollTop = $('.body').scrollHeight
})
let gesture,
  ignoreUntil = 0
document.addEventListener('click', (e) => {
  if (Date.now() < ignoreUntil) return
  const b = e.target.closest('[data-act]')
  if (b) act(b.dataset.act)
})
document.addEventListener('pointerdown', (e) => {
  if (e.target.closest('textarea,input')) return
  const belt = e.target.closest('.belt')
  if (belt && e.pointerType !== 'mouse') return
  const el = belt || e.target.closest('[data-tab],.queue .gate,.dock,.sheet .grip')
  if (!el) return
  gesture = { el, x: e.clientX, y: e.clientY, start: el.scrollLeft, h: el.matches('[data-tab],.gate,.belt') }
})
document.addEventListener('pointermove', (e) => {
  if (!gesture) return
  const { el, x, y, h } = gesture
  const d = h ? e.clientX - x : e.clientY - y
  if (Math.abs(d) < 8) return
  if (!el.hasPointerCapture(e.pointerId)) el.setPointerCapture(e.pointerId)
  if (el.matches('.belt')) {
    el.scrollLeft = gesture.start - d
    return
  }
  el.style.transition = 'none'
  el.style.transform = h
    ? 'translateX(' + d * 0.76 + 'px) rotate(' + d / 40 + 'deg)'
    : 'translateY(' + d * 0.35 + 'px)'
  if (el.dataset.kind === 'ask') el.dataset.hint = d > 0 ? '允许本次' : '拒绝'
})
function release(e) {
  if (!gesture) return
  const { el, x, y, h } = gesture
  gesture = null
  el.style.transition = ''
  el.style.transform = ''
  delete el.dataset.hint
  const d = h ? e.clientX - x : e.clientY - y
  if (e.type === 'pointercancel' || Math.abs(d) < 12) return
  ignoreUntil = Date.now() + 280
  if (el.matches('.gate') && Math.abs(d) > 90) {
    const t = task(el.dataset.gate)
    if (t.status === 'ask') decide(t.id, d > 0 ? 2 : 0)
    else show('gate:' + t.id)
  } else if (el.matches('[data-tab]') && d < -60) act('closeTab:' + el.dataset.tab)
  else if (el.matches('.dock') && (dock ? d > 35 : d < -35)) act('toggleDock')
  else if (el.matches('.grip') && d > 35) act('dismiss')
}
document.addEventListener('pointerup', release)
document.addEventListener('pointercancel', release)
window.addEventListener('message', (e) => {
  if (e.source !== parent || !e.data) return
  if (typeof e.data.dark === 'boolean') {
    document.body.classList.toggle('dark', e.data.dark)
    if (sheet() === 'settings') drawOverlay()
  }
  const guide = e.data.guide
  if (!guide) return
  sheets = []
  drawOverlay()
  if (guide === 'dock') {
    dock = true
    draw()
    return
  }
  if (guide === 'island') {
    island = 'auto'
    navigate('chat')
    if (!pending().length) show('events')
    return
  }
  if (guide === 'approval' && v === 5) {
    navigate('queue')
    if (!pending().length) show('inbox')
    return
  }
  if (guide === 'detail') {
    data.id = '0'
    navigate('chat')
    return
  }
  if (guide === 'trace') {
    data.id = '0'
    navigate('chat')
    $('.trace').open = true
    return
  }

  act(guide)
})
draw()

// Once the priority requests are resolved, cycle through the remaining activity.
if (v === 7)
  setInterval(() => {
    if (sheet() || pending().length || data.events.length < 2 || !$('.capsule')) return
    data.events.push(data.events.shift())
    const capsule = $('.capsule')
    const old = capsule.offsetWidth
    capsule.innerHTML = wave(30) + eventLabels[data.events[0]] + icon('down', 14)
    animate($('.island'), [
      { width: old + 'px', transform: 'scale(.92)' },
      { width: capsule.scrollWidth + 'px', transform: 'none' },
    ])
  }, 5200)
