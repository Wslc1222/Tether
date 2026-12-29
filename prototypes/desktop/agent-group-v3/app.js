const I = AGIcons,
  $ = (s) => document.querySelector(s);
const esc = (s) =>
  String(s)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');
const btn = (a, content, cls = '', tip = '') =>
  `<button type="button" data-a="${a}" class="${cls}" title="${tip}">${content}</button>`;
const icon = (a, id, tip) => btn(a, I[id], 'icon', tip);
const members = [
  ['规划者', 'Lead', 1, 'GPT-5.4', 100598, 42],
  ['Codex执行者', '执行', 5, 'GPT-5.4', 37505, 68],
  ['验收者', '验收', 2, 'GPT-5.4 mini', 20363, 26],
  ['Gemini执行者', '执行', 5, 'Gemini 3 Pro', 24254, 18],
  ['方案审核者', '审核', 1, 'GPT-5.4', 6078, 37],
  ['UI原型设计者-neon', '设计', 2, 'Gemini 3 Pro', 13061, 0],
  ['UI原型设计者', '设计', 2, 'GPT-5.4', 1559, 31],
].map(([name, role, max, model, seed, water]) => ({ name, role, max, model, seed, water }));
// 7 个角色，Codex 有两个已分配的会话槽位。
const owner = (id) => (id === 7 ? 1 : id > 7 ? id - 1 : id);
const agent = (id) => members[owner(id)];
const slot = (i) => (i > 6 ? i + 1 : i);
const nameOf = (id) => esc(agent(id).name) + (agent(id).max > 1 ? '-' + (id === 7 ? 2 : 1) : '');
const face = (id, s = 32) => portrait('member' + agent(id).seed, s);
const running = new Set([1, 7, 2]),
  water = (id) => (id === 7 ? (agent(1).second ?? 33) : agent(id).water);
const status = (id) => (running.has(id) ? '<span class="green">● 运行中</span>' : '<small>● 待命</small>');
const topics = [
  {
    title: '文件预览体验优化',
    log: [
      [-1, '10:02', '上次打开大文件时，右侧预览会卡住。先把首屏加载和切换文件这两个问题解决。'],
      [0, '10:03', '@Codex执行者-1 先检查首屏读取。@Codex执行者-2 看一下连续切换文件时的请求顺序。'],
      [1, '10:05', '找到了。当前会先读完整个文件，再计算行号。大文件的等待时间主要花在这里。'],
      [4, '10:08', '建议先展示前 200 行，继续滚动时再按需读取。保留完整文件的行号，方便对照。'],
      [1, '10:12', '已改为分段读取。首屏只加载前 200 行，滚动到底部时自动追加下一段。'],
      [7, '10:13', '切换文件时会取消上一个读取任务，旧结果不会覆盖新预览。'],
      [6, '10:16', '补了一版大文件预览样式。加载提示放在行号下方，避免遮住正文。', '大文件预览.png'],
      [0, '10:18', '@验收者-1 请对比调整前后的首屏耗时，再检查快速切换时的滚动位置。'],
      [2, '10:21', '同一份 12 MB 日志，首屏从 1.8 秒降到 240 毫秒。连续切换三个文件，内容和行号都能对应。'],
      [1, '10:24', '已补上边界处理，最后一段不足 200 行时会直接显示文件末尾。'],
      [-1, '10:25', '切回刚才的文件，还能回到上次读到的那一行吗？'],
      [0, '10:26', '@Codex执行者-1 按文件记住阅读位置。@验收者-1 再验证一下关闭面板后重新打开的情况。'],
    ],
  },
  {
    title: '移动端消息同步',
    log: [
      [-1, '09:12', '断网后重连，检查离线期间的消息。'],
      [3, '09:15', '目前按最后一条消息的序号补齐，重复消息已消除。'],
      [2, '09:25', '切换网络后，离线期间的 12 条消息均已恢复。'],
    ],
  },
  {
    title: '预览面板布局',
    archived: true,
    log: [
      [-1, '14:20', '文件预览和目录树一起显示时，正文剩下的空间太少。'],
      [6, '14:23', '预览区保留行号和文件名，把目录树调整为可折叠侧栏。'],
      [0, '14:28', '先按 400 px 宽度验收，检查长文件名与路径显示。'],
      [1, '14:42', '已完成预览面板适配，收起目录树后正文自动填满剩余宽度。'],
      [2, '15:08', '暗色和亮色下均已通过布局检查。'],
    ],
  },
  {
    title: '模型用量统计',
    archived: true,
    log: [
      [0, '13:22', '对齐今日用量与本周用量的统计口径。'],
      [4, '13:45', '均以本地时间零点作为起点，已复核跨天数据。'],
    ],
  },
  { title: '工作区目录切换', archived: true, log: [[3, '11:45', '切换工作区时会保留原来的文件预览状态。']] },
];
let group = {
  title: 'Tether 迭代',
  seed: 'team2',
  desc: 'Tether 的常规迭代群',
  dir: '~/Developer/Tether',
  mode: '排队追问',
  timeout: 30,
  warning: 80,
  summary: '大文件改为分段加载，首屏耗时降至 240 毫秒。正在验证按文件恢复阅读位置。',
};
let mode = 'chat',
  tab = '',
  topic = 0,
  selected = null,
  edit = null,
  query = '',
  speaker = '',
  historyId = 0,
  historyMessage = null,
  byMessage = false;
const active = () => topics[topic];
const nav = [
  ['members', 'users', '全部成员'],
  ['settings', 'settings', '群聊设置'],
  ['history', 'history', '历史会话'],
  ['canvas', 'network', '协作画布'],
];
const groupPic = (size) => portrait(group.seed, size, 1);
function chrome() {
  $('header').innerHTML =
    `<div class="lights"><i></i><i></i><i></i></div><b class="brand">${I.messagesSquare} Tether</b>
 <div class="crumb">智能体群聊 ${I.chevronRight} <b>${esc(group.title)}</b></div>
 ${btn('pill', [0, 1, 2].map((i) => face(i, 21)).join('') + `<i class="dot"></i>${members.length} 成员`, 'pill ' + (['card', 'panel'].includes(mode) ? 'on' : ''), '群聊成员 · 展开或收起')}`;
}
function sidebar() {
  return `<nav class="island col">${[I.terminal, I.chat, I.messagesSquare, I.blocks].map((v, i) => `<span class="${i === 2 ? 'on' : ''}">${v}</span>`).join('')}
 <div class="grow"></div>${icon('theme', document.body.classList.contains('light') ? 'moon' : 'sun', '切换明暗主题')}<span>${I.settings}</span></nav>
 <aside class="island col"><div class="row"><h3>智能体群聊</h3><div class="grow"></div>${icon('fold', 'panelLeft', '收起侧栏')}</div>
 <div class="search row">${I.search} 搜索群聊</div><small>置顶</small>
 <div class="group row on">${groupPic(34)}<div><b>${esc(group.title)}</b><small>${members.length} 成员 · ${running.size} 运行中</small></div></div>
 <small>最近</small>${['插件开发', '设计评审', '移动端适配', '发布检查'].map((g, i) => `<div class="group row">${portrait('g' + i, 32, 1)}<div>${g}<small>${[4, 3, 5, 3][i]} 成员 · ${['10:04', '昨天', '周五', '周三'][i]}</small></div></div>`).join('')}
 <div class="grow"></div><div class="row foot">${I.folder} Tether</div></aside>`;
}
function tabs() {
  return `<div class="tabs row">${btn('unfold', I.panelLeft, 'unfold icon', '展开侧栏')}${topics.map((t, i) => (t.archived ? '' : btn('topic:' + i, `<i class="dot"></i>${esc(t.title)}`, mode !== 'tab' && i === topic ? 'active' : ''))).join('')}
 ${tab ? `<div class="row plugin ${mode === 'tab' ? 'active' : ''}">${btn('return', I.network + ' 群聊协作')}${icon('closeTab', 'x', '关闭群聊协作')}</div>` : ''}
 ${icon('new', 'plus', '新建话题')}</div>`;
}
function message([id, time, body, img], i, keyword = '') {
  const mine = id === -1;
  let text = esc(body);
  if (keyword) text = text.replaceAll(esc(keyword), (m) => `<mark>${m}</mark>`);
  else text = text.replace(/@[^ ，。]+/g, (m) => `<em>${m}</em>`);
  return `<article id="msg${i}" class="${mine ? 'mine' : ''}">${mine ? '' : face(id, 32)}<div><div class="row">${mine ? '我' : nameOf(id)} ${id === 0 ? '<label>Lead</label>' : ''}<time>${time}</time></div>
 <div class="bubble">${text}${img ? `<div class="attachment row">${I.image} ${img}</div>` : ''}</div></div></article>`;
}
function composer() {
  return `<div class="composer"><textarea id="draft" placeholder="发送消息，输入 @ 提及成员…" rows="2">${esc(active().draft || '')}</textarea><div class="row">${btn('mention', I.atSign + ' 提及成员')}<div class="grow"></div><small>↵ 发送</small>${btn('send', I.arrowUp + ' 发送', 'primary')}</div></div>`;
}
function roster() {
  return `<section class="card island"><div class="row heading">${I.users}<div class="grow"><h3>群聊成员</h3><small>${members.length}/${members.length} 在线 · ${running.size} 运行中</small></div>${icon('dismiss', 'x', '收起浮卡')}</div>
 <div class="box">${members.map((m, i) => btn('pick:' + slot(i), `${face(slot(i), 29)}<div class="grow"><b>${esc(m.name)}</b><small>${esc(m.role)} ${m.max > 1 ? '× ' + m.max : ''} · ${running.has(slot(i)) ? '运行中' : '待命'}</small></div><small class="row"><i class="dot"></i>上下文 ${m.water + '%'}</small>`, 'person', '在画布中查看成员')).join('')}</div>
 ${btn('panel', '<i></i>' + I.panelRight + ' 展开到右面板', 'handle', '向下拖动或点击展开到右面板')}</section>`;
}
function graph(full) {
  const pts = [
    [50, 50],
    [15, 33],
    [48, 14],
    [82, 25],
    [85, 64],
    [62, 84],
    [30, 83],
    [14, 60],
  ];
  if (agent(1).max === 1) pts.pop();
  const extra = members.length - 7;
  const names = ['规划者', 'Codex · 1', '验收者', 'Gemini', '审核者', 'UI Neon', 'UI 设计', 'Codex · 2'];
  const segment = (a, b) => {
    const [x, y] = pts[a],
      [u, v] = pts[b],
      hot = [a, b].includes(selected);
    return `<line x1="${x}%" y1="${y}%" x2="${u}%" y2="${v}%" class="${hot ? 'hot' : running.has(b) ? 'live' : ''}"/>`;
  };
  return `<div class="graph box col">
 <div class="row"><b>${full ? esc(active().title) : '协作拓扑画布'}</b><div class="grow"></div>${icon('go:members', 'settings', '成员、设置与历史会话')}</div>
 <div class="map" data-a="clear">
 <svg width="100%" height="100%">${pts.map((p, i) => (i ? segment(i === 7 ? 1 : 0, i) : '')).join('')}</svg>
 ${pts.map(([x, y], i) => `<button data-a="node:${i}" title="${nameOf(i)}" class="node ${selected === i ? 'chosen' : ''}" style="left:${x}%;top:${y}%"><span>${face(i, full ? (i ? 48 : 58) : i ? 31 : 39)}${running.has(i) ? '<i class="dot"></i>' : ''}</span><b>${agent(i).edited ? nameOf(i) : names[i]}</b></button>`).join('')}
 </div>
 ${
   extra
     ? `<div class="row added">${members
         .slice(7)
         .map((m, i) => btn('node:' + (8 + i), face(8 + i, 20) + esc(m.name), selected === 8 + i ? 'on' : ''))
         .join('')}</div>`
     : ''
 }
 <div class="row legend"><i class="dot"></i>运行中 <i></i>待命 <div class="grow"></div>${btn(full ? 'panel' : 'go:canvas', full ? I.minimize + ' 返回右面板' : I.maximize + ' 展开画布')}</div></div>`;
}
function meter(id) {
  return `<div class="row level">上下文<div class="meter grow"><div style="width:${water(id)}%"></div></div>${water(id)}%</div>`;
}
function detail() {
  if (selected === null) return `<div class="hint">${I.network} 点击画布成员查看发言与快捷操作</div>`;
  const id = selected,
    m = agent(id),
    busy = running.has(id);
  const lines = active()
    .log.map(([sender, time, text, img], i) =>
      sender === id
        ? btn(
            'jump:' + i,
            `<time>${time}</time><div class="grow">${img ? '<em>[图片]</em> ' : ''}${esc(text)}</div>${I.chevronRight}`,
            'speech',
            '定位到群聊消息',
          )
        : '',
    )
    .filter(Boolean);
  return `<div class="box summary">
 <div class="row">${face(id)}<b>${nameOf(id)}</b><label>${m.max > 1 ? '槽位 ' + (id === 7 ? 2 : 1) + ' / ' + m.max : esc(m.role)}</label><div class="grow"></div>${icon('edit:' + id, 'pencil', '编辑成员')}${icon('clear', 'x', '取消选中')}</div>
 <div class="row model">${I.bot} ${esc(m.model)}<div class="grow"></div>${status(id)}</div>${meter(id)}
 <div class="row actions">${btn('at', I.atSign + '提及') + btn('source', I.external + '查看原会话') + btn('reset', busy ? I.stop + '停止' : I.rotateCw + '重置上下文')}</div></div>
 <div class="box said col"><div class="row"><b>他说过的话</b><label>${lines.length} 条</label><div class="grow"></div><small>当前话题</small></div>
 <div class="scroll">${lines.join('') || '<div class="hint">该成员在当前话题还没有发言</div>'}</div></div>`;
}
function panel() {
  return `<section class="panel island col">${btn('go:canvas', '<i></i>', 'side', '向左拖动或点击展开到群聊标签页')}<div class="row heading">${I.network}<b>群聊协作</b><small>${members.length} 成员</small><div class="grow"></div>${icon('back', 'minimize', '收起为浮卡')}${icon('dismiss', 'x', '关闭右面板')}</div>
 ${graph(false)}${detail()}</section>`;
}
function canvas() {
  return `<div class="canvas grow col"><div class="split grow">${graph(true)}<div class="col details">${detail()}</div></div>${composer()}</div>`;
}
function field(title, key, value, options) {
  return `<div class="field">${title}${options ? `<select name="${key}">${options.map((o) => `<option ${o === value ? 'selected' : ''}>${esc(o)}</option>`).join('')}</select>` : `<input required name="${key}" value="${esc(value)}">`}</div>`;
}
function memberPage() {
  const cards = members
    .map((m, i) => {
      const id = slot(i),
        n = +running.has(id) + (i === 1 && running.has(7) ? 1 : 0);
      return `<div class="box tile col ${edit !== null && owner(edit) === i ? 'editing' : ''}"><div class="row">${face(id, 40)}<div class="grow"><h3>${esc(m.name)}</h3><small>${esc(m.role)} · ${n ? '运行中 ' + n : '待命'}</small></div>${icon('edit:' + id, 'pencil', '编辑成员')}</div>
 <div class="row"><label>${I.bot} ${esc(m.model)}</label><div class="grow"></div><small>并发 ${n} / ${m.max}</small></div>${meter(id)}
 <div class="row line">${status(id)}<div class="grow"></div>${btn('view:' + id, '在画布查看' + I.chevronRight)}</div></div>`;
    })
    .join('');
  let form = '';
  if (edit !== null) {
    const m = agent(edit) || { name: '', role: '执行', model: 'GPT-5.4', max: 2 };
    form = `<form id="editor" class="box col"><div class="row"><h3>${agent(edit) ? '编辑成员' : '添加成员'}</h3><div class="grow"></div>${icon('cancel', 'x', '关闭编辑')}</div>
 ${field('成员名称', 'name', m.name)}${field('角色', 'role', m.role, ['Lead', '执行', '设计', '审核', '验收'])}${field('模型', 'model', m.model, ['GPT-5.4', 'GPT-5.4 mini', 'Gemini 3 Pro'])}${field('最大并发槽位', 'max', m.max, [1, 2, 3, 4, 5])}
 <div class="field">角色说明<textarea name="prompt" rows="4">${esc(m.prompt || '根据规划者分派的任务完成工作，汇报进度与验证结果。')}</textarea></div>
 <div class="row end">${btn('cancel', '取消')}<button class="primary">保存成员</button></div></form>`;
  }
  return `<div class="row pagehead"><h2>全部成员</h2><label>${members.length}</label><div class="grow"></div>${btn('templates', I.grid2x2 + ' 成员模版', 'secondary') + btn('add', I.plus + ' 添加成员', 'primary')}</div>
 <div class="split grow"><div class="grid scroll grow">${cards}</div>${form}</div>`;
}
function settings() {
  return `<form id="settings" class="scroll"><div class="row pagehead"><h2>群聊设置</h2><div class="grow"></div><button class="primary">${I.check} 保存更改</button></div>
 <div class="settings"><div class="box"><h3>${I.users} 基本信息</h3>
 <div class="row">${groupPic(54)}${btn('roll', '更换头像', 'secondary')}</div>
 ${field('群聊名称', 'title', group.title)}${field('群简介', 'desc', group.desc)}${field('绑定工作区', 'dir', group.dir)}</div>
 <div class="box"><h3>${I.clock} 追问与预警</h3>${field('默认追问方式', 'mode', group.mode, ['排队追问', '立即插话'])}${field('任务超时（分钟）', 'timeout', group.timeout, [10, 20, 30, 60])}${field('上下文预警阈值', 'warning', group.warning + '%', ['60%', '70%', '80%', '90%'])}
 <small>达到阈值后，在群聊中提醒规划者整理上下文。</small></div>
 <div class="box"><h3>${I.fileText} 当前话题摘要</h3><b>${esc(active().title)}</b><textarea name="summary" rows="3">${esc(active().summary ?? (topic === 0 ? group.summary : ''))}</textarea></div>
 <div class="box danger"><h3>${I.archive} 归档群聊</h3><small>归档后群聊将从最近列表中移除，已有消息仍可查看。</small>${btn('archive', '归档群聊', 'secondary')}</div></div></form>`;
}
function hits() {
  return topics.flatMap((t, i) => {
    const matches = t.log
      .map(([id, time, text], j) => ({ id, time, text, j }))
      .filter((x) => (!speaker || x.id === +speaker) && x.text.includes(query));
    if (byMessage) return matches.map((x) => ({ ...x, i }));
    return matches.length || (!speaker && t.title.includes(query)) ? [{ i, text: t.title }] : [];
  });
}
function results() {
  return (
    hits()
      .map(({ i, j, text, time }) =>
        btn(
          'history:' + i + ':' + (j ?? ''),
          `<b>${esc(text)
            .split(esc(query) || '\0')
            .join(
              '<mark>' + esc(query) + '</mark>',
            )}</b><small>${byMessage ? esc(topics[i].title) + ' · ' + time : (topics[i].archived ? '已归档' : '进行中') + '　' + topics[i].log.length + ' 条消息'}</small>`,
          'result ' + (historyId === i && (!byMessage || historyMessage === j) ? 'on' : ''),
        ),
      )
      .join('') || '<div class="hint">没有匹配的记录</div>'
  );
}
function preview() {
  const t = topics[historyId];
  if (!t) return '<div class="hint">请调整关键词或发言人</div>';
  return `<div class="row"><h3>${esc(t.title)}</h3><label>只读预览</label><div class="grow"></div>${btn('resume', I.rotateCw + ' 恢复并续问', 'primary')}</div>
 <div class="scroll">${t.log.map((m, i) => message(m, i, query)).join('')}</div>`;
}
function historyPage() {
  return `<div class="row pagehead"><h2>历史会话</h2></div><div class="split grow">
 <div class="box filters col"><div class="row">${btn('byTopic', '按话题', !byMessage ? 'active' : '') + btn('byMessage', '搜消息', byMessage ? 'active' : '')}</div>
 <input id="query" type="search" placeholder="搜索关键词" value="${esc(query)}">
 <select id="speaker"><option value="">全部发言人</option>${members
   .flatMap((m, i) => (i === 1 ? [1, 7] : [slot(i)]))
   .map(
     (id) => `<option value="${id}" ${+speaker === id && speaker ? 'selected' : ''}>${nameOf(id)}</option>`,
   )
   .join('')}</select>
 <div class="scroll" id="results">${results()}</div></div>
 <div class="box col grow" id="preview">${preview()}</div></div>`;
}
let popup = '',
  timer,
  drag;
function notify(text) {
  $('output').textContent = text;
  $('output').hidden = false;
  clearTimeout(timer);
  timer = setTimeout(() => ($('output').hidden = true), 2000);
}
function overlay() {
  const choices = members.map((m, i) => btn(popup + ':' + slot(i), face(slot(i), 26) + esc(m.name))).join('');
  const content = {
    templates: ['成员模版', choices],
    mention: ['提及成员', choices + (agent(1).max > 1 ? btn('mention:7', face(7, 26) + nameOf(7)) : '')],
    archive: ['归档群聊', '仅演示归档确认，不会修改真实群聊。' + btn('confirm', '确认归档', 'secondary')],
    source: [
      '原会话 · ' + (selected === null ? '' : nameOf(selected)),
      active()
        .log.map((m, i) => (m[0] === selected || m[0] === -1 ? message(m, i) : ''))
        .join(''),
    ],
  }[popup];
  return `<div class="popup island col"><div class="row"><h3 class="grow">${content[0]}</h3>${icon('hide', 'x', '关闭')}</div><div class="scroll col">${content[1]}</div></div>`;
}
function render() {
  const feed = $('.feed');
  if (feed) topics[+feed.dataset.id].bottom = feed.scrollHeight - feed.scrollTop - feed.clientHeight;
  chrome();
  const manage = mode === 'tab';
  $('#workspace').innerHTML =
    sidebar() +
    `<main class="island col">${tabs()}
 ${
   manage
     ? `<div class="sub row">${nav.map(([key, icon, title]) => btn('go:' + key, I[icon] + title, key === tab ? 'on' : '')).join('')}</div>
 <section class="page col grow">${{ members: memberPage, settings, canvas, history: historyPage }[tab]()}</section>`
     : `<div class="feed scroll grow" data-id="${topic}"><div class="stream"><div class="hint">今天</div>${active()
         .log.map((m, i) => message(m, i))
         .join('')}</div></div>${composer()}`
 }</main>
 ${mode === 'card' ? roster() : mode === 'panel' ? panel() : ''}${popup ? overlay() : ''}`;
  if (!manage)
    $('.feed').scrollTop = $('.feed').scrollHeight - $('.feed').clientHeight - (active().bottom || 0);
}
function openTab(key) {
  mode = 'tab';
  tab = key;
  edit = null;
}
function locate(i) {
  const el = $('#msg' + i);
  el.scrollIntoView({ block: 'center' });
  el.classList.add('target');
  setTimeout(() => el.classList.remove('target'), 2300);
}
function send() {
  if (!active().draft?.trim()) return notify('请先输入消息');
  active().log.push([-1, new Date().toTimeString().slice(0, 5), active().draft]);
  active().draft = '';
  mode = 'chat';
  render();
  $('.feed').scrollTop = $('.feed').scrollHeight;
}
document.addEventListener('input', (e) => {
  if (e.target.id === 'draft') active().draft = e.target.value;
  if (['query', 'speaker'].includes(e.target.id)) {
    query = $('#query').value.trim();
    speaker = $('#speaker').value;
    historyId = hits()[0]?.i;
    historyMessage = hits()[0]?.j;
    $('#results').innerHTML = results();
    $('#preview').innerHTML = preview();
  }
});
document.addEventListener('submit', (e) => {
  e.preventDefault();
  const data = Object.fromEntries(new FormData(e.target));
  if (e.target.id === 'editor') {
    const m = agent(edit);
    data.max = +data.max;
    if (m === agent(1) && data.max < 2 && running.has(7)) return notify('请先停止槽位 2');
    if (m) Object.assign(m, data, { edited: m.name !== data.name || m.edited });
    else members.push({ ...data, seed: members.length + 8, water: 0, edited: true });
    edit = null;
  } else {
    active().summary = data.summary;
    delete data.summary;
    Object.assign(group, data, { warning: parseInt(data.warning) });
  }
  render();
  notify('已保存到本次演示');
});
document.addEventListener('keydown', (e) => {
  if (e.isComposing) return;
  if (e.key === 'Enter' && e.target.id === 'draft' && !e.shiftKey) {
    e.preventDefault();
    send();
  }
  if (e.key === 'Escape') {
    if (popup) popup = '';
    else if (edit !== null) edit = null;
    else if (mode === 'card') mode = 'chat';
    else if (selected !== null) selected = null;
    else mode = 'chat';
    render();
  }
});
document.addEventListener('pointerdown', (e) => {
  if (e.target.closest('.side,.handle')) drag = [e.clientX, e.clientY];
});
document.addEventListener('pointerup', (e) => {
  if (!drag) return;
  if (mode === 'card' && e.clientY - drag[1] > 35) {
    mode = 'panel';
    render();
  } else if (mode === 'panel' && drag[0] - e.clientX > 64) {
    openTab('canvas');
    render();
  }
  drag = null;
});
document.addEventListener('click', (e) => {
  const target = e.target.closest('[data-a]');
  if (!target) {
    if (mode === 'card' && !e.target.closest('.card')) {
      mode = 'chat';
      $('.card').remove();
      chrome();
    }
    return;
  }
  const [a, v, index] = target.dataset.a.split(':'),
    id = Number(v);
  switch (a) {
    case 'theme':
      document.body.classList.toggle('light');
      $('nav .icon').innerHTML = document.body.classList.contains('light') ? I.moon : I.sun;
      return;
    case 'fold':
    case 'unfold':
      document.body.classList.toggle('fold');
      return;
    case 'pill':
      mode = ['panel', 'card'].includes(mode) ? 'chat' : 'card';
      break;
    case 'back':
      mode = 'card';
      break;
    case 'pick':
      selected = id;
      mode = 'panel';
      break;
    case 'panel':
      mode = 'panel';
      break;
    case 'dismiss':
      mode = 'chat';
      break;
    case 'topic':
      topic = id;
      mode = 'chat';
      break;
    case 'new':
      topic = topics.push({ title: '新话题', log: [] }) - 1;
      mode = 'chat';
      break;
    case 'return':
      mode = 'tab';
      break;
    case 'closeTab':
      tab = '';
      mode = 'chat';
      break;
    case 'go':
      openTab(v);
      break;
    case 'clear':
      selected = null;
      break;
    case 'node':
      selected = selected === id ? null : id;
      break;
    case 'view':
      selected = id;
      openTab('canvas');
      break;
    case 'edit':
      openTab('members');
      edit = id;
      break;
    case 'add':
      edit = members.length + 1;
      break;
    case 'cancel':
      edit = null;
      break;
    case 'jump':
      if (mode === 'tab') mode = 'chat';
      render();
      locate(id);
      return;
    case 'reset':
      if (running.has(selected)) running.delete(selected);
      else if (selected === 7) agent(1).second = 0;
      else agent(selected).water = 0;
      break;
    case 'at':
    case 'mention':
      if (a === 'mention' && !v) {
        popup = 'mention';
        break;
      }
      active().draft = (active().draft || '') + '@' + nameOf(a === 'at' ? selected : id) + ' ';
      popup = '';
      render();
      $('#draft').focus();
      return;
    case 'send':
      return send();
    case 'source':
    case 'archive':
    case 'templates':
      if (a === 'templates' && v) {
        edit = members.length + 1;
        popup = '';
        render();
        for (const key of ['role', 'model', 'max', 'prompt', 'name'])
          $('#editor').elements[key].value = (agent(id)[key] ?? '') + (key === 'name' ? '副本' : '');
        return;
      }
      popup = a;
      break;
    case 'confirm':
      notify('已模拟归档');
      popup = '';
      break;
    case 'hide':
      popup = '';
      break;
    case 'roll':
      group.seed = Math.random().toString();
      target.previousElementSibling.outerHTML = groupPic(54);
      return;
    case 'byTopic':
    case 'byMessage':
      byMessage = a === 'byMessage';
      historyId = hits()[0]?.i;
      historyMessage = hits()[0]?.j;
      break;
    case 'history':
      historyId = id;
      historyMessage = +index;
      render();
      if (index !== '') locate(index);
      return;
    case 'resume':
      topic = historyId;
      active().archived = false;
      mode = 'chat';
      render();
      $('#draft').focus();
      return;
  }
  render();
});
render();
