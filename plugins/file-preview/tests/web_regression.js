"use strict";

// 在 Node 内执行实际前端脚本，用最小 DOM 和消息桥模拟宿主时序。
const fs = require("node:fs");
const vm = require("node:vm");
const path = require("node:path");
const {resolveObjectURL} = require("node:buffer");
const assert = require("node:assert/strict");

class Element {
  constructor(tag) {
    this.tag=tag;
    this.offsetWidth=25;
    this.clientWidth=720;
    this.style={setProperty(name,value){this[name]=value;}};
    this.dataset={};
    this.childNodes=[];
    this.classes=new Set();
    this.classList={
      add:name=>this.classes.add(name),remove:name=>this.classes.delete(name),
      toggle:(name,on)=>on?this.classes.add(name):this.classes.delete(name)
    };
    this.isConnected=true;
    this.value="";
  }
  set textContent(value) { this.childNodes=value===""?[]:[String(value)]; }
  get textContent() { return this.childNodes.map(node=>node.textContent??node).join(""); }
  setAttribute(name,value) { this[name]=value; }
  append(...nodes) {
    for(const node of nodes) {
      if(node instanceof Element) {
        if(node.parentNode) node.remove();
        node.parentNode=this;
      }
      this.childNodes.push(node);
    }
  }
  replaceChildren(...nodes) {
    for(const child of this.childNodes) if(child instanceof Element) child.parentNode=null;
    this.childNodes=[];
    this.append(...nodes);
  }
  setPointerCapture(id) { this.pointerId=id; }
  querySelectorAll(name) { return name==="button"?[new Element(),new Element(),new Element()]:[]; }
  get children() { return this.childNodes; }
  get firstChild() { return this.childNodes[0]; }
  get lastChild() { return this.childNodes.at(-1); }
  prepend(node) { this.childNodes.unshift(node); }
  remove() { this.parentNode.childNodes.splice(this.parentNode.childNodes.indexOf(this),1); }
  setSelectionRange(start,end,direction="none") {
    this.selectionStart=start;this.selectionEnd=end;this.selectionDirection=direction;
  }
  focus() {}
  scrollIntoView() {}
}

const elements=new Map();
const sent=[];
let message, sequence=0;
const context=vm.createContext({
  undoFrames:process.argv.includes("--undo-refresh") ? JSON.parse(fs.readFileSync(0,"utf8")) : null,
  assert, sent, Blob, URL, atob, btoa, TextEncoder, TextDecoder, resolveObjectURL, setTimeout,clearTimeout, innerWidth:880, NodeFilter:{SHOW_TEXT:4},
  requestAnimationFrame:fn=>fn(),
  ResizeObserver:class {
    constructor(callback) { this.callback=callback; }
    observe(stage) { stage.observer=this; }
    disconnect() { this.disconnected=true; }
  },
  document:{
    body:new Element(), documentElement:new Element(), fonts:new Set(),
    createElement:tag=>new Element(tag),createElementNS:(_,tag)=>new Element(tag),createTreeWalker:()=>({nextNode:()=>null}),
    querySelector:name=>{
      if(!elements.has(name)) elements.set(name,new Element(name));
      return elements.get(name);
    }
  },
  window:{
    listeners:new Map(),
    addEventListener(name,callback){
      this[name]=callback;
      if(!this.listeners.has(name)) this.listeners.set(name,[]);
      this.listeners.get(name).push(callback);
    },
    dispatch(name,detail){
      for(const fn of this.listeners.get(name)??[]) fn({detail});
    },
    tether:{
      postMessage(frame){ sent.push(frame); return Promise.resolve(); },
      invoke:()=>Promise.resolve({}),
      ready:()=>new Promise(()=>{}),
      on(event,fn){ message=fn; }
    }
  },
  deliver:payload=>message({payload:{scope:"command:a",stateSeq:++sequence,...payload}})
});
for(const file of ["web/icons.js","web/render.js","web/sidebar.js","web/diff.js","web/app.js"]) {
  vm.runInContext(fs.readFileSync(path.resolve(__dirname,"..",file),"utf8"),context,{filename:file});
}
vm.runInContext(`
function stateFor(name,source,revision=1,kind="text") {
  const path="/root/"+name;
  return {type:"state",slot:"right_panel",root:"/root",tabs:[{name,path}],draft:null,
    document:{name,path,source,revision,kind,size:source?.length??0,extension:name.split(".").pop(),read_only:false}};
}
// 撤销已同步后，下一帧可能同时带来新的磁盘版本。
deliver(undoFrames?.initial ?? stateFor("synced.py","old"));
paint("edit");
editor.value="temporary"; editor.oninput(); flush();
editor.value="old"; editor.oninput(); flush();
const cleared=sent.at(-1);
assert.equal(cleared.type,"draft");
assert.equal(cleared.content,null);
const refreshed=undoFrames?.refreshed ?? {...stateFor("synced.py","external",2),syncedSeq:cleared.editSeq};
assert.equal(refreshed.syncedSeq,cleared.editSeq);
deliver(refreshed);
assert.equal(doc.revision,2);
assert.equal(editor.value,"external");
assert.equal(dirty,false);
const beforeSave=sent.length;
save();
assert.equal(sent.length,beforeSave,"无本地修改时不应发送保存请求");
`,context);
if(context.undoFrames) process.exit(0);

vm.runInContext(`
{
  const base=lastStateSeq;
  deliver({...stateFor("old.py","old"),stateSeq:base+1});
  deliver({type:"layout",stateSeq:base+3,slot:"command_tab"});
  deliver({...stateFor("new.py","new"),stateSeq:base+2});
  assert.equal(doc.name,"new.py");
  assert.equal(state.slot,"command_tab");
  deliver({type:"workspace",stateSeq:base+5,root:"/new-root"});
  deliver({...stateFor("new.py","new"),stateSeq:base+4,draft:"late",syncedSeq:3});
  assert.equal(editor.value,"late");
  assert.equal(state.root,"/new-root");
  assert.equal(state.slot,"right_panel");
  deliver({...stateFor("new.py","new"),stateSeq:base+6,draft:"latest",syncedSeq:4});
  deliver({type:"layout",stateSeq:base+5,slot:"command_tab"});
  deliver({type:"workspace",stateSeq:base+5,root:"/stale"});
  assert.equal(state.slot,"right_panel");
  assert.equal(state.root,"/root");
  assert.equal(editor.value,"latest");
}
`,context);

vm.runInContext(`
const groupFile=stateFor("group.py","from B");
groupFile.tabs[0].workspace_id="B";
deliver(groupFile);
paint("edit");
editor.value="unsaved B"; editor.oninput();
const groupEditor=editor;
aside.hidden=false;
section="files";search.value="group";
browse();
const oldRequest=sent.at(-1);
deliver({type:"workspace",root:"/command-A"});
assert.equal($("#workspace").textContent,"command-A");
assert.equal(search.value,"");
assert.equal(sent.at(-1).type,"browse");
assert.equal(sent.at(-1).query,"");
deliver({type:"tree",id:oldRequest.id,items:[{name:"stale",path:"/root/stale"}]});
assert.doesNotMatch(nav.textContent,/stale/);
deliver({type:"workspace",root:null});
assert.equal(search.disabled,true);
assert.match(nav.textContent,/没有工作区/);
assert.equal(editor,groupEditor);
assert.equal(editor.value,"unsaved B");
assert.equal(state.tabs[0].workspace_id,"B");
flush();
assert.equal(sent.at(-1).content,"unsaved B");
deliver({...groupFile,root:null,tabs:[{...groupFile.tabs[0],workspace_id:null}],
  document:{...groupFile.document,read_only:true},draft:"unsaved B"});
assert.equal(editor.readOnly,true);
assert.equal(editor.value,"unsaved B");
assert.doesNotMatch(tools.textContent,/保存/);
const readOnlyCount=sent.length;
save();
assert.equal(sent.length,readOnlyCount);
`,context);

vm.runInContext(`
deliver(stateFor("a.py","start"));
assert.equal(editor.value,"start");
assert.equal($("#changes").hidden,true);
editor.value="first"; editor.oninput();
assert.equal($("#changes").hidden,false);
save();
const req=sent.at(-1);
assert.equal(req.type,"save");
editor.value="first plus"; editor.oninput();
const input=editor;
deliver({type:"layout",slot:"command_tab"});
assert.equal(editor,input);
deliver({type:"layout",slot:"right_panel"});
assert.equal(editor,input);
const result={type:"save.result",ok:true,path:req.path,baseRevision:1,revision:2,savingSeq:req.savingSeq};
deliver({...result,savingSeq:0});
assert.equal(doc.revision,1);
deliver(result);
assert.equal(sent.at(-1).type,"draft");
assert.equal(sent.at(-1).revision,2);
assert.equal(sent.at(-1).content,"first plus");
deliver(stateFor("a.py","first",2));
assert.equal(editor,input);
assert.equal(editor.value,"first plus");
assert.equal(dirty,true);
save();
const second=sent.at(-1);
assert.equal(second.revision,2);
assert.ok(second.savingSeq>req.savingSeq);
deliver({...result,baseRevision:2,revision:3,savingSeq:second.savingSeq});
deliver(stateFor("a.py","first plus",3));
assert.equal(dirty,false);
query.value="first";
query.oninput();
assert.equal(hits.length,1);
deliver({...stateFor("range.py",Array(25).fill("abcd").join("\\n")),anchor:{line:12,column:3,end:20}});
assert.equal(editor.selectionStart,57);
assert.equal(canvas.firstChild.children.filter(row=>row.classes.has("target")).length,9);
const anchored=editor;
for(const revision of [1,2]) {
  editor.value+="!";editor.oninput();
  editor.setSelectionRange(6,32,"backward");
  editor.scrollTop=110;editor.onscroll();
  save();
  const saved=sent.at(-1);
  assert.equal(saved.type,"save");
  deliver({type:"save.result",ok:true,path:saved.path,baseRevision:revision,revision:revision+1,savingSeq:saved.savingSeq});
  deliver({...stateFor("range.py",saved.content,revision+1),syncedSeq:saved.savingSeq});
  assert.equal(editor,anchored);
  assert.deepEqual([editor.selectionStart,editor.selectionEnd,editor.selectionDirection,editor.scrollTop],
    [6,32,"backward",110]);
}
paint("edit");
assert.equal(editor.scrollTop,110);
assert.equal(canvas.firstChild.children.some(row=>row.classes.has("target")),false,"同页重绘不应重放行号导航");
deliver({...stateFor("range.py",editor.value,3),anchor:{line:12,column:3,end:20}});
assert.equal(editor.selectionStart,57,"重新打开同一链接仍应导航");
deliver({...stateFor("empty.py",""),anchor:{line:100,column:300,end:111}});
assert.equal(hits.length,0);
assert.equal(hit,-1);
assert.equal(query.value,"");
assert.equal($("#find small").textContent,"");
assert.equal(canvas.childNodes[0].childNodes.length,1);
assert.ok(canvas.childNodes[0].childNodes[0].classes.has("target"));
assert.equal(canvas.scrollLeft,0);
face={}; document.fonts.add(face);
paint("source");
assert.equal(document.fonts.size,0);

deliver(stateFor("readme.md","# Saved",1,"markdown"));
paint("edit");
editor.value="# Draft"; editor.oninput(); flush(); paint("preview");
assert.match(canvas.textContent,/Draft/);
assert.equal($("#changes").hidden,false);
deliver(stateFor("a.html","saved",1,"html"));
paint("edit");
editor.value="<p>draft</p>"; editor.oninput(); flush(); paint("preview");
const draftRequest=sent.at(-1);
assert.equal(draftRequest.type,"html.draft");
assert.match(draftRequest.content,/draft/);
deliver({type:"html.draft",id:draftRequest.id,url:"tether-plugin://file-preview/_html/test/index.html"});
assert.equal(canvas.childNodes[0].src,"tether-plugin://file-preview/_html/test/index.html");
assert.equal(canvas.childNodes[0].srcdoc,undefined);
assert.equal(canvas.childNodes[0].sandbox,"allow-scripts");
const jsonFile=stateFor("pretty.json",'{"x":1}',1,"json");
jsonFile.document.data={x:1};
jsonFile.document.pretty=JSON.stringify(jsonFile.document.data,null,2);
deliver(jsonFile);
paint("pretty");
const cleanPretty=sent.length;
save();
assert.equal(sent.length,cleanPretty,"格式化预览不能改写磁盘原文");
paint("edit");
editor.value='{"x":2}';editor.oninput();
$("#discard").onclick();
assert.equal(sent.at(-1).type,"reload");
deliver(jsonFile);
paint("edit");
assert.equal(editor.value,jsonFile.document.source);
editor.value='{"broken":';editor.oninput();flush();
tools.childNodes.find(node=>node.className==="segment").children[1].onclick();
const invalidPretty=sent.at(-1);
assert.equal(invalidPretty.type,"draft.preview");
deliver({...invalidPretty,document:{kind:"text",warning:"JSON error"}});
assert.equal(activeView,"edit");
assert.equal(editor.value,invalidPretty.content);
assert.equal(editor.readOnly,false);
assert.doesNotMatch(tools.textContent,/格式化/);
assert.match($("#warning").textContent,/JSON error/);
assert.equal(doc.pretty,JSON.stringify({x:1},null,2),"磁盘基线应保留以支持放弃草稿");
editor.value='{"fixed":2}';editor.oninput();flush();paint("preview");
const fixed=sent.at(-1);
const formatted=JSON.stringify({fixed:2},null,2);
deliver({...fixed,document:{kind:"json",pretty:formatted,data:{fixed:2}}});
paint("pretty");
assert.equal(editor.value,formatted);
assert.equal(editor.readOnly,true);
assert.equal($("#warning").hidden,true);
deliver(stateFor("a.json","{}",1,"text"));
paint("edit");
editor.value="{";editor.oninput();flush();paint("preview");
const parse=sent.at(-1);
assert.equal(parse.content,"{");
deliver({...parse,document:{kind:"text",warning:"JSON error"}});
assert.match($("#warning").textContent,/JSON error/);
tools.childNodes.find(node=>node.className==="segment").lastChild.onclick();
assert.equal(editor.value,"{");

deliver(stateFor("note.md","![a](pic.png)",1,"markdown"));
const img=sent.at(-1);
assert.equal(img.type,"image");
deliver({type:"image",id:img.id,url:"tether-plugin://file-preview/_file/test"});
paint("source");paint("preview");
assert.equal(sent.filter(x=>x.type==="image").length,1);
browse(nav,"src");
const treeReq=sent.at(-1);
deliver({type:"tree",id:treeReq.id,error:"目录不可用"});
assert.match(nav.textContent,/目录不可用/);
assert.doesNotMatch(nav.textContent,/正在读取/);
nav.childNodes[1].onclick();
assert.equal(sent.at(-1).directory,"src");
assert.notEqual(sent.at(-1).id,treeReq.id);

// 保存冲突回执和 state 都可能在标签切换前到达，校验发给后端的版本和内容。
deliver(stateFor("conflict.py","disk"));
paint("edit");
editor.value="A";editor.oninput();save();
const pendingSave=sent.at(-1);
editor.value="AB";editor.oninput();
deliver({type:"save.result",ok:false,path:pendingSave.path,baseRevision:1,revision:2,
  savingSeq:pendingSave.savingSeq,conflict:true,error:"外部变更"});
const synced=sent.at(-1);
assert.equal(synced.type,"draft");
assert.equal(synced.revision,2);
assert.equal(synced.content,"AB");
assert.match($("#warning").textContent,/外部变更/);
deliver({type:"layout",slot:"command_tab"});
assert.equal(editor.value,"AB");
assert.ok(!$("#warning").hidden);
deliver({type:"layout",slot:"right_panel"});
const conflict=stateFor("conflict.py","external",2);
conflict.document.conflict=true;
deliver({...conflict,draft:"A",syncedSeq:pendingSave.savingSeq});
assert.equal(editor.value,"AB");
assert.match($("#warning").textContent,/外部变更/);
deliver(stateFor("other.py","B"));
deliver({...conflict,draft:synced.content,syncedSeq:synced.editSeq});
assert.equal(editor.value,"AB");
const count=sent.length;
save();
assert.equal(sent.length,count);

// 撤销仍在防抖期时，旧草稿不能覆盖编辑器，保存消息必须来自输入框。
deliver(stateFor("undo.py","original"));
paint("edit");
editor.value="old draft";editor.oninput();flush();
const oldDraft=sent.at(-1);
editor.value="original";editor.oninput();
assert.equal(dirty,false);
deliver({...stateFor("undo.py","original"),draft:"old draft",syncedSeq:oldDraft.editSeq});
assert.equal(editor.value,"original");
assert.equal(draft,null);
save();
const undoSave=sent.at(-1);
assert.equal(undoSave.type,"save");
assert.equal(undoSave.content,editor.value);
assert.equal(draftTimer,null);
deliver({type:"save.result",path:undoSave.path,baseRevision:1,revision:2,
  ok:true,savingSeq:undoSave.savingSeq});

const svg=stateFor("sample.svg","<svg/>",1,"image");
svg.document.file_url="tether-plugin://file-preview/_file/saved";
deliver(svg);
paint("edit");
editor.value="<svg><circle/></svg>";editor.oninput();flush();paint("preview");
const firstBlob=canvas.childNodes[0].childNodes[0].src;
assert.match(firstBlob,/^blob:/);
assert.equal(resolveObjectURL(firstBlob).type,"image/svg+xml");
assert.equal(resolveObjectURL(firstBlob).size,new Blob([draft]).size);
paint("source");
assert.equal(resolveObjectURL(firstBlob),undefined);
paint("preview");
const secondBlob=canvas.childNodes[0].childNodes[0].src;
assert.notEqual(firstBlob,secondBlob);
deliver(stateFor("invalid.ipynb","{}"));
assert.equal(resolveObjectURL(secondBlob),undefined);
paint("edit");
editor.value='{"cells":null}';editor.oninput();flush();paint("preview");
const notebook=sent.at(-1);
assert.match(canvas.textContent,/正在解析/);
deliver({...notebook,document:{kind:"text",warning:"Notebook 的 cells 应为数组"}});
assert.doesNotMatch(canvas.textContent,/正在解析/);
assert.match($("#warning").textContent,/cells/);
tools.childNodes.find(node=>node.className==="segment").lastChild.onclick();
assert.equal(editor.value,'{"cells":null}');

deliver(stateFor("later.md","![a](missing.png)",1,"markdown"));
const missing=sent.at(-1);
deliver({type:"image",id:missing.id,url:null});
assert.equal(relativeImages.has("missing.png"),false);
paint("source");paint("preview");
const retry=sent.at(-1);
assert.equal(retry.type,"image");
assert.notEqual(retry.id,missing.id);
deliver({type:"image",id:retry.id,url:"tether-plugin://file-preview/_file/found"});
assert.match(relativeImages.get("missing.png").url,/found$/);
clearTimeout(toastTimer);
`,context);

vm.runInContext(`
const png=stateFor("fit.png",null,1,"image");
png.document.file_url="tether-plugin://file-preview/_file/picture";
deliver(png);
const stage=canvas.childNodes[0], pictureNode=stage.childNodes[0];
const zoom=canvas.lastChild.childNodes.find(n=>n.tag==="small");
const control=label=>[...tools.childNodes,...canvas.lastChild.childNodes].find(n=>n.title===label);
pictureNode.onerror();
assert.match($("#notice").textContent,/图片无法载入/);
Object.assign(stage,{clientWidth:24,clientHeight:16});
Object.assign(pictureNode,{naturalWidth:1000,naturalHeight:800});
pictureNode.onload();
assert.ok($("#notice").hidden);
assert.equal($("#notice").textContent,"");
notice("其他提示");
pictureNode.onload();
assert.equal($("#notice").textContent,"其他提示");
assert.equal(zoom.textContent,"");
Object.assign(stage,{clientWidth:524,clientHeight:424});
stage.observer.callback();
assert.equal(zoom.textContent,"50%");
Object.assign(stage,{clientWidth:824,clientHeight:664});
stage.observer.callback();
assert.equal(zoom.textContent,"80%");
control("1:1").onclick();
stage.onwheel({preventDefault(){},deltaY:-Math.log(2.23)/.002});
assert.equal(zoom.textContent,"223%");
assert.equal(pictureNode.style.width,"2230px");
pictureNode.onpointerdown({pointerId:1,clientX:30,clientY:45});
pictureNode.onpointermove({clientX:50,clientY:39});
assert.equal(pictureNode.style.transform,"translate(20px,-6px)");
pictureNode.onlostpointercapture();
assert.match(stage.lastChild.textContent,/223%/);
deliver({type:"layout",slot:"command_tab"});
Object.assign(stage,{clientWidth:324,clientHeight:264});
stage.observer.callback();
assert.equal(zoom.textContent,"223%");
assert.equal(canvas.childNodes[0],stage);
control("适应").onclick();
assert.equal(zoom.textContent,"30%");
control("1:1").onclick();
stage.observer.callback();
assert.equal(zoom.textContent,"100%");
pictureNode.onerror();
deliver(stateFor("next.txt","hello"));
assert.equal($("#notice").textContent,"");
assert.ok($("#notice").hidden);
assert.equal(stage.observer.disconnected,true);
assert.equal(pictureNode.onload,null);
assert.equal(pictureNode.onerror,null);
`,context);

vm.runInContext(`
{
  const a="command:first", b="command:second";
  const file=scope=>({...stateFor("same.py","base"),scope});
  deliver(file(a));
  editor.value="A saved"; editor.oninput(); window.blur();
  assert.equal(sent.at(-1).type,"draft");
  assert.equal(sent.at(-1).scope,a);
  assert.equal(draftTimer,null);
  save();
  const jobA=sent.at(-1);
  assert.equal(jobA.scope,a);
  editor.value="A newer"; editor.oninput();
  deliver({type:"sync_draft",scope:a,id:42});
  const ack=sent.at(-1);
  assert.equal(ack.type,"sync_draft.ack");
  assert.equal(ack.scope,a);
  assert.equal(ack.entries.length,1);
  assert.equal(ack.entries[0].content,"A newer");
  assert.ok(ack.entries[0].editSeq>jobA.savingSeq);
  assert.equal(draftTimer,null);
  treeOpen=true;
  aside.hidden=false;
  search.value="first"; browse();
  const stale=sent.at(-1);
  query.value="first"; find.hidden=false;
  const oldSeq=lastStateSeq;
  deliver(file(b));
  assert.equal(search.value,"");
  assert.ok(find.hidden);
  assert.equal(query.value,"");
  assert.equal(sent.at(-1).type,"index");
  assert.equal(sent.at(-1).scope,b);
  deliver({type:"tree",id:stale.id,items:[{name:"stale",path:"/root/stale"}]});
  assert.doesNotMatch(nav.textContent,/stale/);
  assert.equal(editor.value,"base");
  assert.equal($("#save").disabled,false);
  editor.value="B unsaved"; editor.oninput();
  deliver({type:"save.result",scope:a,path:jobA.path,baseRevision:1,revision:2,
    savingSeq:jobA.savingSeq,ok:true});
  assert.equal(sent.at(-1).scope,a);
  assert.equal(sent.at(-1).content,"A newer");
  assert.equal(state.tabs[0].dirty,undefined);
  deliver({...file(a),stateSeq:oldSeq});
  deliver({type:"layout",scope:b,slot:"command_tab",stateSeq:oldSeq});
  deliver({type:"workspace",scope:a,root:"/wrong"});
  assert.equal(state.scope,b);
  assert.equal(state.slot,"right_panel");
  assert.equal(state.root,"/root");
  assert.equal(editor.value,"B unsaved");
  deliver({...stateFor("same.py","A saved",2),scope:a});
  const flushed=sent.filter(m=>m.type==="draft").at(-1);
  assert.equal(flushed.scope,b);
  assert.equal(flushed.content,"B unsaved");
  assert.equal(editor.value,"A newer");
  deliver({type:"scope.evict",scope:b});
  deliver(file(b));
  assert.equal(editor.value,"base");
  treeOpen=undefined;
}
`,context);

vm.runInContext(`
{
  const fresh={...stateFor("src/close.py","line"),scope:"command:panel",slot_op_id:9};
  deliver({...fresh,slot:"command_tab"});
  assert.ok(!aside.hidden && $("#opened").textContent.includes("已打开"));
  deliver({...fresh});
  assert.ok(aside.hidden && backdrop.hidden);
  $("#tree").onclick();
  assert.ok(!aside.hidden && !backdrop.hidden);
  backdrop.onclick();
  assert.ok(aside.hidden && backdrop.hidden);
  editor.value="line\\nnext";
  editor.setSelectionRange(7,7);
  editor.oninput();
  assert.equal($("#cursor").textContent,"行 2，列 3");
  assert.equal($("#crumb").textContent,"src  ›  close.py");
  const before=sent.length;
  $("#close").onclick();
  assert.deepEqual(sent.slice(before).map(m=>m.type).join(","),"draft,close_panel");
  const close=sent.at(-1);
  assert.equal(close.scope,fresh.scope);
  assert.equal(close.stateSeq,lastStateSeq);
  assert.equal(close.slot,"right_panel");
  assert.equal(close.slot_op_id,9);
  deliver({type:"sync_draft",scope:fresh.scope,id:-5});
  assert.equal(sent.at(-1).entries[0].content,editor.value);
  const closeFile=switcher.firstChild.lastChild;
  closeFile.onclick({currentTarget:closeFile});
  assert.equal(sent.at(-1).type,"sync_draft.ack");
  closeFile.onclick();
  assert.equal(sent.at(-1).type,"close");
  assert.equal(sent.at(-1).discard,true);

  const originalEditor=editor;
  readingScale.lastChild.onclick();
  assert.equal(canvas.style["--scale"],1.1);
  assert.equal(findAction.parentNode,actions);
  assert.ok(document.body.classes.has("is-panel"));
  deliver({type:"layout",scope:fresh.scope,slot:"command_tab",slot_op_id:10});
  assert.ok(document.body.classes.has("is-tab") && !aside.hidden);
  assert.equal(editor,originalEditor);
  assert.equal(editor.selectionStart,7);
  assert.equal(findAction.parentNode,actions);
  percentage.onclick();
  assert.equal(canvas.style["--scale"],1);
  const bar=$("main"), filter=el("input",null,"filter"), pager=el("div",null,"pager");
  filter.value="active"; filter.offsetWidth=94; pager.offsetWidth=146;
  tools.replaceChildren(filter,pager);
  bar.clientWidth=230;
  toolbar();
  assert.equal(filter.parentNode,menu);
  assert.equal(pager.parentNode,tools);
  assert.equal(findAction.parentNode,actions);
  bar.clientWidth=720;
  arrange();
  assert.equal(filter.parentNode,tools);
  assert.equal(filter.value,"active");
  assert.equal(findAction.parentNode,actions);

}
`,context);

vm.runInContext(`
{
  const review=stateFor("work.js","let a = 2;\\nkeep\\nnew");
  review.mode="diff";review.document.change="M";
  review.document.original="let a = 1;\\nkeep\\nold";
  deliver(review);
  assert.equal(hunks.length,2);
  assert.equal(diffStats.textContent,"+2−2");
  assert.equal(diffCounter.textContent,"1/2");
  jumpHunk(1);assert.equal(diffCounter.textContent,"2/2");
  const changed=canvas.firstChild.children.find(e=>e.className==="diff-cell add").lastChild;
  assert.equal(changed.contentEditable,"plaintext-only");
  assert.ok(changed.children.some(child=>child.tag==="mark"));
  changed.innerText="let a = 3;";
  changed.oninput();flush();
  assert.equal(sent.at(-1).content,"let a = 3;\\nkeep\\nnew");
  paint("edit");assert.equal(editor.value,sent.at(-1).content);
  editor.value+="!";editor.oninput();flush();paint("diff");
  assert.match(canvas.textContent,/new!/);
  const originalGrid=canvas.firstChild;
  deliver({type:"layout",slot:"command_tab"});
  assert.equal(canvas.firstChild,originalGrid);
  assert.ok(canvas.firstChild.className.includes("dual"));
  save();
  const job=sent.at(-1);
  assert.equal(job.content,"let a = 3;\\nkeep\\nnew!");
  deliver({type:"save.result",scope:job.scope,path:job.path,savingSeq:job.savingSeq,
           baseRevision:job.revision,revision:2,ok:true});
  assert.equal(dirty,false);
  const gone=stateFor("gone.txt","",1,"deleted");
  Object.assign(gone.document,{original:"old",change:"D",read_only:true});
  deliver(gone);
  assert.equal(diffStats.textContent,"+0−1");
  assert.equal(canvas.firstChild.lastChild.lastChild.contentEditable,undefined);
  const pkg=stateFor("sample.dmg",null,1,"binary");
  deliver(pkg);
  assert.match(canvas.textContent,/macOS 磁盘映像/);
  assert.doesNotMatch(canvas.textContent,/十六进制/);
  assert.equal($("#toolbar").hidden,true);
  assert.equal(actions.children.length,5);
  assert.equal(actions.parentNode,$("#primary"));
}
`,context);

vm.runInContext(`
{
  const topic = id => "view:plugin:room:topic:"+id;
  const demo = id => {
    const data=stateFor("demo.js","const first = 3");
    data.scope=topic(id);
    Object.assign(data.document,{original:"const sample = 3",change:"M"});
    return data;
  };
  deliver(demo("A"));
  tools.firstChild.firstChild.onclick();
  tools.children.find(node=>node.className==="segment layouts").lastChild.onclick();
  assert.equal(sent.at(-1).type,"tab.view");
  assert.equal(sent.at(-1).diffLayout,"split");
  deliver({type:"scope.leave",scope:topic("A")});
  deliver(demo("B"));
  assert.equal(activeView,"edit");
  deliver(demo("A"));
  assert.equal(activeView,"diff");
  assert.ok(canvas.firstChild.className.includes("dual"));
  deliver({type:"scope.evict",scope:topic("A")});
  deliver(demo("A"));
  assert.equal(activeView,"edit");
  const large=stateFor("large.html",null,1,"html");
  Object.assign(large.document,{large:true,read_only:true,change:"M",file_url:"tether-plugin://file-preview/_html/test/index.html"});
  deliver(large);
  assert.equal(canvas.firstChild.src,large.document.file_url);
  assert.doesNotMatch(tools.firstChild.textContent,/对比/);
  tools.firstChild.lastChild.onclick();
  const msg=sent.at(-1);
  assert.equal(msg.type,"html.source");
  deliver({...msg,source64:btoa("<!doctype html>")});
  assert.equal(canvas.firstChild.tag,"pre");
  assert.match(canvas.textContent,/doctype/);
  assert.match($("#warning").textContent,/512 KiB/);
  tools.firstChild.firstChild.onclick();
  assert.equal(canvas.firstChild.src,large.document.file_url);
}
`,context);

context.setImmediate=setImmediate;
vm.runInContext(`
(async()=>{
  const errors=new Set([3]);
  let count=4;
  globalThis.fetch=async url=>{
    const page=Number(url.split("page=")[1]);
    return {ok:!errors.has(page),status:errors.has(page)?422:200,
      headers:{get:()=>String(count)},blob:async()=>new Blob([String(page)])};
  };
  const pdf=stateFor("multi.pdf",null,1,"pdf");
  pdf.document.file_url="tether-plugin://file-preview/_file/multi";
  deliver(pdf);
  await new Promise(setImmediate);
  const prev=control("上一页"),next=control("下一页"),retry=control("重试"),skip=control("跳过");
  await next.onclick();
  const secondPage=canvas.childNodes[0].src;
  await next.onclick();
  assert.equal(canvas.childNodes[0].src,secondPage);
  assert.ok($("#notice").textContent.includes("第 3 页无法绘制，仍显示 2 / 4"));
  assert.ok(!prev.disabled && !next.disabled && !retry.hidden && !skip.hidden);
  await skip.onclick();
  assert.ok(next.disabled && !prev.disabled);
  await prev.onclick();
  assert.equal(retry.hidden,false);
  errors.clear();
  await retry.onclick();
  assert.equal(retry.hidden,true);
  assert.ok(!prev.disabled && !next.disabled);
  await prev.onclick();
  assert.ok(tools.textContent.includes("2 / 4"));
  errors.add(1);
  count=3;
  for(const label of ["跳过","下一页"]) {
    deliver(stateFor("empty.txt",""));
    deliver(pdf);
    await new Promise(setImmediate);
    assert.match($("#notice").textContent,/第 1 页无法绘制，共 3 页/);
    assert.ok(!control("跳过").hidden && !control("下一页").disabled);
    assert.ok(control("上一页").disabled);
    await control(label).onclick();
    assert.ok(tools.textContent.includes("2 / 3"));
    assert.equal(await resolveObjectURL(canvas.childNodes[0].src).text(),"2");
  }
  deliver(stateFor("end.txt","done"));
})()
`,context).catch(error=>{console.error(error);process.exitCode=1;});

// 可选真浏览器回归：安装 playwright-core 和 Chromium 后使用 node tests/web_regression.js --layout。
vm.runInContext(`
const markup=fs.readFileSync(path.resolve(__dirname,"../web/index.html"),"utf8");
const shell=markup.indexOf('class="fp-canvas-shell"');
assert.ok(markup.indexOf('id="warning"')<shell && shell<markup.indexOf('id="find"'));
assert.ok(markup.indexOf('id="find"')<markup.indexOf('id="canvas"'));
assert.match(markup,/id="expand"/);
const css=fs.readFileSync(path.resolve(__dirname,"../web/style.css"),"utf8");
for(const token of [
  "--tether-accent","--tether-accent-fg","--tether-accent-text",
  "--tether-tint-canvas","--tether-tint-island","--tether-tint-soft",
  "--tether-tint-selected","--tether-border-highlight","--tether-shadow-card"
]) {
  assert.ok(css.includes(token),"style.css 缺少变量 "+token);
}
window.dispatch("appearancechange",{
  theme:"dark",
  accent_hex:"#2A6F97",
  motion_mode:"crisp",
  reduce_motion:true,
  tokens:{
    "--tether-accent":"#70bce5",
    "--tether-accent-fg":"#141414",
    "--tether-accent-text":"#89d0f5",
    "--tether-tint-canvas":"#15181b",
    "--tether-tint-island":"#1d2226",
    "--tether-tint-soft":"#22292f",
    "--tether-tint-selected":"#233846",
    "--tether-border-highlight":"#3a5568",
    "--tether-shadow-card":"0 2px 8px rgba(0,0,0,0.400)"
  }
});
assert.ok(document.documentElement.classes.has("dark"));
assert.ok(!document.documentElement.classes.has("light"));
assert.equal(document.documentElement.dataset.motion,"crisp");
assert.equal(document.documentElement.dataset.accent,"#2A6F97");
assert.equal(document.documentElement.style["--tether-tint-canvas"],"#15181b");
assert.equal(document.documentElement.style["--tether-accent-text"],"#89d0f5");
assert.equal(document.documentElement.style["--tether-border-highlight"],"#3a5568");
assert.equal(document.documentElement.style["--tether-shadow-card"],"0 2px 8px rgba(0,0,0,0.400)");
window.dispatch("themechange",{theme:"light"});
assert.ok(document.documentElement.classes.has("light"));
assert.ok(!document.documentElement.classes.has("dark"));
window.dispatch("motionchange",{motion_mode:"lively",reduce_motion:false});
assert.equal(document.documentElement.dataset.motion,"lively");
`,Object.assign(context,{fs,path,__dirname}));

if(process.argv.includes("--layout")) (async()=>{
  const {chromium}=require("playwright-core");
  const browser=await chromium.launch({executablePath:process.env.CHROMIUM_PATH});
  try {
    const page=await browser.newPage({viewport:{width:430,height:740}});
    await page.addInitScript(()=>{
      window.tether={
        ready:()=>new Promise(()=>{}),postMessage:()=>Promise.resolve(),
        on:(_,receive)=>window.deliver=payload=>receive({payload})
      };
    });
    await page.goto(require("node:url").pathToFileURL(path.resolve(__dirname,"../web/index.html")).href);
    const first='const n = 42; // '+('wrap long comments 0123456789 ').repeat(9);
    const source=first+'\n\tprint("second line")\n'+'// next line\n'.repeat(40);
    const file={name:"wrap.js",path:"/root/wrap.js",kind:"text",source,size:source.length,
      revision:1,extension:"js",language:"javascript",read_only:false};
    const frame={type:"state",scope:"command:a",stateSeq:1,root:"/root",slot:"right_panel",document:file,tabs:[file]};
    await page.evaluate(frame=>window.deliver(frame),frame);
    const input=page.locator("textarea");
    const metrics=await input.evaluate(field=>{
      const mirror=document.querySelector(".source");
      const properties=["fontFamily","fontSize","fontStyle","fontWeight","lineHeight","letterSpacing","tabSize"];
      const style=getComputedStyle(field);
      return {
        mismatch:[...mirror.querySelectorAll("i")].some(token=>properties.some(p=>getComputedStyle(token)[p]!==style[p])),
        widthDelta:mirror.clientWidth-mirror.querySelector("b").offsetWidth-field.clientWidth,
        heightDelta:mirror.scrollHeight-field.scrollHeight,
        wrapped:mirror.firstChild.offsetHeight>parseFloat(style.lineHeight)
      };
    });
    assert.deepEqual(metrics,{mismatch:false,widthDelta:0,heightDelta:0,wrapped:true});
    // 从实际绘制的字符计算命中坐标，避免靠固定像素猜测光标位置。
    const point=(selector,index)=>page.locator(selector).first().evaluate((el,index)=>{
      const range=new Range();
      range.setStart(el.firstChild,index);
      range.setEnd(el.firstChild,index+1);
      const r=range.getBoundingClientRect();
      return {x:r.left+r.width*.15,y:r.top+r.height/2};
    },index);
    const start=await point(".comment",142);
    const offset=first.indexOf("//")+142;
    await page.mouse.click(start.x,start.y);
    assert.equal(await input.evaluate(field=>document.activeElement===field && field.selectionStart),offset);
    // macOS 背景点击后，WKWebView 可能收到一次落在页面外的根节点按下事件。
    const defaults=await page.evaluate(()=>[-862,5].map(x=>document.documentElement.dispatchEvent(
      new MouseEvent("mousedown",{bubbles:true,cancelable:true,clientX:x,clientY:10})
    )));
    assert.deepEqual(defaults,[false,true]);
    await page.keyboard.type("X");
    assert.equal(await input.inputValue(),source.slice(0,offset)+"X"+source.slice(offset));
    const end=await point(".str",5);
    await page.mouse.move(start.x,start.y);
    await page.mouse.down();
    await page.mouse.move(end.x,end.y,{steps:10});
    await page.mouse.up();
    const selection=await input.evaluate(field=>[document.activeElement===field,field.selectionStart,field.selectionEnd]);
    assert.deepEqual(selection,[true,offset,source.indexOf('"second')+6]);
    await page.evaluate(frame=>window.deliver(frame),{...frame,stateSeq:2});
    assert.deepEqual(await input.evaluate(field=>[document.activeElement===field,field.selectionStart,field.selectionEnd]),selection);
    await page.keyboard.type("Z");
    assert.equal(await input.inputValue(),source.slice(0,offset)+"Z"+source.slice(selection[2]-1));
    const saves=await page.evaluate(()=>{
      const requests=[];
      window.tether.postMessage=async m=>{if(m.type==="save") requests.push(m.content);};
      for(const isComposing of [true,false]) {
        editor.dispatchEvent(new KeyboardEvent("keydown",{key:"s",metaKey:true,isComposing,bubbles:true,cancelable:true}));
        if(isComposing && requests.length) throw new Error("输入法组合中不应保存预编辑串");
      }
      return requests;
    });
    assert.deepEqual(saves,[await input.inputValue()]);
    console.log("布局、点击直编、跨行拖选与输入法保存保护通过");
  } finally {
    await browser.close();
  }
})().catch(error=>{console.error(error);process.exitCode=1;});
