"use strict";

// Myers 最短编辑路径。整文件重写时限制回溯空间，保留共同首尾，余下作为一个替换块。
function differences(a,b) {
  let start=0, endA=a.length,endB=b.length;
  while(start<endA && start<endB && a[start]===b[start]) start++;
  while(endA>start && endB>start && a[endA-1]===b[endB-1]) {endA--;endB--;}
  const n=endA-start,m=endB-start;
  if(!n && !m) return [];
  const fallback=[{a:start,b:start,del:n,add:m}];
  if(!n || !m) return fallback;
  const limit=Math.min(n+m,512), offset=limit+1;
  const v=new Int32Array(2*limit+3), trace=[];
  for(let d=0;d<=limit;d++) {
    trace.push(v.slice());
    for(let k=-d;k<=d;k+=2) {
      const i=offset+k;
      let x=k===-d || (k!==d && v[i-1]<v[i+1])?v[i+1]:v[i-1]+1;
      let y=x-k;
      while(x<n && y<m && a[start+x]===b[start+y]) { x++;y++; }
      v[i]=x;
      if(x<n || y<m) continue;
      const blocks=[];
      for(let step=d;step>0;step--) {
        const prev=trace[step], diag=x-y, pos=offset+diag;
        const down=diag===-step || (diag!==step && prev[pos-1]<prev[pos+1]);
        const old=diag+(down?1:-1);
        x=prev[offset+old]; y=x-old;
        const last=blocks.at(-1);
        if(last && last.a===start+x+Number(!down) && last.b===start+y+Number(down)) {
          last.a=start+x;last.b=start+y;
          if(down) last.add++;else last.del++;
        } else blocks.push({a:start+x,b:start+y,del:Number(!down),add:Number(down)});
      }
      return blocks.reverse();
    }
  }
  return fallback;
}

function diffLines(text) {
  if(!text) return [];
  const lines=text.replaceAll("\r\n","\n").split("\n");
  if(lines.at(-1)==="") lines.pop();
  return lines;
}

let hunks=[], hunk=-1, diffLayout, diffStats, diffCounter, syncDiffLayout;
function jumpHunk(delta) {
  if(!hunks.length) return;
  hunks[hunk]?.classList.remove("current");
  hunk=(hunk<0?(delta<0?hunks.length-1:0):(hunk+delta+hunks.length)%hunks.length);
  hunks[hunk].classList.add("current");
  hunks[hunk].scrollIntoView({block:"center"});
  diffCounter.textContent=(hunk+1)+"/"+hunks.length;
}
function renderDiff(file) {
  // 切槽只调整 CSS 网格，保留当前可编辑节点、浏览器选区和滚动容器。
  const grid=el("div");
  const layout=el("div",null,"segment layouts");
  syncDiffLayout=()=>{
    const dual=(diffLayout??(panel?"unified":"split"))==="split";
    grid.className="comparison"+(dual?" dual":"")+(wrapLines?" wrap":"");
    layout.firstChild.classList.toggle("selected",!dual);
    layout.lastChild.classList.toggle("selected",dual);
  };
  for(const [key,name,label] of [["unified","list","单栏 Unified"],["split","split","双栏 Split"]]) {
    const control=action(name,label,()=>{diffLayout=key;rememberView("diff");syncDiffLayout();});
    layout.append(control);
  }
  syncDiffLayout();
  const wrap=action("wrap-text","软换行",()=>{wrapLines=!wrapLines;wrap.classList.toggle("selected",wrapLines);syncDiffLayout();});
  wrap.classList.toggle("selected",wrapLines);
  diffStats=el("div",null,"stats");
  diffCounter=el("small","0/0","hunk-count");
  tools.append(layout,diffStats,wrap,action("arrow-up","上一处 ⌥↑",()=>jumpHunk(-1)),
    diffCounter,action("arrow-down","下一处 ⌥↓",()=>jumpHunk(1)));
  hunks=[];hunk=-1;
  if(file.original==null) {
    canvas.append(el("div",file.diffError||"正在读取 HEAD…","empty"));
    if(!file.diffError) send("diff.base",{id:previewId});
    return;
  }
  const before=diffLines(file.original), after=diffLines(file.source);
  const blocks=differences(before,after);
  canvas.append(grid);
  let plus=0,minus=0,gridRow=1;
  function line(value,index,kind,other,row=gridRow) {
    const cell=el("div",null,"diff-cell "+kind);
    cell.style.setProperty("--line-index",row);
    const code=el("span",null,"diff-code");
    cell.append(el("b",index+1),code);
    if(other!=null && other!==value && value.length+other.length<2000) {
      const tokens=s=>s.match(/\w+|\s+|[^\w\s]/gu)||[];
      const words=tokens(value);
      let cursor=0;
      for(const change of differences(tokens(other),words)) {
        highlight(code,words.slice(cursor,change.b).join(""),file.language);
        cursor=change.b+change.add;
        if(change.add) {
          const mark=el("mark");
          highlight(mark,words.slice(change.b,cursor).join(""),file.language);
          code.append(mark);
        }
      }
      highlight(code,words.slice(cursor).join(""),file.language);
    } else highlight(code,value,file.language);
    if(kind!=="del" && kind!=="original" && !file.read_only) {
      code.contentEditable="plaintext-only";
      code.spellcheck=false;
      code.setAttribute("aria-label","修改第 "+(index+1)+" 行");
      code.oninput=()=>{
        after[index]=code.innerText.replace(/\n\n$/,"\n");
        const eol=doc.source.includes("\r\n")?"\r\n":"\n";
        const next=after.join("\n")+(file.source.endsWith("\n")?"\n":"");
        recordEdit(next.replaceAll("\n",eol));
        statusBar();
      };
      code.onblur=()=>{
        flush();
        const id=previewId, top=canvas.scrollTop;
        setTimeout(()=>{
          if(id!==previewId || grid.contains(document.activeElement)) return;
          paint("diff");canvas.scrollTop=top;
        },0);
      };
    }
    return cell;
  }
  let cursor=0, old=0;
  const unchanged=end=>{
    while(cursor<end) {
      grid.append(line(before[old],old,"original"));
      grid.append(line(after[cursor],cursor,"context"));
      cursor++;old++;gridRow++;
    }
  };
  for(const block of blocks) {
    unchanged(block.b);
    const heading=el("div","@@ −"+(block.a+1)+","+block.del+"  +"+(block.b+1)+","+block.add+" @@","hunk");
    heading.style.setProperty("--line-index",gridRow++);
    grid.append(heading);hunks.push(heading);
    minus+=block.del;plus+=block.add;
    for(let i=0;i<block.del;i++) {
      grid.append(line(before[old+i],old+i,"del",i<block.add?after[cursor+i]:null,gridRow+i));
    }
    for(let i=0;i<block.add;i++) {
      grid.append(line(after[cursor+i],cursor+i,"add",i<block.del?before[old+i]:null,gridRow+i));
    }
    gridRow+=Math.max(block.del,block.add);
    old+=block.del; cursor+=block.add;
  }
  unchanged(after.length);
  if(!blocks.length) grid.style.setProperty("--header-offset",1);
  if(!after.length && !file.read_only) grid.append(line("",0,"context"));
  diffStats.append(el("span","+"+plus,"plus"),el("span","−"+minus,"minus"));
  diffStats.title="新增 "+plus+" 行，删除 "+minus+" 行";
  if(hunks.length) {
    hunk=0;hunks[0].classList.add("current");
    diffCounter.textContent="1/"+hunks.length;
  } else grid.prepend(el("small","与 HEAD 无文本差异","hunk"));
}
