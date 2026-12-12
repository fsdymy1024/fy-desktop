/**
 * 组件注册表。
 * 每个组件自己负责「画一次」和「数据来了怎么改」，主流程只管调度。
 * mount() 返回可选的 weather/metrics/tick 回调与 destroy()。
 */

import { esc, linkRate, pad2, speed, spark, wxIcon, WEEK } from './util.js';

/** 系统入口图标：只有「怎么画」，入口清单由后端 boot 下发（见 launcher.rs）。 */
const LAUNCHER_ICONS = {
  gear: '<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M19.1 4.9L17 7M7 17l-2.1 2.1"/>',
  monitor: '<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/>',
  sound: '<path d="M4 9v6h4l5 4V5L8 9H4z"/><path d="M16.5 8.5a5 5 0 0 1 0 7"/>',
  wifi: '<path d="M2 8a16 16 0 0 1 20 0M5 12a11 11 0 0 1 14 0M8.5 16a6 6 0 0 1 7 0"/><circle cx="12" cy="20" r=".8"/>',
  palette: '<path d="M12 3a9 9 0 1 0 0 18h1.2a2 2 0 0 0 1.4-3.4 2 2 0 0 1 1.4-3.4H18a3 3 0 0 0 3-3A9 9 0 0 0 12 3z"/>',
  apps: '<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>',
  user: '<circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/>',
  key: '<circle cx="8" cy="15" r="4"/><path d="M11 12l9-9 2 2-2 2 2 2-3 3-2-2-2 2-2-2"/>',
  update: '<path d="M20 11a8 8 0 1 0-2.3 6"/><path d="M20 5v6h-6"/><path d="M12 8v4l3 2"/>',
  shield: '<path d="M12 2l8 3v6c0 5-3.5 8.5-8 11-4.5-2.5-8-6-8-11V5z"/><path d="M9 12l2 2 4-4"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  note: '<path d="M6 3h9l4 4v14H6z"/><path d="M15 3v4h4M9 12h7M9 16h5"/>',
  calc: '<rect x="4" y="2.5" width="16" height="19" rx="2.5"/><path d="M8 7h8M8 12h2M14 12h2M8 16h2M14 16h2"/>',
  scissors: '<circle cx="6" cy="6" r="2.4"/><circle cx="6" cy="18" r="2.4"/><path d="M8 8l11 11M8 16L19 5"/>',
  keyboard: '<rect x="2" y="5" width="20" height="14" rx="2"/><path d="M6 9h.01M10 9h.01M14 9h.01M18 9h.01M8 16h8"/>',
  search: '<circle cx="10" cy="10" r="6"/><path d="M15 15l6 6"/>',
  remote: '<rect x="2" y="4" width="20" height="13" rx="2"/><path d="M8 21h8M12 17v4"/><path d="M10 8l4 2.5-4 2.5z"/>',
  folder: '<path d="M3 6h7l2 2h9v11H3z"/>',
  terminal: '<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M6 9l3 3-3 3M12 15h5"/>',
  activity: '<path d="M3 12h4l3-8 4 16 3-8h4"/>',
  trash: '<path d="M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 11v6M14 11v6"/>',
  chip: '<rect x="6" y="6" width="12" height="12" rx="2"/><rect x="10" y="10" width="4" height="4"/><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"/>',
  network: '<circle cx="12" cy="5" r="2"/><circle cx="5" cy="18" r="2"/><circle cx="19" cy="18" r="2"/><path d="M12 7v4M12 11L5 16M12 11l7 5"/>'
};
export const launcherSvg = (key) =>
  `<svg viewBox="0 0 24 24" aria-hidden="true">${LAUNCHER_ICONS[key] || LAUNCHER_ICONS.gear}</svg>`;

/** 预设尺寸（设计像素）。和后端 config.rs 的 dims() 是同一套数：
 *  小 102×102、中 210×102、大 210×126。
 *  宽高都是吸附网格（main.js 的 GRID = 6）的整数倍，且中/大宽度 = 两个小 + 一条缝：
 *  2 × 102 + 6 = 210，所以两张小卡并排正好和一张中卡同宽、同一条缝。
 *  尺寸不再靠拖拉，一律从这三档里选，组件之间才能对得齐。 */
export const S = 102;
/** 最小缝隙，同时也是吸附网格的步进（main.js 的 GRID） */
export const GAP = 6;
export const MW = 2 * S + GAP;
export const SIZE_DIMS = {
  s: [S, S],
  m: [MW, S],
  l: [MW, S + 24]
};
export const SIZE_LABEL = { s: '小', m: '中', l: '大' };
export const dimsOf = (size) => SIZE_DIMS[size] || SIZE_DIMS.m;

/** 音乐卡：尺寸不跟三档走，固定 642×102（和后端 config.rs 的 MUSIC_W / MUSIC_H 同源）。
 *  三段式上下叠放，210 宽的一行只放得下十来个字，歌词看不见；宽条才能边放歌边看词。
 *  宽是吸附网格 6 的整数倍，高正好等于中号卡，跟其它卡片同一行也能齐平。 */
export const MUSIC_W = 642;
export const MUSIC_H = 102;

/** perf 卡片：每列宽度固定 = PERF_CELL，卡片宽 = 列宽之和。
 *  最左侧永远有一列时间（不可增删），所以列数 = 指标数 + 1。
 *  和 config.rs 的 perf_dims() 是同一套数。 */
export const PERF_CELL = 90;
/** 卡片高度取中号卡（102）的一半 = 51：桌面上是一根横条，不是一块面板。
 *  这是全项目唯一不按吸附网格（6）取整的高度，竖向叠放时缝隙会差半格。 */
export const PERF_ROW_H = 51;
export function perfDims(count) {
  const n = Math.max(0, Math.min(12, count || 0));
  // 时间列永远在，哪怕一个指标都没选
  return [(n + 1) * PERF_CELL, PERF_ROW_H];
}

/* ---------------- 游戏性能：共享指标定义 ---------------- */

/**
 * 控制中心与桌面组件共用同一张表，避免名字 / 单位两边漂移。
 * need: true = 要管理员权限；'game' = 只在游戏模式出现。
 *
 * 温度不是独立指标：它是主指标的一个开关（`temp: true` 的列才能开），
 * 选中「CPU」之后才谈得上「CPU 温度」，所以表里不再有 cpuTemp / diskTemp 这些键。
 * 普通内存条没有温度传感器，内存这一项天生没有 `temp`。
 */
export const PERF_METRICS = [
  { key: 'cpu',  name: 'CPU',  unit: '%',    desc: '使用率',        need: false,  temp: true },
  { key: 'mem',  name: '内存', unit: '%',    desc: '使用率',        need: false },
  { key: 'disk', name: '硬盘', unit: '%',    desc: '容量占用',      need: false,  temp: true },
  { key: 'gpu',  name: '显卡', unit: '%',    desc: 'GPU 使用率',    need: true,   temp: true },
  { key: 'up',   name: '上行', unit: 'MB/s', desc: '发送速率',      need: false },
  { key: 'down', name: '下行', unit: 'MB/s', desc: '接收速率',      need: false },
  { key: 'fps',  name: 'FPS',  unit: '',     desc: 'ETW · 仅游戏模式', need: 'game' }
];

/** 每列一个强调色：小圆点与走势线同色，扫一眼就知道在看哪个指标。 */
const PERF_HUE = {
  cpu: '#2fb8e6',
  mem: '#9b8cf5',
  disk: '#e3ae3c',
  down: '#3fbe86', up: '#3fbe86',
  gpu: '#ee6f9b',
  fps: '#e2622c'
};

/** 一列的颜色：优先读 CSS 里的 --pf-hue（时间列在 CSS 里指向 --accent），
 *  读不到或不是十六进制就退回 PERF_HUE。色点、走势线、色谱色带都走这一个来源。 */
const hueOf = (el) => {
  const v = getComputedStyle(el).getPropertyValue('--pf-hue').trim();
  return /^#[0-9a-f]{3,8}$/i.test(v) ? v : PERF_HUE[el.dataset.key] || '#8a8a8a';
};

/** #rrggbb（或 #rgb）→ rgba(r, g, b, a)。
 *  色谱的色带要带透明度，用 color-mix 会要求 Chromium 111 / Safari 16.2 以上，
 *  这里只做一次十六进制拆位，不依赖浏览器版本。 */
const rgbaOf = (hex, a) => {
  const h = String(hex || '#8a8a8a').replace('#', '');
  const full = h.length === 3 ? h.split('').map((c) => c + c).join('') : h;
  const n = parseInt(full, 16) || 0x8a8a8a;
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`;
};

/**
 * 色带在哪个颜色空间里插值。sRGB 直接插值是两色之间的**直线**：互补的两色在中点会一起
 * 掉进灰里（紫→琥珀、粉→绿都是这样），那一段既不鲜艳也不是任何一列的颜色，看着就是一道
 * 生硬的分界。oklch 里色相沿色轮走、明度与彩度各自插值，中间经过的是真正介于两者之间的
 * 那些色相，过渡才是连续的。Safari 16.4 之前的 WebKit 不认这个语法，检测不到就退回 sRGB。
 */
const WASH_SPACE = (() => {
  try {
    return CSS.supports('background-image', 'linear-gradient(90deg in oklch, #000, #fff)') ? ' in oklch' : '';
  } catch {
    return '';
  }
})();

/**
 * 色谱材质下整条横条的底色：**一道横向色带**，不是每列一块色底。
 * 每列色相落在自己列的中线上，相邻两列之间由浏览器平滑插值，
 * 列缝处没有颜色突变，也就没有可辨认的竖边——这正是「颜色不要再当分隔线」的意思。
 * 两端淡成透明，卡片左右边缘不会切出色块。
 * 透明度 0.24：再淡，中间那几段偏暗的色相会糊进深色卡面，看起来是「有颜色 → 没颜色 →
 * 有颜色」，反而更像一道分界；再浓就压过文字。
 */
function perfWash(hues, alpha = 0.24) {
  if (!hues.length) return 'none';
  const n = hues.length;
  const stops = [`${rgbaOf(hues[0], 0)} 0%`];
  hues.forEach((h, i) => {
    stops.push(`${rgbaOf(h, alpha)} ${(((i + 0.5) / n) * 100).toFixed(2)}%`);
  });
  stops.push(`${rgbaOf(hues[n - 1], 0)} 100%`);
  return `linear-gradient(90deg${WASH_SPACE}, ${stops.join(', ')})`;
}

const gbOf = (bytes) => (Number.isFinite(bytes) && bytes > 0 ? bytes / 1073741824 : 0);
/** GB 文本：上了 100G 就不要小数位，否则一列里塞不下 */
const gbText = (bytes) => {
  const g = gbOf(bytes);
  return g >= 100 ? String(Math.round(g)) : g.toFixed(1);
};
const ghzText = (mhz) => {
  if (!Number.isFinite(mhz) || mhz <= 0) return '';
  return mhz >= 1000 ? `${(mhz / 1000).toFixed(2)} GHz` : `${Math.round(mhz)} MHz`;
};
const speedText = (bps) => {
  const d = speed(bps);
  return `${d.v} ${d.u}`;
};

/**
 * 一列要显示的东西：右上角量程（可选温度）、大字数值、下面一行副信息。
 * 温度 / GPU 这类要管理员权限的指标，没授权就整列 N/A，不拿载荷里的值兜底。
 *
 * 温度是主指标的附属信息，不是独立一列：`showTemp` 打开时标题行右端显示「49°」，
 * 数值与走势线仍然是主指标的。温度**不**再叠一条走势线——绘图区只有 74×13 的可用墨区，
 * 两条线叠在一起谁也读不出来；而温度在游戏场景里是「有没有过热」的阈值判断，
 * 一个数字 + 档位颜色（≥70 转黄、≥85 转红）就够，趋势交给主指标那张图。
 *
 * `peerShown`：上行与下行两列同时在场。这两列的副信息本来是「反方向速率」，
 * 只开其中一列时它补上另一个数、省得为看一眼再开一列；两列都在时，对方的数值已经
 * 是旁边那一列的大字了，副信息再写一遍就是同一组数字在屏幕上出现两次，所以这时不写。
 */
function perfColumn(key, s, admin, showTemp, peerShown) {
  const def = PERF_METRICS.find((m) => m.key === key);
  const pct = (n) => (Number.isFinite(n) ? `${Math.round(n)}%` : '');
  const v = s?.[key];
  const num = Number.isFinite(v) ? v : null;
  const deny = def?.need === true && !admin;
  const na = deny || num === null;

  // 温度：只有能显示温度的主指标才查，值仍然受管理员权限约束（传感器走提权助手）
  const tempKey = showTemp && def?.temp ? `${key}Temp` : '';
  const tv = tempKey && admin ? s?.[tempKey] : null;
  const tempText = tempKey ? (Number.isFinite(tv) ? `${Math.round(tv)}°` : '—') : '';
  const heat = Number.isFinite(tv) ? (tv >= 85 ? 'hot' : tv >= 70 ? 'warm' : '') : '';

  switch (key) {
    case 'cpu':
      return { na, cap: '100%', value: na ? 'N/A' : String(Math.round(v)), unit: na ? '' : '%',
        sub: [ghzText(s?.cpuFreq)].filter(Boolean), fixedMax: 100, temp: tempText, heat };
    case 'mem': {
      const used = gbOf(s?.memUsed);
      const total = gbOf(s?.memTotal);
      return {
        na, cap: total ? `${gbText(s.memTotal)} GB` : '100%',
        // 有总量就写「23.7 GB」，只剩百分比时退回百分数
        value: na ? 'N/A' : used ? gbText(s.memUsed) : String(Math.round(v)),
        unit: na ? '' : used ? 'GB' : '%',
        sub: [pct(v)].filter(Boolean),
        fixedMax: 100, temp: tempText, heat
      };
    }
    case 'disk':
      return {
        na, cap: gbOf(s?.diskTotal) ? `${gbText(s.diskTotal)} GB` : '100%',
        value: na ? 'N/A' : String(Math.round(v)), unit: na ? '' : '%',
        sub: gbOf(s?.diskFree) ? [`剩余 ${gbText(s.diskFree)} GB`] : [],
        fixedMax: 100, temp: tempText, heat
      };
    case 'gpu':
      return { na, cap: '100%', value: na ? 'N/A' : String(Math.round(v)), unit: na ? '' : '%',
        sub: [], fixedMax: 100, temp: tempText, heat };
    case 'down':
    case 'up': {
      const other = key === 'down' ? s?.up : s?.down;
      const label = key === 'down' ? '发' : '收';
      const rate = linkRate(s?.link_speed);
      return {
        na, cap: rate.v ? `${rate.v}${rate.u}` : '',
        value: na ? 'N/A' : speed(v).v, unit: na ? '' : speed(v).u,
        sub: !peerShown && Number.isFinite(other) ? [`${label} ${speedText(other)}`] : [],
        fixedMax: 0, temp: tempText, heat
      };
    }
    case 'fps':
      // FPS 没有量程上限，走势线自己缩放
      return { na, cap: '', value: na ? 'N/A' : String(Math.round(v)), unit: '', sub: [], fixedMax: 0, temp: tempText, heat };
    default:
      return { na, cap: '', value: na ? 'N/A' : String(Math.round(v ?? 0)), unit: '', sub: [], fixedMax: 0, temp: tempText, heat };
  }
}

/**
 * 时钟是否显示秒。托盘菜单可切换，切换后下一次 tick 就生效——
 * 不重建组件，避免卡片闪一下。
 */
let SHOW_SECONDS = true;
export function setShowSeconds(on) {
  SHOW_SECONDS = !!on;
}
/** 秒的部分，不显示时为空串 */
const secSpan = (s) => (SHOW_SECONDS ? `<small>${pad2(s)}</small>` : '');

/** 表盘直径：跟着卡片内部可用尺寸走。
 *  以前在 mount 时算一次、且写死 140 上限，卡片放大后表盘不动，看起来像没生效。
 *  现在每次 tick 都对一次尺寸，拉角、换布局、首帧都能跟上。 */
const dialSize = (body) => {
  if (!body) return 120;
  // .body 上下 12px、左右 13px 的内边距要扣掉，否则表盘会顶到卡片边缘
  const h = body.clientHeight - 26;
  // 右边那块时间/日期是按内容占宽的、压不扁，以前按「宽度 × 0.56」估，
  // 卡片拉到最小时估多了，表盘就压到「22:40」上面。直接量它。
  const side = body.querySelector('.ck-side');
  const sideW = side ? side.offsetWidth : 88;
  const w = body.clientWidth - 26 - sideW - 14; // 内边距 + .ck 的 gap
  return Math.round(Math.max(64, Math.min(h, w, 320)));
};

function dialSvg(size) {
  const c = size / 2;
  const r = c - 5;
  let ticks = '';
  for (let i = 0; i < 60; i++) {
    const a = (i * 6 * Math.PI) / 180;
    const major = i % 5 === 0;
    const inner = major ? r - 6.5 : r - 3;
    const x1 = (c + Math.sin(a) * r).toFixed(2);
    const y1 = (c - Math.cos(a) * r).toFixed(2);
    const x2 = (c + Math.sin(a) * inner).toFixed(2);
    const y2 = (c - Math.cos(a) * inner).toFixed(2);
    ticks += `<line x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" stroke="currentColor" stroke-width="${major ? 1.5 : 0.7}" opacity="${major ? 0.55 : 0.2}" stroke-linecap="round"/>`;
  }
  const hourHand = (r * 0.5).toFixed(1);
  const minHand = (r * 0.72).toFixed(1);
  const secHand = (r * 0.78).toFixed(1);
  return `
  <svg class="ck-dial" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">
    <circle cx="${c}" cy="${c}" r="${r + 2.5}" fill="none" stroke="currentColor" stroke-width="0.8" opacity="0.14"/>
    ${ticks}
    <g class="h-hour">
      <line x1="${c}" y1="${c + 4}" x2="${c}" y2="${c - hourHand}" stroke="currentColor" stroke-width="3.2" stroke-linecap="round" opacity="0.85"/>
    </g>
    <g class="h-min">
      <line x1="${c}" y1="${c + 5}" x2="${c}" y2="${c - minHand}" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" opacity="0.85"/>
    </g>
    <g class="h-sec">
      <line x1="${c}" y1="${c + 7}" x2="${c}" y2="${c - secHand}" stroke="#e2622c" stroke-width="1" stroke-linecap="round"/>
    </g>
    <circle cx="${c}" cy="${c}" r="2.4" fill="#e2622c"/>
  </svg>`;
}

export const REGISTRY = {
  /* ---------------- 天气 ---------------- */
  weather: {
    kind: 'weather',
    name: '天气',
    desc: '实时温度、天气状况与逐时预报',
    sizes: ['s', 'm'],
    def: 'm',
    preview: (size) =>
      size === 's' ? `<b>17°</b><span>多云</span>` : `<b>17°</b><span>多云 · 20°/15°</span>`,
    mount(body) {
      body.innerHTML = `
        <div class="wx-head"><span class="wx-city">天气</span><span class="wx-src"></span></div>
        <div class="wx-mid">
          <div class="wx-temp num">--<sup>°</sup></div>
          <div class="wx-meta">
            <div class="wx-cond">${wxIcon('cloud')}<span>获取中</span></div>
            <div class="wx-hilo">最高 -- · 最低 --</div>
          </div>
        </div>
        <div class="wx-hours"></div>`;

      const city = body.querySelector('.wx-city');
      const src = body.querySelector('.wx-src');
      const temp = body.querySelector('.wx-temp');
      const cond = body.querySelector('.wx-cond');
      const hilo = body.querySelector('.wx-hilo');
      const hours = body.querySelector('.wx-hours');

      const empty = (msg) => {
        city.textContent = '天气';
        temp.innerHTML = '--<sup>°</sup>';
        cond.innerHTML = `<span>${esc(msg)}</span>`;
        hilo.textContent = '检查网络后重试';
        hours.innerHTML = '';
      };

      return {
        weather(w) {
          if (!w) return empty('暂不可用');
          city.textContent = w.city || '天气';
          const card = body.closest('.card');
          if (card) card.title = w.admin ? `${w.admin}` : '';
          src.textContent = w.source === 'wttr.in' ? 'wttr' : '';
          temp.innerHTML = `${w.temp}<sup>°</sup>`;
          cond.innerHTML = `${wxIcon(w.icon)}<span>${esc(w.cond)}</span>`;
          hilo.textContent = `最高 ${w.high}° · 最低 ${w.low}°`;
          hours.innerHTML = (w.hours || [])
            .slice(0, 6)
            .map(
              (h) =>
                `<div class="h${h.tomorrow ? ' tmr' : ''}" title="${h.tomorrow ? '明天 ' : ''}${esc(h.label)}">` +
                `<span>${esc(h.label)}</span>${wxIcon(h.icon, 13)}<b>${h.temp}°</b></div>`
            )
            .join('');
        },
        weatherLoading() {
          empty('获取中');
          hilo.textContent = '正在获取这个地区的天气…';
        },
        weatherError() {
          empty('天气不可用');
        },
        onSizeChange() {},
      };
    }
  },

  /* ---------------- 模拟时钟 ---------------- */
  clock: {
    kind: 'clock',
    name: '模拟时钟',
    desc: '实时走针，附日期与本地时区',
    sizes: ['s', 'm'],
    def: 'm',
    preview: (size) =>
      size === 's' ? `<b>表盘</b><span>11月15日 周日</span>` : `<b>16:21</b><span>模拟表盘</span>`,
    mount(body) {
      body.innerHTML = `<div class="ck"><div class="ck-dial-slot"></div>
        <div class="ck-side">
          <div class="ck-time num">--:--</div>
          <div class="ck-date"></div>
          <div class="ck-zone"><span class="dot" style="background:#35ab68"></span>本地时间</div>
        </div></div>`;
      const slot = body.querySelector('.ck-dial-slot');
      const time = body.querySelector('.ck-time');
      const date = body.querySelector('.ck-date');

      let size = 0;
      let hands = null;

      const build = () => {
        const s = Math.max(72, dialSize(body));
        if (Math.abs(s - size) < 4) return;
        size = s;
        slot.innerHTML = dialSvg(s);
        hands = {
          h: slot.querySelector('.h-hour'),
          m: slot.querySelector('.h-min'),
          s: slot.querySelector('.h-sec'),
          c: s / 2
        };
      };

      const tick = () => {
        const d = new Date();
        time.innerHTML = `${pad2(d.getHours())}:${pad2(d.getMinutes())}${secSpan(d.getSeconds())}`;
        date.textContent = `${d.getMonth() + 1}月${d.getDate()}日 周${WEEK[d.getDay()]}`;
        // 不能只在 mount 里画一次：那时卡片还没 place() 定尺寸，只能拿到 0，
        // 表盘会永远停在最小档。每秒对一次尺寸，拉角/换布局/首帧都自动跟上。
        build();
        if (!hands) return;
        const sec = d.getSeconds();
        const min = d.getMinutes() + sec / 60;
        const hour = (d.getHours() % 12) + min / 60;
        const { c } = hands;
        hands.h.setAttribute('transform', `rotate(${hour * 30} ${c} ${c})`);
        hands.m.setAttribute('transform', `rotate(${min * 6} ${c} ${c})`);
        hands.s.setAttribute('transform', `rotate(${sec * 6} ${c} ${c})`);
      };

      tick();
      // 首帧再补一次：mount 发生在 place() 之前，等布局落定才拿得到真实尺寸
      requestAnimationFrame(tick);
      const timer = setInterval(tick, 1000);
      return {
        tick,
        onSizeChange: () => {
          size = 0;
          build();
          tick();
        },
        destroy: () => clearInterval(timer)
      };
    }
  },

  /* ---------------- 数字时钟 ---------------- */
  digital: {
    kind: 'digital',
    name: '数字时钟',
    desc: '极简大字号时间',
    sizes: ['s', 'm'],
    def: 's',
    preview: () => `<b>16:21</b><span>11月15日</span>`,
    mount(body) {
      body.innerHTML = `<div class="dg"><div class="dg-time num"></div><div class="dg-date"></div></div>`;
      const t = body.querySelector('.dg-time');
      const d = body.querySelector('.dg-date');
      const tick = () => {
        const now = new Date();
        t.innerHTML = `${pad2(now.getHours())}:${pad2(now.getMinutes())}${secSpan(now.getSeconds())}`;
        d.textContent = `${now.getMonth() + 1}月${now.getDate()}日 周${WEEK[now.getDay()]}`;
      };
      tick();
      const timer = setInterval(tick, 1000);
      return { tick, destroy: () => clearInterval(timer) };
    }
  },

  /* ---------------- 日历 ---------------- */
  calendar: {
    kind: 'calendar',
    name: '日历',
    desc: '当月网格与今日高亮',
    sizes: ['m'],
    def: 'm',
    preview: () => `<b>15</b><span>11月 · 周日</span>`,
    mount(body) {
      body.innerHTML = `<div class="cd">
          <div class="cd-today"><div class="cd-day num"></div><div class="cd-mw"></div></div>
          <div class="cd-month"><div class="cd-week"></div><div class="cd-grid"></div></div>
        </div>`;
      const day = body.querySelector('.cd-day');
      const mw = body.querySelector('.cd-mw');
      const week = body.querySelector('.cd-week');
      const grid = body.querySelector('.cd-grid');

      // 周一开头，符合国内日历习惯
      week.innerHTML = ['一', '二', '三', '四', '五', '六', '日'].map((w) => `<span>${w}</span>`).join('');

      const paint = () => {
        const now = new Date();
        const y = now.getFullYear();
        const m = now.getMonth();
        const today = now.getDate();
        day.textContent = today;
        mw.textContent = `${m + 1}月 · 周${WEEK[now.getDay()]}`;

        const first = new Date(y, m, 1);
        const offset = (first.getDay() + 6) % 7;
        const days = new Date(y, m + 1, 0).getDate();
        const prevDays = new Date(y, m, 0).getDate();

        let html = '';
        for (let i = offset - 1; i >= 0; i--) html += `<span class="dim">${prevDays - i}</span>`;
        for (let d = 1; d <= days; d++) {
          html += `<span class="${d === today ? 'now' : ''}">${d}</span>`;
        }
        const tail = (7 - ((offset + days) % 7)) % 7;
        for (let d = 1; d <= tail; d++) html += `<span class="dim">${d}</span>`;
        grid.innerHTML = html;
      };

      paint();
      // 跨天时自动翻页
      const timer = setInterval(paint, 60_000);
      return { destroy: () => clearInterval(timer) };
    }
  },

  /* ---------------- 系统监视 ---------------- */
  system: {
    kind: 'system',
    name: '系统监视',
    desc: 'CPU / 内存 / 磁盘与 CPU 走势（运行时长取系统开机时间）',
    sizes: ['s', 'm'],
    def: 'm',
    preview: () => `<b>12%</b><span>CPU · 内存 · 磁盘</span>`,
    mount(body) {
      body.innerHTML = `
        <div class="sys-rows">
          <div class="sys-row"><span>CPU</span><div class="bar cpu"><i style="width:0%"></i></div><b class="v-cpu">--</b></div>
          <div class="sys-row"><span>内存</span><div class="bar mem"><i style="width:0%"></i></div><b class="v-mem">--</b></div>
          <div class="sys-row"><span>磁盘</span><div class="bar disk"><i style="width:0%"></i></div><b class="v-disk">--</b></div>
        </div>
        <svg class="sys-spark" preserveAspectRatio="none"></svg>
        <div class="sys-foot"><span class="up">--</span><span class="cores"></span></div>`;

      const bar = (k) => body.querySelector(`.bar.${k} i`);
      const val = (k) => body.querySelector(`.v-${k}`);
      const svg = body.querySelector('.sys-spark');
      const up = body.querySelector('.up');
      const cores = body.querySelector('.cores');

      const hist = [];
      let seeded = false;

      const drawSpark = () => {
        const w = svg.clientWidth || 260;
        const h = svg.clientHeight || 30;
        const { line, area } = spark(hist, w, h, 1.5, 100);
        svg.setAttribute('viewBox', `0 0 ${w} ${h}`);
        svg.innerHTML = `
          <defs><linearGradient id="sg" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0" stop-color="#3d8bf0" stop-opacity=".22"/>
            <stop offset="1" stop-color="#3d8bf0" stop-opacity="0"/>
          </linearGradient></defs>
          <path d="${area}" fill="url(#sg)"/>
          <path d="${line}" fill="none" stroke="#3d8bf0" stroke-width="1.4" stroke-linejoin="round" stroke-linecap="round" opacity=".85"/>`;
      };

      return {
        metrics(s) {
          if (!s) return;
          bar('cpu').style.width = `${s.cpu}%`;
          bar('mem').style.width = `${s.mem}%`;
          bar('disk').style.width = `${s.disk}%`;
          val('cpu').textContent = `${Math.round(s.cpu)}%`;
          val('mem').textContent = `${Math.round(s.mem)}%`;
          val('disk').textContent = `${Math.round(s.disk)}%`;
          up.textContent = `已运行 ${Math.floor(s.uptime / 3600)}h`;
          up.title = '取系统开机时间；Windows 快速启动下关机不会归零';
          cores.textContent = `${s.cores} 核`;

          if (!seeded) {
            for (let i = 0; i < 10; i++) hist.push(s.cpu);
            seeded = true;
          }
          hist.push(s.cpu);
          if (hist.length > 40) hist.shift();
          drawSpark();
        },
        onSizeChange: drawSpark
      };
    }
  },

  /* ---------------- 网络 ---------------- */
  network: {
    kind: 'network',
    name: '网络',
    desc: '上下行速率、协商速率、延迟、信号、无线名称与 IP',
    sizes: ['s', 'm'],
    def: 'm',
    preview: (size) =>
      size === 's' ? `<b>12.4</b><span>MB/s</span>` : `<b>12.4</b><span>MB/s · 18ms</span>`,
    mount(body) {
      // 右上角只放图标：无线 / 有线 / 未连接三态一眼可辨，字数留给协商速率。
      // 具体是哪条链路、哪个 SSID、完整速率写在徽标的 title 里。
      const NET_ICON = {
        wifi: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M2.5 8.6a15 15 0 0 1 19 0"/><path d="M6 12.5a10 10 0 0 1 12 0"/><path d="M9.4 16.3a5 5 0 0 1 5.2 0"/><circle cx="12" cy="19.7" r="1.2" fill="currentColor" stroke="none"/></svg>`,
        ethernet: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="12" rx="2"/><path d="M8.5 20.5h7"/></svg>`,
        none: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M2.5 8.6a15 15 0 0 1 6-3.6"/><path d="M15.5 5.1a15 15 0 0 1 6 3.5"/><path d="M6 12.5a10 10 0 0 1 3.2-2"/><path d="M15 10.6a10 10 0 0 1 3 1.9"/><path d="M9.4 16.3a5 5 0 0 1 5.2 0"/><circle cx="12" cy="19.7" r="1.2" fill="currentColor" stroke="none"/><path d="M4 20.5L20 3.5"/></svg>`
      };

      body.innerHTML = `
        <div class="net-top">
          <span>网络</span>
          <span class="net-on"><i></i>在线</span>
          <span class="net-link"><i class="ic"></i><b class="rate"></b></span>
        </div>
        <div class="net-mid">
          <div class="net-main">
            <div class="net-num"><b class="down">--</b><em class="downU">KB/s</em></div>
            <div class="net-up">↑ 上行 <b class="up">--</b><span class="upU">KB/s</span></div>
          </div>
          <svg class="net-spark" preserveAspectRatio="none"></svg>
        </div>
        <div class="net-foot">
          <span>延迟 <b class="lat">--</b> ms</span>
          <span class="sigwrap"><em class="sig-lab">信号</em><span class="sig"><i></i><i></i><i></i><i></i></span><span class="ssid"></span></span>
          <span class="ip"></span>
        </div>`;

      const q = (s) => body.querySelector(s);
      const down = q('.down');
      const downU = q('.downU');
      const up = q('.up');
      const upU = q('.upU');
      const lat = q('.lat');
      const ip = q('.ip');
      const sparkEl = q('.net-spark');
      const linkBadge = q('.net-link');
      const linkIcon = q('.net-link .ic');
      const rate = q('.net-link .rate');
      const onDot = q('.net-on');
      const sigWrap = q('.sigwrap');
      const sigLab = q('.sig-lab');
      const ssid = q('.ssid');
      const bars = body.querySelectorAll('.sig i');
      // 图标只在链路类型变化时重画：每秒重建一次 SVG 会白烧解析
      let kindNow = '';

      const drawSpark = (downHist, upHist) => {
        const w = sparkEl.clientWidth || 92;
        const h = sparkEl.clientHeight || 38;
        const prep = (hist) => {
          const raw = (hist || []).slice(-16);
          // 采样点不够时用首个真实值向左补齐，曲线从平线开始长
          return raw.length ? Array(Math.max(0, 16 - raw.length)).fill(raw[0]).concat(raw) : [];
        };
        const downVals = prep(downHist);
        const upVals = prep(upHist);
        // 上下行共用一个量程，两条线的高度才有可比性
        const max = Math.max(1, Math.max(0, ...downVals, ...upVals) * 1.12);
        const downSpark = spark(downVals, w, h, 2, max);
        const upSpark = spark(upVals, w, h, 2, max);
        sparkEl.setAttribute('viewBox', `0 0 ${w} ${h}`);
        sparkEl.innerHTML = `
          <defs>
            <linearGradient id="ng" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0" stop-color="#3d8bf0" stop-opacity=".24"/>
              <stop offset="1" stop-color="#3d8bf0" stop-opacity="0"/>
            </linearGradient>
            <linearGradient id="ug" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0" stop-color="#a98a76" stop-opacity=".2"/>
              <stop offset="1" stop-color="#a98a76" stop-opacity="0"/>
            </linearGradient>
          </defs>
          <path d="${downSpark.area}" fill="url(#ng)"/>
          <path d="${upSpark.area}" fill="url(#ug)"/>
          <path d="${downSpark.line}" fill="none" stroke="#3d8bf0" stroke-width="1.4" stroke-linejoin="round" stroke-linecap="round"/>
          <path d="${upSpark.line}" fill="none" stroke="#a98a76" stroke-width="1.4" stroke-dasharray="4 3" stroke-linejoin="round" stroke-linecap="round"/>`;
      };

      return {
        metrics(s) {
          if (!s) return;
          const d = speed(s.down);
          const u = speed(s.up);
          down.textContent = d.v;
          downU.textContent = d.u;
          up.textContent = u.v;
          upU.textContent = u.u;
          lat.textContent = s.latency ? String(s.latency) : '--';
          ip.textContent = s.ip || '';
          // 悬停能看到「这块 IP 属于哪块网卡」，排查多网卡时很有用
          ip.title = s.iface ? `${s.iface} · ${s.ip}` : s.ip || '';

          const l = s.link || {};
          const kind = l.kind === 'wifi' ? 'wifi' : l.kind === 'ethernet' ? 'ethernet' : 'none';
          const wifi = kind === 'wifi';

          // 右上角：链路图标 + 协商速率（有线是自协商结果，Wi-Fi 是当前物理层速率）。
          // 取不到速率就只剩图标，CSS 用 :empty 把它收起，不留空档
          const r = linkRate(s.link_speed);
          rate.textContent = r.v ? `${r.v}${r.u}` : '';
          if (kind !== kindNow) {
            linkIcon.innerHTML = NET_ICON[kind];
            linkBadge.classList.toggle('off', kind === 'none');
            // 断网时再挂一个绿点「在线」自相矛盾，整块收掉
            onDot.style.display = kind === 'none' ? 'none' : '';
            kindNow = kind;
          }

          // 徽标里没有文字了，具体链路 / SSID / 完整速率改到悬停里看
          const parts = [];
          if (wifi) parts.push('Wi-Fi', l.ssid);
          else parts.push(kind === 'ethernet' ? '有线' : '未连接');
          if (r.full) parts.push(`协商速率 ${r.full}`);
          linkBadge.title = parts.filter(Boolean).join(' · ');

          if (wifi) {
            sigWrap.style.display = '';
            const on = Number.isFinite(l.signal) ? Math.max(1, Math.ceil(l.signal / 25)) : 0;
            bars.forEach((b, i) => b.classList.toggle('on', i < on));
            // 无线名称跟在信号格后面：右上角腾出来只放图标 + 速率。
            // 有名称时省掉「信号」二字（信号格本身就能说明），把宽度让给名称与 IP——
            // 一行 184px 塞不下「延迟 + 信号 + 名称 + IP」四段
            ssid.textContent = l.ssid || '';
            ssid.title = l.ssid || '';
            ssid.style.display = l.ssid ? '' : 'none';
            sigLab.style.display = l.ssid ? 'none' : '';
          } else {
            // 有线上没有「信号」这个概念，整块隐藏比显示满格更诚实
            sigWrap.style.display = 'none';
          }
          drawSpark(s.down_history, s.up_history);
        },
        onSizeChange: () => drawSpark([], [])
      };
    }
  },

  /* ---------------- 系统入口 ---------------- */
  launcher: {
    kind: 'launcher',
    name: '系统入口',
    desc: '10 个常用系统入口，点一下直达',
    sizes: ['m'],
    def: 'm',
    preview: () => `<b>10 项</b><span>常用系统入口</span>`,
    mount(body, ctx) {
      let favs = Array.isArray(ctx?.favorites?.()) ? ctx.favorites().slice(0, 10) : [];
      const entries = () => (Array.isArray(ctx?.entries?.()) ? ctx.entries() : []);
      body.innerHTML = `<div class="lk-head"><span>系统入口</span>
        <button class="lk-more" title="查看全部入口" aria-label="查看全部入口">›</button></div>
        <div class="lk-grid"></div>`;
      const grid = body.querySelector('.lk-grid');
      const more = body.querySelector('.lk-more');

      function paint() {
        const all = entries();
        grid.innerHTML = favs
          .map((id) => all.find((e) => e.id === id))
          .filter(Boolean)
          .slice(0, 10)
          .map(
            (e) => `<button class="lk-slot" data-id="${esc(e.id)}" title="${esc(e.name)} · ${esc(e.cmd)}">
              ${launcherSvg(e.icon)}<span class="lk-lb">${esc(e.name)}</span></button>`
          )
          .join('');
      }

      grid.addEventListener('click', (ev) => {
        const slot = ev.target.closest('.lk-slot');
        if (slot) ctx?.openEntry?.(slot.dataset.id);
      });
      more.addEventListener('click', (ev) => {
        ev.stopPropagation();
        ctx?.openPop?.();
      });
      paint();

      return {
        setFavorites(list) {
          favs = Array.isArray(list) ? list.slice(0, 10) : [];
          paint();
        }
      };
    }
  },

  /* ---------------- 备忘录 ---------------- */
  notes: {
    kind: 'notes',
    name: '备忘录',
    desc: '随手记两行，自动保存',
    sizes: ['m', 'l'],
    def: 'm',
    preview: () => `<b>…</b><span>随手记</span>`,
    mount(body, ctx) {
      body.innerHTML = `<div class="nt-head">备忘录</div>
        <textarea class="nt-area" placeholder="写点什么…" spellcheck="false"
          aria-label="备忘录正文"></textarea>`;
      const area = body.querySelector('.nt-area');
      // 正文改为存进 config.json（ctx.getNote / setNote）。旧版本存在 localStorage 的
      // `fy.note.<id>` 里：升级后第一次读出来做一次迁移，然后把旧键删掉，避免残留。
      const legacyKey = ctx?.id ? `fy.note.${ctx.id}` : '';
      let legacy = '';
      try {
        legacy = (legacyKey && localStorage.getItem(legacyKey)) || '';
      } catch (_) {
        // localStorage 被禁：直接走配置
      }
      const saved = ctx?.getNote?.() || '';
      area.value = saved || legacy;
      if (legacy && !saved) ctx?.setNote?.(legacy);
      if (legacy) {
        try {
          localStorage.removeItem(legacyKey);
        } catch (_) {
          // 删不掉也无所谓，已经迁到配置里了
        }
      }

      let timer = 0;
      area.addEventListener('input', () => {
        clearTimeout(timer);
        timer = setTimeout(() => ctx?.setNote?.(area.value), 300);
      });
      return { destroy: () => clearTimeout(timer) };
    }
  },

  /* ---------------- 音乐控制 ---------------- */
  /**
   * 三段式：上面跳动音符、中间歌词、下面播放控制。
   *
   * 数据全由后端推：`music(snap)` 是播放状态与曲目，`lyric({id, lines})` 是歌词，
   * `level({low, mid, high})` 是 WASAPI 回环算出来的三段能量。
   * 卡片自己不联网、不碰播放器，点击只是把动作交给后端。
   */
  music: {
    kind: 'music',
    name: '音乐控制',
    desc: '跳动的音符、逐行歌词与播放控制',
    sizes: ['m'],
    // 尺寸固定：右键菜单不出现换尺寸，控制中心的档位按钮也不出现
    fixed: [MUSIC_W, MUSIC_H],
    def: 'm',
    preview: () => `<b>♪</b><span>歌词 · 播放控制</span>`,
    mount(body, ctx) {
      const icon = {
        prev: '<path d="M4 2.5v9M13 2.5L5.6 7 13 11.5z"/>',
        next: '<path d="M12 2.5v9M3 2.5L10.4 7 3 11.5z"/>',
        // 16×16 里按视觉重心居中：三角形的重心落在 x≈8，两条竖线对称夹着 x=8
        play: '<path d="M5.5 3.2v9.6l7.8-4.8z"/>',
        pause: '<path d="M5.4 3v10M10.6 3v10" stroke-width="2"/>',
        repeat: '<g fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path d="M4.4 6.3V5.4A1.9 1.9 0 0 1 6.3 3.5h5.4a1.9 1.9 0 0 1 1.9 1.9v.5"/><path d="M11.6 9.7v.9a1.9 1.9 0 0 1-1.9 1.9H4.3a1.9 1.9 0 0 1-1.9-1.9v-.5"/><path d="m10.6 2.3 1.9 1.6-1.9 1.6"/><path d="m5.4 10.5-1.9 1.6 1.9 1.6"/></g><text x="8" y="9.8" font-size="5.2" text-anchor="middle" fill="currentColor" stroke="none">1</text>',
        // 播放列表：三行短横（末行短一截），和「播放顺序」的列表+箭头区分开
        list: '<path d="M3.2 4.2h9.6M3.2 8h9.6M3.2 11.8h5.6" fill="none" stroke-linecap="round"/>',
        // 顺序：列表 + 向下箭头（下一位按曲库顺序走）
        order: '<path d="M2.6 4.2h6.2M2.6 8h6.2M2.6 11.8h3.4" fill="none" stroke-linecap="round"/><path d="M12.4 3.4v7.4M10.4 8.8l2 2 2-2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>',
        // 随机：两根交叉的箭头
        shuffle: '<path d="M2.4 4.2h2.2l6 7.6h2.4M2.4 11.8h2.2l2-2.6" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="m11.8 2.4 1.9 1.8-1.9 1.8M11.8 9.8l1.9 1.8-1.9 1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/>',
        // 保存歌词：向下箭头落到一条横线上
        save: '<path d="M8 2.4v6.6M5.2 6.4 8 9.2l2.8-2.8M2.8 12.6h10.4" fill="none" stroke-linecap="round" stroke-linejoin="round"/>'
      };
      body.innerHTML = `
        <div class="mc">
          <div class="mc-viz" aria-hidden="true">${'<i></i>'.repeat(60)}</div>
          <div class="mc-mid">
            <div class="mc-now"><b class="mc-title">未在播放</b><span class="mc-artist"></span></div>
            <div class="mc-bar">
              <button class="mc-btn" data-act="prev" title="上一首" aria-label="上一首">
                <svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${icon.prev}</svg>
              </button>
              <button class="mc-btn play" data-act="toggle" title="播放 / 暂停" aria-label="播放或暂停">
                <svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${icon.play}</svg>
              </button>
              <button class="mc-btn" data-act="next" title="下一首" aria-label="下一首">
                <svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${icon.next}</svg>
              </button>
              <button class="mc-btn repeat" data-act="repeat" title="单曲循环" aria-label="单曲循环" aria-pressed="false" hidden>
                <svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${icon.repeat}</svg>
              </button>
              <button class="mc-btn order" data-act="order" title="播放顺序" aria-label="播放顺序" aria-pressed="false" hidden>
                <svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${icon.order}</svg>
              </button>
              <button class="mc-btn playlist" data-act="playlist" title="播放列表" aria-label="播放列表" hidden>
                <svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${icon.list}</svg>
              </button>
              <button class="mc-btn save-lyric" data-act="save-lyric" title="保存歌词" aria-label="保存歌词">
                <svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${icon.save}</svg>
              </button>
              <button class="mc-src" data-act="source" title="切到内置播放器" aria-label="切换播放来源">系统</button>
              <span class="mc-time num">0:00 / 0:00</span>
            </div>
            <div class="mc-prog" data-nodrag title="点一下跳转"><i></i></div>
          </div>
          <div class="mc-lyric">
            <div class="lyric-track base" aria-hidden="true"><span class="ly"></span><span class="ly"></span><span class="ly"></span></div>
            <div class="lyric-hl-window">
              <div class="lyric-track hl" aria-hidden="true"><span class="ly"></span><span class="ly"></span><span class="ly"></span></div>
            </div>
          </div>
        </div>`;

      const viz = [...body.querySelectorAll('.mc-viz i')];
      const title = body.querySelector('.mc-title');
      const artist = body.querySelector('.mc-artist');
      const lyricBox = body.querySelector('.mc-lyric');
      const lyricTracks = [...body.querySelectorAll('.lyric-track')];
      const baseLines = [...body.querySelectorAll('.lyric-track.base .ly')];
      const hlLines = [...body.querySelectorAll('.lyric-track.hl .ly')];
      const lnPrev = baseLines[0];
      const lnCur = baseLines[1];
      const lnNext = baseLines[2];
      const btnPrev = body.querySelector('[data-act="prev"]');
      const btnNext = body.querySelector('[data-act="next"]');
      const btnPlay = body.querySelector('[data-act="toggle"]');
      const btnRepeat = body.querySelector('[data-act="repeat"]');
      const btnOrder = body.querySelector('[data-act="order"]');
      const btnList = body.querySelector('[data-act="playlist"]');
      const btnSave = body.querySelector('[data-act="save-lyric"]');
      const btnSrc = body.querySelector('[data-act="source"]');
      const prog = body.querySelector('.mc-prog');
      const progFill = prog.querySelector('i');
      const time = body.querySelector('.mc-time');

      let snap = null;
      let basePos = 0;
      let baseAt = performance.now();
      let lyricId = '';
      let lines = [];
      let repeatOne = false;
      let orderMode = ctx?.musicOrder?.() === 'shuffle' ? 'shuffle' : 'order';
      let replayArmed = true;

      // 歌词是一条向左滚动的带子：高亮窗口固定在中间，只随当前句字数变宽；
      // 三句统一字号，不再放大当前句，也不做颜色交接动画。
      const applyLyricText = (t) => {
        const vals = [t.prev, t.cur, t.next];
        vals.forEach((v, i) => {
          if (baseLines[i]) baseLines[i].textContent = v;
          if (hlLines[i]) hlLines[i].textContent = v;
        });
      };

      const updateLyricTrack = () => {
        if (!lyricBox || !lyricTracks.length) return;
        const sync = () => {
          const width = lyricBox.clientWidth;
          if (!width) return;
          // offsetLeft / offsetWidth 是布局值，不受当前 transform 影响；
          // 用前一句宽度加 gap 估算会在缺句或字体未就绪时偏心。
          const curW = lnCur.offsetWidth;
          const center = lnCur.offsetLeft + curW / 2;
          const shift = center - width / 2;
          const safeW = Math.max(0, Math.min(width, curW + 12));
          lyricBox.style.setProperty('--hl-w', `${safeW.toFixed(2)}px`);
          lyricBox.style.setProperty('--hl-half', `${(safeW / 2).toFixed(2)}px`);
          lyricTracks.forEach((t) => {
            t.style.transform = `translateX(${(-shift).toFixed(2)}px)`;
          });
          if (!lyricBox.dataset.ready) lyricBox.dataset.ready = '1';
        };
        sync();
        // 首次挂载或字体晚到时，下一帧再按真实布局校正一次
        requestAnimationFrame(sync);
      };

      /* ---- 跳动音符：真实音频能量 → 铺满整行的竖条 ---- */
      // 60 根柱子铺满一行：左边 20 根跟低频、中间 22 根跟中频、右边 18 根跟高频。
      // 每根乘一个按位置变化的系数，相邻柱子不会整齐划一地一起升降。
      const bandOf = (i) => (i < 20 ? 0 : i < 42 ? 1 : 2);
      const gainOf = (i) => 0.55 + 0.45 * Math.abs(Math.sin(i * 0.53 + 0.4));
      const target = new Array(viz.length).fill(0);
      const cur = new Array(viz.length).fill(0);
      let raf = 0;

      const paintBars = () => {
        let alive = false;
        for (let i = 0; i < viz.length; i++) {
          const goal = target[i];
          // 上升快、回落慢：鼓点才打得出「跳」，静音时才慢慢塌下去
          cur[i] += (goal - cur[i]) * (goal > cur[i] ? 0.5 : 0.12);
          if (cur[i] < 0.004) cur[i] = 0;
          if (cur[i] > 0) alive = true;
          // 只动 transform，不改 height：60 根柱子每帧重排会拖慢桌面层
          viz[i].style.transform = `scaleY(${(0.08 + cur[i] * 0.92).toFixed(3)})`;
          viz[i].style.opacity = String(0.35 + cur[i] * 0.65);
        }
        raf = alive ? requestAnimationFrame(paintBars) : 0;
      };
      const kick = () => {
        if (!raf) raf = requestAnimationFrame(paintBars);
      };

      const level = (l) => {
        const band = [l?.low || 0, l?.mid || 0, l?.high || 0];
        for (let i = 0; i < viz.length; i++) {
          const v = band[bandOf(i)] * gainOf(i);
          target[i] = v > 0.02 ? Math.min(1, v) : 0;
        }
        kick();
      };

      /* ---- 歌词：一行三句，三句紧挨着横排，只用两三个空格的间距；当前句仍突出 ---- */
      const lyricAt = (ms) => {
        if (!lines.length) return -1;
        let lo = 0;
        let hi = lines.length - 1;
        let hit = -1;
        while (lo <= hi) {
          const mid = (lo + hi) >> 1;
          if (lines[mid].t <= ms) {
            hit = mid;
            lo = mid + 1;
          } else {
            hi = mid - 1;
          }
        }
        return hit;
      };

      const paintLyric = () => {
        let prev = '';
        let cur = '';
        let next = '';
        if (snap) {
          if (!lines.length) {
            // 浏览器里放的歌不给歌词（后端也停了匹配），说一句固定的话，
            // 别一直挂着「正在找歌词…」让人以为还在搜
            cur = snap.title
              ? snap.browser
                ? '浏览器播放 · 不匹配歌词'
                : snap.playing
                  ? '正在找歌词…'
                  : '暂无歌词'
              : '';
          } else {
            const at = lyricAt(posNow());
            const i = at < 0 ? 0 : at;
            prev = i > 0 ? lines[i - 1].s : '';
            cur = lines[i]?.s || '';
            next = lines[i + 1]?.s || '';
          }
        }
        const target = { prev, cur, next };
        if (
          lnPrev.textContent !== target.prev ||
          lnCur.textContent !== target.cur ||
          lnNext.textContent !== target.next
        ) {
          applyLyricText(target);
          updateLyricTrack();
        }
      };

      const fmt = (ms) => {
        const s = Math.max(0, Math.floor((ms || 0) / 1000));
        return `${Math.floor(s / 60)}:${pad2(s % 60)}`;
      };

      // SMTC 的进度是播放器汇报的，两拍之间会停住；播放中按本地时钟补齐，
      // 歌词和进度条才不会每 600ms 卡一下。
      const posNow = () => (snap?.playing ? basePos + (performance.now() - baseAt) : basePos);

      const paintProgress = () => {
        const dur = snap?.dur || 0;
        const pos = Math.min(posNow(), dur || posNow());
        progFill.style.width = `${dur > 0 ? Math.min(100, (pos / dur) * 100) : 0}%`;
        time.textContent = `${fmt(pos)} / ${fmt(dur)}`;
      };

      const paintButtons = () => {
        const playing = !!snap?.playing;
        btnPlay.innerHTML = `<svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${
          playing ? icon.pause : icon.play
        }</svg>`;
        btnPrev.disabled = !snap?.prev;
        btnNext.disabled = !snap?.next;
        btnRepeat.classList.toggle('on', repeatOne);
        btnRepeat.setAttribute('aria-pressed', String(repeatOne));
        body.parentElement?.setAttribute('data-playing', playing ? '1' : '0');
      };

      /** 顺序按钮的图标跟着模式换：三行=按曲库顺序，交叉箭头=随机。 */
      const paintOrder = () => {
        const shuffle = orderMode === 'shuffle';
        btnOrder.innerHTML = `<svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${
          shuffle ? icon.shuffle : icon.order
        }</svg>`;
        btnOrder.classList.toggle('on', shuffle);
        btnOrder.setAttribute('aria-pressed', String(shuffle));
        const label = shuffle ? '播放顺序：随机' : '播放顺序：顺序';
        btnOrder.title = label;
        btnOrder.setAttribute('aria-label', label);
      };

      /**
       * 保存歌词键：没配歌词目录、或者这一路压根没有歌词（浏览器）时不可点。
       * 两种条件都要看，所以单独算一次，配置变了和换歌时都调它。
       */
      const paintSave = () => {
        const dir = !!ctx?.musicSaveDir?.();
        const browser = !!snap?.browser;
        btnSave.disabled = !dir || browser;
        btnSave.title = browser
          ? '浏览器里放的歌没有歌词可保存'
          : dir
            ? '保存歌词到默认目录'
            : '保存歌词（先在控制中心加一个歌词目录）';
      };

      /**
       * 按播放模式重算按钮组。系统播放器（SMTC）没有曲库、也轮不到前端定顺序，
       * 播放列表 / 播放顺序 / 单曲循环三颗键整个不出现；保存歌词两边都留着——
       * 在线抓到的词同样值得落到本地目录，下次就不用再联网。
       */
      const settings = () => {
        const local = !!ctx?.musicLocal?.();
        for (const b of [btnRepeat, btnOrder, btnList]) b.hidden = !local;
        if (!local && repeatOne) {
          // 按钮藏了就别留着后台偷偷 seek(0)
          repeatOne = false;
          replayArmed = true;
          paintButtons();
        }
        orderMode = ctx?.musicOrder?.() === 'shuffle' ? 'shuffle' : 'order';
        paintOrder();
        // 来源键：写着当前用的是哪一路，点一下切到另一边。两种模式都留着，
        // 不然切到内置播放器后只能钻进控制中心才能改回系统播放器。
        btnSrc.textContent = local ? '内置' : '系统';
        btnSrc.dataset.local = local ? '1' : '0';
        const srcTip = local
          ? '当前用内置播放器，点一下切回系统播放器'
          : '当前接管系统播放器，点一下切到内置播放器';
        btnSrc.title = srcTip;
        btnSrc.setAttribute('aria-label', srcTip);
        paintSave();
      };

      const paintAll = () => {
        title.textContent = snap?.title || '未在播放';
        title.classList.toggle('dim', !snap?.title);
        artist.textContent = snap?.title
          ? [snap.artist, snap.app].filter(Boolean).join(' · ')
          : ctx?.musicLocal?.()
            ? '在曲库里点一首就开始播放'
            : '打开 QQ音乐 / 网易云音乐 即可接管';
        paintButtons();
        paintProgress();
        paintSave();
        paintLyric();
      };

      /* ---- 对外回调 ---- */
      const music = (s) => {
        snap = s || null;
        basePos = snap?.pos || 0;
        baseAt = performance.now();
        if ((s?.lyric_id || '') !== lyricId) {
          lyricId = s?.lyric_id || '';
          lines = Array.isArray(s?.lyric) ? s.lyric : [];
          replayArmed = true;
        } else if (Array.isArray(s?.lyric) && s.lyric.length) {
          // 同一首歌但后端这次带了歌词（缓存命中后补发）
          lines = s.lyric;
        }
        if (!snap?.playing) level(null);
        paintAll();
      };

      const lyric = (p) => {
        if (!p || (p.id || '') !== lyricId) return; // 换歌了，旧歌词不要
        lines = Array.isArray(p.lines) ? p.lines : [];
        paintLyric();
      };

      const timer = setInterval(() => {
        paintProgress();
        paintLyric();
        // 单曲循环：播到尾部就从头再来；手动上下首不受影响
        const dur = snap?.dur || 0;
        if (repeatOne && snap?.playing && dur > 0) {
          const pos = posNow();
          if (pos >= dur - 40 && replayArmed) {
            replayArmed = false;
            basePos = 0;
            baseAt = performance.now();
            ctx?.musicControl?.('seek', 0);
          } else if (pos < dur / 2) {
            replayArmed = true;
          }
        }
      }, 250);

      // 点按钮 / 点进度条：除了循环键与顺序键，其它都只是把动作交给后端
      body.querySelector('.mc-bar').addEventListener('click', (e) => {
        e.stopPropagation();
        const b = e.target.closest('[data-act]');
        if (!b || b.disabled) return;
        const act = b.dataset.act;
        if (act === 'repeat') {
          repeatOne = !repeatOne;
          replayArmed = true;
          paintButtons();
          return;
        }
        if (act === 'order') {
          // 先按下再交给后端：配置回传要等一拍，图标不能跟着卡住
          orderMode = orderMode === 'shuffle' ? 'order' : 'shuffle';
          paintOrder();
          ctx?.setMusicOrder?.(orderMode);
          return;
        }
        if (act === 'playlist') {
          ctx?.musicPlaylist?.();
          return;
        }
        if (act === 'save-lyric') {
          ctx?.musicSaveLyric?.();
          return;
        }
        if (act === 'source') {
          // 直接切到另一边：具体落盘、重扫曲库、停掉另一路声音都由后端命令处理
          ctx?.setMusicMode?.(ctx?.musicLocal?.() ? 'smtc' : 'local');
          return;
        }
        ctx?.musicControl?.(act);
      });
      prog.addEventListener('click', (e) => {
        e.stopPropagation();
        if (!snap?.dur) return;
        const r = prog.getBoundingClientRect();
        const ratio = Math.min(1, Math.max(0, (e.clientX - r.left) / (r.width || 1)));
        const target = Math.round(snap.dur * ratio);
        // SMTC 回报要等下一拍（最多 600ms），先在本地把进度画到点击处，
        // 否则点了没动静就以为没生效；被播放器拒绝时 seekResult 会弹回去。
        basePos = target;
        baseAt = performance.now();
        paintProgress();
        paintLyric();
        ctx?.musicControl?.('seek', target);
      });

      // 后端把 SMTC 的接受/拒绝结果推回来：拒绝说明这个播放器不支持拖进度，
      // 立刻用最近一份真实快照把乐观更新弹回去，别停在假进度上。
      const seekResult = (p) => {
        if (p?.ok) return;
        basePos = snap?.pos || 0;
        baseAt = performance.now();
        paintProgress();
        paintLyric();
      };

      settings();

      return {
        music,
        lyric,
        level,
        seekResult,
        settings,
        destroy() {
          clearInterval(timer);
          if (raf) cancelAnimationFrame(raf);
        }
      };
    }
  },

  /* ---------------- 游戏性能 ---------------- */
  perf: {
    kind: 'perf',
    name: '游戏性能',
    desc: '横排显示所选指标，最左侧固定时间；在游戏性能页点选可增删',
    sizes: ['m'],
    def: 'm',
    preview: () => `<b>横排</b><span>时间 · CPU · 内存…</span>`,
    mount(body, ctx) {
      // 指标列表存在组件自己的配置里（w.metrics），控制中心改完直接推给这个实例。
      // 温度开关是同一份配置上的第二个数组（w.perf_temps），只记「哪些列要看温度」。
      // 两个数组都过一遍白名单：老配置里的 cpuTemp 这类键在这里被丢掉，不会画出空列。
      const pickKeys = (list) => (Array.isArray(list) ? list.filter((k) => PERF_METRICS.some((m) => m.key === k)) : []);
      const pickTemps = (list) => (Array.isArray(list) ? list.filter((k) => PERF_METRICS.some((m) => m.key === k && m.temp)) : []);
      let keys = pickKeys(ctx?.metrics?.());
      let tempKeys = pickTemps(ctx?.perfTemps?.());
      let last = null;
      let admin = !!ctx?.perfAdmin?.();
      // 走势线：网络直接用后端给的历史，其余指标自己攒最近 24 次
      const series = new Map();
      const HIST = 24;

      body.innerHTML = `<div class="pf-row"></div>`;
      const row = body.querySelector('.pf-row');
      let built = null;
      let cols = [];
      // 上、下行是否同时在列里：同时在场时两列不再互相写对方的速率
      let peer = false;

      /** 时间列自己不产生数据，只按分钟走；和时钟一样受「显示秒」开关控制。
       *  它没有副信息行：星期挪到绘图区右下角，空出来的高度让时间整体往下落。 */
      const TIME_HTML = `<div class="pf-item pf-time" data-key="time">
          <div class="pf-head"><i class="pf-dot"></i><span class="pf-n">时间</span><em class="pf-cap"></em></div>
          <div class="pf-plot">
            <div class="pf-data">
              <div class="pf-v"></div>
            </div>
            <em class="pf-week"></em>
          </div>
        </div>`;

      /** 指标列只有两段：一行标题，下面是「走势线铺满、数值压在图上」的绘图区。
       *  标题行右端只有一个位置：温度开着就放温度，关着放量程——
       *  90 宽的列塞不下「名字 + 量程 + 温度」三样，硬塞会把名字挤成省略号。 */
      const itemHtml = (key) => {
        if (key === 'time') return TIME_HTML;
        const m = PERF_METRICS.find((x) => x.key === key);
        return `<div class="pf-item" data-key="${esc(key)}" style="--pf-hue:${PERF_HUE[key] || '#8a8a8a'}">
          <div class="pf-head"><i class="pf-dot"></i><span class="pf-n">${esc(m?.name || key)}</span><em class="pf-cap"></em><em class="pf-temp"></em></div>
          <div class="pf-plot">
            <svg class="pf-spark" preserveAspectRatio="none"></svg>
            <div class="pf-data">
              <div class="pf-v"></div>
              <div class="pf-sub"><span></span><span></span></div>
            </div>
          </div>
        </div>`;
      };

      const drawSpark = (col) => {
        const svg = col.refs.spark;
        if (!svg) return;
        const vals = series.get(col.key) || [];
        // SVG 铺满整个绘图区（图表占满剩余空间），但曲线画在下半区：
        // 峰顶压在数字基线以下，数字与副信息才认得出
        const w = svg.clientWidth || 74;
        const h = svg.clientHeight || 32;
        const top = Math.round(h * 0.55);
        const { line, area } = spark(vals, w, h - top, 1.5, col.fixedMax || 0);
        svg.setAttribute('viewBox', `0 0 ${w} ${h}`);
        if (!line) {
          svg.innerHTML = '';
          return;
        }
        const gid = `pf-g-${col.key}`;
        const mid = `pf-m-${col.key}`;
        // 两条渐变合起来铺出「从右下角长出来」的感觉：
        // 竖向从透明到实色（视线落在下半区），横向从左到右渐显（最新的一段最清楚）
        svg.innerHTML = `<defs>
            <linearGradient id="${gid}" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0" stop-color="${col.hue}" stop-opacity="0"/>
              <stop offset="1" stop-color="${col.hue}" stop-opacity=".22"/>
            </linearGradient>
            <linearGradient id="${mid}-g" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="${w}" y2="0">
              <stop offset="0" stop-color="#fff" stop-opacity="0"/>
              <stop offset=".45" stop-color="#fff" stop-opacity=".62"/>
              <stop offset="1" stop-color="#fff" stop-opacity="1"/>
            </linearGradient>
            <mask id="${mid}" maskUnits="userSpaceOnUse" x="0" y="0" width="${w}" height="${h}">
              <rect x="0" y="0" width="${w}" height="${h}" fill="url(#${mid}-g)"/>
            </mask>
          </defs>
          <g mask="url(#${mid})">
            <g transform="translate(0,${top})">
              <path d="${area}" fill="url(#${gid})"/>
              <path d="${line}" fill="none" stroke="${col.hue}" stroke-width="1" stroke-linejoin="round" stroke-linecap="round"/>
            </g>
          </g>`;
      };

      const paintTime = () => {
        const col = cols.find((c) => c.key === 'time');
        if (!col) return;
        const d = new Date();
        col.refs.cap.textContent = `${d.getMonth() + 1}/${d.getDate()}`;
        col.refs.value.innerHTML = `<b>${pad2(d.getHours())}:${pad2(d.getMinutes())}</b>${secSpan(d.getSeconds())}`;
        col.refs.week.textContent = `周${WEEK[d.getDay()]}`;
      };

      const paintMetric = (col) => {
        const d = perfColumn(col.key, last, admin, col.temp, peer);
        col.fixedMax = d.fixedMax;
        col.el.classList.toggle('na', d.na);
        col.el.classList.toggle('heat-warm', d.heat === 'warm');
        col.el.classList.toggle('heat-hot', d.heat === 'hot');
        // 右上角一次只放一样：温度开着就让量程让位，两个都塞会把名字挤成省略号
        col.refs.cap.textContent = d.temp ? '' : d.cap || '';
        col.refs.temp.textContent = d.temp || '';
        col.refs.value.innerHTML = `<b>${esc(d.value)}</b>${d.unit ? `<small>${esc(d.unit)}</small>` : ''}`;
        col.refs.sub.forEach((el, i) => {
          el.textContent = d.sub[i] || '';
        });
        drawSpark(col);
      };

      const paint = () => {
        for (const col of cols) {
          if (col.key === 'time') paintTime();
          else paintMetric(col);
        }
      };

      const build = () => {
        const sig = keys.join(',');
        if (sig === built) return;
        built = sig;
        row.innerHTML = itemHtml('time') + keys.map(itemHtml).join('');
        cols = [...row.querySelectorAll('.pf-item')].map((el) => ({
          el,
          key: el.dataset.key,
          // 色相统一取自列的 --pf-hue：指标列由 itemHtml 写成自己的颜色，
          // 时间列在 CSS 里指向 --accent。色点、走势线、色谱色带因此同源，改一处不会分家。
          hue: hueOf(el),
          fixedMax: 0,
          // 温度开关跟着卡片配置走，重建列时从最新的一份重新算
          temp: tempKeys.includes(el.dataset.key),
          refs: {
            cap: el.querySelector('.pf-cap'),
            temp: el.querySelector('.pf-temp'),
            value: el.querySelector('.pf-v'),
            sub: [...el.querySelectorAll('.pf-sub span')],
            week: el.querySelector('.pf-week'),
            spark: el.querySelector('.pf-spark')
          }
        }));
        // 色谱的色带跟着列走：删掉一列，色相的中线位置也跟着重新摊开
        row.style.setProperty('--pf-wash', perfWash(cols.map((c) => c.hue)));
        peer = keys.includes('up') && keys.includes('down');
      };

      build();
      paint();
      // 秒不能靠 metrics 心跳（1s 也可能断），自己走一个定时器更稳
      const timer = setInterval(paintTime, 1000);

      return {
        metrics(s) {
          last = s || null;
          if (s) {
            for (const key of keys) {
              if (key === 'down' || key === 'up') {
                const h = s[`${key}_history`];
                if (Array.isArray(h)) series.set(key, h.slice());
              } else if (Number.isFinite(s[key])) {
                const arr = series.get(key) || [];
                arr.push(s[key]);
                if (arr.length > HIST) arr.shift();
                series.set(key, arr);
              }
            }
          }
          build();
          paint();
        },
        setMetrics(list) {
          keys = pickKeys(list);
          // 主指标被移掉，它的温度开关也就没有落脚点了
          tempKeys = tempKeys.filter((k) => keys.includes(k));
          build();
          paint();
        },
        setTemps(list) {
          tempKeys = pickTemps(list).filter((k) => keys.includes(k));
          for (const col of cols) col.temp = tempKeys.includes(col.key);
          paint();
        },
        setAdmin(on) {
          admin = !!on;
          paint();
        },
        tick: paintTime,
        onSizeChange() {
          for (const col of cols) drawSpark(col);
        },
        destroy: () => clearInterval(timer)
      };
    }
  }
};

// 游戏性能是游戏场景的信息面板，尺寸/用途都和桌面组件不同，
// 只在「游戏性能」页管理，不进「添加组件」画廊。
// 音乐控制不进「添加组件」画廊：它在控制中心自己的「音乐控制」页里用开关显示/隐藏
export const ORDER = ['weather', 'clock', 'calendar', 'system', 'network', 'launcher', 'notes', 'digital'];
