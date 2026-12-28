const variants = [
  ['逐级展开','先读摘要，停靠追踪，再展开细查。','cpt cpt cpt cpf c','用量环与双周期额度','逐文件展开补丁','最近文件与正文分层','动态摘要进入关系图','在线率优先'],
  ['一步直达','从任务入口直接打开完整工作区。','ct ct ct cf c','周期直达分析','从热区进入审阅','按文件直达阅读器','按成员聚焦画布','配对优先'],
  ['并肩工作','把连续操作留在会话旁，减少切页。','cp cp pt cp c','常驻监测明细','紧凑手风琴审阅','直接停靠阅读器','事件流与成员管理','设备操作列表'],
  ['内容优先','让数据、文档与协作关系占据主区。','ct pt cpt pf c','趋势主导分析','从目录到并排比对','从书签到沉浸阅读','群聊内全屏协作','连接路径与设备']
]
const plugins=['用量与额度','代码变更','文件预览','智能体群聊','手机远控']
const ids=['usage','diff','file','group','phone']
const names={c:'浮卡',p:'面板',t:'标签页',f:'原地全屏'}
const symbols={c:'stack',p:'split',t:'expand',f:'expand'}
const accents=['#111111','#0d9488','#2563eb','#6366f1','#d97706','#e11d48']
const modes=(i,j)=>variants[i][2].split(' ')[j]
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
function overview(){
  const tiles=variants.map(([name,desc],i)=>{
    const samples=[
      row(ring(68)+'<div><b>5 小时额度</b><h2>68% 可用</h2>'+small('16:30 重置')+'</div>')+bars(points),
      ['surface.rs','palette.rs','plugin.toml'].map((s,k)=>row(icon('file',14)+s+grow+'<em>+'+[84,36,18][k]+'</em>'+icon('jump',14),'line')).join(''),
      ['协作流程','消息与启动快照','多槽位 WebView'].map((s,k)=>row(s+grow+icon(k===0?'down':'right',14),'line')+(k?'':meter(82)+meter(57))).join(''),
      '<div class="samplemap">'+[0,1,2,3].map(avatar).join('')+'</div>'
    ]
    return btn('launch:'+i,`<div class="mini">${title(icon(ids[i])+plugins[i],icon(symbols[modes(i,i)[0]],15))}${samples[i]}</div>`+
      row(`<b>${letter(i)}</b><h2>${name}</h2>${grow}${icon('jump')}`)+small(desc),'tile')
  }).join('')
  return `<header>${logo}<b>Tether</b> / Studio ${grow}${controls()}</header><main class="overview">
    ${row('<div><small>STUDIO　/　DESKTOP　　01 — 04</small><h1>插件形态对比</h1></div>'+grow+small('离线演示　·　5 个插件　/　4 条路径'))}
    <div class="tiles">${tiles}</div>
    ${title('形态与去向',small('点击单元格试用　·　未列出的形态已裁剪'))}
    <div class="matrix"><table><thead><tr><th>插件入口</th>${variants.map(([s],i)=>`<th>${letter(i)}　${s}</th>`).join('')}</tr></thead><tbody>
    ${plugins.map((name,j)=>`<tr><th>${row(icon(ids[j])+name)}</th>${variants.map((vs,i)=>`<td>${btn('launch:'+i+':'+j,[...modes(i,j)].map(k=>names[k]).join(' › ')+small(vs[j+3]))}</td>`).join('')}</tr>`).join('')}
    </tbody></table></div>
    <details><summary>宿主能力与落地边界</summary>
    <p>沿用 v3 的 surfaces 白名单、ui.set_surface、ui.surface_changed 和 right_panel_width。让边缘拖动和按钮都按可用顺序跳级，末端显示去向或原因。仅面板起步时使用 action 入口。</p>
    <p>建议按入口增加 auto_dock = false、card_width 与 card_max_height，按可用窗口夹紧。群聊增加 view_local 专用的 fullscreen = "in_place"，扩展当前主视图，Esc 返回同话题。成员设置始终为独立面板入口。</p>
    <p>文件面板和标签页迁移同一受控 WebView，保留文档与阅读位置。其余视图使用声明式原语。手机只在系统浮卡内切页，配对和所有数据均为本地模拟。</p></details></main>`
}
const go=(mode,label=names[mode],cls='')=>btn('mode:'+mode,label+icon(mode==='c'?'left':symbols[mode],15),cls)
function shell(){
  const blocked=!state.settings&&!allowed.includes(m)
  const full=wide&&!blocked
  const variantsBar=seg('version',variants.map(([n],i)=>letter(i)+' '+n),v)
  const picker=row(plugins.map((n,i)=>btn('plugin:'+i,icon(ids[i])+n,p===i?'selected':'')).join(''),'seg')
  const toolbar=row(ib('home','home','全部方案')+variantsBar+grow+controls(),'toolbar')+
    row(picker+grow+row([...'cpt'].map(k=>btn('mode:'+k,icon(symbols[k],15)+names[k],m===k?'selected':allowed.includes(k)?'':'cut')).join('')+
    (allowed.includes('f')?go('f','原地全屏',m==='f'?'selected':''):''),'seg'),'toolbar')
  const rail=`<nav>${logo}${ib('chat','chat','会话',p!==3?'active':'')}${ib('plugin:3','group','群聊',p===3?'active':'')}${grow}${ib('plugin:4','phone','手机远控',p===4?'active':'')}${ib('home','home','方案总览')}</nav>`
  const host=`<aside><b>${p===3?'群聊':'工作区'}</b>${row(icon('folder')+'Tether','title')}
    ${['Tether 迭代','协作画布布局','重构会话输入舱','预览文件路由','插件协议 v3'].map((s,i)=>row(icon(i?'chat':'group',15)+s,i?'':'active')).join('')}
    ${grow}${row(icon('diff',15)+'main'+grow+small('本机'))}</aside>`
  const chat=`<article>${row('<b>Tether 迭代</b>'+tag('4 人')+grow+ids.slice(0,4).map((id,i)=>ib('plugin:'+i,id,plugins[i],i===p&&m?'active':'')).join(''),'head')}
    <div class="thread">${small('今天　14:32')}
    <div class="bubble">切换预览时，能保留当前阅读位置吗？</div>
    ${row(avatar(0)+'<b>规划者</b>'+small('14:33'))}
    <p>可以。先复用当前文档，再让面板和标签页共用阅读位置。请执行者检查切换逻辑。</p>
    ${row(avatar(1)+'<b>执行者</b>'+small('14:36'))}
    <p>已接入形态变化通知，正在检查窄窗下的文件目录。</p>
    ${btn('plugin:1',icon('diff')+'查看变更　6 个文件'+icon('right',14),'soft')}
    ${btn('read:0',icon('file')+'协作指南.md'+icon('right',14),'soft')}</div>
    <div class="composer">输入消息，@ 提及成员${row(icon('plus')+'Codex　·　高'+grow+icon('send'))}</div></article>`
  const next=allowed[allowed.indexOf(m)+1]
  const prev=allowed[allowed.indexOf(m)-1]
  let switcher=[...allowed].filter(k=>k!==m).map(k=>ib('mode:'+k,symbols[k],names[k])).join('')
  if(v===1&&wide) switcher=go('c','返回入口')
  if(v===2&&prev) switcher=go(prev,'收起')
  if(v===3&&next) switcher=(prev?ib('mode:'+prev,symbols[prev],names[prev]):'')+go(next)
  const head=row(icon(ids[p])+ '<b>'+ (p===3?(state.settings?'成员设置':'协作画布'):plugins[p])+'</b>'+grow+
      (state.settings&&p===3?btn('members','返回画布'):switcher)+ib('close','x','关闭（Esc）'),'head')
  const surface=!m?'':blocked?box(icon(symbols[m],26)+'<h2>此处不提供'+names[m]+'</h2><p>'+
    (p===4?'系统入口只在左下角展开，配对在浮卡内完成。':p===3&&m==='t'?'标签页会离开当前话题。'+(allowed.includes('f')?'在群聊内展开，退出后继续对话。':'将协作记录放在群聊旁。'):
      m==='c'?'直接打开面板，为目录和内容保留足够宽度。':m==='p'?'无需停靠，从摘要直接进入主区。':'留在会话旁完成查看和操作。')+
    '</p>'+go(m==='c'?'p':allowed.at(-1),'打开'+names[m==='c'?'p':allowed.at(-1)],'primary'),'boundary'):
    `<div class="surface ${m} ${ids[p]}">${head}<div class="content">${[usage,diff,files,group,phone][p]()}</div>
    ${next&&v===0?row(go(next,next==='p'?'停靠至右侧':'展开为'+names[next],'primary'),'foot'):''}</div>`
  return `${toolbar}<div class="desk v${v}">${rail}${host}${full?'':chat}${surface}</div>
    <footer>${tag(letter(v)+' · '+variants[v][0])}${variants[v][3+p]}${grow}${small(p===2&&['p','t'].includes(m)?'本地 WebView 模拟':'声明式 GPUI 模拟')}${small('Esc 返回　·　离线样例')}</footer>`
}
function usage(){
  const {period,page}=state
  const quotas=[['5 小时',68,'16:30'],['每周',42,'周五 08:00']]
  const limits=quotas.map(([s,n,t])=>title(s+'剩余',small(t+' 重置'))+row(meter(n)+'<b>'+n+'%</b>')).join('')
  const kpi=row(ring(68), 'center')+'<h2>5 小时可用额度</h2>'+small('Codex　·　16:30 重置')
  const trend=box(title('Token 消耗',seg('period',['7 天','14 天'],period))+'<h1>'+(period?'2.48':'1.36')+' M</h1>'+bars(period?points:points.slice(7))+row(small(period?'12/15':'12/22')+grow+small('12/28')))
  const sessions=['Tether 迭代','协作画布布局','预览文件路由','插件协议','上下文监测','设备配对']
  const list=box(title('近期会话',pager('page',page,2))+sessions.slice(page*3,page*3+3).map((s,i)=>row(icon('chat',15)+s+grow+[284,210,188,164,98,76][page*3+i]+' K','line')).join(''))
  if(card){
    if(v===1) return '<h1>68% 可用</h1>'+small('5 小时额度　·　16:30 重置')+[0,1].map(i=>btn('report:'+i,icon('board')+(i?'近 14 天':'近 7 天')+grow+(i?'2.48 M':'1.36 M')+icon('jump'),'line')).join('')
    if(v===2) return limits+go('p','常驻监测','primary')
    if(v===3) return trend+go('t','查看消耗构成','primary')
    return '<div class="centered">'+kpi+'</div>'+title('每周剩余 42%',small('周五重置'))+meter(42)
  }
  const cache=box(title('缓存命中率',tag('近 '+(period?14:7)+' 天'))+row(ring(period?79:86)+small('复用输入 Token 的比例')))
  return `<div class="analytics">${wide?'<h2>用量分析　/　Codex</h2>':''}${v===2?box(limits):''}${trend}${v!==2?box(limits):''}${wide?cache:''}${list}</div>`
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
  const split=state.split??Number(v===3)
  const tree=changes.map((f,i)=>{
    if(filter&&filter!==(i<4?1:2))return ''
    const line=btn('diff:'+i,icon('file',15)+f[0]+grow+stats(f)+icon(card&&v===1?'jump':i===d&&open?'down':'right',14),'line '+(i===d&&open?'active':''))
    return (v===3&&i!==1?small(f[3]):'')+line+(!wide&&open&&i===d?patch(f,false):'')
  }).join('')
  const top=title('main',stats(['',218,41]))+seg('filter',['全部 6','修改 4','新增 2'],filter)
  if(card&&v===0) return top+changes.map((f,i)=>filter&&filter!==(i<4?1:2)?'':btn('inspect:'+i,f[0]+grow+stats(f),'line')).join('')
  if(card&&v===1)return title('6 个文件',stats(['',218,41]))+changes.map((f,i)=>btn('inspect:'+i,f[0]+grow+stats(f)+icon('jump',15),'line')+meter(f[1])).join('')
  return `<div class="split"><div>${top}${tree}${v===3&&!wide?go('t','并排审阅','primary'):''}</div>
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
  const recent=docs.map(([n,size],i)=>btn('read:'+i,icon(i===1?'code':'file')+n+grow+small(size)+icon(card?'jump':'right',14),'line '+(file===i?'active':''))).join('')
  if(card)return (v===1?title('直接阅读',tag('标签页')):v===3?box(title('继续阅读',small('第 2 节'))+meter(62)+btn('read:0','协作指南.md'+icon('right'))):
    row(icon('folder',27)+'<div><b>'+(file<0?'还没有打开文件':docs[file][0])+'</b>'+small('从会话附件或最近记录中选择')+'</div>','empty'))+title('最近文件')+recent
  const doc=docs[file]
  const sourceView='<pre>'+(file===1?'{\n  '+doc.slice(3).join('\n  ')+'\n}':'# '+doc[2]+'\n\n'+doc[3]+'\n\n## '+doc[4]+'\n\n'+doc[5])+'</pre>'
  const page=(wide&&source)||file===1?sourceView:`<h1>${doc[2]}</h1><p>${doc[3]}</p><h2>${doc[4]}</h2><p>${doc[5]}</p><blockquote>提示　使用 Esc 返回上一形态。</blockquote>`
  const zoomer=row(btn('zoom:-10','−')+small(zoom+'%')+btn('zoom:10','＋'),'pager')
  return `<div class="split"><div>${wide?title('工作区文件')+recent:row(btn('choose',icon('folder')+doc[0]+icon('down',14))+grow+zoomer)+(state.choose?recent:'')}</div>
    <div>${wide?title(doc[0],zoomer):''}${wide&&file!==1?seg('source',['阅读','源文件'],source):''}
    <div class="paper" style="font-size:${zoom/100}em">${page}</div>
    ${!wide&&v!==0?go('t','展开阅读','primary'):''}</div></div>`
}
const members=['规划者','执行者','设计者','验收者']
const jobs=['协调预览改造','复用文件视图','检查工具栏','等待验收']
function group(){
  const {member,muted,settings}=state
  const roster=members.map((n,i)=>btn((settings?'mute:':'member:')+i,avatar(i)+n+grow+small(settings?(muted.includes(i)?'已静音':'接收提醒'):jobs[i])+icon(settings&&!muted.includes(i)?'check':'right',14),'line '+(!settings&&member===i?'active':''))).join('')
  if(settings)return title('成员提醒',tag('4 人'))+roster+small('点击成员切换本地提醒状态。')
  const detail=box(row(avatar(member)+'<b>'+members[member]+'</b>'+grow+tag(member===3?'待命':'运行中'))+ '<h2>'+jobs[member]+'</h2>'+small(['已将预览任务分派给执行者和设计者。','已接入形态变化通知，正在检查阅读位置。','已提交窄面板工具栏方案。','等待执行者交付预览实例。'][member]))
  const log=[1,2,0].map((i,k)=>btn('member:'+i,small('14:3'+(6-k))+avatar(i)+jobs[i]+grow+icon('right',14),'line')).join('')
  const map=`<div class="map"><svg viewBox="0 0 100 100" preserveAspectRatio="none"><path d="M50 17V36H23V52M50 36H77V52M23 52V67H50V84M77 52V67H50" fill="none" stroke="currentColor" stroke-width=".45" /></svg>
    ${members.map((n,i)=>btn('member:'+i,avatar(i)+n,'node n'+i+(member===i?' active':''))).join('')}</div>`
  const settingsButton=btn('members',icon('settings',15)+'成员设置','soft')
  if(card)return title('3 人运行中',tag('共 4 人'))+(v===1?roster:v===2?log:detail+log)+(v===0?'':go(allowed.at(-1),v===1?'聚焦所选成员':'跟踪协作','primary'))
  if(v===2)return settingsButton+detail+title('最近交接')+log+title('成员')+roster
  return title('Tether 迭代',settingsButton)+'<div class="canvas">'+map+'<div>'+detail+(wide?title('最近交接')+log:'')+'</div></div>'+(v===3&&!wide?go('f','在群聊中全屏','primary'):'')
}
function phone(){
  const {pair,code,devices}=state
  const n=devices.filter(Boolean).length
  const pairBtn=btn('pair:1',icon('qr')+'扫码配对新手机','primary')
  if(pair===1)return title('扫码配对',btn('pair:0','返回'))+`<div class="centered"><img width="156" height="156" src="demo${code}.svg" alt="离线演示二维码"><h2>${code?'362 815':'827 431'}</h2>${small('演示码，无法连接真实设备')}${btn('regen','重新生成')}</div>`+btn('pair:2','模拟手机扫码','primary')
  if(pair===2)return title('核对设备')+box(row(icon('phone')+'Pixel 10'+grow+tag('附近'))+'<h1>53 19</h1>'+small('确认手机显示相同数字后再同意远控。'))+row(btn('pair:0','拒绝','soft')+btn('accept','确认配对','primary'))
  const list=devices.map((on,i)=>row(icon('phone')+['iPhone 16','iPad mini','Pixel 10'][i]+grow+small(on?'在线':'已断开')+btn('device:'+i,on?'断开':'连接','soft'),'line')).join('')
  const status=title(n+' / '+devices.length+' 台在线',tag('中继可用'))
  return [box(status+meter(n/devices.length*100))+list+pairBtn,
    pairBtn+status+list,title('已配对设备',tag(n+' 在线'))+list+pairBtn,
    box(row(icon('chip')+'本机'+grow+icon('right')+grow+'中继'+grow+icon('right')+grow+icon('phone'))+status)+pairBtn+list][v]
}
function render(){
  document.documentElement.classList.toggle('dark',dark)
  document.documentElement.style.setProperty('--strong',!accent&&dark?'#eee':accents[accent])
  document.documentElement.style.setProperty('--contrast',!accent&&dark?'#111':'white')
  if(v===undefined){root.innerHTML=overview();return}
  allowed=modes(v,p)
  card=m==='c'
  wide=m==='t'||m==='f'
  if(p===2&&!card&&state.file<0&&allowed.includes(m))state.file=0
  root.innerHTML=shell()
}
function navigate(i,j,k){
  v=i;p=j;m=k??modes(i,j)[0]
  state.settings=false
  state.choose=false
  if(p!==4||m!=='c')state.pair=0
  history.replaceState(null,'','#'+letter(i)+'/'+ids[j]+'/'+(m||'closed'))
  render()
}
let returnMode
function act(action){
  const [a,b,c]=action.split(':')
  const i=Number(b)
  if(a==='home'){v=undefined;history.replaceState(null,'',location.pathname);window.scrollTo(0,0)}
  else if(a==='launch')return navigate(i,Number(c??i))
  else if(a==='version')return navigate(i,p,m||undefined)
  else if(a==='plugin')return navigate(v,i)
  else if(a==='chat')return navigate(v,0,'')
  else if(a==='mode')return navigate(v,p,b)
  else if(a==='close'||a==='esc'){
    if(state.settings)return navigate(v,p,returnMode)
    if(p===4&&state.pair)state.pair--
    else return navigate(v,p,a==='esc'&&allowed.indexOf(m)>0?allowed[allowed.indexOf(m)-1]:'')
  }
  else if(a==='theme')dark=!dark
  else if(a==='accent')accent=i
  else if(a==='read'){state.file=i;state.source=0;return navigate(v,2,p===2&&wide?'t':modes(v,2).includes('p')?'p':'t')}
  else if(a==='choose')state.choose=!state.choose
  else if(a==='zoom')state.zoom=Math.max(80,Math.min(160,state.zoom+i))
  else if(a==='report'){state.period=i;return navigate(v,0,'t')}
  else if(a==='filter'){state.filter=i;state.diff=i===2?4:0;state.open=true}
  else if(a==='inspect'){state.diff=i;state.open=true;return navigate(v,p,allowed[1])}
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
