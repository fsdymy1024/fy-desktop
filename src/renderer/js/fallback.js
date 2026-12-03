/**
 * 兜底错误屏。
 *
 * 只在 `main.js` 这个模块**根本没执行**时才介入（语法错误、资源 404、CSP 拦截）：
 * 那种情况下连全局的 `boot().catch` 都不会执行，页面就是彻底空白。
 *
 * 为什么不能按「N 秒没就绪」判死：开机自启时四套 WebView2 一起冷启动，磁盘和 CPU
 * 被登录项占着，`boot` 超过 5 秒是常态。旧版在这里直接 `document.body.innerHTML = …`，
 * 把 `#stage` 一起删掉，`boot` 醒来后 `$('#stage').style` 抛 TypeError——一次「慢一点」
 * 就永久变成错误屏；还顺手 `force` 清空热区，整屏窗口把桌面点击一起吃掉了。
 * 现在模块只要跑过（`window.__fyBootStarted`，见 main.js 头部）就什么都不做，
 * 慢由 `boot` 自己收尾；真的一直不返回，也只**追加**一层提示，不删任何已有节点。
 *
 * 为什么单独一个文件：tauri.conf.json 开了最小 CSP（script-src 'self'），
 * index.html 里的内联 <script> 会被直接拦掉。放成外部脚本既能被执行，
 * 也不用为了这段兜底去开 'unsafe-inline'。
 */

/** 盖一层提示。用 append，不替换 body——`boot` 之后再跑完照样能把组件画上去。 */
function overlay(title, lines) {
  if (document.getElementById('fy-fallback')) return;
  const box = document.createElement('div');
  box.id = 'fy-fallback';
  box.style.cssText =
    'position:fixed;inset:0;display:grid;place-items:center;z-index:2147483647;' +
    'background:rgba(20,14,10,.92);color:#ffd9c7;' +
    'font:12.5px/1.8 ui-monospace,Consolas,monospace;padding:40px';
  const inner = document.createElement('div');
  inner.style.maxWidth = '680px';
  const head = document.createElement('div');
  head.textContent = title;
  head.style.cssText = 'font-size:15px;font-weight:700;color:#fff;margin-bottom:10px';
  inner.appendChild(head);
  for (const line of lines) {
    const p = document.createElement('p');
    p.style.margin = '6px 0';
    p.innerHTML = line;
    inner.appendChild(p);
  }
  box.appendChild(inner);
  document.body.appendChild(box);
}

/** 窗口可能已经被裁成「只剩组件」的区域了，提示会被自己裁掉：先让后端恢复整窗。 */
function uncut() {
  try {
    window.__TAURI__?.core?.invoke('set_hit_regions', { rects: [], paint: [], force: true });
  } catch (e) {
    /* 兜底屏自己不能再抛错 */
  }
}

const ready = () => document.body?.dataset.ready === '1';

setTimeout(function () {
  if (ready()) return;

  if (window.__fyBootStarted) {
    // 模块在跑，慢不等于挂。再给 25 秒；到点还没画完才提示，
    // 而且只是追加一层，不碰 #stage，避免把「还能自己恢复」变成永久错误屏。
    setTimeout(function () {
      if (ready() || document.getElementById('fy-fallback')) return;
      uncut();
      overlay('启动还没完成', [
        '渲染层已经起来了，但首屏 30 秒还没画完——通常是登录瞬间磁盘 / 杀毒软件拖慢了 WebView2。',
        '托盘图标仍然可用；再等一会儿，或者退出重开一次即可。',
      ]);
    }, 25000);
    return;
  }

  uncut();
  overlay('渲染层没有启动', [
    '窗口已经显示出来了，但 main.js 没有执行（通常是模块加载失败）。',
    '排查：右键托盘图标 → 设置文件…，或直接看 <code>%APPDATA%\\com.fy.desktop\\config.json</code>。',
    '也可以在命令行运行安装目录下的 fy-desktop.exe 看 stderr 输出。',
  ]);
}, 5000);
