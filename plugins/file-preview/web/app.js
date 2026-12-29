"use strict";

const bridge=window.tether, aside=$("aside"), nav=$("nav"), search=$("#search");
const find=$("#find"), query=$("#find input"), tabs=$("#tabs");
let lastStateSeq=0, lastLayoutSeq=0, lastWorkspaceSeq=0;
let state={}, doc, toastTimer, treeTimer, request=0;
const pending=new Map();
let draftTimer, draft, editor, dirty=false, panel=false;
let editSeq=0, previewId=0, parsedDraft=null;
const saves=new Map(), edits=new Map();

const fileKey=(scope,path)=>scope+"\0"+path;

function size(n) {
  return n<1024 ? n+" B" : n<1048576 ? (n/1024).toFixed(1)+" KiB" : (n/1048576).toFixed(1)+" MiB";
}
function notice(text) {
  clearTimeout(toastTimer);
  $("#notice").textContent=text;
  $("#notice").hidden=false;
  toastTimer=setTimeout(()=>$("#notice").hidden=true,3500);
}
// 控制字符在 JSON 中最多膨胀六倍，超出常规帧预算时改传 UTF-8 的 Base64。
function wire(entry) {
  if(!entry.content || entry.content.length<240000 || JSON.stringify(entry).length<1100000) return entry;
  const bytes=new TextEncoder().encode(entry.content);
  let text="";
  for(let i=0;i<bytes.length;i+=16384) text+=String.fromCharCode(...bytes.subarray(i,i+16384));
  return {...entry,content:undefined,content64:btoa(text)};
}
function send(type,params={}) {
  return bridge.postMessage({type,scope:state.scope,path:doc?.path,...wire(params)}).catch(e=>notice(e.message));
}

const split=$("#split"), switcher=$("#switcher"), menu=$("#menu"), actions=$("#actions");
const backdrop=$(".fp-tree-backdrop");
let treeWidth, treeOpen, wrapLines=true;
initSidebar();
labelIcon($("#tree"),"panel-left","产出 / 变更 / 文件");
$("#expand").onclick=()=>{flush();send("slot",{slot:panel?"command_tab":"right_panel"});};
labelIcon($("#collapse"),"panel-left","收起目录");
labelIcon($("#hidden"),"eye","显示隐藏项");
labelIcon($("#more"),"ellipsis","更多操作");
labelIcon($("#discard"),"undo-2","放弃改动");
$("#discard").append(el("span","放弃"));
labelIcon($("#close"),"x","关闭右侧面板");
$("#close").onclick=()=>{
  flush();
  send("close_panel",{slot:state.slot,stateSeq:Math.max(lastStateSeq,lastLayoutSeq,lastWorkspaceSeq),
    slot_op_id:state.slot_op_id});
};
$("#lookup").prepend(icon("search"));

function resizeTree() {
  const max=Math.max(160,Math.min(480,innerWidth-424));
  const width=panel?Math.min(284,innerWidth-36):Math.max(160,Math.min(max,treeWidth??244));
  aside.style.width=width+"px";
  split.setAttribute("aria-valuenow",width);
  split.setAttribute("aria-valuemin",128);
  split.setAttribute("aria-valuemax",max);
}
split.onpointerdown=e=>{
  split.setPointerCapture(e.pointerId);
  document.body.classList.add("dragging");
};
split.onpointermove=e=>{
  if(!split.hasPointerCapture(e.pointerId)) return;
  treeWidth=Math.max(128,Math.min(e.clientX,Number(split.getAttribute("aria-valuemax"))));
  resizeTree();
};
split.onlostpointercapture=()=>{
  document.body.classList.remove("dragging");
  treeWidth=aside.offsetWidth;
  send("tree.width",{width:treeWidth});
};
split.onkeydown=e=>{
  if(!["ArrowLeft","ArrowRight"].includes(e.key)) return;
  treeWidth=Math.max(128,aside.offsetWidth+(e.key==="ArrowLeft"?-12:12));
  resizeTree();
  treeWidth=aside.offsetWidth;
  send("tree.width",{width:treeWidth});
};
window.addEventListener("resize",resizeTree);

function browse(parent=nav,directory="") {
  if(parent===nav) pending.clear();
  if(!state.root) { parent.replaceChildren(el("small","当前上下文没有工作区")); return; }
  parent.replaceChildren(el("small","正在读取…"));
  pending.set(++request,{parent,directory});
  send("browse",{directory,query:search.value.trim(),id:request});
}
function fileIcon(name) {
  const tone=/\.(png|jpe?g|gif|svg|webp|csv|xlsx|db|sqlite)$/i.test(name)?"info":
    /\.(zip|gz|tar|pdf)$/i.test(name)?"warning":/\.(json|jsonl|toml)$/i.test(name)?"success":"accent";
  const tile=el("span",null,"fp-type-icon "+tone);
  tile.append(icon(/\.(png|jpe?g|gif|svg|webp|avif|bmp)$/i.test(name)?"picture":
    /\.(zip|dmg|pkg|apk|iso|tar|gz|bin)$/i.test(name)?"package":/\.(mdx?|txt|docx|pdf)$/i.test(name)?"file-text":"file-code"));
  return tile;
}
function tree(data) {
  if(!pending.has(data.id)) return;
  const {parent,directory}=pending.get(data.id);
  pending.delete(data.id); parent.replaceChildren();
  if(data.error) {
    parent.append(el("small",data.error),action("refresh-cw","重试",()=>browse(parent,directory)));
    return;
  }
  for(const item of data.items) {
    const name=search.value.trim()?item.path.slice(state.root.length+1):item.name;
    const group=el("div"); group.hidden=true;
    const row=button(null,()=>{
      if(item.dir) {
        if(group.hidden && !group.childNodes.length) browse(group,item.path);
        group.hidden=!group.hidden;
        row.setAttribute("aria-expanded",!group.hidden);
        row.replaceChildren(icon(group.hidden?"chevron-right":"chevron-down"),
          icon(group.hidden?"folder":"folder-open"),el("span",name));
      } else {
        flush();
        if(panel) toggleTree(false);
        send("open",{path:item.path});
      }
    },item.path===doc?.path?"selected":"");
    row.title=item.path;
    if(item.dir) {
      row.setAttribute("aria-expanded",false);
      row.append(icon("chevron-right"),icon("folder"));
    } else row.append(fileIcon(name));
    row.append(el("span",name));
    parent.append(row);
    if(item.dir) parent.append(group);
    if(item.dir && !search.value && doc?.path.startsWith(item.path+"/")) row.onclick();
  }
  if(data.truncated) parent.append(el("small","仅展示部分结果，请缩小搜索范围"));
  if(!data.items.length) parent.append(el("small","没有匹配项"));
}
function toggleTree(open) {
  if(!panel) treeOpen=open;
  backdrop.hidden=!panel || !open;
  aside.hidden=!open;
  if(open && section==="files") { browse(); search.focus(); }
}
backdrop.onclick=()=>toggleTree(false);
$("#tree").onclick=()=>toggleTree(aside.hidden);
$("#collapse").onclick=()=>toggleTree(false);
$("#hidden").onclick=()=>send("hidden");
search.oninput=()=>{clearTimeout(treeTimer); treeTimer=setTimeout(()=>browse(),160);};

function popup(node) {
  const open=node.hidden;
  for(const other of [menu,switcher,find]) other.hidden=true;
  node.hidden=!open;
}
// 宿主转发到页面外的按下事件会命中 HTML 根节点，默认行为会清掉刚获得的编辑焦点。
window.addEventListener("mousedown",e=>{
  if(e.target===document.documentElement && document.activeElement===editor &&
     (e.clientX<0 || e.clientY<0 || e.clientX>=innerWidth || e.clientY>=innerHeight)) {
    e.preventDefault();
  }
});
window.addEventListener("pointerdown",e=>{
  if(!e.target.closest("#more,#menu")) menu.hidden=true;
  if(outline && !e.target.closest(".fp-toc-card,#tools,#menu")) outline.hidden=true;
  if(!e.target.closest("#tabs,#switcher")) switcher.hidden=true;
});
$("#more").onclick=()=>popup(menu);

// 按正文实际宽度放置原控件，筛选框比翻页控件先移入更多菜单。
let controls=[], readingZoom=100;
const readingScale=el("div",null,"reading-scale");
const percentage=button("100%",()=>zoomText(100));
percentage.title="恢复默认字号";
function zoomText(value) {
  readingZoom=Math.max(80,Math.min(180,value));
  canvas.style.setProperty("--scale",readingZoom/100);
  percentage.textContent=readingZoom+"%";
}
readingScale.append(button("A−",()=>zoomText(readingZoom-10)), percentage,
  button("A+",()=>zoomText(readingZoom+10)));
const findAction=action("search","页内查找 ⌘F",openFind);
function arrange() {
  const width=$("main").clientWidth;
  const single=!doc || ["image","binary","media"].includes(doc.kind) && !doc.source;
  const secondary=!panel && !single && width>=650;
  const parent=secondary?$("#secondary"):$("#primary");
  if(actions.parentNode!==parent) parent.append(actions);
  $("#toolbar").hidden=single;
  let budget=width-(secondary?166:0)-(dirty?110:0)-34;
  const overflow=new Set();
  for(const item of [...controls].sort((a,b)=>a.priority-b.priority)) {
    if(item.node.hidden) continue;
    if(item.priority && item.width>budget) overflow.add(item.node);
    else budget-=item.width;
  }
  $("#more").hidden=!overflow.size;
  if(!overflow.size) menu.hidden=true;
  for(const target of [tools,menu]) {
    const nodes=controls.filter(c=>(overflow.has(c.node)?menu:tools)===target).map(c=>c.node);
    if(nodes.length!==target.children.length || nodes.some((n,i)=>n!==target.children[i]))
      target.replaceChildren(...nodes);
  }
}
new ResizeObserver(arrange).observe($("main"));
function toolbar() {
  actions.replaceChildren();
  menu.replaceChildren();
  menu.hidden=true;
  if(doc) {
    for(const [key,name,label] of [["clipboard_write","copy","复制路径"],["reveal_in_finder","folder-open","在 Finder 中定位"],
      ["open_path","external-link","系统打开"],["quick_look","eye","快速查看 · 空格"]]) {
      actions.append(action(name,label,()=>{menu.hidden=true;send(key);}));
    }
    actions.append(findAction);
  }
  controls=Array.from(tools.children,node=>({node,width:node.offsetWidth+4,
    priority:node.className==="filter"?1:node===readingScale?2:0}));
  arrange();
}

function tabStrip() {
  const opened=$("#opened");
  opened.replaceChildren();
  tabs.replaceChildren();
  switcher.replaceChildren();
  $("#close").hidden=!panel;
  $("#changes").hidden=!dirty;
  arrange();
  $("#save").hidden=!!(doc?.read_only || doc?.conflict);
  $("#save").disabled=$("#discard").disabled=saves.has(fileKey(state.scope,doc?.path));
  const count=state.tabs.length;
  if(count) {
    const title=el("small","已打开");
    title.append(el("span",count,"count")); opened.append(title);
  }
  for(const tab of state.tabs) {
    const active=tab.path===doc?.path, modified=active?dirty:tab.dirty;
    function closeTab(e) {
      flush();
      if(saves.has(fileKey(state.scope,tab.path))) return notice("文件保存中，请稍候");
      const close=e.currentTarget;
      if(modified) {
        labelIcon(close,"check","确认丢弃并关闭");
        close.classList.add("confirm");
        notice("再次点击确认丢弃改动并关闭");
        close.onclick=()=>{ edits.delete(fileKey(state.scope,tab.path)); send("close",{path:tab.path,discard:true,editSeq}); };
        close.onblur=()=>tabStrip();
      } else { edits.delete(fileKey(state.scope,tab.path)); send("close",{path:tab.path}); }
    }
    if(panel && active) {
      const picker=button(null,()=>popup(switcher),"picker");
      picker.append(fileIcon(tab.name),el("span",tab.name),el("span",count,"count"),icon("chevron-down"));
      picker.title=tab.path;
      tabs.append(picker);
    }
    for(const parent of panel?[opened,switcher]:[opened,tabs]) {
      const group=el("div",null,"tab"+(active?" selected":""));
      group.title=tab.path;
      const close=action("x","关闭 "+tab.name,closeTab);
      if(modified) close.classList.add("modified");
      const select=button(null,()=>{
        switcher.hidden=true;
        if(panel) toggleTree(false);
        if(!active) { flush();send("select",{path:tab.path}); }
      });
      select.append(fileIcon(tab.name),el("span",tab.name));
      group.append(select,close);
      parent.append(group);
      if(active && parent===tabs) group.scrollIntoView({block:"nearest",inline:"nearest"});
    }
  }
  if(!count) tabs.append(el("strong","文件预览"));
  if(!panel || !count) switcher.hidden=true;
}
function editorText() {
  return doc.source?.includes("\r\n") ? editor.value.replaceAll("\n","\r\n") : editor.value;
}
function flush() {
  if(!draftTimer) return;
  clearTimeout(draftTimer); draftTimer=null;
  const scope=state.scope, path=doc.path, key=fileKey(scope,path);
  const local=edits.get(key);
  if(local && !saves.has(key)) send("draft",{scope,path,...local});
}
function save() {
  if(!doc || doc.read_only || doc.conflict || saves.has(fileKey(state.scope,doc.path))) return;
  if(!dirty && (!edits.has(fileKey(state.scope,doc.path)) || !editor || editor.readOnly)) return;
  const content=draft??editorText();
  clearTimeout(draftTimer); draftTimer=null;
  const path=doc.path, revision=doc.revision, savingSeq=editSeq;
  const scope=state.scope;
  saves.set(fileKey(scope,path),{scope,savingSeq,revision,content});
  $("#save").disabled=$("#discard").disabled=true;
  bridge.postMessage(wire({type:"save",scope,path,revision,content,savingSeq})).catch(error=>{
    saveResult({scope,path,savingSeq,baseRevision:revision,revision,ok:false,error:error.message});
  });
}
function saveResult(m) {
  const key=fileKey(m.scope,m.path), job=saves.get(key);
  if(!job || m.savingSeq!==job.savingSeq || m.baseRevision!==job.revision) return;
  saves.delete(key);
  const active=m.scope===state.scope && doc?.path===m.path;
  const local=edits.get(key);
  const newer=local && local.editSeq>job.savingSeq;
  const revision=Math.max(m.revision??job.revision,active?doc.revision:0);
  if(!m.ok && m.scope===state.scope) notice(m.error);
  if(newer || !m.ok) {
    const next={revision,editSeq:newer?local.editSeq:job.savingSeq,
      content:newer?local.content:job.content,conflict:!!m.conflict};
    edits.set(key,next);
    send("draft",{scope:m.scope,path:m.path,...next});
  } else edits.delete(key);
  if(!active) {
    if(m.scope!==state.scope) return;
    const tab=state.tabs.find(tab=>tab.path===m.path);
    if(tab) { tab.dirty=edits.has(key); tabStrip(); }
    return;
  }
  clearTimeout(draftTimer); draftTimer=null;
  if(m.ok && doc.revision<=m.revision) {
    doc.revision=m.revision;
    doc.source=job.content;
  } else if(m.conflict) {
    doc.conflict=true;
    doc.revision=revision;
    showWarning(doc);
  }
  draft=edits.get(key)?.content??null;
  dirty=draft!==null;
  tabStrip();
}
function statusBar() {
  $("footer").hidden=!doc;
  if(!doc) return;
  const crumb=$("#crumb");
  crumb.title=doc.path;
  const relative=state.root && doc.path.startsWith(state.root+"/") ? doc.path.slice(state.root.length+1) : doc.path;
  crumb.textContent=relative.split("/").join("  ›  ");
  $("#info").textContent=[size(doc.size),doc.width && doc.width+" × "+doc.height,
    doc.pages && doc.pages+" 页",doc.lines && doc.lines+" 行",doc.encoding?.toUpperCase(),doc.read_only?"只读":""].filter(Boolean).join(" · ");
}

$("#save").onclick=save;
$("#discard").onclick=()=>{
  clearTimeout(draftTimer); draftTimer=null;
  edits.delete(fileKey(state.scope,doc.path));
  dirty=false; draft=null; editor=null;
  send("reload",{editSeq});
};

const positions=new Map();
let editorSize;
function recordEdit(content) {
  editSeq++;
  parsedDraft=null;
  const wasDirty=dirty;
  dirty=saves.has(fileKey(state.scope,doc.path)) || !!doc.conflict || content!==doc.source;
  draft=dirty?content:null;
  edits.set(fileKey(state.scope,doc.path),{editSeq,revision:doc.revision,content:draft});
  doc.lines=content.split("\n").length;
  if(wasDirty!==dirty) tabStrip();
  clearTimeout(draftTimer); draftTimer=setTimeout(flush,200);
}
function edit(text,readOnly) {
  const box=el("div",null,"source");
  box.setAttribute("aria-hidden","true");
  editor=el("textarea");
  editor.spellcheck=false;
  editor.setAttribute("aria-label",doc.name);
  editor.setAttribute("autocorrect","off");
  editor.setAttribute("autocapitalize","off");
  editor.value=text;
  editor.readOnly=readOnly;
  canvas.append(box,editor);
  const key=fileKey(state.scope,doc.path);
  const position=positions.get(key)??{};
  positions.set(key,position);
  if(state.anchor) position.anchor=state.anchor;
  // 只在用户按下时取得焦点，让浏览器继续完成原生落点、拖选和 Shift 扩选。
  editor.onpointerdown=e=>{
    if(e.button===0 && document.activeElement!==editor) editor.focus({preventScroll:true});
  };
  editor.onscroll=()=>{
    position.top=box.scrollTop=editor.scrollTop;
    position.left=box.scrollLeft=editor.scrollLeft;
  };
  // 常驻滚动条会占用文本区宽度，镜像层也要扣除，否则临界长度的注释会少折一行。
  function alignMirror() {
    box.style.right=(editor.offsetWidth-editor.clientWidth)+"px";
    box.style.bottom=(editor.offsetHeight-editor.clientHeight)+"px";
    editor.onscroll();
  }
  editorSize=new ResizeObserver(alignMirror);
  editorSize.observe(editor);
  const wrap=action("wrap-text","软换行",()=>{
    wrapLines=!wrapLines;
    setWrap();
    editor.onscroll();
  });
  function setWrap() {
    wrap.classList.toggle("selected",wrapLines);
    wrap.setAttribute("aria-pressed",wrapLines);
    box.classList.toggle("wrap",wrapLines);
    editor.wrap=wrapLines?"soft":"off";
  }
  setWrap();
  tools.append(wrap);
  if(position.anchor) tools.append(button("L"+position.anchor.line,()=>sync(position.anchor),"anchor"));
  // 镜像层与原生输入框共用字体、内边距和折行规则，只重绘变化行。
  let previous=[], current;
  function sync(anchor) {
    const lines=editor.value.split("\n");
    canvas.style.setProperty("--base-gutter",Math.max(44,String(lines.length).length*8+16)+"px");
    const first=Math.min(lines.length,anchor?.line??0);
    let offset=0;
    for(let i=0;i<lines.length;i++) {
      const line=lines[i];
      if(i+1<first) offset+=line.length+1;
      if(line===previous[i]) {
        if(anchor) box.children[i].classList.toggle("target",i+1>=first && i+1<=anchor.end);
        continue;
      }
      let row=box.children[i];
      if(!row) {
        row=el("div",null,"row");
        row.append(el("b",i+1),el("span"));
        box.append(row);
      }
      if(anchor && i+1>=first && i+1<=anchor.end) row.classList.add("target");
      const code=row.lastChild;
      code.replaceChildren();
      if(text.length<240000) highlight(code,line,doc.language);
      else code.textContent=line;
    }
    while(box.children.length>lines.length) box.lastChild.remove();
    previous=lines;
    if(first) {
      const start=offset+Math.min(lines[first-1].length,anchor.column-1);
      editor.setSelectionRange(start,start);
      requestAnimationFrame(()=>{
        if(!box.isConnected) return;
        editor.scrollTop=Math.max(0,box.children[first-1].offsetTop-editor.clientHeight/2);
        if(!wrapLines) editor.scrollLeft=Math.max(0,(start-offset)*7.25-editor.clientWidth/2);
        editor.onscroll();
      });
    }
    editor.onscroll();
  }
  editor.onselectionchange=editor.onselect=editor.onkeyup=editor.onclick=()=>{
    const pos=editor.selectionDirection==="backward"?editor.selectionStart:editor.selectionEnd;
    const prefix=editor.value.slice(0,pos);
    const line=prefix.split("\n").length;
    position.start=editor.selectionStart; position.end=editor.selectionEnd; position.direction=editor.selectionDirection;
    $("#cursor").textContent="行 "+line+"，列 "+(pos-prefix.lastIndexOf("\n"));
    current?.classList.remove("current");
    current=box.children[line-1];
    current?.classList.add("current");
  };
  editor.onkeydown=e=>{
    if(e.key==="Tab" && !readOnly && !e.shiftKey && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      document.execCommand("insertText",false,"\t");
    }
  };
  editor.oninput=()=>{
    if(!dirty) for(const row of box.querySelectorAll(".target")) row.classList.remove("target");
    recordEdit(editorText());
    sync();
    doc.lines=previous.length; statusBar();
    editor.onselect();
    if(!find.hidden) query.oninput();
  };
  const restore=!state.anchor && position.start!=null?{...position}:null;
  sync(state.anchor);
  if(restore) {
    editor.setSelectionRange(restore.start,restore.end,restore.direction);
    editor.scrollTop=restore.top;
    editor.scrollLeft=restore.left;
  }
  alignMirror();
  state.anchor=null;
  editor.onselect();
}

function resetFind() {
  find.hidden=true;
  hits=[]; hit=-1;
  query.value="";
  $("#find small").textContent="";
  window.CSS?.highlights?.delete("match");
}

function showWarning(file) {
  const warning=$("#warning");
  warning.replaceChildren();
  if(doc?.conflict) {
    const reload=action("refresh-cw","重新加载磁盘版本",$("#discard").onclick);
    reload.append("重新加载磁盘版本");
    warning.append("文件已在外部变更，草稿已保留。请先复制需要保留的内容。",reload);
  } else if(file?.large && activeView==="edit") {
    warning.textContent="文件超过 512 KiB，源码仅只读展示前 512 KiB，预览页仍完整渲染。";
  } else if(file?.large && file.change) {
    warning.textContent="文件超过 512 KiB，不支持 Git 对比。预览页仍完整渲染。";
  } else if(file?.warning) warning.textContent=file.warning;
  warning.hidden=!warning.childNodes.length;
}

let activeView, draftURL;
function rememberView(mode) {
  const key=fileKey(state.scope,doc.path);
  const position=positions.get(key)??{};
  Object.assign(position,{mode,diffLayout});
  positions.set(key,position);
  send("tab.view",{mode,diffLayout});
}
function paint(view) {
  previewId++;
  syncDiffLayout=null;
  if(draftURL) {send("html.release",{url:draftURL});draftURL=null;}
  resetFind();
  if(outline) { outline.remove(); outline=null; }
  disposePicture?.();
  editorSize?.disconnect();
  releasePreviewUrl();
  if(face) { document.fonts.delete(face); face=null; }
  canvas.replaceChildren(); canvas.scrollTop=canvas.scrollLeft=0;
  tools.replaceChildren(); editor=null;
  $("#cursor").textContent="";
  // 草稿解析结果独立于磁盘的 pretty、data、rows 等派生数据。
  const file=dirty && parsedDraft
    ? {...doc,...parsedDraft,source:draft}
    : dirty ? {...doc,source:draft} : doc;
  if(view==="pretty" && file?.kind!=="json") view="edit";
  activeView=view;
  showWarning(file);
  if(!file) {
    canvas.append(el("div",null,"overview"));
    showIndex();
  } else {
    renderView(file,view);
    if(editor || (file.kind==="markdown" && view==="preview")) tools.append(readingScale);
  }
  toolbar();
}
function renderView(file,view) {
  const structured=["csv","tsv","json","jsonl","ipynb"].includes(file.extension);
  const compare=file.change && file.source!=null && !file.truncated && !file.large;
  if(file.kind==="deleted") view=activeView="diff";
  if(file.source!=null || file.kind==="html") {
    if(file.kind!=="text" || structured || compare) {
      const segment=el("div",null,"segment");
      const choices=[["preview",file.kind==="markdown"?"阅读":file.kind==="json"?"结构":"预览"],
        ["edit","源码"]];
      if(file.kind==="text" && !structured) choices.shift();
      if(compare) choices.splice(choices.length-1,0,["diff","对比"]);
      if(file.kind==="deleted") choices.splice(0,choices.length,["diff","已删除"]);
      if(file.kind==="json") choices.splice(1,0,["pretty","格式化"]);
      for(const [key,label] of choices) segment.append(button(label,()=>{
        flush();rememberView(key);paint(key);
      },key===view?"selected":""));
      tools.append(segment);
    }
    if(view==="diff" && compare) return renderDiff(file);
    if(view==="edit" || view==="source") {
      if(file.large) {
        if(file.sourcePrefix==null) {
          canvas.append(el("div","正在读取源码…","empty"));
          send("html.source",{id:previewId});
        } else canvas.append(el("pre",file.sourcePrefix,"html-source"));
        return;
      }
      if(file.source==null) return canvas.append(el("div","无法解码源码","empty"));
      return edit(file.source,file.read_only);
    }
    if(file.kind==="html" && (dirty || !file.file_url && file.expired)) {
      canvas.append(el("div","正在生成草稿预览…","empty"));
      send("html.draft",{id:previewId,content:dirty?draft:undefined});
      return;
    }
    if(dirty && structured && !parsedDraft) {
      canvas.append(el("div","正在解析草稿…","empty"));
      send("draft.preview",{id:previewId,content:draft});
      return;
    }
    if(view==="pretty") return edit(file.pretty,true);
    if(file.kind==="text") return edit(file.source,file.read_only);
  }
  if(dirty && file.extension==="svg") {
    previewUrl=URL.createObjectURL(new Blob([file.source],{type:"image/svg+xml"}));
    file.file_url=previewUrl;
    file.kind="image";
  }
  render(file);
}
function decodeText(encoded) {
  return new TextDecoder().decode(Uint8Array.from(atob(encoded),c=>c.charCodeAt(0)));
}

function layout(slot) {
  state.slot=slot;
  panel=slot==="right_panel";
  labelIcon($("#expand"),panel?"maximize-2":"panel-right",panel?"在当前视图展开":"移至右侧面板");
  document.body.classList.toggle("is-panel",panel);
  document.body.classList.toggle("is-tab",!panel);
  backdrop.hidden=true;
  switcher.hidden=menu.hidden=true;
  aside.hidden=panel || treeOpen===false;
  arrange();
  resizeTree();
}

function updateWorkspace(root) {
  // 焦点切换只刷新目录和搜索，保留正在编辑的文档、选区与媒体。
  state.root=root;
  clearTimeout(treeTimer);
  pending.clear();
  search.value="";
  search.disabled=!root;
  $("#workspace").textContent=root?.split("/").pop() || "工作区";
  $("#workspace").prepend(icon("folder-open"));
  statusBar();
  if(!aside.hidden && section==="files") browse();
}

function update(data) {
  if(data.document?.source64) data.document.source=decodeText(data.document.source64);
  if(data.draft64) data.draft=decodeText(data.draft64);
  const layoutChanged=data.slot!==state.slot;
  const changed=data.scope!==state.scope;
  const reload=changed || layoutChanged || state.root!==data.root || state.hidden!==data.hidden;
  const sameFile=!changed && data.document?.path===doc?.path;
  const resume=editor && sameFile;
  const sameRevision=sameFile && data.document?.revision===doc?.revision;
  const pathKey=fileKey(data.scope,data.document?.path);
  if(!changed && data.tabs.length<state.tabs?.length) {
    const remaining=new Set(data.tabs.map(tab=>tab.path));
    for(const tab of state.tabs) {
      if(!remaining.has(tab.path)) positions.delete(fileKey(data.scope,tab.path));
    }
  }
  const job=saves.get(pathKey);
  let local=edits.get(pathKey);
  const syncedSeq=data.syncedSeq??0;
  editSeq=Math.max(editSeq,syncedSeq);
  if(!sameFile) flush();
  if(changed) {
    indexRows=[]; indexInfo={}; section="outputs"; category="all";collapsedRepos.clear();
    resetFind();
    nav.replaceChildren();
    previewId++;
  }
  if(local && !job && local.revision!==data.document.revision && local.content!==null) {
    // 冲突期间只能更新草稿，不能把新磁盘内容当成旧编辑的保存基线。
    data.document.conflict=true;
    local.revision=data.document.revision;
    local.conflict=true;
    send("draft",{scope:data.scope,path:data.document.path,...local});
  }
  if(local && (job || draftTimer || local.editSeq>syncedSeq || local.conflict)) {
    data.draft=local.content;
  } else if(job) data.draft=job.content;
  else if(local) {
    edits.delete(pathKey);
    local=null;
  } else if(sameRevision && dirty && syncedSeq<=(state.syncedSeq??0)) data.draft=draft;
  relativeImages.clear();
  if(!sameFile || data.draft!==draft) parsedDraft=null;
  state=data; doc=data.document; draft=data.draft; dirty=draft!=null;
  if(dirty && doc) doc.lines=draft.split("\n").length;
  treeWidth??=data.treeWidth;
  if(layoutChanged) layout(data.slot);
  $("#hidden").classList.toggle("selected",!!data.hidden);

  if(reload) updateWorkspace(data.root);
  for(const row of nav.querySelectorAll("button")) row.classList.toggle("selected",row.title===doc?.path);
  if(changed) send("index");
  const position=positions.get(pathKey);
  diffLayout=data.diffLayout??position?.diffLayout;
  // 显式行号定位只覆盖本次展示，不清除该文件的阅读偏好。
  let mode=data.anchor && doc?.source!=null?"edit":data.mode??position?.mode;
  if(mode==="diff" && (!doc?.change || doc.source==null || doc.truncated || doc.large)) mode=null;
  if(mode==="preview" && doc?.kind==="text") mode="edit";
  if(mode==="diff") section="changes";
  showIndex();
  tabStrip();
  statusBar();
  if((!mode || mode===activeView) && resume && sameRevision && !data.anchor && activeView!=="pretty" && editor.readOnly===doc.read_only &&
     editor.value===(draft??doc.source)?.replaceAll("\r\n","\n")) {
    showWarning(parsedDraft??doc);
    return;
  }
  if(!mode && sameFile && activeView==="diff" && doc?.change && doc.source!=null && !doc.truncated) mode="diff";
  paint(mode || (dirty || (resume && doc?.source!=null) || (data.anchor && doc?.source!=null) ||
    doc?.kind==="text" ? "edit":"preview"));
}

let hits=[], hit=-1;
function locate(delta) {
  if(!hits.length) return;
  hit=(hit+delta+hits.length)%hits.length;
  const [node,start,endNode,end]=hits[hit];
  if(node===editor) {
    editor.setSelectionRange(start,start+query.value.length);
    const prefix=editor.value.slice(0,start);
    const row=canvas.firstChild.children[prefix.split("\n").length-1];
    editor.scrollTop=Math.max(0,row.offsetTop-editor.clientHeight/2);
    if(!wrapLines) editor.scrollLeft=Math.max(0,(start-prefix.lastIndexOf("\n"))*7.25-editor.clientWidth/2);
    editor.onscroll();
    if(window.CSS?.highlights) {
      const walker=document.createTreeWalker(row.lastChild,NodeFilter.SHOW_TEXT);
      const range=new Range();
      let node,offset=prefix.length-prefix.lastIndexOf("\n")-1;
      let end=offset+query.value.length;
      while((node=walker.nextNode())) {
        if(offset>=0 && offset<node.length) range.setStart(node,offset);
        if(end<=node.length) { range.setEnd(node,end);break; }
        offset-=node.length;
        end-=node.length;
      }
      CSS.highlights.set("match",new Highlight(range));
      const match=range.getBoundingClientRect(), rect=editor.getBoundingClientRect();
      editor.scrollTop+=match.y-rect.y-rect.height/2;
      if(!wrapLines) editor.scrollLeft+=match.x-rect.x-rect.width/2;
      editor.onscroll();
    }
  } else {
    const range=new Range();
    range.setStart(node,Math.min(node.length,start));range.setEnd(endNode,end);
    if(window.CSS?.highlights) CSS.highlights.set("match",new Highlight(range));
    else { getSelection().removeAllRanges();getSelection().addRange(range); }
    node.parentElement.scrollIntoView({block:"center",inline:"nearest"});
  }
  $("#find small").textContent=(hit+1)+" / "+hits.length;
}
query.oninput=()=>{
  hits=[];hit=-1;$("#find small").textContent="0";
  window.CSS?.highlights?.delete("match");
  const q=query.value.toLowerCase();
  if(!q) return;
  // 预览里跨标签的命中需要将首尾偏移映射回文本节点。
  const block=editor || canvas;
  const walker=document.createTreeWalker(block,NodeFilter.SHOW_TEXT);
  let node, text="";
  const parts=[];
  if(editor) text=editor.value;
  else while((node=walker.nextNode())) {
    if(!node.data.length) continue;
    parts.push({node,offset:text.length});
    text+=node.data;
  }
  const lower=text.toLowerCase();
  let first=0,last=0;
  for(let i=lower.indexOf(q);i>=0;i=lower.indexOf(q,i+q.length)) {
    if(editor) { hits.push([editor,i]); continue; }
    while(parts[first+1]?.offset<=i) first++;
    while(parts[last+1]?.offset<i+q.length) last++;
    hits.push([parts[first].node,i-parts[first].offset,parts[last].node,
      Math.min(parts[last].node.length,i+q.length-parts[last].offset)]);
  }
  if(!editor || document.activeElement===query) locate(1);
  else $("#find small").textContent=hits.length;
};
function openFind() {
  if(outline) outline.hidden=true;
  menu.hidden=switcher.hidden=true;
  find.hidden=false;
  query.focus();query.select();
}
const arrows=find.querySelectorAll("button");
labelIcon(arrows[0],"arrow-up","上一处");
labelIcon(arrows[1],"arrow-down","下一处");
labelIcon(arrows[2],"x","关闭查找");
arrows[0].onclick=()=>locate(-1);arrows[1].onclick=()=>locate(1);arrows[2].onclick=resetFind;
window.addEventListener("keydown",e=>{
  if(activeView==="diff" && e.altKey && ["ArrowUp","ArrowDown"].includes(e.key)) {
    e.preventDefault();jumpHunk(e.key==="ArrowUp"?-1:1);
  } else if((e.metaKey||e.ctrlKey) && e.key.toLowerCase()==="f"){
    e.preventDefault();openFind();
  } else if((e.metaKey||e.ctrlKey) && e.key.toLowerCase()==="s"){
    e.preventDefault();
    // WebKit 可在快捷键的 keydown 之前将 s 加入输入法预编辑串。
    if(e.isComposing) notice("请先确认输入法候选文字，再保存");
    else save();
  } else if(e.key==="Escape") {
    menu.hidden=switcher.hidden=true;
    if(panel && !aside.hidden) toggleTree(false);
    if(outline) outline.hidden=true;
    if(!find.hidden) { resetFind();editor?.focus(); }
  } else if(!find.hidden && find.contains(e.target) && ["Enter","ArrowDown","ArrowUp"].includes(e.key)) {
    e.preventDefault(); locate(e.shiftKey || e.key==="ArrowUp"?-1:1);
  }
  else if(e.code==="Space" && !e.target.closest("button,input,textarea,select,[contenteditable],video,audio") &&
          (doc?.kind==="binary" || doc?.warning)) {e.preventDefault();send("quick_look");}
});
function theme(value) {
  if(!value) return;
  for(const name of ["dark","light"]) document.documentElement.classList.toggle(name,value===name);
}
function applyAppearance(appearance) {
  if(!appearance || typeof appearance!=="object") return;
  const root=document.documentElement;
  if(appearance.theme) theme(appearance.theme);
  if(appearance.motion_mode && root.dataset) root.dataset.motion=appearance.motion_mode;
  if(appearance.accent_hex && root.dataset) root.dataset.accent=appearance.accent_hex;
  if(appearance.tokens && typeof appearance.tokens==="object") {
    for(const [key,value] of Object.entries(appearance.tokens)) {
      if(key.startsWith("--tether-") && typeof value==="string") root.style.setProperty(key,value);
    }
  }
}
window.addEventListener("appearancechange",e=>applyAppearance(e.detail));
window.addEventListener("themechange",e=>theme(e.detail?.theme));
window.addEventListener("motionchange",e=>{
  if(e.detail?.motion_mode && document.documentElement.dataset) {
    document.documentElement.dataset.motion=e.detail.motion_mode;
  }
});
window.addEventListener("blur",flush);
window.addEventListener("pagehide",()=>{ flush(); disposePicture?.(); releasePreviewUrl(); });
function draftEntries(scope) {
  const prefix=fileKey(scope,""), entries=[];
  for(const [key,{editSeq,revision,content,conflict}] of edits) {
    if(key.startsWith(prefix)) entries.push({path:key.slice(prefix.length),editSeq,revision,content,conflict});
  }
  return entries;
}

if(bridge) {
  bridge.onBeforeDeactivate?.(async()=>{
    if(saves.size) return false;
    // 话题切换并不卸载 WebView。回收前也要确认后台桶中尚未对账的编辑。
    const seq=editSeq;
    for(const [key,entry] of edits) {
      const [scope,path]=key.split("\0");
      const id="deactivate:"+(++request);
      const accepted=await new Promise(resolve=>{
        const finish=ok=>{clearTimeout(timer);off();resolve(ok);};
        const timer=setTimeout(()=>finish(false),2500);
        const off=bridge.on("webview.message",({payload:m})=>{
          if(m.type==="sync_draft.done" && m.id===id && m.scope===scope) finish(m.ok);
        });
        bridge.postMessage({type:"sync_draft.ack",scope,id,entries:[wire({...entry,path})],deactivating:true})
          .catch(()=>finish(false));
      });
      if(!accepted || editSeq!==seq || saves.size) return false;
    }
    return true;
  });
  bridge.on("webview.message",({payload:m})=>{
    switch(m.type) {
      case "sync_draft": {
        if(m.scope===state.scope) { clearTimeout(draftTimer); draftTimer=null; }
        const entries=draftEntries(m.scope).map(wire);
        // 多份草稿逐条排入宿主，最后一帧完成关闭握手。入队失败时不发送完成帧。
        const confirm=async()=>{
          for(const entry of entries.slice(1)) await bridge.postMessage({type:"draft",scope:m.scope,...entry});
          await bridge.postMessage({type:"sync_draft.ack",scope:m.scope,id:m.id,entries:entries.slice(0,1)});
        };
        confirm().catch(()=>notice("草稿未能同步，已取消收起"));
        break;
      }
      case "scope.leave":
        if(m.scope===state.scope) {
          flush();
          disposePicture?.();editorSize?.disconnect();
          canvas.replaceChildren();tabs.replaceChildren();tools.replaceChildren();
          nav.replaceChildren();$("#index").replaceChildren();$("#opened").replaceChildren();
          switcher.replaceChildren();resetFind();previewId++;
          $("main").style.visibility="hidden";
          editor=null;doc=null;dirty=false;draft=null;
        }
        break;
      case "index":
        if(m.scope===state.scope) {
          if(!m.part) indexRows=[];
          indexRows.push(...m.rows);indexInfo=m;
          if(!m.more) showIndex();
        }
        break;
      case "diff.base":
        if(m.id===previewId && activeView==="diff") {
          doc.original=decodeText(m.original64||"");
          doc.diffError=m.warning;
          if(m.warning) doc.original=null;
          paint("diff");
        }
        break;
      case "html.source":
        if(m.id===previewId && m.scope===state.scope && m.path===doc?.path && activeView==="edit") {
          if(m.error) canvas.replaceChildren(el("div",m.error,"empty"));
          else {doc.sourcePrefix=decodeText(m.source64);paint("edit");}
        }
        break;
      case "html.draft":
        if(m.id!==previewId || m.scope!==state.scope) {
          if(m.url) send("html.release",{scope:m.scope,url:m.url});
        } else {
          canvas.replaceChildren();
          draftURL=m.url;
          render({...doc,file_url:m.url});
          if(m.url && doc.file_url) {
            send("html.release",{url:doc.file_url});
            doc.file_url=null;
            doc.expired=true;
          }
        }
        break;
      case "tab.closed":
        if(m.scope===state.scope && m.path!==doc?.path) {
          state.tabs=state.tabs.filter(tab=>tab.path!==m.path);
          positions.delete(fileKey(m.scope,m.path));tabStrip();
        }
        break;
      case "scope.evict":
        if(m.scope===state.scope) {
          clearTimeout(draftTimer);draftTimer=null;editor=null;doc=null;
          indexRows=[];nav.replaceChildren();$("#index").replaceChildren();
          canvas.replaceChildren();tabs.replaceChildren();$("#opened").replaceChildren();
          $("main").style.visibility="hidden";
        }
        for(const cache of [edits,saves,positions]) {
          for(const key of cache.keys()) if(key.startsWith(fileKey(m.scope,""))) cache.delete(key);
        }
        break;
      case "state":
        if(m.stateSeq<=lastStateSeq) return;
        lastStateSeq=m.stateSeq;
        // 增量先到时只保留它覆盖的字段，不能丢掉完整帧里的文档和草稿。
        if(m.scope===state.scope && m.stateSeq<lastLayoutSeq) { m.slot=state.slot; m.slot_op_id=state.slot_op_id; }
        else lastLayoutSeq=m.stateSeq;
        if(m.scope===state.scope && m.stateSeq<lastWorkspaceSeq) m.root=state.root;
        else lastWorkspaceSeq=m.stateSeq;
        $("main").style.visibility="";
        update(m);
        break;
      case "workspace":
        if(m.scope!==state.scope || m.stateSeq<=lastWorkspaceSeq) return;
        lastWorkspaceSeq=m.stateSeq;
        updateWorkspace(m.root);
        break;
      case "layout":
        if(m.scope!==state.scope || m.stateSeq<=lastLayoutSeq) return;
        lastLayoutSeq=m.stateSeq;
        state.slot_op_id=m.slot_op_id;
        layout(m.slot);
        syncDiffLayout?.();
        tabStrip();
        if(!aside.hidden && section==="files") browse();
        break;
      case "save.result": saveResult(m);break;
      case "draft.preview":
        if(m.id===previewId && m.path===doc?.path && dirty) {
          parsedDraft=m.document;
          paint(parsedDraft.kind==="text" ? "edit" : activeView);
        }
        break;
      case "tree": tree(m);break;
      case "hidden": state.hidden=m.hidden;$("#hidden").classList.toggle("selected",m.hidden);browse();break;
      case "notice": notice(m.text);break;
      case "page": if(m.path===doc?.path){Object.assign(doc,{warning:null},m);paint("preview");}break;
      case "member": {
        const box=$("#member");
        if(box && m.path===doc?.path){box.textContent=m.source;box.hidden=false;box.scrollIntoView();}
        break;
      }
      case "image": {
        for(const [src,entry] of relativeImages) {
          if(entry.id!==m.id) continue;
          if(!m.url) { relativeImages.delete(src); break; }
          entry.url=m.url;
          for(const img of entry.nodes) img.src=m.url;
          entry.nodes=[];
          break;
        }
        break;
      }
    }
  });
  bridge.ready().then(init=>{
    theme(init.app.theme);
    bridge.invoke?.("app.get_appearance",{}).then(applyAppearance).catch(()=>{});
    send("ready");
  }).catch(e=>notice(e.message));
} else notice("请在 Tether 中打开文件预览");
