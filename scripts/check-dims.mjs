// 尺寸/网格常量两端一致性校验。
//
// 同一套设计尺寸在两处各写一份：
//   Rust   src-tauri/src/config.rs   GRID / S / MW / PERF_CELL / PERF_ROW_H
//   JS     src/renderer/js/widgets.js S / GAP / MW / PERF_CELL / PERF_ROW_H
// 改档位时很容易只改一边，表现是「后端按 210 排、前端按 216 裁」这种错位。
// 这里直接读源码里的常量做断言，接进 CI 当门禁（和 check-version 同一条思路）。
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');

const rs = readFileSync(join(root, 'src-tauri/src/config.rs'), 'utf8');
const js = readFileSync(join(root, 'src/renderer/js/widgets.js'), 'utf8');

/** 抓 `const NAME[: f64] = <表达式>;`，表达式里只允许数字/标识符/四则运算 */
function expr(text, name, env) {
  const m = text.match(
    new RegExp(`(?:const|let)\\s+${name}\\s*(?::\\s*f64)?\\s*=\\s*([^;\\n]+)`, 'm')
  );
  if (!m) return NaN;
  const rhs = m[1].trim();
  if (!/^[\w\s.()+*-]+$/.test(rhs)) return NaN;
  const sub = rhs.replace(/[A-Za-z_]\w*/g, (id) => (id in env ? String(env[id]) : 'NaN'));
  try {
    return Function(`'use strict';return (${sub});`)();
  } catch {
    return NaN;
  }
}

const rsEnv = { GRID: NaN, S: NaN };
rsEnv.GRID = expr(rs, 'GRID', rsEnv);
rsEnv.S = expr(rs, 'S', rsEnv);
const rsMW = expr(rs, 'MW', rsEnv);

const jsEnv = { GAP: NaN, S: NaN };
jsEnv.S = expr(js, 'S', jsEnv);
jsEnv.GAP = expr(js, 'GAP', jsEnv);
const jsMW = expr(js, 'MW', jsEnv);

const checks = [
  ['S（小号边长）', rsEnv.S, jsEnv.S],
  ['GRID / GAP（网格 = 最小缝隙）', rsEnv.GRID, jsEnv.GAP],
  // 性能卡：列宽决定「后端排多宽、前端画多宽」，高决定热区，两边必须同一套数
  ['PERF_CELL（性能卡列宽）', expr(rs, 'PERF_CELL', rsEnv), expr(js, 'PERF_CELL', jsEnv)],
  ['PERF_ROW_H（性能卡列高）', expr(rs, 'PERF_ROW_H', rsEnv), expr(js, 'PERF_ROW_H', jsEnv)],
  // 音乐卡是固定尺寸，不受三档影响：宽高两边各写一份，漂了就是「热区不跟着画」
  ['MUSIC_W（音乐卡宽）', expr(rs, 'MUSIC_W', rsEnv), expr(js, 'MUSIC_W', jsEnv)],
  ['MUSIC_H（音乐卡高）', expr(rs, 'MUSIC_H', rsEnv), expr(js, 'MUSIC_H', jsEnv)]
];

let bad = 0;
for (const [label, a, b] of checks) {
  const ok = Number.isFinite(a) && Number.isFinite(b) && Math.abs(a - b) < 1e-9;
  if (!ok) bad++;
  console.log(`${ok ? '✓' : '✗'} ${label.padEnd(32)} rust=${a}  js=${b}`);
}

// MW = 2 × S + GRID 是两端的推导式，顺带核对推导式本身没被写成别的数
const derive = 2 * rsEnv.S + rsEnv.GRID;
for (const [label, v] of [
  ['rust MW == 2S+GRID', rsMW],
  ['js   MW == 2S+GAP', jsMW]
]) {
  const ok = Math.abs(v - derive) < 1e-9;
  if (!ok) bad++;
  console.log(`${ok ? '✓' : '✗'} ${label.padEnd(32)} ${v} (应为 ${derive})`);
}

if (bad) {
  console.error(`\n尺寸常量不一致：${bad} 项。改档位时请同时改 config.rs 与 widgets.js`);
  process.exit(1);
}
console.log('\n尺寸常量一致');
