const $ = selector => document.querySelector(selector)
const root = document.documentElement
const fluid = root.dataset.studio === '2'
const views = {chat:'指挥台',group:'智能体群聊',board:'任务面板',usage:'用量面板',diff:'代码变更',file:'文件预览',web:'Bot 网页'}
const plugins = ['group','board','usage','diff','file']
const stack = ['chat','group','board','diff','file','usage']
const related = {chat:'diff',group:'board',board:'group',usage:'chat',diff:'file',file:'diff',web:'chat'}
const sessions = [
  ['重构会话输入舱','Dot','codex','把上下文用量放进输入框，审批时也要能继续写消息。','已把用量环移到输入舱左下方。权限请求会在输入舱上方展开，保留当前草稿和键盘焦点。'],
  ['插件预览联动','Gemini','agy','预览切换槽位时需要保留阅读位置。','已复用当前文件的 WebView 实例，切换到右侧时仍停在原段落。'],
  ['整理 MCP 事件','Grok','codex','列出本轮需要订阅的事件。','已选中会话状态与用量更新。订阅只在当前工作区生效。'],
  ['同步主题令牌','Dot','agy','让文件预览跟随宿主主题。','预览已接入主题、重点色和动效偏好，可在外观中实时试调。']
].map(([name,source,runner,prompt,reply],i)=>({
  name, source, runner, prompt, reply, gate:i===0?'approval':i===1?'question':'',
  messages:[], queue:[], mode:'插话', draft:'', level:'高', speed:'标准', model:runner==='agy'?'Gemini 3 Pro':'GPT-5.4'
}))
sessions[0].archive=[
  ['先看下输入区有哪些状态。','输入区包括草稿、运行中、等待审批和等待回答。当前审批会覆盖草稿。'],
  ['保留草稿，把审批做成轻卡。','我会把审批移到输入框上方，审批和问答共用一个位置。']
]
let session = sessions[0], focusView = fluid?'group':'chat', lensView = fluid?'board':'usage'
let collapsed = false, autoLens = true, topic = 0, grouped = false, days = 7, fileIndex = 0, raw = false, bot = 'Dot'
const esc = v=>v.replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;')
const btn = (action,content,cls='',title='') => `<button data-do="${action}" class="${cls}" ${title?`title="${title}" aria-label="${title}"`:''}>${content}</button>`
const ib = (action,name,title,cls='')=>btn(action,icon(name),'square '+cls,title)
const dot = (color='green')=>`<i class="dot ${color}"></i>`
const segment = (action,labels,index) => `<div class="segment" style="--n:${labels.length};--i:${index}">${labels.map((l,i)=>btn(action+':'+i,l,i===index?'selected':'')).join('')}</div>`
const ring = (v,size=40,color='var(--strong)')=>`<svg width="${size}" height="${size}" viewBox="0 0 44 44" fill="none" stroke-width="4"><circle cx="22" cy="22" r="18" stroke="var(--track)"/><circle cx="22" cy="22" r="18" stroke="${color}" stroke-linecap="round" pathLength="100" stroke-dasharray="${v} 100" transform="rotate(-90 22 22)"/></svg>`
const status = ()=>session.gate?dot('orange'):session.typing?dot('live'):''
const byline = s=>`${s.source} <span>→</span> ${s.runner}`
const sessionRow = (s,i)=>btn('session:'+i,`<div><b>${s.name}</b><small>${byline(s)}</small></div>${s.gate?dot('orange'):s.typing?dot('live'):''}`,'session '+(s===session?'current':''))
function workspace(){
  return `<div class="row label">工作区 <span class="grow"></span>${ib('new','plus','新建会话')}</div>
  <details open><summary>${icon('folder')} Tether</summary>
  <details open><summary>桌面迭代</summary>${sessions.map((s,i)=>i===3?'':sessionRow(s,i)).join('')}</details>
  </details><details open><summary>${icon('folder')} Studio Kit</summary>${sessionRow(sessions[3],3)}</details>`
}
function chromeUI(){
  const brand = `<a class="brand" href="index.html" target="_top" title="返回方案对比">${logo}<strong>Tether</strong></a>`
  const appearance = btn('style','<i class="wheel"></i>外观','raised appearance')
  const connection = `<small>${dot()} 本机在线</small>`
  const lights = '<div class="lights"><i></i><i></i><i></i></div>'
  const tabs = stack.map(k=>btn('view:'+k,icon(k)+(k==='group'?'群聊':k==='board'?'看板':k==='usage'?'用量':views[k])+(k==='chat'?status():k==='group'?dot('live'):''),focusView===k?'picked':'')).join('')
  $('#top').innerHTML = fluid?
    `${lights}${brand}<div class="taskstack">${tabs}</div>${appearance}${ib('lens','split','情境透镜',lensView?'active':'')}`:
    `${lights}${brand}${ib('collapse','panel','收折工作区')}<span class="divider"></span>${icon('folder')} ${session===sessions[3]?'Studio Kit':'Tether'} <small> / </small> <small>${views[focusView]}</small>
     <span class="grow"></span>${btn('palette',icon('search')+'搜索或运行命令 <kbd>⌘ K</kbd>','searchbar')}<span class="grow"></span>${connection}<span class="divider"></span>${appearance}${ib('lens','split','双栏聚焦',lensView?'active':'')}`
  if(fluid){
    $('#dock').innerHTML = `${btn('workspace',icon('folder')+(session===sessions[3]?'Studio Kit':'Tether')+icon('down',13))}<span class="divider"></span>${btn('view:web',icon('web')+'Bot 网页',focusView==='web'?'active':'')}
      ${btn('palette',icon('command',18)+'指挥舱 <kbd>⌘ K</kbd>','primary')}${connection}<span class="divider"></span>${ib('style','settings','设置与外观')}`
    $('#workspaces').innerHTML=workspace()
  }else{
    $('#rail').innerHTML = `<div class="navlist">${Object.keys(views).map(k=>btn('view:'+k,icon(k,18)+`<span>${views[k]}</span>`+(k==='chat'&&session.gate?'<em>1</em>':k==='group'?dot('live'):''),k===focusView?'active':'',views[k])).join('')}</div>
     <div class="tree">${workspace()}</div><div class="grow"></div>
     ${ib('workspace','folder','工作区','mini')}
     ${btn('style',icon('settings',18)+'<span>设置与外观</span>','config','设置与外观')}`
    $('#workspaces').innerHTML=workspace()
  }
  $('#space').classList.toggle('fold',collapsed)
  $('#lens').hidden=!lensView
}
function go(view, side=false){
  if(side && view===focusView)return
  if(side){ lensView=view; autoLens=false }
  else{
    if(view===lensView) lensView=focusView
    focusView=view
    if(fluid && lensView){lensView=related[view];autoLens=true}
  }
  render()
}
function lensHeader(){
  const keys = ['chat',...plugins].filter(k=>k!==focusView)
  return `<div class="lenshead row">${fluid?btn('auto',icon('target',15)+(autoLens?'自动关联':'恢复自动'),'tiny '+(autoLens?'accent':'')):'<b>双栏聚焦</b>'}
  <div class="lenskeys">${keys.map(k=>ib('side:'+k,k,views[k],lensView===k?'raised accent':'')).join('')}</div>
  ${ib('swap','expand','转到主区')}${ib('lens','x','收起透镜')}</div>`
}
function render(){
  const reportDoc=$('#preview')?.contentDocument
  if(reportDoc?.querySelector('details')){
    reportState.checks=Array.from(reportDoc.querySelectorAll('input'),input=>input.checked)
    reportState.open=reportDoc.querySelector('details').open
    reportState.y=reportDoc.scrollingElement.scrollTop
  }
  chromeUI()
  const pages={chat,group,board,usage,diff,file,web}
  for(const [id,key] of [['focus',focusView],['lens',lensView]]){
    const el=$('#'+id), side=id==='lens'
    const html=key?(side?lensHeader():'')+pages[key](side):''
    if(el.template===html) continue
    const changed=el.dataset.view!==key
    const y=el.querySelector('.scroll')?.scrollTop||0
    const editing=el.contains(document.activeElement) && ['draft','msg'].includes(document.activeElement.id) ? document.activeElement : null
    const folded=el.querySelector('.trace')?.open===false
    el.template=html
    el.dataset.view=key
    el.innerHTML=html
    const scroll=el.querySelector('.scroll')
    if(scroll&&!changed)scroll.scrollTop=y
    if(key==='chat'){
      if(folded && $('.trace'))$('.trace').open=false
      if(changed)scroll.scrollTop=$('.turns').offsetTop
    }
    if(editing){
      const field=$('#'+editing.id)
      field?.focus({preventScroll:true})
      field?.setSelectionRange(editing.selectionStart,editing.selectionEnd)
    }
    if(changed && !crisp)el.animate([{transform:'translateY(9px) scale(.982)',opacity:.6},{transform:'none',opacity:1}],{duration:350,easing:spring})
    if(key==='file'&&!raw) mountPreview()
  }
}
const titlebar=(name,extra='',sub='')=>`<div class="title row"><div><h2>${name}</h2>${sub?`<small>${sub}</small>`:''}</div><span class="grow"></span>${extra}</div>`
const select=(key,items,val)=>`<label class="choice">${key==='level'?icon('layers',14):key==='speed'?icon('bolt',14):''}${val} ${icon('down',12)}<select aria-label="${({model:'模型',level:'思考档位',speed:'速度',mode:'发送方式',file:'改动文件'})[key]}" data-key="${key}">${items.map(x=>`<option ${x===val?'selected':''}>${x}</option>`).join('')}</select></label>`
const avatar=(kind,n=18)=>`<i class="avatar ${kind}">${icon(kind,n)}</i>`
const thumb=img=>img?`<img class="thumb" src="${img.url}" alt="${esc(img.name)}">`:''
function chat(side){
  const s=session,archive=s.archive||[]
  const files=s===sessions[0]?changes.map(([name,add,del],i)=>btn('change:'+i,icon('file',14)+name+`<b class="green">+${add}</b><b class="red">−${del}</b>`,'chip')).join(''):''
  const gate = s.gate?`<div class="gate row">
    ${avatar('shield')}<div class="grow"><b>${s.gate==='approval'?'允许运行本地测试？':'预览默认在哪打开？'}</b>
    <small>${s.gate==='approval'?'<code>cargo test -p tether-app</code>':'只对当前工作区生效'}</small></div>
    ${s.gate==='approval'?btn('approve:no','拒绝')+btn('approve:yes','允许一次','primary'):btn('approve:main','主区')+btn('approve:side','透镜','primary')}</div>`:''
  const models=s.runner==='agy'?['Gemini 3 Pro','Gemini 3 Flash']:['GPT-5.4','GPT-5.3-Codex']
  return titlebar(s.name,btn('side:diff',icon('diff',16)+'变更','raised'),byline(s))+
  `<div class="timeline">
    <div class="scroll feed">
      ${archive.map(([q,a])=>`<div class="past"><div class="turn user">${q}</div><div class="author row">${avatar('chat')} <b>${s.runner}</b></div><p>${a}</p></div>`).join('')}
      <div class="turns">
      ${s.prompt?`<div class="user turn">${s.prompt}</div>
      <div class="author row">${avatar('chat')} <b>${s.runner}</b><small>14:32</small></div>
      <details class="trace" open><summary>${icon('pulse',16)} 思考与工具调用 <small>12 秒</small></summary>
        <div>${icon('check',14)} 分析 ${s.name} 的交互边界</div>
        <div>${icon('check',14)} ${s===sessions[0]?'读取 composer.rs，更新 2 个文件':'核对插件宿主协议与事件'}</div>
      </details><p>${s.reply}</p><div class="row chips">${files}</div>`:
      `<h2>开始新会话</h2><p>输入指令，或用 / 选择命令。</p>`}
      ${s.messages.map(m=>m.user?`<div class="user turn">${thumb(m.img)}${esc(m.text)}</div>`:`<p class="answer">${esc(m.text)}</p>`).join('')}
      ${s.typing?`<div class="row live">${dot('live')}<b class="shimmer">${s.typing}</b>${btn('stop','停止','tiny raised')}</div>`:''}
    </div></div>
    <div class="anchors">${[...archive.map(([q])=>q),...(s.prompt?[s.prompt]:[]),...s.messages.filter(m=>m.user).map(m=>m.text)].map((t,i)=>btn('jump:'+i,'','',`第 ${i+1} 轮 · ${esc(t.slice(0,26))}`)).join('')}${ib('bottom','down','最新消息')}</div>
  </div>
  <div class="compose">
   ${gate}
   ${s.queue.length?`<div class="queue">${s.queue.map((m,i)=>`<div class="row"><span class="grow">排队 ${i+1}　${esc(m.text||m.img.name)}</span>${btn('steer:'+i,'立即插话','tiny accent')}${ib('remove:'+i,'x','取消')}</div>`).join('')}</div>`:''}
   <div class="inputbox">
     <div id="slash" class="popup row" hidden>${['/review','/diff','/compact'].map(c=>btn('slash:'+c,c)).join('')}</div>
     ${s.img?btn('detach',thumb(s.img)+icon('x',14),'tiny','移除图片'):''}
     <textarea id="draft" rows="2" placeholder="继续对话，输入 / 使用命令…" aria-label="消息">${esc(s.draft)}</textarea>
     <div class="row tools">${ib('attach','image','添加图片')}${btn('commands',icon('code',16),'square','斜杠命令')}
     ${select('model',models,s.model)}${select('level',['低','中','高','极高'],s.level)}${select('speed',['标准','快速'],s.speed)}
     <span class="grow"></span>${select('mode',['插话','排队'],s.mode)}${ib('send','send','发送','primary')}</div>
   </div>
   <div class="row under">${btn('side:usage',ring(38,18)+'38% 上下文','tiny')}<span class="grow"></span>${icon('diff',13)} main</div>
  </div>`
}

const people = [
  ['规划者','sparkle','等待决策'],['Codex 执行者','code','运行中'],['Gemini 执行者','layers','运行中'],['验收者','shield','待命']
]
const topics = [
  {name:'输入舱改版',ask:'默认展开哪种审批详情？',options:['仅命令摘要','完整参数'],history:[[0,'把审批移到输入舱上方，保留对话空间。我来协调两个并行改动。'],[1,'已拆出独立的审批组件，正在检查焦点恢复。'],[2,'用量环已接入，剩余空间能放下两档速度。']]},
  {name:'预览联动',ask:'优先验证哪项？',options:['外观同步','阅读位置'],history:[[0,'预览要覆盖主区和透镜两个位置。'],[2,'两个位置共用一个页面实例，已接入外观更新。']]}
]
function group(side){
  const t=topics[topic]
  const map=`<div class="map">
    <svg class="edges" viewBox="0 0 1000 200" preserveAspectRatio="none">
      <path id="routes" d="M160 100H240C320 100 300 49 380 49H500M240 100C320 100 300 151 380 151H500M500 49H620C700 49 680 100 760 100H840M500 151H620C700 151 680 100 760 100"/>
      <use href="#routes"/>
    </svg>
    ${people.map(([name,symbol,state],i)=>btn('mention:'+i,avatar(symbol)+`<div>${name}<small>${dot(i===0&&!t.choice?'orange':i===3?'idle':'live')}${!i&&t.choice?'已确认':state}</small></div>`,'agent a'+i,'提及 '+name)).join('')}
    <small>${icon('pulse',14)} 2 个并行任务</small>
  </div>`
  return titlebar('Tether 迭代',btn('side:board',icon('board',16)+'关联任务','raised'),'智能体群聊 · 4 位成员')+
  `<div class="topics row">${topics.map((v,i)=>btn('topic:'+i,'# '+v.name,i===topic?'active':'')).join('')}</div>
  <div class="scroll groupfeed">${map}
    <div class="messages">${t.history.map(([i,text],n)=>`<div class="post">${i===4?'<i class="avatar">我</i>':avatar(people[i][1])}<div><div class="row"><b>${people[i]?.[0]||'我'}</b><small>14:${31+n}</small></div><p>${esc(text)}</p></div></div>`).join('')}</div>
  </div>
  <div class="groupbottom">
   <div class="decision row">${icon('sparkle',18)}<div class="grow"><small>${t.choice?'已同步给规划者':'规划者 · 等待决策'}</small><b>${t.ask}</b></div>
    ${t.choice?btn('vote:undo',t.choice+' · 更改','raised'):t.options.map((v,i)=>btn('vote:'+i,v,i?'raised':'primary')).join('')}</div>
   <div class="groupinput row">${btn('mentionMenu','@','raised','提及成员')}<input id="msg" aria-label="群聊消息" placeholder="发送消息，@ 调度成员…" value="${esc(t.draft||'')}">${ib('post','send','发送群消息','primary')}
    <div class="popup" id="mentions" hidden>${people.map(([n,k],i)=>btn('mention:'+i,icon(k)+n)).join('')}</div>
   </div>
  </div>`
}
const lanes=['待处理','进行中','已完成']
const tasks=[
  ['检查输入焦点恢复',0,3,0],['拆分审批组件',1,1,0],['同步预览主题',1,2,1],['整理 MCP 事件',2,0,2],['接入上下文用量环',2,2,0],['测试跨槽位阅读位置',0,3,1],['导出主题令牌',2,1,3]
].map(([name,state,person,sid],i)=>({name,state,person,sid,id:i}))
function board(side){
  const list = side&&focusView==='group'?tasks.filter(t=>topic?[1,3].includes(t.sid):t.sid===0):tasks
  const done=list.filter(t=>t.state===2).length
  return titlebar(side?'关联任务':'任务面板',segment('grouped',['看板','分组'],+grouped),side&&focusView==='group'?'# '+topics[topic].name:'Tether · 桌面迭代')+
  `<div class="scroll board">
   <div class="progress row">${ring(done/list.length*100,48)}<div class="grow"><div class="row"><b>迭代进度</b><span class="grow"></span><small>${done} / ${list.length} 完成</small></div>
    <div class="meter">${list.slice().sort((a,b)=>b.state-a.state).map(t=>`<i class="lane${t.state}"></i>`).join('')}</div></div>
   </div>
   <div class="lanes ${grouped?'byPerson':''}">
    ${(grouped?people.map(p=>p[0]):lanes).map((name,i)=>{
      const items=list.filter(t=>grouped?t.person===i:t.state===i)
      return `<section class="lane" ${grouped?'':`data-lane="${i}"`}><div class="row laneTitle">${grouped?icon(people[i][1],15):`<i class="lane${i}"></i>`}${name}<small>${items.length}</small></div>
      ${items.map(t=>`<article draggable="true" data-task="${t.id}">
        <div class="row">${btn('advance:'+t.id,icon(t.state===2?'check':'right',13),'step s'+t.state,lanes[(t.state+1)%3])}<b>${t.name}</b>${ib('session:'+t.sid,'jump','打开关联会话','toChat')}</div>
        <div class="row assignee">${icon(people[t.person][1],13)} ${people[t.person][0]} <span class="grow"></span>${btn('advance:'+t.id,lanes[t.state]+icon('right',12),'tiny','流转到'+lanes[(t.state+1)%3])}</div>
      </article>`).join('')}</section>`
    }).join('')}
   </div>
  </div>`
}
const samples=[44,83,67,94,79,122,98,72,80,128,110,144,103,160,115,79,117,98,165,156,106,99,126,62,105,83,146,119,182,154]
function usage(){
  const vals=samples.slice(-days)
  const total=vals.reduce((a,b)=>a+b,0)
  const x=i=>i*352/(days-1), y=v=>154-v*.76
  const line=vals.map((v,i)=>{
    if(!i)return `M0 ${y(v)}`
    const mid=(x(i-1)+x(i))/2
    return `C${mid} ${y(vals[i-1])} ${mid} ${y(v)} ${x(i)} ${y(v)}`
  }).join('')
  const date=i=>i<6?'11/'+(25+i):'12/'+String(i-5).padStart(2,'0')
  return titlebar('用量面板',segment('days',['7 天','30 天'],+(days===30)),'Tether · 全部执行器')+
   `<div class="scroll stats">
     <section class="card chart">
      <div class="row"><b>Token 消耗</b><span class="grow"></span><small id="reading">${date(29)} · ${vals.at(-1)}K</small></div>
      <div class="number">${total>1000?(total/1000).toFixed(2)+'M':total+'K'}</div>
      <svg id="trend" viewBox="-6 0 364 166" preserveAspectRatio="none">
       <defs><linearGradient id="fade" x2="0" y2="1"><stop stop-color="var(--strong)" stop-opacity=".38"/><stop offset="1" stop-color="var(--strong)" stop-opacity=".02"/></linearGradient></defs>
       <path d="M0 40H352M0 96H352M0 154H352" stroke="var(--line)" stroke-dasharray="4 5"/>
       <path d="${line}V154H0Z" fill="url(#fade)"/><path d="${line}" stroke="var(--strong)" stroke-width="3" fill="none" vector-effect="non-scaling-stroke"/>
       ${vals.map((v,i)=>`<g data-reading="${date(30-days+i)} · ${v}K" class="point ${i===days-1?'on':''}" transform="translate(${x(i)},${y(v)})"><path d="M0 0V${154-y(v)}" stroke="var(--strong)" stroke-dasharray="3 3"/><circle r="10" fill="var(--strong)" opacity=".18"/><circle r="5" fill="var(--card)" stroke="var(--strong)" stroke-width="3"/></g>`).join('')}
      </svg>
      <div class="axis">${[0,1,2,3].map(n=>date(30-days+Math.round((days-1)*n/3))).map(v=>`<span>${v}</span>`).join('')}</div>
     </section>
     ${[['上下文','38','48.6K / 128K','var(--strong)'],['缓存命中','86','本次会话','var(--violet)']].map(([k,v,label,c])=>`<section class="card stat"><b>${k}</b><div class="row"><strong>${v}%</strong>${ring(v,44,c)}</div><small>${label}</small></section>`).join('')}
     <section class="card quota"><div class="row"><b>执行器额度</b><span class="grow"></span><small>5 小时窗口</small></div>
      ${[['codex',72,'chat'],['agy',45,'sparkle']].map(([k,v,s])=>`<div class="row runner">${icon(s,16)}${k}<span class="grow"></span><small>剩余 ${v}%</small></div><div class="meter">${Array.from({length:28},(_,i)=>`<i class="${i<Math.round(v*.28)?s:''}"></i>`).join('')}</div>`).join('')}
     </section>
   </div>`
}
const changes=[
  ['composer.rs',28,9,[' fn render_composer(cx: &App) {','-    view.child(send_bar())','+    view.child(inline_controls(cx))','+        .child(draft_input(cx))','+        .child(toolbar(cx))',' }','',' fn toolbar(cx: &App) {','+    let usage = cx.session_usage();','     row()','+        .child(context_ring(usage))','         .child(model_picker(cx))','         .child(send_button(cx))',' }']],
  ['controls.rs',16,4,[' fn inline_controls(cx: &App) {','-    modal(request)','+    column()','+        .child(approval_card(cx))','+        .child(question_card(cx))','+        .gap_2()',' }']]
]
const reviewed=new Set()
function diff(){
  const [name,add,del,lines]=changes[fileIndex]
  return titlebar('代码变更',btn('side:file',icon('file',15)+'预览报告','raised'),'main · 2 个文件')+
  `<div class="scroll diff"><div class="row files">${changes.map(([f,a,d],i)=>btn('change:'+i,icon(reviewed.has(i)?'check':'file',15)+f,i===fileIndex?'active':'')).join('')}</div>
   <section class="codecard card">
    <div class="row"><b>${name}</b><span class="grow"></span><b class="green">+${add}</b><b class="red">−${del}</b></div>
    <small>crates/tether-app/src/ui/</small><div class="hunk">@@ −52 · +52 @@　节选</div>
    ${lines.map((l,i)=>`<code class="${l.startsWith('+')?'add':l.startsWith('-')?'del':''}"><span>${52+i}</span>${esc(l)}</code>`).join('')}
   </section><div class="row"><small>已审阅 ${reviewed.size} / 2</small><span class="grow"></span>${btn('review',icon('check',15)+(reviewed.has(fileIndex)?'撤销审阅':'标为已审阅'),'primary')}</div>
  </div>`
}

// 同源 srcdoc 中只包含静态报告，宿主把外观令牌推给独立页面。
const report = `# 输入舱 · 交互报告
## 桌面迭代 / 07
- 审批卡在输入区域上方原位展开
- 上下文用量与当前会话同步
- 发送后保留模型和思考档位

## 检查清单
- [x] 浅色与深色
- [x] 两档动效
- [ ] 键盘焦点恢复`
function file(){
  return titlebar('文件预览',segment('raw',['预览','源码'],+raw),'WebView 扩展')+
    `<div class="filename row">${icon('file',15)} composer.md</div>${raw?`<pre class="scroll source">${report}</pre>`:'<iframe id="preview" title="WebView 扩展 · 交互报告" sandbox="allow-same-origin"></iframe>'}`
}
const reportState={checks:report.split('\n').slice(7).map(l=>l.includes('[x]')),open:true,y:0}
function syncFrame(){
  const frame=$('#preview')?.contentDocument?.documentElement
  if(!frame)return
  frame.style.cssText=root.style.cssText
  frame.dataset.crisp=String(crisp)
}
function mountPreview(){
  const frame=$('#preview')
  frame.onload=()=>{
    syncFrame()
    const doc=frame.contentDocument
    doc.querySelectorAll('input').forEach((input,i)=>{
      input.checked=reportState.checks[i]
    })
    const details=doc.querySelector('details')
    details.open=reportState.open
    doc.scrollingElement.scrollTop=reportState.y
  }
  frame.srcdoc=`<!doctype html><html lang="zh-CN"><meta charset="utf-8"><style>
    body{margin:0;padding:16px;color:var(--ink);font:14px/1.8 -apple-system,"PingFang SC",sans-serif}
    article{max-width:740px;margin:auto;background:var(--card);border-radius:18px;box-shadow:0 5px 18px #0001;overflow:hidden}
    svg{width:100%;display:block;background:linear-gradient(155deg,var(--tint),var(--card));color:var(--strong)}
    g{animation:wave 5s ease-in-out infinite alternate}
    @keyframes wave{to{transform:translateY(14px)}}
    [data-crisp=true] *{animation:none!important;transition:none!important}
    section{padding:20px}b,summary{color:var(--strong)}summary{cursor:pointer;font-weight:650}
    h1{font-size:22px;margin:6px 0 16px}ul{padding-left:20px}details{border-top:1px solid var(--line);padding:12px 0}
    input{accent-color:var(--accent)}label{display:block}
    </style><article><svg viewBox="0 0 600 220"><g fill="none" stroke="currentColor" stroke-width="1.6">
    ${Array.from({length:34},(_,i)=>`<path d="M-20 ${95+i*4} Q110 ${260-i*6} 260 ${102+i*4} T630 ${86+i*6}" opacity="${.28+i/50}"/>`).join('')}</g></svg>
    <section><b>桌面迭代 / 07</b><h1>输入舱 · 交互报告</h1><ul>${report.split('\n').slice(2,5).map(l=>`<li>${l.slice(2)}</li>`).join('')}</ul>
    <details open><summary>检查清单</summary>${report.split('\n').slice(7).map(l=>`<label><input type="checkbox"> ${l.slice(6)}</label>`).join('')}</details></section></article></html>`
}
function web(){
  return titlebar('Bot 网页',segment('bot',['Dot','Grok','Gemini'],['Dot','Grok','Gemini'].indexOf(bot)),'离线演示')+
   `<div class="webbody scroll"><div class="row filename">${icon('web',16)} ${bot} · 网页工作区</div>
    <div class="portal">${avatar('sparkle',34)}<h1>${bot}</h1><p>在指挥台继续来自 ${bot} 的会话</p>
    ${sessions.map((s,i)=>s.source===bot?btn('session:'+i,s.name+icon('jump'),'raised'):'').join('')}</div></div>`
}

const spring='cubic-bezier(.2,.89,.28,1.11)'
const presets=['#087f72','#2365e8','#a998ff','#7644dc','#db466e','#ec8023','#adca37','#50d7bc']
let dark=fluid, crisp=false, color=presets[fluid?2:0], hue=0,sat=0,val=0
const rgb=hex=>hex.slice(1).match(/../g).map(c=>parseInt(c,16))
const hex=channels=>'#'+channels.map(c=>Math.round(c).toString(16).padStart(2,'0')).join('')
const mix=(a,b,p)=>hex(rgb(a).map((c,i)=>c*(1-p)+rgb(b)[i]*p))
function luminance(c){
  return rgb(c).map(v=>v/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4).reduce((y,v,i)=>y+v*[.2126,.7152,.0722][i],0)
}
function fromHex(c){
  color=c
  const [r,g,b]=rgb(c).map(v=>v/255)
  val=Math.max(r,g,b)
  const d=val-Math.min(r,g,b)
  sat=val?d/val:0
  if(d)hue=(60*(val===r?(g-b)/d:val===g?2+(b-r)/d:4+(r-g)/d)+360)%360
  applyTheme()
}
function fromHSB(){
  color=hex([5,3,1].map(n=>{
    const k=(n+hue/60)%6
    return 255*val*(1-sat*Math.max(0,Math.min(k,4-k,1)))
  }))
  applyTheme()
}
function applyTheme(){
  const surface=(l,d,p)=>mix(dark?d:l,color,p)
  const tint=surface('#ffffff','#191d28',dark?.16:.105)
  let strong=color
  for(let i=1;i<=24;i++){
    const a=luminance(strong),b=luminance(tint)
    if((dark?(a+.05)/(b+.05):(b+.05)/(a+.05))>=5.2)break
    strong=mix(color,dark?'#ffffff':'#000000',i/24)
  }
  // 选取黑白中对比度更高的一侧，渐变只朝提升对比度的方向偏移。
  const darkText=luminance(color)>Math.sqrt(.0525)-.05
  const tokens={
    glint:darkText?'#ffffff22':'#0000000c',
    accent:color,on:darkText?'#000000':'#ffffff',strong,tint,
    bg:surface('#eef1f5','#0b0d14',.052),panel:surface('#f8f9fc','#151822',.026),
    well:surface('#e9edf2','#0e1018',.042),card:surface('#ffffff','#212530',.009),
    edge:surface('#ffffff','#494e5b',.095),ink:dark?'#f3f4fc':'#17202e',
    line:surface('#dfe4ea','#333847',.048),track:surface('#e3e8ee','#353a48',.065),
    muted:dark?'#b0b7ca':'#526174',violet:dark?'#c3a7ff':'#7950cb'
  }
  for(const [k,v] of Object.entries(tokens))root.style.setProperty('--'+k,v)
  root.dataset.dark=dark
  root.dataset.crisp=crisp
  if(crisp)document.getAnimations().forEach(a=>a.cancel())
  syncFrame()
  $('#sv').style.backgroundColor=`hsl(${hue} 100% 50%)`
  $('#sv i').style.left=sat*100+'%'
  $('#sv i').style.top=(1-val)*100+'%'
  $('#hue').value=hue
  $('#hex').value=color.toUpperCase()
  $('#hsb').textContent=`${Math.round(hue)}°　${Math.round(sat*100)}%　${Math.round(val*100)}%`
  for(const el of document.querySelectorAll('.swatch'))el.classList.toggle('chosen',el.dataset.do==='color:'+color)
}
function appearanceUI(){
  $('#style').innerHTML=`<div class="row"><h2>设置与外观</h2><span class="grow"></span>${ib('move','panel','移到另一侧')}${ib('style','x','关闭外观')}</div>
    <div class="row setting"><b>主题</b>${segment('theme',[icon('sun',14)+'浅色',icon('moon',14)+'深色'],+dark)}</div>
    <div class="row setting"><b>动效</b>${segment('motion',['灵动','简洁 · 0ms'],+crisp)}</div>
    <div class="row"><b>重点色</b><span class="grow"></span><small>HSB</small></div>
    <div class="swatches">${presets.map(c=>btn('color:'+c,`<i style="background:${c}"></i>`,'swatch',c)).join('')}</div>
    <div id="sv" aria-label="饱和度与明度"><i></i></div>
    <input type="range" aria-label="色相" max="360" id="hue">
    <div class="row"><input id="hex" maxlength="7" aria-label="Hex"><span class="grow"></span><small id="hsb"></small></div>`
  const sv=$('#sv')
  const setPoint=e=>{
    const r=sv.getBoundingClientRect()
    sat=Math.min(1,Math.max(0,(e.clientX-r.x)/r.width))
    val=1-Math.min(1,Math.max(0,(e.clientY-r.y)/r.height))
    fromHSB()
  }
  sv.onpointerdown=e=>{sv.setPointerCapture(e.pointerId);setPoint(e)}
  sv.onpointermove=e=>{if(sv.hasPointerCapture(e.pointerId))setPoint(e)}
  $('#hue').oninput=e=>{hue=+e.target.value;fromHSB()}
  $('#hex').oninput=e=>{if(/^#?[\da-f]{6}$/i.test(e.target.value))fromHex('#'+e.target.value.slice(-6).toLowerCase())}
  $('#hex').onblur=()=>$('#hex').value=color.toUpperCase()
}

let commandIndex=0
function commands(){
  const query=$('#query').value.toLowerCase()
  const items=[...Object.keys(views).map((k,i)=>['view:'+k,views[k],k,'⌘ '+(i+1)]),
    ...sessions.map((s,i)=>['session:'+i,s.name,'folder',s.source+' · '+s.runner]),
    ...plugins.filter(k=>k!==focusView).map(k=>['side:'+k,'并排打开 · '+views[k],k,'透镜']),
    ['style','设置与外观','settings',''],['lens','切换透镜','split',''],['new','新建会话','plus','']]
  const matches=items.filter(([,label,k,hint])=>(label+k+hint).toLowerCase().includes(query))
  commandIndex=0
  $('#results').innerHTML=matches.map(([action,label,k,hint],i)=>btn(action,icon(k)+label+'<span class="grow"></span><small>'+hint+'</small>',i?'':'active')).join('')||'<p>没有匹配的命令</p>'
}
function toggleCommand(){
  const p=$('#palette')
  p.hidden=!p.hidden
  if(p.hidden)return
  p.innerHTML=`<div class="row">${icon('search',20)}<input id="query" placeholder="搜索会话、插件或命令" aria-label="搜索命令"><kbd>Esc</kbd></div><div id="results"></div><small>↑ ↓ 选择　 ↵ 执行</small>`
  commands()
  $('#query').oninput=commands
  $('#query').focus()
}
function bottom(){
  const feed=$('.feed')
  if(feed)feed.scrollTop=feed.scrollHeight
}
function run(s,m,response){
  clearTimeout(s.timer)
  s.messages.push(m)
  s.typing='正在分析…'
  render()
  bottom()
  const reply={text:''}
  const stream=()=>{
    if(!reply.text){
      s.messages.push(reply)
      s.typing='正在生成…'
      if(s===session)render()
    }
    reply.text=response.slice(0,crisp?response.length:reply.text.length+2)
    if(s===session&&$('.feed')){
      $('.answer:last-of-type').textContent=reply.text
      bottom()
    }
    if(reply.text.length<response.length){
      s.timer=setTimeout(stream,36)
      return
    }
    s.typing=''
    if(s===session){render();bottom()}
    if(!s.gate&&s.queue.length)sendNow(s,s.queue.shift())
  }
  s.finish=stream
  if(crisp)stream()
  else s.timer=setTimeout(stream,900)
}
function sendNow(s,m){
  const text=m.text
  run(s,m,text.startsWith('/review')?'检查完成。建议覆盖审批拒绝后焦点回到草稿的场景。':text.startsWith('/compact')?'已将前几轮整理为摘要，保留当前待处理的审批。':text.startsWith('/diff')?'工作区有 2 个改动文件，已打开变更。':'收到。我会把这条补充加入「'+s.name+'」的下一轮检查。')
  if(text.startsWith('/diff'))go('diff',true)
}
function submit(){
  const s=session, text=s.draft.trim()
  if(!text&&!s.img){$('#draft').focus();return}
  const m={user:true,text,img:s.img}
  s.img=null
  s.draft=''
  if(s.mode==='排队'&&(s.gate||s.typing)){s.queue.push(m);render()}
  else sendNow(s,m)
}
function post(){
  const t=topics[topic],value=t.draft?.trim()
  if(!value){$('#msg').focus();return}
  const i=people.findIndex(([n])=>value.includes('@'+n))
  t.history.push([4,value],[Math.max(0,i),'收到，已加入本话题的检查清单。'])
  t.draft=''
  render()
  $('.groupfeed').scrollTop=$('.groupfeed').scrollHeight
}
function act(action){
  const [a,k]=action.split(':'),i=+k
  const t=topics[topic],s=session
  switch(a){
    case 'view':go(k);break
    case 'side':go(k,true);break
    case 'session':session=sessions[i];go('chat');if(session.messages.length)bottom();else $('.feed').scrollTop=$('.turns').offsetTop;break
    case 'new':
      session={name:'新会话 '+(sessions.length-3),source:'本机',runner:'codex',draft:'',queue:[],messages:[],level:'高',speed:'标准',model:'GPT-5.4',mode:'插话'}
      sessions.push(session);go('chat');$('#draft').focus();break
    case 'collapse':collapsed=!collapsed;chromeUI();break
    case 'lens':lensView=lensView?'':fluid?related[focusView]:focusView==='chat'?'usage':'chat';autoLens=true;render();break
    case 'auto':autoLens=true;lensView=related[focusView];render();break
    case 'swap':[lensView,focusView]=[focusView,lensView];autoLens=false;render();break
    case 'change':fileIndex=i;if([focusView,lensView].includes('diff'))render();else go('diff',true);break
    case 'review':reviewed.has(fileIndex)?reviewed.delete(fileIndex):reviewed.add(fileIndex);render();break
    case 'raw':raw=!!i;render();break
    case 'days':days=i?30:7;render();break
    case 'grouped':grouped=!!i;render();break
    case 'advance':tasks[i].state=(tasks[i].state+1)%3;render();break
    case 'bot':bot=['Dot','Grok','Gemini'][i];render();break
    case 'topic':topic=i;render();$('.groupfeed').scrollTop=0;break
    case 'vote':t.choice=t.options[i];render();break
    case 'mentionMenu':$('#mentions').hidden=!$('#mentions').hidden;break
    case 'mention':
      $('#mentions').hidden=true
      $('#msg').value=t.draft=($('#msg').value.replace(/@$/,'')+'@'+people[i][0]+' ')
      $('#msg').focus();break
    case 'post':post();break
    case 'approve':
      s.gate=''
      run(s,{user:true,text:({yes:'允许一次',no:'拒绝运行',main:'在主区打开',side:'在透镜中打开'})[k]},
        ({yes:'本地测试通过，审批卡和输入草稿可以独立更新。',no:'已取消测试，保留当前改动。',main:'已将预览位置设为主区。',side:'已将预览位置设为透镜。'})[k])
      if(['main','side'].includes(k))go('file',k==='side')
      break
    case 'send':submit();break
    case 'stop':clearTimeout(s.timer);s.typing='';s.messages.push({text:'已停止生成'});render();break
    case 'steer':sendNow(s,s.queue.splice(i,1)[0]);break
    case 'remove':s.queue.splice(i,1);render();break
    case 'jump':$('.feed').scrollTop=document.querySelectorAll('.turn')[i].offsetTop-18;break
    case 'bottom':bottom();break
    case 'commands':$('#slash').hidden=!$('#slash').hidden;break
    case 'slash':$('#draft').value=s.draft=k+' ';$('#slash').hidden=true;$('#draft').focus();break
    case 'attach':$('#photo').click();break
    case 'detach':s.img=null;render();break
    case 'workspace':$('#workspaces').hidden=!$('#workspaces').hidden;break
    case 'palette':toggleCommand();break
    case 'style':$('#style').hidden=!$('#style').hidden;break
    case 'move':$('#style').classList.toggle('left');break
    case 'theme':dark=!!i;applyTheme();break
    case 'motion':
      crisp=!!i;applyTheme()
      if(crisp)for(const item of sessions)if(item.typing){clearTimeout(item.timer);item.finish()}
      break
    case 'color':fromHex(k);break
  }
}
document.addEventListener('click',e=>{
  const b=e.target.closest('[data-do]')
  for(const id of ['palette','workspaces','mentions','slash']){
    const el=$('#'+id)
    if(el&&b?.dataset.do!==({mentions:"mentionMenu",slash:"commands"}[id]||id)&&(!el.contains(e.target)||b?.closest('#palette,#workspaces')))el.hidden=true
  }
  if(!b)return
  const slot=b.closest('.taskstack,.navlist,.lenskeys')
  const previous=slot?.querySelector('.active,.picked,.accent')?.getBoundingClientRect()
  const seg=b.closest('.segment')
  const before=seg?.querySelector('.selected')?.getBoundingClientRect()
  const action=b.dataset.do
  if(seg){
    seg.querySelector('.selected').classList.remove('selected')
    b.classList.add('selected')
    seg.style.setProperty('--i',action.split(':')[1])
  }
  act(action)
  if(previous&&!crisp){
    const current=$('.'+slot.className+' [data-do="'+action+'"]')
    if(current){
      const rect=current.getBoundingClientRect()
      current.animate([{translate:`${previous.x-rect.x}px ${previous.y-rect.y}px`},{translate:'0px 0px'}],{duration:350,easing:spring,pseudoElement:'::before'})
    }
  }
  if(seg&&!crisp&&!b.isConnected){
    const after=$('[data-do="'+action+'"]')
    if(after)after.parentNode.animate([{transform:`translateX(calc(var(--i) * 100% + ${before.x-after.getBoundingClientRect().x}px))`},{transform:'translateX(calc(var(--i) * 100%))'}],{duration:280,easing:spring,pseudoElement:'::before'})
  }
})
document.addEventListener('keydown',e=>{
  if(e.isComposing)return
  if(e.metaKey||e.ctrlKey){
    if(e.key.toLowerCase()==='k'){e.preventDefault();toggleCommand()}
    if(/^[1-7]$/.test(e.key)){e.preventDefault();$('#palette').hidden=true;go(Object.keys(views)[+e.key-1])}
    return
  }
  if(e.key==='Escape'){
    const popup=['palette','mentions','slash','workspaces','style'].map(x=>$('#'+x)).find(x=>x&&!x.hidden)
    if(popup)popup.hidden=true
    return
  }
  if(e.target.id==='query'){
    const options=document.querySelectorAll('#results button')
    if(!options.length)return
    if(e.key==='Enter')return options[commandIndex].click()
    if(['ArrowDown','ArrowUp'].includes(e.key)){
      e.preventDefault()
      options[commandIndex].classList.remove('active')
      commandIndex=(commandIndex+(e.key==='ArrowDown'?1:-1)+options.length)%options.length
      options[commandIndex].classList.add('active')
      options[commandIndex].scrollIntoView({block:'nearest'})
    }
  }
  if(e.key==='Enter'&&!e.shiftKey&&['draft','msg'].includes(e.target.id)){
    e.preventDefault();e.target.id==='msg'?post():submit()
  }
})
document.addEventListener('input',e=>{
  const {id,value}=e.target
  if(id==='draft'){session.draft=value;$('#slash').hidden=value!=='/'}
  if(id==='msg'){topics[topic].draft=value;$('#mentions').hidden=!value.endsWith('@')}
})
document.addEventListener('change',e=>{
  const el=e.target
  if(el.dataset.key){session[el.dataset.key]=el.value;render()}
  if(el.id==='photo'&&el.files[0]){
    const f=el.files[0]
    session.img={url:URL.createObjectURL(f),name:f.name};el.value='';render()
  }
})
document.addEventListener('pointermove',e=>{
  const svg=e.target.closest('#trend')
  if(!svg)return
  const r=svg.getBoundingClientRect()
  const i=Math.round((days-1)*(e.clientX-r.left)/r.width)
  const point=svg.querySelectorAll('.point')[i]
  svg.querySelector('.on').classList.remove('on')
  point.classList.add('on')
  $('#reading').textContent=point.dataset.reading
})
document.addEventListener('dragstart',e=>{
  const card=e.target.closest('article')
  if(card)e.dataTransfer.setData('application/x-task',card.dataset.task)
})
document.addEventListener('dragover',e=>{
  if(e.target.closest('[data-lane]'))e.preventDefault()
})
document.addEventListener('drop',e=>{
  const lane=e.target.closest('[data-lane]'),id=e.dataTransfer.getData('application/x-task')
  if(lane&&id){
    e.preventDefault()
    tasks[id].state=+lane.dataset.lane
    render()
  }
})
appearanceUI()
fromHex(color)
render()
