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
    this.style={};
    this.childNodes=[];
    this.classes=new Set();
    this.classList={
      add:name=>this.classes.add(name),
      toggle:(name,on)=>on?this.classes.add(name):this.classes.delete(name)
    };
    this.isConnected=true;
    this.value="";
  }
  set textContent(value) { this.childNodes=value===""?[]:[String(value)]; }
  get textContent() { return this.childNodes.map(node=>node.textContent??node).join(""); }
  setAttribute(name,value) { this[name]=value; }
  append(...nodes) { this.childNodes.push(...nodes); }
  replaceChildren(...nodes) { this.childNodes=nodes; }
  querySelectorAll(name) { return name==="button"?[new Element(),new Element(),new Element()]:[]; }
  focus() {}
  scrollIntoView() {}
}

const elements=new Map();
const sent=[];
let message;
const context=vm.createContext({
  undoFrames:process.argv.includes("--undo-refresh") ? JSON.parse(fs.readFileSync(0,"utf8")) : null,
  assert, sent, Blob, URL, resolveObjectURL, setTimeout,clearTimeout, innerWidth:880, NodeFilter:{SHOW_TEXT:4},
  requestAnimationFrame:fn=>fn(),
  ResizeObserver:class {
    constructor(callback) { this.callback=callback; }
    observe(stage) { stage.observer=this; }
    disconnect() { this.disconnected=true; }
  },
  document:{
    body:new Element(), documentElement:new Element(), fonts:new Set(),
    createElement:tag=>new Element(tag),createTreeWalker:()=>({nextNode:()=>null}),
    querySelector:name=>{
      if(!elements.has(name)) elements.set(name,new Element(name));
      return elements.get(name);
    }
  },
  window:{
    addEventListener(){},
    tether:{
      postMessage(frame){ sent.push(frame); return Promise.resolve(); },
      ready:()=>new Promise(()=>{}),
      on(event,fn){ message=fn; }
    }
  },
  deliver:payload=>message({payload})
});
for(const file of ["web/render.js","web/app.js"]) {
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
const groupFile=stateFor("group.py","from B");
groupFile.tabs[0].workspace_id="B";
deliver(groupFile);
paint("edit");
editor.value="unsaved B"; editor.oninput();
const groupEditor=editor;
aside.hidden=false;
search.value="group";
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
paint("edit");
editor.value="first"; editor.oninput();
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
assert.match(tools.textContent,/草稿预览/);
deliver(stateFor("a.html","saved",1,"html"));
paint("edit");
editor.value="<p>draft</p>"; editor.oninput(); flush(); paint("preview");
assert.match(canvas.childNodes[0].srcdoc,/draft/);
assert.equal(canvas.childNodes[0].sandbox,"allow-scripts");
deliver(stateFor("a.json","{}",1,"text"));
paint("edit");
editor.value="{";editor.oninput();flush();paint("preview");
const parse=sent.at(-1);
assert.equal(parse.content,"{");
deliver({...parse,document:{kind:"text",warning:"JSON error"}});
assert.match($("#warning").textContent,/JSON error/);
tools.childNodes.find(node=>node.textContent==="返回编辑").onclick();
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
tools.childNodes.find(node=>node.textContent==="返回编辑").onclick();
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
const zoom=tools.childNodes.find(n=>n.tag==="small");
const control=label=>tools.childNodes.find(n=>n.textContent===label);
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
  assert.ok(tools.textContent.includes("第 3 页无法绘制，仍显示 2 / 4"));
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
    assert.match(tools.textContent,/第 1 页无法绘制，共 3 页/);
    assert.ok(!control("跳过").hidden && !control("下一页").disabled);
    assert.ok(control("上一页").disabled);
    await control(label).onclick();
    assert.ok(tools.textContent.includes("2 / 3"));
    assert.equal(await resolveObjectURL(canvas.childNodes[0].src).text(),"2");
  }
  deliver(stateFor("end.txt","done"));
})()
`,context).catch(error=>{console.error(error);process.exitCode=1;});
