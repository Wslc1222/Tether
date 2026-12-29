"use strict";

// Lucide 0.468.0 · 许可见 LICENSE-lucide
const icons = {
  "split": '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M12 3v18"/>',
  "picture": '<rect width="18" height="18" x="3" y="3" rx="3"/><circle cx="9" cy="9" r="2"/><path d="m21 15-5-5L5 21"/>',
  "package": '<path d="m12 2 10 5v10l-10 5-10-5V7zM2 7l10 5 10-5M12 12v10M7 4.5l10 5"/>',
  "panel-left": "<rect width=\"18\" height=\"18\" x=\"3\" y=\"3\" rx=\"2\" />  <path d=\"M9 3v18\" />",
  "panel-right": "<rect width=\"18\" height=\"18\" x=\"3\" y=\"3\" rx=\"2\" />  <path d=\"M15 3v18\" />",
  "maximize-2": "<polyline points=\"15 3 21 3 21 9\" />  <polyline points=\"9 21 3 21 3 15\" />  <line x1=\"21\" x2=\"14\" y1=\"3\" y2=\"10\" />  <line x1=\"3\" x2=\"10\" y1=\"21\" y2=\"14\" />",
  "folder-open": "<path d=\"m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2\" />",
  "folder": "<path d=\"M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z\" />",
  "file-code": "<path d=\"M10 12.5 8 15l2 2.5\" />  <path d=\"m14 12.5 2 2.5-2 2.5\" />  <path d=\"M14 2v4a2 2 0 0 0 2 2h4\" />  <path d=\"M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z\" />",
  "file-text": "<path d=\"M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z\" />  <path d=\"M14 2v4a2 2 0 0 0 2 2h4\" />  <path d=\"M10 9H8\" />  <path d=\"M16 13H8\" />  <path d=\"M16 17H8\" />",
  "eye": "<path d=\"M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0\" />  <circle cx=\"12\" cy=\"12\" r=\"3\" />",
  "x": "<path d=\"M18 6 6 18\" />  <path d=\"m6 6 12 12\" />",
  "chevron-down": "<path d=\"m6 9 6 6 6-6\" />",
  "chevron-right": "<path d=\"m9 18 6-6-6-6\" />",
  "chevron-left": "<path d=\"m15 18-6-6 6-6\" />",
  "search": "<circle cx=\"11\" cy=\"11\" r=\"8\" />  <path d=\"m21 21-4.3-4.3\" />",
  "arrow-up": "<path d=\"m5 12 7-7 7 7\" />  <path d=\"M12 19V5\" />",
  "arrow-down": "<path d=\"M12 5v14\" />  <path d=\"m19 12-7 7-7-7\" />",
  "undo-2": "<path d=\"M9 14 4 9l5-5\" />  <path d=\"M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11\" />",
  "copy": "<rect width=\"14\" height=\"14\" x=\"8\" y=\"8\" rx=\"2\" ry=\"2\" />  <path d=\"M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2\" />",
  "external-link": "<path d=\"M15 3h6v6\" />  <path d=\"M10 14 21 3\" />  <path d=\"M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6\" />",
  "ellipsis": "<circle cx=\"12\" cy=\"12\" r=\"1\" />  <circle cx=\"19\" cy=\"12\" r=\"1\" />  <circle cx=\"5\" cy=\"12\" r=\"1\" />",
  "wrap-text": "<line x1=\"3\" x2=\"21\" y1=\"6\" y2=\"6\" />  <path d=\"M3 12h15a3 3 0 1 1 0 6h-4\" />  <polyline points=\"16 16 14 18 16 20\" />  <line x1=\"3\" x2=\"10\" y1=\"18\" y2=\"18\" />",
  "list": "<path d=\"M3 12h.01\" />  <path d=\"M3 18h.01\" />  <path d=\"M3 6h.01\" />  <path d=\"M8 12h13\" />  <path d=\"M8 18h13\" />  <path d=\"M8 6h13\" />",
  "maximize": "<path d=\"M8 3H5a2 2 0 0 0-2 2v3\" />  <path d=\"M21 8V5a2 2 0 0 0-2-2h-3\" />  <path d=\"M3 16v3a2 2 0 0 0 2 2h3\" />  <path d=\"M16 21h3a2 2 0 0 0 2-2v-3\" />",
  "zoom-in": "<circle cx=\"11\" cy=\"11\" r=\"8\" />  <line x1=\"21\" x2=\"16.65\" y1=\"21\" y2=\"16.65\" />  <line x1=\"11\" x2=\"11\" y1=\"8\" y2=\"14\" />  <line x1=\"8\" x2=\"14\" y1=\"11\" y2=\"11\" />",
  "zoom-out": "<circle cx=\"11\" cy=\"11\" r=\"8\" />  <line x1=\"21\" x2=\"16.65\" y1=\"21\" y2=\"16.65\" />  <line x1=\"8\" x2=\"14\" y1=\"11\" y2=\"11\" />",
  "grid-2x2": "<path d=\"M12 3v18\" />  <path d=\"M3 12h18\" />  <rect x=\"3\" y=\"3\" width=\"18\" height=\"18\" rx=\"2\" />",
  "refresh-cw": "<path d=\"M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8\" />  <path d=\"M21 3v5h-5\" />  <path d=\"M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16\" />  <path d=\"M8 16H3v5\" />",
  "skip-forward": "<polygon points=\"5 4 15 12 5 20 5 4\" />  <line x1=\"19\" x2=\"19\" y1=\"5\" y2=\"19\" />",
  "check": "<path d=\"M20 6 9 17l-5-5\" />",
  "square-dashed": "<path d=\"M5 3a2 2 0 0 0-2 2\" />  <path d=\"M19 3a2 2 0 0 1 2 2\" />  <path d=\"M21 19a2 2 0 0 1-2 2\" />  <path d=\"M5 21a2 2 0 0 1-2-2\" />  <path d=\"M9 3h1\" />  <path d=\"M9 21h1\" />  <path d=\"M14 3h1\" />  <path d=\"M14 21h1\" />  <path d=\"M3 9v1\" />  <path d=\"M21 9v1\" />  <path d=\"M3 14v1\" />  <path d=\"M21 14v1\" />"
};

function icon(name) {
  const svg=document.createElementNS("http://www.w3.org/2000/svg","svg");
  svg.setAttribute("viewBox","0 0 24 24");
  svg.setAttribute("aria-hidden","true");
  svg.innerHTML=icons[name];
  return svg;
}
function labelIcon(node,name,label) {
  node.title=label;
  node.setAttribute("aria-label",label);
  node.replaceChildren(icon(name));
}
function action(name,label,handler) {
  const node=button(null,handler);
  labelIcon(node,name,label);
  return node;
}
