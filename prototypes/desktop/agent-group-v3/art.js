(function () {
  // UTF-8 FNV-1a → Mulberry32. All integer operations wrap at 32 bits.
  // Consume one sample per pick. All shapes use a 64 × 64 viewport.
  function generator(seed) {
    let h = 0x811c9dc5;
    for (const b of new TextEncoder().encode(seed)) h = Math.imul(h ^ b, 0x01000193);
    return (n) => {
      h = (h + 0x6d2b79f5) | 0;
      let t = Math.imul(h ^ (h >>> 15), 1 | h);
      t ^= t + Math.imul(t ^ (t >>> 7), 61 | t);
      return Math.floor((((t ^ (t >>> 14)) >>> 0) / 4294967296) * n);
    };
  }
  const radii = { 18: 5, 22: 6, 28: 8, 34: 10, 44: 12, 64: 16 };
  const radius = (size) => radii[size] ?? Math.round(size * 0.26);
  const rect = (x, y, w, h, r, c) =>
    `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${r}" fill="${c}"/>`;
  const dot = (x, y, r, c) => `<circle cx="${x}" cy="${y}" r="${r}" fill="${c}"/>`;
  const shape = (d, c) => `<path d="${d}" fill="${c}"/>`;
  const ink = '#242039';
  const line = (d, w = 4) =>
    `<path d="${d}" stroke="${ink}" fill="none" stroke-linecap="round" stroke-width="${w}"/>`;
  const colors = [
    ['#b9afff', '#8877ee'],
    ['#ffbc90', '#ff855e'],
    ['#85dfc7', '#3ebca5'],
    ['#ffacc8', '#f771a3'],
    ['#ffda78', '#f5a93b'],
    ['#99caff', '#5c99ee'],
    ['#bfdf88', '#8fc053'],
    ['#ffa99d', '#fa736a'],
    ['#8bdce8', '#42b6ce'],
    ['#e6b0f4', '#c87ee0'],
    ['#c1caff', '#8698f6'],
    ['#f6c9a8', '#da937e'],
  ];
  function art(style, seed) {
    const pick = generator(seed);
    const [base, accent] = colors[pick(colors.length)];
    if (style === 2) {
      let pixels = rect(0, 0, 64, 64, 0, base);
      for (let y = 0; y < 5; y++)
        for (let x = 0; x < 3; x++) {
          const v = pick(10);
          if (v < 4) continue;
          for (const i of x === 2 ? [2] : [x, 4 - x])
            pixels += rect(7 + i * 10, 7 + y * 10, 10, 10, 2, v === 9 ? '#fff' : ink);
        }
      return pixels;
    }
    if (style === 1) {
      const [a, b, c, d] = [
        ['#484ac7', '#ff9c69', '#ffda84', '#242546'],
        ['#126d66', '#ffc451', '#ff917b', '#143744'],
        ['#e76449', '#112c50', '#89c5fa', '#ffc449'],
        ['#8b65cb', '#f9afc6', '#f29445', '#342443'],
        ['#1143a2', '#54c7bb', '#fec25d', '#163357'],
        ['#262342', '#ef6d92', '#b79def', '#466edb'],
      ][pick(6)];
      const tile = (x, y, color, other) =>
        `<g transform="translate(${x} ${y}) rotate(${90 * pick(4)} 16 16)">${
          [
            shape('M0 0H32A32 32 0 0 1 0 32Z', color),
            rect(0, 0, 32, 32, 0, color) + dot(16, 16, 10, other),
            dot(16, 16, 16, color),
            shape('M0 0H32V32Z', color) + shape('M0 0V32H32Z', other),
            rect(0, 0, 16, 32, 0, color) + shape('M16 0A16 16 0 0 1 16 32Z', other),
            rect(0, 0, 32, 32, 0, color) + shape('M0 32A32 32 0 0 1 32 0V14A18 18 0 0 0 14 32Z', other),
          ][pick(6)]
        }</g>`;
      return (
        rect(0, 0, 64, 64, 0, '#fff1d8') +
        tile(0, 0, a, c) +
        tile(32, 0, b, d) +
        tile(0, 32, d, b) +
        tile(32, 32, c, a)
      );
    }
    const decor = [
      dot(6, 2, 21, accent) + dot(59, 65, 19, accent),
      shape('M0 0H64V12L44 22L31 10L19 21L0 13Z', accent),
      dot(17, 5, 14, accent) + dot(43, 0, 17, accent) + dot(64, 8, 14, accent),
      shape('M0 0H44L0 25ZM64 64H21L64 41Z', accent),
      dot(32, 57, 39, accent),
      rect(0, 0, 64, 13, 0, accent) + dot(52, 13, 6, '#fff7df'),
      dot(7, 7, 12, accent) + dot(57, 7, 12, accent),
      dot(60, 6, 24, accent),
    ][pick(8)];
    const angle = pick(23) - 11,
      shift = pick(7) - 3,
      gap = 10 + pick(5);
    const eyes = [
      rect(-3.5, -6, 7, 12, 3.5, ink),
      dot(0, 0, 4.5, ink),
      line('M-5 1A5 5 0 0 1 5 1'),
      line('M-5 0H5'),
      dot(0, 0, 8, '#fff') + dot(2, 1, 4.5, ink),
      dot(0, 0, 6, ink) + dot(-2, -2, 2, 'white'),
      line('M-4 -4L4 0L-4 4'),
    ];
    const eye = pick(eyes.length),
      wink = pick(6) === 0;
    const mouth = [
      line('M24 43A9 9 0 0 0 40 43'),
      line('M28 45H36'),
      shape('M23 42H41A9 9 0 0 1 23 42Z', ink),
      dot(32, 45, 4.5, ink),
      line('M26 46A9 9 0 0 0 38 42'),
      line('M24 43a4 4 0 0 0 8 0a4 4 0 0 0 8 0', 3),
    ][pick(6)];
    return (
      rect(0, 0, 64, 64, 0, base) +
      decor +
      `<g transform="translate(${shift} 0) rotate(${angle} 32 32)">
    <g transform="translate(${32 - gap} 31)">${eyes[eye]}</g>
    <g transform="translate(${32 + gap} 31) scale(-1 1)">${eyes[wink ? 3 : eye]}</g>
    ${mouth}${pick(3) ? '' : dot(11, 41, 4, '#ff8881') + dot(53, 41, 4, '#ff8881')}</g>`
    );
  }
  window.portrait = (seed, size, style = 0) =>
    `<svg class="face" width="${size}" height="${size}" style="border-radius:${radius(size)}px" viewBox="0 0 64 64">${art(style, seed)}</svg>`;
})();
