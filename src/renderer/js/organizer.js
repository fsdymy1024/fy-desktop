/**
 * 桌面收纳面板。
 *
 * 每个分组就是磁盘上的一个真实文件夹（桌面/fy-desktop/<组名>），
 * 所以「拖进格子」= 真的移动文件，双击 = 真的打开。
 * 最后一组「待整理」是虚拟的：显示桌面上还没进任何格子的东西。
 */

import { esc, linkRate, pad2, spark, speed } from './util.js';

// 面板宽度固定为两张中号组件 + 一条缝（426，不可拖拽改宽）。
// 在这个宽度下每排 7 格：格子约 53px 见方，图标与圆角按比例缩小，风格比例不变；
// 7 列比 6 列多放一项，三排就能展示 20 项。
const COLS = 7;
// 预览条数按「整行铺满」定：13 项 + 「更多」= 14 = 两排（COLS 7）
const LOOSE_PREVIEW = COLS * 2 - 1;

const ICON_CACHE = new Map();
let renderToken = 0;
let looseExpanded = false;

/** 兜底调色板。正常由后端 `boot.palette` 下发（和新建分组取色同一套），
 *  只有拿不到时才用这份，避免加载早期出现没有颜色的色块。 */
const PALETTE = ['#3d8bf0', '#b16ce0', '#2fa27c', '#e2712c', '#8d9aa6', '#d94f70', '#0f9bb0'];

function hash(s) {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) >>> 0;
  return h;
}

function placeholder(item, groupId, palette) {
  const letter = (item.name.replace(/\.[^.]+$/, '').trim()[0] || '·').toUpperCase();
  const color = palette[hash(item.name + groupId) % palette.length];
  return `<span class="ph" style="background:${color}">${esc(letter)}</span>`;
}

function cellHtml(item, groupId, palette, extraClass = '') {
  // 格子可 Tab 聚焦、Enter 打开：纯鼠标操作对键盘用户等于不可用
  const label = esc(item.name);
  return `<div class="cell ${extraClass}" data-path="${esc(item.path)}" data-group="${esc(groupId)}"
      draggable="true" title="${label}" aria-label="${label}" tabindex="0">
      <div class="ic" data-path="${esc(item.path)}">${placeholder(item, groupId, palette)}</div>
      <span class="lb">${esc(item.name.replace(/\.[^.]+$/, ''))}</span>
    </div>`;
}

function padCells(count) {
  const rest = (COLS - (count % COLS)) % COLS;
  if (!count || !rest) return '';
  return Array(rest)
    .fill('<div class="cell empty"><div class="ic"></div><span class="lb">空位</span></div>')
    .join('');
}

function shelfHtml(group, folded, isLoose, palette) {
  const items = group.items || [];
  const shown = isLoose && !looseExpanded ? items.slice(0, LOOSE_PREVIEW) : items;
  const more = items.length - shown.length;

  const cells =
    shown.map((it) => cellHtml(it, group.id, palette)).join('') +
    padCells(shown.length) +
    (more > 0
      ? `<div class="cell" data-more="1" title="展开全部 ${items.length} 项">
           <div class="ic"><span class="ph" style="background:rgba(120,90,70,.42)">+${more}</span></div>
           <span class="lb">更多</span>
         </div>`
      : '');

  const empty = !items.length
    ? `<div class="shelf-hint">${isLoose ? '桌面已经很干净' : '空 · 把快捷方式拖进来'}</div>`
    : `<div class="cells" style="--cols:${COLS}">${cells}</div>`;

  // 折叠只对真实分组有意义：「待整理」是虚拟分组，收起它没有可隐藏的内容，
  // 所以整行不给点击语义，那个小三角也不渲染（以前点了没反应，像坏了）。
  const headAttrs = isLoose
    ? ''
    : ` role="button" tabindex="0" aria-expanded="${folded ? 'false' : 'true'}"`;
  // 小三角是纯视觉提示：整行已经是 button（带 aria-expanded），
  // 再让读屏单独播报一次按钮就成了两个控件干一件事
  const foldBtn = isLoose
    ? ''
    : `<button class="fold" data-fold="${esc(group.id)}" tabindex="-1" aria-hidden="true"
         title="${folded ? '展开' : '折叠'}">
          <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 4.5L6 8l3.5-3.5"/></svg>
        </button>`;

  return `<div class="shelf ${folded ? 'folded' : ''}" data-g="${esc(group.id)}">
      <div class="shelf-head" data-g="${esc(group.id)}"${headAttrs}>
        <span class="swatch" style="background:${esc(group.color || '#8d9aa6')}"></span>
        <h3>${esc(group.name)}</h3>
        <span class="count">${items.length}</span>
        ${foldBtn}
      </div>
      ${folded ? '' : empty}
    </div>`;
}

export function renderOrganizer(el, cfg, view, handlers) {
  const token = ++renderToken;
  const scrollTop = el.querySelector('.shelves')?.scrollTop || 0;
  // 配色以后端下发的为准，前端这份只是兜底
  const palette =
    Array.isArray(handlers?.palette) && handlers.palette.length ? handlers.palette : PALETTE;

  const groups = view
    ? view.groups.map((g) => ({ ...g }))
    : cfg.organizer.groups.map((g) => ({ ...g, items: [] }));

  const loose = {
    id: '__loose',
    name: '待整理',
    color: '#c9a227',
    items: view?.loose || []
  };

  const foldedIds = new Set(cfg.organizer.folded || []);
  // 所有分组都折起来了才把按钮切成「全部展开」
  const allFolded = groups.length > 0 && groups.every((g) => foldedIds.has(g.id));
  const total = groups.reduce((n, g) => n + (g.items?.length || 0), 0);

  el.innerHTML = `
    <div class="body">
      <div class="org-head">
        <span class="org-title">桌面收纳</span>
        <span class="org-sub">${groups.length} 组 · ${total} 项</span>
        <span class="org-time num" aria-hidden="true"></span>
        <div class="org-tools">
          <button class="iconbtn" data-act="fold-all" title="${allFolded ? '全部展开' : '全部折叠'}">
            ${
              allFolded
                ? '<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M3 3.4L6 6l3-2.6"/><path d="M3 6.9L6 9.5l3-2.6"/></svg>'
                : '<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M3 8.6L6 6l3 2.6"/><path d="M3 5.1L6 2.5l3 2.6"/></svg>'
            }
          </button>
          <button class="iconbtn" data-act="add-group" title="新建分组">
            <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M6 2.5v7M2.5 6h7"/></svg>
          </button>
          <button class="iconbtn" data-act="open-root" title="在资源管理器中打开收纳文件夹">
            <svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M1.6 4.2a1 1 0 0 1 1-1h3l1.2 1.6h4.6a1 1 0 0 1 1 1v4.4a1 1 0 0 1-1 1H2.6a1 1 0 0 1-1-1z"/></svg>
          </button>
          <button class="iconbtn" data-act="refresh" title="重新扫描">
            <svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><path d="M2 7a5 5 0 1 0 1.6-3.7"/><path d="M2 2.4v2.8h2.8"/></svg>
          </button>
        </div>
      </div>
      <div class="shelves">
        ${groups.map((g) => shelfHtml(g, foldedIds.has(g.id), false, palette)).join('')}
        ${shelfHtml(loose, false, true, palette)}
      </div>
      <div class="org-foot">
        <div class="org-net pf-row" aria-label="网络速率">
          <div class="pf-item" data-net="down" style="--pf-hue:#3d8bf0">
            <div class="pf-head"><i class="pf-dot"></i><span class="pf-n">下行</span><em class="pf-cap"></em></div>
            <div class="pf-plot">
              <svg class="pf-spark" preserveAspectRatio="none"></svg>
              <div class="pf-data"><div class="pf-v"></div></div>
            </div>
          </div>
          <div class="pf-item" data-net="up" style="--pf-hue:#a98a76">
            <div class="pf-head"><i class="pf-dot"></i><span class="pf-n">上行</span><em class="pf-cap"></em></div>
            <div class="pf-plot">
              <svg class="pf-spark" preserveAspectRatio="none"></svg>
              <div class="pf-data"><div class="pf-v"></div></div>
            </div>
          </div>
        </div>
        <button class="pbtn" data-act="tidy">
          <svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M2 4h10M5.6 4V2.6h2.8V4M3.4 4l.6 8h6l.6-8"/></svg>
          一键整理
        </button>
      </div>
    </div>`;

  const shelves = el.querySelector('.shelves');
  if (shelves && scrollTop) shelves.scrollTop = scrollTop;

  // ---- 图标：先用色块占位，再分批取真实图标 ----
  const slots = [...el.querySelectorAll('.cell .ic[data-path]')];
  const missing = [...new Set(slots.map((s) => s.dataset.path))].filter((p) => !ICON_CACHE.has(p));

  const apply = () => {
    if (token !== renderToken) return;
    el.querySelectorAll('.cell .ic[data-path]').forEach((node) => {
      const url = ICON_CACHE.get(node.dataset.path);
      if (url && node.querySelector('.ph')) {
        node.innerHTML = `<img src="${url}" alt="" draggable="false">`;
      }
    });
  };
  apply();

  if (missing.length) {
    (async () => {
      for (let i = 0; i < missing.length; i += 8) {
        const chunk = missing.slice(i, i + 8);
        try {
          const pairs = await handlers.icons(chunk);
          for (const [p, url] of pairs) ICON_CACHE.set(p, url);
        } catch {
          /* 单个图标失败不该影响整个面板 */
        }
        apply();
        if (token !== renderToken) return;
      }
    })();
  }

  // ---- 事件 ----
  el.onclick = (e) => {
    const foldBtn = e.target.closest('[data-fold]');
    if (foldBtn) {
      handlers.fold(foldBtn.dataset.fold);
      return;
    }
    // 整行都能点：不用瞄准右边那个 16px 的小三角。按钮先匹配并 return，
    // 所以点按钮不会因为冒泡到这里再折一次。
    const head = e.target.closest('.shelf-head[data-g]');
    if (head && head.dataset.g !== '__loose') {
      handlers.fold(head.dataset.g);
      return;
    }
    const act = e.target.closest('[data-act]')?.dataset.act;
    if (act === 'fold-all') return handlers.foldAll();
    if (act === 'add-group') return handlers.addGroup();
    if (act === 'open-root') return handlers.openRoot();
    if (act === 'refresh') return handlers.refresh();
    if (act === 'tidy') return handlers.tidy();

    const more = e.target.closest('[data-more]');
    if (more) {
      looseExpanded = true;
      handlers.rerender();
      return;
    }

    const cell = e.target.closest('.cell[data-path]');
    if (cell) handlers.open(cell.dataset.path);
  };

  // 键盘：分组标题可 Tab 聚焦 → Enter / 空格折叠；格子可 Tab 聚焦 → Enter 打开
  el.onkeydown = (e) => {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    // 焦点在折叠按钮上时交给原生 click，不然同一次按键会折两下
    if (e.target.closest('.fold')) return;
    const head = e.target.closest('.shelf-head[data-g]');
    if (head && head.dataset.g !== '__loose') {
      e.preventDefault();
      const gid = head.dataset.g;
      handlers.fold(gid);
      // 折叠后整块面板会重建，焦点会掉回 body；键盘用户要能接着切下一个分组
      requestAnimationFrame(() => {
        el.querySelector(`.shelf-head[data-g="${gid}"]`)?.focus();
      });
      return;
    }
    const cell = e.target.closest('.cell[data-path]');
    if (!cell) return;
    e.preventDefault();
    handlers.open(cell.dataset.path);
  };

  el.oncontextmenu = (e) => {
    const cell = e.target.closest('.cell[data-path]');
    if (cell) {
      e.preventDefault();
      handlers.menu(e, cell.dataset.path, cell.dataset.group);
      return;
    }
    // 分组标题上右键 → 改名 / 调顺序 / 删除。「待整理」是虚拟分组，没这些可改
    const head = e.target.closest('.shelf-head[data-g]');
    if (head && head.dataset.g !== '__loose') {
      e.preventDefault();
      handlers.groupMenu?.(e, head.dataset.g);
      return;
    }
    // 面板其它位置（顶部标题栏、空白处）右键：WebView 自带的菜单太长，
    // 一律拦掉，只留一个「刷新」（= 重新扫描桌面）
    e.preventDefault();
    handlers.panelMenu?.(e);
  };

  // ---- 拖拽 ----
  el.ondragstart = (e) => {
    const cell = e.target.closest('.cell[data-path]');
    if (!cell) return;
    e.dataTransfer.setData('text/plain', cell.dataset.path);
    e.dataTransfer.setData('application/x-fy-path', cell.dataset.path);
    e.dataTransfer.effectAllowed = 'move';
    handlers.dragStart?.(true);
  };

  el.ondragend = () => handlers.dragStart?.(false);

  const shelfAt = (y) => {
    let hit = null;
    el.querySelectorAll('.shelf[data-g]').forEach((s) => {
      if (s.dataset.g === '__loose') return;
      const r = s.getBoundingClientRect();
      if (y >= r.top && y <= r.bottom) hit = s.dataset.g;
    });
    return hit;
  };

  el.ondragover = (e) => {
    const gid = shelfAt(e.clientY);
    if (!gid) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = 'move';
    el.querySelectorAll('.cell.drop').forEach((c) => c.classList.remove('drop'));
    const target = el.querySelector(`.shelf[data-g="${gid}"]`);
    target?.querySelectorAll('.cell').forEach((c) => c.classList.add('drop'));
  };

  el.ondragleave = () => {
    el.querySelectorAll('.cell.drop').forEach((c) => c.classList.remove('drop'));
  };

  el.ondrop = async (e) => {
    const gid = shelfAt(e.clientY);
    el.querySelectorAll('.cell.drop').forEach((c) => c.classList.remove('drop'));
    if (!gid) return;
    e.preventDefault();
    const path = e.dataTransfer.getData('application/x-fy-path') || e.dataTransfer.getData('text/plain');
    if (!path) return;
    if (gid === e.target.closest('.cell[data-group]')?.dataset.group) return; // 拖回原组，不折腾
    await handlers.moveInto([path], gid);
  };

  return { shelves };
}

/** 顶部标题栏的时间：跟在「N 组 · M 项」后面，前面加 YYYYMMDD 日期；
 *  秒开启时把秒缩成小字（和时钟组件一样用 <small> 降一档字号），关闭秒时只留 HH:MM。 */
export function paintOrganizerClock(root, showSeconds = true) {
  const el = (root || document).querySelector('.org-time');
  if (!el) return;
  const d = new Date();
  const ymd = `${d.getFullYear()}${pad2(d.getMonth() + 1)}${pad2(d.getDate())}`;
  const hm = `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
  el.innerHTML = `${ymd} ${showSeconds ? `${hm}<small>${pad2(d.getSeconds())}</small>` : hm}`;
}

function drawOrgSpark(svg, vals, key, hue) {
  if (!svg) return;
  const w = svg.clientWidth || 150;
  const h = svg.clientHeight || 28;
  const top = Math.round(h * 0.55);
  const { line, area } = spark(vals, w, h - top, 1.5, 0);
  svg.setAttribute('viewBox', `0 0 ${w} ${h}`);
  if (!line) {
    svg.innerHTML = '';
    return;
  }
  const gid = `org-g-${key}`;
  const mid = `org-m-${key}`;
  svg.innerHTML = `<defs>
      <linearGradient id="${gid}" x1="0" y1="0" x2="0" y2="1">
        <stop offset="0" stop-color="${hue}" stop-opacity="0"/>
        <stop offset="1" stop-color="${hue}" stop-opacity=".22"/>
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
        <path d="${line}" fill="none" stroke="${hue}" stroke-width="1" stroke-linejoin="round" stroke-linecap="round"/>
      </g>
    </g>`;
}

/** 面板底部的网络上下行：文字数值 + 走势图，样式沿用游戏性能指标列。 */
export function paintOrganizerNet(root, s) {
  const box = (root || document).querySelector('.org-net');
  if (!box) return;
  const rate = linkRate(s?.link_speed);
  for (const key of ['down', 'up']) {
    const item = box.querySelector(`.pf-item[data-net="${key}"]`);
    if (!item) continue;
    const has = !!s && Number.isFinite(Number(s[key]));
    const d = has ? speed(s[key]) : { v: '--', u: '' };
    item.querySelector('.pf-cap').textContent = rate.v ? `${rate.v}${rate.u}` : '';
    item.querySelector('.pf-v').innerHTML = `<b>${esc(d.v)}</b>${d.u ? `<small>${esc(d.u)}</small>` : ''}`;
    const hist = Array.isArray(s?.[`${key}_history`]) ? s[`${key}_history`].slice() : [];
    drawOrgSpark(item.querySelector('.pf-spark'), hist, key, key === 'down' ? '#3d8bf0' : '#a98a76');
  }
}

/** OS 文件拖进来时，按坐标找落在哪个分组 */
export function groupAtPoint(el, x, y) {
  let hit = null;
  el.querySelectorAll('.shelf[data-g]').forEach((s) => {
    if (s.dataset.g === '__loose') return;
    const r = s.getBoundingClientRect();
    if (x >= r.left && x <= r.right && y >= r.top && y <= r.bottom) hit = s.dataset.g;
  });
  return hit;
}

export function resetLoose() {
  looseExpanded = false;
}

export function clearIconCache() {
  ICON_CACHE.clear();
}
