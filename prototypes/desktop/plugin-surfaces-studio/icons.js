// 单色描边图标共用 24 × 24 坐标系
const paths = {
  chat:'M4 4h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H9l-6 4v-4H2V6a2 2 0 0 1 2-2ZM7 9l3 2.5L7 14m6 0h4',
  group:'M14 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM2 20v-1a5 5 0 0 1 5-5h6a5 5 0 0 1 5 5v1M17 4a4 4 0 0 1 0 8m2 3q3 1 3 5',
  board:'M5 3h14q2 0 2 2v14q0 2-2 2H5q-2 0-2-2V5q0-2 2-2ZM8 7v7m4-7v4m4-4v10',
  usage:'M21 13a9 9 0 1 1-10-10v10h10ZM15 2v7h7a9 9 0 0 0-7-7Z',
  diff:'M6 8a2.5 2.5 0 1 1 .01 0M6 21a2.5 2.5 0 1 1 .01 0M18 21a2.5 2.5 0 1 1 .01 0M6 8v8m12 0v-6q0-5-5-5h-1m3-3-3 3 3 3',
  file:'M5 3h9l5 5v12a1 1 0 0 1-1 1H5V3Zm8 0v6h6M8 13h7m-7 4h5',
  web:'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM2 12h20M12 2q-9 10 0 20 9-10 0-20Z',
  panel:'M4 4h16q2 0 2 2v12q0 2-2 2H4q-2 0-2-2V6q0-2 2-2Zm5 0v16',
  split:'M4 4h16q2 0 2 2v12q0 2-2 2H4q-2 0-2-2V6q0-2 2-2Zm11 0v16',
  search:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0Zm-2 5 6 6',
  folder:'M3 19V5h7l2 3h9v11H3Z',
  settings:'M3 7h4m4 0h10M3 17h10m4 0h4M11 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0Zm6 10a2 2 0 1 1-4 0 2 2 0 1 1 4 0Z',
  down:'M6 9l6 6 6-6', right:'M9 6l6 6-6 6', x:'M6 6l12 12M6 18 18 6',
  plus:'M12 5v14M5 12h14', send:'M12 20V4m-7 7 7-7 7 7', check:'m4 13 5 5L20 6',
  expand:'M4 9V4h5m6 0h5v5M4 15v5h5m6 0h5v-5',
  home:'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',
  sparkle:'M10 3Q9 11 2 12q7 1 8 9 1-8 8-9-7-1-8-9ZM19 2v6m-3-3h6',
  chip:'M5 5h14v14H5zM9 9h6v6H9zM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3M19 9h3m-3 6h3',
  bolt:'M14 2 4 14h7l-1 8 10-12h-7z',
  image:'M3 3h18v18H3zM3 17l5-5 4 4 5-6 4 5M10 8a1.5 1.5 0 1 1-3 0 1.5 1.5 0 1 1 3 0Z',
  shield:'M12 2 3 6v5q0 7 9 11 9-4 9-11V6ZM8 12l3 3 5-6',
  layers:'m2 7 10-5 10 5-10 5L2 7Zm0 5 10 5 10-5M2 17l10 5 10-5',
  code:'m7 7-5 5 5 5m10-10 5 5-5 5M14 4l-4 16',
  jump:'M5 19 19 5M8 5h11v11',
  command:'M9 9H6a3 3 0 1 1 3-3v12a3 3 0 1 1-3-3h12a3 3 0 1 1-3 3V6a3 3 0 1 1 3 3z',
  pulse:'M2 12h4l3-8 6 16 3-8h4',
  list:'M3 6h1m4 0h13M3 12h1m4 0h13M3 18h1m4 0h13',
  sun:'M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1',
  moon:'M21 14A9 9 0 0 1 10 3a9.5 9.5 0 1 0 11 11Z',
  stack:'M2 5h20v10H2zM5 18h14m-11 3h8',
  target:'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0Z'
}
const icon = (name,size=17) => `<svg aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round"><path d="${paths[name]}"/></svg>`
const logo = `<svg width="30" height="30" viewBox="0 0 32 32" fill="none"><path d="M3 11 15 4h14l-12 7H3ZM4 20l9-5v10l-9 5Z" fill="var(--strong)"/><path d="m16 14 12-7v7l-12 7Z" fill="var(--strong)" opacity=".64"/><path d="m16 24 8-5v6l-8 5Z" fill="var(--strong)"/></svg>`

paths.phone='M8 2h8q2 0 2 2v16q0 2-2 2H8q-2 0-2-2V4q0-2 2-2ZM11 19h2'
paths.left='m15 6-6 6 6 6'
paths.qr='M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h3v3h4v4h-3M14 19v2M21 14v1'
paths.back='M10 5l-7 7 7 7M3 12h18'
paths.clock='M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM12 6v6l4 2'
paths.eye='M2 12Q12 -4 22 12Q12 28 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0'
