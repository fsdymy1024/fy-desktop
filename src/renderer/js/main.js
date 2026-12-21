/**
 * 主流程：启动 → 布局 → 渲染组件 → 玻璃底图 → 事件订阅 → 交互。
 *
 * 坐标系只有一套：设计像素。屏幕实际像素 = 设计像素 × scale，
 * 所以后端报上来的热区要乘 devicePixelRatio，拖拽位移要除以 scale。
 */

import { invoke, invokeRetry, listen, emitTo } from './bridge.js';
import { REGISTRY, setShowSeconds, SIZE_LABEL, dimsOf, perfDims, GAP, MW, S as CARD_S, launcherSvg } from './widgets.js';
import { renderOrganizer, groupAtPoint, resetLoose, clearIconCache, paintOrganizerClock, paintOrganizerNet } from './organizer.js';
import { clamp } from './util.js';

const $ = (s, r = document) => r.querySelector(s);
const dpr = () => window.devicePixelRatio || 1;

// 兜底屏（fallback.js）靠这个标记区分「模块真的没加载起来」和「只是慢」：
// 只要执行到了这里，后面的耗时都不算加载失败，兜底不许再动 DOM。
// 必须放在模块体最前面——import 先执行，import 失败时这行不会跑，正好就是兜底该管的情况。
window.__fyBootStarted = true;

const S = {
  cfg: null,
  design: { w: 1920, h: 1080 },
  scale: 1,
  view: null,
  edit: false,
  force: false,
  mounted: new Map(),
  /// 地区 id → 最近一次天气数据。多张天气卡可以各自显示不同地区
  wx: new Map(),
  version: '',
  shotMode: false,
  /// 分组配色由后端下发（boot.palette），前端不再自己写一份
  palette: [],
  /// 系统入口清单同样由后端下发，卡片与控制中心共用
  launcherEntries: [],
  /// 最近一帧音乐状态（后端 music 事件 / 启动时 music_snapshot）
  music: null,
  /// 内置播放器的曲库（music_library / music:library 事件），播放列表浮层用
  musicLibrary: []
};

/* 吸附网格。网格粒度 = 最小缝隙 GAP = 6（widgets.js 导出，和尺寸同源）：
 * 三档尺寸（102 / 210 / 126）全是它的整数倍，邻卡之间也固定留 GAP，
 * 所以无论拖动吸附还是自动补位，卡片缝隙都只可能是 6 或它的整数倍。 */
const GRID = GAP;
const SNAP_TOL = 6;

/** 收纳面板宽度 = 两张中号组件并排 + 一条最小缝隙（2 × 210 + 6 = 426）。
 *  和 config.rs 的 ORG_W 是同一套推导：面板边缘才能和卡片边缘落在同一条线上。
 *  这里只用来卡住右下角把手的横向拖拽上限。 */
const ORG_W = 2 * MW + GAP;

/** 点一下就打开 Windows 自带的对应界面。没列出的组件点了不做事。
 *  值是后端 open_system 的白名单键，前端不拼命令行。 */
const SYSTEM_TARGETS = {
  system: 'taskmgr',
  network: 'network',
  clock: 'clock',
  digital: 'clock'
};
const SYSTEM_TARGET_LABEL = {
  taskmgr: '任务管理器',
  network: '网络和 Internet 设置',
  clock: '时钟'
};

// 拖动卡片后浏览器仍可能补一个 click；记下刚被拖过的卡片，别让它误开系统界面。
let suppressClick = { el: null, until: 0 };

/* ============================ 启动 ============================ */

// 截图模式下把未捕获异常记下来，随 dump 一起落盘
window.addEventListener('error', (e) => {
  S.err = `${e.message} @${e.filename}:${e.lineno}`;
});
window.addEventListener('unhandledrejection', (e) => {
  S.err = `reject: ${e.reason?.message || e.reason}`;
});

async function boot() {
  // 页面可能比后端 setup() 里的 manage() 先到，这类失败重试即可（见 bridge.js）
  const b = await invokeRetry('boot');
  S.uitest = b.uitest || '';
  S.cfg = b.config;
  S.design = { w: b.design[0], h: b.design[1] };
  S.scale = b.scale || 1;
  S.version = b.version || '';
  S.shotMode = !!b.shot;
  S.palette = Array.isArray(b.palette) ? b.palette : [];
  S.launcherEntries = Array.isArray(b.launcher_entries) ? b.launcher_entries : [];

  layoutStage();
  applyMaterial();
  applyLyricColors();
  applyCorners();
  setShowSeconds(S.cfg.show_seconds !== false);

  normalizeSizes();
  renderWidgets();

  // 窗口显示必须早于任何耗时/易失败的 IO。
  // 之前 refreshDesktop（扫桌面 + 提图标）排在前面，开机自启时这一步最慢，
  // 一旦抛异常窗口就永远保持隐藏——用户看到的是「桌面上什么都没有」，
  // 而且没有任何提示能说明是渲染层没起来。
  // 诊断：区分「正常首帧」与「页面被重建」。
  // sessionStorage 在重载后仍然存在，计数 > 1 就说明浏览器把页面从头跑了一遍。
  let boots = 1;
  try {
    boots = (Number(sessionStorage.getItem('fy:boots')) || 0) + 1;
    sessionStorage.setItem('fy:boots', String(boots));
  } catch {
    // 存储不可用时不影响启动，只是拿不到计数
  }
  const navEntry = performance.getEntriesByType('navigation')[0];
  invoke('ui_ready', { nav: navEntry ? navEntry.type : '?', boots });

  document.body.dataset.ready = '1';
  // 兜底屏可能已经抢先盖了一层（模块加载慢、但它其实没坏）：画完就撤掉，
  // 否则用户会看到正常组件上压着一块「没有启动」的提示。
  document.getElementById('fy-fallback')?.remove();

  bindGlobalEvents();

  // 桌面内容与玻璃底图都不阻断主流程：两者失败，组件照样可用。
  refreshDesktop().catch((e) => console.warn('[desk] 首屏加载失败', e));
  if (!S.shotMode) loadGlass();

  // 音乐卡挂载时后端可能还没推过任何一帧：主动取一次缓存，别空着等
  syncMusic();

  // 截图 / 自检的调试分支统一收进 debug.js，只在需要时动态加载：
  // 正常运行时这些代码既不会执行也不会被解析，main.js 只留业务流程。
  if (S.shotMode || S.uitest) loadDebug();
}

/** 动态加载调试探针（FY_SHOT / FY_UI）。失败只影响自检，不影响正常使用。 */
function loadDebug() {
  import('./debug.js')
    .then((m) => {
      const api = m.installDebug(S, {
        pickPlace,
        setEdit,
        openGal,
        openAboutPanel,
        promptInput,
        loadGlass
      });
      // 落盘能力由 debug.js 回传
      dumpHook = api?.dump || null;
    })
    .catch((e) => console.warn('[fy] 调试探针加载失败', e));
}

function layoutStage() {
  const stage = $('#stage');
  stage.style.width = `${S.design.w}px`;
  stage.style.height = `${S.design.h}px`;
  stage.style.transform = `scale(${S.scale})`;
  document.documentElement.style.setProperty('--shot-w', `${S.design.w}px`);
  document.documentElement.style.setProperty('--shot-h', `${S.design.h}px`);
}

function applyMaterial() {
  document.body.dataset.material = S.cfg.material || 'glass';
  document.body.dataset.labels = S.cfg.show_labels === false ? '0' : '1';
}

/** 歌词配色：没自定义就清掉变量，CSS 自动回落各材质的 --ink / --ink3。 */
function applyLyricColors() {
  const root = document.documentElement.style;
  const valid = (v) => (/^#[0-9a-f]{6}$/i.test(v || '') ? v.toLowerCase() : '');
  const now = valid(S.cfg?.lyric_now);
  const side = valid(S.cfg?.lyric_side);
  if (now) root.setProperty('--mc-lyric-now', now);
  else root.removeProperty('--mc-lyric-now');
  if (side) root.setProperty('--mc-lyric-side', side);
  else root.removeProperty('--mc-lyric-side');
}

/** 圆角预设由根节点 data-corners 驱动，两个窗口的 CSS 变量同源。 */
function applyCorners() {
  const key = ['square', 'small', 'classic', 'soft', 'continuous'].includes(S.cfg?.corners)
    ? S.cfg.corners
    : 'continuous';
  document.documentElement.dataset.corners = key;
}

/** 卡片的 data-material 是渲染时写死的，只改 body 不会动它。
 *  改全局材质时必须逐张刷新，不然「所有元素一起变」就漏掉了桌面组件。 */
function syncCardMaterials() {
  const byId = new Map((S.cfg.widgets || []).map((w) => [w.id, w]));
  document.querySelectorAll('#stage .card').forEach((el) => {
    const w = byId.get(el.dataset.id);
    el.dataset.material = w?.material || S.cfg.material || 'glass';
  });
}

/** 用户改材质 = 全局统一应用。
 *  四类一起走：桌面所有组件、组件库窗口、关于页、天气地区弹窗。
 *  浮层靠 body[data-material] 的 --pop-* 变量自动跟随；组件库自己另有一套
 *  --gal-*（按 .gal[data-mat]），要显式同步选中态；卡片靠 syncCardMaterials。
 *  单卡右键换的材质被这次全局操作覆盖掉，这是「所有元素一起改」的语义；
 *  之后仍可右键某张卡再单独换。 */
function setGlobalMaterial(mat) {
  if (!['glass', 'dusk', 'solid', 'spectrum'].includes(mat)) return;
  S.cfg.material = mat;
  for (const w of S.cfg.widgets || []) w.material = '';
  applyMaterial();
  syncCardMaterials();
  const pop = $('#launcher-pop');
  if (pop && !pop.hidden) pop.dataset.material = mat;
  save();
  // 只切材质不是换壁纸：底图还在就直接用，不必再整屏抓一次
  ensureGlass();
}

/* ============================ 组件 ============================ */

/** 允许的尺寸档位。日历/备忘录塞不下正方形，只给中/大 */
const sizesOf = (kind) => REGISTRY[kind]?.sizes || ['m'];

/** 关掉桌面展示只改 visible，不删配置：指标和坐标都要留住。 */
const isShown = (w) => !!w && w.visible !== false;

const isOrgShown = () => !!S.cfg?.organizer && S.cfg.organizer.enabled !== false;

/** 桌面可见组件数：可见卡片 + 收纳面板（面板也计入一个组件，最后一个不可移除）。 */
function desktopComponentCount() {
  return S.cfg.widgets.filter(isShown).length + (isOrgShown() ? 1 : 0);
}

/** 两个矩形是否冲突：按统一的 GAP 缝隙判定，不允许重叠也不允许贴得比 GAP 更近。 */
const rectsClash = (a, b) =>
  a.x < b.x + b.w + GAP && a.x + a.w + GAP > b.x && a.y < b.y + b.h + GAP && a.y + a.h + GAP > b.y;

/** 收纳面板当前占位（设计像素）。高度取实际渲染高度；未渲染时退回到可用高度，宁可保守。 */
function orgBox() {
  const o = S.cfg?.organizer;
  if (!o || o.enabled === false) return null;
  const el = $('#organizer');
  const h = el && !el.hidden && el.offsetHeight ? el.offsetHeight : Math.max(ORG_MIN_H, panelBottomLimit() - o.y);
  return { id: '__org', x: o.x, y: o.y, w: ORG_W, h };
}

/** 当前桌面上除 exclude 之外所有占位（可见卡片 + 收纳面板）。 */
function obstacleBoxes(exclude = null) {
  const boxes = [];
  const org = orgBox();
  if (org && exclude !== '__org') boxes.push(org);
  for (const w of S.cfg.widgets) {
    if (!isShown(w) || w.id === exclude) continue;
    boxes.push({ id: w.id, x: w.x, y: w.y, w: w.w, h: w.h });
  }
  return boxes;
}

function collidesWithAny(box, exclude = null) {
  const rect = { x: box.x, y: box.y, w: box.w, h: box.h };
  return obstacleBoxes(exclude).some((b) => rectsClash(rect, b));
}

/** 在 6px 网格上找离 (preferX, preferY) 最近的空位；limit 可选，默认不越过屏幕底部。 */
function findNearestFreeSpot(box, preferX, preferY, exclude = null, limit = Infinity) {
  const bottom = Math.min(S.design.h, limit);
  const maxX = Math.max(0, Math.floor((S.design.w - box.w) / GRID) * GRID);
  const maxY = Math.max(0, Math.floor((bottom - box.h) / GRID) * GRID);
  let best = null;
  let bestD = Infinity;
  for (let y = 0; y <= maxY; y += GRID) {
    for (let x = 0; x <= maxX; x += GRID) {
      const d = Math.abs(x - preferX) + Math.abs(y - preferY);
      if (d >= bestD) continue;
      if (collidesWithAny({ ...box, x, y }, exclude)) continue;
      bestD = d;
      best = { x, y };
    }
  }
  return best;
}

/** 某个卡片的位置/尺寸变化后若与别的组件冲突，就近挪到空位。 */
function ensureWidgetFree(w) {
  if (!isShown(w) || !collidesWithAny(w, w.id)) return false;
  const spot = findNearestFreeSpot(w, w.x, w.y, w.id);
  if (!spot) return false;
  w.x = spot.x;
  w.y = spot.y;
  return true;
}

/** 收纳面板展开/显示后若与卡片冲突，把面板就近挪到不冲突的位置。 */
function resolvePanelOverlap() {
  const o = S.cfg?.organizer;
  if (!o || o.enabled === false) return false;
  const el = $('#organizer');
  const h = el && !el.hidden && el.offsetHeight ? el.offsetHeight : orgBox()?.h || ORG_MIN_H;
  const box = { id: '__org', x: o.x, y: o.y, w: ORG_W, h };
  if (!collidesWithAny(box, '__org')) return false;
  const spot = findNearestFreeSpot(box, o.x, o.y, '__org', panelBottomLimit());
  if (!spot) return false;
  o.x = spot.x;
  o.y = spot.y;
  return true;
}

/** 实际尺寸：固定尺寸的组件（音乐卡）不看档位，perf 跟指标数走，其余跟档位走。
 *  后端 normalize 用的是同一套算法（config.rs 的 dims_for / perf_dims）。 */
function dimsForWidget(w, size = w.size || 'm') {
  const fixed = REGISTRY[w.kind]?.fixed;
  if (fixed) return fixed;
  return w.kind === 'perf' ? perfDims((w.metrics || []).length) : dimsOf(size);
}

/** 老配置只有 w/h、没有 size：统一归到「中」，再把 w/h 按档位重算（perf 按指标数）。
 *  v0.6 起尺寸只认三档预设，手拉出来的 216×128 这种尺寸不再合法。 */
function normalizeSizes() {
  for (const w of S.cfg.widgets) {
    const list = sizesOf(w.kind);
    let size = w.size;
    if (!list.includes(size)) {
      // 这一档被砍掉了（v0.7 起除备忘额外取消「大」）：按档位距离就近归位。
      // 不能按宽高比——210×126 的 ratio 是 1.67，反而更像「小」的 1:1。
      const order = ['s', 'm', 'l'];
      const at = Math.max(0, order.indexOf(size || 'm'));
      size = list.reduce(
        (best, k) => (Math.abs(order.indexOf(k) - at) < Math.abs(order.indexOf(best) - at) ? k : best),
        list[0]
      );
    }
    // perf 是动态尺寸：跟指标数走，不能被中号固定宽覆盖。
    const [nw, nh] = dimsForWidget(w, size);
    if (w.size !== size || w.w !== nw || w.h !== nh) {
      w.size = size;
      w.w = nw;
      w.h = nh;
    }
    // 改成预设尺寸后可能顶出屏幕，拉回来
    const nx = Math.round(clamp(w.x, 0, Math.max(0, S.design.w - nw)));
    const ny = Math.round(clamp(w.y, 0, Math.max(0, S.design.h - nh)));
    w.x = nx;
    w.y = ny;
  }

  // 旧尺寸或旧位置造成的重叠：仍按原规则让位（横着差一点往右挪，差得多往下挪）。
  const placed = [];
  for (const w of S.cfg.widgets) {
    // 隐藏卡片不占桌面位置：只把自己的坐标规整一下，不参与让位、也不挡别的卡
    if (!isShown(w)) {
      w.x = Math.round(w.x / GRID) * GRID;
      w.y = Math.round(clamp(w.y, 0, Math.max(0, S.design.h - w.h)) / GRID) * GRID;
      continue;
    }
    let guard = 0;
    while (guard++ < 40) {
      const hit = placed.find((o) => rectsClash(w, o));
      if (!hit) break;
      const right = hit.x + hit.w + GAP;
      if (right - w.x <= 3 * GRID && right + w.w <= S.design.w) w.x = right;
      else w.y = hit.y + hit.h + GAP;
    }
    w.x = Math.round(w.x / GRID) * GRID;
    w.y = Math.round(clamp(w.y, 0, Math.max(0, S.design.h - w.h)) / GRID) * GRID;
    placed.push(w);
  }

  // 卡片与收纳面板的重叠留给面板实际渲染后由 resolvePanelOverlap() 处理：
  // 启动时面板还没渲染，拿不到真实高度，按满屏估会把面板下方的卡片误挪走。
  // 位置可能被挪过，统一落一次盘（写盘本身有 320ms 防抖）
  save();
}

function place(el, w) {
  el.style.left = `${w.x}px`;
  el.style.top = `${w.y}px`;
  el.style.width = `${w.w}px`;
  el.style.height = `${w.h}px`;
  // 尺寸档位挂在卡片上，内容按档位增删由 CSS 负责
  el.dataset.size = w.size || 'm';
  // 玻璃背景按卡片在舞台里的坐标反推裁切位置
  el.style.setProperty('--shot-x', `${-w.x}px`);
  el.style.setProperty('--shot-y', `${-w.y}px`);
}

function buildCard(w) {
  const def = REGISTRY[w.kind];
  if (!def) return null;

  const el = document.createElement('div');
  el.className = 'card surface';
  el.dataset.id = w.id;
  el.dataset.kind = w.kind;
  el.dataset.size = w.size || 'm';
  // 每张卡自己的材质；空则跟随全局。CSS 用 [data-material] 决定这张卡的配色，
  // 不再只看 body——这样一张暮色卡旁边可以放一张玻璃卡。
  el.dataset.material = w.material || S.cfg.material || 'glass';

  const body = document.createElement('div');
  body.className = 'body';
  el.appendChild(body);

  let inst = null;
  try {
    inst = def.mount(body, {
      id: w.id,
      // 备忘录正文存进 config.json（随配置落盘），不再依赖 WebView 的 localStorage
      getNote: () => S.cfg.notes?.[w.id] ?? '',
      setNote: (text) => {
        if (!S.cfg.notes) S.cfg.notes = {};
        if (text) S.cfg.notes[w.id] = text;
        else delete S.cfg.notes[w.id];
        // 正文单独落盘，不等 320ms 的整份回传：关窗/崩溃也不丢最后几个字。
        // 命令不可用时退回整份回传。
        invoke('set_note', { id: w.id, text }).catch(() => save());
      },
      // 系统入口：清单来自后端白名单，常用项来自配置；启动失败在这里统一 toast
      // 游戏性能组件：横排指标列表存在卡片自己的配置上，控件改完由 set-perf-metrics 推来
      metrics: () => (w.kind === 'perf' ? (w.metrics || []).slice() : []),
      // 温度开关：只有 cpu / disk / gpu 这几列能开，存的是主指标的 key
      perfTemps: () => (w.kind === 'perf' ? (w.perf_temps || []).slice() : []),
      perfAdmin: () => !!S.cfg.perf_admin,
      entries: () => S.launcherEntries,
      favorites: () => S.cfg.launcher_favorites || [],
      openEntry: (id) =>
        invoke('open_launcher_entry', { id }).catch((err) =>
          toast(`打开「${launcherName(id)}」失败：${err?.message || err}`)
        ),
      // 音乐卡：按钮只发动作，播放控制在后端那条 SMTC 线程里执行
      musicControl: (action, position) =>
        invoke('music_control', {
          action,
          position: typeof position === 'number' ? Math.max(0, Math.round(position)) : null
        }).catch((err) => toast(`音乐操作失败：${err?.message || err}`)),
      // 内置播放器：卡片据此决定显示哪几颗键、曲库浮层从哪来
      musicLocal: () => (S.cfg.music_mode || 'smtc') === 'local',
      musicOrder: () => S.cfg.music_order || 'order',
      setMusicOrder: (order) =>
        invoke('music_set_order', { order }).catch((err) =>
          toast(`切换播放顺序失败：${err?.message || err}`)
        ),
      musicPlaylist: (cw) => {
        // 再点一次就收起来：这颗键本身也是「关掉列表」的入口
        const pop = $('#music-pop');
        if (pop && !pop.hidden) return closeMusicPop();
        return openMusicPop(cw || w);
      },
      musicSaveDir: () => !!(S.cfg.lyric_save_dir || '').trim(),
      // 卡片上的「系统 / 内置」键：和设置页那个分段按钮走同一条命令
      setMusicMode: (mode) =>
        invoke('set_music_mode', { mode }).catch((err) =>
          toast(`切换播放来源失败：${err?.message || err}`)
        ),
      musicSaveLyric: () =>
        invoke('music_save_lyric')
          .then((r) => {
            const name = String(r?.path || '').split(/[\\/]/).pop() || '歌词';
            toast(r?.created ? `已保存 ${name}` : `已在本地目录：${name}`);
          })
          .catch((err) => toast(`保存歌词失败：${err?.message || err}`)),
      openPop: () => openLauncherPop(w)
    });
  } catch (err) {
    console.error('[fy] 组件挂载失败', w.kind, err);
    body.innerHTML = `<div class="k">组件加载失败</div>`;
  }

  // 卡片上不再挂工具条：换尺寸、移除全在右键菜单；移动走顶部拖拽条。
  // 编辑态只留「拖动」这一件事，卡片本身保持干净——工具条会压住右上角的
  // 内容（尤其是小号卡），而且三颗小按钮在桌面场景里太难点。
  return { el, inst };
}

function renderWidgets() {
  const host = $('#widgets');

  for (const [id, m] of [...S.mounted]) {
    const live = S.cfg.widgets.find((w) => w.id === id);
    if (!live || !isShown(live)) {
      m.inst?.destroy?.();
      m.el.remove();
      S.mounted.delete(id);
    }
  }

  for (const w of S.cfg.widgets) {
    if (!isShown(w)) continue;
    let m = S.mounted.get(w.id);
    const fresh = !m;
    if (!m) {
      m = buildCard(w);
      if (!m) {
        S.cfg.widgets = S.cfg.widgets.filter((x) => x.id !== w.id);
        continue;
      }
      S.mounted.set(w.id, m);
      host.appendChild(m.el);
      bindCard(m.el, w);
    }
    place(m.el, w);
    if (S.metrics) m.inst?.metrics?.(S.metrics);
    // 新挂载的音乐卡先用手上那一帧填满，再去后端补一份完整快照：
    // 周期广播里的歌词是空数组，只有完整快照才带正文
    if (fresh && w.kind === 'music') {
      if (S.music) m.inst?.music?.(S.music);
      syncMusic();
    }
    if (w.kind === 'weather') {
      const wx = weatherFor(w);
      if (wx) m.inst?.weather?.(wx);
    }
  }
  paintShotVars();
  scheduleHit();
}

/** 从后端取一份完整音乐快照（带歌词），喂给所有音乐卡实例。
 *  周期广播里的 `music` 事件为了省流量不带歌词正文，只有这里拿到的是全的。 */
function syncMusic() {
  return invoke('music_snapshot')
    .then((s) => {
      if (!s) return;
      S.music = s;
      for (const m of S.mounted.values()) m.inst?.music?.(s);
    })
    .catch(() => {});
}

/**
 * 卡片里这些位置按下时要交给控件自己处理，不能变成拖卡片：
 * 输入框、按钮、链接、可编辑区，以及组件自己标了 `data-nodrag` 的区域
 * （音乐卡那条点一下就跳转的进度线之类）。
 */
const NO_DRAG = 'textarea, input, button, select, a, [contenteditable="true"], [data-nodrag]';
const isNoDrag = (t) => !!(t?.closest?.(NO_DRAG));

function bindCard(el, w) {  // 键盘可达：Tab 能聚焦卡片，Shift+F10 / 菜单键代替右键唤出设置
  const def = REGISTRY[w.kind] || { name: w.kind };
  el.tabIndex = 0;
  el.setAttribute('role', 'group');
  el.setAttribute('aria-label', `${def.name}组件`);
  el.addEventListener('keydown', (e) => {
    if (e.key !== 'ContextMenu' && !(e.shiftKey && e.key === 'F10')) return;
    e.preventDefault();
    const r = el.getBoundingClientRect();
    openCardMenu(el, w, r.left + 16, r.top + 16);
  });

  // 整张卡都能拖：不再需要顶部那条 18px 的抓手，按在卡片任意空白处就能移动。
  // 编辑态里本来就是这样；平时也放开，只是不去抢事件——右键菜单的「点外面关闭」
  // 挂在 document 上，这里 stopPropagation 会让点卡片时菜单关不掉。
  el.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    if (isNoDrag(e.target)) return;
    startDrag(e, el, w, { stop: S.edit, preventDefault: S.edit });
  });

  // 右键卡片 = 这张卡的全部设置：尺寸、材质、添加、移除。
  // 以前这些散在「编辑布局」和卡片右上角的小按钮里，先得进编辑态才找得到。
  el.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    e.stopPropagation();
    openCardMenu(el, w, e.clientX, e.clientY);
  });

  // 双击天气卡直接改地区：这是最常用的设置，不该藏进托盘。
  // v1.1 起弹层统一由控制中心承载，和「设置 → 天气地区」是同一套 UI 与逻辑。
  if (w.kind === 'weather') {
    el.addEventListener('dblclick', (e) => {
      // 拖完卡片那一下不算双击：拖动作也会在松手后补一个 click
      if (suppressClick.el === el && Date.now() < suppressClick.until) return;
      if (isNoDrag(e.target)) return;
      openHub('weather', { type: 'weatherPick', id: w.id, compact: true });
    });
  }

  // 单击系统监视 / 网络 / 时钟：打开 Windows 自带的对应界面。
  // 编辑态不触发（那时点击是拖动），卡片里的输入控件也不劫持。
  const sysTarget = SYSTEM_TARGETS[w.kind];
  if (sysTarget) {
    el.dataset.opener = '1';
    el.title = `点击打开${SYSTEM_TARGET_LABEL[sysTarget] || '系统界面'}`;
    const openSys = () =>
      invoke('open_system', { target: sysTarget }).catch((err) =>
        toast(`打开${SYSTEM_TARGET_LABEL[sysTarget] || '系统界面'}失败：${err?.message || err}`)
      );
    el.addEventListener('click', (e) => {
      if (S.edit) return;
      if (suppressClick.el === el && Date.now() < suppressClick.until) return;
      if (isNoDrag(e.target)) return;
      openSys();
    });
    el.addEventListener('keydown', (e) => {
      if (e.key !== 'Enter' || S.edit) return;
      e.preventDefault();
      openSys();
    });
  }
}

/** 组件右键菜单 */
function openCardMenu(el, w, x, y) {
  closeLauncherPop();
  const def = REGISTRY[w.kind] || { name: w.kind };
  const cur = w.size || 'm';
  // 固定尺寸的组件（音乐卡）没有档位可选：标题里直接写死尺寸，菜单里不出现三档
  const fixed = REGISTRY[w.kind]?.fixed;
  const items = [
    {
      head: true,
      label: fixed
        ? `${def.name} · 固定 ${fixed.join('×')}`
        : `${def.name} · ${SIZE_LABEL[cur]} ${dimsForWidget(w).join('×')}`
    }
  ];

  for (const k of fixed ? [] : sizesOf(w.kind)) {
    const [sw, sh] = dimsForWidget(w, k);
    items.push({
      label: `${SIZE_LABEL[k]}　${sw}×${sh}`,
      disabled: k === cur,
      checked: k === cur,
      act: () => setCardSize(el, w, k)
    });
  }

  // 材质：每张卡自己记，改一张不影响别的卡
  items.push({ sep: true });
  const curMat = w.material || S.cfg.material || 'glass';
  items.push({ head: true, label: `材质 · ${{ glass: '玻璃', dusk: '暮色', solid: '石墨', spectrum: '色谱' }[curMat] || curMat}` });
  for (const [k, label] of [['glass', '玻璃'], ['dusk', '暮色'], ['solid', '石墨'], ['spectrum', '色谱']]) {
    items.push({
      label,
      disabled: k === curMat,
      checked: k === curMat,
      act: () => setCardMaterial(el, w, k)
    });
  }

  items.push({ sep: true });
  items.push({ label: '添加组件…', act: () => openGal() });
  items.push({ sep: true });
  items.push({
    label: '移除组件',
    disabled: desktopComponentCount() <= 1,
    act: () => removeWidget(w.id)
  });

  showMenu({ x, y }, items);
}

/** 换档位：尺寸、位置、内容一起重排。
 *  位置也顺手夹回屏幕内——大号比中号高 60px，贴着底边的卡片会掉出去。 */
function setCardSize(el, w, size) {
  // 固定尺寸的组件没有「换档」这回事
  if (REGISTRY[w.kind]?.fixed) return;
  if (!sizesOf(w.kind).includes(size) || w.size === size) return;
  const [nw, nh] = dimsForWidget(w, size);
  w.size = size;
  w.w = nw;
  w.h = nh;
  w.x = Math.round(clamp(w.x, 0, Math.max(0, S.design.w - nw)));
  w.y = Math.round(clamp(w.y, 0, Math.max(0, S.design.h - nh)));
  // 变大后可能压到邻卡或收纳面板：就近挪到空位，保证组件之间不重叠
  ensureWidgetFree(w);

  place(el, w);
  paintShotVars();
  S.mounted.get(w.id)?.inst?.onSizeChange?.();
  save();
  scheduleHit();
  toast(`「${REGISTRY[w.kind]?.name || w.kind}」已切到${SIZE_LABEL[size]}号`);
}

/** 换单张卡的材质：只改这张卡，不动全局、不动别的卡 */
function setCardMaterial(el, w, material) {
  w.material = material;
  el.dataset.material = material;
  // 切成玻璃/暮色时若手上还没有底图（之前全是石墨/色谱），补抓一次
  if (material !== 'solid' && material !== 'spectrum' && !S.shot) loadGlass();
  else paintShotVars();
  save();
  toast(`材质已换为${{ glass: '玻璃', dusk: '暮色', solid: '石墨', spectrum: '色谱' }[material]}`);
}

/* ---- 网格吸附 ----
 *
 * 两个层次：
 * 1) 兜底落 GRID 网格，拖出来的坐标不会出现 3px、5px 这种歪数；
 * 2) 优先贴其它卡片的参考线（左/中/右、上/中/下），6px 内直接对齐，
 *    这样不同组件能落在同一条线上，宽高也能对齐成一样。
 * 缝隙只由 GAP 决定：贴邻卡的「后边」时预留 GAP，同向对齐（左对左）仍贴齐。
 */

let guides = null;
function ensureGuides() {
  if (guides) return guides;
  const stage = $('#stage');
  const v = document.createElement('div');
  v.className = 'guide-v';
  v.hidden = true;
  const h = document.createElement('div');
  h.className = 'guide-h';
  h.hidden = true;
  stage.append(v, h);
  guides = { v, h };
  return guides;
}
function showGuides(gx, gy) {
  const g = ensureGuides();
  if (gx == null) g.v.hidden = true;
  else {
    g.v.hidden = false;
    g.v.style.left = `${gx}px`;
  }
  if (gy == null) g.h.hidden = true;
  else {
    g.h.hidden = false;
    g.h.style.top = `${gy}px`;
  }
}
function hideGuides() {
  const g = ensureGuides();
  g.v.hidden = true;
  g.h.hidden = true;
}

/** 其它卡片与收纳面板的参考线。kind 说明这是卡的哪条边，
 *  吸附时要靠它判断「往邻卡后面接」还是「同向对齐」。
 *  拖收纳面板自己时传 withOrg = false：否则面板会去贴它自己的三条边，动不了。 */
function refLines(exceptId, withOrg = true) {
  const xs = [];
  const ys = [];
  for (const o of S.cfg.widgets) {
    if (o.id === exceptId || !isShown(o)) continue;
    xs.push({ v: o.x, kind: 'left' }, { v: o.x + o.w / 2, kind: 'center' }, { v: o.x + o.w, kind: 'right' });
    ys.push({ v: o.y, kind: 'top' }, { v: o.y + o.h / 2, kind: 'center' }, { v: o.y + o.h, kind: 'bottom' });
  }
  const org = S.cfg.organizer;
  if (withOrg && org && org.enabled !== false) {
    xs.push({ v: org.x, kind: 'left' }, { v: org.x + org.w / 2, kind: 'center' }, { v: org.x + org.w, kind: 'right' });
    ys.push({ v: org.y, kind: 'top' });
  }
  return { xs, ys };
}

/** 起点吸附：本卡的前边 / 中线 / 后边各自去贴参考线，取最近的一处。
 *
 *  前边贴邻卡的「后边」（右边、底边）时预留 GAP，并排两张卡的缝隙因此恒为 GAP；
 *  后边贴邻卡的「前边」同理。同向对齐（左对左、上对上）仍然贴齐，
 *  这样一列卡片的边缘能落在同一条线上——缝隙统一，列也整齐。 */
function snapStart(pos, size, lines) {
  let best = null;
  for (const l of lines) {
    const after = l.kind === 'right' || l.kind === 'bottom';
    const before = l.kind === 'left' || l.kind === 'top';
    const targets = [
      l.v + (after ? GAP : 0), // 本卡前边
      l.v - size / 2, // 本卡中线
      l.v - size - (before ? GAP : 0) // 本卡后边
    ];
    for (const t of targets) {
      const d = Math.abs(t - pos);
      if (d <= SNAP_TOL && (!best || d < best.d)) best = { d, pos: t, line: l.v };
    }
  }
  return best;
}

const onGrid = (v) => Math.round(v / GRID) * GRID;

/**
 * 拖动改位置。尺寸不在这里改——只有三档预设，从卡片右键菜单里选。
 *
 * `stop` / `preventDefault` 默认都开（顶部抓手、编辑态那两条老入口要的就是这个）；
 * 「整张卡随便拖」那条入口关掉两者：卡里的指针事件还要继续冒泡给 document
 * （右键菜单靠它判断「点了外面」），也不能吃掉 click（系统监视卡点一下要开界面）。
 */
function startDrag(e, el, w, { stop = true, preventDefault = true } = {}) {
  if (preventDefault) e.preventDefault();
  if (stop) e.stopPropagation();

  let moved = false;
  // 「整窗撑开」只在真的开始移动之后做：现在按一下卡片就会走到这里，
  // 每次都去算热区、每次都落盘配置的话，点一下卡片的开销会明显变大。
  let engaged = false;
  const sx = e.clientX;
  const sy = e.clientY;
  const origin = { x: w.x, y: w.y };

  // 拖到窗口外（副屏、任务栏）松手时 pointerup 可能收不到。只靠它复位的话，
  // S.force 会永远停在 true——窗口保持整屏，桌面点击全被这块透明窗口吃掉，
  // 看起来就是「桌面卡死」。四道保险：捕获指针、认 pointercancel、
  // move 里检查按键是否已经松开、再加一个超时兜底。
  let done = false;
  let watchdog = 0;

  const onMove = (ev) => {
    // 在窗口外松开时可能只收到 move（buttons=0），顺手收尾
    if (ev.buttons === 0) {
      finish();
      return;
    }
    const dx = (ev.clientX - sx) / S.scale;
    const dy = (ev.clientY - sy) / S.scale;
    if (!moved && (Math.abs(dx) > 3 || Math.abs(dy) > 3)) {
      moved = true;
      engaged = true;
      S.force = true;
      updateHit();
    }
    const { xs, ys } = refLines(w.id);

    const maxY = Math.max(0, S.design.h - w.h);
    const nx = clamp(origin.x + dx, 0, S.design.w - w.w);
    const ny = clamp(origin.y + dy, 0, maxY);
    const hitX = snapStart(nx, w.w, xs);
    const hitY = snapStart(ny, w.h, ys);
    const wantX = Math.round(hitX ? clamp(hitX.pos, 0, S.design.w - w.w) : onGrid(nx));
    const wantY = Math.round(hitY ? clamp(hitY.pos, 0, maxY) : onGrid(ny));
    // 组件之间不能重叠：新位置冲突时先尝试沿单轴滑动，两个方向都冲突就停在上一处合法位置
    const fits = (x, y) => !collidesWithAny({ x, y, w: w.w, h: w.h }, w.id);
    let fx = wantX;
    let fy = wantY;
    if (!fits(fx, fy)) {
      if (fits(fx, w.y)) fy = w.y;
      else if (fits(w.x, fy)) fx = w.x;
      else {
        fx = w.x;
        fy = w.y;
      }
    }
    if (fits(fx, fy)) {
      w.x = fx;
      w.y = fy;
    }
    showGuides(hitX?.line ?? null, hitY?.line ?? null);
    place(el, w);
    // 看门狗只在「停止移动」后计时；一直在拖不该被 30 秒强制结束。
    clearTimeout(watchdog);
    watchdog = setTimeout(finish, 5000);
  };

  const finish = () => {
    if (done) return;
    done = true;
    window.removeEventListener('pointermove', onMove);
    window.removeEventListener('pointerup', finish);
    window.removeEventListener('pointercancel', finish);
    clearTimeout(watchdog);
    try {
      if (el.hasPointerCapture?.(e.pointerId)) el.releasePointerCapture(e.pointerId);
    } catch {
      /* 指针早没了也无所谓 */
    }
    hideGuides();
    if (!engaged) return; // 只是点了一下：不动位置、不落盘、不算热区
    S.force = false;
    if (moved) {
      suppressClick = { el, until: Date.now() + 250 };
      save();
    }
    updateHit();
  };

  try {
    el.setPointerCapture(e.pointerId);
  } catch {
    /* 老 WebView2 不支持也没关系，其余三道保险还在 */
  }
  window.addEventListener('pointermove', onMove);
  window.addEventListener('pointerup', finish);
  window.addEventListener('pointercancel', finish);
  watchdog = setTimeout(finish, 30000);
}

/**
 * opts.anchor = 'top-center' 时固定放到屏幕顶边中间（游戏性能页的「添加到桌面」）；
 * opts.metrics 是 perf 组件横排要显示的指标 key 列表，随卡片一起落盘。
 * opts.hidden 先建卡但不显示（游戏性能页在没卡片时先记住用户的指标选择）。
 * 其余入口（组件库 / 托盘）不传 opts，仍走 freeSpot 找空位。
 */
function addWidget(kind, size, material, opts = {}) {
  const def = REGISTRY[kind];
  if (!def) return;
  // 性能卡片用固定 id；隐藏卡片还没广播回控制中心时重复点选也不会建出两张。
  const old = opts.id ? S.cfg.widgets.find((x) => x.id === opts.id) : null;
  if (old) {
    if (Array.isArray(opts.metrics)) {
      old.metrics = opts.metrics.slice();
      const [cw, ch] = perfDims(old.metrics.length);
      old.w = cw;
      old.h = ch;
    }
    if (Array.isArray(opts.temps)) old.perf_temps = opts.temps.slice();
    if (!opts.hidden) {
      old.visible = true;
      ensureWidgetFree(old);
    }
    renderWidgets();
    save();
    if (!opts.hidden) toast(def.fixed ? `已添加「${def.name}」` : `已添加「${def.name}」${SIZE_LABEL[old.size || 'm']}号`);
    return;
  }
  // 组件库按档位分组列出，点的是「哪个组件的哪一档」，别一律按默认档加
  const want = sizesOf(kind).includes(size) ? size : def.def || 'm';
  // perf 的宽度跟指标数走，音乐卡尺寸固定，其余组件仍按档位
  const [w, h] = dimsForWidget({ kind, metrics: opts.metrics }, want);
  let spot;
  if (opts.anchor === 'top-center') {
    const pad = 4 * GRID;
    const x = Math.round(((S.design.w - w) / 2) / GRID) * GRID;
    spot = { x: Math.max(pad, Math.min(x, S.design.w - w - pad)), y: pad };
    // 顶部居中位置可能已占用：冲突时退回空位搜索，保证组件之间不重叠
    if (collidesWithAny({ ...spot, w, h })) {
      spot = findNearestFreeSpot({ w, h }, spot.x, spot.y) || freeSpot(w, h);
    }
  } else {
    spot = freeSpot(w, h);
  }
  const widget = {
    id: opts.id || `${kind}-${Date.now().toString(36)}`,
    kind,
    x: spot.x,
    y: spot.y,
    size: want,
    w,
    h,
    // 点材质按钮时 setGlobalMaterial 已经把全局统一应用过了，这里带上同一个值；
    // 下次再改全局会被统一清空。真正算「单卡覆盖」的只有右键换材质。
    // 空串＝跟随全局，老配置 / 托盘添加都走这条。
    material: material || '',
    // 隐藏卡片仍留在配置里，指标和位置跟着一起持久化
    visible: !opts.hidden
  };
  if (Array.isArray(opts.metrics)) widget.metrics = opts.metrics.slice();
  if (Array.isArray(opts.temps)) widget.perf_temps = opts.temps.slice();
  if (typeof opts.weather_region === 'string') widget.weather_region = opts.weather_region;
  S.cfg.widgets.push(widget);
  renderWidgets();
  save();
  if (!opts.hidden) toast(def.fixed ? `已添加「${def.name}」` : `已添加「${def.name}」${SIZE_LABEL[want]}号`);
}

function removeWidget(id) {
  const w = S.cfg.widgets.find((x) => x.id === id);
  if (!w) return;
  // 桌面至少保留一个可见组件（收纳面板也计入）；隐藏卡片的移除不影响桌面数量
  if (isShown(w) && desktopComponentCount() <= 1) {
    toast('至少保留一个组件');
    return;
  }
  S.cfg.widgets = S.cfg.widgets.filter((x) => x.id !== id);
  // 组件没了，正文也别一直躺在配置里（后端 normalize 也会再清一次）
  if (S.cfg.notes) delete S.cfg.notes[id];
  renderWidgets();
  save();
  toast(`已移除「${REGISTRY[w.kind]?.name || w.kind}」`);
}

function freeSpot(w, h) {
  // pad 与步进都取 GAP 的整数倍，扫出来的坐标才能和已有卡片的边缘对齐，
  // 缝隙才会是 GAP 而不是 4px、12px 这种歪数。
  const pad = 4 * GRID;
  // 收纳面板还在时，新卡片不越过它的左边缘；面板被移除后整屏都是可用区
  const org = S.cfg.organizer;
  const orgEdge = org && org.enabled !== false ? org.x : S.design.w;
  const limitX = Math.max(pad + w, orgEdge - 20);
  const boxes = S.cfg.widgets.filter(isShown).map((o) => ({ x: o.x, y: o.y, w: o.w, h: o.h }));
  const clash = (a) =>
    boxes.some((b) => a.x < b.x + b.w + GAP && a.x + a.w + GAP > b.x && a.y < b.y + b.h + GAP && a.y + a.h + GAP > b.y);

  for (let y = pad; y + h <= S.design.h - pad; y += GAP) {
    for (let x = pad; x + w <= limitX; x += GAP) {
      const box = { x, y, w, h };
      if (!clash(box)) return box;
    }
  }
  return { x: pad, y: pad };
}

/* ============================ 收纳面板 ============================ */

async function refreshDesktop() {
  try {
    S.view = await invoke('desktop_view');
  } catch (e) {
    console.error('[fy] 读取桌面失败', e);
    S.view = null;
  }
  renderPanel();
}

/** 收纳面板最小可见高度（设计像素）：中尺寸组件的两倍高度 + 一条最小缝隙
 *  （2 × 102 + 6 = 210）。向下拖动压高时到这里为止，至少留出两排图标的位置。 */
const ORG_MIN_H = 2 * CARD_S + GAP;

/** 桌面收纳面板下边框与任务栏之间保留的距离（设计像素）。 */
const PANEL_TASKBAR_GAP = 50;

/** 收纳面板底边允许到达的设计像素位置（以面板下边框到任务栏的距离为准）。
 *  主窗口铺满整屏（含任务栏区域），screen.availHeight 已扣掉任务栏等系统保留区，
 *  换算回设计像素后再减去 PANEL_TASKBAR_GAP，面板展开时不会伸到任务栏上。
 *  卡片仍按屏幕设计高度夹取，不受这条底线限制。 */
function panelBottomLimit() {
  const ui = S.scale || 1;
  const avail = Math.min(window.innerHeight, window.screen?.availHeight || window.innerHeight);
  return Math.max(0, avail / ui - PANEL_TASKBAR_GAP);
}

/** 按当前位置重算面板最大高度：内容超出时由内部 .shelves 滚动，底栏「一键整理」始终可见。 */
function syncPanelMaxHeight(el = $('#organizer'), o = S.cfg?.organizer) {
  if (!el || !o) return;
  el.style.maxHeight = `${Math.max(ORG_MIN_H, Math.floor(panelBottomLimit() - o.y))}px`;
}

function renderPanel() {
  const el = $('#organizer');
  const o = S.cfg.organizer;

  // 面板被移除（organizer.enabled = false）：整块藏起来，不画热区、不参与拖放命中。
  // 内容留着不清，从控制中心加回来时直接显形，chrome 监听也不用重新绑。
  if (o && o.enabled === false) {
    el.hidden = true;
    scheduleHit();
    return;
  }
  el.hidden = false;
  o.w = ORG_W;
  el.className = 'panel surface';
  el.style.left = `${o.x}px`;
  el.style.top = `${o.y}px`;
  // 宽度固定（两张中号 + 一条缝），高度完全跟内容走；最大高度按任务栏上方可视区收紧
  el.style.width = `${ORG_W}px`;
  el.style.height = 'auto';
  syncPanelMaxHeight(el, o);
  el.style.setProperty('--shot-x', `${-o.x}px`);
  el.style.setProperty('--shot-y', `${-o.y}px`);

  // 调色板随后端下发；handlers 里没带时 organizer.js 用自己的兜底
  renderOrganizer(el, S.cfg, S.view, { ...handlers, palette: S.palette });
  // 面板显示/换内容后若压到卡片，就近挪到空位，保证组件之间不重叠
  if (resolvePanelOverlap()) {
    el.style.left = `${o.x}px`;
    el.style.top = `${o.y}px`;
    el.style.setProperty('--shot-x', `${-o.x}px`);
    el.style.setProperty('--shot-y', `${-o.y}px`);
    syncPanelMaxHeight(el, o);
    save();
  }
  paintOrganizerClock(el, S.cfg.show_seconds !== false);
  paintOrganizerNet(el, S.metrics);
  attachPanelChrome(el);
  paintShotVars();
  scheduleHit();
}

/** 桌面收纳面板的显示开关：只关显示，分组与磁盘上的文件原样保留。
 *  控制中心「分组」页那个开关也是通过 hub_action 走到这里，所以不加 toast ——
 *  用户看的是控制中心，桌面上再飘一条反而碍事。 */
function setOrganizer(on) {
  const o = S.cfg.organizer;
  if (!o || (o.enabled !== false) === !!on) return;
  if (!on && desktopComponentCount() <= 1) {
    toast('至少保留一个组件');
    return;
  }
  o.enabled = !!on;
  renderPanel();
  save();
}

/** 面板右键「移除桌面收纳」：这一步发生在桌面上，给一条反馈。 */
function removeOrganizer() {
  const o = S.cfg.organizer;
  if (!o || o.enabled === false) return;
  // 面板本身也算一个组件：桌面上只剩它时同样不能移除
  if (desktopComponentCount() <= 1) {
    toast('至少保留一个组件');
    return;
  }
  setOrganizer(false);
  toast('已移除桌面收纳，可在控制中心「分组」页加回来');
}

/** 打开类动作失败必须说话。
 *  以前 invoke 被拒时 promise 静默 reject，界面上只表现为「点了没反应」，
 *  连是路径问题还是系统拒绝都分不清。 */
function guardOpen(p) {
  return Promise.resolve(p).catch((err) => {
    toast(`打开失败：${err?.message || err}`);
  });
}

const handlers = {
  icons: (paths) => invoke('desktop_icons', { paths }),
  open: (path) => guardOpen(invoke('open_path', { path })),
  reveal: (path) => guardOpen(invoke('reveal_path', { path })),
  fold: (id) => {
    const f = new Set(S.cfg.organizer.folded || []);
    f.has(id) ? f.delete(id) : f.add(id);
    S.cfg.organizer.folded = [...f];
    renderPanel();
    save();
  },
  /** 顶部按钮：一次折叠/展开所有分组（已经全折起来了就反过来全展开） */
  foldAll: () => {
    const ids = S.cfg.organizer.groups.map((g) => g.id);
    const cur = new Set(S.cfg.organizer.folded || []);
    S.cfg.organizer.folded = ids.length && ids.every((id) => cur.has(id)) ? [] : ids;
    renderPanel();
    save();
  },
  /** 面板顶部 / 空白处右键：跟组件右键菜单同一套结构（标题 · 材质 · 动作），
   *  但面板没有尺寸档位，所以不出「尺寸」那一段。 */
  panelMenu: (e) => {
    const o = S.cfg.organizer;
    const groups = S.view?.groups ?? o.groups ?? [];
    const total = groups.reduce((n, g) => n + (g.items?.length || 0), 0);
    const ids = o.groups.map((g) => g.id);
    const cur = new Set(o.folded || []);
    const allFolded = ids.length > 0 && ids.every((id) => cur.has(id));
    const curMat = S.cfg.material || 'glass';

    const items = [{ head: true, label: `桌面收纳 · ${groups.length} 组 · ${total} 项` }];

    // 面板没有自己的材质字段，材质只有全局一份：这里改的是全局，
    // 和组件库里的材质按钮、卡片右键的「材质」都是同一套值。
    items.push({ sep: true });
    items.push({ head: true, label: `材质 · ${{ glass: '玻璃', dusk: '暮色', solid: '石墨', spectrum: '色谱' }[curMat] || curMat}` });
    for (const [k, label] of [['glass', '玻璃'], ['dusk', '暮色'], ['solid', '石墨'], ['spectrum', '色谱']]) {
      items.push({
        label,
        disabled: k === curMat,
        checked: k === curMat,
        act: () => setGlobalMaterial(k)
      });
    }

    items.push({ sep: true });
    items.push({ label: allFolded ? '全部展开' : '全部折叠', act: () => handlers.foldAll() });
    items.push({ label: '新建分组…', act: () => handlers.addGroup() });
    items.push({ label: '在资源管理器中打开', act: () => handlers.openRoot() });
    items.push({ label: '刷新', act: () => handlers.refresh() });
    // 和卡片右键菜单同一入口：打开控制中心的「添加组件」页
    items.push({ sep: true });
    items.push({ label: '添加组件…', act: () => openGal() });
    // 移除只关掉这块面板，分组和文件原样留在磁盘上，随时能从控制中心加回来
    items.push({ sep: true });
    items.push({
      label: '移除桌面收纳',
      disabled: desktopComponentCount() <= 1,
      act: () => removeOrganizer()
    });

    showMenu({ x: e.clientX, y: e.clientY }, items);
  },
  addGroup: () => {
    // 命名弹层搬进了控制中心：和天气地区同一套输入框，不再需要整窗接管鼠标
    openHub('groups', { type: 'groupCreate', compact: true });
  },
  /** 分组自身的右键菜单：改名、调顺序、打开目录、删除 */
  groupMenu: (e, gid) => {
    const groups = S.cfg.organizer.groups;
    const i = groups.findIndex((g) => g.id === gid);
    if (i < 0) return;
    const g = groups[i];

    showMenu({ x: e.clientX, y: e.clientY }, [
      { label: g.name, head: true },
      {
        label: '重命名…',
        act: () => openHub('groups', { type: 'groupRename', id: gid, name: g.name, compact: true })
      },
      { label: '上移', disabled: i === 0, act: () => moveGroup(i, -1) },
      { label: '下移', disabled: i >= groups.length - 1, act: () => moveGroup(i, 1) },
      { sep: true },
      {
        label: '在资源管理器中打开',
        act: () => {
          const folder = S.view?.groups?.find((x) => x.id === gid)?.folder;
          if (folder) guardOpen(invoke('open_path', { path: folder }));
        }
      },
      { sep: true },
      {
        label: '删除分组（内容移回桌面）',
        act: async () => {
          try {
            const n = await invoke('delete_group', { id: gid });
            await syncConfig();
            await refreshDesktop();
            toast(n ? `已移出 ${n} 项并删除分组` : '分组已删除');
          } catch (e) {
            toast(`删除失败：${e?.message || e}`);
          }
        }
      }
    ]);
  },
  openRoot: () => guardOpen(invoke('open_root')),
  refresh: async () => {
    // 「刷新」= 前端图标缓存清空 + 后端过期缓存清理 + 重新扫描。
    // 以前 clearIconCache / clear_cache 都定义了却没有任何调用方，
    // 换了图标只能重启程序才看得到。
    clearIconCache();
    resetLoose();
    await invoke('desktop_icons', { paths: [] }).catch(() => {});
    await refreshDesktop();
  },
  moveInto: async (paths, group) => {
    const n = await invoke('move_into', { paths, group });
    await refreshDesktop();
    if (n) toast(`已收纳 ${n} 项`);
  },
  moveOut: async (paths) => {
    const n = await invoke('move_out', { paths });
    await refreshDesktop();
    if (n) toast(`已移出 ${n} 项到桌面`);
  },
  tidy: async () => {
    const preview = await invoke('tidy_preview');
    if (!preview.length) return toast('桌面已经没有可整理的项目');
    showMenu(
      menuAnchor(),
      [
        { label: '一键整理预览', head: true },
        ...preview.map((b) => ({ label: `${b.name} · ${b.count} 项`, disabled: true })),
        { sep: true },
        {
          label: `开始整理（共 ${preview.reduce((n, b) => n + b.count, 0)} 项）`,
          act: async () => {
            const n = await invoke('tidy_apply');
            await refreshDesktop();
            toast(`已收纳 ${n} 项`);
          }
        }
      ]
    );
  },
  menu: (e, path, group) => {
    const groups = S.cfg.organizer.groups.filter((g) => g.id !== group);
    showMenu(
      { x: e.clientX, y: e.clientY },
      [
        { label: decodeURIComponent(path.split(/[\\/]/).pop()), head: true },
        { label: '打开', act: () => guardOpen(invoke('open_path', { path })) },
        { label: '打开所在位置', act: () => guardOpen(invoke('reveal_path', { path })) },
        { sep: true },
        // 「待整理」里的东西本来就在桌面上，移出没有意义（后端也会拒绝越界移动）
        ...(group === '__loose'
          ? []
          : [{ label: '移出到桌面', act: () => handlers.moveOut([path]) }, { sep: true }]),
        ...groups.slice(0, 6).map((g) => ({
          label: `收进「${g.name}」`,
          act: () => handlers.moveInto([path], g.id)
        }))
      ]
    );
  },
  dragStart: (on) => {
    S.force = on;
  },
  rerender: () => renderPanel()
};

/** 分组顺序交给后端改。
 *  以前是前端交换数组再整份回传：配合 320ms 防抖，很容易和「建/删分组」
 *  这类后端命令互相覆盖。改成命令式之后顺序只有一个写入方。 */
async function moveGroup(i, delta) {
  const arr = S.cfg.organizer.groups;
  const j = i + delta;
  if (j < 0 || j >= arr.length) return;
  try {
    await invoke('move_group', { id: arr[i].id, delta });
  } catch (e) {
    return toast(`调整顺序失败：${e?.message || e}`);
  }
  await syncConfig();
  renderPanel();
  toast('分组顺序已调整');
}

function attachPanelChrome(el) {
  // renderOrganizer 每次都会重写 innerHTML，但面板元素本身不换，
  // 所以监听只在该元素上绑一次，否则重渲染几次就会拖出好几倍事件
  if (el.dataset.chrome === '1') return;
  el.dataset.chrome = '1';
  // 面板宽度固定、高度随内容自适应，右下角不再提供缩放把手（旧 DOM 残留也顺手清掉）
  el.querySelector('.grip')?.remove();

  el.addEventListener('pointerdown', (e) => {
    // 只认左键：右键走面板菜单（organizer.js 的 oncontextmenu），
    // 不能顺手启动移动，否则右键点标题栏会误把面板拖走。和卡片拖拽同一条规则。
    if (e.button !== 0) return;
    if (!e.target.closest('.org-head')) return;
    if (e.target.closest('.iconbtn')) return;
    const o = S.cfg.organizer;
    const sx = e.clientX;
    const sy = e.clientY;
    const origin = { x: o.x, y: o.y };
    // 只留吸附用的高度快照。下移上限不能再用「拖拽开始时的高度」算：
    // 面板向下移动时会被 maxHeight 压矮、内容转为内部滚动，若用旧高度限制
    // maxY，刚压矮一点就顶到上限、再也拖不动，表现为「动态高度调整失效」。
    // 真正的底线是面板底边停在任务栏上方 PANEL_TASKBAR_GAP，
    // 即 panelBottomLimit() 再减去最小可见高度 ORG_MIN_H。
    const oh = el.offsetHeight || 0;
    // 和卡片同一套吸附：先贴邻卡的边（含其它卡片），贴不上再落 6px 网格
    const { xs, ys } = refLines(null, false);
    S.force = true;
    updateHit();
    const onMove = (ev) => {
      const nx = clamp(origin.x + (ev.clientX - sx) / S.scale, 0, S.design.w - ORG_W);
      const maxY = Math.max(0, panelBottomLimit() - ORG_MIN_H);
      const ny = clamp(origin.y + (ev.clientY - sy) / S.scale, 0, maxY);
      const hitX = snapStart(nx, ORG_W, xs);
      const hitY = snapStart(ny, oh, ys);
      const wantX = Math.round(hitX ? clamp(hitX.pos, 0, S.design.w - ORG_W) : onGrid(nx));
      const wantY = Math.round(hitY ? clamp(hitY.pos, 0, maxY) : onGrid(ny));
      // 面板也不能压到任何卡片：冲突时先沿单轴滑动，否则停在上一处合法位置
      const fitsOrg = (x, y) =>
        !collidesWithAny({ x, y, w: ORG_W, h: el.offsetHeight || oh }, '__org');
      let ax = wantX;
      let ay = wantY;
      if (!fitsOrg(ax, ay)) {
        if (fitsOrg(ax, o.y)) ay = o.y;
        else if (fitsOrg(o.x, ay)) ax = o.x;
        else {
          ax = o.x;
          ay = o.y;
        }
      }
      if (fitsOrg(ax, ay)) {
        o.x = ax;
        o.y = ay;
      }
      showGuides(hitX?.line ?? null, hitY?.line ?? null);
      el.style.left = `${o.x}px`;
      el.style.top = `${o.y}px`;
      syncPanelMaxHeight(el, o);
      el.style.setProperty('--shot-x', `${-o.x}px`);
      el.style.setProperty('--shot-y', `${-o.y}px`);
    };
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      hideGuides();
      S.force = false;
      save();
      scheduleHit();
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  });
}

/* ============================ 毛玻璃 ============================ */

/** 底图是后端出的整屏降采样图，模糊也由后端做完（glass.rs 的 snapshot：1/3 降采样
 *  图上 sigma 13）——这里只把它贴到卡片上，不再做 CSS `filter: blur()`。
 *  那个 blur 会给玻璃层单开一个合成层，而且画到卡片矩形之外：卡片挪走时
 *  Chromium 只按卡片矩形重画，外扩那一圈留在原地，「组件顶边那条白条」就是它。 */
function paintShotVars() {
  if (!S.shot) return;
  document.documentElement.style.setProperty('--shot', `url("${S.shot}")`);
  document.body.dataset.glass = '1';
  scheduleTone();
}

/** 有没有任何 surface 需要真实壁纸底图。
 *  全局材质决定收纳面板/弹层；卡片各有自己的材质，任一玻璃/暮色卡都要抓屏。
 *  全是无纹理的石墨 / 色谱时才省掉这一次抓屏（两者都不铺底图）。 */
function needsShot() {
  if (!S.cfg.glass) return false;
  if (S.cfg.material !== 'solid' && S.cfg.material !== 'spectrum') return true; // 收纳面板跟随全局
  return (S.cfg.widgets || []).some((w) => {
    if (!isShown(w)) return false;
    const m = w.material || S.cfg.material;
    return m === 'glass' || m === 'dusk';
  });
}

/**
 * 需要底图时保证 S.shot 可用。
 *
 * 切材质 ≠ 换壁纸。以前 setGlobalMaterial 里是直接 loadGlass()，每点一次材质就
 * 走一次 glass_snapshot：排除窗口 → 整屏抓图 → 编码成 data URL，4K 上足够让
 * 控制中心卡上小半秒（玻璃卡上还会看到一次闪）。底图没变就把已有那张贴回去，
 * 真正需要重抓的只有启动那一刻和「刷新桌面底图」。
 */
function ensureGlass() {
  if (!needsShot()) {
    document.body.dataset.glass = '0';
    toneImage = null;
    document.body.dataset.tone = '';
    return;
  }
  if (S.shot) {
    document.body.dataset.glass = '1';
    paintShotVars();
    return;
  }
  loadGlass();
}

async function loadGlass() {
  if (!needsShot()) {
    document.body.dataset.glass = '0';
    toneImage = null;
    document.body.dataset.tone = '';
    return;
  }
  try {
    S.shot = await invoke('glass_snapshot');
    S.glassErr = '';
    paintShotVars();
  } catch (e) {
    S.glassErr = String(e?.message || e);
    console.warn('[fy] 抓屏失败，退回半透明填充', e);
    document.body.dataset.glass = '0';
  }
}

/* ---- 自适应明暗：采样底图，壁纸偏暗时让「玻璃」翻深色 + 浅字 ----
   0.8 曾整套删掉，因为那时候只有全局材质，暗壁纸会把玻璃翻成石墨，
   用户以为材质选择器坏了。v0.9 改成组件级材质后，采样只作用于玻璃卡
   （暮色/石墨/色谱由卡片自己的 data-material 决定，不受 tone 影响），老的
   矛盾不存在了，于是把 0.7 这套观感请回来。 */

let toneImage = null;
let tonePending = false;

function scheduleTone() {
  if (tonePending) return;
  tonePending = true;
  setTimeout(() => {
    tonePending = false;
    sampleTone();
  }, 220);
}

function sampleTone() {
  if (!S.shot) return;
  if (!toneImage) {
    toneImage = new Image();
    toneImage.src = S.shot;
    toneImage.onload = () => sampleTone();
    return;
  }
  if (!toneImage.complete || !toneImage.naturalWidth) return;

  const CW = 180;
  const CH = Math.max(1, Math.round((CW * S.design.h) / S.design.w));
  const cv = document.createElement('canvas');
  cv.width = CW;
  cv.height = CH;
  const ctx = cv.getContext('2d', { willReadFrequently: true });
  ctx.drawImage(toneImage, 0, 0, CW, CH);

  // 统一按整屏平均明暗决定色调：逐卡片判断会让同一块面板里出现明暗两套玻璃，
  // 视觉上拼不起来，宁可整体统一。
  const data = ctx.getImageData(0, 0, CW, CH).data;
  let sum = 0;
  for (let i = 0; i < data.length; i += 4) {
    sum += 0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2];
  }
  const avg = sum / (data.length / 4) / 255;
  const tone = avg < 0.52 ? 'dark' : 'light';
  if (document.body.dataset.tone !== tone) document.body.dataset.tone = tone;
}

/* ============================ 交互基础设施 ============================ */

let hitPending = false;
let hitTimer = 0;
/// debug.js 提供的落盘能力（只有 FY_SHOT / FY_UI 时才存在）
let dumpHook = null;

function scheduleHit() {
  if (hitPending) return;
  hitPending = true;
  requestAnimationFrame(() => {
    hitPending = false;
    updateHit();
  });
}

/** 把整块视口「刷」一遍：铺一层全屏、几乎全透明的膜，两帧后撤掉。
 *
 *  窗口是按组件矩形裁出来的（后端 `SetWindowRgn`），被裁掉的那块像素 DWM 不会
 *  再去更新：卡片拖走之后，它原来那块就停在上一帧。等区域重新盖住那里（拖拽时
 *  整窗接管、顶排卡片贴着屏幕顶边），露出来的就是残留内容——就是「组件顶边那条
 *  白条」，它永远长在屏幕最顶上那 22 像素里。
 *
 *  只改 body 的 opacity 力度不够（合成器会认为画面没变、只更新变化的区域），
 *  所以直接铺一层 100vw×100vh 的透明膜：铺上去是一次整屏重画，撤掉又是一次，
 *  两次之后那一条就真的是干净的透明像素，桌面原样透出来。
 *  0.002 的黑在肉眼里不存在，60ms 后撤掉，平时不占任何开销。
 */
let wipeEl = null;
let wipeTimer = 0;
function kickRepaint() {
  if (!wipeEl) {
    wipeEl = document.createElement('div');
    wipeEl.id = 'fy-wipe';
    document.body.appendChild(wipeEl);
  }
  wipeEl.dataset.on = '1';
  clearTimeout(wipeTimer);
  wipeTimer = setTimeout(() => {
    delete wipeEl.dataset.on;
  }, 60);
}

let lastHitSig = '';
let lastHitErrAt = 0;

function updateHit() {
  const rects = [];
  // pad：窗口只保留报上去的矩形（+ 一圈外扩），外扩就是给阴影留的地方。
  // 常驻卡片一律 0——多出来的那圈虽然能画出阴影，但也会把旁边桌面上的点击吃掉；
  // 菜单 / toast 这类临时浮层才外扩，它们开着的几秒里挡一小圈无所谓。
  const push = (el, pad = 0) => {
    const r = el.getBoundingClientRect();
    if (r.width < 3 || r.height < 3) return;
    const d = dpr();
    rects.push([(r.left - pad) * d, (r.top - pad) * d, (r.right + pad) * d, (r.bottom + pad) * d]);
  };

  document.querySelectorAll('#stage .surface').forEach((el) => push(el));
  const bar = $('#editbar');
  if (bar && !bar.hidden) push(bar, 24);
  const menu = $('#menu');
  if (menu && !menu.hidden) push(menu, 24);
  const launcherPop = $('#launcher-pop');
  if (launcherPop && !launcherPop.hidden) push(launcherPop, 8);
  const musicPop = $('#music-pop');
  if (musicPop && !musicPop.hidden) push(musicPop, 8);

  // 托盘菜单不在这里：#traymenu 已经搬进独立小窗（traypop），
  // 那是另一个窗口，和本窗口的区域裁剪无关。
  // 右键菜单不开「整窗接管」：它只是热区之一。菜单外的空白要能穿透回桌面，
  // 这样在空白处点右键，桌面自己的菜单会照常弹出来（和别的桌面软件一致），
  // 我们的菜单则靠后端的「菜单外点击」检测收起（见 set_menu_rect）。
  // 窗口是按这些矩形裁出来的（见后端 apply_window_region）：只画不收鼠标的东西
  // 也要报上去，漏一个就被整块裁掉。toast 属于这一类。
  const paint = [];
  const toast = $('#toast');
  if (toast && !toast.hidden) {
    const r = toast.getBoundingClientRect();
    if (r.width >= 3 && r.height >= 3) {
      const d = dpr();
      paint.push([(r.left - 20) * d, (r.top - 20) * d, (r.right + 20) * d, (r.bottom + 20) * d]);
    }
  }

  // 托盘菜单不算「整窗接管」了：菜单盒本身就在 rects 里，窗口只覆盖它。
  // 整窗接管等于把窗口恢复成整屏，视频立刻又开始卡（见 apply_window_region）。
  const force = S.edit || S.force;
  // drag：这次 force 是不是一次性拖拽（编辑态不算）。后端在左键抬起 1.5 秒
  // 还没收到复位时会自动裁回组件区域——拖到窗口外松手丢了 pointerup，
  // 桌面也不会被一块整屏的透明窗口一直吃掉。
  invoke('set_hit_regions', { rects, paint, force: !!force, drag: !!S.force })
    // 区域一变（尤其变大）就整帧重画一次：新露出来的那块像素是上一帧的残影，
    // 不改区域就永远清不掉（见 kickRepaint）。等后端把区域应用完再抖，
    // 否则重画发生在裁切之前，抖动的那一帧又被裁掉了。
    .then(() => {
      const sig = force
        ? '整窗'
        : rects.map((r) => r.join(',')).join(';') + '|' + paint.map((r) => r.join(',')).join(';');
      if (sig !== lastHitSig) {
        lastHitSig = sig;
        kickRepaint();
      }
    })
    .catch((err) => {
      const now = Date.now();
      if (now - lastHitErrAt > 2000) {
        lastHitErrAt = now;
        console.warn('[hit] 设置热区失败', err);
      }
    });
}

function flushSave() {
  clearTimeout(save._t);
  invoke('save_config', { config: S.cfg })
    .then(adoptConfig)
    .catch((e) => console.error('[fy] 保存失败', e));
}

/** 写入配置（320ms 防抖）。后端返回它最终采纳的那份（含新的 rev），
 *  这里只取 rev / 分组 / 天气——这三样是后端命令也会改的，前端副本可能已经落后。 */
function save() {
  clearTimeout(save._t);
  save._t = setTimeout(flushSave, 320);
}

// 退出 / 切走时把防抖窗口里还没发的改动补上（指标、拖拽位置等）
window.addEventListener('pagehide', flushSave);
window.addEventListener('beforeunload', flushSave);

/** 采纳后端给的配置片段。rev 必须跟上，否则下一次整份回传会被判成过期。 */
function adoptConfig(cfg) {
  if (!cfg || typeof cfg !== 'object') return;
  if (typeof cfg.rev === 'number') S.cfg.rev = cfg.rev;
  if (cfg.organizer?.groups) S.cfg.organizer.groups = cfg.organizer.groups;
  if (Array.isArray(cfg.weather_regions)) S.cfg.weather_regions = cfg.weather_regions;
  if (cfg.weather) S.cfg.weather = cfg.weather;
  // 音乐设置只有控制中心的命令会改。这里不跟着收下的话，桌面这份副本一直是旧值，
  // 下一次防抖回传就会把刚加的曲库文件夹、刚切的播放模式盖回去。
  if (typeof cfg.music_mode === 'string') S.cfg.music_mode = cfg.music_mode;
  S.cfg.music_source = cfg.music_source || '';
  if (Array.isArray(cfg.music_folders)) S.cfg.music_folders = cfg.music_folders;
  if (typeof cfg.music_volume === 'number') S.cfg.music_volume = cfg.music_volume;
  S.cfg.music_order = cfg.music_order === 'shuffle' ? 'shuffle' : 'order';
  S.cfg.music_last_path = cfg.music_last_path || '';
  S.cfg.lyric_now = cfg.lyric_now || '';
  S.cfg.lyric_side = cfg.lyric_side || '';
  if (cfg.lyric_picks && typeof cfg.lyric_picks === 'object') {
    S.cfg.lyric_picks = cfg.lyric_picks;
  }
  if (Array.isArray(cfg.lyric_folders)) S.cfg.lyric_folders = cfg.lyric_folders;
  S.cfg.lyric_save_dir = cfg.lyric_save_dir || '';
}

/** 后端命令改过配置之后重新拉一份：不然前端手里还是旧的，
 *  下一次防抖回传就会把刚建/改/删的分组和刚换的地区覆盖回去。 */
async function syncConfig() {
  try {
    adoptConfig(await invoke('get_config'));
  } catch (e) {
    console.warn('[fy] 拉取配置失败', e);
  }
}

function setEdit(on) {
  S.edit = on;
  document.body.dataset.edit = on ? '1' : '0';
  $('#editbar').hidden = !on;
  updateHit();
}

/* ---- 控制中心 → 桌面窗口 ---- */

/**
 * 控制中心发来的修改。这里执行而不是让 hub 直接改配置：
 * 找空位、吸网格、热区、防抖落盘都只有这一份实现，两边不会漂移。
 */
function handleHubAction(a) {
  if (!a || typeof a.type !== 'string') return;
  switch (a.type) {
    case 'add-widget':
      addWidget(a.kind, a.size || 'm', a.material || '', {
        id: a.id,
        anchor: a.anchor,
        metrics: a.metrics,
        temps: a.temps,
        weather_region: a.weather_region,
        hidden: !!a.hidden
      });
      break;
    case 'set-perf-metrics': {
      const w = S.cfg.widgets.find((x) => x.id === a.id && x.kind === 'perf');
      if (!w) break;
      w.metrics = Array.isArray(a.metrics) ? a.metrics.slice() : [];
      // 温度开关跟着指标一起下发：主指标被移掉时，它的温度开关也就没意义了
      w.perf_temps = Array.isArray(a.temps)
        ? a.temps.filter((k) => w.metrics.includes(k))
        : [];
      // 指标数变了，卡片宽度也要跟着变；顶边中间的锚点重新居中
      const [cw, ch] = perfDims(w.metrics.length);
      w.w = cw;
      w.h = ch;
      w.x = Math.round(clamp(w.x, 0, Math.max(0, S.design.w - cw)));
      w.y = Math.round(clamp(w.y, 0, Math.max(0, S.design.h - ch)));
      // 只有正显示且还在顶边锚点时才重新居中；隐藏时改指标不能动用户位置
      if (isShown(w) && w.y === 4 * GRID) {
        w.x = Math.max(4 * GRID, Math.round(((S.design.w - cw) / 2) / GRID) * GRID);
      }
      const m = S.mounted.get(w.id);
      if (m) {
        place(m.el, w);
        m.inst?.setMetrics?.(w.metrics);
        m.inst?.setTemps?.(w.perf_temps);
      }
      save();
      break;
    }
    case 'set-widget-visible': {
      // 关掉桌面展示只藏卡片，不删配置：metrics / x / y 全部原样留住。
      const w = S.cfg.widgets.find((x) => x.id === a.id);
      if (!w) break;
      w.visible = !!a.visible;
      if (w.visible) ensureWidgetFree(w);
      renderWidgets();
      ensureGlass();
      save();
      break;
    }
    case 'remove-widget':
      removeWidget(a.id);
      break;
    case 'set-size': {
      const w = S.cfg.widgets.find((x) => x.id === a.id);
      const m = S.mounted.get(a.id);
      if (w && m && sizesOf(w.kind).includes(a.size) && w.size !== a.size) {
        setCardSize(m.el, w, a.size);
      }
      break;
    }
    case 'set-material':
      setGlobalMaterial(a.material);
      break;
    case 'set-scale':
      applyScale(a.scale);
      break;
    case 'set-labels':
      S.cfg.show_labels = !!a.on;
      applyMaterial();
      save();
      break;
    case 'set-seconds':
      S.cfg.show_seconds = !!a.on;
      setShowSeconds(!!a.on);
      paintOrganizerClock($('#organizer'), !!a.on);
      save();
      break;
    case 'refresh-glass':
      loadGlass();
      break;
    case 'set-organizer':
      setOrganizer(!!a.on);
      break;
    default:
      console.warn('[fy] 未知的控制中心操作', a);
  }
}

/**
 * 后端配置变了：同步「不属于布局」的字段。
 * 自己的 save() 也会回到这里，所以只在真的变了的时候碰 DOM。
 */
function onConfigChanged(cfg) {
  if (!cfg || typeof cfg !== 'object') return;
  const prev = S.cfg;
  const labelsChanged = (prev.show_labels !== false) !== (cfg.show_labels !== false);
  const secChanged = (prev.show_seconds !== false) !== (cfg.show_seconds !== false);
  const cornersChanged = (prev.corners || 'continuous') !== (cfg.corners || 'continuous');
  const favBefore = JSON.stringify(prev.launcher_favorites || []);
  const adminBefore = !!prev.perf_admin;
  const adminChanged = adminBefore !== !!cfg.perf_admin;
  // 音乐三项要么在 adoptConfig 里就地改写、要么就在下面几行写回，
  // 所以旧的值得在动配置之前先抄下来，否则比对的是同一个对象，永远「没变」
  const musicBefore = {
    mode: prev.music_mode || 'smtc',
    order: prev.music_order || 'order',
    save: prev.lyric_save_dir || ''
  };

  adoptConfig(cfg);
  if (Array.isArray(cfg.launcher_favorites)) S.cfg.launcher_favorites = cfg.launcher_favorites;
  const favChanged = favBefore !== JSON.stringify(S.cfg.launcher_favorites || []);
  S.cfg.autostart = !!cfg.autostart;
  S.cfg.auto_update = cfg.auto_update !== false;
  S.cfg.show_labels = cfg.show_labels !== false;
  S.cfg.show_seconds = cfg.show_seconds !== false;
  S.cfg.scale = Number(cfg.scale) || 0;
  S.cfg.material = cfg.material || 'glass';
  S.cfg.corners = cfg.corners || 'continuous';
  S.cfg.perf_admin = !!cfg.perf_admin;
  S.cfg.lyric_now = cfg.lyric_now || '';
  S.cfg.lyric_side = cfg.lyric_side || '';
  applyLyricColors();

  // 天气卡换了绑定地区：后端只改了 widgets[].weather_region，桌面这边跟着换数据源
  if (Array.isArray(cfg.widgets)) {
    for (const nw of cfg.widgets) {
      const w = S.cfg.widgets.find((x) => x.id === nw.id);
      if (!w || w.kind !== 'weather') continue;
      if ((w.weather_region || '') === (nw.weather_region || '')) continue;
      w.weather_region = nw.weather_region || '';
      const wx = weatherFor(w);
      const m = S.mounted.get(w.id);
      if (wx) {
        m?.inst?.weather?.(wx);
      } else {
        // 刚绑到一个还没缓存过的地区：先显示「获取中」，并只补拉这一个地区
        m?.inst?.weatherLoading?.();
        invoke('weather_refresh', { region: w.weather_region }).catch(() => {});
      }
    }
  }

  if (adminChanged) {
    for (const [id, m] of S.mounted) {
      const w = S.cfg.widgets.find((x) => x.id === id);
      if (w?.kind === 'perf') m.inst?.setAdmin?.(S.cfg.perf_admin);
    }
  }
  if (labelsChanged) applyMaterial();
  if (cornersChanged) applyCorners();
  if (secChanged) {
    setShowSeconds(S.cfg.show_seconds);
    paintOrganizerClock($('#organizer'), S.cfg.show_seconds);
  }
  if (favChanged) {
    for (const [id, m] of S.mounted) {
      const w = S.cfg.widgets.find((x) => x.id === id);
      if (w?.kind === 'launcher') m.inst?.setFavorites?.(S.cfg.launcher_favorites || []);
    }
  }
  // 音乐来源 / 播放顺序 / 歌词目录都可能在这里变：让卡片重算该显示哪几颗键
  const musicTouched =
    musicBefore.mode !== (S.cfg.music_mode || 'smtc') ||
    musicBefore.order !== (S.cfg.music_order || 'order') ||
    musicBefore.save !== (S.cfg.lyric_save_dir || '');
  if (musicTouched) {
    for (const [id, m] of S.mounted) {
      const w = S.cfg.widgets.find((x) => x.id === id);
      if (w?.kind === 'music') m.inst?.settings?.();
    }
    if ((S.cfg.music_mode || 'smtc') === 'local') {
      // 刚切到内置播放器：顺手把曲库拉一份，打开播放列表不用等
      if (!S.musicLibrary.length) loadMusicLibrary();
    } else {
      // 切回系统播放器：曲库浮层已经没有意义，收起
      closeMusicPop();
    }
  }
}

/**
 * 手动缩放：重算设计坐标系，把卡片和收纳面板夹回画布内。
 * 和启动时 lib.rs 的做法保持同一套规则（自动 = 屏宽/1920）。
 */
function applyScale(scale) {
  const v = Number(scale) || 0;
  const auto = clamp(window.innerWidth / 1920, 1, 2);
  const ui = v > 0 ? clamp(v, 1, 2) : auto;

  S.cfg.scale = v;
  S.scale = ui;
  S.design = {
    w: window.innerWidth / ui,
    h: window.innerHeight / ui,
  };

  const o = S.cfg.organizer;
  if (o) {
    o.x = Math.round(clamp(o.x, 0, Math.max(0, S.design.w - o.w)));
    o.y = Math.round(clamp(o.y, 0, Math.max(0, Math.min(S.design.h - o.h, panelBottomLimit() - ORG_MIN_H))));
  }

  layoutStage();
  normalizeSizes();
  renderWidgets();
  renderPanel();
  updateHit();
  toast(v > 0 ? `界面缩放固定为 ${v}×` : '界面缩放跟随屏宽自动');
}

/* ---- 控制中心（独立窗口） ----
 *
 * 添加组件 / 关于 / 天气地区 / 分组命名全部搬进控制中心。桌面层只保留
 * 「打开哪一页、弹哪个框」这一个入口；组件库、关于页、弹层不再各画一套。
 */
function openHub(view, dialog) {
  invoke('open_hub', { view, dialog: dialog || null }).catch((e) =>
    toast(`打开控制中心失败：${e?.message || e}`)
  );
}

function openGal() {
  openHub('gallery');
}

function openAboutPanel() {
  openHub('about');
}

/** 兼容旧调用点与调试探针：天气地区现在在控制中心里改。 */
function pickPlace() {
  openHub('weather', { type: 'weather', compact: true });
}

/** 兼容调试探针（FY_UI=group）：分组命名统一走控制中心。 */
function promptInput() {
  openHub('groups', { type: 'groupCreate', compact: true });
  return Promise.resolve(null);
}

/* ---- 上下文菜单 ---- */
function menuAnchor() {
  const el = $('#organizer');
  const r = el.getBoundingClientRect();
  // 面板被移除时 rect 全是 0，退到屏幕中间，别把菜单挤到左上角外面
  if (r.width < 3) return { x: window.innerWidth / 2 - 80, y: window.innerHeight / 2 - 40 };
  return { x: r.right - 160, y: r.bottom - 40 };
}

function showMenu(anchor, items) {
  const menu = $('#menu');
  // 勾选列与托盘菜单一致：固定宽位的 tick，没勾时占位隐藏，
  // 不再靠 label 前面的「✓ / 全角空格」对齐（那样每行文字起点会跳）。
  const tick = '<span class="mi-tick" aria-hidden="true">✓</span>';
  menu.innerHTML = items
    .map((it, i) => {
      if (it.sep) return '<div class="sep"></div>';
      if (it.head) return `<div class="lab">${escapeHtml(it.label)}</div>`;
      const dis = it.disabled ? ' disabled' : '';
      const on = it.checked ? ' aria-checked="true"' : '';
      return `<button data-i="${i}"${dis}${on}>${tick}${escapeHtml(it.label)}</button>`;
    })
    .join('');
  menu.hidden = false;

  const w = menu.offsetWidth;
  const h = menu.offsetHeight;
  // 主窗口铺满整屏（含任务栏）：screen.availHeight 是扣掉任务栏后的可视区；
  // 50px 留白只作用于收纳面板下边框，这里仍只按任务栏可视区兜底夹取，不额外上移。
  const availH = Math.min(window.innerHeight, window.screen?.availHeight || window.innerHeight);
  menu.style.left = `${Math.max(8, Math.min(anchor.x, window.innerWidth - w - 8))}px`;
  menu.style.top = `${Math.max(8, Math.min(anchor.y, availH - h - 8))}px`;

  menu.onclick = async (e) => {
    const i = e.target.closest('[data-i]')?.dataset.i;
    if (i == null) return;
    const item = items[Number(i)];
    hideMenu();
    if (item?.act) await item.act();
  };
  updateHit();
  syncCardMenuRect();
}

/** 把卡片右键菜单的矩形报给后端。
 *
 *  菜单外的那一下点击（左键或右键）落在窗口之外，前端根本收不到，
 *  所以「点外面收起菜单」由后端的 hit guard 轮询全局按键判定（menu:outside）。
 *  菜单本身只是热区，不开整窗接管——空白处才能穿透回桌面。 */
function syncCardMenuRect() {
  const menu = $('#menu');
  if (!menu || menu.hidden) {
    invoke('set_menu_rect', { rect: null }).catch(() => {});
    return;
  }
  const r = menu.getBoundingClientRect();
  const d = dpr();
  invoke('set_menu_rect', {
    rect: [r.left * d, r.top * d, r.right * d, r.bottom * d]
  }).catch(() => {});
}

function hideMenu() {
  const menu = $('#menu');
  if (menu.hidden) return;
  menu.hidden = true;
  invoke('set_menu_rect', { rect: null }).catch(() => {});
  updateHit();
}

/* ---- 系统入口：全部入口浮层 ---- */

function launcherName(id) {
  return S.launcherEntries.find((e) => e.id === id)?.name || id;
}

let launcherPopState = { cat: '全部', q: '' };
let launcherDrag = null;

function renderLauncherPop() {
  const pop = $('#launcher-pop');
  if (!pop || pop.hidden) return;
  const q = launcherPopState.q.trim().toLowerCase();
  const list = S.launcherEntries.filter(
    (e) =>
      (launcherPopState.cat === '全部' || e.cat === launcherPopState.cat) &&
      (!q || (e.name + e.cmd + e.desc + e.cat).toLowerCase().includes(q))
  );
  const cats = ['全部', '设置', '工具', '管理'];
  let html = `<div class="lp-head">
      <div><b>全部系统入口</b><span>共 ${S.launcherEntries.length} 项 · 点击即打开</span></div>
      <button id="lpClose" title="关闭" aria-label="关闭">×</button>
    </div>
    <div class="lp-search">
      <svg viewBox="0 0 24 24"><circle cx="10" cy="10" r="6"/><path d="M15 15l6 6"/></svg>
      <input id="lpq" placeholder="搜索名称或命令，如 ms-settings:display" autocomplete="off">
    </div>
    <div class="lp-cats">${cats
      .map(
        (c) =>
          `<button data-lpcat="${c}" class="${launcherPopState.cat === c ? 'on' : ''}">${c}</button>`
      )
      .join('')}</div>
    <div class="lp-list">`;
  let lastCat = '';
  for (const e of list) {
    if (e.cat !== lastCat) {
      html += `<div class="lp-group">${escapeHtml(e.cat)}</div>`;
      lastCat = e.cat;
    }
    html += `<div class="lp-row" data-lpid="${escapeHtml(e.id)}" title="${escapeHtml(e.cmd)}">
      ${launcherSvg(e.icon)}
      <span class="lp-meta"><b>${escapeHtml(e.name)}</b><em>${escapeHtml(e.desc)}</em></span>
      <code>${escapeHtml(e.cmd)}</code>
    </div>`;
  }
  if (!list.length) html += `<div class="lp-group">没有匹配的入口</div>`;
  html += `</div><div class="lp-foot">点击即打开 · 失败写 launch.log 并 toast</div>`;
  pop.innerHTML = html;
  const input = pop.querySelector('#lpq');
  if (input) input.value = launcherPopState.q;
}

function syncLauncherPopRect() {
  const pop = $('#launcher-pop');
  if (!pop || pop.hidden) {
    invoke('set_menu_rect', { rect: null }).catch(() => {});
    return;
  }
  const r = pop.getBoundingClientRect();
  const d = dpr();
  invoke('set_menu_rect', {
    rect: [r.left * d, r.top * d, r.right * d, r.bottom * d]
  }).catch(() => {});
}

function openLauncherPop(w) {
  hideMenu();
  const pop = $('#launcher-pop');
  if (!pop) return;
  launcherPopState = { cat: '全部', q: '' };
  // 位置用设计像素；#stage 自己会被 scale，所以这里不用乘 S.scale。
  const left = Math.max(0, Math.min(w.x + w.w + 12, S.design.w - 292));
  const top = Math.max(0, Math.min(w.y, S.design.h - 388));
  pop.style.left = `${left}px`;
  pop.style.top = `${top}px`;
  // 弹层跟随这张卡的材质（单卡覆盖也认），而不是只跟全局 body
  pop.dataset.material = w.material || S.cfg.material || 'glass';
  pop.hidden = false;

  pop.onclick = (ev) => {
    if (ev.target.closest('#lpClose')) return closeLauncherPop();
    const cat = ev.target.closest('[data-lpcat]');
    if (cat) {
      launcherPopState.cat = cat.dataset.lpcat;
      renderLauncherPop();
      return;
    }
    const row = ev.target.closest('[data-lpid]');
    if (!row) return;
    const id = row.dataset.lpid;
    closeLauncherPop();
    invoke('open_launcher_entry', { id }).catch((err) =>
      toast(`打开「${launcherName(id)}」失败：${err?.message || err}`)
    );
  };
  pop.oninput = (ev) => {
    if (ev.target.id !== 'lpq') return;
    launcherPopState.q = ev.target.value;
    renderLauncherPop();
    const input = pop.querySelector('#lpq');
    if (input) {
      input.focus();
      input.setSelectionRange(input.value.length, input.value.length);
    }
  };

  // 标题栏拖动：鼠标位移是 CSS 像素，浮层坐标是设计像素，所以要除以 scale。
  pop.onpointerdown = (ev) => {
    if (ev.button !== 0 || !ev.target.closest('.lp-head') || ev.target.closest('#lpClose')) return;
    launcherDrag = {
      sx: ev.clientX,
      sy: ev.clientY,
      x: parseFloat(pop.style.left) || 0,
      y: parseFloat(pop.style.top) || 0
    };
    pop.setPointerCapture(ev.pointerId);
    ev.preventDefault();
  };
  pop.onpointermove = (ev) => {
    if (!launcherDrag) return;
    const dx = (ev.clientX - launcherDrag.sx) / (S.scale || 1);
    const dy = (ev.clientY - launcherDrag.sy) / (S.scale || 1);
    const x = Math.max(0, Math.min(launcherDrag.x + dx, S.design.w - pop.offsetWidth));
    const y = Math.max(0, Math.min(launcherDrag.y + dy, S.design.h - pop.offsetHeight));
    pop.style.left = `${x}px`;
    pop.style.top = `${y}px`;
    updateHit();
    syncLauncherPopRect();
  };
  const endDrag = (ev) => {
    if (!launcherDrag) return;
    launcherDrag = null;
    if (pop.hasPointerCapture?.(ev.pointerId)) pop.releasePointerCapture(ev.pointerId);
  };
  pop.onpointerup = endDrag;
  pop.onpointercancel = endDrag;

  renderLauncherPop();
  updateHit();
  syncLauncherPopRect();
}

function closeLauncherPop() {
  const pop = $('#launcher-pop');
  if (!pop || pop.hidden) return;
  pop.hidden = true;
  pop.innerHTML = '';
  pop.onclick = null;
  pop.oninput = null;
  pop.onpointerdown = null;
  pop.onpointermove = null;
  pop.onpointerup = null;
  pop.onpointercancel = null;
  launcherDrag = null;
  invoke('set_menu_rect', { rect: null }).catch(() => {});
  updateHit();
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

/* ---- 内置播放器：曲库浮层 ---- */

/** 曲目时长（毫秒 → m:ss）。 */
function fmtClock(ms) {
  const s = Math.max(0, Math.floor((Number(ms) || 0) / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

/** 打开曲库浮层。先摆位置再拉列表，避免第一帧闪在左上角。 */
async function openMusicPop(w) {
  const pop = $('#music-pop');
  if (!pop) return;
  hideMenu();
  closeLauncherPop();
  pop.dataset.material = w.material || S.cfg.material || 'glass';
  pop.innerHTML = `<div class="mp-empty">正在读取曲库…</div>`;
  pop.hidden = false;
  positionMusicPop(w);
  pop.onclick = (ev) => {
    if (ev.target.closest('#mpClose')) return closeMusicPop();
    const row = ev.target.closest('[data-mpindex]');
    if (!row) return;
    const index = Number(row.dataset.mpindex);
    invoke('music_play_index', { index }).catch((err) =>
      toast(`播放失败：${err?.message || err}`)
    );
  };
  updateHit();
  syncMusicPopRect();
  await loadMusicLibrary();
  renderMusicPop();
  positionMusicPop(w); // 列表撑开后高度会变，再校一次
  updateHit();
  syncMusicPopRect();
}

function positionMusicPop(w) {
  const pop = $('#music-pop');
  if (!pop) return;
  const pw = pop.offsetWidth || 320;
  const ph = pop.offsetHeight || 300;
  // 优先放在卡片上方；上面放不下再翻到下面
  let top = w.y - ph - 10;
  if (top < 8) top = Math.min(w.y + w.h + 10, S.design.h - ph - 8);
  const left = Math.max(8, Math.min(w.x + w.w - pw, S.design.w - pw - 8));
  pop.style.left = `${left}px`;
  pop.style.top = `${Math.max(8, top)}px`;
}

function renderMusicPop() {
  const pop = $('#music-pop');
  if (!pop || pop.hidden) return;
  const tracks = Array.isArray(S.musicLibrary) ? S.musicLibrary : [];
  const head = `<div class="mp-head">
      <div><b>播放列表</b><span>共 ${tracks.length} 首 · 点一首就播</span></div>
      <button id="mpClose" title="关闭" aria-label="关闭">×</button>
    </div>`;
  if (!tracks.length) {
    pop.innerHTML = `${head}<div class="mp-empty">曲库还是空的。在控制中心「音乐控制 → 音乐文件夹」里加一个目录，扫完就会出现在这里。</div>`;
    return;
  }
  const cur = musicSnapshotLocal();
  let html = `${head}<div class="mp-list">`;
  // 上千首一次性插 DOM 会卡：和曲库列表一样只列前 500 首
  const LIMIT = 500;
  tracks.slice(0, LIMIT).forEach((t, i) => {
    const on = !!cur && cur.title === t.title && (cur.artist || '') === (t.artist || '');
    html += `<button class="mp-row ${on ? 'on' : ''}" data-mpindex="${i}">
      <span class="mp-no">${i + 1}</span>
      <span class="mp-meta"><b>${escapeHtml(t.title || '未命名')}</b><em>${escapeHtml(
        [t.artist, t.album].filter(Boolean).join(' · ') || '未知歌手'
      )}</em></span>
      <span class="mp-dur">${t.dur > 0 ? fmtClock(t.dur) : '—'}</span>
    </button>`;
  });
  html += `</div><div class="mp-foot">${
    tracks.length > LIMIT ? `先列前 ${LIMIT} 首，共 ${tracks.length} 首` : '点一首即播 · 序号与曲库一致'
  }</div>`;
  pop.innerHTML = html;
}

/** 当前快照是不是本地播放器给的（决定列表里哪一行高亮）。 */
function musicSnapshotLocal() {
  return S.music && S.music.source === 'local' ? S.music : null;
}

/** 播放状态每秒都在变：只挪高亮，不重绘整个列表。 */
function paintMusicPop() {
  const pop = $('#music-pop');
  if (!pop || pop.hidden) return;
  const cur = musicSnapshotLocal();
  pop.querySelectorAll('[data-mpindex]').forEach((row) => {
    const t = S.musicLibrary[Number(row.dataset.mpindex)];
    row.classList.toggle(
      'on',
      !!cur && !!t && cur.title === t.title && (cur.artist || '') === (t.artist || '')
    );
  });
}

function syncMusicPopRect() {
  const pop = $('#music-pop');
  if (!pop || pop.hidden) return;
  const r = pop.getBoundingClientRect();
  const d = dpr();
  invoke('set_menu_rect', {
    rect: [r.left * d, r.top * d, r.right * d, r.bottom * d]
  }).catch(() => {});
}

function closeMusicPop() {
  const pop = $('#music-pop');
  if (!pop || pop.hidden) return;
  pop.hidden = true;
  pop.innerHTML = '';
  pop.onclick = null;
  // 右键菜单 / 系统入口浮层可能还开着，别把它们的矩形一起清掉
  const others = $('#menu')?.hidden === false || $('#launcher-pop')?.hidden === false;
  if (!others) invoke('set_menu_rect', { rect: null }).catch(() => {});
  updateHit();
}

/** 拉一次曲库。扫描完成后后端会推 music:library，这里只在需要时主动读。 */
let musicLibraryBusy = false;
async function loadMusicLibrary() {
  if (musicLibraryBusy) return;
  musicLibraryBusy = true;
  try {
    const lib = await invoke('music_library');
    S.musicLibrary = Array.isArray(lib?.tracks) ? lib.tracks : [];
  } catch (e) {
    console.warn('[music] 读取曲库失败', e);
  } finally {
    musicLibraryBusy = false;
  }
}

/* 桌面层不再有 modal / promptInput / 天气弹层：
 * 天气地区、分组命名、关于、组件库都搬进了控制中心（hub 窗口），
 * 那里有真正的输入焦点，也不用为了一个输入框把整窗鼠标强行接管。 */

let toastTimer = 0;
function toast(msg) {
  const el = $('#toast');
  el.textContent = msg;
  el.hidden = false;
  // 窗口只保留报上去的区域，弹出和收起都要立刻让窗口跟着变，否则 toast 会被裁掉
  scheduleHit();
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    el.hidden = true;
    scheduleHit();
  }, 2000);
}

/* ============================ 全局事件 ============================ */

function bindGlobalEvents() {
  $('#editbar').onclick = (e) => {
    const act = e.target.closest('[data-act]')?.dataset.act;
    if (act === 'add') openGal();
    if (act === 'done') setEdit(false);
  };

  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (!$('#menu').hidden) return hideMenu();
      if (S.edit) setEdit(false);
    }
    // 编辑模式下 Delete 移除最后一个选中的组件
    if (S.edit && (e.key === 'Delete' || e.key === 'Backspace') && document.activeElement?.tagName !== 'TEXTAREA') {
      const hit = document.querySelector('.card:focus-within');
      if (hit) removeWidget(hit.dataset.id);
    }
  });

  // 点菜单外面 = 关菜单。点在窗口之外（桌面空白、别的应用）时页面收不到这个
  // pointerdown，那一路由后端的 menu:outside 兜底。
  document.addEventListener('pointerdown', (e) => {
    if ($('#menu').hidden) return;
    if (e.target.closest('#menu')) return;
    hideMenu();
  });

  // 兜底：桌面层里没有需要「系统右键菜单」的地方。卡片、收纳面板、自绘菜单
  // 各自的处理器都会先 preventDefault；走到这里的只剩「窗口正好接管鼠标时的空白处」
  // （菜单开着、编辑态、拖拽中），这一下右键不该冒出 WebView 的默认菜单。
  // 平时窗口是穿透的，空白处的右键根本到不了页面，Windows 桌面菜单照旧。
  document.addEventListener('contextmenu', (e) => {
    if (!e.defaultPrevented) e.preventDefault();
  });

  window.addEventListener('resize', () => {
    layoutStage();
    syncPanelMaxHeight($('#organizer'), S.cfg?.organizer);
    updateHit();
  });

  // 后端数据
  S.counters = { metrics: 0, weather: 0, desktop: 0 };

  listen('metrics', (e) => {
    S.counters.metrics++;
    S.metrics = e.payload;
    for (const m of S.mounted.values()) m.inst?.metrics?.(e.payload);
    paintOrganizerNet($('#organizer'), e.payload);
  });

  // 音乐卡的三路数据：播放状态（约 1s 一拍）、歌词（换歌时查一次）、
  // 音频电平（播放中约 30Hz；静音时后端会自动降到 5Hz）
  listen('music', (e) => {
    S.music = e.payload || null;
    for (const m of S.mounted.values()) m.inst?.music?.(S.music);
    // 曲库浮层开着时只挪高亮，别每秒重绘整份列表
    paintMusicPop();
  });
  // 内置播放器扫完曲库：缓存下来，浮层开着就立刻重画
  listen('music:library', (e) => {
    const p = e.payload || {};
    if (Array.isArray(p.tracks)) S.musicLibrary = p.tracks;
    if (!$('#music-pop')?.hidden) renderMusicPop();
  });
  listen('music:level', (e) => {
    for (const m of S.mounted.values()) m.inst?.level?.(e.payload);
  });
  listen('music:lyric', (e) => {
    const p = e.payload;
    if (S.music && p && p.id === S.music.lyric_id) S.music.lyric = p.lines || [];
    for (const m of S.mounted.values()) m.inst?.lyric?.(p);
  });
  // 拖动进度：SMTC 可能拒绝，卡片用它把乐观进度弹回并提示
  listen('music:seek-result', (e) => {
    const p = e.payload;
    for (const m of S.mounted.values()) m.inst?.seekResult?.(p);
    if (p && p.ok === false) toast('这个播放器不支持拖动进度');
  });

  listen('weather', (e) => applyWeather(e.payload));  listen('weather:error', (e) => {
    const region = e.payload?.region || '';
    for (const [id, m] of S.mounted) {
      const wc = (S.cfg?.widgets || []).find((x) => x.id === id);
      if (wc?.kind !== 'weather') continue;
      if (!region || weatherRegionOf(wc) === region) m.inst?.weatherError?.();
    }
  });

  listen('desktop:changed', () => refreshDesktop());

  // 启动时后台检查到新版本：只提示一句，不弹窗抢焦点
  listen('update:available', (e) => {
    if (e.payload?.has_update) {
      toast(`发现新版本 v${e.payload.latest}，左键托盘 → 关于 里可更新`);
    }
  });

  // 控制中心发来的操作：布局、空位、热区、落盘都在这边执行，算法只有一份
  listen('hub:action', (e) => handleHubAction(e.payload));

  // 后端改过配置（天气地区、分组、自启、自动更新、以及本窗口自己的落盘）
  listen('config:changed', (e) => onConfigChanged(e.payload));

  // 干净截图时后端会重抓一张不含其它窗口的底图，这里直接换掉
  listen('glass:update', (e) => {
    if (!e.payload) return;
    S.shot = e.payload;
    paintShotVars();
  });

  // ---- 托盘菜单的动作 ----
  // 菜单本体在独立小窗里（traymenu.html + js/traymenu.js）：那个窗口自己是
  // alwaysOnTop，所以不会再被别的窗口压住，桌面层也不必为了菜单临时抬层。
  // 这里只负责「点了哪一项」，改完配置再把勾选态推回小窗。
  const pushTrayState = () =>
    emitTo('traypop', 'tray:state', {
      autostart: !!S.cfg.autostart,
      seconds: S.cfg.show_seconds !== false
    }).catch(() => {});

  listen('tray:act', async (e) => {
    const act = String(e.payload || '');
    switch (act) {
      case 'hub':
        // view 传 null：沿用控制中心上次停留的页面，冷启动时走默认页。
        // 不能用 toggle_hub —— 菜单点了就是要「打开」，不该把已开的窗口收起来。
        openHub(null);
        break;
      case 'root':
        invoke('open_root').catch(() => {});
        break;
      case 'conf':
        invoke('open_config_dir').catch(() => {});
        break;
      case 'quit':
        invoke('hub_log', { msg: '[tray] 主窗口收到 quit' }).catch(() => {});
        invoke('quit_app').catch((err) =>
          invoke('hub_log', { msg: `[tray] quit_app 失败：${err?.message || err}` }).catch(() => {})
        );
        break;
      case 'autostart': {
        // 勾选切换不关菜单，和原生勾选菜单的行为一致
        const want = !S.cfg.autostart;
        try {
          S.cfg.autostart = !!(await invoke('set_autostart', { on: want }));
          syncConfig();
        } catch (err) {
          // 写注册表失败：勾选态回滚到真实值，并明确提示。
          // 以前这里 catch {} 静默吞掉，界面显示「已开」但系统里其实没有。
          S.cfg.autostart = !!(await invoke('get_autostart').catch(() => !!S.cfg.autostart));
          toast(`开机自启设置失败：${err?.message || err}`);
        }
        pushTrayState();
        break;
      }
      case 'seconds': {
        const next = !(S.cfg.show_seconds !== false);
        S.cfg.show_seconds = next;
        setShowSeconds(next);
        paintOrganizerClock($('#organizer'), next);
        for (const inst of S.mounted.values()) inst?.tick?.();
        save();
        pushTrayState();
        break;
      }
    }
  });

  listen('menu:outside', () => {
    // 卡片右键菜单、系统入口浮层与曲库浮层共用一个后端矩形槽位：点外面时都该收起。
    // 托盘小窗自己也在听这个事件（见 js/traymenu.js）。
    if (!$('#menu').hidden) hideMenu();
    closeLauncherPop();
    closeMusicPop();
  }).catch(() => {});

  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') closeLauncherPop();
  });

  // 调试：FY_UI=traymenu|traybottom|trayright|trayleft|traytop 直接弹托盘菜单，
  // 核对四种任务栏位置下的落点。菜单本体在 traypop 小窗里，这里只伪造一条托盘
  // 事件的负载把它叫出来（和真机上后端发的那条同构，坐标全是屏幕物理像素）。
  const trayEdge = {
    traymenu: 'bottom',
    traybottom: 'bottom',
    trayright: 'right',
    trayleft: 'left',
    traytop: 'top'
  }[S.uitest];
  if (trayEdge)
    setTimeout(() => {
      const d = dpr();
      const W = window.innerWidth;
      const H = window.innerHeight;
      const t = 48; // 任务栏厚度（CSS 像素）
      const s = 40; // 图标边长
      // 假造一条 48px 厚的任务栏贴在该条边上，图标取该条边的中段
      const icon =
        trayEdge === 'right'
          ? { x: (W - t) * d, y: ((H - s) / 2) * d, wa: [0, 0, (W - t) * d, H * d] }
          : trayEdge === 'left'
            ? { x: 0, y: ((H - s) / 2) * d, wa: [t * d, 0, (W - t) * d, H * d] }
            : trayEdge === 'top'
              ? { x: ((W - s) / 2) * d, y: 0, wa: [0, t * d, W * d, (H - t) * d] }
              : { x: (W - 140) * d, y: (H - 120) * d, wa: [0, 0, W * d, (H - t) * d] };
      emitTo('traypop', 'tray:open-menu', {
        ...icon,
        w: s * d,
        h: s * d,
        sw: W * d,
        sh: H * d
      }).catch(() => {});
      // 等 1.5s 是因为菜单在小窗里，得等它的 WebView 挂好监听才收得到这条事件
    }, 1500);

  // 托盘切换「时钟显示秒」：改全局开关后手动 tick 一次，不必重建卡片。
  // 注意回调拿到的是事件对象，开关值在 payload 里——直接 `!!on` 会永远是 true，
  // 这正是「关掉了却还在显示秒」的原因。
  listen('clock:seconds', (e) => {
    const on = !!e.payload;
    S.cfg.show_seconds = on;
    setShowSeconds(on);
    paintOrganizerClock($('#organizer'), on);
    for (const inst of S.mounted.values()) inst?.tick?.();
  });

  // 收纳面板标题栏的时间每秒走一格（是否显示秒由 show_seconds 决定）
  paintOrganizerClock($('#organizer'), S.cfg.show_seconds !== false);
  setInterval(() => paintOrganizerClock($('#organizer'), S.cfg?.show_seconds !== false), 1000);

  // 从资源管理器拖文件进来：按落点判断要收进哪个格子
  const onDragPos = (payload) => {
    const p = payload?.position || payload;
    if (!p || typeof p.x !== 'number') return null;
    return { x: p.x / dpr(), y: p.y / dpr() };
  };

  listen('tauri://drag-enter', () => {
    S.force = true;
    updateHit();
  });

  listen('tauri://drag-leave', () => {
    S.force = false;
    updateHit();
  });

  listen('tauri://drag-drop', async (e) => {
    S.force = false;
    const paths = e.payload?.paths || [];
    const pos = onDragPos(e.payload);
    if (!paths.length || !pos) return;
    const gid = groupAtPoint($('#organizer'), pos.x, pos.y);
    if (!gid) return;
    await handlers.moveInto(paths, gid);
  });

  // 每 500ms 兜一次热区，防止某些布局变化没触发上报。
  // 句柄留着给 pagehide 清掉，否则页面重建后会有两条定时器一起跑。
  hitTimer = setInterval(updateHit, 500);

  // 退订统一由 bridge.js 的 pagehide 处理；这里只清自己的定时器。
  window.addEventListener('pagehide', () => clearInterval(hitTimer));

  loadWeatherOnce();
}

/** 天气地区列表来自后端配置，第一个是默认地区。 */
function weatherRegions() {
  return Array.isArray(S.cfg?.weather_regions) ? S.cfg.weather_regions : [];
}

/** 组件实际用哪个地区：绑定失效（地区被删）时回落到第一个。 */
function weatherRegionOf(w) {
  const all = weatherRegions();
  const id = w?.weather_region || '';
  return all.some((r) => r.id === id) ? id : all[0]?.id || '';
}

function weatherFor(w) {
  const all = weatherRegions();
  const id = weatherRegionOf(w);
  return S.wx.get(id) || (all.length ? null : S.wx.get('') || null);
}

async function loadWeatherOnce() {
  try {
    const all = await invoke('weather_now');
    if (Array.isArray(all) && all.length) all.forEach(applyWeather);
    else invoke('weather_refresh');
  } catch {
    /* 天气失败不影响主流程 */
  }
}

function applyWeather(w) {
  if (!w || typeof w !== 'object') return;
  const regions = weatherRegions();
  const region = w.region || regions[0]?.id || '';
  S.counters.weather = (S.counters.weather || 0) + 1;
  S.wx.set(region, w);
  // 只把数据发给绑在这个地区上的天气卡，其它卡保持自己的地区
  for (const [id, m] of S.mounted) {
    const wc = (S.cfg?.widgets || []).find((x) => x.id === id);
    if (wc?.kind !== 'weather') continue;
    if (!regions.length || weatherRegionOf(wc) === region) m.inst?.weather?.(w);
  }
}

boot().catch((e) => {
  console.error('[fy] 启动失败', e);
  // 到这里渲染层是真的失败了，错误屏才是唯一内容。
  // 窗口可能已经被裁成组件区（WebView2 重载页面时还留着上一轮的热区），
  // 先恢复整窗，否则这条铺满全屏的提示会被区域裁掉、只剩几个字。
  // 用 invoke 而不是写入页面：不依赖任何 DOM 节点，`#stage` 不在了也能执行。
  invoke('set_hit_regions', { rects: [], paint: [], force: true }).catch(() => {});
  document.body.innerHTML = `
    <div style="position:fixed;inset:0;display:grid;place-items:center;background:rgba(20,14,10,.92);color:#ffd9c7;
                font:12.5px/1.7 ui-monospace,Consolas,monospace;padding:40px">
      <div style="max-width:720px">
        <div style="font-size:15px;font-weight:700;color:#fff;margin-bottom:10px">fy-desktop 启动失败</div>
        <div style="color:#ffb08a;margin-bottom:10px">${escapeHtml(e?.message || String(e))}</div>
        <pre style="white-space:pre-wrap;color:#e8cfc2;margin:0">${escapeHtml(e?.stack || '')}</pre>
      </div>
    </div>`;
});
