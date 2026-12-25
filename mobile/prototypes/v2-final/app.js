const phone = $('#phone'),
  canvas = $('main'),
  feed = $('#feed'),
  drawer = $('#drawer'),
  composer = $('#composer')
const { hosts, plugins, runners, workspaces, permissions, sessions, diffs, files, quickPrompts } =
  state
const [group, diff, usage, preview] = plugins.map((p) => p.id)
const questions = [
  { text: '压测并发上限设为多少？', choices: ['200 并发（推荐）', '1000 并发'] },
  { text: '本轮压测持续多久？', choices: ['5 分钟', '15 分钟', '30 分钟'] },
]
const statusLabel = {
  running: '运行中',
  approval: '待审批',
  question: '待回答',
  done: '已完成',
  idle: '空闲',
  stopped: '已停止',
}
const labels = { workspace: '工作区', model: '执行器与模型', effort: '思考深度', permission: '权限模式' }
const names = { chat: '对话', tasks: '待办', plugins: '插件', hosts: '主机' }
const panelIcons = { chat: 'chat', tasks: 'layers', plugins: 'grid', hosts: 'server' }
let room = rooms[0],
  repo = diffs[0].repo,
  unreviewed = false
let page = 'chat',
  topic = 0,
  change = 0,
  file = 0,
  drawerOpen = false,
  hiddenSignal = '',
  sheet = '',
  returnSheet = '',
  toastTimer
let step = 0,
  answers = [],
  custom = [],
  newID = 0
const folded = new Set(),
  drafts = {},
  attached = new Set(),
  scrollPositions = new Map()
const session = (id) => sessions.find((s) => s.id === id)
const current = () => session(state.activeSessionId)
const host = () => hosts.find((h) => h.id === state.activeHostId)
const activeSessions = () => sessions.filter((s) => s.hostId === state.activeHostId)
const pending = () => activeSessions().filter((s) => s.pendingApproval)
const other = () => pending().find((s) => s !== current())
const isLive = (s) => ['running', 'approval', 'question'].includes(s.status)
const pinned = () => plugins.filter((p) => p.pinned)
const plugin = (id) => plugins.find((p) => p.id === id)
const runner = (s) => runners.find((r) => r.id === s.runnerId)
const key = () => (page === 'chat' ? current()?.id : page === group ? 'topic-' + room.id + '-' + topic : page)
const dark = () => document.documentElement.dataset.theme === 'dark'
const badge = '<i class="badge"></i>',
  dot = '<i class="dot"></i>'
const supportsMotion = !matchMedia('(prefers-reduced-motion: reduce)').matches
const spring =
  'linear(' +
  Array.from({ length: 51 }, (_, i) => {
    const t = i / 50
    return i === 50 ? 1 : (1 - Math.exp(-6 * t) * (Math.cos(8 * t) + 0.75 * Math.sin(8 * t))).toFixed(4)
  }).join(',') +
  ')'
const easing = CSS.supports('animation-timing-function', spring) ? spring : 'cubic-bezier(.2,.93,.28,1.09)'
if (supportsMotion) phone.style.setProperty('--spring', easing)
function motion(el, frames, duration = 400) {
  if (supportsMotion && el) return el.animate(frames, { duration, easing })
}
function toast(text) {
  const el = $('#notice')
  el.textContent = text
  el.classList.add('show')
  clearTimeout(toastTimer)
  toastTimer = setTimeout(() => el.classList.remove('show'), 2000)
}
function theme(value) {
  document.documentElement.dataset.theme = value ? 'dark' : 'light'
  if (parent !== window) parent.postMessage({ theme: value }, '*')
  if (page === 'hosts') $('#appearance').innerHTML = themeButton()
}
function themeButton() {
  return ib('theme', dark() ? 'sun' : 'moon', '切换外观')
}
function status(s) {
  return `<small class="state ${s.status}">${isLive(s) ? dot : ''}${statusLabel[s.status]}${s.status === 'running' ? ' · ' + s.progress + '%' : ''}</small>`
}
const drawerNames = {
  chat: '工作区与历史会话',
  tasks: '待办筛选与工作区范围',
  [group]: '跨工作区群聊与话题',
  [diff]: '变更文件与仓库',
  [preview]: '工作区文件树',
  [usage]: '用量分析范围',
}
const searches = { chat: '搜索会话或工作区', [group]: '搜索群聊、话题或工作区', [preview]: '搜索文件名或路径' }
const workspaceOptions = ['全部', ...workspaces.map((w) => w.id)]
const taskOptions = {
  status: ['状态', ['全部待办', '待审批', '待回答', '运行中', '刚完成']],
  scope: ['工作区', workspaceOptions],
  source: ['来源', ['全部', '手机', '本机', 'Bot']],
}
const usageOptions = {
  period: ['统计周期', ['7 天', '14 天', '30 天']],
  executor: ['执行器', ['全部', ...runners.map((r) => r.name)]],
  workspace: ['工作区', workspaceOptions],
}
const taskFilters = { status: 0, scope: 0, source: 0 }
const usageFilters = { period: 0, executor: 0, workspace: 0 }
const repos = [...new Set(diffs.map((d) => d.repo))]
const originOf = (s) =>
  ({ mobile: '手机', steer: '手机', local: '本机', dot: 'Bot' })[
    s.messages.find((m) => m.role === 'user')?.origin
  ] || '手机'
const unread = (r) => r.topics.some((t) => t.unread)
const totals = (list) =>
  `<ins>+${list.reduce((sum, f) => sum + f.add, 0)}</ins><del>−${list.reduce((sum, f) => sum + f.del, 0)}</del>`
function filterControls(options, filters) {
  return Object.entries(options)
    .map(
      ([field, [label, items]]) =>
        `<h3>${label}</h3><div class="filters">${items.map((item, i) => b('filter:' + field + ':' + i, item, filters[field] === i ? 'picked' : '')).join('')}</div>`,
    )
    .join('')
}
function sessionRow(s) {
  const actions = (isLive(s) ? b('stop:' + s.id, '停止', 'soft') : '') + b('confirm:' + s.id, '删除', 'danger')
  return `<div class="session-wrap">
 <div class="swipe-actions" inert>${actions}</div>
 <div class="session ${s === current() ? 'selected' : ''}">
 ${b('session:' + s.id, `<span class="truncate">${esc(s.title)}</span>${isLive(s) ? status(s) : ''}`, 'session-link')}
 ${ib('reveal:' + s.id, 'more', '会话操作', 'more')}</div></div>`
}
function chatTree(query) {
  return workspaces
    .map((w) => {
      const list = activeSessions().filter(
        (s) => s.workspace === w.id && (s.title + ' ' + s.workspace).toLowerCase().includes(query),
      )
      if (query && !list.length && !w.name.toLowerCase().includes(query)) return ''
      const closed = folded.has(w.id) && !query
      return `<div class="workspace row">${b('fold:' + w.id, icon(closed ? 'chevronRight' : 'chevronDown') + icon('folder') + w.name + '<em>' + list.length + '</em>')}${ib('new:' + w.id, 'plus', '在 ' + w.name + ' 新建', 'more')}</div>
  ${closed ? '' : list.map(sessionRow).join('')}`
    })
    .join('')
}
function groupTree(query) {
  return workspaces
    .map((w) => {
      const groups = rooms
        .filter((r) => r.workspace === w.id)
        .map((r) => {
          const items = r.topics
            .map((t, i) => {
              if (!(r.workspace + ' ' + r.name + ' ' + t.title).toLowerCase().includes(query)) return ''
              const active = r === room && topic === i
              return b(
                'topic:' + r.id + ':' + i,
                '<em>#</em><span class="truncate">' +
                  esc(t.title) +
                  '</span>' +
                  (active ? dot : t.unread ? badge : ''),
                'thread ' + (active ? 'picked' : ''),
              )
            })
            .join('')
          if (!items) return ''
          const closed = folded.has('group' + r.id) && !query
          return `<div class="room row">${b('fold:group' + r.id, icon(closed ? 'chevronRight' : 'chevronDown') + r.name + (closed && unread(r) ? badge : ''))}${ib('newTopic:' + r.id, 'plus', '在 ' + r.name + ' 新建话题', 'more')}</div>${closed ? '' : items}`
        })
        .join('')
      return groups ? '<h3>' + w.name + '</h3>' + groups : ''
    })
    .join('')
}
function diffTree() {
  const list = diffs.filter((f) => f.repo === repo)
  return `<h3>仓库</h3><div class="filters">${repos.map((r) => b('repo:' + r, r, repo === r ? 'picked' : '')).join('')}</div>
 <div class="diff-stats">${icon('branch')}${list.length} 个文件 ${totals(list)}</div>
 <div class="filters">${['全部', '未审阅'].map((s, i) => b('unread:' + i, s, unreviewed === !!i ? 'picked' : '')).join('')}</div>
 <div class="change-list">${
   list
     .filter((f) => !unreviewed || !f.reviewed)
     .map((f) => {
       const i = diffs.indexOf(f)
       return `<div class="change-row row ${i === change ? 'current' : ''}">
  ${b('change:' + i, `<i class="flag-${f.status}">${f.status}</i><span>${f.file.split('/').pop()}<small>${f.file.split('/').slice(0, -1).join('/')}/</small><small>${totals([f])}</small></span>`)}
  ${ib('mark:' + i, f.reviewed ? 'checkRing' : 'unmarked', f.reviewed ? '标为未审阅' : '标为已审阅', 'round mark ' + (f.reviewed ? 'reviewed' : ''))}</div>`
     })
     .join('') || '<p class="muted">本仓库已全部审阅</p>'
 }</div>`
}
function fileTree(query) {
  const root = {}
  files.forEach((entry, i) => {
    if (!(entry.workspace + '/' + entry.path).toLowerCase().includes(query)) return
    const parts = [entry.workspace, ...entry.path.split('/')]
    const name = parts.pop()
    let folder = root
    for (const part of parts) folder = folder[part] ??= {}
    folder[name] = i
  })
  function branch(nodes) {
    return Object.entries(nodes)
      .map(([name, value]) =>
        typeof value === 'number'
          ? b('file:' + value, icon('file') + name, 'leaf ' + (file === value ? 'picked' : ''))
          : `<details open><summary>${icon('chevronDown')}${icon('folder')}${name}</summary>${branch(value)}</details>`,
      )
      .join('')
  }
  return branch(root)
}
function drawerList() {
  const query = $('aside input')?.value.trim().toLowerCase() || ''
  const contents = {
    chat: chatTree,
    tasks: () => filterControls(taskOptions, taskFilters),
    [group]: groupTree,
    [diff]: diffTree,
    [preview]: fileTree,
    [usage]: () => filterControls(usageOptions, usageFilters),
  }[page]
  $('#sessions').innerHTML = contents(query) || '<p class="muted empty-result">没有匹配结果</p>'
}
function prepareDrawer() {
  const placeholder = searches[page]
  drawer.dataset.view = page
  drawer.setAttribute('aria-label', drawerNames[page])
  $('#drawer-top').innerHTML = placeholder
    ? `<label class="drawer-search">${icon('search')}<input type="search" placeholder="${esc(placeholder)}" aria-label="${esc(placeholder)}"></label>`
    : `<h2>${drawerNames[page]}</h2>`
  $('aside footer').innerHTML =
    page === group
      ? `<small>${dot}${room.name} · 在线成员</small><div class="mentions">${room.members.map((m, i) => b('mention:' + i, '@' + m.name)).join('')}</div>`
      : page === 'tasks'
        ? b('dismissDone', icon('checkRing') + '清除已完成通知', 'clear-done')
        : ''
  drawerList()
  $('#sessions').scrollTop = 0
}
function revealRow(el, open) {
  const actions = el.previousElementSibling
  el.classList.remove('drag-row')
  el.style.setProperty('--shift', open ? actions.offsetWidth + 'px' : '0px')
  el.style.transition = ''
  el.style.transform = open ? 'translateX(-' + actions.offsetWidth + 'px)' : ''
  el.classList.toggle('revealed', open)
  actions.inert = !open
}
function dragDrawer(ratio) {
  const r = Math.min(1, Math.max(0, ratio))
  canvas.style.transform = `translateX(${drawer.offsetWidth * r}px) scale(${1 - 0.055 * r})`
  canvas.style.borderRadius = 36 * r + 'px'
  drawer.style.transform = `translateX(${-22 * (1 - r)}%)`
  $('#mask').style.opacity = 0.42 * r
}
function openDrawer(open) {
  if (open && !drawerNames[page]) return
  const starting = open && !drawerOpen
  drawerOpen = open
  if (starting) {
    document.activeElement.blur()
    prepareDrawer()
  }
  if (!open && drawer.contains(document.activeElement)) document.activeElement.blur()
  drawer.inert = !open
  canvas.classList.toggle('away', open)
  for (const child of canvas.children) if (child.id !== 'mask') child.inert = open
  dragDrawer(open ? 1 : 0)
}
function header() {
  const s = current()
  const left = drawerNames[page] ? ib('drawer', 'sidebar', drawerNames[page], 'round drawer-button') : ''
  let center = names[page] || plugin(page)?.name
  let right = ''
  if (page === 'chat') {
    center = b(
      'context',
      `<b class="truncate">${esc(s.title)}</b><small>${dot}${s.workspace} · ${s.model}${icon('chevronDown')}</small>`,
      'title',
    )
    right = ib('new', 'new', '新建会话', 'round shiny')
  } else if (page === group) {
    center = esc(room.name + ' · ' + room.topics[topic].title)
    right = `<span class="group-count" aria-label="${room.members.length} 位成员">${icon('users')}${room.members.length}</span>`
  } else if (page === diff) {
    const f = diffs[change]
    center = `<span class="truncate">${f.file.split('/').pop()}</span>${totals([f])}`
  } else if (page === preview) center = files[file].path.split('/').pop()
  $('header').innerHTML = left + (page === 'chat' ? center : `<b class="page-title">${center}</b>`) + right
  if ((page === 'chat' && other()) || (page === group && rooms.some(unread)))
    $('.drawer-button').insertAdjacentHTML('beforeend', badge)
  const t = other()
  const filters = Object.entries(taskFilters)
    .filter(([, v]) => v)
    .map(([k, v]) => taskOptions[k][1][v])
  $('#signal').innerHTML =
    page === 'chat' && t && hiddenSignal !== t.id
      ? `<div class="micro">${b('session:' + t.id, dot + t.workspace + ' · 待审批命令' + icon('chevronRight'))}${b('quick:' + t.id, '快批')}</div>`
      : page === 'tasks' && filters.length
        ? b('resetFilters', filters.join(' · ') + icon('x'), 'filter-tag', '清除待办筛选')
        : ''
}
function movePill() {
  const target = $('#tabs .chosen'),
    pill = $('#pill')
  const prev = pill.offsetLeft,
    w = pill.offsetWidth
  const x = target.offsetLeft,
    width = target.offsetWidth
  pill.style.left = x + 'px'
  pill.style.width = width + 'px'
  if (w && prev !== x) {
    const stretch = Math.min(Math.abs(x - prev) * 0.26, 35)
    motion(
      pill,
      [
        { left: prev + 'px', width: w + 'px' },
        { left: (x + prev - stretch) / 2 + 'px', width: (w + width) / 2 + stretch + 'px', offset: 0.5 },
        { left: x + 'px', width: width + 'px' },
      ],
      510,
    )
  }
}
function dock() {
  const buttons = ['chat', 'tasks', ...pinned().map((p) => p.id), 'plugins', 'hosts']
  const selected = buttons.includes(page) ? page : 'plugins'
  $('#tabs').innerHTML = buttons
    .map((id) => {
      const p = plugin(id)
      const flagged = id === 'tasks' && activeSessions().some((s) => s.pendingApproval || s.pendingQuestion)
      return b(
        'go:' + id,
        icon(p?.icon || panelIcons[id]) + `<span>${p?.shortName || names[id]}</span>${flagged ? badge : ''}`,
        (selected === id ? 'chosen ' : '') + (p ? 'pin-item' : ''),
      )
    })
    .join('')
  movePill()
}
function highlight(code) {
  return esc(code)
    .replace(/\b(pub|const|let|async|match|fn|struct|true|await|[0-9]+)\b/g, '<strong>$1</strong>')
    .replace(/\b(Duration|HandshakeResume|Ok|Channel|Result|String|ReplayCursor)\b/g, '<i>$1</i>')
}
function trace(m) {
  if (!m.tools) return ''
  const title = m.streaming
    ? '正在执行 · ' + m.tools.length + ' 个工具'
    : '思考了 ' +
      (m.thinkingDuration?.match(/[\d.]+s/)?.[0] || '1.2s') +
      ' · 调用 ' +
      m.tools.length +
      ' 个工具'
  return `<div class="trace">${b('trace', icon('pulse') + '<span>' + title + '</span>' + icon('chevronDown'), 'shimmer')}
 <div class="accordion"><div><div class="timeline"><p>${esc(m.thinkingText)}</p>${m.tools.map((t, i) => `<div>${icon(t.status === 'done' ? 'checkRing' : 'clock')}<span>${t.name}<small>${esc(t.target)}</small></span><em>${{ pending: '待审批', running: '执行中', stopped: '已停止' }[t.status] || [0.4, 1.2, 0.6][i] + 's'}</em></div>`).join('')}</div></div></div></div>`
}
function thumb(removable) {
  return `<div class="thumb"><div>${icon('pulse')}<b>12 ms</b></div><span>LAN · 已连接</span>${removable ? ib('detach', 'x', '移除截图', 'remove') : ''}</div>`
}
function message(m, s) {
  if (m.role === 'user') {
    const src = { local: '本机', mobile: '手机', dot: 'Dot Bot', steer: '手机 · 插话' }[m.origin]
    return `<article class="mine"><small>${icon(m.origin === 'local' ? 'desktop' : m.origin === 'dot' ? 'bot' : 'phone')}${src} · ${m.time}</small><div class="bubble">${m.image ? thumb(false) : ''}${renderMarkdown(m.text)}</div></article>`
  }
  if (m.role === 'event')
    return `<div class="feedback">${icon(m.denied ? 'x' : 'checkRing')}${esc(m.text)}</div>`
  return `<article class="assistant"><div class="byline"><i>${icon('terminal')}</i>${runner(s).name}<small>${m.time}</small></div>
 ${trace(m)}<div class="md ${m.streaming ? 'stream' : ''}">${renderMarkdown(m.text)}</div>
 ${m.code ? `<div class="code"><div>${icon('file')}${m.code.filename}<small>${m.code.lang}</small></div><pre>${highlight(m.code.content)}</pre></div>` : ''}
 ${m.fileSummary ? b('sessionDiff', icon('diff') + m.fileSummary.length + ' 个文件变更 <ins>+' + m.fileSummary.reduce((n, f) => n + f.add, 0) + '</ins> <del>−' + m.fileSummary.reduce((n, f) => n + f.del, 0) + '</del>' + icon('chevronRight'), 'changes') : ''}</article>`
}
function approval(s, swipe = false) {
  const a = s.pendingApproval
  return `<div class="gate-wrap ${swipe ? 'swipe' : ''}" data-session="${s.id}">
 <div class="under"><span>${icon('check')}允许本次</span><span>拒绝${icon('x')}</span></div>
 <article class="gate">
 ${b('collapse', icon('shield') + '<b>命令审批</b><small>' + s.workspace + '</small>' + icon('chevronDown'), 'gate-title')}
 <div class="accordion"><div><p>${esc(a.reason)}</p>
 <pre>${icon('terminal')}<span>${esc(a.command).replace('cargo test', '<strong>cargo test</strong>')}</span></pre>
 <small>${icon('folder')}${esc(a.cwd)}</small>
 <div class="decisions">${['拒绝', '允许本次', '始终允许'].map((x, i) => b('decide:' + s.id + ':' + i, x, ['danger', 'primary', 'soft'][i])).join('')}</div></div></div>
 </article></div>`
}
function question(s) {
  const q = questions[step]
  return `<article class="question" data-session="${s.id}"><div class="row">${icon('help')}<b>${s.pendingQuestion.title}</b><small>${step + 1} / ${questions.length}</small></div>
 <p>${q.text}</p>${q.choices.map((x, i) => b('choice:' + i, x + (!custom[step] && answers[step] === x ? icon('check') : ''), 'option ' + (!custom[step] && answers[step] === x ? 'picked' : ''))).join('')}
 <input id="custom" placeholder="或输入自定义答案" value="${esc(custom[step])}">
 <div class="row">${step ? b('previous', '上一步', 'soft') : ''}${b('answer:' + s.id, step ? '提交回答' : '下一步', 'primary')}</div></article>`
}
function params() {
  const s = current()
  return Object.keys(labels)
    .map((k) =>
      b(
        'choose:' + k,
        icon({ workspace: 'folder', model: 'cpu', effort: 'spark', permission: 'shield' }[k]) +
          {
            workspace: s.workspace,
            model: runner(s).name + ' · ' + s.model,
            effort: '思考 · ' + s.effort,
            permission: permissions.find((p) => p.id === s.permission).label,
          }[k] +
          icon('chevronDown'),
        'chip',
      ),
    )
    .join('')
}
function writeBar() {
  if (page === diff) {
    composer.innerHTML = b('review', icon('spark') + '带入对话让 AI 审阅', 'primary wide')
    return
  }
  if (page !== 'chat' && page !== group) {
    composer.innerHTML = ''
    return
  }
  const s = current(),
    groupMode = page === group,
    running = !groupMode && s.status === 'running'
  const placeholder = groupMode
    ? '发送到「' + room.topics[topic].title + '」'
    : running
      ? '插话，调整方向…'
      : s.messages.length
        ? '继续对话…'
        : '描述你想完成的任务…'
  composer.innerHTML = `${!groupMode && !s.messages.length ? '<div class="belt params">' + params() + '</div>' : ''}
 <form>${attached.has(key()) ? thumb(true) : ''}<div class="entry">
 ${groupMode ? '' : ib('add', 'plus', '附件与快捷操作', 'round add')}
 <textarea rows="1" placeholder="${esc(placeholder)}" aria-label="${esc(placeholder)}">${esc(drafts[key()])}</textarea>
 ${running ? ib('stop:' + s.id, 'stop', '停止执行', 'round stop') : ''}
 <button class="send primary" aria-label="${running ? '插话' : '发送'}">${running ? '插话' : icon('send')}</button></div></form>`
  resizeInput()
}
function resizeInput() {
  const field = $('textarea')
  field.style.height = 'auto'
  field.style.height = Math.min(field.scrollHeight, 102) + 'px'
}
function chat() {
  const s = current()
  if (!s.messages.length)
    return `<div class="empty">${icon('logo')}<h1>从一句话开始</h1><p>${esc(s.workspace)} · ${host().shortName}</p>${quickPrompts
      .slice(0, 2)
      .map((q, i) => b('template:' + i, icon('bolt') + q.label + icon('arrow'), 'suggestion'))
      .join('')}</div>`
  return (
    s.messages.map((m) => message(m, s)).join('') +
    (s.pendingApproval ? approval(s) : s.pendingQuestion ? question(s) : '')
  )
}
function tasks() {
  const { status: selected, scope, source } = taskFilters
  const list = activeSessions().filter(
    (s) =>
      (!scope || workspaceOptions[scope] === s.workspace) &&
      (!source || taskOptions.source[1][source] === originOf(s)) &&
      (!selected || ['', 'approval', 'question', 'running', 'done'][selected] === s.status),
  )
  const waiting = list.filter((s) => s.pendingApproval || s.pendingQuestion)
  const running = list.filter((s) => s.status === 'running')
  const done = list.filter((s) => s.status === 'done' && s.notification)
  let html = ''
  if (waiting.length)
    html += `<h2>需要你处理 <em>${waiting.length}</em></h2>${waiting.map((s) => (s.pendingApproval ? approval(s, true) : question(s))).join('')}`
  if (running.length)
    html += `<h2>运行中 <em>${running.length}</em></h2>${running.map((s) => b('session:' + s.id, '<b class="truncate">' + esc(s.title) + '</b>' + status(s) + `<div class="track"><i style="width:${s.progress}%"></i></div><small>${s.workspace} · ${originOf(s)}</small>`, 'task')).join('')}`
  if (done.length)
    html +=
      '<h2>刚完成</h2>' +
      done
        .map((s) => {
          const changes = s.messages.at(-1).fileSummary
          const detail = changes
            ? changes.length + ' 个文件变更 ' + totals(changes)
            : esc(s.messages.at(-1).text).replaceAll('**', '')
          return b(
            'session:' + s.id,
            icon('checkRing') +
              `<span><b>${esc(s.title)}</b><small>${detail}</small><small>${s.workspace} · ${originOf(s)}</small></span>` +
              icon('chevronRight'),
            'finished',
          )
        })
        .join('')
  return html || '<div class="none">' + icon('checkRing') + '当前范围内没有待办</div>'
}
function pluginList() {
  return `<h2>远程插件</h2><p class="muted">底栏已钉选 ${pinned().length} / 2 · 长按底栏图标可取消钉选</p>
 ${plugins.map((p) => `<div class="plugin row">${b('go:' + p.id, `<span class="tile" style="--tint:${p.accent}">${icon(p.icon)}</span><span>${p.name}<small>${p.desc}</small></span>`, 'plugin-link')}${ib('pin:' + p.id, 'pin', (p.pinned ? '取消钉选' : '钉选') + p.shortName, 'round ' + (p.pinned ? 'pinned' : ''))}</div>`).join('')}`
}
function groupMessage(m) {
  const mine = m.sender === '我'
  return `<article class="member ${mine ? 'mine' : ''}">${mine ? '' : `<i style="--tint:${m.color}">${icon(m.role === 'Lead' ? 'layers' : m.role === '自动验证' ? 'checkRing' : 'terminal')}</i>`}
 <div><small><b>${m.sender}</b>${m.time}</small><div class="bubble">${renderMarkdown(m.text)}</div></div></article>`
}
function changes() {
  const f = diffs[change]
  return `<div class="row diff-name">${icon('branch')}<span>${f.repo} / ${f.file.split('/').slice(0, -1).join('/')}</span></div>
 <pre class="diff">${f.hunks.map((h) => `<span class="${h.type}">${highlight(h.text.replace(/^([+ -]) {4}/, '$1 '))}</span>`).join('')}</pre>`
}
function fileView() {
  const f = files[file]
  return `<small>${f.workspace} · 只读 · ${f.size} · ${f.updated}更新</small>
 ${f.lang === 'rust' ? `<pre class="code">${highlight(f.content)}</pre>` : `<article class="doc"><h2>${esc(f.content.split('\n')[0].slice(2))}</h2>${renderMarkdown(f.content.slice(f.content.indexOf('\n')))}</article>`}`
}
function quotas() {
  return `<h2>剩余额度</h2>${host()
    .quotas.map(
      (q) =>
        `<div class="meter"><div class="row"><b>${q.name}</b><strong>${100 - q.usedPct}%</strong></div><div class="track"><i style="width:${100 - q.usedPct}%;background:${q.tint}"></i></div><small>${q.resetIn}</small></div>`,
    )
    .join('')}`
}
function usageView() {
  const { period, workspace, executor } = usageFilters
  const days = [7, 14, 30][period]
  const scope = workspaceOptions[workspace]
  const runner = runners[executor - 1]
  const rows = ledger.filter(
    (r) =>
      r.hostId === state.activeHostId &&
      (!workspace || r.workspace === scope) &&
      (!runner || r.runner === runner.id),
  )
  const totals = Array(days).fill(0)
  const spaces = {}
  const bySession = rows.map((r) => {
    let tokens = 0
    r.days.slice(-days).forEach((day, i) => {
      totals[i] += day.calls
      tokens += day.tokens
    })
    spaces[r.workspace] = (spaces[r.workspace] || 0) + tokens
    return [r.title, tokens]
  })
  const sum = Object.values(spaces).reduce((a, b) => a + b, 0)
  const calls = totals.reduce((a, b) => a + b, 0)
  const heading = `<p class="muted">近 ${days} 天 · ${runner?.name || '全部执行器'} · ${workspace ? scope : '全部工作区'}</p>`
  if (!rows.length) return heading + '<div class="none">' + icon('gauge') + '此范围内暂无调用记录</div>'
  const max = Math.max(...totals)
  const trend = totals
    .map((n, i) => {
      const date = new Date()
      date.setDate(date.getDate() - days + i + 1)
      const label = date.getMonth() + 1 + '/' + date.getDate()
      const show = days === 7 || i === 0 || i === days - 1 || (i % [1, 4, 7][period] === 0 && i < days - 3)
      return `<div title="${label} · ${n} 次">${days === 7 ? '<b>' + n + '</b>' : ''}<i style="height:${(n / max) * 115}px"></i><small>${show ? label : ''}</small></div>`
    })
    .join('')
  const breakdown = (name, items) =>
    `<h3>按${name}<small>Tokens</small></h3>${items
      .sort((a, b) => b[1] - a[1])
      .map(
        ([label, n]) =>
          `<div class="usage-row"><div class="row"><span>${esc(label)}</span><b>${n.toLocaleString('en-US')}</b></div><div class="track"><i style="width:${(100 * n) / sum}%"></i></div></div>`,
      )
      .join('')}`
  return (
    heading +
    `<div class="analytics"><div class="row"><b>${calls.toLocaleString('en-US')} <small>次调用</small></b><span>${sum.toLocaleString('en-US')} Tokens</span></div><div class="chart range-${days}">${trend}</div></div>` +
    breakdown('工作区', Object.entries(spaces)) +
    breakdown('会话', bySession)
  )
}
function hostsView() {
  return `<div class="row"><h2>我的设备</h2><div id="appearance">${themeButton()}</div></div>${hosts
    .map((h, i) =>
      b(
        'host:' + i,
        `<i class="dot ${h.status}"></i><span>${h.name}<small>${h.transport} ${h.latencyMs ? ' · ' + h.latencyMs + ' ms' : ''}</small></span>${h === host() ? icon('check') : ''}`,
        'host row',
      ),
    )
    .join('')}
 ${b('pair', icon('qr') + '扫码配对新主机', 'wide soft')}${quotas()}
 <h2>新会话默认权限</h2><div class="permissions">${permissions.map((p) => b('default:' + p.id, p.label, state.globalPermission === p.id ? 'primary' : '')).join('')}</div>`
}
function draw(scroll = 'keep') {
  const pos = feed.scrollTop
  header()
  feed.className = 'scroll ' + page
  feed.innerHTML = {
    chat,
    tasks,
    plugins: pluginList,
    hosts: hostsView,
    [group]: () =>
      room.topics[topic].list.map(groupMessage).join('') ||
      '<div class="none">' + icon('users') + '发一条消息，开始讨论</div>',
    [diff]: changes,
    [usage]: usageView,
    [preview]: fileView,
  }[page]()
  writeBar()
  dock()
  feed.scrollTop = scroll === 'end' ? feed.scrollHeight : scroll === 'keep' ? pos : scroll
  if (drawerOpen) drawerList()
}
function go(next, id) {
  $('#notice').classList.remove('show')
  scrollPositions.set(key(), feed.scrollTop)
  closeSheet()
  if (drawerOpen) openDrawer(false)
  if (id) {
    state.activeSessionId = id
    state.activeHostId = current().hostId
  }
  if (page !== next || id) hiddenSignal = ''
  if (page !== next) {
    drawer.removeAttribute('data-view')
    drawer.removeAttribute('aria-label')
    $('#sessions').replaceChildren()
    $('#drawer-top').replaceChildren()
    $('aside footer').replaceChildren()
  }
  page = next
  document.activeElement.blur()
  canvas.classList.remove('focus', 'reading')
  draw(scrollPositions.get(key()) ?? (page === 'chat' || page === group ? 'end' : 0))
  motion(
    feed,
    [
      { opacity: 0.5, transform: 'translateY(9px)' },
      { opacity: 1, transform: 'none' },
    ],
    320,
  )
}
function start(workspace = current()?.workspace || 'Tether') {
  const id = 'new-' + ++newID
  sessions.unshift({
    id,
    workspace,
    hostId: host().id,
    title: '新会话',
    runnerId: 'codex',
    model: runners[0].models[0],
    effort: '高',
    permission: state.globalPermission,
    status: 'idle',
    messages: [],
  })
  go('chat', id)
}
function context() {
  const s = current()
  const used = s.messages.length ? Math.min(99, 12 + s.messages.length * 3) : 0
  return `<h2>会话上下文</h2><div class="context row">
 <div class="ring" style="--used:${used}%"><b>${used}%</b></div><div><b>${(used * 1.28).toFixed(1)}k / 128k Tokens</b><small>${host().shortName} · ${s.workspace}</small>${status(s)}</div></div>
 <div class="settings">${params()}</div>`
}
function sheetBody(type, arg) {
  const s = current()
  switch (type) {
    case 'context':
      return context()
    case 'choose': {
      const values = {
        workspace: workspaces.map((w) => w.id),
        permission: permissions.map((p) => p.id),
        effort: runner(s).efforts,
        model: runners.flatMap((r) => r.models),
      }[arg]
      return (
        `<h2>${labels[arg]}</h2>` +
        values
          .map((val) => {
            const label =
              arg === 'model'
                ? runners.find((r) => r.models.includes(val)).name + ' · ' + val
                : arg === 'permission'
                  ? permissions.find((p) => p.id === val).label
                  : val
            return b('set:' + arg + ':' + val, label + (s[arg] === val ? icon('check') : ''), 'row option')
          })
          .join('')
      )
    }
    case 'quick':
      return '<h2>快速审批</h2>' + approval(session(arg))
    case 'confirm':
      return (
        '<h2>删除此会话？</h2><p>' +
        esc(session(arg).title) +
        '</p>' +
        b('delete:' + arg, isLive(session(arg)) ? '停止并删除' : '确认删除', 'danger wide')
      )
    case 'add':
      return `<h2>添加到对话</h2>${b('attach', icon('image') + '添加模拟截图', 'soft wide')}
 <h3>常用远程指令</h3>${quickPrompts.map((q, i) => b('template:' + i, icon('bolt') + q.label + icon('arrow'), 'suggestion')).join('')}`
    case 'newTopic':
      return `<h2>新建话题</h2><p class="muted">${rooms[arg].workspace} · ${rooms[arg].name}</p><input maxlength="24" placeholder="输入话题名" id="topicName">${b('createTopic:' + arg, '创建并进入', 'wide primary')}`
    case 'pair':
      return (
        '<h2>扫码配对</h2><div class="scan">' +
        icon('qr') +
        '</div><p>演示模式 · 扫描桌面端配对码</p>' +
        b('paired', '模拟配对成功', 'wide primary')
      )
  }
}
function show(value) {
  const [type, arg] = value.split(':')
  returnSheet = sheet === 'context' && type === 'choose' ? 'context' : ''
  sheet = value
  document.activeElement.blur()
  const pop = type === 'unpin'
  $('#overlay').innerHTML =
    `<div class="shade ${pop ? 'clear' : ''}" data-act="close"></div>` +
    (pop
      ? `<div class="popup" role="dialog">${b('pin:' + arg, icon('pin') + '取消钉选「' + plugin(arg).shortName + '」')}</div>`
      : `<section class="sheet" role="dialog" aria-label="操作面板"><div class="grip"></div>${ib('close', 'x', '关闭')}${sheetBody(type, arg)}</section>`)
  if (pop) {
    $('#notice').classList.remove('show')
    const item = $('[data-act="go:' + arg + '"].pin-item')
    $('.popup').style.left =
      Math.max(12, Math.min(phone.clientWidth - 184, item.offsetLeft + item.offsetWidth / 2 - 74)) + 'px'
  }
  canvas.inert = true
  drawer.inert = true
}
function closeSheet() {
  sheet = returnSheet = ''
  $('#overlay').innerHTML = ''
  canvas.inert = false
  drawer.inert = !drawerOpen
}
function now() {
  return new Date().toTimeString().slice(0, 5)
}
$('.system strong').textContent = now()
function refreshProgress(s) {
  if (drawerOpen && page === 'chat') {
    const tag = drawer.querySelector('[data-act="session:' + s.id + '"] .state')
    if (tag) tag.outerHTML = status(s)
  }
  if (page === 'tasks') {
    const task = $('.task[data-act="session:' + s.id + '"]')
    if (task) {
      task.querySelector('small').outerHTML = status(s)
      task.querySelector('i:not(.dot)').style.width = s.progress + '%'
    }
    if (s.status === 'done' && !sheet && !$('#custom:focus')) draw()
  }
}
// 模拟已在远端运行的任务。插话或停止时由同一会话的计时器接管。
const benchmark = session('sess-relay-bench')
benchmark.timer = setInterval(() => {
  benchmark.progress++
  if (benchmark.progress === 100) {
    clearInterval(benchmark.timer)
    benchmark.status = 'done'
    benchmark.notification = true
    const result = benchmark.messages.at(-1)
    result.streaming = false
    result.tools.forEach((t) => (t.status = 'done'))
    result.text = '心跳压测已完成，8 MiB 超限帧拒收验证通过。'
    if (page === 'chat' && current() === benchmark) draw()
  }
  refreshProgress(benchmark)
}, 4500)
function stream(s, text) {
  clearInterval(s.timer)
  s.messages.forEach((m) => {
    if (m.streaming) {
      m.streaming = false
      m.tools?.forEach((t) => {
        if (t.status === 'running') t.status = 'stopped'
      })
    }
  })
  const m = {
    role: 'assistant',
    time: now(),
    streaming: true,
    text: '',
    thinkingText: '检查当前工作区与最近的改动。',
    tools: [{ name: 'read_file', status: 'running', target: s.workspace + ' / 工作区摘要' }],
  }
  s.status = 'running'
  s.progress = 0
  s.messages.push(m)
  let i = -5
  s.timer = setInterval(() => {
    if (++i < 1) return
    m.text = text.slice(0, i)
    s.progress = Math.round((100 * i) / text.length)
    if (i === text.length) {
      clearInterval(s.timer)
      m.streaming = false
      m.tools[0].status = 'done'
      s.status = 'done'
      s.notification = true
    }
    refreshProgress(s)
    if (page !== 'chat' || s !== current()) return
    const close = feed.scrollHeight - feed.scrollTop - feed.clientHeight < 44
    const last = $('#feed article:last-child .md')
    if (last) last.innerHTML = renderMarkdown(m.text)
    if (!m.streaming) {
      const old = $('#feed article:last-child')
      if (old) old.outerHTML = message(m, s)
      const stopBtn = $('.stop')
      stopBtn?.remove()
      const send = $('.send')
      if (send) {
        send.innerHTML = icon('send')
        send.setAttribute('aria-label', '发送')
        $('textarea').placeholder = '继续对话…'
      }
    }
    if (close) feed.scrollTop = feed.scrollHeight
  }, 86)
}
function submit() {
  const s = current(),
    k = key(),
    text = (drafts[k] || '').trim(),
    image = attached.has(k)
  if (!text && !image) {
    toast('请输入消息')
    return
  }
  if (page === 'chat' && (s.pendingApproval || s.pendingQuestion)) {
    feed.scrollTop = feed.scrollHeight
    toast('请先处理当前请求，草稿已保留')
    return
  }
  delete drafts[k]
  attached.delete(k)
  if (page === group) {
    const target = room.topics[topic]
    const sender = room.members.find((member) => member.id === 'codex-1')
    target.list.push({ sender: '我', text, time: now() })
    setTimeout(() => {
      const reply = {
        ...sender,
        sender: sender.name,
        text: '收到，我会在「' + target.title + '」里跟进，完成后同步结果。',
        time: now(),
      }
      target.list.push(reply)
      if (page === group && room.topics[topic] === target) {
        const end = feed.scrollHeight - feed.scrollTop - feed.clientHeight < 60
        feed.insertAdjacentHTML('beforeend', groupMessage(reply))
        if (end) feed.scrollTop = feed.scrollHeight
      } else {
        target.unread = true
        if (page === group) {
          header()
          if (drawerOpen) drawerList()
        }
      }
    }, 1050)
  } else {
    const steer = s.status === 'running'
    if (!s.messages.length) s.title = text.slice(0, 24) || '分析截图'
    s.messages.push({ role: 'user', time: now(), origin: steer ? 'steer' : 'mobile', text, image })
    const response = text.includes('审阅')
      ? '已检查变更。建议为握手超时和回退同时触发的情况补一条测试，确认游标只推进一次。'
      : (steer ? '已调整执行方向。' : '收到。') +
        (image ? '截图显示直连延迟为 12 ms。' : '') +
        '我会先在 **' +
        s.workspace +
        '** 检查「' +
        text.slice(0, 22) +
        '」相关的改动，再汇总受影响的文件和验证结果。'
    stream(s, response)
  }
  canvas.classList.remove('focus', 'reading')
  draw('end')
}
function stop(s) {
  clearInterval(s.timer)
  s.pendingApproval = s.pendingQuestion = null
  s.status = 'stopped'
  s.messages.forEach((m) => {
    m.streaming = false
    m.tools?.forEach((t) => {
      if (t.status !== 'done') t.status = 'stopped'
    })
  })
  s.messages.push({ role: 'event', text: '已停止执行' })
}
function act(action, button) {
  const [type, arg, val] = action.split(':')
  const s = current()
  switch (type) {
    case 'theme':
      theme(!dark())
      break
    case 'drawer':
      openDrawer(true)
      break
    case 'closeDrawer':
      openDrawer(false)
      break
    case 'fold':
      if (folded.has(arg)) folded.delete(arg)
      else folded.add(arg)
      drawerList()
      break
    case 'go':
      go(arg)
      break
    case 'session':
      go('chat', arg)
      break
    case 'new':
      start(arg)
      break
    case 'close':
      if (returnSheet) show(returnSheet)
      else closeSheet()
      break
    case 'restore':
      document.activeElement.blur()
      canvas.classList.remove('reading', 'focus')
      break
    case 'trace':
      button.parentElement.classList.toggle('expanded')
      break
    case 'collapse':
      button.parentElement.classList.toggle('folded')
      break
    case 'set':
      s[arg] = val
      if (arg === 'model') {
        s.runnerId = runners.find((r) => r.models.includes(val)).id
        if (!runner(s).efforts.includes(s.effort)) s.effort = '中'
      }
      if (returnSheet) show(returnSheet)
      else closeSheet()
      header()
      writeBar()
      if (!s.messages.length) feed.innerHTML = chat()
      break
    case 'pin': {
      const p = plugin(arg)
      if (!p.pinned && pinned().length >= 2) {
        toast('最多钉选 2 个插件，请先取消一个')
        break
      }
      p.pinned = !p.pinned
      closeSheet()
      if (page === 'plugins') feed.innerHTML = pluginList()
      header()
      dock()
      toast(p.pinned ? '已钉到底栏 · 长按图标可取消' : '已取消钉选')
      break
    }
    case 'delete': {
      const t = session(arg)
      closeSheet()
      clearInterval(t.timer)
      sessions.splice(sessions.indexOf(t), 1)
      if (t === s) {
        const next = activeSessions()[0]
        if (next) {
          state.activeSessionId = next.id
          page = 'chat'
          draw('end')
        } else start(t.workspace)
      } else draw()
      toast('会话已删除')
      break
    }
    case 'stop':
      stop(session(arg))
      closeSheet()
      draw()
      toast('已停止执行')
      break
    case 'decide': {
      const t = session(arg)
      if (!t.pendingApproval) return
      const decision = ['已拒绝', '已允许本次', '已始终允许'][val]
      const command = t.pendingApproval.command
      t.pendingApproval = null
      const tool = t.messages.at(-1).tools[0]
      tool.status = val === '0' ? 'stopped' : 'done'
      t.messages.push({
        role: 'event',
        text: decision + ' · ' + command.split(' ').slice(0, 2).join(' '),
        denied: val === '0',
      })
      if (val === '0') t.status = 'stopped'
      else stream(t, '已运行 **lan_fallback_to_relay**。测试通过，切网后事件游标连续，没有重复消息。')
      if (sheet) {
        closeSheet()
        header()
        dock()
        motion($('#signal'), [{ opacity: 0.2 }, { opacity: 1 }])
      } else {
        const gate = $('.gate-wrap[data-session="' + arg + '"]')
        const h = gate.offsetHeight
        gate.innerHTML = `<div class="feedback">${icon('checkRing')}${decision} · cargo test</div>`
        const feedback = gate.firstElementChild.offsetHeight
        const anim = motion(gate, [{ height: h + 'px' }, { height: feedback + 'px' }], 380)
        const here = page
        const finish = () => {
          if (here === page && gate.isConnected) draw(page === 'chat' ? 'end' : 'keep')
        }
        if (anim) anim.onfinish = finish
        else finish()
      }
      toast(decision)
      break
    }
    case 'choice':
      answers[step] = questions[step].choices[arg]
      custom[step] = ''
      $('.question').outerHTML = question(session($('.question').dataset.session))
      break
    case 'previous':
      step = 0
      $('.question').outerHTML = question(session($('.question').dataset.session))
      break
    case 'answer': {
      const t = session(arg)
      const answer = custom[step]?.trim() || answers[step]
      if (!answer) {
        toast('选择一项或输入自定义答案')
        break
      }
      answers[step] = answer
      if (!step) {
        step = 1
        $('.question').outerHTML = question(t)
        break
      }
      t.messages.push({ role: 'user', text: answers.join(' · '), origin: 'mobile', time: now() })
      t.pendingQuestion = null
      stream(t, '收到。将按「' + answers.join('，') + '」启动压测，并汇总 P50 和 P99 延迟。')
      step = 0
      answers = []
      custom = []
      draw(page === 'chat' ? 'end' : 'keep')
      toast('回答已提交')
      break
    }
    case 'attach':
      attached.add(key())
      closeSheet()
      writeBar()
      break
    case 'detach':
      attached.delete(key())
      writeBar()
      break
    case 'template':
      drafts[key()] = quickPrompts[arg].text
      closeSheet()
      writeBar()
      $('textarea').focus()
      break
    case 'reveal': {
      const line = button.closest('.session')
      revealRow(line, !line.classList.contains('revealed'))
      break
    }
    case 'filter': {
      const filters = page === 'tasks' ? taskFilters : usageFilters
      filters[arg] = +val
      draw(0)
      break
    }
    case 'resetFilters':
      Object.assign(taskFilters, { status: 0, scope: 0, source: 0 })
      draw(0)
      break
    case 'dismissDone':
      for (const item of activeSessions()) if (item.status === 'done') item.notification = false
      draw(0)
      openDrawer(false)
      toast('已清除完成通知，会话仍保留')
      break
    case 'newTopic':
      show(action)
      $('#topicName').focus()
      break
    case 'createTopic': {
      const title = $('#topicName').value.trim()
      if (!title) {
        toast('请输入话题名')
        break
      }
      const r = rooms[arg]
      if (r.topics.some((t) => t.title === title)) {
        toast('该群已有同名话题')
        break
      }
      r.topics.push({ title, list: [] })
      folded.delete('group' + arg)
      act('topic:' + arg + ':' + (r.topics.length - 1))
      break
    }
    case 'topic':
      scrollPositions.set(key(), feed.scrollTop)
      room = rooms[arg]
      topic = +val
      room.topics[topic].unread = false
      closeSheet()
      openDrawer(false)
      draw(scrollPositions.get(key()) ?? 'end')
      break
    case 'mention': {
      const name = room.members[arg].name
      openDrawer(false)
      const input = $('textarea')
      const pre = input.value.slice(0, input.selectionStart)
      input.setRangeText(
        (pre && !/\s$/.test(pre) ? ' ' : '') + '@' + name + ' ',
        input.selectionStart,
        input.selectionEnd,
        'end',
      )
      drafts[key()] = input.value
      resizeInput()
      input.focus({ preventScroll: true })
      break
    }
    case 'sessionDiff': {
      const index = diffs.findIndex((d) => d.repo === s.workspace)
      if (index < 0) {
        toast('当前工作区没有可预览的变更')
        break
      }
      repo = s.workspace
      change = index
      go(diff)
      break
    }
    case 'repo':
      repo = arg
      if (diffs[change].repo !== repo) {
        const first = diffs.findIndex((f) => f.repo === repo && (!unreviewed || !f.reviewed))
        change = first >= 0 ? first : diffs.findIndex((f) => f.repo === repo)
        draw(0)
      }
      break
    case 'unread':
      unreviewed = arg === '1'
      drawerList()
      break
    case 'mark':
      diffs[arg].reviewed = !diffs[arg].reviewed
      drawerList()
      break
    case 'change':
      change = +arg
      openDrawer(false)
      draw(0)
      break
    case 'file':
      file = +arg
      openDrawer(false)
      draw(0)
      break
    case 'review': {
      const f = diffs[change]
      const available = (t) => t.workspace === f.repo && !t.pendingApproval && !t.pendingQuestion
      const target = available(s) ? s : activeSessions().find((t) => available(t) && !isLive(t))
      if (target) go('chat', target.id)
      else start(f.repo)
      drafts[key()] =
        (drafts[key()] ? drafts[key()] + '\n' : '') +
        `请审阅 ${f.repo} 仓库的 ${f.file}（${f.status} · +${f.add} / −${f.del}），指出潜在回归与遗漏的测试。`
      writeBar()
      $('textarea').focus()
      break
    }
    case 'host': {
      const h = hosts[arg]
      if (h.status !== 'online') {
        toast('主机休眠中，请先唤醒')
        break
      }
      state.activeHostId = h.id
      const first = activeSessions()[0]
      if (first) state.activeSessionId = first.id
      else start('Tether')
      go('hosts')
      toast('已切换到 ' + h.shortName)
      break
    }
    case 'paired':
      closeSheet()
      hosts[2].status = 'online'
      hosts[2].latencyMs = 9
      hosts[2].transport = '局域网直连'
      hosts[2].quotas = hosts[0].quotas
      act('host:2')
      toast('已模拟配对 Mac Studio')
      break
    case 'default':
      state.globalPermission = arg
      draw()
      toast('新会话将继承此权限')
      break
    default:
      show(action)
  }
}
let gesture,
  blockClick = 0,
  longPress
function clearDrag(el) {
  el.style.transition = ''
  el.style.transform = ''
  if (el.matches('.session')) revealRow(el, false)
}
phone.addEventListener('pointerdown', (e) => {
  if (e.button !== 0) return
  blockClick = 0
  const el = e.target.closest('.pin-item,.micro,.swipe .gate,.session,.belt,.grip,.entry')
  if (e.target.closest('input,textarea') || (sheet && !el?.matches('.grip'))) return
  const revealed = $('.session.revealed')
  if (revealed && !revealed.parentElement.contains(e.target)) revealRow(revealed, false)
  let kind = 'canvas'
  if (drawerOpen) kind = el?.matches('.session') ? 'row' : 'drawer'
  else if (el) {
    if (el.matches('.gate')) kind = 'gate'
    if (el.matches('.micro')) kind = 'micro'
    if (el.matches('.pin-item')) {
      kind = 'pin'
      longPress = setTimeout(() => {
        blockClick = Date.now() + 700
        gesture = null
        show('unpin:' + el.dataset.act.split(':')[1])
      }, 490)
    }
    if (el.matches('.belt')) {
      if (e.pointerType !== 'mouse') return
      kind = 'belt'
    }
    if (el.matches('.grip')) kind = 'sheet'
    if (el.matches('.entry')) kind = 'entry'
  }
  if (kind === 'canvas' && !drawerNames[page]) return
  // A swipe starting on the screen edge opens the drawer, even beside an approval.
  if (!drawerOpen && !sheet && drawerNames[page] && e.clientX < 27) kind = 'canvas'
  gesture = {
    kind,
    startOffset:
      kind === 'row' && el.classList.contains('revealed') ? -el.previousElementSibling.offsetWidth : 0,
    el,
    x: e.clientX,
    y: e.clientY,
    scroll: el?.scrollLeft,
    owner: e.target.closest('button') || e.target,
    pointer: e.pointerId,
  }
})
phone.addEventListener('pointermove', (e) => {
  const g = gesture
  if (!g || g.pointer !== e.pointerId) return
  const x = e.clientX - g.x,
    y = e.clientY - g.y
  if (!g.axis) {
    if (Math.hypot(x, y) < 7) return
    clearTimeout(longPress)
    g.axis = Math.abs(x) > Math.abs(y) * 1.1 ? 'x' : 'y'
    if (g.axis === 'y' && !['sheet', 'entry'].includes(g.kind)) return
    if (g.kind === 'canvas' && x > 0) {
      prepareDrawer()
      phone.classList.add('dragging')
    }
    if (g.kind === 'drawer') phone.classList.add('dragging')
    g.owner.setPointerCapture(e.pointerId)
  }
  if (g.axis === 'x' && g.kind === 'row' && x < -135) {
    clearDrag(g.el)
    g.kind = 'drawer'
    phone.classList.add('dragging')
  }
  const { el, kind } = g
  if (g.axis === 'y') {
    if (kind === 'sheet') $('.sheet').style.transform = `translateY(${Math.max(y, 0)}px)`
    return
  }
  switch (kind) {
    case 'drawer':
      dragDrawer(1 + x / drawer.offsetWidth)
      break
    case 'canvas':
      if (x > 0) dragDrawer(x / drawer.offsetWidth)
      break
    case 'row':
      el.classList.add('drag-row')
      el.style.transition = 'none'
      const offset = Math.max(-el.previousElementSibling.offsetWidth, Math.min(0, g.startOffset + x))
      el.style.transform = `translateX(${offset}px)`
      el.style.setProperty('--shift', -offset + 'px')
      break
    case 'micro':
      el.style.transition = 'none'
      el.style.transform = `translateX(${x}px)`
      el.style.opacity = 1 - Math.min(0.7, Math.abs(x) / 180)
      break
    case 'gate':
      el.parentElement.classList.add('moving')
      el.parentElement.classList.toggle('reject', x < 0)
      el.style.transition = 'none'
      el.style.transform = `translateX(${x * 0.82}px) rotate(${x / 65}deg)`
      break
    case 'belt':
      el.scrollLeft = g.scroll - x
      break
  }
})
function release(e) {
  clearTimeout(longPress)
  const g = gesture
  gesture = null
  if (!g || !g.axis) return
  const { el, kind } = g
  const x = e.clientX - g.x,
    y = e.clientY - g.y
  const ok = e.type === 'pointerup'
  phone.classList.remove('dragging')
  if (g.axis === 'y') {
    if (kind === 'sheet') {
      if (ok && y > 65) act('close')
      else $('.sheet').style.transform = ''
    }
    if (ok && y > 30 && kind === 'entry') act('restore')
    return
  }
  blockClick = Date.now() + 300
  if (kind === 'canvas' || kind === 'drawer') {
    openDrawer(kind === 'drawer' ? !(ok && x < -62) : ok && x > 68)
    return
  }
  if (kind === 'belt' || kind === 'pin' || kind === 'entry') return
  if (kind === 'row') {
    revealRow(el, ok ? x < -38 || (!!g.startOffset && x < 28) : !!g.startOffset)
    return
  }
  if (el) clearDrag(el)
  if (kind === 'micro') {
    el.style.opacity = ''
    if (ok && Math.abs(x) > 58) {
      hiddenSignal = other().id
      const a = motion(
        el,
        [
          { transform: 'translateX(' + x + 'px)' },
          { transform: 'translateX(' + Math.sign(x) * 410 + 'px)', opacity: 0 },
        ],
        280,
      )
      if (a) a.onfinish = () => el.remove()
      else el.remove()
    }
  }
  if (kind === 'gate') el.parentElement.classList.remove('moving')
  if (kind === 'gate' && ok && Math.abs(x) > 89)
    act('decide:' + el.parentElement.dataset.session + ':' + (x > 0 ? 1 : 0))
}
phone.addEventListener('pointerup', release)
phone.addEventListener('pointercancel', release)
phone.addEventListener('contextmenu', (e) => {
  if (e.target.closest('.pin-item')) e.preventDefault()
})
phone.addEventListener('click', (e) => {
  if (Date.now() < blockClick) {
    e.preventDefault()
    return
  }
  const button = e.target.closest('[data-act]')
  if (button) act(button.dataset.act, button)
})
phone.addEventListener('input', (e) => {
  if (e.target.matches('aside input')) drawerList()
  if (e.target.matches('#custom')) {
    custom[step] = e.target.value
    answers[step] = ''
    all('.question .option').forEach((btn) => {
      btn.classList.remove('picked')
      btn.querySelector('svg')?.remove()
    })
  }
  if (e.target.matches('textarea')) {
    drafts[key()] = e.target.value
    resizeInput()
  }
})
// Keep the last message visible as the composer grows or the dock returns.
let feedHeight = feed.clientHeight
new ResizeObserver(() => {
  if (
    (page === 'chat' || page === group) &&
    feedHeight > feed.clientHeight &&
    feed.scrollHeight - feedHeight - feed.scrollTop < 12
  ) {
    feed.scrollTop = feed.scrollHeight
  }
  feedHeight = feed.clientHeight
}).observe(feed)
composer.addEventListener('submit', (e) => {
  e.preventDefault()
  submit()
})
composer.addEventListener('focusin', (e) => {
  if (e.target.matches('textarea')) {
    canvas.classList.remove('reading')
    canvas.classList.add('focus')
  }
})
composer.addEventListener('focusout', () => canvas.classList.remove('focus'))
composer.addEventListener('mousedown', (e) => {
  if (e.target.closest('button')) e.preventDefault()
})
document.addEventListener('keydown', (e) => {
  if (e.isComposing) return
  if (e.key === 'Enter' && e.target.id === 'topicName') {
    e.preventDefault()
    act('createTopic:' + sheet.split(':')[1])
    return
  }
  if (e.key === 'Enter' && !e.shiftKey && e.target.matches('textarea')) {
    e.preventDefault()
    submit()
  }
  if (e.key === 'Escape') {
    if (sheet) act('close')
    else if (drawerOpen) openDrawer(false)
    else if (canvas.classList.contains('focus') || canvas.classList.contains('reading')) act('restore')
    else if (parent !== window) parent.postMessage({ escape: true }, '*')
  }
})
function read(delta) {
  if (page !== 'chat' || drawerOpen || sheet) return
  if (delta < -9) act('restore')
  else if (delta > 12 && feed.scrollHeight > feed.clientHeight + 10 && !canvas.classList.contains('focus'))
    canvas.classList.add('reading')
}
let lastTouch
feed.addEventListener(
  'touchstart',
  (e) => {
    lastTouch = e.touches[0]
  },
  { passive: true },
)
feed.addEventListener(
  'touchmove',
  (e) => {
    const p = e.touches[0],
      dy = lastTouch.clientY - p.clientY
    if (Math.abs(dy) > Math.max(13, Math.abs(lastTouch.clientX - p.clientX))) {
      read(dy)
      lastTouch = p
    }
  },
  { passive: true },
)
feed.addEventListener('wheel', (e) => read(e.deltaY), { passive: true })
window.addEventListener('resize', () => {
  dragDrawer(drawerOpen ? 1 : 0)
  movePill()
})
window.addEventListener('message', (e) => {
  if (e.source !== parent || !e.data) return
  const scene = e.data.scene
  if (!drawerNames[scene] && !['plugins', 'hosts'].includes(scene)) return
  go(scene)
  if (drawerNames[scene]) openDrawer(true)
})
$('.system span').innerHTML =
  '<svg viewBox="0 0 16 13" width="16" height="13" fill="currentColor"><path d="M1 12h3V9H1zm4 0h3V6H5zm4 0h3V4H9zm4 0h3V1h-3z"/></svg>' +
  icon('wifi') +
  icon('battery')
theme(location.hash === '#dark')
draw('end')
