/**
 * 截图 / 自检专用逻辑（FY_SHOT、FY_UI）。
 *
 * 这些分支以前直接写在 `boot()` 里：30 多个 `if (b.uitest === …)` 夹在启动编排
 * 中间，加上一个 130 行的 `dumpLayout` 探针。正式包虽然靠环境变量关着，但代码
 * 一直在，读启动流程时全是噪声。
 *
 * 现在整块搬到这里，由 main.js 在 `S.shotMode || S.uitest` 时动态 import：
 * 正常运行一行都不会执行，也不会被打包进首屏解析路径。
 *
 * 约定：这里只做「点一下/等一等/量一量/落盘」，不改业务逻辑。
 */

import { invoke, dbg } from './bridge.js';

const $ = (s, r = document) => r.querySelector(s);
const dpr = () => window.devicePixelRatio || 1;

/** 屏幕顶边探针（FY_UI=probe）：在顶边那条带子里画一排头发丝细的标记线。
 *
 *  白条占 y=1..20（22 物理像素那一段），所以线画在 0 / 5 / 10 / 15 / 21 五个高度：
 *    · 五条线都在、而且线横穿白条内部还能看见  → 白条在我们的画面**下面**
 *      （合成器留下的旧像素 / 我们自己的图层没重画），是重画问题；
 *    · 白条那一段里的线（5/10/15）被吞掉，只剩 0 和 21 两条 → 白条在我们的
 *      画面**上面**，那是另一个窗口或 DWM 画的，得往系统侧查。
 *
 *  按键（每一档都进编辑态：区域给整窗，顶边整条露出来，白条藏不住）：
 *    · F9 隐藏全部卡片（html[data-nocard]）
 *    · F7 隐藏玻璃层（html[data-noglass] → .surface::before 不画）
 *    · F8 隐藏整个 #stage（html[data-nostage] → 只剩 body 层）
 *    · F6 强制 #stage 丢掉合成层重画一遍（判断「旧像素是不是没被重画」）
 *    · F5 把卡片改回普通 17px 圆角（验证 corner-shape 那条渲染路径）
 *    · F4 在卡片下面铺一层浅灰纯色（#fy-floor）：壁纸偏暗时玻璃残影贴上去
 *      本来就不刺眼，铺浅灰底之后任何一块没重画的旧卡片像素都会变成深色块
 *
 *  三档一起看就能定位白条属于哪一层：F8 还留着 → 在我们的窗口表面里且不在
 *  #stage 里（body 层旧像素）；F8 一藏就没了 → 在 #stage 里；F7 一藏就没了
 *  → 是玻璃底图那一层；F6 按一下就没 → 纯粹是合成层没重画，可以就地修。 */
function installTopProbe(setEdit) {
  const line = (y, color) => {
    const d = document.createElement('div');
    d.style.cssText =
      `position:fixed;left:0;top:${y}px;right:0;height:1px;background:${color};` +
      'z-index:2147483647;pointer-events:none';
    document.body.appendChild(d);
  };
  line(0, '#ff00ff');
  line(5, '#ff0000');
  line(10, '#00ff00');
  line(15, '#0000ff');
  line(21, '#00ffff');
  line(44, '#ffff00');

  const hud = document.createElement('div');
  hud.id = 'fy-probe-hud';
  hud.style.cssText =
    'position:fixed;left:8px;bottom:8px;z-index:2147483647;font:12px monospace;color:#000;' +
    'background:#fff;padding:2px 6px;border-radius:4px;pointer-events:none;opacity:0.9';
  const state = { cards: false, glass: false, stage: false, plain: false, floor: false };
  const label = (extra = '') => {
    const on = [];
    if (state.floor) on.push('白底');
    if (state.plain) on.push('普通圆角');
    if (state.cards) on.push('卡片隐藏');
    if (state.glass) on.push('玻璃层隐藏');
    if (state.stage) on.push('舞台隐藏');
    hud.textContent =
      `探针 ${on.length ? on.join(' · ') : '原样'}` +
      `${extra ? ' · ' + extra : ''} · F4白底 F5圆角 F6重画 F7玻璃 F8舞台 F9卡片`;
  };
  label();
  document.body.appendChild(hud);

  // 白底：铺一张浅灰纯色到卡片下面（插在 #stage 之前，两者 z-index 都是 auto，
  // DOM 顺序决定绘制次序）。壁纸太暗时，浅色的玻璃残影贴在深色桌面上看着本来就
  // 不刺眼；换成浅灰底，任何一块没被重画的旧卡片像素都会变成「深色块」，一眼就能看出。
  let floor = null;
  const setFloor = (on) => {
    if (on && !floor) {
      floor = document.createElement('div');
      floor.id = 'fy-floor';
      floor.style.cssText = 'position:absolute;inset:0;background:#e6ebf1';
      document.body.insertBefore(floor, document.body.firstChild);
    } else if (!on && floor) {
      floor.remove();
      floor = null;
    }
  };

  const apply = () => {
    const html = document.documentElement;
    const map = [
      ['plain', 'plaincorner'],
      ['cards', 'nocard'],
      ['glass', 'noglass'],
      ['stage', 'nostage']
    ];
    for (const [k, attr] of map) {
      if (state[k]) html.dataset[attr] = '1';
      else delete html.dataset[attr];
    }
    setFloor(state.floor);
    // 任何一档都保持编辑态：区域是整窗，顶边那条才会露出来
    setEdit(true);
    label();
  };

  window.addEventListener('keydown', (e) => {
    // F5 不拦的话 WebView 会顺手刷新，F4~F9 的探针状态全被清掉。
    if (/^F[4-9]$/.test(e.key)) e.preventDefault();
    if (e.key === 'F4') {
      state.floor = !state.floor;
      apply();
    } else if (e.key === 'F9') {
      state.cards = !state.cards;
      apply();
    } else if (e.key === 'F8') {
      state.stage = !state.stage;
      apply();
    } else if (e.key === 'F7') {
      state.glass = !state.glass;
      apply();
    } else if (e.key === 'F5') {
      state.plain = !state.plain;
      apply();
    } else if (e.key === 'F6') {
      // will-change 一撤，Chromium 就把 #stage 从合成树上摘下来、内容并回父层重画一遍；
      // 停两拍再挂回去。白条如果是「合成层没重画」，这一下就没了。
      const stage = $('#stage');
      stage.style.willChange = 'auto';
      void stage.offsetWidth;
      label('已强制重画');
      setTimeout(() => {
        stage.style.willChange = '';
        label();
      }, 160);
    }
  });
}

/** 等收纳面板真的渲染出来（要等桌面扫描返回，可能要几秒） */
function waitPanel(cb, tries = 80) {
  const panel = $('#organizer');
  if (panel?.querySelector('.org-head')) return cb(panel);
  if (tries > 0) setTimeout(() => waitPanel(cb, tries - 1), 150);
}

/** 在首张卡片上派发一次右键，等价于用户点右键 */
function openFirstCardMenu() {
  const el = document.querySelector('#stage .card');
  if (!el) return;
  const r = el.getBoundingClientRect();
  el.dispatchEvent(
    new MouseEvent('contextmenu', {
      bubbles: true,
      clientX: Math.round(r.left + 46),
      clientY: Math.round(r.top + 40)
    })
  );
}

/** 把布局与各类探针落盘成同名 .json，方便无人值守核对 */
function dumpLayout(S) {
  const json = JSON.stringify(
    {
      inner: [innerWidth, innerHeight],
      dpr: dpr(),
      scale: S.scale,
      design: S.design,
      widgets: [...document.querySelectorAll('#stage .card')].map((el) => {
        const r = el.getBoundingClientRect();
        const cs = getComputedStyle(el);
        return [el.dataset.kind, el.dataset.size, el.dataset.material || '',
          Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height),
          cs.backgroundColor, cs.color];
      }),
      organizer: (() => {
        const r = $('#organizer').getBoundingClientRect();
        return [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)];
      })(),
      // 收纳格子：必须是正方形、每排 6 个。这些数只能量出来，看不准
      org: (() => {
        const el = $('#organizer');
        const grid = el.querySelector('.shelf:not(.folded) .cells');
        const kids = grid ? [...grid.children] : [];
        const top = kids[0]?.offsetTop;
        const first = kids[0]?.getBoundingClientRect();
        return {
          w: Math.round(el.getBoundingClientRect().width),
          cols: kids.filter((k) => k.offsetTop === top).length,
          cell: first ? [Math.round(first.width), Math.round(first.height)] : null,
          shelves: el.querySelectorAll('.shelf').length,
          foldedShelves: el.querySelectorAll('.shelf.folded').length,
          foldedCfg: (S.cfg.organizer.folded || []).length
        };
      })(),
      foldProbe: S.foldProbe || null,
      menuProbe: S.menuProbe || null,
      menuLate: S.menuLate || null,
      glass: document.body.dataset.glass === '1',
      // 材质的三个来源必须一致：DOM 属性（CSS 用）、内存配置、磁盘配置
      mat: {
        attr: document.body.dataset.material,
        cfg: S.cfg.material,
        tone: document.body.dataset.tone || '',
        shot: !!S.shot,
        glassErr: S.glassErr || '',
        fill: (() => {
          const s = document.querySelector('#stage .surface');
          return s ? getComputedStyle(s).backgroundColor : '';
        })()
      },
      // 日历卡与时钟卡在最小尺寸下的内部盒子：核对内容是「刚好塞下」还是「溢出被裁」
      probe: (() => {
        const out = {};
        for (const kind of ['calendar', 'clock']) {
          const card = document.querySelector(`#stage .card[data-kind="${kind}"]`);
          if (!card) continue;
          const body = card.querySelector('.body');
          const box = (sel) => {
            const el = card.querySelector(sel);
            if (!el) return null;
            const r = el.getBoundingClientRect();
            return [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)];
          };
          out[kind] = {
            body: box('.body'),
            bodyScroll: [body?.clientWidth, body?.clientHeight, body?.scrollWidth, body?.scrollHeight],
            grid: box('.cd-grid'),
            week: box('.cd-week'),
            side: box('.ck-side'),
            dial: box('.ck-dial')
          };
        }
        return out;
      })(),
      net: (() => {
        const card = document.querySelector('#stage .card[data-kind="network"]');
        if (!card) return null;
        const box = (sel) => {
          const el = card.querySelector(sel);
          if (!el) return null;
          const r = el.getBoundingClientRect();
          return [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)];
        };
        return {
          top: box('.net-top'),
          mid: box('.net-mid'),
          main: box('.net-main'),
          num: box('.net-num b'),
          spark: box('.net-spark'),
          foot: box('.net-foot'),
          text: card.querySelector('.down')?.textContent,
          bodyH: card.querySelector('.body')?.clientHeight
        };
      })(),
      counters: S.counters || {},
      // 弹层调试：菜单到底有没有渲染出来（FY_UI=menu 时靠这个判断）
      menu: {
        hidden: $('#menu')?.hidden,
        items: $('#menu')?.querySelectorAll('button').length || 0,
        text: $('#menu')?.innerText?.slice(0, 200) || ''
      },
      // 组件库 / 关于 / 天气弹层都在控制中心（独立窗口）里，主窗口只留全局材质
      floats: { body: document.body.dataset.material },
      err: S.err || '',
      bridge: dbg,
      shot: !!S.shot
    },
    null,
    1
  );
  invoke('dev_dump', { json }).catch(() => {});
}

/**
 * @param {object} S   main.js 的全局状态
 * @param {object} api main.js 暴露的界面动作
 */
export function installDebug(S, api) {
  const { setEdit, loadGlass } = api;
  const dump = () => dumpLayout(S);
  const uitest = S.uitest || '';

  if (S.shotMode) {
    // 等玻璃底图就绪再落盘，否则 json 里 glass 永远是 false
    // 两拍：400ms 那次拿布局与底图状态，6s 那次带上真实的指标/天气值
    // （第一拍太早，counters 全是 0，看不出「数据到底有没有到」）
    loadGlass().then(() => {
      setTimeout(dump, 400);
      setTimeout(dump, 6000);
    });
  }

  // 天气地区 / 分组命名 / 组件库 / 关于已经搬进控制中心（独立窗口），
  // 对应的 FY_UI 探针一并移除，避免继续依赖已删除的浮层 DOM。

  // FY_UI=edit：进编辑模式，用来核对虚线框、参考线这些只在编辑态出现的东西
  if (uitest === 'edit') setTimeout(() => setEdit(true), 400);

  // FY_UI=probe：屏幕顶边画三条标记线（不遮挡），并支持 F9 关掉玻璃底图层。
  // 用途：白条出现时判断它压在我们的画面上，还是我们的画面压在它上面。
  if (uitest === 'probe') installTopProbe(setEdit);

  // FY_UI=orgfold：进编辑态再点一次「全部折叠/展开」，核对按钮图标与整列分组是否真的收起
  if (uitest === 'orgfold') {
    setTimeout(() => {
      setEdit(true);
      waitPanel((panel) => {
        const btn = panel.querySelector('[data-act="fold-all"]');
        S.foldProbe = { found: !!btn, before: (S.cfg.organizer.folded || []).length };
        btn?.click();
        S.foldProbe.after = (S.cfg.organizer.folded || []).length;
        S.foldProbe.shelves = panel.querySelectorAll('.shelf.folded').length;
        setTimeout(() => dump(), 200);
      });
    }, 400);
  }

  // FY_UI=orgmenu：在面板里右键，核对菜单项与组件右键菜单的结构一致（无尺寸/布局项）
  if (uitest === 'orgmenu') {
    setTimeout(
      () =>
        waitPanel((panel) => {
          const head = panel.querySelector('.shelves') || panel;
          const r = head.getBoundingClientRect();
          head.dispatchEvent(
            new MouseEvent('contextmenu', { bubbles: true, clientX: r.left + 120, clientY: r.top + 80 })
          );
          setTimeout(() => {
            S.menuLate = { hidden: $('#menu').hidden };
          }, 5000);
          setTimeout(() => {
            const m = $('#menu');
            S.menuProbe = {
              hidden: m.hidden,
              items: [...m.querySelectorAll('button')].map((b) => b.textContent.trim()),
              rect: (() => {
                const q = m.getBoundingClientRect();
                return [Math.round(q.left), Math.round(q.top), Math.round(q.width), Math.round(q.height)];
              })()
            };
            dump();
          }, 300);
        }),
      400
    );
  }

  // FY_UI=menu：在首张卡片上弹右键菜单；menusize：点一下换档
  if (uitest === 'menu') setTimeout(() => openFirstCardMenu(), 500);

  if (uitest === 'menusize') {
    setTimeout(() => {
      openFirstCardMenu();
      setTimeout(() => document.querySelector('#menu button')?.click(), 600);
    }, 500);
  }

  // 托盘菜单已经搬进独立小窗（traymenu.html），不走这里的探针
  return { dump };
}
