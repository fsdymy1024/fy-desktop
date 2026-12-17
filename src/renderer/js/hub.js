/**
 * 控制中心（hub 窗口）。
 *
 * 和桌面层是**两个窗口**：
 * - 这里只负责「看和改」，不画桌面组件，也不参与热区/穿透；
 * - 「加组件 / 换尺寸 / 换材质 / 换缩放」不直接改配置，而是把意图发给桌面窗口
 *   （invoke('hub_action')），由它用自己那套空位、吸附、热区逻辑执行。
 *   这样布局算法只有一份，不会两边漂移。
 * - 后端配置一改（不管谁改的）就广播 `config:changed`，这里重新渲染；
 *   所以窗口开着时，桌面上的右键操作也会实时反映到列表里。
 */

import { invoke, invokeRetry, listen } from './bridge.js';
import { REGISTRY, ORDER, SIZE_LABEL, dimsOf, perfDims, launcherSvg, PERF_METRICS } from './widgets.js';
import { pad2 } from './util.js';

const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const esc = (s) =>
  String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

const MATERIALS = [
  ['glass', '玻璃', '深蓝黑，透出壁纸明暗'],
  ['dusk', '暮色', '深棕磨砂，暖字更柔和'],
  ['solid', '石墨', '中性深灰，不抓屏、最省'],
  ['spectrum', '色谱', '卡面保持透明，彩色折射光按组件风格区分']
];
const MAT_NAME = { glass: '玻璃', dusk: '暮色', solid: '石墨', spectrum: '色谱' };
const CORNERS = [
  ['square', '直角', '完全方形，没有圆角'],
  ['small', '小圆角', '只加一点点弧度'],
  ['classic', '经典圆弧', '普通 border-radius，原设计值'],
  ['soft', '柔和连续', '超椭圆 1.3，接近 iOS 60% 平滑'],
  ['continuous', '苹果连续', '超椭圆 2，曲率连续']
];
const CORNER_NAME = {
  square: '直角',
  small: '小圆角',
  classic: '经典圆弧',
  soft: '柔和连续',
  continuous: '苹果连续'
};
const VIEWS = [
  'widgets',
  'gallery',
  'groups',
  'weather',
  'music',
  'prefs',
  'launcher',
  'perf',
  'system',
  'docs',
  'about'
];

// 添加组件页的专属缩略图：每个组件用自己的图形 + 主题色，扫一眼就能分辨。
// 这里只影响 gallery 预览，桌面列表仍用 REGISTRY[kind].preview()。
const GLYPHS = {
  weather: {
    c: '#5aa9ff',
    i: '<circle cx="8.5" cy="8" r="3.2"/><path d="M8.5 1.8v1.5M8.5 12.7v1.5M2.3 8h1.5M13.2 8h1.5M4.2 3.7l1.1 1.1M11.7 11.2l1.1 1.1"/><path d="M7.6 19.4h9.7a3.5 3.5 0 0 0 .3-7 5.1 5.1 0 0 0-9.6-1.2 4.1 4.1 0 0 0-.4 8.2Z"/>',
    m: '17°',
    s: '多云'
  },
  clock: {
    c: '#a78bfa',
    i: '<circle cx="12" cy="12" r="9"/><path d="M12 6.5V12l3.8 2.2"/><circle cx="12" cy="12" r="1" fill="currentColor" stroke="none"/>',
    m: '16:21',
    s: '表盘'
  },
  digital: {
    c: '#60a5fa',
    i: '',
    m: '16:21',
    s: '数字时钟'
  },
  calendar: {
    c: '#fb923c',
    i: '<rect x="3" y="5" width="18" height="16" rx="2"/><path d="M3 10h18M8 2.5v4M16 2.5v4"/><path d="M7 14h2M11 14h2M15 14h2M7 18h2M11 18h2"/>',
    m: '15',
    s: '11月'
  },
  system: {
    c: '#34d399',
    i: '<path d="M4 20v-6M9.3 20V8M14.6 20v-9M19.9 20V5"/><path d="m3 7 4-2 4.5 2 4-3 5 1.5"/>',
    m: '12%',
    s: 'CPU·内存'
  },
  network: {
    c: '#22d3ee',
    i: '<path d="M12 3v18M7.5 7.5 12 3l4.5 4.5M7.5 16.5 12 21l4.5-4.5"/>',
    m: '12.4',
    s: 'MB/s'
  },
  perf: {
    c: '#f0a267',
    i: '<path d="M3 12h3l2.2-5 3.2 10 2.4-7 1.6 2h4.6"/>',
    m: '横排',
    s: '游戏性能'
  },
  launcher: {
    c: '#94a3b8',
    i: '<rect x="3" y="3" width="5" height="5" rx="1"/><rect x="9.5" y="3" width="5" height="5" rx="1"/><rect x="16" y="3" width="5" height="5" rx="1"/><rect x="3" y="9.5" width="5" height="5" rx="1"/><rect x="9.5" y="9.5" width="5" height="5" rx="1"/><rect x="16" y="9.5" width="5" height="5" rx="1"/><rect x="3" y="16" width="5" height="5" rx="1"/><rect x="9.5" y="16" width="5" height="5" rx="1"/><rect x="16" y="16" width="5" height="5" rx="1"/>',
    m: '10 项',
    s: '快捷入口'
  },
  notes: {
    c: '#fbbf24',
    i: '<path d="M4 5h16M4 10h16M4 15h11"/><path d="m16.5 20.5 3-3-2-2-3 3v2h2Z"/>',
    m: '…',
    s: '随手记'
  },
  music: {
    c: '#a78bfa',
    i: '<path d="M9 18V5l11-2.5V15"/><circle cx="6" cy="18" r="3"/><circle cx="17" cy="15" r="3"/>',
    m: '♪ 播放',
    s: '歌词 · 控制'
  },
  organizer: {
    c: '#c9a227',
    i: '<rect x="3" y="4" width="7.5" height="7" rx="1.5"/><rect x="13.5" y="4" width="7.5" height="7" rx="1.5"/><rect x="3" y="14" width="18" height="6.5" rx="1.5"/><path d="M6 7.5h1.5M16.5 7.5h1.5M6.5 17.2h11"/>',
    m: '收纳',
    s: '桌面分组'
  }
};

function galleryGlyph(kind) {
  const g = GLYPHS[kind];
  if (!g) return '';
  return `<span class="pk" style="--pk:${g.c}">
    ${g.i ? `<span class="pk-ico"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">${g.i}</svg></span>` : ''}
    <span class="pk-main">${g.m}</span>
    <span class="pk-sub">${g.s}</span>
  </span>`;
}
const MATERIAL_KEYS = ['glass', 'dusk', 'solid', 'spectrum'];
const CORNER_KEYS = CORNERS.map(([k]) => k);
// 「其它」尺寸分类：桌面收纳面板与游戏性能不按小 / 中 / 大三档归类
const OTHER_ORDER = ['organizer', 'perf'];
const GALLERY_EXTRA = {
  organizer: {
    name: '桌面收纳',
    desc: '把桌面图标收进分组，宽度固定、高度随内容自适应'
  }
};

const H = {
  cfg: null,
  version: '',
  root: '',
  autostart: false,
  palette: [],
  /// 后端下发的系统入口白名单，卡片和控制中心共用
  entries: [],
  view: 'widgets',
  size: 'm',
  viewData: null,
  update: null,
  dialog: null,
  /// 游戏性能页：模式 / 授权状态 / 权限请求中 / 最近一次 metrics 快照 /
  /// 组件预览里选中的指标（点击顺序）/ 开了温度开关的指标（主指标的 key）
  perf: { mode: 'desktop', admin: false, busy: false, metrics: null, picked: ['cpu', 'mem', 'down'], temps: [] },
  /// 音乐控制页：检测到的播放器会话、最近一帧播放状态
  musicSessions: [],
  music: null,
  /// 本地曲库：tracks 是后端扫出来的曲目，scanning 时列表可能还是上一轮的
  musicLibrary: { tracks: [], scanning: false, error: '', note: '', locked: 0 },
  /// 歌词目录：folders 是配置里的目录，save 是默认保存目录，count 是索引到的 .lrc 数
  lyricDirs: { folders: [], save: '', count: 0, scanning: false },
  /// 歌词候选：null = 正在匹配；[] = 查完没有；对应 key 变了就重新拉
  lyricCandidates: null,
  lyricCandidateKey: '',
  /// 是否正处在「重新匹配」这一轮（文案不同，结果由事件补推）
  lyricRefreshing: false
};

// 音乐页自动重拉列表的节流（毫秒时间戳）
let musicPollAt = 0;

const appWindow = (() => {
  try {
    return window.__TAURI__?.window?.getCurrentWindow?.() || null;
  } catch {
    return null;
  }
})();

/* ============================ 启动 ============================ */

async function boot() {
  // 与桌面层同理：页面可能先于后端 manage() 就绪，重试即可（见 bridge.js）
  const b = await invokeRetry('hub_boot');
  H.cfg = b.config;
  H.version = b.version || '';
  H.root = b.root || '';
  H.autostart = !!b.autostart;
  H.palette = Array.isArray(b.palette) ? b.palette : [];
  H.entries = Array.isArray(b.launcher_entries) ? b.launcher_entries : [];
  // 桌面上已有性能组件时，预览沿用它的指标顺序；切换模式后 FPS 由 setPerfMode 补上
  const perfW = (H.cfg.widgets || []).find((w) => w.kind === 'perf');
  if (perfW && Array.isArray(perfW.metrics)) H.perf.picked = perfW.metrics.slice();
  if (perfW && Array.isArray(perfW.perf_temps)) H.perf.temps = perfW.perf_temps.slice();
  H.perf.admin = !!H.cfg.perf_admin;

  restorePosition();
  applyMaterial();
  applyCorners();
  bindEvents();
  renderAll();
  await refreshDesktop();

  if (b.pending) {
    handleIntent(b.pending);
    return;
  }
  // 窗口隐藏时这个页面会被 WebView2 挂起，首次 hub_boot 往往早于桌面/托盘发来的意图：
  // 那个意图只留在后端 pending 里，hub:intent 事件也发在监听注册之前。
  // 监听装好后再补取一次，否则「冷启动时点桌面上的天气地区」会一点反应都没有。
  invoke('hub_boot')
    .then((b2) => {
      if (b2?.pending) handleIntent(b2.pending);
    })
    .catch(() => {});
}

/**
 * 界面缩放。
 *
 * 设计稿固定 900×620，窗口逻辑尺寸 = 900×620 × ui，内容用 transform 同步放大。
 * 4K 屏上 1:1 画字会小得离谱，但放到 2 倍窗口就吃掉半屏（3840×2160 上 1800×1240），
 * 所以按 2880 起算、上限 1.5：4K 上落在 1.33（窗口 1200×825），1080p 上就是 1:1。
 */
const UI_MAX = 1.5;

function applyUi() {
  const avail = screen.availWidth || 1920;
  const ui = Math.min(UI_MAX, Math.max(1, avail / 2880));
  document.documentElement.style.setProperty('--ui', String(ui));
  return ui;
}

/** 窗口尺寸与位置（主界面形态）。 */
function restorePosition() {
  if (!appWindow) return;
  const dpr = window.devicePixelRatio || 1;
  const ui = applyUi();

  // 设计稿 900×620（见 hub.css 的 .app），两边必须一致
  const W = 900 * ui;
  const Hh = 620 * ui;
  const DPI = window.__TAURI__?.dpi;
  if (!DPI) return;

  try {
    // 逻辑尺寸：Tauri 会按窗口 DPI 换算成物理像素
    if (DPI.LogicalSize) appWindow.setSize(new DPI.LogicalSize(W, Hh));

    const raw = localStorage.getItem('fy.hub.pos');
    const saved = raw ? JSON.parse(raw) : null;
    let x;
    let y;
    if (saved && Number.isFinite(saved.x) && Number.isFinite(saved.y)) {
      x = saved.x;
      y = saved.y;
    } else {
      // 默认贴着任务栏右上方，和托盘图标同一侧
      x = screen.availWidth - W - 24 * ui;
      y = screen.availHeight - Hh - 24 * ui;
    }
    x = Math.max(0, Math.min(x, screen.availWidth - W));
    y = Math.max(0, Math.min(y, screen.availHeight - Hh));
    if (DPI.LogicalPosition) appWindow.setPosition(new DPI.LogicalPosition(x, y));

    // 只挂一次：restorePosition 每次调用都会走到这里，重复挂会存下一堆监听
    if (!posHooked) {
      posHooked = true;
      appWindow.onMoved?.(({ payload }) => {
        try {
          const d = window.devicePixelRatio || 1;
          localStorage.setItem('fy.hub.pos', JSON.stringify({ x: payload.x / d, y: payload.y / d }));
        } catch {
          /* 存不了就下次用默认位置，不影响功能 */
        }
      });
    }
  } catch (e) {
    console.warn('[hub] 位置恢复失败', dpr, e);
  }
}

/* 桌面卡片上点出来的天气地区 / 新建、重命名分组现在用独立小窗（dialog.html），
   控制中心不再「跟随弹出」，也不再把自己缩成弹窗形状。这里只留一个位置钩子。 */
let posHooked = false;

/* ============================ 渲染 ============================ */

function applyMaterial() {
  const mat = MATERIAL_KEYS.includes(H.cfg?.material) ? H.cfg.material : 'glass';
  document.body.dataset.mat = mat;
}

/** 添加组件页的材质按钮只切选中态，不重建整页预览 */
function syncGalleryMaterial() {
  $$('#gmat [data-setmat]').forEach((b) => {
    b.classList.toggle('on', b.dataset.setmat === H.cfg.material);
  });
}

/** 把圆角预设写到根节点，CSS 变量据此切换形状与半径补偿。 */
function applyCorners() {
  const key = CORNER_KEYS.includes(H.cfg?.corners) ? H.cfg.corners : 'continuous';
  document.documentElement.dataset.corners = key;
}

function renderCorners() {
  const seg = $('#cornerseg');
  if (!seg) return;
  const current = CORNER_KEYS.includes(H.cfg?.corners) ? H.cfg.corners : 'continuous';
  seg.innerHTML = CORNERS.map(
    ([k, label]) => `<button data-corners="${k}" class="${k === current ? 'on' : ''}">${label}</button>`
  ).join('');
  const note = $('#corners-note');
  if (note) {
    note.textContent = CSS.supports('corner-shape: superellipse(2)')
      ? '当前：' + CORNER_NAME[current] + '（' + (CORNERS.find(([k]) => k === current)?.[2] || '') + '）'
      : '当前 WebView2 不支持连续曲率，设置已保存，界面按原圆角显示。';
  }
}

function renderAll() {
  renderNav();
  renderWidgets();
  renderGallery();
  renderWeatherRegions();
  renderMusic();
  renderSettings();
  renderCorners();
  renderLauncherFavorites();
  renderGroups();
  renderAbout();
  renderPerf();
  renderSide();
}

/** 判断「要不要整窗重绘」用的配置指纹。
 *  材质刻意不在里面——它只是换一组 CSS 变量，换不着重建 DOM。 */
function cfgSig(c) {
  return JSON.stringify([
    c?.widgets,
    c?.organizer?.groups,
    c?.organizer?.enabled,
    c?.organizer?.root,
    c?.show_labels,
    c?.show_seconds,
    c?.scale,
    c?.weather,
    c?.weather_regions,
    c?.launcher_favorites,
    c?.music_source,
    c?.music_mode,
    c?.music_folders,
    c?.lyric_now,
    c?.lyric_side,
    c?.lyric_picks
  ]);
}

function renderNav() {
  $$('.nav').forEach((n) => n.classList.toggle('on', n.dataset.view === H.view));
  const count = H.cfg?.widgets?.length || 0;
  $('#nav-count').textContent = String(count);
  $('#nav-groups').textContent = String(H.cfg?.organizer?.groups?.length || 0);
  const wx = $('#nav-weather');
  if (wx) wx.textContent = String(weatherRegions().length);
  $('#ver-side').textContent = `v${H.version}`;
}

function renderSide() {
  const groups = H.viewData?.groups || [];
  const total = groups.reduce((n, g) => n + (g.items?.length || 0), 0);
  const loose = H.viewData?.loose_total ?? 0;
  $('#side-desc').textContent = H.viewData
    ? `${total} 项已归入 ${groups.length} 个分组，桌面上还留着 ${loose} 个快捷方式。`
    : '收纳目录暂时读取不到，可稍后刷新。';
}

function setView(view) {
  if (!VIEWS.includes(view)) return;
  H.view = view;
  document.body.dataset.page = view;
  renderNav();
  if (view === 'groups') refreshDesktop();
  if (view === 'gallery') renderGallery();
  if (view === 'weather') renderWeatherRegions();
  if (view === 'music') loadMusicPage();
  if (view === 'perf') renderPerf();
  if (view === 'system') loadSystem();
  // 「关于」页一打开就该看到更新结论：启动时后台查过一次的结果已经在后端缓存里，
  // 这里补取一次几乎不走网络；否则卡片会一直停在「启动时会自动检查」的占位文案，
  // 桌面上明明已经提示过新版本，进到关于页却像什么都没发生。
  if (view === 'about') {
    if (H.update) renderUpdate(H.update);
    else checkUpdate(true);
  }
}

function chipsHtml() {
  const scale = H.cfg.scale > 0 ? `${H.cfg.scale}×` : '自动';
  return `
    <span class="chip"><span class="dot"></span>组件运行中</span>
    <span class="chip">材质 <b>${MAT_NAME[H.cfg.material] || '玻璃'}</b></span>
    <span class="chip">缩放 <b>${scale}</b></span>
    <span class="chip">开机自启 <b>${H.autostart ? '已开启' : '已关闭'}</b></span>`;
}

/** 桌面可见组件数：可见卡片 + 收纳面板（面板也计入一个组件，最后一个不可移除）。 */
function desktopComponentCount() {
  const widgets = H.cfg?.widgets || [];
  return (
    widgets.filter((w) => w.visible !== false).length +
    (H.cfg?.organizer?.enabled !== false ? 1 : 0)
  );
}

function renderWidgets() {
  const list = $('#wlist');
  if (!list) return;
  $('#chips').innerHTML = chipsHtml();
  const widgets = H.cfg.widgets || [];
  list.innerHTML = widgets
    .map((w) => {
      const def = REGISTRY[w.kind] || { name: w.kind, desc: '' };
      const cur = w.size || 'm';
      const allowed = def.sizes || ['m'];
      // 尺寸显示统一为「小 / 中 / 大 / 其它」：游戏性能宽度随指标数变化，归入「其它」，
      // 不再显示固定尺寸或三档按钮；固定尺寸组件同理。
      const fixed = def.fixed || null;
      const other = w.kind === 'perf' || !!fixed;
      const sizeText = other ? SIZE_LABEL.o : SIZE_LABEL[cur];
      const seg = other
        ? `<button class="on other" type="button">${SIZE_LABEL.o}</button>`
        : ['s', 'm', 'l']
            .map(
              (k) =>
                `<button data-act="size" data-id="${esc(w.id)}" data-size="${k}" class="${k === cur ? 'on' : ''}" ${
                  allowed.includes(k) ? '' : 'disabled'
                }>${SIZE_LABEL[k]}</button>`
            )
            .join('');

      let meta = esc(def.desc || '');
      if (w.kind === 'weather') {
        const r = weatherRegionOf(w);
        meta = `${esc(weatherRegionName(r))}<button class="meta-link" data-act="weather-widget" data-id="${esc(
          w.id
        )}">切换地区</button><br><em>${esc(r?.admin || '双击桌面卡片也能改')}</em>`;
      } else if (w.kind === 'clock') {
        meta = `显示秒：${H.cfg.show_seconds !== false ? '开' : '关'}<br><em>关掉秒后字号会自动放大一档</em>`;
      } else if (w.kind === 'system') {
        meta = `${esc(def.desc || '')}<br><em>Windows 快速启动开启时，关机不会让运行时长归零</em>`;
      }
      if (w.visible === false) {
        meta = `${meta}${meta ? '<br>' : ''}<em>桌面显示已关闭 · 设置已保留</em>`;
      }

      // 隐藏的卡片移除不影响桌面数量；可见组件只剩一个时不可移除（收纳面板计入）
      const canRemove = w.visible === false || desktopComponentCount() > 1;
      // 预览小图沿用「添加组件」页的组件主题色，尺寸仍按列表里的小方块走
      const accent = GLYPHS[w.kind]?.c || '';
      return `<div class="wrow" data-id="${esc(w.id)}">
          <div class="prev"><div class="sk"${accent ? ` style="--pk:${accent}"` : ''}>${
        def.preview ? def.preview(cur) : ''
      }</div></div>
          <div class="who"><b>${esc(def.name)}</b><span>${sizeText}</span></div>
          <div class="meta">${meta}</div>
          <div class="seg">${seg}</div>
          <button class="iconbtn danger" data-act="remove" data-id="${esc(w.id)}" title="${
            canRemove ? '移除组件' : '至少保留一个组件'
          }" ${canRemove ? '' : 'disabled'}>
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="M3 3l6 6M9 3l-6 6"/></svg>
          </button>
        </div>`;
    })
    .join('');

  // 桌面收纳面板也列进「我的组件」，尺寸归入「其它」；移除只关掉桌面显示，分组和文件都保留
  const org = H.cfg?.organizer;
  if (org) {
    const orgOn = org.enabled !== false;
    const orgCanRemove = orgOn && desktopComponentCount() > 1;
    const orgGroups = org.groups?.length || 0;
    list.insertAdjacentHTML(
      'beforeend',
      `<div class="wrow" data-id="__organizer">
          <div class="prev"><div class="sk" style="--pk:#c9a227"><b>收纳</b><span>${orgGroups} 组</span></div></div>
          <div class="who"><b>桌面收纳</b><span>${SIZE_LABEL.o}</span></div>
          <div class="meta">桌面图标分组收纳面板<br><em>${
            orgOn
              ? `${orgGroups} 个分组 · 移除只关掉桌面显示，分组和文件都保留`
              : '桌面显示已关闭 · 可在「添加组件 → 其它」重新添加'
          }</em></div>
          <div class="seg"><button class="on other" type="button">${SIZE_LABEL.o}</button></div>
          <button class="iconbtn danger" data-act="organizer-remove" title="${
            orgOn ? (orgCanRemove ? '移除桌面收纳' : '至少保留一个组件') : '桌面显示已关闭'
          }" ${orgCanRemove ? '' : 'disabled'}>
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="M3 3l6 6M9 3l-6 6"/></svg>
          </button>
        </div>`
    );
  }
}

function sizesOf(kind) {
  return REGISTRY[kind]?.sizes || ['m'];
}

function galleryItem(kind) {
  return REGISTRY[kind] || GALLERY_EXTRA[kind] || null;
}

/** 桌面收纳 / 游戏性能已在桌面时，画廊卡片显示「已在桌面」而不重复添加 */
function galleryAdded(kind) {
  if (kind === 'organizer') return H.cfg?.organizer?.enabled !== false;
  if (kind === 'perf') {
    const w = perfWidget();
    return !!w && w.visible !== false;
  }
  return false;
}

function renderGallery() {
  const tabs = $('#gtabs');
  if (!tabs) return;
  const counts = { s: 0, m: 0, l: 0, o: OTHER_ORDER.length };
  for (const k of ORDER) for (const size of sizesOf(k)) counts[size]++;

  tabs.innerHTML = ['s', 'm', 'l', 'o']
    .map((k) => {
      const em = k === 'o' ? '' : `<em>${dimsOf(k).join('×')}</em>`;
      return `<button data-size-tab="${k}" class="${k === H.size ? 'on' : ''}" ${
        counts[k] ? '' : 'disabled'
      }>${SIZE_LABEL[k]}${em}</button>`;
    })
    .join('');

  $('#gmat').innerHTML =
    `<span class="lab">材质</span>` +
    MATERIALS.map(
      ([k, label]) =>
        `<button class="matbtn ${k === H.cfg.material ? 'on' : ''}" data-setmat="${k}" data-m="${k}"><i></i>${label}</button>`
    ).join('');

  const kinds = H.size === 'o' ? OTHER_ORDER : ORDER.filter((kind) => sizesOf(kind).includes(H.size));
  $('#ggrid').innerHTML = kinds
    .map((kind) => {
      const d = galleryItem(kind);
      if (!d) return '';
      const added = galleryAdded(kind);
      return `<button class="gcard" data-kind="${kind}">
          <div class="gprev" data-kind="${kind}" data-size="${H.size === 'o' ? 'm' : H.size}">${galleryGlyph(kind)}</div>
          <div class="gname">${esc(d.name)}<span class="add">${added ? '已在桌面' : '＋ 添加'}</span></div>
          <div class="gdesc">${esc(d.desc || '')}</div>
        </button>`;
    })
    .join('');
}

function renderMaterialRows() {
  $('#matlist').innerHTML = MATERIALS.map(
    ([k, label, note]) =>
      `<button class="matrow ${k === H.cfg.material ? 'on' : ''}" data-setmat="${k}">
        <span class="sw sw-${k}"></span>
        <div><b>${label}</b><span>${note}</span></div>
        <span class="tick">✓</span>
      </button>`
  ).join('');
}

function renderSwitches() {
  const on = {
    autostart: H.autostart,
    auto_update: H.cfg.auto_update !== false,
    show_labels: H.cfg.show_labels !== false,
    show_seconds: H.cfg.show_seconds !== false,
    organizer: H.cfg.organizer?.enabled !== false,
    // 没有音乐卡时也算「关」：开关一点会顺手建一张隐藏的卡，下次打开直接用
    music_desktop: !!(H.cfg.widgets || []).some((w) => w.kind === 'music' && w.visible !== false)
  };
  $$('[data-switch]').forEach((el) => {
    const key = el.dataset.switch;
    el.classList.toggle('on', !!on[key]);
    el.setAttribute('aria-checked', String(!!on[key]));
  });
}

function weatherRegions() {
  const list = Array.isArray(H.cfg?.weather_regions) ? H.cfg.weather_regions : [];
  return list.length ? list : H.cfg?.weather ? [{ id: '', ...H.cfg.weather }] : [];
}

/** 组件实际显示的天气地区：绑定失效时回落到第一个。 */
function weatherRegionOf(w) {
  const all = weatherRegions();
  const id = w?.weather_region || '';
  return all.find((r) => r.id === id) || all[0] || null;
}

function weatherRegionName(r) {
  return r?.city || r?.admin || '未设置';
}

/** 绑定到某个地区的天气卡（未绑定或绑定已失效的卡会回落到第一个地区）。 */
function weatherWidgetsForRegion(regionId) {
  return (H.cfg?.widgets || []).filter(
    (w) => w.kind === 'weather' && (weatherRegionOf(w)?.id || '') === (regionId || '')
  );
}

/** 这个地区当前是否有可见的天气卡在桌面上。 */
function weatherRegionOnDesktop(r) {
  return weatherWidgetsForRegion(r?.id || '').some((w) => w.visible !== false);
}

function renderWeatherRegions() {
  const box = $('#weather-list');
  if (!box) return;
  const regions = weatherRegions();
  $('#weather-count').textContent = `${regions.length} 个地区`;
  box.innerHTML = regions
    .map((r) => {
      const on = weatherRegionOnDesktop(r);
      return `<div class="srow2">
        <div class="lab">${esc(weatherRegionName(r))}<small>${esc(
        r.admin || `${Number(r.lat).toFixed(2)}, ${Number(r.lon).toFixed(2)}`
      )}</small></div>
        <div class="right">
          <button class="btn sm" data-act="weather-edit" data-id="${esc(r.id)}">修改</button>
          <button class="btn sm ghost" data-act="weather-del" data-id="${esc(r.id)}" ${
        regions.length <= 1 ? 'disabled title="至少保留一个地区"' : ''
      }>删除</button>
          <button class="pp-toggle" type="button" data-act="weather-desktop" data-id="${esc(
            r.id
          )}" aria-pressed="${on}" title="${
        on ? '从桌面移除这个地区的天气卡' : '把这个地区的天气卡添加到桌面'
      }"><span>添加到桌面</span><span class="switch${on ? ' on' : ''}"></span></button>
        </div>
      </div>`;
    })
    .join('');
}

/** 天气地区的「添加到桌面」开关：有可见卡就藏起来，没有就恢复隐藏卡或新建一张。 */
function toggleWeatherRegionDesktop(regionId) {
  const r = weatherRegions().find((x) => (x.id || '') === (regionId || ''));
  if (!r) return;
  const cards = weatherWidgetsForRegion(r.id || '');
  const visible = cards.filter((w) => w.visible !== false);
  if (visible.length) {
    // 最后一个可见组件不能藏，规则和「我的组件」移除按钮一致
    if (desktopComponentCount() - visible.length <= 0) return toast('至少保留一个组件');
    for (const w of visible) {
      w.visible = false;
      send({ type: 'set-widget-visible', id: w.id, visible: false });
    }
    renderWeatherRegions();
    renderWidgets();
    return toast(`已从桌面移除「${weatherRegionName(r)}」天气卡`);
  }
  const hidden = cards.filter((w) => w.visible === false);
  if (hidden.length) {
    for (const w of hidden) {
      w.visible = true;
      send({ type: 'set-widget-visible', id: w.id, visible: true });
    }
  } else {
    const id = `weather-${Date.now().toString(36)}`;
    const [w, h] = dimsOf('m');
    H.cfg.widgets = H.cfg.widgets || [];
    H.cfg.widgets.push({
      id,
      kind: 'weather',
      x: 0,
      y: 0,
      size: 'm',
      w,
      h,
      material: '',
      metrics: [],
      perf_temps: [],
      weather_region: r.id || '',
      visible: true
    });
    send({ type: 'add-widget', id, kind: 'weather', size: 'm', weather_region: r.id || '' });
  }
  renderWeatherRegions();
  renderWidgets();
  toast(`已把「${weatherRegionName(r)}」添加到桌面`);
}

/* ---------------- 音乐控制 ---------------- */

const fmtMs = (ms) => {
  const s = Math.max(0, Math.floor((Number(ms) || 0) / 1000));
  return `${Math.floor(s / 60)}:${pad2(s % 60)}`;
};

/** 拉一次播放器列表 + 当前曲目。列表来自后端的 SMTC 枚举缓存。 */
async function loadMusicPage() {
  try {
    const [sessions, now] = await Promise.all([
      invoke('music_sessions').catch(() => []),
      invoke('music_snapshot').catch(() => null)
    ]);
    H.musicSessions = Array.isArray(sessions) ? sessions : [];
    H.music = now || H.music;
  } catch (e) {
    H.musicSessions = [];
  }
  // 本地曲库只在本地模式下才有意义，别给系统模式白拉一次全量列表
  if (musicLocalMode()) await loadMusicLibrary();
  await loadLyricDirs();
  await loadLyricCandidates();
  renderMusic();
}

/** 重新检测：让后端换一个新的会话管理器，等它读完一拍再拉列表。 */
async function refreshMusic() {
  try {
    await invoke('music_relist');
  } catch (e) {
    toast(`重新检测失败：${e?.message || e}`);
    return;
  }
  await new Promise((r) => setTimeout(r, 400));
  await loadMusicPage();
}

/** 拉一次本地曲库。扫描在后台跑，未扫完时先显示上一轮的结果。 */
async function loadMusicLibrary() {
  try {
    const lib = await invoke('music_library');
    H.musicLibrary = {
      tracks: Array.isArray(lib?.tracks) ? lib.tracks : [],
      scanning: !!lib?.scanning,
      error: lib?.error || '',
      note: lib?.note || '',
      locked: Number(lib?.locked) || 0
    };
  } catch (e) {
    H.musicLibrary = { tracks: [], scanning: false, error: String(e?.message || e), note: '', locked: 0 };
  }
  if (H.view === 'music') renderMusic();
}

/* ---- 歌词目录：优先从这里读 .lrc，保存歌词也写到这里 ---- */

/** 拉一次歌词目录状态。扫描在后台跑，scanning 时 count 还是上一轮的数。 */
async function loadLyricDirs() {
  try {
    const d = await invoke('music_lyric_dirs');
    H.lyricDirs = {
      folders: Array.isArray(d?.folders) ? d.folders : [],
      save: d?.save || '',
      count: Number(d?.count) || 0,
      scanning: !!d?.scanning
    };
  } catch (e) {
    H.lyricDirs = { folders: [], save: '', count: 0, scanning: false };
  }
  if (H.view === 'music') renderLyricDirs();
}

function renderLyricDirs() {
  const box = $('#lyric-folders');
  if (!box) return;
  const { folders, save, count, scanning } = H.lyricDirs;
  const note = $('#lyric-dir-note');
  if (note) {
    note.textContent = folders.length
      ? `${folders.length} 个目录 · ${scanning ? '扫描中…' : `已索引 ${count} 首`}`
      : '还没有添加';
  }
  const rows = folders.map((f) => {
    const name = f.split(/[\\/]/).filter(Boolean).pop() || f;
    const isSave = f === save;
    return `<div class="all-entry">
      <span class="dotmark">${isSave ? '★' : '▸'}</span>
      <span class="nm">${esc(name)}<small>${esc(f)}</small></span>
      ${
        isSave
          ? '<span class="tag on">默认保存</span>'
          : `<button class="btn sm ghost" data-act="lyric-dir-default" data-dir="${esc(f)}">设为默认</button>`
      }
      <button class="btn sm ghost" data-act="lyric-dir-del" data-dir="${esc(f)}">移除</button>
    </div>`;
  });
  rows.push(`<div class="all-entry">
    <span class="dotmark">＋</span>
    <span class="nm">添加歌词目录<small>同目录的子文件夹一起扫；按歌名 / 歌手匹配，命中就用本地 .lrc，没命中再联网</small></span>
    <button class="btn sm ghost" data-act="lyric-dir-add">选择…</button>
  </div>`);
  box.innerHTML = rows.join('');
}

function renderMusic() {
  const list = $('#music-list');
  if (!list) return;
  const src = H.cfg?.music_source || '';
  const sessions = Array.isArray(H.musicSessions) ? H.musicSessions : [];
  const mode = $('#music-mode');
  if (mode) mode.textContent = src ? '已绑定一个播放器' : '自动匹配';
  const desk = $('#music-desktop-note');
  if (desk) {
    desk.textContent = (H.cfg.widgets || []).some((w) => w.kind === 'music' && w.visible !== false)
      ? '已显示'
      : '已隐藏';
  }
  // 来源切换：两个按钮常驻，选中态跟 cfg.music_mode 走
  const localMode = musicLocalMode();
  const seg = $('#musicmodeseg');
  if (seg) {
    seg.innerHTML = [
      ['smtc', '系统播放器'],
      ['local', '内置播放器']
    ]
      .map(
        ([k, label]) =>
          `<button data-act="music-mode" data-mode="${k}" class="${(k === 'local') === localMode ? 'on' : ''}">${label}</button>`
      )
      .join('');
  }
  const modeNote = $('#music-mode-note');
  if (modeNote) modeNote.textContent = localMode ? '内置播放器' : '系统播放器';
  // 绑定的播放器列表只对 SMTC 有意义；本地模式下换成文件夹 / 音量 / 曲库
  const bindCard = $('#music-bind-card');
  if (bindCard) bindCard.hidden = localMode;
  const localBox = $('#music-local');
  if (localBox) localBox.hidden = !localMode;
  if (localMode) renderMusicLocal();

  // 颜色输入没有「空」这个状态：未自定义时只放一个占位色，文案说明仍在跟随材质
  const cNow = (H.cfg?.lyric_now || '').toLowerCase();
  const cSide = (H.cfg?.lyric_side || '').toLowerCase();
  const hex = (v, fallback) => (/^#[0-9a-f]{6}$/i.test(v) ? v : fallback);
  const note = $('#lyric-color-note');
  if (note) note.textContent = cNow || cSide ? '自定义配色' : '跟随材质';
  const inputNow = $('[data-lyric-color="now"]');
  const inputSide = $('[data-lyric-color="side"]');
  if (inputNow) inputNow.value = hex(cNow, '#ffffff');
  if (inputSide) inputSide.value = hex(cSide, '#9aa3b2');

  const rows = [
    `<button class="all-entry ${src ? '' : 'on'}" data-act="music-bind" data-src="">
      <span class="dotmark">${src ? '·' : '✓'}</span>
      <span class="nm">自动匹配<small>谁在播放就控制谁；同时有几家在放时，优先音乐播放器</small></span>
      <span class="tag">推荐</span>
    </button>`
  ];

  for (const s of sessions) {
    const on = !!src && s.id === src;
    const sub = s.title ? `${s.title}${s.artist ? ` · ${s.artist}` : ''}` : s.id || '已连接';
    rows.push(`<button class="all-entry ${on ? 'on' : ''}" data-act="music-bind" data-src="${esc(s.id)}">
      <span class="dotmark">${s.playing ? '●' : '○'}</span>
      <span class="nm">${esc(s.app)}<small>${esc(sub)}</small></span>
      <span class="tag">${s.playing ? '播放中' : on ? '已绑定' : ''}</span>
    </button>`);
  }

  if (!sessions.length) {
    rows.push(
      `<div class="fav-empty">还没检测到播放器。打开 QQ音乐 / 网易云音乐 放一首歌，或让 Edge / Chrome 在网页里放音频，再点右上角「重新检测」。</div>`
    );
  }

  // 绑定的播放器没开：也要让它占一行，否则界面上看不出「绑过谁」，
  // 自动匹配那行又没被选中，会让人以为绑定丢了
  if (src && !sessions.some((s) => s.id === src)) {
    rows.push(`<button class="all-entry on" data-act="music-bind" data-src="${esc(src)}">
      <span class="dotmark">○</span>
      <span class="nm">已绑定的播放器<small>${esc(src)} · 当前没在运行，卡片暂时自动匹配</small></span>
      <span class="tag">已绑定</span>
    </button>`);
  }

  list.innerHTML = rows.join('');
  renderMusicNow();
  renderLyricCandidates();
  renderLyricDirs();
}

/** 当前是否走内置播放器。配置缺失（旧版本配置）按系统播放器算。 */
function musicLocalMode() {
  return (H.cfg?.music_mode || 'smtc') === 'local';
}

/** 文件所在的目录：去掉最后一段文件名。没有目录就返回空串。 */
function dirOf(p) {
  const s = String(p || '');
  const i = Math.max(s.lastIndexOf('\\'), s.lastIndexOf('/'));
  return i > 0 ? s.slice(0, i) : '';
}

/** 目录太长时只留最后两级（…\音乐\VipSongsDownload）：前面的盘符、用户名没人看，
 *  末尾这两级才是认地方的关键。 */
function shortDir(d) {
  const s = String(d || '');
  if (s.length <= 26) return s;
  const parts = s.split(/[\\/]/).filter(Boolean);
  if (parts.length >= 2) {
    const two = `…\\${parts.slice(-2).join('\\')}`;
    if (two.length <= 26) return two;
  }
  const last = parts[parts.length - 1] || s;
  const one = `…\\${last}`;
  return one.length <= 26 ? one : `…${s.slice(-25)}`;
}

/** 本地模式的文件夹 / 音量 / 曲库。曲目行点一下就播那首。 */
function renderMusicLocal() {
  const lib = H.musicLibrary || { tracks: [], scanning: false, error: '' };
  const folders = Array.isArray(H.cfg?.music_folders) ? H.cfg.music_folders : [];

  const fnote = $('#music-folder-note');
  if (fnote) fnote.textContent = folders.length ? `${folders.length} 个文件夹` : '还没有添加';

  const fbox = $('#music-folders');
  if (fbox) {
    const rows = folders.map((f) => {
      const name = f.split(/[\\/]/).filter(Boolean).pop() || f;
      return `<div class="all-entry">
        <span class="dotmark">▸</span>
        <span class="nm">${esc(name)}<small>${esc(f)}</small></span>
        <button class="btn sm ghost" data-act="music-folder-del" data-folder="${esc(f)}">移除</button>
      </div>`;
    });
    rows.push(`<div class="all-entry">
      <span class="dotmark">＋</span>
      <span class="nm">添加文件夹<small>子文件夹一起扫，mp3 / flac / wav / ogg / m4a 都会收进来</small></span>
      <button class="btn sm ghost" data-act="music-folder-add">选择…</button>
    </div>`);
    rows.push(`<div class="all-entry">
      <span class="dotmark">↻</span>
      <span class="nm">重新扫描<small>${lib.scanning ? '正在扫描，稍等一下…' : '新放了文件就点一下'}</small></span>
      <button class="btn sm ghost" data-act="music-rescan">扫描</button>
    </div>`);
    fbox.innerHTML = rows.join('');
  }

  // 音量：拖动中不要被每秒一次的状态广播改写，只挪 note 文案
  const vol = Math.round(((H.cfg?.music_volume ?? 0.8) * 100));
  const volEl = $('#music-volume');
  if (volEl && document.activeElement !== volEl) volEl.value = String(vol);
  const vnote = $('#music-volume-note');
  if (vnote) vnote.textContent = `${volEl && document.activeElement === volEl ? Number(volEl.value) : vol}%`;

  const tracks = Array.isArray(lib.tracks) ? lib.tracks : [];
  // QQ 音乐 .mflac/.mgg 这类加密文件也列进来了，播放时后端解密，这里只标个数
  const locked = Number(lib.locked) || 0;
  // 整个目录都是加密文件时别写成「31 首 · 31 首加密」
  const lockText = !locked ? '' : locked >= tracks.length ? ' · 全部需解密' : ` · ${locked} 首需解密`;
  const tnote = $('#music-track-note');
  if (tnote) {
    tnote.textContent = lib.note
      ? lib.note
      : lib.error
        ? '播放出错'
        : lib.scanning
          ? '扫描中…'
          : tracks.length
            ? `${tracks.length} 首${lockText}`
            : '空';
  }

  const box = $('#music-tracks');
  if (!box) return;
  if (!tracks.length) {
    box.innerHTML = `<div class="fav-empty">${
      lib.error
        ? `扫描失败：${esc(lib.error)}`
        : folders.length
          ? '这些文件夹里还没扫到能放的音频文件。'
          : '先添加一个音乐文件夹，曲库会自动扫出来。'
    }</div>`;
    return;
  }
  // 列表可能上千首，先渲染前 500 首，剩下的用扫描兜底，避免一次插过多 DOM
  const LIMIT = 500;
  const cur = H.music?.source === 'local' ? H.music : null;
  const rows = tracks.slice(0, LIMIT).map((t, i) => {
    const on = !!cur && cur.title === t.title && (cur.artist || '') === (t.artist || '');
    const sub = [t.artist, t.album].filter(Boolean).join(' · ') || (t.locked ? '加密 · 播放时自动解密' : '未知歌手');
    // 只写所在目录，不写全路径：全路径太长，反而看不清是哪一份
    const dir = dirOf(t.path || '');
    return `<button class="all-entry lib-track ${on ? 'on' : ''}" data-act="music-track" data-index="${i}">
      <span class="dotmark">${on ? '●' : '♪'}</span>
      <span class="idx">${i + 1}</span>
      <span class="nm"><span class="row1"><span class="t">${esc(t.title || '未命名')}</span>${
        dir ? `<span class="dir" title="${esc(dir)}">${esc(shortDir(dir))}</span>` : ''
      }</span><small>${esc(sub)}</small></span>
      <span class="tag">${t.dur > 0 ? fmtMs(t.dur) : '—'}</span>
    </button>`;
  });
  if (tracks.length > LIMIT) {
    rows.push(
      `<div class="fav-empty">还有 ${tracks.length - LIMIT} 首没列出来，列表太长会影响打开速度。</div>`
    );
  }
  box.innerHTML = rows.join('');
}

function renderMusicNow() {
  const now = $('#music-now');
  if (!now) return;
  renderMusicPlay();
  const m = H.music;
  const st = $('#music-state');
  if (!m || !m.title) {
    if (st) st.textContent = '—';
    now.innerHTML = `<div class="fav-empty">${
      musicLocalMode()
        ? '在下面的曲库里点一首就会开始播放。'
        : (H.musicSessions || []).length
          ? '播放器已经连上，按下播放就会有曲目。'
          : '没有正在播放的曲目。'
    }</div>`;
    return;
  }
  if (st) st.textContent = m.playing ? '播放中' : '已暂停';
  now.innerHTML = `<div class="srow2 oneline">
    <div class="lab">${esc(m.title)}<small>${esc([m.artist, m.app].filter(Boolean).join(' · '))}</small></div>
    <div class="right"><span class="chip">${m.dur ? `${fmtMs(m.pos)} / ${fmtMs(m.dur)}` : '—'}</span></div>
  </div>`;
}

/* ---- 播放控制（内置播放器） ---- */

/** 16×16 的按钮图标，和桌面音乐卡同一套画法。 */
const MPC_ICON = {
  prev: '<path d="M4 2.5v9M13 2.5L5.6 7 13 11.5z"/>',
  next: '<path d="M12 2.5v9M3 2.5L10.4 7 3 11.5z"/>',
  play: '<path d="M5.5 3.2v9.6l7.8-4.8z"/>',
  pause: '<path d="M5.4 3v10M10.6 3v10" stroke-width="2"/>',
  order:
    '<path d="M2.6 4.2h6.2M2.6 8h6.2M2.6 11.8h3.4" fill="none" stroke-linecap="round"/><path d="M12.4 3.4v7.4M10.4 8.8l2 2 2-2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>',
  shuffle:
    '<path d="M2.4 4.2h2.2l6 7.6h2.4M2.4 11.8h2.2l2-2.6" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="m11.8 2.4 1.9 1.8-1.9 1.8M11.8 9.8l1.9 1.8-1.9 1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/>'
};

const mpcSvg = (key) =>
  `<svg viewBox="0 0 16 16" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round">${
    MPC_ICON[key] || MPC_ICON.play
  }</svg>`;

/** 播放控制卡：曲目、进度与四颗键。数据全来自 music 事件的快照，和桌面卡同源。 */
function renderMusicPlay() {
  const title = $('#music-play-title');
  if (!title) return;
  const m = H.music;
  const has = !!m?.title;
  const dur = Number(m?.dur) || 0;
  const pos = Number(m?.pos) || 0;

  title.textContent = has ? m.title : '未在播放';
  const artist = $('#music-play-artist');
  if (artist) {
    artist.textContent = has
      ? [m.artist, m.album].filter(Boolean).join(' · ') || '未知歌手'
      : '在下面的曲库里点一首就开始播放';
  }
  const time = $('#music-play-time');
  if (time) time.textContent = `${fmtMs(pos)} / ${fmtMs(dur)}`;
  const fill = $('#music-play-fill');
  if (fill) fill.style.width = `${dur > 0 ? Math.min(100, (pos / dur) * 100) : 0}%`;

  const note = $('#music-play-note');
  if (note) note.textContent = has ? (m.playing ? '播放中' : '已暂停') : '未在播放';

  const bPlay = $('[data-act="music-toggle"]');
  if (bPlay) bPlay.innerHTML = mpcSvg(m?.playing ? 'pause' : 'play');
  const bPrev = $('[data-act="music-prev"]');
  if (bPrev) bPrev.disabled = !m?.prev;
  const bNext = $('[data-act="music-next"]');
  if (bNext) bNext.disabled = !m?.next;

  const bOrder = $('[data-act="music-order"]');
  if (bOrder) {
    const shuffle = (H.cfg?.music_order || 'order') === 'shuffle';
    bOrder.classList.toggle('on', shuffle);
    bOrder.innerHTML = `${mpcSvg(shuffle ? 'shuffle' : 'order')}<span>${shuffle ? '随机' : '顺序'}</span>`;
    bOrder.title = `播放顺序：${shuffle ? '随机' : '顺序'}`;
    bOrder.setAttribute('aria-label', bOrder.title);
  }
}

async function musicControl(action, position) {
  try {
    await invoke('music_control', {
      action,
      position: typeof position === 'number' ? Math.max(0, Math.round(position)) : null
    });
  } catch (e) {
    toast(`播放控制失败：${e?.message || e}`);
  }
}

/** 顺序 / 随机在同一个键上切换，图标与文字一起换。 */
async function toggleMusicOrder() {
  const next = (H.cfg?.music_order || 'order') === 'shuffle' ? 'order' : 'shuffle';
  try {
    await invoke('music_set_order', { order: next });
    H.cfg.music_order = next;
    renderMusicPlay();
  } catch (e) {
    toast(`切换播放顺序失败：${e?.message || e}`);
  }
}

/** 点进度条跳转：按落点比例换算成毫秒。 */
function seekFromPointer(e) {
  const bar = $('#music-play-prog');
  const dur = Number(H.music?.dur) || 0;
  if (!bar || dur <= 0) return;
  const r = bar.getBoundingClientRect();
  const ratio = Math.min(1, Math.max(0, (e.clientX - r.left) / (r.width || 1)));
  musicControl('seek', Math.round(dur * ratio));
}

/** 歌词候选按「歌名|歌手」分组；没在播放就没有候选可列。 */
function lyricSongKey(m) {
  const title = (m?.title || '').trim();
  if (!title || title === '未在播放') return '';
  return `${title}|${(m?.artist || '').trim()}`;
}

/** 缓存空、换歌或显式重新匹配时才拉；结果也可能稍后由事件补推。 */
async function loadLyricCandidates(force = false) {
  const key = lyricSongKey(H.music);
  if (!key) {
    H.lyricCandidates = [];
    H.lyricCandidateKey = '';
    renderLyricCandidates();
    return;
  }
  // 浏览器里放的歌不匹配歌词（后端也停了这条链），别白跑一次联网搜索
  if (H.music?.browser) {
    H.lyricCandidates = [];
    H.lyricCandidateKey = key;
    renderLyricCandidates();
    return;
  }
  if (!force && H.lyricCandidateKey === key && H.lyricCandidates !== null) return;
  H.lyricCandidateKey = key;
  H.lyricCandidates = null;
  H.lyricRefreshing = !!force;
  renderLyricCandidates();
  try {
    const list = await invoke('music_lyric_candidates', {
      title: H.music.title,
      artist: H.music.artist || '',
      // 「重新匹配」让后端丢掉旧候选重搜：新的一批由 music:lyric-candidates 事件补推
      refresh: !!force
    });
    // 重搜是后台跑的，这里拿到的是空数组（「正在重新匹配」），别把它当成「没结果」
    if (!force && H.lyricCandidateKey === key) {
      H.lyricCandidates = Array.isArray(list) ? list : [];
      renderLyricCandidates();
    }
  } catch (e) {
    if (H.lyricCandidateKey === key) {
      H.lyricCandidates = [];
      renderLyricCandidates();
    }
  }
}

function renderLyricCandidates() {
  const box = $('#lyric-candidates');
  if (!box) return;
  const note = $('#lyric-match-note');
  const key = lyricSongKey(H.music);
  const pick = key ? (H.cfg?.lyric_picks?.[key] || '') : '';
  // 现在到底在用哪一份：本地目录命中的文件优先于「手动 / 自动」
  const local = key ? String(H.music?.lyric_src || '') : '';
  // 浏览器里放的歌不匹配歌词：后端连本地 .lrc 与在线都跳过了，这里也只说一句
  if (key && H.music?.browser) {
    if (note) {
      note.textContent = '浏览器播放';
      note.title = '网页报上来的歌名多是标签页标题、歌手常常是空的，拿去搜容易配到别人的版本';
    }
    box.innerHTML = `<div class="fav-empty">浏览器里播放的歌不匹配歌词：网页报上来的歌名多是标签页标题、歌手常常是空的，搜出来容易是别人的版本。需要歌词就用音乐播放器，或把文件放进内置曲库。</div>`;
    return;
  }
  if (note) {
    note.textContent = local ? '本地歌词' : pick ? '已手动选择' : '自动匹配';
    note.title = local
      ? `当前用的是本地文件 ${local}.lrc，删掉它或改用在线候选才会替换`
      : pick
        ? '当前用的是你手动选的那一份'
        : '当前用自动排序第一的那一份';
  }
  if (!key) {
    box.innerHTML = `<div class="fav-empty">播放一首歌后，这里会列出最匹配的五份歌词，选错可以直接切换。</div>`;
    return;
  }
  const refresh = `<button class="all-entry" data-act="lyric-candidates-refresh">
    <span class="dotmark">↻</span><span class="nm">重新匹配<small>歌词不对就重搜一遍，结果换一批</small></span>
    <span class="tag">最多五份</span>
  </button>`;
  if (H.lyricCandidates === null) {
    box.innerHTML = `<div class="fav-empty">${
      H.lyricRefreshing ? '正在重新匹配，稍等一下…' : '正在匹配歌词…'
    }</div>${refresh}`;
    return;
  }
  const list = H.lyricCandidates;
  if (!list.length) {
    box.innerHTML = `<div class="fav-empty">没找到可用歌词，可以稍后重新匹配。</div>${refresh}`;
    return;
  }
  // 自动模式下真正在用的就是排第一的那份：把它标出来，用户才知道盒子里的词是哪来的
  const autoId = !pick && !local ? list[0]?.id || '' : '';
  const rows = [`<button class="all-entry ${pick || local ? '' : 'on'}" data-act="lyric-pick" data-id="">
    <span class="dotmark">${pick || local ? '·' : '✓'}</span>
    <span class="nm">自动匹配<small>按歌名和歌手挑最贴近的一首${
      autoId ? `，正在用「${esc(list[0].title || '第一份')}」` : ''
    }</small></span>
    <span class="tag">${autoId ? '使用中' : '推荐'}</span>
  </button>`];
  list.forEach((c, i) => {
    const on = pick ? pick === c.id : c.id === autoId;
    const sub = [c.source_name, c.artist, c.album].filter(Boolean).join(' · ');
    rows.push(`<button class="all-entry ${on ? 'on' : ''}" data-act="lyric-pick" data-id="${esc(c.id)}">
      <span class="dotmark">${on ? '✓' : '·'}</span>
      <span class="nm">${esc(c.title || '未命名歌词')}<small>${esc(sub || c.source_name || '在线歌词')} · ${(c.lines || []).length} 行</small></span>
      <span class="tag">${on ? '使用中' : `候选 ${i + 1}`}</span>
    </button>`);
  });
  rows.push(refresh);
  box.innerHTML = rows.join('');
}

async function pickLyric(id) {
  const key = lyricSongKey(H.music);
  if (!key) return;
  try {
    await invoke('set_lyric_pick', { key, candidateId: id });
    H.cfg.lyric_picks = H.cfg.lyric_picks || {};
    if (id) H.cfg.lyric_picks[key] = id;
    else delete H.cfg.lyric_picks[key];
    renderMusic();
    toast(id ? '已切换到这份歌词' : '已恢复自动匹配歌词');
  } catch (e) {
    toast(`切换歌词失败：${e?.message || e}`);
  }
}

async function bindMusicSource(src) {
  try {
    await invoke('set_music_source', { source: src });
    H.cfg.music_source = src;
    renderMusic();
    toast(src ? '音乐卡已绑定这个播放器' : '音乐卡已切回自动匹配');
  } catch (e) {
    toast(`绑定失败：${e?.message || e}`);
  }
}

/** 切换音乐来源。切到本地时后端会顺手重扫，扫描结果走 music:library 事件。 */
async function setMusicMode(mode) {
  const want = mode === 'local' ? 'local' : 'smtc';
  if (musicLocalMode() === (want === 'local')) return;
  try {
    await invoke('set_music_mode', { mode: want });
    H.cfg.music_mode = want;
    renderMusic();
    if (want === 'local') {
      toast('已切到内置播放器');
      if (!H.musicLibrary.tracks.length) await loadMusicLibrary();
    } else {
      toast('已切回系统播放器');
      // 刚切回来时手里的会话列表还是内置模式下的（空），等后端读完一拍再拉一次；
      // 顺手让状态线程丢掉旧的管理器，浏览器这类后起的会话才不会被漏掉
      invoke('music_relist').catch(() => {});
      setTimeout(() => {
        if (H.view === 'music') loadMusicPage();
      }, 700);
    }
  } catch (e) {
    toast(`切换失败：${e?.message || e}`);
  }
}

async function addMusicFolder() {
  try {
    const folders = await invoke('music_add_folder');
    if (Array.isArray(folders)) H.cfg.music_folders = folders;
    renderMusic();
  } catch (e) {
    toast(`添加文件夹失败：${e?.message || e}`);
  }
}

async function removeMusicFolder(folder) {
  try {
    await invoke('music_remove_folder', { folder });
    H.cfg.music_folders = (H.cfg.music_folders || []).filter((f) => f !== folder);
    // 保留现有曲目，等后端重扫完再整体替换，列表不要在重扫期间空掉
    H.musicLibrary = { ...H.musicLibrary, scanning: true };
    renderMusic();
  } catch (e) {
    toast(`移除失败：${e?.message || e}`);
  }
}

async function rescanMusic() {
  try {
    await invoke('music_rescan');
    H.musicLibrary = { ...H.musicLibrary, scanning: true };
    renderMusic();
  } catch (e) {
    toast(`重新扫描失败：${e?.message || e}`);
  }
}

/* ---- 歌词目录 ---- */

/** 三条命令都回同一份状态：目录列表 / 默认保存目录 / 索引数量。 */
function applyLyricDirs(d) {
  if (!d || typeof d !== 'object') return;
  H.lyricDirs = {
    folders: Array.isArray(d.folders) ? d.folders : H.lyricDirs.folders,
    save: d.save || '',
    count: Number(d.count) || 0,
    scanning: !!d.scanning
  };
  renderLyricDirs();
}

async function addLyricFolder() {
  try {
    applyLyricDirs(await invoke('music_add_lyric_folder'));
  } catch (e) {
    toast(`添加歌词目录失败：${e?.message || e}`);
  }
}

async function removeLyricFolder(folder) {
  try {
    applyLyricDirs(await invoke('music_remove_lyric_folder', { folder }));
  } catch (e) {
    toast(`移除歌词目录失败：${e?.message || e}`);
  }
}

async function setLyricSaveDir(dir) {
  try {
    applyLyricDirs(await invoke('music_set_lyric_save_dir', { dir }));
  } catch (e) {
    toast(`设置默认目录失败：${e?.message || e}`);
  }
}

async function playMusicIndex(index) {
  try {
    await invoke('music_play_index', { index });
  } catch (e) {
    toast(`播放失败：${e?.message || e}`);
  }
}

/** 音量拖动只更新文案，松手（change）才落盘，避免拖一次写几十遍配置。 */
async function commitMusicVolume(percent) {
  const v = Math.min(100, Math.max(0, Number(percent) || 0)) / 100;
  try {
    await invoke('music_set_volume', { volume: v });
    H.cfg.music_volume = v;
  } catch (e) {
    toast(`音量保存失败：${e?.message || e}`);
  }
  renderMusic();
}

/** 空串 = 跟随材质；取色器一动就同时写两种颜色，恢复默认会把两样一起清掉。 */
async function setLyricColors(now, side) {
  try {
    await invoke('set_lyric_colors', { now, side });
    H.cfg.lyric_now = now;
    H.cfg.lyric_side = side;
    renderMusic();
  } catch (e) {
    toast(`歌词配色保存失败：${e?.message || e}`);
  }
}

function renderSettings() {
  renderMaterialRows();

  const scale = H.cfg.scale > 0 ? H.cfg.scale : 0;
  const opts = [
    [0, '自动'],
    [1, '1.0×'],
    [1.25, '1.25×'],
    [1.5, '1.5×']
  ];
  $('#scaleseg').innerHTML = opts
    .map(
      ([v, label]) =>
        `<button data-scale="${v}" class="${Math.abs(v - scale) < 0.001 ? 'on' : ''}">${label}</button>`
    )
    .join('');

  renderSwitches();
}

function launcherWidgets() {
  return (H.cfg?.widgets || []).filter((w) => w.kind === 'launcher');
}

function launcherOnDesktop() {
  return launcherWidgets().some((w) => w.visible !== false);
}

/** 系统入口页的「添加到桌面」开关：没有可见卡就恢复隐藏卡或新建一张，有就全部隐藏。 */
function toggleLauncherDesktop() {
  const cards = launcherWidgets();
  const visible = cards.filter((w) => w.visible !== false);
  if (visible.length) {
    if (desktopComponentCount() - visible.length <= 0) {
      renderLauncherFavorites();
      return toast('至少保留一个组件');
    }
    for (const w of visible) {
      w.visible = false;
      send({ type: 'set-widget-visible', id: w.id, visible: false });
    }
    renderWidgets();
    renderLauncherFavorites();
    return toast('已从桌面移除系统入口卡片');
  }
  const hidden = cards.filter((w) => w.visible === false);
  if (hidden.length) {
    for (const w of hidden) {
      w.visible = true;
      send({ type: 'set-widget-visible', id: w.id, visible: true });
    }
  } else {
    const id = `launcher-${Date.now().toString(36)}`;
    const [w, h] = dimsOf('m');
    H.cfg.widgets = H.cfg.widgets || [];
    H.cfg.widgets.push({
      id,
      kind: 'launcher',
      x: 0,
      y: 0,
      size: 'm',
      w,
      h,
      material: '',
      metrics: [],
      perf_temps: [],
      weather_region: '',
      visible: true
    });
    send({ type: 'add-widget', id, kind: 'launcher', size: 'm' });
  }
  renderWidgets();
  renderLauncherFavorites();
  toast('已把系统入口卡片添加到桌面');
}

function renderLauncherFavorites() {
  const picked = $('#launcher-picked');
  const all = $('#launcher-all');
  if (!picked || !all) return;
  const toggle = $('#launcher-desktop-toggle');
  if (toggle) {
    const on = launcherOnDesktop();
    toggle.setAttribute('aria-pressed', String(on));
    toggle.querySelector('.switch')?.classList.toggle('on', on);
  }
  const favs = Array.isArray(H.cfg?.launcher_favorites) ? H.cfg.launcher_favorites : [];
  const entries = Array.isArray(H.entries) ? H.entries : [];
  const byId = (id) => entries.find((e) => e.id === id);
  const counter = $('#launcher-count');
  if (counter) counter.textContent = `${favs.length} / 10`;

  picked.innerHTML = favs.length
    ? favs
        .map((id, i) => {
          const e = byId(id);
          if (!e) return '';
          return `<div class="fav-row">
            <span class="fav-ico">${launcherSvg(e.icon)}</span>
            <span class="idx">${i + 1}</span>
            <span class="fav-name">${esc(e.name)}<small>${esc(e.cmd)}</small></span>
            <span class="ops">
              <button data-launch-move="-1" data-launch-id="${esc(id)}" ${i === 0 ? 'disabled' : ''} title="上移">↑</button>
              <button data-launch-move="1" data-launch-id="${esc(id)}" ${i === favs.length - 1 ? 'disabled' : ''} title="下移">↓</button>
              <button data-launch-toggle="${esc(id)}" title="移出常用位">×</button>
            </span>
          </div>`;
        })
        .join('')
    : `<div class="fav-empty">还没有常用项，从下面挑 10 个。</div>`;

  all.innerHTML = entries
    .map((e) => {
      const on = favs.includes(e.id);
      return `<button class="all-entry ${on ? 'on' : ''}" data-launch-toggle="${esc(e.id)}">
        <span class="dotmark">${on ? '✓' : '+'}</span>
        <span class="nm">${esc(e.name)}<small>${esc(e.desc)}</small></span>
        <span class="tag">${esc(e.cat)}</span>
      </button>`;
    })
    .join('');
}

async function saveLauncherFavorites(list) {
  try {
    await invoke('set_launcher_favorites', { favorites: list });
    H.cfg.launcher_favorites = list;
    renderLauncherFavorites();
    return true;
  } catch (e) {
    toast(`保存常用项失败：${e?.message || e}`);
    return false;
  }
}

async function toggleLauncherEntry(id) {
  const favs = [...(H.cfg.launcher_favorites || [])];
  const i = favs.indexOf(id);
  if (i >= 0) {
    favs.splice(i, 1);
  } else {
    if (favs.length >= 10) return toast('最多 10 个常用位，先移出一个再加');
    favs.push(id);
  }
  if (await saveLauncherFavorites(favs)) toast(i >= 0 ? '已移出常用位' : '已加入常用位');
}

async function moveLauncherEntry(id, delta) {
  const favs = [...(H.cfg.launcher_favorites || [])];
  const i = favs.indexOf(id);
  const j = i + delta;
  if (i < 0 || j < 0 || j >= favs.length) return;
  const tmp = favs[i];
  favs[i] = favs[j];
  favs[j] = tmp;
  await saveLauncherFavorites(favs);
}

function renderGroups() {
  const list = $('#grouplist');
  if (!list) return;

  const groups = H.cfg.organizer?.groups || [];
  const counts = new Map((H.viewData?.groups || []).map((g) => [g.id, g.items?.length || 0]));
  const folder = new Map((H.viewData?.groups || []).map((g) => [g.id, g.folder]));

  $('#rootpath').textContent = H.viewData?.root || H.root || '默认（桌面\\fy-desktop）';
  $('#rootpath').title = H.viewData?.root || H.root || '';
  $('#group-count').textContent = String(groups.length);
  $('#item-count').textContent = String([...counts.values()].reduce((a, b) => a + b, 0));
  $('#nav-groups').textContent = String(groups.length);

  if (!groups.length) {
    list.innerHTML = `<div class="wrow"><div class="meta">还没有分组。新建一个之后，把桌面上的快捷方式拖进格子即可。</div></div>`;
    return;
  }

  list.innerHTML = groups
    .map((g, i) => {
      const n = counts.get(g.id) ?? 0;
      return `<div class="wrow" data-gid="${esc(g.id)}">
          <span class="dot" style="width:9px;height:9px;border-radius:50%;flex:0 0 auto;background:${esc(g.color || '#8d9aa6')}"></span>
          <div class="who" style="width:auto;flex:1"><b>${esc(g.name)}</b><span>${n} 项</span></div>
          <button class="btn sm" data-act="rename" data-id="${esc(g.id)}">重命名</button>
          <button class="iconbtn" data-act="up" data-id="${esc(g.id)}" title="上移" ${i === 0 ? 'disabled' : ''}>
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><path d="M3 7.5L6 4.5l3 3"/></svg>
          </button>
          <button class="iconbtn" data-act="down" data-id="${esc(g.id)}" title="下移" ${i === groups.length - 1 ? 'disabled' : ''}>
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><path d="M3 4.5L6 7.5l3-3"/></svg>
          </button>
          <button class="iconbtn" data-act="reveal" data-id="${esc(g.id)}" data-folder="${esc(folder.get(g.id) || '')}" title="在资源管理器中打开">
            <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="M2.5 5.5v7h11v-7"/><path d="M2 5.5l1.6-2h3l1 1.4h5.3l1.1 1.6"/></svg>
          </button>
          <button class="iconbtn danger" data-act="del" data-id="${esc(g.id)}" title="删除分组（内容移回桌面）">
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="M3 3l6 6M9 3l-6 6"/></svg>
          </button>
        </div>`;
    })
    .join('');
}

function renderAbout() {
  $('#ver').textContent = `v${H.version}`;
  renderUpdate(H.update);
  renderSwitches();
}

/* ============================ 游戏性能 ============================ */

/* ============================ 系统信息（FR-32） ============================ */

/** 空值统一显示「—」：WMI 读不到、权限不足、字段为空都走这里，绝不报错弹窗。 */
function sysText(v) {
  const s = String(v ?? '').trim();
  return s ? esc(s) : '—';
}

function sysBytes(n) {
  if (!Number.isFinite(n) || n <= 0) return '—';
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(i >= 2 ? 1 : 0)} ${u[i]}`;
}

function sysDuration(sec) {
  if (!Number.isFinite(sec) || sec <= 0) return '—';
  const d = Math.floor(sec / 86400);
  const h = Math.floor((sec % 86400) / 3600);
  const m = Math.floor((sec % 3600) / 60);
  return d ? `${d} 天 ${h} 小时` : h ? `${h} 小时 ${m} 分` : `${m} 分钟`;
}

/** 一个分列字段：标签在上、值在下，整列左对齐。 */
function sysField(label, value, cls = '') {
  return `<div class="sfield${cls ? ` ${cls}` : ''}"><span>${esc(label)}</span><b>${value}</b></div>`;
}

/** 一行：同一主体（CPU / 内存 / 显卡…）的字段排在同一行里。 */
function sysLine(...fields) {
  return `<div class="sline">${fields.join('')}</div>`;
}

function renderSystem() {
  const body = $('#sys-body');
  if (!body) return;
  const s = H.sys;
  const btn = $('#sys-refresh');
  if (btn) btn.disabled = !!H.sysBusy;

  if (!s) {
    body.innerHTML = `<div class="setcard"><div class="sc-head"><b>${
      H.sysBusy ? '正在读取系统信息…' : '尚未读取系统信息'
    }</b></div></div>`;
    return;
  }

  const mods = s.memory_modules || [];
  const modules = mods.map((m) => {
    const parts = [sysText(m.manufacturer), sysText(m.part)].filter((x) => x !== '—');
    const name = parts.length ? parts.join(' · ') : '—';
    const cap = sysBytes(m.capacity);
    const spd = m.speed ? `${m.speed} MHz` : '—';
    return `<div class="sys-mod"><b>${name}</b><span>${cap} · ${spd}</span></div>`;
  }).join('');

  // 内存条摘要：几条、单条多大、频率
  const memSummary = (() => {
    if (!mods.length) return '—';
    const total = mods.reduce((n, m) => n + (m.capacity || 0), 0);
    const per = mods.length ? total / mods.length : 0;
    const speeds = [...new Set(mods.map((m) => m.speed).filter(Boolean))];
    const bits = [`${mods.length} 条`, sysBytes(per)];
    if (speeds.length) bits.push(`${speeds.join('/')} MHz`);
    return bits.join(' · ');
  })();

  const disks = (s.disks || []).map((d) => {
    const pct = d.total > 0 ? Math.round((d.free / d.total) * 100) : 0;
    // 卷标是用户起的名字（如 "Windows"），型号才是硬件身份；
    // 两个字段分开，型号在前、卷标跟在后面，都读不到就不显示。
    const parts = [sysText(d.model), sysText(d.label)].filter((x) => x !== '—');
    const name = parts.length ? parts.join(' · ') : '—';
    return `<div class="sys-disk">
      <div class="sys-disk-top"><b>${sysText(d.mount)}</b><span>${name}</span></div>
      <div class="sys-bar"><i style="width:${pct}%"></i></div>
      <div class="sys-disk-foot"><span>${sysBytes(d.free)} 可用 / ${sysBytes(d.total)}</span><span>${sysText(d.kind)} · ${sysText(d.fs)}</span></div>
    </div>`;
  }).join('');

  const pd = (s.physical_disks || []).map((p) => {
    const parts = [sysText(p.model), sysText(p.interface)].filter((x) => x !== '—');
    const name = parts.length ? parts.join(' · ') : '—';
    const no = Number.isFinite(p.index) ? `磁盘 ${p.index}` : '';
    return `<div class="sys-mod"><b>${name}</b><span>${no ? `${no} · ` : ''}${sysBytes(p.size)}</span></div>`;
  }).join('');

  body.innerHTML = `
    <div class="setcard">
      <div class="sc-head"><b>系统与硬件</b><em>基础信息 · 系统采样 / WMI</em></div>
      <div class="sgrid">
        ${sysLine(
          sysField('CPU 型号', sysText(s.cpu)),
          sysField('核心 / 线程', `${sysText(s.cores)} / ${sysText(s.threads)}`, 's2'),
          sysField('基准频率', s.freq ? `${Math.round(s.freq)} MHz` : '—', 's1')
        )}
        ${sysLine(
          sysField('物理内存', `${sysBytes(s.mem_used)} / ${sysBytes(s.mem_total)}`),
          sysField('内存条', memSummary)
        )}
        ${sysLine(
          sysField('显卡', sysText(s.gpu)),
          sysField('显存', sysBytes(s.vram))
        )}
        ${sysLine(
          sysField('主板型号', sysText(s.board_product)),
          sysField('主板厂商', sysText(s.board_manufacturer))
        )}
      </div>
      ${modules ? `<div class="sys-sub">内存条明细</div><div class="sys-mods">${modules}</div>` : ''}
      <div class="sgrid sgrid-split">
        ${sysLine(
          sysField('操作系统', sysText(s.os), 's2'),
          sysField('BIOS 版本', sysText(s.bios), 's1'),
          sysField('内核版本', sysText(s.kernel), 's1'),
          sysField('主机名', sysText(s.host), 's1'),
          sysField('运行时长', sysDuration(s.uptime), 's1')
        )}
      </div>
    </div>
    <div class="setcard">
      <div class="sc-head"><b>存储</b><em>基础信息 · 系统采样 / WMI</em></div>
      <div class="sys-sub">磁盘</div>
      ${disks ? `<div class="sys-disks">${disks}</div>` : '<div class="sys-none">未读到磁盘信息</div>'}
      ${pd ? `<div class="sys-sub">物理磁盘</div><div class="sys-mods">${pd}</div>` : ''}
    </div>
    <div class="hintline">
      <svg width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><circle cx="8" cy="8" r="6"/><path d="M8 7.4v3.4M8 5.2v.2" stroke-linecap="round"/></svg>
      本页只读，不会上传任何信息；「—」表示该项读不到或 OEM 填了占位值。序列号与 MAC 不在展示范围。
    </div>`;
}

async function loadSystem() {
  if (H.sysBusy) return;
  H.sysBusy = true;
  renderSystem();
  try {
    H.sys = await invoke('sys_info');
  } catch (err) {
    H.sys = null;
    console.warn('[hub] 读取系统信息失败', err);
  } finally {
    H.sysBusy = false;
    renderSystem();
  }
}

/** 只展示后端真实推来的指标；没有数据就是 N/A，不用假值顶上。 */
function perfRead() {
  const m = H.perf.metrics || {};
  const out = {};
  for (const key of PERF_METRICS.map((x) => x.key)) {
    if (Number.isFinite(m[key])) out[key] = m[key];
  }
  if (Number.isFinite(out.down)) out.down /= 1048576;
  if (Number.isFinite(out.up)) out.up /= 1048576;
  return out;
}

/** 指标当前值 + 展示文本；预览与实时指标共用同一套计算，避免两处数值漂移。 */
function perfValue(key, values) {
  const m = PERF_METRICS.find((x) => x.key === key);
  const real = H.perf.metrics;
  // 权限指标必须同时满足「真的授权了」和「真的收到数」，缺一就 N/A。
  const na = (m.need === true && !H.perf.admin)
    || !real
    || !Number.isFinite(real[key]);
  let num = 0;
  let text = 'N/A';
  if (!na && Number.isFinite(values[key])) {
    num = values[key];
    text = key === 'down' || key === 'up' ? num.toFixed(1) : String(Math.round(num));
  }
  const pct = na ? 0 : Math.max(0, Math.min(100,
    key === 'fps' ? num / 240 * 100 :
    key === 'down' || key === 'up' ? num / 20 * 100 : num
  ));
  return { m, na, num, text, pct };
}

/** 某个主指标的温度读数：温度不是独立指标，所以不进 perfRead 的白名单，这里直接读载荷。
 *  没授权、没传感器或没数据都返回「—」，和组件里数值右侧的显示保持一致。 */
function perfTemp(key) {
  const v = H.perf.metrics ? H.perf.metrics[`${key}Temp`] : null;
  const na = !H.perf.admin || !Number.isFinite(v);
  return {
    na,
    text: na ? '—' : `${Math.round(v)}°`,
    heat: na ? '' : v >= 85 ? 'hot' : v >= 70 ? 'warm' : ''
  };
}

/** 固定的展示顺序：PERF_METRICS 已经按产品要求排好，点击只决定选中与否。 */
function perfPickOrder() {
  const picked = new Set(H.perf.picked);
  return PERF_METRICS.filter((m) => picked.has(m.key)).map((m) => m.key);
}

function perfCell(metric, values) {
  const { key, name, unit, desc, need, temp } = metric;
  if (need === 'game' && H.perf.mode !== 'game') return '';
  const { na, text, pct } = perfValue(key, values);
  const picked = H.perf.picked.includes(key);
  const order = perfPickOrder().indexOf(key) + 1;
  // 桌面上 FPS 不出现，所以它的序号始终是预览里的最后一个
  const orderBadge = picked && !(key === 'fps' && H.perf.mode !== 'game')
    ? `<span class="pc-order">${key === 'fps' ? '末' : order}</span>` : '';
  const flag = need === true
    ? '<span class="pc-flag need">需权限</span>'
    : need === 'game' ? '<span class="pc-flag">游戏</span>' : '';
  // 温度是这个指标的开关，不是另一个指标：没选中主指标时开关禁用，
  // 点了也只切温度、不切换选中（见点击委托里的 .pc-temp 分支）。
  const tempOn = picked && H.perf.temps.includes(key);
  const t = temp ? perfTemp(key) : null;
  const tempBtn = temp
    ? `<button class="pc-temp${tempOn ? ' on' : ''}${t.heat ? ` ${t.heat}` : ''}"
              type="button" role="switch" aria-checked="${tempOn}" data-perf-temp="${key}"
              ${picked ? '' : 'disabled'} aria-label="${name}温度"
              title="${picked ? `${tempOn ? '关闭' : '显示'}${name}温度` : `先选中${name}`}">
         <i>℃</i><span>${tempOn ? t.text : ''}</span>
       </button>`
    : '';
  return `
    <div class="perf-cell${na ? ' na' : ''}${picked ? ' picked' : ''}"
         data-key="${key}" data-perf-pick="${key}" role="button" tabindex="0"
         aria-pressed="${picked}" title="点击加入 / 移出组件预览">
      <div class="pc-top"><span class="pc-name">${name}</span>${orderBadge}${flag}</div>
      <div class="pc-val"><b>${text}</b>${na || !unit ? '' : `<span>${unit}</span>`}</div>
      <span class="dl-bar"><b style="width:${pct.toFixed(1)}%"></b></span>
      <div class="pc-foot"><small class="pc-desc">${desc}</small>${tempBtn}</div>
    </div>`;
}

function renderPerfPreview(values) {
  const box = $('#perf-preview');
  if (!box) return;
  const order = perfPickOrder().filter((k) => k !== 'fps' || H.perf.mode === 'game');
  const cnt = $('#perf-picked-count');
  if (cnt) cnt.textContent = order.length ? `${order.length} 项` : '未选择';
  // 时间列固定在组件最左侧，不参与点选，所以预览里也永远先画它
  const now = new Date();
  const clock = `<span class="pp-item pp-fixed" title="最左侧的时间列固定显示，不可增删">
      <span class="pp-name">时间</span><span class="pp-val">${pad2(now.getHours())}:${pad2(now.getMinutes())}</span>
    </span>`;
  if (!order.length) {
    box.innerHTML = `${clock}<span class="pp-empty">点击下方「实时指标」卡片添加</span>`;
    return;
  }
  box.innerHTML = clock + order.map((key) => {
    const { m, na, text } = perfValue(key, values);
    const unit = na || !m.unit ? '' : `<small>${m.unit}</small>`;
    const fps = key === 'fps' ? ' fps' : '';
    // 温度开关开着才在名字后面带一个读数，预览和桌面组件的位置一一对应
    const t = m.temp && H.perf.temps.includes(key) ? perfTemp(key) : null;
    const tempTag = t ? `<em class="pp-temp${t.heat ? ` ${t.heat}` : ''}">${t.text}</em>` : '';
    return `<span class="pp-item${na ? ' na' : ''}${fps}" title="${m.name}${t ? ` · 温度 ${t.text}` : ''}">
      <span class="pp-name">${m.name}${tempTag}</span><span class="pp-val">${text}${unit}</span>
    </span>`;
  }).join('');
}

function renderPerf() {
  const grid = $('#perf-grid');
  if (!grid) return;
  const values = perfRead();
  grid.innerHTML = PERF_METRICS.map((m) => perfCell(m, values)).join('');
  renderPerfPreview(values);

  $$('.perf-mode').forEach((b) => b.classList.toggle('on', b.dataset.perfMode === H.perf.mode));
  const adminState = $('#perf-admin-state');
  if (adminState) {
    adminState.textContent = H.perf.busy
      ? '正在等待 UAC 授权…'
      : H.perf.admin
        ? '已授权 · 温度 / GPU 指标采集中' : '未授权 · 部分指标显示 N/A';
  }
  const btn = $('#perf-admin-btn');
  if (btn) {
    btn.textContent = H.perf.busy
      ? '正在请求…' : H.perf.admin ? '撤销授权' : '获取管理员权限';
    btn.disabled = !!H.perf.busy;
  }
  const desktopToggle = $('#perf-add-desktop');
  if (desktopToggle) {
    const w = perfWidget();
    const on = !!w && w.visible !== false;
    desktopToggle.classList.toggle('on', on);
    desktopToggle.setAttribute('aria-pressed', String(on));
    const knob = desktopToggle.querySelector('.switch');
    if (knob) knob.classList.toggle('on', on);
  }
  const note = $('#perf-mode-note');
  if (note) {
    note.textContent = H.perf.mode === 'game'
      ? '游戏模式 · 置顶面板 · 点击卡片加入预览'
      : '桌面模式 · 点击卡片加入预览';
  }
  const status = $('#perf-status');
  if (status) {
    status.textContent = H.perf.busy
      ? '正在申请权限…'
      : H.perf.admin ? '已授权 · 传感器采集中' : '未授权 · 部分指标显示 N/A';
  }
}

/** 当前选中的指标顺序。桌面模式不带 FPS（它只在游戏模式出现）。 */
function perfWidgetMetrics() {
  return perfPickOrder().filter((k) => k !== 'fps' || H.perf.mode === 'game');
}

/** 性能卡片只有一个；关掉桌面展示时它仍在配置里（visible=false），不能按 id 找不到就重建。 */
function perfWidget() {
  return (H.cfg?.widgets || []).find((w) => w.kind === 'perf') || null;
}

/** 控制中心点选变动后，把指标（和温度开关）推给配置里的性能卡片；
 *  还没建过就先建一张隐藏的，让选择立刻落盘，换机/重启也不会回到默认。 */
function syncPerfMetrics() {
  const metrics = perfWidgetMetrics();
  // 温度只能挂在已经选中的主指标上，下发的永远是这两个数组的交集
  const temps = H.perf.temps.filter((k) => metrics.includes(k));
  const w = perfWidget();
  if (!w) {
    send({ type: 'add-widget', id: 'perf', kind: 'perf', size: 'm', anchor: 'top-center', metrics, temps, hidden: true });
    return;
  }
  send({ type: 'set-perf-metrics', id: w.id, metrics, temps });
}

function togglePerfPick(key) {
  if (!PERF_METRICS.some((m) => m.key === key)) return;
  if (key === 'fps' && H.perf.mode !== 'game') return;
  const i = H.perf.picked.indexOf(key);
  if (i >= 0) {
    H.perf.picked.splice(i, 1);
    // 主指标被移掉，它的温度开关也就没有落脚点了
    const ti = H.perf.temps.indexOf(key);
    if (ti >= 0) H.perf.temps.splice(ti, 1);
  } else {
    H.perf.picked.push(key);
  }
  renderPerf();
  syncPerfMetrics();
}

/** 温度开关：只切「这一列要不要显示温度」，不改变指标本身的选中状态。
 *  没选中主指标时开关是禁用的（温度不能单独出现在组件里）。 */
function togglePerfTemp(key) {
  const m = PERF_METRICS.find((x) => x.key === key);
  if (!m?.temp) return;
  if (!H.perf.picked.includes(key)) return toast(`先选中${m.name}，温度才有对应的列`);
  const i = H.perf.temps.indexOf(key);
  if (i >= 0) H.perf.temps.splice(i, 1);
  else H.perf.temps.push(key);
  renderPerf();
  syncPerfMetrics();
}

function setPerfMode(mode) {
  if (mode !== 'desktop' && mode !== 'game') return;
  const was = H.perf.mode;
  H.perf.mode = mode;
  // 切到游戏模式就把 FPS 追加上去；perfPickOrder 保证它永远排最后
  if (mode === 'game' && !H.perf.picked.includes('fps')) H.perf.picked.push('fps');
  renderPerf();
  if (was !== mode) syncPerfMetrics();
  toast(mode === 'game'
    ? '已切到游戏模式：FPS 已加入，监控面板置顶' : '已切到桌面模式');
}

function togglePerfDesktop() {
  const w = perfWidget();
  if (w) {
    // 只切可见性，不删卡：指标和拖过的位置原样留在配置里。
    const on = w.visible !== false;
    send({ type: 'set-widget-visible', id: w.id, visible: !on });
    toast(on ? '已关闭桌面显示（设置已保留）' : '已恢复桌面显示');
    return;
  }
  const metrics = perfWidgetMetrics();
  if (!metrics.length) return toast('先在「实时指标」里选至少一个指标');
  const temps = H.perf.temps.filter((k) => metrics.includes(k));
  send({ type: 'add-widget', id: 'perf', kind: 'perf', size: 'm', anchor: 'top-center', metrics, temps });
  toast('已把性能组件添加到屏幕顶边中间');
}

async function togglePerfAdmin() {
  if (H.perf.busy) return;
  const want = !H.perf.admin;
  H.perf.busy = true;
  renderPerf();
  toast(want ? '正在请求管理员权限，请在 UAC 弹窗中确认…' : '正在撤销授权…');
  invoke('hub_log', { msg: `perf-admin click want=${want}` }).catch(() => {});
  try {
    // 后端负责弹 UAC、拉起提权助手并确认令牌；只有它成功，配置才会变 true。
    await invoke('set_perf_admin', { on: want });
    const cfg = await invoke('get_config');
    if (cfg) {
      H.cfg = cfg;
      H.perf.admin = !!cfg.perf_admin;
    }
    invoke('hub_log', { msg: `perf-admin success admin=${H.perf.admin}` }).catch(() => {});
    toast(want ? '已授权：温度与 GPU 指标开始采集' : '已撤销授权，相关指标显示 N/A');
  } catch (e) {
    const msg = e?.message || e;
    invoke('hub_log', { msg: `perf-admin failed: ${msg}` }).catch(() => {});
    toast(`权限请求失败：${msg}`);
  } finally {
    H.perf.busy = false;
    renderPerf();
  }
}

/* ============================ 事件 ============================ */

function bindEvents() {
  // 标题栏拖动：按钮之外按下都算拖窗口
  $('#tb').addEventListener('mousedown', (e) => {
    if (e.button !== 0 || e.target.closest('button')) return;
    appWindow?.startDragging?.();
  });

  // 弹层标题行也是抓手：外观与行为的「修改天气地区」、收纳文件夹的
  // 「新建 / 重命名分组」都在控制中心窗口里，拖它们等于拖整扇窗口。
  // 按钮上按下不算，否则右上角的 × 点不动。
  document.addEventListener('mousedown', (e) => {
    if (e.button !== 0 || !e.target.closest?.('.dlg-head')) return;
    if (e.target.closest('button')) return;
    appWindow?.startDragging?.();
  });

  // 最小化必须走后端 ShowWindow：走 tao 的 minimize() 会把整份窗口样式重写一遍
  // （WS_CAPTION 回填），DWM 画的那圈浅蓝底纹就会回来（见 window::show_and_activate）。
  $('#btn-min').onclick = () => invoke('hub_minimize').catch(() => {});
  $('#btn-close').onclick = () => hideHub();
  $('#btn-quit').onclick = () => invoke('quit_app');
  $('#btn-check').onclick = () => (H.update?.has_update ? installUpdate() : checkUpdate());
  $('#sys-refresh').onclick = () => loadSystem();

  // 音量滑块：拖动时只改文案，松手（change）才写一次配置
  document.addEventListener('input', (e) => {
    const el = e.target.closest?.('#music-volume');
    if (!el) return;
    const note = $('#music-volume-note');
    if (note) note.textContent = `${Math.round(Number(el.value) || 0)}%`;
  });

  // 点播放控制卡上的进度线：按落点跳转（拖动进度条的那种手感这里不做）
  document.addEventListener('click', (e) => {
    if (e.target.closest?.('#music-play-prog')) seekFromPointer(e);
  });

  // 歌词取色器：拖动过程中不写盘，松手定色（change）才落一次配置
  document.addEventListener('change', (e) => {
    const vol = e.target.closest?.('#music-volume');
    if (vol) return commitMusicVolume(vol.value);
    const el = e.target.closest?.('[data-lyric-color]');
    if (!el) return;
    const nowEl = $('[data-lyric-color="now"]');
    const sideEl = $('[data-lyric-color="side"]');
    setLyricColors(
      nowEl ? nowEl.value.toLowerCase() : '',
      sideEl ? sideEl.value.toLowerCase() : ''
    );
  });

  document.addEventListener('click', async (e) => {
    // 导航 / 「完成」
    const viewBtn = e.target.closest('[data-view]');
    if (viewBtn) return setView(viewBtn.dataset.view);

    // 游戏性能：运行模式切换 / 实时指标选入组件预览
    const modeBtn = e.target.closest('[data-perf-mode]');
    if (modeBtn) return setPerfMode(modeBtn.dataset.perfMode);
    // 温度开关挂在指标卡片里，但它不是「选中」：先拦它，别让卡片把点击吃掉
    const tempBtn = e.target.closest('[data-perf-temp]');
    if (tempBtn) return togglePerfTemp(tempBtn.dataset.perfTemp);
    const pickEl = e.target.closest('[data-perf-pick]');
    if (pickEl) return togglePerfPick(pickEl.dataset.perfPick);

    // 组件库尺寸分档
    const tab = e.target.closest('[data-size-tab]');
    if (tab) {
      H.size = tab.dataset.sizeTab;
      return renderGallery();
    }

    // 材质（组件库与设置页共用）
    const mat = e.target.closest('[data-setmat]');
    if (mat) return setMaterial(mat.dataset.setmat);

    // 缩放
    const scale = e.target.closest('[data-scale]');
    if (scale) return setScale(Number(scale.dataset.scale));

    // 圆角预设。注意根节点也带 data-corners，必须限定到按钮，
    // 否则 closest 会命中根节点，把后面所有开关/动作都吞掉。
    const corner = e.target.closest('#cornerseg button[data-corners]');
    if (corner) return setCorners(corner.dataset.corners);

    // 开关
    const sw = e.target.closest('[data-switch]');
    if (sw) return toggleSwitch(sw.dataset.switch);

    // 添加组件卡片
    const card = e.target.closest('.gcard');
    if (card) return addWidget(card.dataset.kind);

    // 系统入口常用项
    const toggleEntry = e.target.closest('[data-launch-toggle]');
    if (toggleEntry) return toggleLauncherEntry(toggleEntry.dataset.launchToggle);
    const moveEntry = e.target.closest('[data-launch-move]');
    if (moveEntry) return moveLauncherEntry(moveEntry.dataset.launchId, Number(moveEntry.dataset.launchMove));

    // 具体动作
    const actEl = e.target.closest('[data-act]');
    if (!actEl) return;
    const act = actEl.dataset.act;
    const id = actEl.dataset.id;

    if (act === 'add') return setView('gallery');
    if (act === 'music-refresh') return refreshMusic();
    if (act === 'music-bind') return bindMusicSource(actEl.dataset.src || '');
    if (act === 'music-mode') return setMusicMode(actEl.dataset.mode || 'smtc');
    if (act === 'music-folder-add') return addMusicFolder();
    if (act === 'music-folder-del') return removeMusicFolder(actEl.dataset.folder || '');
    if (act === 'music-rescan') return rescanMusic();
    if (act === 'music-track') return playMusicIndex(Number(actEl.dataset.index));
    if (act === 'music-prev') return musicControl('prev');
    if (act === 'music-toggle') return musicControl('toggle');
    if (act === 'music-next') return musicControl('next');
    if (act === 'music-order') return toggleMusicOrder();
    if (act === 'lyric-dir-add') return addLyricFolder();
    if (act === 'lyric-dir-del') return removeLyricFolder(actEl.dataset.dir || '');
    if (act === 'lyric-dir-default') return setLyricSaveDir(actEl.dataset.dir || '');
    if (act === 'lyric-pick') return pickLyric(actEl.dataset.id || '');
    if (act === 'lyric-candidates-refresh') return loadLyricCandidates(true);
    if (act === 'lyric-color-reset') return setLyricColors('', '');
    if (act === 'perf-admin') return togglePerfAdmin();
    if (act === 'perf-add-desktop') return togglePerfDesktop();
    if (act === 'launcher-desktop') return toggleLauncherDesktop();
    if (act === 'weather-desktop') return toggleWeatherRegionDesktop(id);
    if (act === 'organizer-remove') {
      const org = H.cfg.organizer;
      if (!org || org.enabled === false) return;
      if (desktopComponentCount() <= 1) return toast('至少保留一个组件');
      org.enabled = false;
      send({ type: 'set-organizer', on: false });
      renderWidgets();
      renderGallery();
      renderSwitches();
      return toast('已移除桌面收纳，分组和文件都还在');
    }
    if (act === 'launcher-reset') {
      if (await saveLauncherFavorites([])) toast('已恢复默认 10 个常用项');
      return;
    }
    if (act === 'weather' || act === 'weather-add') return openWeatherDialog();
    if (act === 'weather-edit') return openWeatherDialog({ regionId: id });
    if (act === 'weather-del') return deleteWeatherRegion(id);
    if (act === 'weather-widget') return openWeatherPicker(id);
    if (act === 'weather-pick') return bindWeatherRegion(actEl.dataset.widget, id);
    if (act === 'weather-new') {
      return openWeatherDialog({
        onSaved: (newId) => bindWeatherRegion(actEl.dataset.widget, newId)
      });
    }
    if (act === 'new-group') return openGroupDialog('create');
    if (act === 'refresh-glass') {
      send({ type: 'refresh-glass' });
      return toast('正在重抓桌面底图…');
    }
    if (act === 'config-dir') return guardOpen(invoke('open_config_dir'));
    if (act === 'open-root') return guardOpen(invoke('open_root'));
    if (act === 'repo') return guardOpen(invoke('open_url', { url: `${REPO}/releases` }));
    if (act === 'size') {
      const w = H.cfg.widgets.find((x) => x.id === id);
      if (!w || w.size === actEl.dataset.size) return;
      send({ type: 'set-size', id, size: actEl.dataset.size });
      w.size = actEl.dataset.size;
      w.w = dimsOf(w.size)[0];
      w.h = dimsOf(w.size)[1];
      return renderWidgets();
    }
    if (act === 'remove') {
      const target = H.cfg.widgets.find((x) => x.id === id);
      if (target && target.visible !== false && desktopComponentCount() <= 1) {
        return toast('至少保留一个组件');
      }
      send({ type: 'remove-widget', id });
      H.cfg.widgets = H.cfg.widgets.filter((x) => x.id !== id);
      return renderWidgets();
    }
    if (act === 'rename') {
      const g = H.cfg.organizer.groups.find((x) => x.id === id);
      return openGroupDialog('rename', g);
    }
    if (act === 'up' || act === 'down') {
      return moveGroup(id, act === 'up' ? -1 : 1);
    }
    if (act === 'reveal') {
      const folder = actEl.dataset.folder;
      if (folder) guardOpen(invoke('open_path', { path: folder }));
      return;
    }
    if (act === 'del') {
      const g = H.cfg.organizer.groups.find((x) => x.id === id);
      const n = (H.viewData?.groups || []).find((x) => x.id === id)?.items?.length || 0;
      return confirmDelete(g, n);
    }
  });

  // 键盘：Esc 关弹层 / 关窗口；开关支持空格
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (H.dialog) return closeDialog();
      return hideHub();
    }
    const sw = e.target.closest?.('[data-switch]');
    if (sw && (e.key === ' ' || e.key === 'Enter')) {
      e.preventDefault();
      toggleSwitch(sw.dataset.switch);
    }
    // 焦点在温度开关上时，空格/回车交给按钮自己的 click，别再冒泡去切换选中
    const pick = e.target.closest?.('[data-perf-pick]');
    if (pick && !e.target.closest?.('[data-perf-temp]') && (e.key === ' ' || e.key === 'Enter')) {
      e.preventDefault();
      togglePerfPick(pick.dataset.perfPick);
    }
  });

  listen('hub:intent', (e) => handleIntent(e.payload));
  listen('config:changed', (e) => {
    const p = e.payload;
    if (!p) return;
    const before = cfgSig(H.cfg);
    const matBefore = H.cfg?.material;
    H.cfg = p;
    H.autostart = p.autostart ?? H.autostart;
    H.perf.admin = !!p.perf_admin;
    if (H.view === 'perf') renderPerf();
    applyMaterial();
    applyCorners();
    // 这条事件多半是「我们自己刚发出去的操作，桌面执行完又广播回来」。
    // 结构没变就只同步颜色和开关：否则每点一次开关/材质都重绘整个窗口。
    if (before === cfgSig(p)) {
      if (matBefore !== p.material) {
        renderMaterialRows();
        syncGalleryMaterial();
      }
      renderCorners();
      renderSwitches();
      return;
    }
    renderAll();
  });
  // 后端命令改完分组/文件后会推 desktop:changed 给桌面窗口；控制中心自己再拉一次
  listen('desktop:changed', () => refreshDesktop());
  // 游戏性能页复用桌面层的 1s 采样广播；没有真实数据的指标显示 N/A。
  listen('metrics', (e) => {
    H.perf.metrics = e.payload || null;
    if (H.view === 'perf') renderPerf();
  });
  // 音乐：播放状态一拍一次。停在音乐页时顺手把「当前播放」刷一下；
  // 列表里没有正在放的那一家（刚打开播放器）就重拉一次，最多 3 秒一次。
  listen('music', (e) => {
    const prevKey = lyricSongKey(H.music);
    H.music = e.payload || null;
    if (H.view !== 'music') return;
    renderMusicNow();
    if (lyricSongKey(H.music) !== prevKey) loadLyricCandidates();
    const sessions = Array.isArray(H.musicSessions) ? H.musicSessions : [];
    const missing = !!H.music?.source && !sessions.some((s) => s.id === H.music.source);
    // 本地模式下「会话列表里没有正在放的这一家」是必然的，别为此一直重拉
    if (!musicLocalMode() && (!sessions.length || missing) && Date.now() - musicPollAt > 3000) {
      musicPollAt = Date.now();
      loadMusicPage();
    }
  });
  // 本地曲库：扫描开始/结束各推一次；列表跟着换，正在播的曲目高亮也跟着重算
  listen('music:library', (e) => {
    const p = e.payload || {};
    H.musicLibrary = {
      tracks: Array.isArray(p.tracks) ? p.tracks : H.musicLibrary.tracks,
      scanning: !!p.scanning,
      error: p.error || '',
      note: p.note || '',
      locked: Number(p.locked) || 0
    };
    if (H.view === 'music') renderMusic();
  });
  // 后台搜完候选后补推：只在音乐页、且还是当前这首歌时刷新列表
  listen('music:lyric-candidates', (e) => {
    const p = e.payload || {};
    const key = lyricSongKey(H.music);
    if (!key || p.id !== key) return;
    H.lyricCandidateKey = key;
    H.lyricCandidates = Array.isArray(p.candidates) ? p.candidates : [];
    H.lyricRefreshing = false;
    if (H.view === 'music') renderLyricCandidates();
  });
  // 启动后 10 秒的后台检查：桌面层收它弹 toast，这边收它把关于页的更新卡片点亮，
  // 否则用户顺着 toast 打开关于页，看到的还是初始占位文案。
  listen('update:available', (e) => {
    const u = e.payload;
    if (!u?.has_update) return;
    H.update = u;
    renderUpdate(u);
  });

  // 窗口隐藏时 WebView2 会挂起，上面那条事件可能根本没收着；窗口重新拿到焦点时
  // 若还停在关于页且没查过，就补一次（后端有 30s 冷却，不会连着打 GitHub）。
  window.addEventListener('focus', () => {
    if (H.view === 'about' && !H.update) checkUpdate(true);
  });
}

function hideHub() {
  invoke('hide_hub').catch(() => {});
}

function send(action) {
  invoke('hub_action', { action }).catch((err) => toast(`操作失败：${err?.message || err}`));
}

function guardOpen(p) {
  return Promise.resolve(p).catch((err) => toast(`打开失败：${err?.message || err}`));
}

async function refreshDesktop() {
  try {
    H.viewData = await invoke('desktop_view');
  } catch (e) {
    console.warn('[hub] 读取桌面失败', e);
    H.viewData = null;
  }
  renderGroups();
  renderSide();
}

/* ============================ 动作 ============================ */

function addWidget(kind) {
  // 「其它」分类里的两项不是普通组件：桌面收纳是面板开关，游戏性能宽度随指标数变化
  if (kind === 'organizer') {
    if (!H.cfg.organizer) return;
    if (H.cfg.organizer.enabled === false) {
      H.cfg.organizer.enabled = true;
      send({ type: 'set-organizer', on: true });
      renderWidgets();
      renderGallery();
      renderSwitches();
      return toast('已添加「桌面收纳」');
    }
    return toast('「桌面收纳」已在桌面');
  }
  if (kind === 'perf') {
    const w = perfWidget();
    if (w) {
      if (w.visible === false) {
        w.visible = true;
        send({ type: 'set-widget-visible', id: w.id, visible: true });
        renderWidgets();
        renderGallery();
        renderPerf();
        renderSwitches();
        return toast('已把「游戏性能」添加到桌面');
      }
      return toast('「游戏性能」已在桌面');
    }
    const metrics = perfWidgetMetrics();
    const temps = H.perf.temps.filter((k) => metrics.includes(k));
    const [pw, ph] = perfDims(metrics.length);
    H.cfg.widgets = H.cfg.widgets || [];
    H.cfg.widgets.push({
      id: 'perf',
      kind: 'perf',
      x: 0,
      y: 0,
      size: 'm',
      w: pw,
      h: ph,
      material: '',
      metrics: metrics.slice(),
      perf_temps: temps.slice(),
      weather_region: '',
      visible: true
    });
    send({ type: 'add-widget', id: 'perf', kind: 'perf', size: 'm', anchor: 'top-center', metrics, temps });
    renderWidgets();
    renderGallery();
    renderPerf();
    renderSwitches();
    return toast('已把「游戏性能」添加到桌面');
  }
  send({ type: 'add-widget', kind, size: H.size, material: '' });
  const def = REGISTRY[kind];
  toast(def?.fixed ? `已添加「${def.name}」` : `已添加「${def?.name || kind}」${SIZE_LABEL[H.size]}号`);
  renderGallery();
}

function setMaterial(mat) {
  if (!MATERIAL_KEYS.includes(mat) || mat === H.cfg.material) return;
  H.cfg.material = mat;
  // 换材质只是换一组 CSS 变量。整窗重绘（所有页面 + 21 张预览卡 + 分组列表）
  // 除了让点击迟滞一下没有别的收益，这里只刷材质行自己的选中态。
  applyMaterial();
  renderMaterialRows();
  syncGalleryMaterial();
  send({ type: 'set-material', material: mat });
}

function setScale(v) {
  if (Math.abs((H.cfg.scale || 0) - v) < 0.001) return;
  H.cfg.scale = v;
  renderSettings();
  renderWidgets();
  send({ type: 'set-scale', scale: v });
}

function setCorners(key) {
  if (!CORNER_KEYS.includes(key) || key === H.cfg.corners) return;
  H.cfg.corners = key;
  applyCorners();
  renderCorners();
  invoke('set_corners', { corners: key })
    .then(() => toast(`圆角已切换为「${CORNER_NAME[key]}」`))
    .catch((e) => toast(`圆角设置失败：${e?.message || e}`));
}

async function toggleSwitch(key) {
  if (key === 'autostart') {
    const want = !H.autostart;
    try {
      const real = await invoke('set_autostart', { on: want });
      H.autostart = !!real;
      H.cfg.autostart = !!real;
      renderSwitches();
      toast(real ? '已开启开机自启' : '已关闭开机自启');
    } catch (e) {
      toast(`开机自启设置失败：${e?.message || e}`);
    }
    return;
  }
  if (key === 'auto_update') {
    const want = H.cfg.auto_update === false;
    try {
      await invoke('set_auto_update', { on: want });
      H.cfg.auto_update = want;
      renderSwitches();
      toast(want ? '已开启自动检查更新' : '已关闭自动检查更新');
    } catch (e) {
      toast(`设置失败：${e?.message || e}`);
    }
    return;
  }
  if (key === 'show_labels') {
    H.cfg.show_labels = H.cfg.show_labels === false;
    renderWidgets();
    renderSwitches();
    send({ type: 'set-labels', on: H.cfg.show_labels });
    return;
  }
  if (key === 'show_seconds') {
    H.cfg.show_seconds = H.cfg.show_seconds === false;
    renderWidgets();
    renderSwitches();
    send({ type: 'set-seconds', on: H.cfg.show_seconds });
    return;
  }
  // 音乐卡的显示开关：没有卡就建一张（可从「隐藏」状态开始），有卡就只改 visible
  if (key === 'music_desktop') {
    const w = (H.cfg.widgets || []).find((x) => x.kind === 'music');
    const want = !(w && w.visible !== false);
    if (w) {
      w.visible = want;
      send({ type: 'set-widget-visible', id: w.id, visible: want });
    } else {
      H.cfg.widgets.push({
        id: `music-${Date.now().toString(36)}`,
        kind: 'music',
        x: 186,
        y: 600,
        size: 'm',
        w: 210,
        h: 102,
        material: '',
        metrics: [],
        perf_temps: [],
        weather_region: '',
        visible: want
      });
      send({ type: 'add-widget', kind: 'music', size: 'm', hidden: !want });
    }
    renderSwitches();
    renderMusic();
    toast(want ? '桌面已显示音乐控制' : '桌面音乐控制已隐藏，设置都还在');
    return;
  }
  // 桌面收纳面板的显示开关：只影响面板显不显示，分组与磁盘文件都不动
  if (key === 'organizer') {
    if (!H.cfg.organizer) return;
    const want = H.cfg.organizer.enabled === false;
    // 面板也计入桌面组件：关掉它相当于移除，桌面只剩它时必须拦住
    if (!want && desktopComponentCount() <= 1) {
      renderSwitches();
      return toast('至少保留一个组件');
    }
    H.cfg.organizer.enabled = want;
    renderSwitches();
    send({ type: 'set-organizer', on: want });
    toast(want ? '桌面已显示收纳面板' : '桌面收纳已移除，分组和文件都还在');
  }
}

async function moveGroup(id, delta) {
  try {
    await invoke('move_group', { id, delta });
  } catch (e) {
    toast(`调整顺序失败：${e?.message || e}`);
  }
}

/* ============================ 弹层 ============================ */

/**
 * 通用弹层。onOk 返回 false 表示「不关闭」（表单校验失败时用）。
 */
function openDialog(opts) {
  // 换弹窗 ≠ 关弹窗：拆掉旧的那个时不能让它把窗口一起收起来。
  // 走 closeDialog() 会在紧凑模式下调 hide_hub，于是从「天气地区」点开
  // 「新建分组」时整个窗口直接消失，看起来就是闪退。
  H.dialog?.close(null, false);
  const layer = $('#dialog');
  layer.hidden = false;
  layer.innerHTML = `<div class="dlg" role="dialog" aria-modal="true" aria-label="${esc(opts.title)}">
      <div class="dlg-head">
        <div>
          <h3>${esc(opts.title)}</h3>
          ${opts.desc ? `<p>${esc(opts.desc)}</p>` : ''}
        </div>
        <button class="dlg-x" data-x title="关闭 (Esc)" aria-label="关闭">
          <svg viewBox="0 0 12 12" width="11" height="11" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M3 3l6 6M9 3l-6 6"/></svg>
        </button>
      </div>
      <div class="dlg-body">${opts.body || ''}</div>
      ${opts.inlineActions
        ? ''
        : `<div class="dlg-foot">
        <button class="btn" data-cancel>取消</button>
        ${opts.okText ? `<button class="btn primary ${opts.danger ? 'dlg-danger' : ''}" data-ok>${esc(opts.okText)}</button>` : ''}
      </div>`}
    </div>`;

  const box = layer.querySelector('.dlg');

  const close = (v, hideWindow = true) => {
    layer.hidden = true;
    layer.innerHTML = '';
    layer.onmousedown = null;
    H.dialog = null;
    opts.onClose?.(v);
  };
  H.dialog = { close };

  layer.onmousedown = (e) => {
    if (e.target === layer) close(null);
  };
  box.querySelector('[data-x]').onclick = () => close(null);
  box.querySelector('[data-cancel]').onclick = () => close(null);
  box.querySelector('[data-ok]')?.addEventListener('click', async () => {
    const ok = await opts.onOk?.(box, close);
    if (ok !== false) close(ok ?? true);
  });

  // 单行输入里回车 = 确定；搜索框自己处理回车（stopPropagation）
  box.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && e.target.tagName === 'INPUT') {
      e.preventDefault();
      box.querySelector('[data-ok]')?.click();
    }
  });

  requestAnimationFrame(() => {
    const input = box.querySelector('input');
    if (input) {
      input.focus();
      input.select();
    }
  });

  return { close };
}

function closeDialog() {
  H.dialog?.close(null);
}

/**
 * 搜索并保存一个地区。传 `regionId` 是改已有地区，否则新增。
 * `onSaved(newId)` 给「给某张天气卡新建地区」用：建完直接绑过去。
 */
function openWeatherDialog(opts = {}) {
  const { regionId = '', onSaved = null } = opts;
  const editing = weatherRegions().find((r) => r.id === regionId);
  const cur = editing || {};
  openDialog({
    title: editing ? '修改天气地区' : '添加天气地区',
    desc: '支持省 / 市 / 区县，如「西湖区」。回车搜索，选中即生效。',
    body: `
      <div class="dlg-row">
        <input class="dlg-input" id="place-q" placeholder="输入地名" value="${esc(cur.city || '')}" />
        <button class="btn primary" data-search>搜索</button>
      </div>
      <div class="dlg-list" id="place-list"><div class="dlg-tip">搜索后从列表里选一个地区。</div></div>`,
    okText: '',
    onOk: null
  });

  const box = H.dialog;
  const layerBox = $('#dialog .dlg');
  const input = layerBox.querySelector('#place-q');
  const list = layerBox.querySelector('#place-list');
  const searchBtn = layerBox.querySelector('[data-search]');

  const search = async () => {
    const q = input.value.trim();
    if (!q) return;
    list.innerHTML = `<div class="dlg-tip">搜索中…</div>`;
    let rows = [];
    try {
      rows = await invoke('geo_search', { q });
    } catch (err) {
      list.innerHTML = `<div class="dlg-tip">搜索失败：${esc(String(err?.message || err))}</div>`;
      return;
    }
    if (!rows.length) {
      list.innerHTML = `<div class="dlg-tip">没找到「${esc(q)}」。试试只留区县名，如「西湖区」。</div>`;
      return;
    }
    list.innerHTML = rows
      .map(
        (p, i) => `<button class="place-item" data-i="${i}">
          <b>${esc(p.name)}</b><span>${esc(p.label)}</span>
        </button>`
      )
      .join('');
    list.querySelectorAll('.place-item').forEach((btn) => {
      btn.onclick = async () => {
        const p = rows[Number(btn.dataset.i)];
        box.close(null);
        try {
          if (editing) {
            await invoke('update_weather_region', {
              id: editing.id,
              label: p.label,
              name: p.name,
              lat: p.lat,
              lon: p.lon
            });
            toast(`天气地区已改为「${p.name}」`);
          } else {
            const newId = await invoke('add_weather_region', {
              label: p.label,
              name: p.name,
              lat: p.lat,
              lon: p.lon
            });
            onSaved?.(newId);
            toast(`已添加地区「${p.name}」`);
          }
        } catch (err) {
          toast(`设置失败：${err?.message || err}`);
        }
      };
    });
  };

  searchBtn.onclick = search;
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      e.stopPropagation();
      search();
    }
  });
}

/** 给某张天气卡挑地区；也能现场新建一个再绑过去。 */
function openWeatherPicker(widgetId) {
  const widget = (H.cfg.widgets || []).find((x) => x.id === widgetId);
  if (!widget) return;
  const cur = weatherRegionOf(widget);
  const regions = weatherRegions();
  openDialog({
    title: '选择天气地区',
    desc: '这张天气卡单独用一个地区；加新地区后会自动绑过来。',
    body: `<div class="dlg-list" id="region-list">${regions
      .map(
        (r) => `<button class="place-item" data-act="weather-pick" data-widget="${esc(widgetId)}" data-id="${esc(
          r.id
        )}">
          <b>${esc(weatherRegionName(r))}${cur?.id === r.id ? ' · 当前' : ''}</b><span>${esc(r.admin || '')}</span>
        </button>`
      )
      .join('')}
      <button class="place-item" data-act="weather-new" data-widget="${esc(widgetId)}">
        <b>＋ 添加地区</b><span>搜索城市或区县</span>
      </button>
      </div>`,
    okText: ''
  });
}

async function bindWeatherRegion(widgetId, regionId) {
  if (!widgetId || !regionId) return;
  H.dialog?.close(null);
  try {
    await invoke('set_widget_weather_region', { id: widgetId, region: regionId });
    toast('已切换这张天气卡的地区');
  } catch (e) {
    toast(`切换失败：${e?.message || e}`);
  }
}

async function deleteWeatherRegion(regionId) {
  if (weatherRegions().length <= 1) return toast('至少保留一个地区');
  try {
    await invoke('remove_weather_region', { id: regionId });
    toast('已删除该地区，绑定的天气卡回到第一个地区');
  } catch (e) {
    toast(`删除失败：${e?.message || e}`);
  }
}

function openGroupDialog(mode, g) {
  const rename = mode === 'rename';
  openDialog({
    title: rename ? '重命名分组' : '新建分组',
    desc: rename ? '改的是磁盘上的文件夹名，里面的文件会一起跟着改。' : '分组名就是文件夹名，之后也能再改。',
    body: `
      <div class="dlg-row grp-row">
        <input class="dlg-input" id="grp-name" placeholder="例如：设计素材" value="${esc(g?.name || '')}" maxlength="40" />
        <button class="btn" data-cancel>取消</button>
        <button class="btn primary" data-ok>${rename ? '保存' : '创建'}</button>
      </div>
      <div class="dlg-err" id="grp-err" hidden></div>`,
    // 按钮跟输入框同一行，不再另起一行页脚
    inlineActions: true,
    onOk: async (box) => {
      const input = box.querySelector('#grp-name');
      const err = box.querySelector('#grp-err');
      const name = input.value.trim();
      if (!name) {
        err.hidden = false;
        err.textContent = '分组名不能为空';
        input.focus();
        return false;
      }
      try {
        if (rename) {
          await invoke('rename_group', { id: g.id, name });
          toast(`已改名为「${name}」`);
        } else {
          await invoke('create_group', { name });
          toast(`已新建分组「${name}」`);
        }
        refreshDesktop();
        return true;
      } catch (e) {
        err.hidden = false;
        err.textContent = String(e?.message || e);
        return false;
      }
    }
  });
}

function confirmDelete(g, n) {
  if (!g) return;
  openDialog({
    title: '删除分组',
    desc: '分组里的项目会先移回桌面，不会删除任何文件。',
    body: `<div class="dlg-tip">「${esc(g.name)}」里的 ${n} 项会移回桌面，然后删除这个分组。</div>`,
    okText: '删除并移回桌面',
    danger: true,
    onOk: async () => {
      try {
        const moved = await invoke('delete_group', { id: g.id });
        toast(moved ? `已移出 ${moved} 项并删除分组` : '分组已删除');
        refreshDesktop();
        return true;
      } catch (e) {
        toast(`删除失败：${e?.message || e}`);
        return false;
      }
    }
  });
}

/* ============================ 关于 / 更新 ============================ */

const REPO = 'https://github.com/fsdymy1024/fy-desktop';

function plain(md) {
  return String(md || '')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, '')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/[*_`>#]+/g, '')
    .replace(/\r/g, '')
    .trim()
    .slice(0, 600);
}

function sizeText(n) {
  if (!n) return '';
  return n > 1024 * 1024 ? `${(n / 1024 / 1024).toFixed(2)} MB` : `${Math.round(n / 1024)} KB`;
}

/**
 * 把一次检查结果画进关于页的更新卡片。
 *
 * 结果有三个来源：手动点「检查更新」、启动 10 秒后的后台检查（`update:available`）、
 * 以及切到关于页时的补取。三条路都走这里，卡片才会和桌面上那条 toast 说同一件事。
 */
function renderUpdate(u) {
  const btn = $('#btn-check');
  const title = $('#upd-title');
  const note = $('#upd-note');
  if (!btn || !title || !note) return;

  if (!u) {
    title.textContent = '检查更新';
    note.textContent = '启动时会自动检查（可在下面关掉）';
    btn.textContent = '检查更新';
    return;
  }
  if (u.error) {
    title.textContent = '检查失败';
    note.textContent = u.error;
    btn.textContent = '重新检查';
    return;
  }
  if (!u.has_update) {
    title.textContent = `已是最新版本 v${u.latest || H.version}`;
    note.textContent = u.published ? `发布于 ${u.published}` : '更新源里没有更新的版本';
    btn.textContent = '重新检查';
    return;
  }
  title.textContent = `发现新版本 v${u.latest}${u.published ? ` · ${u.published}` : ''}`;
  note.textContent = plain(u.notes) || '可以下载并安装。';
  btn.textContent = u.asset ? `下载并安装${u.size ? ` · ${sizeText(u.size)}` : ''}` : '打开发布页';
}

async function checkUpdate(quiet = false) {
  const btn = $('#btn-check');
  btn.disabled = true;
  // quiet：进入关于页时的补取不算用户动作，就不把卡片先清成「正在连接…」再跳回来
  if (!quiet) {
    btn.textContent = '检查中…';
    $('#upd-title').textContent = '正在连接 GitHub…';
    $('#upd-note').textContent = '';
  }
  try {
    H.update = await invoke('check_update');
  } catch (e) {
    H.update = { error: String(e?.message || e) };
  } finally {
    btn.disabled = false;
  }
  renderUpdate(H.update);
}

async function installUpdate() {
  const u = H.update;
  if (!u) return;
  if (!u.asset) {
    guardOpen(invoke('open_url', { url: u.page || `${REPO}/releases` }));
    return;
  }
  const btn = $('#btn-check');
  btn.disabled = true;
  $('#upd-title').textContent = `正在下载 v${u.latest}`;
  $('#upd-note').innerHTML = '';

  const un = await listen('update:download', ({ payload }) => {
    const p = payload || {};
    const pct = p.total ? Math.min(100, Math.round((p.downloaded / p.total) * 100)) : 0;
    const right = p.total
      ? `${pct}% · ${sizeText(p.downloaded)} / ${sizeText(p.total)}`
      : sizeText(p.downloaded);
    $('#upd-note').innerHTML = `<i class="dl-bar"><b style="width:${p.done ? 100 : pct}%"></b></i><span class="dl-note">${right}</span>`;
  }).catch(() => null);

  try {
    const path = await invoke('download_update', { asset: u.asset, version: u.latest });
    $('#upd-title').textContent = '下载完成，正在启动安装程序';
    $('#upd-note').textContent = '程序会自动退出，装完再打开即可。';
    await invoke('install_update', { path });
  } catch (e) {
    $('#upd-title').textContent = '更新失败';
    $('#upd-note').textContent = String(e?.message || e);
    btn.disabled = false;
  } finally {
    un?.();
  }
}

/* ============================ 意图 / 提示 ============================ */

function handleIntent(it) {
  if (!it || typeof it !== 'object') return;
  const d = it.dialog;
  if (it.view) setView(it.view);
  if (!d || typeof d !== 'object') return;
  // 带 compact 的意图由后端转给独立弹窗窗口；这里只处理控制中心自己的弹层
  if (d.compact) return;
  if (d.type === 'weather') openWeatherDialog();
  else if (d.type === 'groupCreate') openGroupDialog('create');
  else if (d.type === 'groupRename') {
    const g = H.cfg.organizer?.groups?.find((x) => x.id === d.id) || { id: d.id, name: d.name || '' };
    openGroupDialog('rename', g);
  }
}

let toastTimer = 0;
function toast(msg) {
  const el = $('#toast');
  el.textContent = String(msg);
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    el.hidden = true;
  }, 2400);
}

/* ============================ 入口 ============================ */

boot().catch((err) => {
  console.error('[hub] 启动失败', err);
  invoke('hub_log', { msg: `boot failed: ${err?.message || err}` }).catch(() => {});
  document.body.innerHTML = `<div class="noscript">控制中心启动失败：${esc(err?.message || err)}<br>可关闭窗口后从托盘重新打开。</div>`;
});
