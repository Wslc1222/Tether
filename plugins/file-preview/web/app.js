"use strict";

const bridge=window.tether, aside=$("aside"), nav=$("nav"), search=$("#search");
const find=$("#find"), query=$("#find input"), tabs=$("#tabs");
let state={}, doc, toastTimer, treeTimer, request=0;
const pending=new Map();
let draftTimer, draft, editor, dirty=false, panel=false;
let editSeq=0, previewId=0, parsedDraft=null;
const saves=new Map(), edits=new Map();

function size(n) {
  return n<1024 ? n+" B" : n<1048576 ? (n/1024).toFixed(1)+" KiB" : (n/1048576).toFixed(1)+" MiB";
}
function notice(text) {
  clearTimeout(toastTimer);
  $("#notice").textContent=text;
  $("#notice").hidden=false;
  toastTimer=setTimeout(()=>$("#notice").hidden=true,3500);
}
function send(type,params={}) {
  return bridge.postMessage({type,path:doc?.path,...params}).catch(e=>notice(e.message));
}

function browse(parent=nav,directory="") {
  if(parent===nav) {
    pending.clear();
    const opened=$("#opened");
    opened.replaceChildren();
    if(panel && !search.value && state.tabs.length) {
      opened.append(el("small","已打开"));
      for(const tab of state.tabs) {
        const row=button((tab.dirty?"● ":"")+tab.name,()=>{
          flush(); aside.hidden=true; send("select",{path:tab.path});
        },tab.path===doc?.path?"selected":"");
        row.title=tab.path;
        opened.append(row);
      }
    }
  }
  if(!state.root) { parent.replaceChildren(el("small","当前上下文没有工作区")); return; }
  parent.replaceChildren(el("small","正在读取…"));
  pending.set(++request,{parent,directory});
  send("browse",{directory,query:search.value.trim(),id:request});
}
function tree(data) {
  if(!pending.has(data.id)) return;
  const {parent,directory}=pending.get(data.id);
  pending.delete(data.id); parent.replaceChildren();
  if(data.error) {
    parent.append(el("small",data.error),button("重试",()=>browse(parent,directory)));
    return;
  }
  for(const item of data.items) {
    const name=search.value.trim()?item.path.slice(state.root.length+1):item.name;
    const row=button((item.dir?"›  ":"　")+name,()=>{
      if(item.dir) {
        if(group.hidden && !group.childNodes.length) browse(group,item.path);
        group.hidden=!group.hidden;
        row.textContent=(group.hidden?"›  ":"⌄  ")+name;
      } else {
        flush();
        if(panel || innerWidth<=630) aside.hidden=true;
        send("open",{path:item.path});
      }
    },item.path===doc?.path?"selected":"");
    row.title=item.path;
    parent.append(row);
    const group=el("div"); group.hidden=true;
    if(item.dir) parent.append(group);
  }
  if(data.truncated) parent.append(el("small","仅展示部分结果，请缩小搜索范围"));
  if(!data.items.length) parent.append(el("small","没有匹配项"));
}
$("#tree").onclick=()=>{
  aside.hidden=!aside.hidden;
  if(!aside.hidden) { browse(); search.focus(); }
};
$("#collapse").onclick=()=>aside.hidden=true;
$("#hidden").onclick=()=>send("hidden");
search.oninput=()=>{clearTimeout(treeTimer); treeTimer=setTimeout(()=>browse(),160);};
$("#slot").onclick=()=>{flush();send("slot",{slot:panel?"command_tab":"right_panel"});};

function tabStrip() {
  tabs.replaceChildren();
  for(const tab of state.tabs) {
    const active=tab.path===doc?.path, modified=active?dirty:tab.dirty;
    const group=el("div",null,"tab"+(active?" selected":""));
    group.title=tab.path;
    const close=button("×",()=>{
      flush();
      if(saves.has(tab.path)) return notice("文件保存中，请稍候");
      if(modified) {
        close.textContent="丢弃？";
        close.onclick=()=>{ edits.delete(tab.path); send("close",{path:tab.path,discard:true}); };
        close.onblur=()=>tabStrip();
      } else { edits.delete(tab.path); send("close",{path:tab.path}); }
    });
    group.append(button((modified?"● ":"")+tab.name,()=>{
      if(panel) { aside.hidden=false; browse(); }
      else if(!active) { flush();send("select",{path:tab.path}); }
    }),close);
    tabs.append(group);
    if(active) group.scrollIntoView({block:"nearest",inline:"nearest"});
  }
  if(!state.tabs.length) tabs.append(el("strong","文件预览"));
}
function editorText() {
  return doc.source?.includes("\r\n") ? editor.value.replaceAll("\n","\r\n") : editor.value;
}
function flush() {
  if(!draftTimer) return;
  clearTimeout(draftTimer); draftTimer=null;
  const local=edits.get(doc.path);
  if(local && !saves.has(doc.path)) send("draft",local);
}
function save() {
  if(!editor || doc.read_only || doc.conflict || saves.has(doc.path)) return;
  const content=editorText();
  if(content===doc.source && !dirty && !edits.has(doc.path)) return;
  clearTimeout(draftTimer); draftTimer=null;
  const path=doc.path, revision=doc.revision, savingSeq=editSeq;
  saves.set(path,{savingSeq,revision,content});
  bridge.postMessage({type:"save",path,revision,content,savingSeq}).catch(error=>{
    saveResult({path,savingSeq,baseRevision:revision,revision,ok:false,error:error.message});
  });
}
function saveResult(m) {
  const job=saves.get(m.path);
  if(!job || m.savingSeq!==job.savingSeq || m.baseRevision!==job.revision) return;
  saves.delete(m.path);
  const active=doc?.path===m.path;
  const local=edits.get(m.path);
  const newer=local && local.editSeq>job.savingSeq;
  const revision=Math.max(m.revision??job.revision,active?doc.revision:0);
  if(!m.ok) notice(m.error);
  if(newer || !m.ok) {
    const next={revision,editSeq:newer?local.editSeq:job.savingSeq,
      content:newer?local.content:job.content,conflict:!!m.conflict};
    edits.set(m.path,next);
    send("draft",{path:m.path,...next});
  } else edits.delete(m.path);
  if(!active) return;
  clearTimeout(draftTimer); draftTimer=null;
  if(m.ok && doc.revision<=m.revision) {
    doc.revision=m.revision;
    doc.source=job.content;
  } else if(m.conflict) {
    doc.conflict=true;
    doc.revision=revision;
  }
  draft=edits.get(m.path)?.content??null;
  dirty=draft!==null;
  tabStrip();
}
function edit() {
  editor=el("textarea"); editor.spellcheck=false;
  editor.value=draft??doc.source; editor.readOnly=doc.read_only;
  editor.oninput=()=>{
    editSeq++;
    parsedDraft=null;
    const content=editorText();
    dirty=saves.has(doc.path) || !!doc.conflict || content!==doc.source;
    draft=dirty?content:null;
    // null 也是一次有效编辑，表示撤销到原文，需要等后端确认。
    edits.set(doc.path,{editSeq,revision:doc.revision,content:draft});
    if(!find.hidden) query.oninput();
    tabStrip();
    clearTimeout(draftTimer); draftTimer=setTimeout(flush,200);
  };
  if(!doc.read_only && !doc.conflict) tools.append(button("保存 ⌘S",save,"primary"));
  tools.append(button("返回预览",()=>{flush();paint("preview");}));
  canvas.append(editor); editor.focus();
}
function resetFind() {
  find.hidden=true;
  hits=[]; hit=-1;
  query.value="";
  $("#find small").textContent="";
}

function paint(view) {
  previewId++;
  resetFind();
  disposePicture?.();
  releasePreviewUrl();
  if(face) { document.fonts.delete(face); face=null; }
  canvas.replaceChildren(); canvas.scrollTop=canvas.scrollLeft=0;
  tools.replaceChildren(); editor=null;
  const warning=$("#warning");
  warning.replaceChildren();
  const showDraft=dirty && view!=="edit";
  const file=showDraft ? {...doc,source:draft,...parsedDraft} : doc;
  if(doc?.conflict) {
    warning.append("文件已在外部变更，草稿已保留。请先复制需要保留的内容。",
      button("重新加载磁盘版本",()=>{
        clearTimeout(draftTimer); draftTimer=null;
        edits.delete(doc.path);
        dirty=false; draft=null; editor=null;
        send("reload");
      }));
  } else if(file?.warning) warning.textContent=file.warning;
  warning.hidden=!warning.childNodes.length;
  if(!file) {
    const empty=el("div","选择工作区文件，或点击会话中的文件路径","empty");
    empty.append(button("浏览文件",()=>{aside.hidden=false;browse();search.focus();},"primary"));
    canvas.append(empty);return;
  }
  tools.append(el("span",(file.extension||file.kind).toUpperCase(),"badge"));
  if(view==="edit") { edit(); return; }
  if(showDraft) {
    tools.append(el("small","草稿预览（未保存）"),button("返回编辑",()=>paint("edit")));
    if(!parsedDraft && ["csv","tsv","json","jsonl","ipynb"].includes(doc.extension)) {
      canvas.append(el("div","正在解析草稿…","empty"));
      send("draft.preview",{id:previewId,content:draft});
      return;
    }
  }
  if(file.source!=null) {
    if(file.kind!=="text") {
      const choices=[["preview",file.kind==="json"?"结构":"预览"],["source","源码"]];
      if(file.kind==="json") choices.splice(1,0,["pretty","格式化"]);
      for(const [key,label] of choices) tools.append(button(label,()=>paint(key),key===view?"selected":""));
    }
    if(!file.read_only && !dirty) tools.append(button("编辑",()=>paint("edit")));
    if(view==="source" || view==="pretty" || file.kind==="text") {
      source(view==="pretty"?file.pretty:file.source,file.language,state.anchor);
      return;
    }
  }
  if(showDraft && file.extension==="svg") {
    previewUrl=URL.createObjectURL(new Blob([file.source],{type:"image/svg+xml"}));
    file.file_url=previewUrl;
    file.kind="image";
  }
  render(file);
  if(file.kind==="xlsx") tools.append(el("small","快速查看可显示完整排版"));
}

function decodeText(encoded) {
  return new TextDecoder().decode(Uint8Array.from(atob(encoded),c=>c.charCodeAt(0)));
}

function layout(slot) {
  state.slot=slot;
  panel=slot==="right_panel";
  document.body.classList.toggle("panel",panel);
  $("#slot").textContent=panel?"全宽 ↗":"回到右栏";
  aside.hidden=panel ? !!doc : innerWidth<=630;
}

function updateWorkspace(root) {
  // 焦点切换只刷新目录和搜索，保留正在编辑的文档、选区与媒体。
  state.root=root;
  clearTimeout(treeTimer);
  pending.clear();
  search.value="";
  search.disabled=!root;
  $("#workspace").textContent=root?.split("/").pop() || "工作区";
  if(!aside.hidden) browse();
}

function update(data) {
  if(data.document?.source64) data.document.source=decodeText(data.document.source64);
  if(data.draft64) data.draft=decodeText(data.draft64);
  const layoutChanged=data.slot!==state.slot;
  const reload=layoutChanged || state.root!==data.root || state.hidden!==data.hidden;
  const sameFile=data.document?.path===doc?.path;
  const resume=editor && sameFile;
  const sameRevision=sameFile && data.document?.revision===doc?.revision;
  const pathKey=data.document?.path;
  const job=saves.get(pathKey);
  let local=edits.get(pathKey);
  const syncedSeq=data.syncedSeq??0;
  editSeq=Math.max(editSeq,syncedSeq);
  if(!sameFile) flush();
  if(local && !job && local.revision!==data.document.revision && local.content!==null) {
    // 冲突期间只能更新草稿，不能把新磁盘内容当成旧编辑的保存基线。
    data.document.conflict=true;
    local.revision=data.document.revision;
    local.conflict=true;
    send("draft",{path:pathKey,...local});
  }
  if(local && (job || draftTimer || local.editSeq>syncedSeq || local.conflict)) {
    data.draft=local.content;
  } else if(job) data.draft=job.content;
  else if(local) {
    edits.delete(pathKey);
    local=null;
  } else if(sameRevision && dirty) data.draft=draft;
  relativeImages.clear();
  parsedDraft=null;
  state=data; doc=data.document; draft=data.draft; dirty=draft!=null;
  if(layoutChanged) layout(data.slot);
  $("#hidden").classList.toggle("selected",data.hidden);
  if(panel && doc && !sameFile) aside.hidden=true;
  if(reload) updateWorkspace(data.root);
  for(const row of nav.querySelectorAll("button")) row.classList.toggle("selected",row.title===doc?.path);
  tabStrip();
  const path=$("#path"), footer=$("footer");
  path.replaceChildren(); footer.hidden=!doc;
  if(doc) {
    const crumb=el("span",doc.path.split("/").join(" › ")); crumb.id="crumb"; crumb.title=doc.path;
    path.append(crumb);
    for(const [key,label] of [["clipboard_write","复制路径"],["reveal_in_finder","Finder"],["open_path","系统打开"],["quick_look","快速查看"]])
      path.append(button(label,()=>send(key)));
    footer.textContent=[size(doc.size),doc.width && doc.width+" × "+doc.height,doc.language,
      doc.lines && doc.lines+" 行",doc.encoding,doc.read_only?"只读":"可编辑"].filter(Boolean).join("  ·  ");
  }
  if(resume && (dirty || (local && sameRevision)) && !doc.conflict && !doc.read_only && !$("#warning").childNodes.length && !doc.warning) {
    resetFind();
    return;
  }
  paint(dirty || (resume && doc?.source!=null) ? "edit" : data.anchor && doc?.source!=null ? "source":"preview");
}

let hits=[], hit=-1;
function locate(delta) {
  if(!hits.length) return;
  hit=(hit+delta+hits.length)%hits.length;
  const [node,start,endNode,end]=hits[hit];
  if(node===editor) {
    editor.focus(); editor.setSelectionRange(start,start+query.value.length);
    editor.scrollTop=Math.max(0,editor.value.slice(0,start).split("\n").length*20-editor.clientHeight/2);
  } else {
    const range=new Range();
    range.setStart(node,Math.min(node.length,start));range.setEnd(endNode,end);
    getSelection().removeAllRanges();getSelection().addRange(range);
    node.parentElement.scrollIntoView({block:"center",inline:"nearest"});
  }
  $("#find small").textContent=(hit+1)+" / "+hits.length;
}
query.oninput=()=>{
  hits=[];hit=-1;$("#find small").textContent="0";
  const q=query.value.toLowerCase();
  if(!q) return;
  // 每个代码行按完整文本匹配，再将首尾偏移映射回高亮节点。
  const lines=canvas.querySelectorAll(".row span");
  const blocks=editor ? [editor] : lines.length ? lines : [canvas];
  for(const block of blocks) {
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
  }
  if(!editor) locate(1);
  else $("#find small").textContent=hits.length;
};
const arrows=find.querySelectorAll("button");
arrows[0].onclick=()=>locate(-1);arrows[1].onclick=()=>locate(1);arrows[2].onclick=()=>find.hidden=true;
window.addEventListener("keydown",e=>{
  if((e.metaKey||e.ctrlKey) && e.key.toLowerCase()==="f"){
    e.preventDefault();find.hidden=false;query.focus();query.select();
  } else if((e.metaKey||e.ctrlKey) && e.key.toLowerCase()==="s"){
    e.preventDefault();save();
  } else if(e.key==="Escape") find.hidden=true;
  else if(e.target===query && e.key==="Enter") locate(e.shiftKey?-1:1);
  else if(e.code==="Space" && !e.target.closest("button,input,textarea,select,[contenteditable],video,audio") &&
          (doc?.kind==="binary" || doc?.warning)) {e.preventDefault();send("quick_look");}
});
function theme(value) {
  if(!value) return;
  for(const name of ["dark","light"]) document.documentElement.classList.toggle(name,value===name);
}
window.addEventListener("themechange",e=>theme(e.detail.theme));
window.addEventListener("motionchange",e=>document.documentElement.dataset.motion=e.detail.motion_mode);
window.addEventListener("pagehide",()=>{ flush(); disposePicture?.(); releasePreviewUrl(); });
if(bridge) {
  bridge.on("webview.message",({payload:m})=>{
    switch(m.type) {
      case "state": update(m);break;
      case "workspace": updateWorkspace(m.root);break;
      case "layout":
        layout(m.slot);
        if(!aside.hidden) browse();
        break;
      case "save.result": saveResult(m);break;
      case "draft.preview":
        if(m.id===previewId && m.path===doc?.path && dirty) {
          parsedDraft={warning:null,...m.document};
          paint("preview");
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
  bridge.ready().then(init=>{theme(init.app.theme);send("ready");}).catch(e=>notice(e.message));
} else notice("请在 Tether 中打开文件预览");
