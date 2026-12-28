const variants=[
 ['留白刊物','衬线标题、细分隔与大幅留白'],
 ['精密仪表','双环刻度、网格与等宽读数'],
 ['柔光浮岛','柔和色阶、圆角与分层卡片'],
 ['紧凑工作台','窄行距、对齐列与高密度列表']
]
const pathsByPlugin=['cpt','cpt','cpt','cpf','c']
const plugins=['用量与额度','代码变更','文件预览','智能体群聊','手机远控']
const ids=['usage','diff','file','group','phone']
const names={c:'浮卡',p:'面板',t:'标签页',f:'原地全屏'}
const symbols={c:'stack',p:'split',t:'expand',f:'expand'}
const accents=['#111111','#0d9488','#2563eb','#6366f1','#d97706','#e11d48']
const letter=i=>'ABCD'[i]
const btn=(action,body,cls='',hint='')=>`<button data-do="${action}" class="${cls}" ${hint?`title="${hint}" aria-label="${hint}"`:''}>${body}</button>`
const ib=(a,k,h,c='')=>btn(a,icon(k),c,h)
const row=(s,c='')=>`<div class="row ${c}">${s}</div>`
const grow='<span class="grow"></span>'
const small=s=>`<small>${s}</small>`
const tag=s=>`<span class="tag">${s}</span>`
const box=(s,c='')=>`<section class="box ${c}">${s}</section>`
const title=(s,r='')=>row(`<strong>${s}</strong>${grow}${r}`,'title')
const seg=(a,labels,selected)=>row(labels.map((s,i)=>btn(a+':'+i,s,i===selected?'selected':'')).join(''),'seg')
const bars=(points,peak=points.indexOf(Math.max(...points)))=>`<div class="bars">${points.map((v,i)=>`<i style="height:${v}%" class="${i===peak?'peak':''}"></i>`).join('')}</div>`
const meter=n=>`<div class="meter"><i style="width:${n}%"></i></div>`
const ring=n=>`<div class="ring" style="--amount:${n}%"><b>${n}%</b></div>`
const avatar=i=>`<span class="avatar a${i}">${icon(['sparkle','code','layers','check'][i],17)}</span>`
const points=[32,54,41,67,53,38,59,81,75,61,45,89,68,52]
let v,p,m,allowed,card,wide,dark=false,accent=0
const state={period:0,page:0,filter:0,diff:0,open:true,split:null,file:-1,zoom:100,source:0,member:0,settings:false,muted:[],pair:0,code:0,devices:[true,false]}
const root=document.querySelector('#studio')
function controls(){
  return row(accents.map((a,i)=>btn('accent:'+i,accent===i?icon('check',12):'','dot d'+i,['墨黑','翡翠青','钴海蓝','鸢尾紫','赤陶琥珀','珊瑚玫瑰'][i])).join('')+ib('theme',dark?'sun':'moon',dark?'亮色主题':'暗色主题'),'colors')
}
const roles=[
 ['双周期余额和重置时间','近 7 / 14 天趋势与会话排行','缓存命中率和消耗构成'],
 ['文件与增删行数','筛选、逐项展开补丁','目录与统一 / 并排 Diff'],
 ['最近文件与空态引导','单页阅读与缩放','目录、正文与源文件'],
 ['当前分工与成员状态','关系图与成员提醒','话题内全屏画布与交接记录'],
 ['设备状态、连接和扫码配对','—','—']
]
const spark=data=>`<svg class="spark" viewBox="0 0 260 100" preserveAspectRatio="none"><polyline points="${data.map((n,i)=>i*260/(data.length-1)+','+(100-n)).join(' ')}" fill="none" stroke="currentColor" stroke-width="2" vector-effect="non-scaling-stroke"/></svg>`
function balance(i){
  const quotas=[['5 小时',68,'16:30'],['每周',42,'周五 08:00']]
  if(i===0)return '<div class="folio">'+small('CODEX　 /　5 小时可用额度')+'<h1>68%</h1>'+row('16:30 重置'+grow+spark(points))+title('每周剩余 42%',small('周五重置'))+'</div>'
  if(i===1)return title('CODEX',small('QUOTA / 02'))+row(quotas.map(([s,n,t])=>'<div>'+ring(n)+'<b>'+s+'</b>'+small(t+' 重置')+'</div>').join(''),'gauges')
  if(i===2)return quotas.map(([s,n,t])=>row(ring(n)+'<div><b>'+s+'可用额度</b>'+small(t+' 重置')+'</div>','cloud')).join('')
  return title('Codex',small('剩余 / 重置'))+quotas.map(([s,n,t])=>row(s+grow+'<b>'+n+'%</b>'+small(t),'line')+meter(n)).join('')
}
function overview(){
  const tiles=variants.map(([name,desc],i)=>btn('launch:'+i+':0',
    `<div class="v${i}"><div class="mini">${balance(i)}</div></div>`+
    row(`<b>${letter(i)}</b><h2>${name}</h2>${grow}${icon('jump')}`)+small(desc),'tile')).join('')
  return `<header>${logo}<b>Tether</b> / Studio ${grow}${controls()}</header><main class="overview">
    ${row('<div><small>STUDIO　/　DESKTOP　　01 — 04</small><h1>同一套插件，四种风格</h1></div>'+grow+small('同一份额度数据　·　点击样稿开始对比'))}
    <div class="tiles">${tiles}</div>
    ${title('各形态展示什么',small('四版共用同一套交互　·　点选内容可预览'))}
    <div class="matrix"><table><thead><tr><th>插件入口</th><th>悬浮卡片</th><th>右侧面板</th><th>标签页 / 原地全屏</th></tr></thead><tbody>
    ${plugins.map((name,j)=>`<tr><th>${row(icon(ids[j])+name)}</th>${roles[j].map((s,k)=>`<td>${pathsByPlugin[j][k]?btn('launch:0:'+j+':'+pathsByPlugin[j][k],s):small(s)}</td>`).join('')}</tr>`).join('')}
    </tbody></table></div>
    <details><summary>宿主能力与落地边界</summary>
    <p>沿用 v3 surfaces、ui.set_surface 和 ui.surface_changed。复用底部物理拉手和面板左缘拖拽，按 surfaces 顺序自动跳级。手机远控仅系统浮卡，隐藏拉手。</p>
    <p>点击入口图标开关插件。下拉浮卡、上拉面板或双击拉手切换。拖动面板左缘调宽，双击复原。拉过上限 64 px 后松手展开。Esc 或 × 退出全屏，浮卡和面板也可点击外部关闭。</p>
    <p>建议群聊扩展当前主视图并保留话题，成员设置仍为独立面板。文件面板与标签页共用本地 WebView，其余使用声明式 GPUI。评测器、数据和配对均为离线模拟。</p></details></main>`
}
const widths={}
function shell(){
  const variantsBar=seg('version',variants.map(([n],i)=>letter(i)+' '+n),v)
  const picker=row(plugins.map((n,i)=>btn('plugin:'+i,icon(ids[i])+n,p===i?'selected':'')).join(''),'seg')
  const preview=[...allowed].map(k=>
    btn('mode:'+k,icon(symbols[k],15)+names[k],m===k&&!state.settings?'selected':'')).join('')
  const toolbar=`<div class="review">${row(ib('home','home','全部方案')+'<b>原型评测器</b>'+variantsBar+grow+controls(),'toolbar')}
    ${row(picker+grow+small('形态预览')+row(preview,'seg'),'toolbar')}
    </div>`
  const rail=`<nav>${logo}${ib('chat','chat','会话',p!==3?'active':'')}${ib('toggle:3','group','群聊',p===3&&m?'active':'')}${grow}${ib('toggle:4','phone','手机远控',p===4&&m?'active':'')}</nav>`
  const host=`<aside><b>${p===3?'群聊':'工作区'}</b>${row(icon('folder')+'Tether','title')}
    ${['Tether 迭代','协作画布布局','重构会话输入舱','预览文件路由','插件协议 v3'].map((s,i)=>row(icon(i?'chat':'group',15)+s,i?'':'active')).join('')}
    ${grow}${row(icon('diff',15)+'main'+grow+small('本机'))}</aside>`
  const chat=`<article>${row('<b>Tether 迭代</b>'+tag('4 人')+grow+ids.slice(0,4).map((id,i)=>ib('toggle:'+i,id,plugins[i],i===p&&m?'active':'')).join(''),'head')}
    <div class="thread">${small('今天　14:32')}
    <div class="bubble">切换预览时，能保留当前阅读位置吗？</div>
    ${row(avatar(0)+'<b>规划者</b>'+small('14:33'))}
    <p>可以。先复用当前文档，再让面板和标签页共用阅读位置。请执行者检查切换逻辑。</p>
    ${row(avatar(1)+'<b>执行者</b>'+small('14:36'))}
    <p>已接入形态变化通知，正在检查窄窗下的文件目录。</p>
    ${btn('plugin:1',icon('diff')+'查看变更　6 个文件'+icon('right',14),'soft')}
    ${btn('read:0',icon('file')+'协作指南.md'+icon('right',14),'soft')}</div>
    <div class="composer">输入消息，@ 提及成员${row(icon('plus')+'Codex　·　高'+grow+icon('send'))}</div></article>`
  const label=p===3?(state.settings?'成员设置':'协作画布'):plugins[p]
  const close=ib('close','x',m==='t'?'关闭标签页（Esc）':'关闭（Esc）')
  const marker=[small('0'+(p+1)+'　/'),small('SYS · 0'+(p+1)),icon(ids[p],21),icon(ids[p],15)][v]
  const head=m==='t'?row(small('指挥台')+row(icon(ids[p])+'<b>'+label+'</b>'+close,'tab'),'head tabstrip'):
    row(marker+'<b>'+label+'</b>'+grow+close,'head')
  const target=!state.settings&&(card?allowed[1]:m==='p'?'c':'')
  const grip=target?`<div class="grip" data-target="${target}" title="向${card?'下':'上'}拖动或双击切换至${names[target]}"></div>`:''
  const promote=state.settings?'':allowed[2]||''
  const edge=m==='p'?`<div class="edge" data-target="${promote}" title="拖动调宽，双击复原${promote?'，继续向左拖动可进入'+names[promote]:''}"></div>`:''
  const surface=m?`<div class="surface ${m} ${ids[p]}">${head}${edge}<div class="content">${[usage,diff,files,group,phone][p]()}</div>${grip}</div>`:''
  return `${toolbar}<div class="desk v${v}">${rail}${host}${wide?'':chat}${surface}</div>
    <footer>${tag(letter(v)+' · '+variants[v][0])}${state.settings?'成员设置':m?roles[p][allowed.indexOf(m)]:'点击入口打开插件'}${grow}${small(p===2&&['p','t'].includes(m)?'本地 WebView 模拟':'声明式 GPUI 模拟')}${small('离线样例')}</footer>`
}
function usage(){
  if(card)return balance(v)
  const {period,page}=state
  const data=period?points:points.slice(7)
  const chart=[spark(data),bars(data),bars(data),spark(data)][v]
  const trend=box(title('Token 消耗',seg('period',['7 天','14 天'],period))+'<h1>'+(period?'2.48':'1.36')+' M</h1>'+chart+row(small(period?'12/15':'12/22')+grow+small('12/28')),'trend')
  const sessions=['Tether 迭代','协作画布布局','预览文件路由','插件协议','上下文监测','设备配对']
  const list=box(title('近期会话',pager('page',page,2))+sessions.slice(page*3,page*3+3).map((s,i)=>row(small('0'+(page*3+i+1))+s+grow+[284,210,188,164,98,76][page*3+i]+' K','line')).join(''),'ranking')
  const cache=box(title('缓存命中率',tag('近 '+(period?14:7)+' 天'))+row(ring(period?79:86)+small('复用输入 Token 的比例')))
  const mix=box(title('消耗构成')+['输入','缓存读取','输出'].map((n,i)=>row(n+meter([58,27,15][i])+[58,27,15][i]+'%','line')).join(''))
  return `<div class="analytics">${wide?'<h2>用量分析　/　Codex</h2>':''}${trend}${list}${wide?cache+mix:''}</div>`
}
const pager=(a,i,n)=>row(ib(a+':'+((i+n-1)%n),'left','上一页')+small((i+1)+' / '+n)+ib(a+':'+((i+1)%n),'right','下一页'),'pager')
const changes=[
 ['surface.rs',84,19,'src/ui','let mode = Mode::Card;','let mode = entry.preferred();'],
 ['palette.rs',36,12,'src/ui','let width = 340;','let width = entry.card_width;'],
 ['plugin.toml',18,2,'plugins','mode = "popover"','mode = "action"'],
 ['preview.js',26,8,'web','open(path)','restore(path, offset)'],
 ['surface_test.rs',42,0,'tests','','assert_eq!(mode, Mode::Tab);'],
 ['guide.md',12,0,'docs','','## 形态与槽位']
]
const stats=([,a,b])=>`<em>+${a}</em><span class="del">−${b}</span>`
function diff(){
  const {filter,diff:d,open}=state
  const split=state.split??0
  const tree=changes.map((f,i)=>{
    if(!card&&filter&&filter!==(i<4?1:2))return ''
    const mark=[small('0'+(i+1)),tag(i<4?'M':'A'),icon('file'),small(f[3])][v]
    const line=btn((card?'inspect:':'diff:')+i,mark+f[0]+grow+stats(f)+(!wide&&!card?icon(i===d&&open?'down':'right',14):''),'line '+(!card&&i===d&&open?'active':''))
    return line+(card&&v===1?meter(f[1]):'')+(!wide&&!card&&open&&i===d?patch(f,false):'')
  }).join('')
  const top=title('main　·　6 个文件',stats(['',218,41]))
  if(card)return top+tree
  return `<div class="split"><div>${top}${seg('filter',['全部 6','修改 4','新增 2'],filter)}${tree}</div>
  ${wide?'<div>'+title(changes[d][0],seg('split',['统一','并排'],split))+patch(changes[d],split)+small(changes[d][3]+' / '+changes[d][0])+'</div>':''}</div>`
}
function patch(f,split){
  const [prefix,suffix]=[
    [['fn present(entry: Entry) {','    let id = entry.id();'],['    show(id, mode);','}']],
    [['fn layout(entry: Entry) {'],['    resize(width);','}']],
    [['[[entries.header_actions]]','id = "preview"'],['surfaces = ["panel", "tab"]']],
    [['function preview(path) {','  const offset = positions[path]'],['}']],
    [[],['assert!(visible);']],
    [[],['按入口声明可用形态。']]
  ][changes.indexOf(f)]
  const line=(n,t,kind='')=>`<div class="${kind}"><span>${n}</span>${t}</div>`
  const renderSide=(left,right)=>{
    let n=f[4]?38:1
    return '<div>'+prefix.map(t=>line(n++,t)).join('')+
      (left&&f[4]?line(n,f[4],'minus'):'')+(right?line(n,f[5],'plus'):'')+
      suffix.map(t=>line(++n,t)).join('')+'</div>'
  }
  return '<div class="patch"><code>@@　'+f[3]+'/'+f[0]+'　·　节选</code>'+
    (split?'<div class="pair">'+renderSide(true,false)+renderSide(false,true)+'</div>':renderSide(true,true))+'</div>'
}
const docs=[
 ['协作指南.md','8 KB','协作指南','插件在同一工作区中共享业务焦点。收到变更通知后，先恢复文档位置，再更新工具栏。','切换视图','在会话旁阅读文档。需要比对细节时，展开标签页，目录和阅读位置会一起保留。'],
 ['tokens.json','2 KB','调色板','"canvas": "#efefef",','"island": "#ffffff",','"accent": "#111111"'],
 ['发布记录.md','12 KB','十二月更新','本次更新聚焦工作区与多窗口体验。','文件预览','新增最近阅读记录。窄面板保留缩放和切换文档入口。']
]
function files(){
  const {file,zoom,source}=state
  const recent=docs.map(([n,size],i)=>btn('read:'+i,(v===0?small('0'+(i+1)):v===1?tag(i===1?'JS':'MD'):icon(i===1?'code':'file'))+n+grow+small(size)+icon(card?'jump':'right',14),'line '+(file===i?'active':''))).join('')
  if(card)return row(icon('folder',27)+'<div><b>'+(file<0?'还没有打开文件':docs[file][0])+'</b>'+small('可从会话附件或最近记录中选择')+'</div>','empty')+title('最近文件')+recent
  const doc=docs[file]
  const sourceView='<pre>'+(file===1?'{\n  '+doc.slice(3).join('\n  ')+'\n}':'# '+doc[2]+'\n\n'+doc[3]+'\n\n## '+doc[4]+'\n\n'+doc[5])+'</pre>'
  const page=(wide&&source)||file===1?sourceView:`<h1>${doc[2]}</h1><p>${doc[3]}</p><h2>${doc[4]}</h2><p>${doc[5]}</p><blockquote>提示　切换查看方式会保留选中的文件。</blockquote>`
  const zoomer=row(btn('zoom:-10','−')+small(zoom+'%')+btn('zoom:10','＋'),'pager')
  return `<div class="split"><div>${wide?title('工作区文件')+recent:row(btn('choose',icon('folder')+doc[0]+icon('down',14))+grow+zoomer)+(state.choose?recent:'')}</div>
    <div>${wide?title(doc[0],zoomer):''}${wide&&file!==1?seg('source',['阅读','源文件'],source):''}
    <div class="paper" style="font-size:${zoom/100}em">${page}</div>
    </div></div>`
}
const members=['规划者','执行者','设计者','验收者']
const jobs=['协调预览改造','复用文件视图','检查工具栏','等待验收']
function group(){
  const {member,muted,settings}=state
  const roster=members.map((n,i)=>btn((settings?'mute:':'member:')+i,(v===0?small('0'+(i+1)):v===1?tag(i===3?'IDLE':'RUN'):avatar(i))+n+grow+small(settings?(muted.includes(i)?'已静音':'接收提醒'):jobs[i])+icon(settings&&!muted.includes(i)?'check':'right',14),'line '+(!settings&&member===i?'active':''))).join('')
  if(settings)return title('成员提醒',tag('4 人'))+roster+small('点击成员切换本地提醒状态。')
  const detail=box(row(avatar(member)+'<b>'+members[member]+'</b>'+grow+tag(member===3?'待命':'运行中'))+ '<h2>'+jobs[member]+'</h2>'+small(['已将预览任务分派给执行者和设计者。','已接入形态变化通知，正在检查阅读位置。','已提交窄面板工具栏方案。','等待执行者交付预览实例。'][member]))
  const log=[1,2,0].map((i,k)=>btn('member:'+i,small('14:3'+(6-k))+avatar(i)+jobs[i]+grow+icon('right',14),'line')).join('')
  const map=`<div class="map"><svg viewBox="0 0 100 100" preserveAspectRatio="none"><path d="M50 17V36H23V52M50 36H77V52M23 52V67H50V84M77 52V67H50" fill="none" stroke="currentColor" stroke-width=".45" /></svg>
    ${members.map((n,i)=>btn('member:'+i,avatar(i)+n,'node n'+i+(member===i?' active':''))).join('')}</div>`
  const settingsButton=btn('members',icon('settings',15)+'成员设置','soft')
  if(card)return title('3 人运行中',tag('共 4 人'))+roster+detail
  return title('Tether 迭代',settingsButton)+'<div class="canvas">'+map+'<div>'+detail+(wide?title('最近交接')+log:'')+'</div></div>'
}
function phone(){
  const {pair,code,devices}=state
  const n=devices.filter(Boolean).length
  const pairBtn=btn('pair:1',icon('qr')+'扫码配对新手机','primary')
  if(pair===1)return title('扫码配对',btn('pair:0','返回'))+`<div class="centered"><img width="156" height="156" src="demo${code}.svg" alt="离线演示二维码"><h2>${code?'362 815':'827 431'}</h2>${small('演示码，无法连接真实设备')}${btn('regen','重新生成')}</div>`+btn('pair:2','模拟手机扫码','primary')
  if(pair===2)return title('核对设备')+box(row(icon('phone')+'Pixel 10'+grow+tag('附近'))+'<h1>53 19</h1>'+small('确认手机显示相同数字后再同意远控。'))+row(btn('pair:0','拒绝','soft')+btn('accept','确认配对','primary'))
  const list=devices.map((on,i)=>row(icon('phone')+['iPhone 16','iPad mini','Pixel 10'][i]+grow+small(on?'在线':'已断开')+btn('device:'+i,on?'断开':'连接','soft'),'line')).join('')
  const status=title(n+' / '+devices.length+' 台在线',tag('中继可用'))
  return (v===1?row(ring(Math.round(n/devices.length*100))+status,'connection'):v===2?box(status+meter(n/devices.length*100)):status)+list+pairBtn
}
function render(){
  document.documentElement.classList.toggle('dark',dark)
  document.documentElement.style.setProperty('--strong',!accent&&dark?'#eee':accents[accent])
  document.documentElement.style.setProperty('--contrast',!accent&&dark?'#111':'white')
  if(v===undefined){root.innerHTML=overview();return}
  allowed=pathsByPlugin[p]
  card=m==='c'
  wide=m==='t'||m==='f'
  if(p===2&&!card&&state.file<0&&allowed.includes(m))state.file=0
  root.innerHTML=shell()
  if(m==='p'&&widths[state.settings?'members':p])root.querySelector('.p').style.width=widths[state.settings?'members':p]+'px'
}
function navigate(i,j,k){
  const path=pathsByPlugin[j]
  v=i;p=j;m=k===''||path.includes(k)?k:path[0]
  state.settings=false
  state.choose=false
  if(p!==4||m!=='c')state.pair=0
  history.replaceState(null,'','#'+letter(i)+'/'+ids[j]+'/'+(m||'closed'))
  render()
}
let returnMode
function act(action){
  const [a,b,c,k]=action.split(':')
  const i=Number(b)
  if(a==='home'){v=undefined;history.replaceState(null,'',location.pathname);window.scrollTo(0,0)}
  else if(a==='launch')return navigate(i,Number(c),k)
  else if(a==='version'){v=i;history.replaceState(null,'','#'+letter(i)+'/'+ids[p]+'/'+(m||'closed'))}
  else if(a==='toggle')return navigate(v,i,p===i&&m?'':undefined)
  else if(a==='plugin')return navigate(v,i)
  else if(a==='chat')return navigate(v,0,'')
  else if(a==='mode')return navigate(v,p,b)
  else if(a==='close'||a==='esc'){
    if(state.settings)return navigate(v,p,returnMode)
    return navigate(v,p,wide?allowed[allowed.indexOf(m)-1]:'')
  }
  else if(a==='theme')dark=!dark
  else if(a==='accent')accent=i
  else if(a==='read'){state.file=i;state.source=0;return navigate(v,2,p===2&&wide?'t':'p')}
  else if(a==='choose')state.choose=!state.choose
  else if(a==='zoom')state.zoom=Math.max(80,Math.min(160,state.zoom+i))

  else if(a==='filter'){state.filter=i;state.diff=i===2?4:0;state.open=true}
  else if(a==='inspect'){state.filter=0;state.diff=i;state.open=true;return navigate(v,p,allowed[1])}
  else if(a==='diff'){state.open=wide||state.diff!==i||!state.open;state.diff=i}
  else if(a==='members'){
    if(state.settings)return navigate(v,p,returnMode)
    returnMode=m;state.settings=true;m='p'
  }
  else if(a==='mute')state.muted=state.muted.includes(i)?state.muted.filter(x=>x!==i):[...state.muted,i]
  else if(a==='device')state.devices[i]=!state.devices[i]
  else if(a==='regen')state.code=1-state.code
  else if(a==='accept'){state.devices[2]=true;state.pair=0}
  else state[a]=i
  render()
}
root.onclick=e=>{
  const action=e.target.closest('button')?.dataset.do
  if(!action&&m&&!wide&&e.target.closest('.desk')&&!e.target.closest('.surface'))return act('close')
  if(action){
    const content=root.querySelector('.content')
    const offset=content?.scrollTop
    const keep=action.match(/^(theme|accent|member|device|mute|zoom|page|period|split|diff|filter)/)
    act(action)
    const target=root.querySelector('.content')
    if(target&&offset&&(keep||(p===2&&action.startsWith('mode:'))))target.scrollTop=offset
  }
}
document.onkeydown=e=>{
  if(e.key==='Escape'&&v!==undefined)act(m?'esc':'home')
}
const [version,plugin,mode]=location.hash.slice(1).split('/')
if(version.length===1&&'ABCD'.includes(version)&&ids.includes(plugin))navigate('ABCD'.indexOf(version),ids.indexOf(plugin),mode==='closed'?'':Object.hasOwn(names,mode)?mode:undefined)
else render()

// 同步桌面 ShellDrag 的触发距离与越界阻尼。
root.onpointerdown=e=>{
  const handle=e.target.closest('.grip,.edge')
  if(!handle||e.button!==0)return
  const surface=handle.parentElement
  const vertical=handle.classList.contains('grip')
  const target=handle.dataset.target
  const start=surface.offsetWidth
  const limit=Math.floor(parseFloat(getComputedStyle(surface).maxWidth))
  const rubber=d=>28*d/(d+60)
  let armed=false,width=start
  handle.setPointerCapture(e.pointerId)
  handle.onpointermove=move=>{
    const distance=(move.clientY-e.clientY)*(card?1:-1)
    const raw=start+e.clientX-move.clientX
    if(vertical){
      armed=distance>=56
      const pull=distance<=56?Math.max(0,distance):56+rubber(distance-56)
      surface.style.setProperty('--pull',(card?pull:-pull)+'px')
    }else{
      armed=!!target&&raw>=limit+64
      width=Math.max(260,Math.min(limit,raw))
      surface.style.width=(width+(target&&raw>limit?rubber(raw-limit):0))+'px'
      surface.classList.toggle('stretch',!!target&&raw>limit)
    }
    handle.classList.toggle('armed',armed)
    handle.dataset.hint=armed?'松手进入'+names[target]:vertical?(card?'向下拉动':'向上拉动'):width+' px'
  }
  handle.onpointerup=handle.onpointercancel=up=>{
    const cancelled=up.type==='pointercancel'
    if(!cancelled)handle.onpointermove(up)
    handle.onpointermove=null
    handle.classList.remove('armed')
    handle.removeAttribute('data-hint')
    surface.classList.remove('stretch')
    surface.style.removeProperty('--pull')
    if(!cancelled&&armed)return act('mode:'+target)
    if(!vertical){
      if(!cancelled&&width!==start)widths[state.settings?'members':p]=width
      surface.style.width=widths[state.settings?'members':p]?widths[state.settings?'members':p]+'px':''
    }
  }
}
root.ondblclick=e=>{
  if(e.target.matches('.grip'))act('mode:'+e.target.dataset.target)
  if(e.target.matches('.edge')){
    delete widths[state.settings?'members':p]
    e.target.parentElement.style.width=''
  }
}
