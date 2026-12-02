/**
 * 独立弹窗小窗（label = dlg）。
 *
 * 桌面卡片上改天气地区 / 新建分组 / 重命名分组时用的小窗口。
 * 它和控制中心没有任何关系：控制中心不会跟着弹出来，窗口尺寸就是弹窗卡片本身，
 * 自己画背景、自己处理表单。圆角预设由 CSS 变量按全局设置换算，直角 / 小圆角 /
 * 经典 / 柔和 / 连续五种都生效，不靠 Win32 区域裁剪。
 */

import { invoke, invokeRetry, listen } from './bridge.js';

const $ = (s, r = document) => r.querySelector(s);
const esc = (s) =>
  String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

// 和 hub.css 圆角预设的半径补偿一致：
// small=14*0.45，soft=14*1.19，continuous=14*1.84，square 直接 0。
const RADIUS = { square: 0, small: 6, classic: 14, soft: 17, continuous: 26 };

const D = { cfg: null, version: '' };
let toastTimer = 0;
let lastIntentSeq = 0; // 事件与 pending 兜底可能送同一份意图，按后端序号去重

const appWindow = (() => {
  try {
    return window.__TAURI__?.window?.getCurrentWindow?.() || null;
  } catch {
    return null;
  }
})();

/** 圆角与材质跟随全局配置。控制中心改完 set_corners 会广播 config:changed。 */
function applyStyle(cfg) {
  if (!cfg) return;
  D.cfg = cfg;
  // 和控制中心 applyUi() 同一套公式：按可用屏宽放大，上限 1.5
  const ui = Math.min(1.5, Math.max(1, (screen.availWidth || 1920) / 2880));
  document.documentElement.style.setProperty('--ui', String(ui));
  document.body.dataset.mat = ['glass', 'dusk', 'solid', 'spectrum'].includes(cfg.material) ? cfg.material : 'glass';
  const corner = cfg.corners;
  document.documentElement.dataset.corners = corner || 'continuous';
  // 和控制中心用同一套渐进增强：WebView2 不支持 corner-shape 时，hub.css 里的
  // 半径补偿整块不生效，那边就是「直角 0 / 其余 14px」。这里照抄，保证两边一致。
  const shaped = CSS.supports('corner-shape: superellipse(2)');
  const radius = shaped ? RADIUS[corner] ?? 14 : corner === 'square' ? 0 : 14;
  document.documentElement.style.setProperty('--dlg-radius', `${radius}px`);
}

function toast(msg) {
  const el = $('#toast');
  el.textContent = String(msg);
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    el.hidden = true;
  }, 2400);
}

/** 弹窗是模态的，Tab 不该跑到背后的窗口/桌面。 */
function trapFocus(e) {
  const nodes = [
    ...document.querySelectorAll(
      'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
    )
  ].filter((el) => el.getClientRects().length > 0);
  if (!nodes.length) return;
  const first = nodes[0];
  const last = nodes[nodes.length - 1];
  if (e.shiftKey && document.activeElement === first) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && document.activeElement === last) {
    e.preventDefault();
    first.focus();
  }
}

function close() {
  invoke('dlg_hide').catch(() => {});
}

/** 头 + 脚的公共骨架，表单部分由各自的函数填。 */
function shell(title, desc, body, okText, danger, inlineActions = false) {
  $('#box').innerHTML = `<div class="dlg" role="dialog" aria-modal="true" aria-label="${esc(title)}">
      <div class="dlg-head">
        <div>
          <h3>${esc(title)}</h3>
          ${desc ? `<p>${esc(desc)}</p>` : ''}
        </div>
        <button class="dlg-x" data-x title="关闭 (Esc)" aria-label="关闭">
          <svg viewBox="0 0 12 12" width="11" height="11" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M3 3l6 6M9 3l-6 6"/></svg>
        </button>
      </div>
      <div class="dlg-body">${body}</div>
      ${inlineActions
        ? ''
        : `<div class="dlg-foot">
        <button class="btn" data-cancel>取消</button>
        ${okText ? `<button class="btn primary ${danger ? 'dlg-danger' : ''}" data-ok>${esc(okText)}</button>` : ''}
      </div>`}
    </div>`;
  $('[data-x]').onclick = close;
  $('[data-cancel]').onclick = close;
  // 标题行就是抓手：按下它拖整扇小窗，按钮上按下不算（否则关不掉）
  $('.dlg-head').addEventListener('mousedown', (e) => {
    if (e.button !== 0 || e.target.closest('button')) return;
    appWindow?.startDragging?.();
  });
  const box = $('#box .dlg');
  box.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && e.target.tagName === 'INPUT' && !e.target.dataset.noEnter) {
      e.preventDefault();
      $('[data-ok]')?.click();
    }
  });
  return box;
}

function weatherRegions() {
  const list = Array.isArray(D.cfg?.weather_regions) ? D.cfg.weather_regions : [];
  return list.length ? list : D.cfg?.weather ? [{ id: '', ...D.cfg.weather }] : [];
}

/**
 * 搜索并保存一个地区。
 * 传 `region` 是改已有地区；否则新增，`widgetId` 有值时把新地区绑到那张天气卡。
 */
function openWeatherSearch({ region = null, widgetId = '' } = {}) {
  const cur = region || {};
  const box = shell(
    region ? '修改天气地区' : '添加天气地区',
    '支持省 / 市 / 区县，如「西湖区」。回车搜索，选中即生效。',
    `<div class="dlg-row">
       <input class="dlg-input" id="place-q" placeholder="输入地名" value="${esc(cur.city || '')}" data-no-enter="1" />
       <button class="btn primary" data-search>搜索</button>
     </div>
     <div class="dlg-list" id="place-list"><div class="dlg-tip">搜索后从列表里选一个地区。</div></div>`,
    ''
  );

  const input = $('#place-q', box);
  const list = $('#place-list', box);
  const search = async () => {
    const q = input.value.trim();
    if (!q) return;
    list.innerHTML = '<div class="dlg-tip">搜索中…</div>';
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
        try {
          if (region?.id) {
            await invoke('update_weather_region', {
              id: region.id,
              label: p.label,
              name: p.name,
              lat: p.lat,
              lon: p.lon
            });
          } else {
            const newId = await invoke('add_weather_region', {
              label: p.label,
              name: p.name,
              lat: p.lat,
              lon: p.lon
            });
            if (widgetId && newId) {
              await invoke('set_widget_weather_region', { id: widgetId, region: newId });
            }
          }
          close();
        } catch (err) {
          // 失败时别关窗，否则提示跟着窗口一起没了
          toast(`设置失败：${err?.message || err}`);
        }
      };
    });
  };
  $('[data-search]', box).onclick = search;
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      search();
    }
  });
  return input;
}

/** 桌面双击天气卡：给这张卡挑地区，也能现场新建。 */
function openWeatherPicker(d) {
  const regions = weatherRegions();
  const widget = (D.cfg?.widgets || []).find((w) => w.id === d.id);
  const curId = widget?.weather_region || regions[0]?.id || '';
  const box = shell(
    '选择天气地区',
    '这张天气卡单独用一个地区；加新地区后会自动绑过来。',
    `<div class="dlg-list">${regions
      .map(
        (r) => `<button class="place-item" data-region="${esc(r.id)}">
          <b>${esc(r.city || r.admin || '未设置')}${r.id === curId ? ' · 当前' : ''}</b><span>${esc(r.admin || '')}</span>
        </button>`
      )
      .join('')}
      <button class="place-item" data-new><b>＋ 添加地区</b><span>搜索城市或区县</span></button>
    </div>`,
    ''
  );
  box.querySelectorAll('[data-region]').forEach((btn) => {
    btn.onclick = async () => {
      try {
        await invoke('set_widget_weather_region', { id: d.id, region: btn.dataset.region });
        close();
      } catch (err) {
        toast(`切换失败：${err?.message || err}`);
      }
    };
  });
  box.querySelector('[data-new]').onclick = async () => {
    const focus = openWeatherSearch({ widgetId: d.id });
    await place();
    setTimeout(() => focus?.focus(), 0);
  };
  return null;
}

function openGroup(d) {
  const rename = d.type === 'groupRename';
  const group = (D.cfg?.organizer?.groups || []).find((g) => g.id === d.id) || {
    id: d.id,
    name: d.name || ''
  };
  const box = shell(
    rename ? '重命名分组' : '新建分组',
    rename ? '改的是磁盘上的文件夹名，里面的文件会一起跟着改。' : '分组名就是文件夹名，之后也能再改。',
    `<div class="dlg-row grp-row">
       <input class="dlg-input" id="grp-name" placeholder="例如：设计素材" value="${esc(group.name || '')}" maxlength="40" />
       <button class="btn" data-cancel>取消</button>
       <button class="btn primary" data-ok>${rename ? '保存' : '创建'}</button>
     </div>
     <div class="dlg-err" id="grp-err" hidden></div>`,
    '', // 按钮已在输入行里
    false,
    true
  );
  $('[data-ok]', box).onclick = async () => {
    const input = $('#grp-name', box);
    const err = $('#grp-err', box);
    const name = input.value.trim();
    if (!name) {
      err.hidden = false;
      err.textContent = '分组名不能为空';
      input.focus();
      return;
    }
    err.hidden = true;
    try {
      if (rename) await invoke('rename_group', { id: group.id, name });
      else await invoke('create_group', { name });
      close();
    } catch (e) {
      err.hidden = false;
      err.textContent = String(e?.message || e);
    }
  };
  return $('#grp-name', box);
}

function log(msg) {
  // WebView2 的 console 不进终端，借 hub_log 把关键节点打出来
  invoke('hub_log', { msg: `[dlg] ${msg}` }).catch(() => {});
}

/** 量卡片、贴底图、缩窗口、显示。窗口尺寸 = 卡片尺寸，四角只露出底图。 */
async function place() {
  // 不能用 requestAnimationFrame：这个窗口初始 visible:false，隐藏窗口里 rAF 不回调，
  // 之前就死在这里，dlg_fit / dlg_show 永远执行不到。getBoundingClientRect 会强制布局，
  // 同步量就够了。
  const card = $('#box .dlg');
  if (!card) {
    log('没有卡片，跳过定位');
    return;
  }
  const rect = card.getBoundingClientRect();
  const w = Math.ceil(rect.width);
  const h = Math.ceil(rect.height);
  if (!w || !h) return;
  const x = Math.round((screen.availWidth - w) / 2);
  const y = Math.round((screen.availHeight - h) / 2);

  log(`定位 ${w}x${h} @ (${x},${y})`);
  try {
    await invoke('dlg_fit', { w, h, x, y });
    log('已显示');
  } catch (e) {
    console.warn('[dlg] 显示失败', e);
    toast('弹窗显示失败，请重试');
    throw e;
  }
}

async function open(intent) {
  const seq = Number(intent?.seq) || 0;
  if (seq && seq <= lastIntentSeq) {
    log(`忽略重复意图 ${seq}`);
    return;
  }
  if (seq) lastIntentSeq = seq;
  const d = intent?.dialog;
  if (!d || typeof d !== 'object') return;
  log(`收到意图 ${d.type}`);
  // 控制中心可能刚改过圆角/材质：每次打开都重新取一次，不用等窗口重新创建
  try {
    applyStyle(await invoke('dlg_config'));
  } catch (e) {
    console.warn('[dlg] 读取配置失败，沿用启动值', e);
  }
  let focus;
  if (d.type === 'weather') focus = openWeatherSearch({ region: weatherRegions()[0] || null });
  else if (d.type === 'weatherPick') focus = openWeatherPicker(d);
  else if (d.type === 'groupCreate') focus = openGroup(d);
  else if (d.type === 'groupRename') focus = openGroup(d);
  else return;
  await place();
  setTimeout(() => {
    focus?.focus();
    focus?.select?.();
  }, 0);
}

async function boot() {
  const b = await invokeRetry('dlg_boot');
  applyStyle(b.config);
  D.version = b.version || '';
  log('页面就绪');

  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') close();
    else if (e.key === 'Tab') trapFocus(e);
  });
  // 开着的时候控制中心改了圆角/材质也立刻跟上（后端 config:changed 是全局广播）
  listen('config:changed', (e) => applyStyle(e.payload)).catch(() => {});
  listen('dlg:intent', (e) => {
    open(e.payload).catch((err) => {
      console.warn('[dlg] 打开意图失败', err);
      toast('弹窗打开失败，请重试');
    });
  }).catch((err) => console.warn('[dlg] 订阅意图失败', err));

  // 冷启动：窗口还没加载完时意图只存在后端 pending 里，这里补取一次
  if (b.pending) {
    await open(b.pending).catch((err) => console.warn('[dlg] 启动意图失败', err));
    return;
  }
  try {
    const b2 = await invoke('dlg_boot');
    if (b2?.pending) {
      await open(b2.pending).catch((err) => console.warn('[dlg] 补取意图失败', err));
    }
  } catch {
    /* 没新意图就停着，等下一次 dlg:intent */
  }
}

boot().catch((err) => {
  console.error('[dlg] 启动失败', err);
  document.body.innerHTML = `<div class="dlg-tip">弹窗启动失败：${esc(err?.message || err)}</div>`;
});
