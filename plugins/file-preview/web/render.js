"use strict";

const $ = selector => document.querySelector(selector);
const canvas = $("#canvas"), tools = $("#tools");
function el(tag, text, cls) {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  if (cls) node.className = cls;
  return node;
}
function button(text, action, cls) {
  const node = el("button", text, cls);
  node.onclick = action;
  return node;
}
function choice(values, selected, change) {
  const select = el("select");
  for (const value of values) select.add(new Option(value, value));
  select.value = selected;
  select.onchange = () => change(select.value);
  return select;
}

const keywords = new Set(("as async await break case catch class const continue def default do else enum export extends " +
  "false fn for from func function if impl import in interface let match mod new None null pub raise return self " +
  "static struct switch throw true try type use var while with yield True False select where order by").split(" "));

function highlight(node, text, lang) {
  if (text.length > 8000) { node.textContent = text; return; }
  const tokens = /\/\/.*|#.*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`[^`]*`|\b(?:\d+(?:\.\d+)?|\w+)\b/g;
  let start = 0;
  for (const match of text.matchAll(tokens)) {
    const token = match[0];
    if (token[0] === "#" && !["python","shell","ruby","yaml","toml"].includes(lang)) continue;
    const cls = /^[#/]/.test(token) ? "comment" : /^['"`]/.test(token) ? "str" :
      /^\d/.test(token) ? "num" : keywords.has(token) ? "key" : text[match.index+token.length]==="(" ? "fn" : "";
    if (!cls) continue;
    node.append(text.slice(start, match.index), el("i", token, cls));
    start = match.index + token.length;
  }
  node.append(text.slice(start));
}

let imageNumber = 0;
const relativeImages = new Map();
function inline(parent, line) {
  const pattern = /!\[([^\]]*)\]\(([^)]+)\)|\*\*([^*]+)\*\*|`([^`]+)`|\*([^*]+)\*|\[([^\]]+)\]\(([^)]+)\)/g;
  let start = 0;
  for (const m of line.matchAll(pattern)) {
    parent.append(line.slice(start,m.index));
    if (m[2]) {
      const img = el("img");
      img.alt = m[1] || m[2];
      img.id = "img" + (++imageNumber);
      parent.append(img);
      if (!/^([a-z]+:|\/)/i.test(m[2]) && canvas.querySelectorAll("img").length < 48) {
        const src=m[2].replaceAll("%20"," ");
        let entry=relativeImages.get(src);
        if(!entry) {
          entry={id:img.id, nodes:[]};
          relativeImages.set(src,entry);
          send("image",{id:entry.id,src});
        }
        if(entry.url) img.src=entry.url;
        else entry.nodes.push(img);
      }
    } else if(m[7] && /^(https?:\/\/|mailto:)/i.test(m[7])) {
      const link=el("a",m[6]);
      link.href=m[7];
      link.onclick=e=>{
        e.preventDefault();
        bridge.invoke("app.open_url",{url:link.href}).catch(error=>notice(error.message));
      };
      parent.append(link);
    } else parent.append(el(m[3] ? "strong" : m[4] ? "code" : m[5] ? "em" : "span", m[3]||m[4]||m[5]||m[6]));
    start = m.index+m[0].length;
  }
  parent.append(line.slice(start));
}

let outline;
function markdown(parent, text, toc) {
  let fence, list;
  const lines=text.split(/\r?\n/);
  const cells=line=>line.trim().replace(/^\||\|$/g,"").split("|").map(value=>value.trim());
  for (let n=0;n<lines.length;n++) {
    const line=lines[n];
    if (line.startsWith("```")) {
      if (fence) fence = null;
      else { fence = el("pre"); fence.langName = line.slice(3).trim(); parent.append(fence); }
      continue;
    }
    if (fence) { highlight(fence, line, fence.langName); fence.append("\n"); continue; }
    const heading = /^(#{1,6})\s+(.*)/.exec(line);
    const item = /^\s*([-*+]|\d+\.)\s+(.*)/.exec(line);
    if (!item) list = null;
    if (!line) continue;
    if (/^\s*(?:-{3,}|\*{3,}|_{3,})\s*$/.test(line)) { parent.append(el("hr")); continue; }
    if(line.includes("|") && lines[n+1]?.includes("|") && cells(lines[n+1]).every(v=>/^:?-{3,}:?$/.test(v))) {
      const grid=el("table"), head=grid.createTHead().insertRow();
      for(const label of cells(line)) {
        const th=el("th"); inline(th,label); head.append(th);
      }
      const body=grid.createTBody();
      n++;
      while(lines[n+1]?.includes("|")) {
        const row=body.insertRow();
        for(const value of cells(lines[++n])) inline(row.insertCell(),value);
      }
      parent.append(grid);
      continue;
    }
    if (item) {
      if (!list) { list = el(item[1].endsWith(".") ? "ol" : "ul"); parent.append(list); }
      const li = el("li"); list.append(li);
      const task=/^\[([ xX])\]\s+(.*)/.exec(item[2]);
      if(task) {
        li.className="task";
        const box=el("input");
        box.type="checkbox"; box.checked=task[1]!==" "; box.disabled=true;
        li.append(box);
      }
      inline(li,task?task[2]:item[2]); continue;
    }
    const block = el(heading ? "h"+heading[1].length : line.startsWith("> ") ? "blockquote" : "p");
    parent.append(block);
    inline(block,heading ? heading[2] : line.replace(/^> /,""));
    if (heading && toc) {
      const jump=button(block.textContent,()=>{toc.hidden=true;block.scrollIntoView();});
      jump.style.paddingLeft=heading[1].length*12+"px";
      toc.append(jump);
    }
  }
}

function jsonNode(key, value, open=false) {
  if (value === null || typeof value !== "object") {
    const row=el("div");
    row.append(el("span",key+"  ","key"),el("span",JSON.stringify(value),typeof value==="string"?"str":"num"));
    return row;
  }
  const entries = Object.entries(value);
  const details = el("details"), body = el("div");
  details.append(el("summary",key+"  "+(Array.isArray(value) ? "["+entries.length+"]" : "{"+entries.length+"}")),body);
  details.ontoggle = () => {
    if (details.open && !body.childNodes.length) {
      for (const [k,v] of entries) body.append(jsonNode(k,v));
    }
  };
  details.open = open;
  return details;
}

function table(headers, rows) {
  const grid = el("table");
  if (headers.length) {
    const tr = grid.createTHead().insertRow();
    for (const name of headers) tr.append(el("th", name));
  }
  const body = grid.createTBody();
  for (const row of rows) {
    const tr = body.insertRow();
    for (const value of row) {
      const cell = tr.insertCell();
      if (value instanceof Node) cell.append(value);
      else cell.title = cell.textContent = value;
    }
  }
  return grid;
}

function grid(doc) {
  let index = 0, page = doc.page || 0;
  const db = doc.kind === "sqlite";
  const sets = doc.sheets || doc.tables;
  if (sets && !sets.length) { canvas.append(el("div","没有可展示的数据表","empty")); return; }
  if (sets) {
    if (db) index = sets.findIndex(s => s.name === doc.table);
    tools.append(choice(sets.map(s => s.name),sets[index].name,name => {
      if (db) send("page",{table:name,page:0});
      else { index = sets.findIndex(s=>s.name===name); page=0; paint(); }
    }));
  }
  const filter = el("input",null,"filter"), info = el("small");
  filter.placeholder = db ? "过滤本页" : "筛选行";
  function move(delta) {
    if (db) send("page",{table:doc.table,page:page+delta});
    else { page+=delta; paint(); }
  }
  const prev = action("chevron-left","上一页",()=>move(-1)), next = action("chevron-right","下一页",()=>move(1));
  const pager=el("div",null,"pager");
  pager.append(prev,info,next);
  tools.append(filter,pager);
  filter.oninput = () => { if (!db) page=0; paint(); };
  function paint() {
    resetFind();
    const set = doc.sheets?.[index] || doc;
    const rows = set.rows.filter(row=>!filter.value || row.join(" ").toLowerCase().includes(filter.value.toLowerCase()));
    const count = db ? sets[index].count : rows.length;
    const pages = Math.max(1,Math.ceil(count/100));
    info.textContent = (page+1)+" / "+pages+" · "+count+" 行";
    prev.disabled = page===0; next.disabled = page+1>=pages;
    canvas.replaceChildren();
    if (db) {
      const schema = el("details",null,"card fp-schema-card");
      schema.append(el("summary","建表语句"),el("pre",sets[index].schema));
      canvas.append(schema);
    }
    canvas.append(table(set.headers,db ? rows : rows.slice(page*100,page*100+100)));
    canvas.scrollTop=0;
  }
  paint();
}

let disposePicture;
function picture(doc) {
  const stage = el("div",null,"stage check"), img = el("img");
  let scale=1,x=0,y=0,drag,autoFit=true;
  function draw() {
    img.style.width=img.naturalWidth*scale+"px";
    img.style.height=img.naturalHeight*scale+"px";
    img.style.transform="translate("+x+"px,"+y+"px)";
    label.textContent = Math.round(scale*100)+"%";
    hud.textContent=img.naturalWidth+" × "+img.naturalHeight+"  ·  "+label.textContent+"  ·  拖动平移";
  }
  function fit() {
    if(!autoFit || !img.naturalWidth || !img.naturalHeight || stage.clientWidth<=24 || stage.clientHeight<=24) return;
    x=y=0;
    scale=Math.min(1,(stage.clientWidth-24)/img.naturalWidth,(stage.clientHeight-24)/img.naturalHeight);
    draw();
  }
  const label = el("small"), hud=el("div",null,"fp-img-hud");
  const dock=el("div",null,"image-dock");
  dock.append(action("maximize","适应",()=>{autoFit=true;fit();}),action("square-dashed","1:1",()=>{autoFit=false;x=y=0;scale=1;draw();}),label,
    action("zoom-out","缩小",()=>{autoFit=false;scale=Math.max(.05,scale/1.25);draw();}),
    action("zoom-in","放大",()=>{autoFit=false;scale=Math.min(8,scale*1.25);draw();}),
    action("grid-2x2","棋盘格",()=>stage.classList.toggle("check")));
  stage.onwheel=e=>{
    e.preventDefault();
    autoFit=false;
    const next=Math.max(.01,Math.min(8,scale*Math.exp(-e.deltaY*.002)));
    if(e.clientX!=null) {
      const rect=stage.getBoundingClientRect();
      x+=(e.clientX-rect.left-rect.width/2-x)*(1-next/scale);
      y+=(e.clientY-rect.top-rect.height/2-y)*(1-next/scale);
    }
    scale=next; draw();
  };
  img.draggable=false;
  img.onpointerdown=e=>{ img.setPointerCapture(e.pointerId); drag=[e.clientX-x,e.clientY-y]; };
  img.onpointermove=e=>{ if(drag){ x=e.clientX-drag[0]; y=e.clientY-drag[1]; draw(); } };
  img.onlostpointercapture=()=>{drag=null;};
  const observer=new ResizeObserver(fit);
  const loadError="图片无法载入，请使用快速查看";
  function clearImageError() {
    const banner=$("#notice");
    if(banner.textContent===loadError) {
      clearTimeout(toastTimer);
      banner.textContent="";
      banner.hidden=true;
    }
  }
  img.onload=()=>{
    clearImageError();
    doc.width=img.naturalWidth; doc.height=img.naturalHeight;
    statusBar();
    if(autoFit) fit(); else draw();
  };
  img.onerror=()=>{if(img.isConnected) notice(loadError);};
  disposePicture=()=>{
    clearImageError();
    observer.disconnect();
    img.onerror=img.onload=null;
    disposePicture=null;
  };
  stage.append(img,hud); canvas.append(stage,dock);
  observer.observe(stage);
  img.src=doc.file_url;
}

let face, previewUrl;
function releasePreviewUrl() {
  if(previewUrl) URL.revokeObjectURL(previewUrl);
  previewUrl=null;
}
function render(doc) {
  const article = el("article");
  if (["pdf","media","font","image"].includes(doc.kind) && !doc.file_url) {
    canvas.append(el("div","文件地址不可用","empty"),article);
    canvas.firstChild.append(action("eye","系统快速查看",()=>send("quick_look")));
    return;
  }
  switch (doc.kind) {
    case "markdown": {
      const toc = outline = el("div",null,"toc fp-toc-card");
      toc.hidden=true;
      $(".fp-canvas-shell").append(toc); canvas.append(article); markdown(article,doc.source,toc);
      if(toc.childElementCount) {
        toc.prepend(el("strong","文档大纲"));
        tools.append(action("list","大纲",()=>{menu.hidden=true;toc.hidden=!toc.hidden;}));
      }
      break;
    }
    case "json": {
      const node=jsonNode("根节点",doc.data,true);
      node.className="json"; canvas.append(node); break;
    }
    case "csv": case "xlsx": case "sqlite": grid(doc); break;
    case "image": picture(doc); break;
    case "html": {
      const frame=el("iframe");
      frame.title=doc.name;
      frame.setAttribute("sandbox","allow-scripts");
      if(!doc.file_url) {
        canvas.append(el("div","HTML 预览地址不可用","empty"));
        break;
      }
      frame.src=doc.file_url;
      canvas.append(frame); break;
    }
    case "pdf": {
      const image=el("img",null,"pdf-page"), status=el("small",null,"pdf-status");
      // 首次成功绘制前，以失败页为翻页起点，不把它当作已显示的页面。
      let page=0,total=0,failed=0;
      const prev=action("chevron-left","上一页",()=>load((page||failed)-1)), next=action("chevron-right","下一页",()=>load((page||failed)+1));
      const retry=action("refresh-cw","重试",()=>load(failed));
      const skip=action("skip-forward","跳过",()=>load(failed+Math.sign(failed-page)));
      function load(number) {
        prev.disabled=next.disabled=true;
        retry.hidden=skip.hidden=true;
        status.textContent="第 "+number+" 页…";
        return fetch(doc.file_url+"?page="+number).then(async response=>{
          total=Number(response.headers.get("X-PDF-Pages"))||total;
          if(!response.ok) throw new Error("无法绘制此页");
          const blob=await response.blob();
          if(!image.isConnected) return;
          releasePreviewUrl();
          previewUrl=URL.createObjectURL(blob);
          image.src=previewUrl;
          page=number;
          if(total && total!==doc.pages) {
            doc.pages=total;
            statusBar();
            send("pdf.pages",{pages:total});
          }
          status.title=status.textContent=page+" / "+total;
          canvas.scrollTop=0;
        }).catch(()=>{
          if(!image.isConnected) return;
          failed=number;
          status.textContent="第 "+number+" 页失败";
          status.title="第 "+number+" 页无法绘制"+(page?"，仍显示 "+page+" / "+total:total?"，共 "+total+" 页":"");
          notice(status.title);
          retry.hidden=false;
          const target=number+Math.sign(number-page);
          skip.hidden=target<1 || target>total;
        }).finally(()=>{
          if(image.isConnected) arrange();
          prev.disabled=(page||failed)<=1;
          next.disabled=(page||failed)>=total;
        });
      }
      let scale=100;
      const zoom=action("maximize","适应宽度",()=>resize(100));
      function resize(value) {
        scale=Math.max(25,Math.min(300,value));
        image.style.width=scale+"%";
        zoom.title="适应宽度 · 当前 "+scale+"%";
      }
      tools.append(prev,status,next,retry,skip,action("zoom-out","缩小",()=>resize(scale-25)),
        zoom,action("zoom-in","放大",()=>resize(scale+25)));
      image.alt=doc.name;
      canvas.append(image); load(1); break;
    }
    case "media": {
      const player=el(doc.media_type), stage=el("div",null,"stage");
      player.controls=true; player.src=doc.file_url;
      player.onerror=()=>notice("播放器无法读取，请用系统打开");
      tools.append(choice(["0.5×","1×","1.25×","1.5×","2×"],"1×",v=>player.playbackRate=parseFloat(v)));
      stage.append(player); canvas.append(stage); break;
    }
    case "font": {
      face=new FontFace("Sample","url("+JSON.stringify(doc.file_url)+")");
      document.fonts.add(face);
      face.load().catch(()=>notice("字体载入失败"));
      const input=el("input"); input.placeholder="输入样张文字"; tools.append(input);
      input.oninput=()=>{
        article.replaceChildren();
        for(const size of [48,32,24,16,12]){
          const p=el("p",input.value || "山川与湖海 Aa 0123");
          p.style.fontFamily="Sample"; p.style.fontSize=size+"px";
          article.append(el("small",size+" px"),p);
        }
      };
      input.oninput(); canvas.append(article); break;
    }
    case "archive": {
      const box=el("pre"); box.id="member"; box.hidden=true;
      canvas.append(box,table(["路径","大小","压缩后"],doc.entries.map(item=>[
        item.dir ? item.path : button(item.path,()=>send("member",{member:item.path})),
        size(item.size), item.compressed==null ? "—" : size(item.compressed)
      ]))); break;
    }
    case "notebook":
      canvas.append(article);
      doc.cells.forEach((cell,i)=>{
        const card=el("div",null,"card"); article.append(card);
        if(cell.type==="markdown") markdown(card,cell.source);
        else {
          const pre=el("pre");
          for(const line of cell.source.split("\n")) { highlight(pre,line,"python"); pre.append("\n"); }
          card.append(el("small","输入 ["+(i+1)+"]"),pre);
        }
        for(const out of cell.outputs){
          if(out.text) card.append(el("pre",out.text));
          if(out.image){ const img=el("img"); img.src=out.image; card.append(img); }
        }
      });
      break;
    case "docx": case "pptx":

      for(const block of doc.blocks || []) article.append(block.rows ? table([],block.rows) : el(block.heading?"h2":"p",block.text));
      doc.slides?.forEach((slide,i)=>{
        const card=el("div",null,"card"); card.append(el("small","第 "+(i+1)+" 页"));
        slide.forEach((line,j)=>card.append(el(j?"p":"h2",line))); article.append(card);
      });
      canvas.append(article); break;
    default:
      const guide=el("div",null,"card quick-guide");
      const format=doc.extension?.toUpperCase()||"文件";
      const type={DMG:"macOS 磁盘映像",PKG:"macOS 安装包",IPA:"iOS 安装包",APK:"Android 安装包",
        EXE:"Windows 可执行文件",ISO:"光盘映像",PSD:"Photoshop 文档"}[format]||"二进制文件";
      const fields=el("dl"), buttons=el("div",null,"quick-actions"), drive=el("div",null,"drive");
      drive.append(icon("package"));
      for(const [key,value] of [["类型",type+" · "+format],["大小",size(doc.size)],
          ["修改时间",doc.modified?new Date(doc.modified*1000).toLocaleString("zh-CN"):"—"],["路径",doc.path]]) {
        fields.append(el("dt",key),el("dd",value));
      }
      for(const [key,name,label] of [["quick_look","eye","Quick Look 空格"],["open_path","external-link","系统打开"],
        ["reveal_in_finder","folder-open","在 Finder 中定位"],["clipboard_write","copy","复制路径"]]) {
        const btn=action(name,label,()=>send(key));
        btn.append(label);
        if(key==="quick_look") btn.className="primary";
        buttons.append(btn);
      }
      guide.append(drive,el("strong",doc.name),fields,buttons);
      article.className="binary-card";article.append(guide);canvas.append(article);
  }
}
