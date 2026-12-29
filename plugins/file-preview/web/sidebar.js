"use strict";

let sections=[], section="outputs", category="all", indexRows=[], indexInfo={};
const collapsedRepos=new Set();
function openRow(item) {
  flush();
  if(panel) toggleTree(false);
  send(item.status?"change":"output",{path:item.path});
}
function outputRows(parent) {
  const files=indexRows.filter(item=>!item.status);
  if(!files.length) parent.append(el("div",indexInfo.hint||"本会话暂无新增产出","index-empty"));
  for(const item of files) {
    const row=button(null,()=>openRow(item),"index-file"+(item.path===doc?.path?" selected":""));
    row.title=item.path;
    row.append(fileIcon(item.name),el("span",item.name,"filename"),el("small",size(item.size)));
    parent.append(row);
  }
}
function showIndex() {
  const list=$("#index");
  list.replaceChildren();
  const files=section==="files";
  nav.hidden=$("#lookup").hidden=$("#hidden").hidden=!files;
  list.hidden=files;
  for(const item of sections) item.classList.toggle("selected",item.dataset.section===section);
  if(!doc && canvas.firstChild?.className==="overview") {
    canvas.firstChild.replaceChildren(el("strong","本会话产出"));
    outputRows(canvas.firstChild);
    const browseButton=button("浏览工作区",()=>{selectSection("files");toggleTree(true);},"browse-workspace");
    browseButton.prepend(icon("folder-open"));
    canvas.firstChild.append(browseButton);
  }
  if(files) return;
  if(section==="outputs") return outputRows(list);
  const changes=indexRows.filter(row=>row.status);
  if(!changes.length) {
    list.append(el("div",indexInfo.gitError||(indexInfo.repositories?"工作区干净":"没有 Git 仓库"),"index-empty"));
    return;
  }
  const plus=changes.reduce((n,c)=>n+c.plus,0), minus=changes.reduce((n,c)=>n+c.minus,0);
  const summary=el("div",null,"summary");
  const meter=el("div",null,"meter");
  meter.style.setProperty("--ratio",(100*plus/(plus+minus||1))+"%");
  summary.append(el("strong",changes.length+" 个文件"),el("span","+"+plus,"plus"),el("span","−"+minus,"minus"),meter);
  list.append(summary);
  const filter=el("div",null,"segment filters");
  for(const [value,label] of [["all","全部"],["M","修改"],["A?","新增"],["DR","删改"]]) {
    filter.append(button(label,()=>{category=value;showIndex();},value===category?"selected":""));
  }
  list.append(filter);
  const groups=new Map();
  for(const item of changes) {
    if(category!=="all" && !category.includes(item.status)) continue;
    if(!groups.has(item.repoId)) groups.set(item.repoId,[]);
    groups.get(item.repoId).push(item);
  }
  if(!groups.size) list.append(el("small","此分类暂无变更"));
  for(const [key,rows] of groups) {
    const closed=collapsedRepos.has(key);
    const header=button(null,()=>{
      if(closed) collapsedRepos.delete(key);else collapsedRepos.add(key);
      showIndex();
    },"repo");
    header.append(icon(closed?"chevron-right":"chevron-down"),el("span",rows[0].repo+" · "+rows[0].branch),el("small",rows.length));
    list.append(header);
    if(closed) continue;
    for(const item of rows) {
      const row=button(null,()=>openRow(item),"index-file"+(item.path===doc?.path?" selected":""));
      row.title=(item.old?item.old+" → ":"")+item.relative;
      row.append(el("b",item.status,"status "+(item.status==="D"?"minus":item.status==="M"?"":"plus")),
        el("span",item.old?item.old.split("/").pop()+" → "+item.name:item.name,"filename"));
      if(item.omitted) row.append(el("small","大文件"));
      else row.append(el("small","+"+item.plus,"plus"),el("small","−"+item.minus,"minus"));
      list.append(row);
    }
  }
}
function selectSection(key) {
  section=key;
  showIndex();
  if(section==="files") browse();
}
function initSidebar() {
  for(const [key,label] of [["outputs","产出"],["changes","变更"],["files","文件"]]) {
    const control=button(label,()=>selectSection(key));
    control.dataset.section=key;
    sections.push(control);
    $("#sections").append(control);
  }
  labelIcon($("#refresh"),"refresh-cw","刷新产出和 Git 变更");
  $("#refresh").onclick=()=>{flush();send("index",{refresh:true});};
}
