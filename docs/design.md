# fy-desktop 设计文档

> 版本：v1.9.1 ｜ 最后更新：2026-12-04
>
> 对应实现：Rust 1.77+ / Tauri v2 / 原生 ESM（无前端框架）
>
> 真实渲染效果见 `docs/app-preview.png`；视觉基准稿（静态、无交互）见 `design/ui-demo.html`。

## 1. 设计语言

一句话：**暖橙强调 + 冷灰正文 + 真壁纸玻璃**。

参考 [atrium-desktop](https://github.com/wynter-yaxley/atrium-desktop) 的液态玻璃方向，但把「浮夸的折射」换成「安静的雾面」——
桌面小组件是背景角色，不该抢走窗口的注意力。

### 1.1 三条硬规则

| 规则 | 说明 |
| --- | --- |
| 一个组件只说一件事 | 天气不说系统、系统不说网络。禁止在卡片里塞次要信息 |
| 玻璃必须透出真实壁纸 | 做不到真模糊就别用半透明白底糊弄——那叫塑料，不叫玻璃 |
| 强调色只有一个 | 橙 `#e2622c` 只用于「当前值 / 今日 / 主操作」，其余全走中性灰。一屏两个橙色重点就失效了 |

## 2. 设计令牌

全部集中在 `src/renderer/css/app.css` 的 `:root`，换肤只改这里。

| 令牌 | 浅色（壁纸偏亮） | 深色（`body[data-tone="dark"]`） | 用途 |
| --- | --- | --- | --- |
| `--ink` | `rgba(26,22,19,.93)` | `rgba(255,250,244,.95)` | 主文字、数值 |
| `--ink2` | `rgba(26,22,19,.60)` | `rgba(255,250,244,.68)` | 标签、次要信息 |
| `--ink3` | `rgba(26,22,19,.40)` | `rgba(255,250,244,.45)` | 辅助、当月外日期 |
| `--fill` | `rgba(255,253,250,.86)` | `rgba(24,19,15,.78)` | 玻璃底色 |
| `--stroke` | `rgba(255,255,255,.52)` | `rgba(255,255,255,.14)` | 1px 内描边 |
| `--accent` | `#e2622c` | 同 | 强调色，唯一 |
| `--radius` | `17px` | 同 | 卡片圆角 |
| `--corner-shape` | `round` / `square` / `superellipse(1.3)` / `superellipse(2)` | 同 | 五档圆角预设的形状 |
| `--corner-scale` | `1` / `0.45` / `1.19` / `1.84` | 同 | 半径补偿，必须与形状一起切换 |
| `--shadow` | 双层投影（44px + 8px） | 同，透明度加深 | 悬浮感 |

**尺寸基准**：设计坐标系固定 1920×1080，运行时整体 `transform: scale(ui)`，
`ui = (屏宽 CSS 像素 / 1920).clamp(1.0, 2.0)`。这样字号只需要按设计像素写一次。

**间距**：只有 4 的倍数。卡片内 padding 12/13，卡片间距 10，格位间距 7（格子需要更紧，属例外）。

**圆角预设**：根节点 `data-corners` 取 `square` / `small` / `classic` / `soft` / `continuous`，
在控制中心「设置」页切换。形状用 Chromium 139+ 的 `corner-shape` 渐进增强，
旧 WebView2 回退到原圆角。小按钮、开关、圆点与缩略图不参与切换——半径被钳制后
超椭圆会变成「App 图标」形状。

> 踩过的坑：`ui` 上限从 1.75 提到 2.0 后，卡片在 4K 上终于不像贴纸了。
> 但同时暴露另一个问题——CSS 变量改变量不会触发子元素重算，切深色时子元素文字仍是黑色（见第 9 节）。

## 3. 玻璃是怎么做出来的

这是本项目最麻烦的一块，前后试过四种做法。

### 3.1 走过的弯路

| 方案 | 结果 |
| --- | --- |
| 半透明白底 + SVG 噪点 | v0.1 的做法。像磨砂塑料，完全看不出壁纸，一眼就发现「这不是毛玻璃」 |
| `DwmEnableBlurBehindWindow` | Win10 起只对窗口背景做高斯，透出的是**窗口后面**的内容；Win11 上 `ACCENT_ENABLE_BLURBEHIND` 已废弃，效果要么全黑要么全透明 |
| `SetWindowCompositionAttribute` 的 Acrylic | 桌面层窗口被系统特殊处理，实测不可靠，部分显卡驱动上直接黑屏 |
| **抓屏 + 离屏模糊（采用）** | 自己抓一张纯桌面，自己模糊，自己按坐标铺到卡片下。可控、跨版本稳定 |

### 3.2 现在的流程

```
① SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)   // 让自己对截图隐形
② BitBlt(screen, CAPTUREBLT)                              // 抓整屏，此时画面里没有本程序
③ image::resize(1/3)  →  imageops::blur(σ=13)             // 降采样再模糊，省一半以上时间
④ PNG 编码 → base64 data URL                              // 约 600–900 KB
⑤ 前端：卡片 background-image = 该 URL
        background-size     = 设计尺寸
        background-position = -卡片在设计坐标系里的坐标
```

关键点：

- **必须 `WDA_EXCLUDEFROMCAPTURE`**。否则截出来的图里有自己的白卡片，模糊后卡片下面是一层糊影，越看越脏。
- **降采样到 1/3 再模糊**。4K 全屏直接高斯 σ=13 要 200ms 以上；缩到 1280×720 再模糊只要 30ms 左右，
  肉眼看不出差别（本来就要糊）。
- **坐标对齐靠 `#stage` 的 scale**。卡片的 `left/top` 是设计像素，`background-position` 也用设计像素，
  两者在同一个被 `transform: scale` 的坐标系里，所以天然对齐，不用算 DPR。
- **明暗判定只做一次，按整屏**。早期逐卡片采样自己那块区域的平均亮度，结果同一块收纳面板里
  上半截浅玻璃下半截深玻璃，像拼贴。改成整屏平均亮度后统一了。
  采样方式：底图缩到 180 宽画进 canvas，`0.2126R + 0.7152G + 0.0722B` 求平均，阈值 0.52。

### 3.3 抓屏的副作用与处理

抓屏时屏幕上若还有其他窗口（浏览器、编辑器），模糊底图会带上它们的颜色，卡片就「透出别人的窗口」。
`FY_SHOT_CLEAN=1` 时先 `EnumWindows` 最小化所有可见顶层窗口，抓完再还原——只用于出宣传图。
日常不这么做：代价太大，而且用户桌面上本来就该有自己的窗口。

## 4. 布局系统

### 4.1 坐标系

三层：

| 层 | 单位 | 用途 |
| --- | --- | --- |
| 物理像素 | px | 抓屏、`GetCursorPos`、`SetWindowPos` |
| CSS 像素 | px | 窗口逻辑尺寸 = 物理 / DPR |
| 设计像素 | dp | = CSS / ui，所有组件坐标与尺寸都用它 |

**热区必须用物理像素上报**，因为 Rust 侧查询的是 `GetCursorPos` 的物理坐标。

### 4.2 默认布局

```
左列（x = 186）             右列
weather    y = 42          organizer  x = 屏宽 - 面板宽 - 36
clock      y = 150                    y = 36
calendar   y = 258                    h = 0（auto，随内容）
system     y = 366
network    y = 474
```

纵坐标从 42 起、间距 108（102 高 + 6 缝），都落在吸附网格上——首启就是一列
缝宽一致的卡片，不用手动对齐。

**左列为什么不贴边**：窗口在桌面层之下，桌面图标永远画在卡片上面。
图标第一列（含文字标签）约 130 设计像素宽，贴边就等于让图标压住整列卡片，
所以默认从 184 起排。图标特别多的桌面仍会重叠——这是 `alwaysOnBottom` 的固有代价，
把图标收进格子或手动拖走即可。

收纳面板高度写 `0` 表示「随内容」，CSS 用 `max-height: calc(100% - 36px)` 兜底，
避免固定整屏高留一大片空白。

### 4.3 组件尺寸

尺寸**不再自由拖拉**。所有组件共用一套固定格子：

| 档位 | 尺寸 | 用途 |
| --- | --- | --- |
| 小 | 102×102 | 只留最要紧的一两项 |
| 中 | 210×102 | 默认档，功能完整 |
| 大 | 210×126 | 只有备忘录用 |

中号与大号同宽（210），所以竖着叠一定严丝合缝；小号正方形，单独成列。
宽度不是随便取的：**中/大 = 两个小 + 一条最小缝**（2×102+6=210），
所以「两张小卡并排」与「一张中卡」占同样的宽度、留同样的缝，混排时边缘对得上。

宽高全部取吸附网格 6 的整数倍，邻卡之间固定留 `GAP = 6`，所以卡片缝隙
只可能是 6 或它的整数倍（12、18…），不会冒出 8px、10px 这种半格。
唯一例外是游戏性能条的高度：它固定取中号卡的一半（51），换取「半高状态栏」这个
确定的比例，代价是竖着叠两张时缝隙在 3 / 9 之间跳（见 4.3.10）。

为什么不再自由缩放：v0.5 里每张卡都是手拉出来的「大概这么大」，204×104、216×128、
250×136 混在一起，看着就是没对齐。改成三档之后，两张「中」并排一定严丝合缝，
竖着叠也一定等距——对齐这件事从「靠眼」变成「靠数」。

v0.7 起「大」只留给备忘录：其余组件多出来的 60px 高度只够把同样的内容排得松一点，
在桌面上却是实打实多占一块地方。

| 组件 | 小 | 中 | 大 | 小号砍掉什么 |
| --- | --- | --- | --- | --- |
| 天气 | ✓ | ✓（默认） | ✗ | 逐时预报整行收起，只留今天的气温 / 天气 / 高低温 |
| 模拟时钟 | ✓ | ✓（默认） | ✗ | 表盘缩小保留，下方显示日期 + 星期，不放数字时间 |
| 数字时钟 | ✓（默认） | ✓ | ✗ | — |
| 网络 | ✓ | ✓（默认） | ✗ | 走势图、延迟 / 信号 / 无线名称 / IP 行、协商速率、在线点都收起（只留链路图标） |
| 系统入口 | ✗ | ✓（唯一档） | ✗ | 10 个常用位按 5×2 排满，小号放不下、大号只是空白 |
| 系统监视 | ✓ | ✓（默认） | ✗ | 进度条、走势图、运行时长都收起，只留三个百分比 |
| 日历 | ✗ | ✓（唯一档） | ✗ | 整月网格塞不进 102×102，干脆不给小号 |
| 备忘录 | ✗ | ✓（默认） | ✓ | 同上 |

档位与内容的对应写在 CSS 里（`.card[data-kind="x"][data-size="s"] …`），
只有 `data-size` 一个属性，切换档位不用重建组件——但表盘、走势图这类画在 canvas/svg
里的东西得靠 `onSizeChange()` 重画一次。

小号不是「把中号缩小」，是删掉次要信息。102 宽扣掉 26px 内边距只剩 76，
「23:29」+ 秒在这个宽度下会顶出卡片，所以小号时钟把字号降到 22px（秒 9px）。
这类「差几个像素」的问题只能靠 `FY_SHOT_RECT` 裁到单卡看。

档位的允许集合在后端 `config::sizes_for()` 与前端 `REGISTRY[kind].sizes` 各写一份，
两边必须一致：后端用它决定旧配置归位与默认值，前端用它渲染右键菜单与组件库分组。

归档时把旧配置里已取消的档位按**档位距离**归位（`l → m`）——不能按宽高比算，
210×126 的 1.67 反而更接近 1:1 的「小」。归位后再往下让位消除重叠，只挪 y 不挪 x，
免得把用户排好的列拆开。

### 4.3.1 右键菜单是组件的唯一入口

v0.6 之前，换尺寸和移除要靠编辑态里卡片右上角那颗工具条。小号卡只有 102 宽，
工具条本身就会压住标题，而且三个 18px 的小按钮在桌面上很难点准。

v0.7 把「这张卡的所有设置」收进右键菜单：

| 菜单项 | 作用 |
| --- | --- |
| `组件名 · 档位 宽×高` | 只读标题，告诉你现在是什么档 |
| `✓/　小/中/大　宽×高` | 只列该组件支持的档位，当前档打勾并禁用 |
| 添加组件… | 打开组件库 |
| 移除组件 | 至少保留一个，只剩一张时禁用 |

v1.4 起「调整布局…」从菜单移除：卡片顶部常驻一条透明拖拽条（悬停露出短横），
按下即拖，沿用同一套 6px 网格与参考线；不必先进入编辑态。卡片没有工具条、
没有拉角把手（收纳面板右下角那个把手还在，高度自由，宽度上限为两张中号 + 一条缝）。

组件库按档位分三段（小 / 中 / 大），每段列出支持该档的组件，预览迷你卡按该档
真实比例画（102×102 / 210×102 / 210×126）。点「小」组里的天气，加出来就是小号——
v0.6 只能按默认档加，想用小号得先加再改。

组件库、右键菜单、编辑条、弹层的配色都挂在同一个 `--pop-*` / `--gal-*` 变量组上，
由 `body[data-material]` 赋值。深色材质下不会弹出一块白板：
亮色浮层贴在深色卡片旁边，比没有浮层还刺眼。
**浮层跟全局材质；卡片默认也跟全局，只有右键单卡换过材质才例外**（见 4.3.4）。

### 4.3.2 图标

`assets/icon.svg` 是唯一的源：深色圆角方（`#3f3832 → #14110f` 对角渐变）+ 顶部
一层暖白高光 + 白色粗体 `fy`，与「石墨」材质同族。`npm run icon` 调
`tauri icon` 一次生成 ico / png / icns；NSIS 的 `installerIcon` 显式指向
`icons/icon.ico`，安装程序与开始菜单里都是同一枚图标。

SVG 里的 `fy` 是文字而不是路径，依赖渲染端的字体。`tauri icon` 用 resvg，
能读到系统的 Segoe UI；但字形墨迹并不在画布正中（`y` 有下降部、`f` 没有），
所以外面套了一层 `translate/scale/translate` 把墨迹框挪到正中、并缩到画布的 78%，
否则字母会顶到圆角边缘。

快捷方式**不**直接取 exe 的内嵌图标：资源管理器的图标缓存按「文件路径」记，
exe 换了图标但路径没变，缓存命中旧图，桌面快捷方式会一直显示上一版的图标
（v0.7.0 用户实测复现）。所以安装时额外把一份 `fy-desktop.ico` 装进
`%LOCALAPPDATA%\fy-desktop\`，并用 NSIS 的 `NSIS_HOOK_POSTINSTALL` 钩子重建
桌面 / 开始菜单快捷方式、把 `IconLocation` 显式指到这个 ico——缓存键跟着路径走，
新图标立刻生效；钩子里再跑一次 `ie4uinit.exe -show`，让已打开的桌面重读图标。

### 4.3.3 关于页、更新与签名

托盘 →「关于 fy-desktop…」打开控制中心的「关于」页（v1.1 起；此前是桌面层的一块浮层）：
版本号、更新源链接、检查更新按钮、自动更新开关（存进配置 `auto_update`）。

更新链路刻意做得比 `tauri-plugin-updater` 轻：发布流程就是「打完包把
`fy-desktop_x.y.z_x64-setup.exe` 挂到一个 GitHub release 上」，所以直接读
`api.github.com/repos/fsdymy1024/fy-desktop/releases/latest`，从 assets 里挑
带 `setup` 的 exe 拿直链。发现新版本只发一条 toast，不弹窗抢焦点；
「下载并安装」= 下载到临时目录 → `/S` 静默装 → 自己退出。**不做静默替换**：
桌面常驻程序自己换自己的 exe，装到一半失败就再也起不来。

签名用 Tauri 的 `signCommand` 挂自定义签名器（`scripts/sign.ps1`）：
signtool 不在 PATH 里（Windows SDK 只在带版本号的目录下），脚本自己找；
证书按 `FY_SIGN_THUMBPRINT` → `scripts/sign.env.json` 的顺序取，都没有就
**跳过签名而不是报错**——没证书的机器照样出包。当前是一枚本机生成的自签
证书（`scripts/make-cert.ps1`），签名真实有效、文件可校验，但证书链不在
受信任根里，Windows 仍会显示「未知发布者」；要消掉得买 OV/EV 证书，
到时候把指纹换进 `sign.env.json` 即可，构建脚本一行不用改。

### 4.3.4 材质：全局统一 + 单卡可覆盖（v0.9.0 → v0.9.1 定稿，v1.6.0 增加色谱）

这里来回改过两轮，值得把结论写清楚：

- v0.8 是纯全局 `cfg.material`，但玻璃白膜画错层 + 明暗自适应乱翻，
  用户看到的是「选了玻璃没生效」。
- v0.9.0 把材质拆成每卡一份（组件库选的只给新卡）。**这一步过度解读了**——
  用户下一轮明确说「修改材质的时候需要所有元素一起修改，包括各个组件」。
- v0.9.1 定稿：**改材质 = 全局统一应用**，四类元素（所有卡片 / 添加组件页 /
  关于页 / 天气地区页）同一时刻一起变；同时保留右键单卡换材质作为**事后覆盖**，
  下一次改全局会重新统一。真正该修的一直是「卡片 `data-material` 不刷新」，
  以及玻璃配色，不是把材质切成 N 份。

v1.6.0 在这个体系里加了第四套「色谱」：它不改变卡面底色，仍以透明玻璃为底，
只在 `::after` 上叠一层按 `data-kind` 分配的低透明度折射光，用 `screen` 混合提亮。
这样既有颜色区分，又不会把卡片变成纯色块；系统监视与网络原有的图表颜色保持原样，
避免材质把数据可视化也一起染色。

v1.8.0 把这套语言铺到所有表面，且各自有专属色而不是共用一份：系统入口卡片（及其
「全部系统入口」浮层）用玫瑰粉，桌面收纳面板用品红，控制中心用青柠。卡片／面板的
`::after` 都是 `screen` 混合的折射光，内容保持在 `z-index: 2`，光只提亮底色；控制中心
不是透明玻璃窗，所以用同色系暗调底色承托这层光。

| 层 | 归属 | 谁改它 |
| --- | --- | --- |
| `cfg.material` | 全局，管所有卡片 + 收纳面板 + 全部浮层 | 组件库材质按钮 → `setGlobalMaterial()` |
| `WidgetCfg.material` | 单卡覆盖（空串＝跟随全局） | 卡片右键「材质」分组 |
| `body[data-tone]` | 全局，只影响**玻璃卡**内部深浅 | 底图整屏亮度采样 |

数据流（v0.9.1）：组件库点材质 → `onChange({material})` → `setGlobalMaterial()`
做全局同步；`onAdd(kind, size, material)` 只是把同一个值带给新卡，`buildCard` 用
`w.material || cfg.material` 落到 `data-material`。空串＝跟随全局，老配置免迁移。
**关键不在「谁给新卡什么材质」，而在 `setGlobalMaterial` 里的 `syncCardMaterials()`
——它负责刷新已有的那些卡片**（v0.9.0 缺的就是这一步）。

CSS 的关键改动是把材质变量**下沉**：`--ink/--fill/--veil/--stroke` 原来只定义在
`body[data-material=X]` 上，现在并列挂到 `.card[data-material=X]`；收纳面板继续用
`body[data-material=X] .panel`。卡片是变量的作用域边界，后代自动继承，
所以右键把某张卡单独设成暮色时，同屏可以并存暮色卡和玻璃卡。

两个容易漏的地方：

1. **`.surface` 必须显式 `color: var(--ink)`**。只重定义变量不够——`color` 是从
   `body` 继承的，暮色卡会拿到玻璃的深色字，变成深底深字。加了显式声明后，
   每张卡用自己的 ink，暮色 / 石墨卡的浅字才对（这个 bug 是 dump 里
   `getComputedStyle().color` 和背景色对不上才发现的，光看截图容易被过渡动画骗过去）。
2. **`body[data-tone="dark"]` 要限定 `.card[data-material="glass"]`**。0.7 那套
   明暗自适应是全局选择器，会把暮色 / 石墨也一起翻；材质变量下沉到卡片后必须收窄到玻璃卡，
   否则「用户选了暮色」和「系统按亮度翻色」会打架。

抓屏判断也跟着改：`needsShot()` 不再看 `cfg.material === 'solid'`，而是看**有没有
任何一张卡需要底图**（玻璃 / 暮色）。全局设成石墨、但有一张玻璃卡时仍要抓屏。

#### v0.9.1：一次改材质，四类元素一起走

`setGlobalMaterial(mat)` 是唯一的材质变更入口，按顺序做五件事：

1. `S.cfg.material = mat`；
2. 把 `S.cfg.widgets[*].material` 全部清空（回到「跟随全局」）——这是
   **「所有元素一起改」的语义**，之前右键单独设过的卡也被统一；
3. `applyMaterial()` 写 `body[data-material]` → 收纳面板与所有浮层的
   `--pop-*` / `--gal-*` 变量跟着走；
4. `syncCardMaterials()` 逐张刷新 `#stage .card` 的 `data-material`——
   **这一步是 v0.9.0 漏掉的**：`buildCard` 只在渲染时求值一次，
   只改 body 卡片不会重算，所以用户看到「页面变了、组件没变」；
5. 同步组件库的选中态（`.gal[data-mat]` + 按钮 `aria-pressed`，经
   `openGallery` 暴露的 `setMaterial()`），再 `loadGlass()` 重判抓屏。

组件库之所以要单独同步，是因为它自有一套 `--gal-*` 变量、按 `.gal[data-mat]`
取值，不吃 body 的 `--pop-*`。两个变量组各管一摊，改材质时都得照顾到。

### 4.3.5 浮层窗口：可拖动 / 点遮罩关闭（v0.9.1，v0.9.8 调整；v1.1 起被 4.3.6 替代）

三个浮层（组件库 `#gallery`、关于 `#about`、弹窗 `.modal`）此前都是
`position:fixed; inset:0; place-items:center` 的遮罩，窗口固定居中，
而且组件库和关于页都写了 `if (e.target === host) return close()`——
点一下窗口外的暗色区域就整个消失，很容易误关。

v0.9.1 先把「点遮罩关闭」整个删掉，只留 `x` / Esc。但这又走到另一个极端：
浮层打开时整窗接管鼠标（4.3.2 的穿透逻辑），遮罩外点哪儿都没反应，
桌面等于被一块透明板锁死。v0.9.8 改回「点遮罩关闭」，并用「按下位置」防误关。

`floatwin.js` 里两个工具：

- `makeDraggable(panel, handle, key)`：从标题栏 `mousedown` 起，用
  `transform: translate(x,y)` 做偏移，不改布局、不动居中基准。位置按
  `fy.float.<key>` 存 `localStorage`，关掉再开还在上次的地方；不写进
  `config.json`，避免配置被窗口坐标污染。跳过 `button, a, input, textarea,
  select, label, [data-act]`，材质按钮 / 关闭按钮 / 搜索框照常可点。
- `closeOnBackdrop(host, close)`：点遮罩关闭，但只认**按下的地方就是遮罩**
  的那一次点击——从面板里按下、拖到遮罩上松手（拖标题栏、选中文字）时
  标记为 false，不会误关。`x` / Esc / 弹窗「取消」照旧。

拖动期间 `document.body.style.userSelect = 'none'`，结束恢复，免得标题文字
被选中成一片蓝。天气地区弹窗补了 `.modal-x`，与另外两个窗口一致。

### 4.3.6 控制中心：改成独立窗口（v1.1）

v1.1 把 4.3.5 那三个浮层整体搬进独立的 `hub` 窗口。动机不是好看，是浮层方案本身
有结构性问题：

- 浮层叠在桌面层之上，打开时必须整窗接管鼠标（否则点不到浮层后面那块遮罩），
  关掉又要赶紧把鼠标还给桌面；`set_hit_regions(force)` 一开一关，中间任何一次判定
  失误都表现为「桌面被一块透明板锁死」或「点一下就没了」——v0.9.8 那轮反复修的正是这个。
- 浮层没有自己的窗口，就没有任务栏按钮、不能 Alt+Tab、不能最小化，位置也只能靠
  `transform` 偏移凑。
- 组件库 / 关于 / 天气地区各写一套拖动与关闭逻辑，三份代码互相漂移。

窗口化之后：

| 项 | 值 | 原因 |
| --- | --- | --- |
| `label` | `hub` | 在 `tauri.conf.json` 里静态声明 |
| `visible` | false | 启动即以隐藏状态建好，运行时只 `show` / `hide` |
| `decorations` / `transparent` | false / true | 自绘标题栏与圆角，露出桌面 |
| `noRedirectionBitmap` | true | 创建期走 WebView2 alpha 合成，圆角切口不露白底 |
| `alwaysOnBottom` | false | 普通窗口，该在前台就在前台 |
| `skipTaskbar` | false | 控制中心要有任务栏按钮 |

**不在运行时 `new WebviewWindow`**：同机实测第二套 WebView2 会拿到一个不绘制内容的
空白窗口，两套窗口的 `additionalBrowserArgs` 不一致时还会直接创建失败。所以窗口在
配置里声明好，只做 `show` / `hide`。

**尺寸与缩放**：设计稿固定 900×620（v1.2 从 960×660 缩小），
`ui = clamp(屏宽 / 2880, 1, 1.5)`，窗口逻辑尺寸 = 900×620 × ui，内容用
`transform: scale(var(--ui))` 同步放大。按 2880 起算而不是 1920：按 1920 算时
4K 屏会落进 2 倍档，窗口太大直接吃掉半屏；现在 4K 上是 1200×825，1080p 上
就是 1:1。位置存 `fy.hub.pos`（localStorage），`onMoved` 只挂一次，紧凑弹窗期间的
移动不写入，避免覆盖用户拖好的主窗口位置。

**布局算法仍然只有一份**：控制中心不自己算空位。点「添加组件 / 换尺寸 / 换材质 /
换缩放」时发 `invoke('hub_action', { action })`，后端 `emit("hub:action")` 给 `main`
窗口，由 `main.js` 的 `handleHubAction` 用桌面那套 `freeSpot` / `setCardSize` 执行并
落盘。反过来，后端改配置会广播 `config:changed`，控制中心据此重渲染——所以它开着时，
桌面上的右键操作会实时反映到列表。

**紧凑弹窗（只显示弹窗）**：从桌面双击天气卡、或在收纳面板新建 / 重命名分组时，
用户要的只是那个小输入框。桌面侧发出的意图带 `compact: true`，控制中心收到后：

- `body[data-compact]` 生效：`.tb`（标题栏）与 `.body`（侧栏 + 页面）`display: none`，
  `.app` 背景透明、边框与内阴影去掉，`.layer` 遮罩也透明——屏幕上只剩弹窗本体；
- **窗口尺寸不变，打开时的位置也不动**。曾经实现成「缩到弹窗大小（466×213）并居中」，
  视觉上更像原生弹窗，但会带出一阵跳变，弹窗自身也跟着变尺寸，所以改回「尺寸不动、
  只隐藏主界面」；
- 弹窗标题行就是抓手：`mousedown` 落在 `.dlg-head`（按钮除外）时调 `startDragging()`，
  拖弹窗即拖窗口。主界面里的弹窗不启用——那里拖一下会把整个 900×620 的窗口带跑。
  拖动不写 `fy.hub.pos`（`onMoved` 里 `compact` 直接 return），不污染主界面位置；
- 换弹窗（天气地区 ↔ 新建分组）**不等于**关窗：`openDialog` 拆旧弹窗时传
  `hideWindow = false`。传 `true` 会走「关紧凑弹窗 → `hide_hub`」，新弹窗就建在一个已经
  隐藏的窗口里，看起来像闪退；
- 关掉弹窗（`x` / Esc / 点空白 / 提交成功）→ `hide_hub`，窗口一起收起；下次从托盘
  打开仍是完整主界面（`data-compact` 已清）。

**冷启动竞态**：窗口隐藏期间 WebView2 会把页面挂起，`hub_boot` 往往比托盘 / 桌面
发来的意图晚很多。迟到的意图只留在后端的 `HubPending` 里，而 `hub:intent` 事件早
就发过了（那时监听还没注册）。所以监听装好后要再补取一次 `hub_boot`，把 `pending`
取出来处理——否则「冷启动时点桌面上的天气地区」一点反应都没有。

**桌面层的启动竞态**：`AppState` 是在 `setup()` 里 `app.manage()` 的，而 WebView2
可能已经把 `index.html` 加载完并发出 `boot`。这一次调用会以 `state not managed` 失败，
`main.js` 的 `boot().catch` 直接把整层换成错误屏，而且不会自愈——用户看到的是
「桌面上什么都没有」。修法在 `bridge.js` 的 `invokeRetry`：只对 `not managed` 这类
错误重试，其它错误照常抛出，不把真错误藏起来。

### 4.3.7 系统入口与使用文档（v1.4）

**系统入口**是一张中号卡片：10 个常用位按 5×2 排列，卡片右上「›」打开
`#launcher-pop`。浮层宽 280 设计像素、最高 380，按名称搜索并按「设置 / 工具 /
管理」筛选；标题行 `.lp-head` 是拖拽把手，位移除以 `S.scale` 换成设计像素后夹回桌面范围。
浮层与卡片右键菜单共用后端的一个矩形槽位，点外面时一起收起。

命令字符串只在 `src-tauri/src/launcher.rs` 的 `ENTRIES` 白名单里。`boot` / `hub_boot`
下发给前端的是 id、名称、说明、分类、图标键（cmd 仅用于悬停展示），启动只能走
`open_launcher_entry(id)`；`set_launcher_favorites` 收到的 id 会经过 `is_valid`、
去重、上限 10 的清洗。`ShellExecuteW` 每次调用都写 `launch.log`，失败时由前端 toast
显示——「点了没反应」必须能查到错误码。常用项存 `config.launcher_favorites`，字段缺值
时回退到默认 10 项，配置结构没有破坏性变化。

**使用文档**页是控制中心侧栏的本地静态页，v1.7 起位于「游戏性能」与「设置」之间。
它只汇总现有入口，不新增设置路径：卡片拖拽与右键、设置页四类卡片、天气与性能、
桌面收纳、托盘与 `launch.log` 排查都写在 `hub.html` 的 `.page-docs` 里，`hub.js` 的
`VIEWS` 负责切页，`hub.css` 负责显示。文档随程序版本一起更新，不需要联网。

### 4.3.8 控制中心 v1.7：导航分组与设置页（v1.7）

**导航按使用频率分两组**：桌面（我的组件 / 添加组件 / 收纳文件夹 / 天气地区）与应用
（系统入口 / 游戏性能 / 使用文档 / 设置 / 关于）。桌面四页都带计数徽标（组件数 /
分组数 / 地区数），是每天会点的那几个；应用组是配置与说明，放在下半区。

**游戏性能不进「添加组件」画廊**：它是游戏场景的信息面板，尺寸按指标数动态变化，
和 102 / 210 三档桌面组件不是一个场景；只从「游戏性能」页添加和管理。
它的桌面展示开关切的是 `WidgetCfg.visible`，卡片本体不删，所以指标和拖过的位置都跟着配置走。

**设置页固定四张整宽卡片**，不再用两列栅格，因为两列下每张卡只有约 300px 宽，
材质和圆角都被挤成了下拉式的小控件：

- 材质：`#matlist` 四等分网格，每个选项是一张「整条色卡 + 名称 + 一句说明」的小卡，
  色卡高度压到 18px；选中态靠橙色描边 + 色卡右上角圆点角标，不占标题行宽度。
- 圆角风格：`#cornerseg` 五档铺满整行（`.seg.grow` 让按钮 `flex: 1`），
  下方 `#corners-note` 显示当前档位说明。
- 桌面：界面缩放（分段按钮）与时钟显示秒（开关），说明文字与标题同行。
- 维护：一张卡内两列，桌面底图与配置文件各占一列，中间竖线分隔。

整页密度用 `.page-prefs` 局部收紧（标题栏 8px、卡片间距 8px），保证 620 高的窗口
一屏放得下，不留滚动条。开关就地归位：图标标签在「收纳文件夹」页的标签条里，
开机自启与自动更新在「关于」页的信息卡里，设置页不再重复出现。

**多地区天气**：`Config.weather_regions: Vec<WeatherCfg>` 存地区表，每项有
`id / lat / lon / city / admin`；`WidgetCfg.weather_region` 存卡片绑定。
`normalize_weather()` 在每次 `load_or_default` 末尾跑：旧 `config.weather` 迁进列表、
丢掉无效经纬度、重复 id 重新编号、绑定失效的卡回落到第一个地区。
后端 `weather.rs` 的缓存从「一份」改成按地区 id 的 `HashMap`，
`weather_now()` 返回 `Vec<Weather>`；`weather_refresh(region)` 可只刷一个地区。
前端 `main.js` 用 `S.wx`（region → payload）分发，`applyWeather` 只推给绑定了该地区的卡，
所以两张天气卡可以显示不同城市而互不覆盖。

### 4.3.9 控制中心「系统信息」页（v1.9）

**第十页**，位于「游戏性能」与「使用文档」之间。纯展示：打开时采一次快照，
右上角「↻ 刷新」重新采集；不轮询、不落盘、不新增配置项、不进「添加组件」画廊。

**信息按主体分行**：同一主体（CPU / 内存 / 显卡 / 主板…）的字段排在一行里，
标签在上、值在下，值一律左对齐。顺序按重要性：主流硬件在前（CPU → 内存 → 显卡 → 主板），
系统辅助信息在后（操作系统 / BIOS / 内核 / 主机名 / 运行时长），中间一道 1px 细线分段
（硬件段行间本来就没有线，分段线也不加粗）。

**整卡共用一套 6 列网格**（`.sgrid`）：硬件各行统一「第一项占 3 列 + 第二项占 3 列」，
系统段每项占 1 列（操作系统占 2 列）。所有行的字段起点因此落在同一批列边界上。
每行若按自身比例分宽度，行与行的标签就会参差——这是最容易被忽略的排版退化。

**「内存条明细」「物理磁盘」复用同一套网格**：`.sys-mod` 用 `display: contents` 把
内部的名称与值直接变成网格项，名称占前 3 列、值占后 3 列，于是这两处的第二列
起点与上方硬件行的第二列完全相同。早期版本用 `space-between` 把值推到行的右端，
视觉上与上方错开，已废弃这种写法。

**数据来源分两层**：基础信息走 `sysinfo`（CPU 型号 / 核心数 / 频率、内存总量与占用、
卷容量与剩余、系统版本 / 主机名 / 运行时长），硬件详情走 WMI（主板、BIOS、内存条、
显卡、磁盘型号）。几个必须记住的坑：

- WbemLocator 是**进程内** COM 组件（`wbemprox.dll`），必须用 `CLSCTX_INPROC_SERVER`；
  用 `CLSCTX_LOCAL_SERVER` 会报 `0x80040154`，表现为整页硬件信息为空。
- 显存取显示适配器注册表项的 `HardwareInformation.qwMemorySize`（64 位）；
  WMI 的 `Win32_VideoController.AdapterRAM` 是 32 位字段，8GB 以上显卡会溢出。
- 物理盘按 WMI `Index` 排序，不能用 WMI 返回顺序（那是设备枚举序，实测为 index 倒序）。
- 卷 → 物理盘的型号映射走关联类 `Win32_LogicalDiskToPartition` 的 `Disk #N`，
  不能按容量猜——同容量的两块盘会把型号张冠李戴。
- WMI 硬件项**普通用户即可读**，管理员只影响温度传感器那类接口；
  不得以「需要提权」为由留空。
- 磁盘的**卷标**（`label`）与**型号**（`model`）是两个字段：`sysinfo` 在 Windows 上
  的 `Disk::name()` 返回的是卷标（常叫 "Windows" / "系统"），不是硬件型号。
  两者混存会让 C: 显示成卷标，并让自检拿卷标去比型号而在 CI 上误报。

不展示序列号与 MAC；任一项读不到、OEM 填了占位值或 WMI 不可用时显示「—」，
不报错、不弹窗、不影响其它页。

### 4.3.10 游戏性能卡片：横排指标栏（v1.10）

桌面上的游戏性能卡是一根横条，**一个指标一列**，列宽 90（吸附网格 6 的整数倍），
列高 51 **= 中号卡 102 的一半**：它要在桌面上当一条状态栏，而不是一块面板。
51 是这个项目里唯一不按网格取整的高度，代价是竖着叠两张时缝隙会在 3 / 9 之间跳——
换来的是「半高」这个确定的视觉比例，横向仍按 90 逐列对齐。
每列从上到下四层：

1. 小圆点 + 指标名，右上角是这一列的量程（CPU「100%」、内存总容量、磁盘总容量、协商速率）；
2. 大字数值 + 小号单位（`17px / 8px`），数字用等宽字形，刷新时不跳字宽；
3. 副信息一行（CPU 是当前频率 + 温度，内存是占用百分比，磁盘是剩余空间，网络是反方向速率）；
4. 走势线贴在列底（7px 高的一条线，半高卡里再高就要挤掉副信息）。

**每列一色**（CPU 青、内存紫、磁盘琥珀、网络绿、显卡粉、FPS 橙）：桌上同时摆着天气、
时钟、网络几张卡，只靠名字区分六列指标眼睛要来回扫；颜色是给「第几列是什么」用的索引，
不是装饰。内存与磁盘这类占用率还会在数值行身后铺一条极淡的同色底（`.pf-fill`），
宽度就是当前百分比——数值之外多一个「用了多少」的整体感受。

**色谱材质下不画分隔线**：默认材质里相邻列共用一条 1px 左边框；换成色谱时改由每列自己的
色底分区（`::before` 一道从列顶淡出的同色渐变），分隔线全部撤掉——颜色本身就是分界，
再加一条灰线反而把同色系切断。这条规则只对 `.card[data-material="spectrum"]` 生效，
其它材质仍保留分隔线。

**最左侧的时间列固定**：它不属于指标表，配置里也**不存** `time` 这个 key，而是挂载时无条件画在
第一列，所以「游戏性能」页的指标点选永远增删不到它。宽度算在 `perf_dims(count)` 里
（`(count + 1) × PERF_CELL`），前后端同一套数；秒跟着设置页的「时钟显示秒」开关走，
用组件自己的 1s 定时器刷新，不依赖 metrics 心跳（游戏模式下心跳可能被降频）。

**为了这四层，后端多送了四个字段**：`cpuFreq`（各逻辑核当前频率的最大值，MHz）、
`memUsed` / `memTotal`（字节）、`diskTotal` / `diskFree`（系统盘字节）。只有百分比时
「已用 23.7 GB / 共 31.8 GB」和「剩余 362 GB」都写不出来，前端自己猜总量会让数字与任务管理器对不上。

列宽与列高分别写在 `config.rs` 的 `PERF_CELL` / `PERF_ROW_H` 和 `widgets.js` 的同名常量里，
`npm run check:dims` 会断言两边一致——这一组数决定后端怎么排、前端怎么画，错一位就错位。

### 4.4 分组的格子系统

收纳面板内部是 **6 列**网格（`organizer.js` 的 `COLS`），单元格是**正方形**
（CSS `aspect-ratio: 1`，宽由列宽决定；面板被拖窄时用 `min-height` 兜底）：
图标 24dp + 名称 1 行，名字长了直接省略号，全名走 `title` 悬停。

面板宽度也照着卡片网格定：**两张中号并排 + 一条最小缝** = 2 × 210 + 6 = 426
（`config.rs` 的 `ORG_W`，不再按屏宽比例伸缩）。426 扣掉左右内边距、边线与
5 道 4px 间隙后，每个格子仍有 62px 见方——和旧版每排 7 个时一样大，图标与标签
都不用缩小。宽度上限就是 426——右下角把手只能把面板往窄里拖。老配置
（配置版本 < 6）首次启动会按新宽度重算一次，右边缘不动。

条目不足一行时补空单元格（`padCells`），否则最后一行的列宽会被撑开，看起来像错位。
面板右上角四个按钮里第一个是「全部折叠 / 展开」，只作用于真实分组；「待整理」是
虚拟分组，始终展开。

#### 4.4.1 分组标题行：整行可点的折叠开关

每条分组由「标题行 + 格子区」两段拼成，标题行（`.shelf-head`）自己就是一个按钮：

- **整行可点**：点标题行的任意位置折叠 / 展开，不必瞄准右侧那个 16px 的小三角。
  小三角退化成纯视觉提示——`aria-hidden="true"` 且 `tabindex="-1"`，否则读屏会把
  「行按钮 + 行内按钮」念成两个控件干同一件事。
- **反馈只到「刚好看得出来」**：光标变手型 + 5% 白（深底 2%）；整行大面积反白会抢掉
  内容本身的注意力。键盘聚焦另给 1.5px 蓝色描边，只在 `:focus-visible` 时出现。
- **键盘同权**：标题行 `role="button" tabindex="0" aria-expanded`，Enter / 空格切换。
  折叠后整块面板会重建，焦点用 `requestAnimationFrame` 抢回同一个分组，可以连续切换。
- **间距**：标题行内边距 2px，悬停底色正好罩住「文字高度 + 四周 2px」；与下方格子之间
  再留 7px（合计 9px，与分组之间的 9px 间距对齐）。此前下边距只有 5px，图标的上边框
  几乎顶到文字。折叠后下面没有内容，这道缝用 `.shelf:not(.folded)` 排除。
- **「待整理」不参与**：虚拟分组收起它没有可隐藏的内容，所以不给点击语义、也不渲染
  小三角。旧版本把它也渲染成可点，点下去只会把 `__loose` 写进 `folded`，随后又被
  `config.rs` 的 `normalize` 清掉——表现就是「点了没反应」。

面板右键菜单跟组件右键菜单共用 `showMenu` 与同一套结构（标题 → 材质 → 动作），
只是去掉了「尺寸」和「调整布局」两段——面板没有档位。材质那组改的是**全局**材质
（面板没有自己的材质字段，`--fill/--ink` 都挂在 `body[data-material]` 上）。

## 5. 窗口与交互模型

### 5.1 窗口属性

桌面层（`main`，铺满主屏）：

| 属性 | 值 | 原因 |
| --- | --- | --- |
| `transparent` | true | 要露出壁纸 |
| `noRedirectionBitmap` | true | WebView2 alpha 合成，贴顶卡片不再露系统标题栏 |
| `decorations` | false | 无边框 |
| `skipTaskbar` | true | 桌面常驻，不占任务栏 |
| `alwaysOnBottom` | true | 在桌面层之下，不挡图标与右键菜单 |
| `visible` | false | 等前端 `ui_ready` 再显示，避免白闪 |
| `shadow` | false | 全屏窗口加阴影会拖慢合成 |

控制中心（`hub`，普通窗口）：`decorations: false`、`transparent: true`、`visible: false`、
`alwaysOnBottom: false`、`skipTaskbar: false`。尺寸与位置由前端按屏宽算（见 4.3.6），
窗口本身只负责 `show` / `hide`。

> **`decorations: false` 不等于「没有标题栏」**：实测窗口样式仍是 `0x14CB0000`
> （`WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX`），就是「有完整标题栏、
> 只是拉不动边框」。四扇窗口都在创建期启用 `noRedirectionBitmap`；启动时再统一过一遍
> `window::strip_caption()` 清掉 caption 一族样式并补 `WS_POPUP`，覆盖
> `main` / `hub` / `traypop` / `dlg`，详见 9.41。

启动链路：`setup` → 铺满主屏 → `exclude_from_capture` → 建托盘 → 起采样 → 保持隐藏；
前端 `boot()` 拿配置/布局/玻璃 → 渲染 → `ui_ready` → 后端 `show()` + `SW_SHOWNOACTIVATE`。

> 为什么必须等前端：开发中曾因 CSP 拦掉 `__TAURI__` 注入，窗口一直隐藏，界面全空却什么都看不到，排查很久。
> 现在 `bridge.js` 会把「`__TAURI__` 不存在」「事件监听被拒」直接画在页面上。

### 5.2 鼠标穿透

Tauri 的 `set_ignore_cursor_events(true)` 没有 Electron 的 `forward: true`——一旦穿透，
**自己也就收不到鼠标移动**了，无法靠前端判断「光标进来了」。

做法：前端上报热区，后端轮询。

```
前端：卡片移动/缩放/增删/折叠后 → set_hit_regions([{x,y,w,h}...], force)
后端：spawn_hit_guard 线程，每 30ms GetCursorPos
      命中任一矩形   → set_ignore_cursor_events(false)
      离开全部矩形   → set_ignore_cursor_events(true)
```

代价是 30ms 一次 `GetCursorPos`，开销可忽略（实测常驻 CPU < 1%）。
拖拽期间前端传 `force = true` 强制接管，避免拖到卡片外就断。

### 5.3 回到桌面层

按 Win+D（显示桌面）会把窗口最小化。`on_window_event` 只处理「点关闭 → 隐藏」，
显示桌面则靠守卫线程顺手查 `is_minimized`，是则 `restore_to_desktop()`（`SetWindowPos(HWND_BOTTOM)`）。

截图自检时反过来：先 `raise_temporarily()`（`HWND_TOPMOST`）把窗口顶上来，拍完 `restore_to_desktop()` 回底层。

## 6. 架构

```
┌──────────────────── 前端（WebView2，无框架 ESM） ────────────────────┐
│ main.js      桌面层：启动编排、坐标变换、顶部拖拽条、系统入口浮层   │
│ hub.js       控制中心：九页渲染、弹层、窗口尺寸与紧凑弹窗            │
│ widgets.js   八个组件的 DOM 模板与数据绑定（mount 返回更新器）       │
│ organizer.js 收纳面板渲染、网格拖拽、右键菜单                        │
│ bridge.js    invoke / listen 薄封装 + 启动重试 + 失败诊断            │
└──────────────────────────────┬───────────────────────────────────────┘
                    invoke / emit（见 6.1）
┌──────────────────────────────┴───────────────────────────────────────┐
│ commands.rs   IPC 入口，只做参数校验与转发                           │
│ launcher.rs   系统入口白名单：id → 启动目标，常用位清洗              │
│ state.rs      AppState { cfg, scale, hit, design }                   │
│ window.rs     铺满、穿透守卫、置顶/回底                              │
│ monitor.rs    系统与网络采样（1s 心跳，emit("metrics")）             │
│ weather.rs    天气双源（15min，emit("weather")）                     │
│ autostart.rs  开机自启（HKCU）                                       │
│ tray.rs       托盘菜单（emit("tray:open-menu")）                     │
│ desktop/      扫描、移动、图标、抓屏                                 │
└──────────────────────────────────────────────────────────────────────┘
```

### 6.1 IPC 一览

| 命令 | 方向 | 说明 |
| --- | --- | --- |
| `boot` | → | 一次性返回配置、设计尺寸、缩放、版本、收纳根、自启状态、系统入口清单 |
| `hub_boot` | → | 控制中心启动：配置、版本、收纳根、自启、色板、系统入口清单、待处理的意图（`pending`） |
| `open_hub` / `hide_hub` | → | 打开 / 隐藏控制中心，可带「打开哪一页、弹哪个框」的意图 |
| `hub_action` | → | 控制中心 → 桌面窗口的意图转发（加组件 / 换尺寸 / 换材质 / 换缩放） |
| `open_launcher_entry` / `set_launcher_favorites` | → | 按 id 启动白名单入口 / 保存 10 个常用位 |
| `hub_log` | → | 控制中心的日志出口（WebView2 的 console 不进终端） |
| `ui_ready` | → | 前端渲染完成，后端显示窗口 |
| `save_config` | → | 整份配置落盘（前端 320ms 防抖） |
| `desktop_view` | → | 扫描桌面，返回分组与未收纳条目 |
| `sys_info` | → | 采集一次系统与硬件信息（CPU / 内存 / 磁盘 / 主板 / BIOS / 内存条 / 显卡 / 系统版本），只读 |
| `desktop_icons` | → | 批量取图标 data URL（每次 8 个，避免卡顿） |
| `move_into` / `move_out` | → | 移入分组 / 移回桌面 |
| `tidy_preview` / `tidy_apply` | → | 一键整理：先预览再执行 |
| `create_group` / `rename_group` / `delete_group` | → | 分组增删改 |
| `open_path` / `reveal_path` / `open_root` / `open_config_dir` | → | 打开、定位、开目录 |
| `set_hit_regions` | → | 上报热区（物理像素） |
| `glass_snapshot` | → | 抓屏，返回 1/3 降采样的 base64 底图（模糊由前端 CSS 做） |
| `set_autostart` | → | 开关开机自启 |
| `weather_now` / `weather_refresh` | → | 取缓存 / 主动刷新 |
| `set_material` / `set_corners` / `quit_app` / `dev_dump` | → | 材质、圆角预设、退出、诊断 |
| `metrics` / `weather` / `tray:open-menu` / `autostart:changed` / `tauri://drag-drop` | ← | 后端推送 |
| `hub:intent` / `hub:action` / `config:changed` / `desktop:changed` / `glass:update` | ← | 后端推送（窗口之间转发，见 4.3.6） |

### 6.2 配置

`%APPDATA%\com.fy.desktop\config.json`

```jsonc
{
  "version": 6,
  "scale": 0,                    // 0 = 自动（按屏宽）
  "material": "glass",           // glass | dusk | solid
  "corners": "continuous",       // square | small | classic | soft | continuous
  "glass": true,                 // 是否抓屏铺玻璃
  "show_labels": true,
  "autostart": true,
  "weather": { "lat": 31.23, "lon": 121.47, "city": "上海" },
  "launcher_favorites": ["settings", "display", "sound", "wifi", "mstsc", "notepad", "calc", "taskmgr", "snip", "cleanmgr"],
  "widgets": [
    // size 是档位，w/h 由它推出（小 102×102 / 中 210×102 / 大 210×126）
    { "id": "weather-1", "kind": "weather", "x": 186, "y": 42, "size": "m", "w": 210, "h": 102, "material": "", "visible": true },
    // perf 的宽高按 metrics 数量推导；visible=false = 保留设置但不在桌面显示
    { "id": "perf", "kind": "perf", "x": 300, "y": 24, "size": "m", "w": 108, "h": 42, "material": "", "metrics": ["cpu", "mem"], "visible": false }
  ],
  "organizer": {
    "x": 1458, "y": 36, "w": 426, "h": 0,
    "folded": ["archive"],
    "root": "",                  // 空 = <桌面>\fy-desktop
    "groups": [{ "id": "dev", "name": "开发工具", "color": "#3d8bf0" }]
  }
}
```

`visible` 缺省为 true，老配置免迁移。游戏性能关掉桌面展示时只把它改成 false，
`metrics` 与 `x/y` 留在同一条 `WidgetCfg` 里；重新打开、应用重启、电脑重启都按这份配置恢复。
隐藏卡不渲染、不占热区、不参与吸附与找空位，但仍参与尺寸和坐标规整，避免恢复时越界。

`version` 用于迁移。v0.2 **删掉了** v0.1 布局迁移：尺寸规范全变了，
把旧坐标按比例搬过来只会让卡片互相压叠，不如按新规范重排一遍。

## 7. 关键取舍

| 决策 | 选择 | 放弃的方案 | 理由 |
| --- | --- | --- | --- |
| 技术栈 | Rust + Tauri v2 | Electron | 内存从 ~180 MB 降到 ~60 MB，安装包从 80 MB 降到 1.9 MB；COM / GDI / Win32 直接可用，不用写 native addon |
| 玻璃 | 抓屏离屏模糊 | DWM / Acrylic API | 系统 API 在 Win11 桌面层不可靠，且无法控制模糊半径 |
| 收纳 | 真实文件夹 | 虚拟分组（v0.1） | 用户要的是「文件真的进去了」；虚拟分组只是界面幻觉，换台机器就没了 |
| 图标 | Shell COM 取图 | 首字色块（v0.1） | 真实图标是「收纳格看起来像真的」的关键一环 |
| 鼠标穿透 | 后端轮询热区 | 全窗口不穿透 | Tauri 没有 `forward`，前端无法感知穿透状态下的鼠标位置 |
| 自启 | 直连 `auto-launch` | `tauri-plugin-autostart` | 插件把模式写死 `Dynamic`，管理员身份下会误写 HKLM |
| 前端框架 | 无（原生 ESM） | React / Vue | 组件只有 7 个、状态简单；引框架首屏多 100ms 且增加维护面 |

## 8. 安全与权限

- `capabilities/default.json` 显式列出所需能力：`core:event:default`、窗口显示/隐藏/穿透/尺寸/位置。
  没列的 IPC 一律拒绝——这是 Tauri v2 相对 Electron 更硬的一层。
- `security.csp = null`：`withGlobalTauri` 注入的 `__TAURI__` 需要放行内联脚本。
  代价是失去 CSP 保护，收益是零配置可用；页面本身不加载任何外部资源，风险可控。
- 前端不碰文件系统：所有路径操作都在 Rust 侧，且都经过 `sanitize()` 与重名检测。
- 打开文件用 `cmd /c start` + `CREATE_NO_WINDOW`，路径整体作为参数传递，不拼字符串。

## 9. 踩过的坑

按发现顺序记录，都是真实卡住过的问题。

1. **CSP 拦掉 `__TAURI__`** → 界面全空白。现在失败会画到页面上，且窗口不再依赖前端才显示（见第 12 条）。
2. **Tauri v2 权限缺失** → 8 条 `event.listen not allowed`，指标/天气全不更新，界面看着「正常」但数据是 `--`。
3. **CSS 变量继承的是计算值** → 给 `.surface.on-dark` 改 `--ink` 后子元素仍是黑字，必须显式 `color: var(--ink)`。
4. **`EnumWindows` 收起 0 个窗口** → `GetWindow(hwnd, GW_OWNER)` 无 owner 时返回 `Err`，原判断写反了；
   改成 `map(|h| !h.0.is_null()).unwrap_or(false)` 后一次收起 7 个。
5. **最小化其它窗口后自己也消失** → `alwaysOnBottom` 窗口被桌面壳盖住；抓图前必须临时置顶，拍完回底。
6. **`sysinfo` 0.40 构造器返回 `Result`** → 十几个方法调用全部编译报错，要 `match` 出来再 `refresh_*`。
7. **`static WIFI: Mutex<(Link, Instant)>`** → `Instant::now()` 不是 const，只能 `Mutex<Option<..>>`。
8. **把 JS 正则写进 Rust** → `/(code|git)/.is_match()` 不是 Rust 语法；改 `&[&str]` + `contains`。
9. **布局迁移把旧尺寸搬过来** → 卡片互相压叠；直接删掉迁移，让默认布局重建。
10. **`tauri.conf.json` 的 NSIS 字段有白名单** → `shortcutName` / `createDesktopShortcut` 不在 v2 schema 里，
    写了直接报 `not valid under any of the schemas`；默认行为就是创建桌面快捷方式。
11. **NSIS 工具链走 GitHub** → 打包时会从 `github.com/tauri-apps/binary-releases` 下载 NSIS 与
    `nsis_tauri_utils.dll`。网络受限时先确认 `%LOCALAPPDATA%\tauri\NSIS\makensis.exe` 存在，
    或从 `downloads.sourceforge.net` 取官方 NSIS 手动放进去。
12. **`visible: false` 的窗口会被 Tauri 再藏一次（最坑的一个）** → 原设计是「等前端渲染完再显示，
    避免白底闪一下」。实际 Tauri 在 WebView 初始化完成后会再应用一次初始窗口状态：`ui_ready` 刚
    `ShowWindow` 出来，随即又被藏回去。时序取决于 WebView2 冷启动快慢，所以表现是**偶发**——
    重启后桌面上什么都没有，但进程活着、内存正常、日志一片干净。
    修法：`visible: true` + `setup` 里 `SW_SHOWNOACTIVATE`。`body` 本来就是 `transparent`，
    提前显示不会闪白，「优化」本身就是伪需求。
    推论：**窗口可见性不该依赖前端**。现在窗口与渲染层解耦，另加就绪看门狗把「前端多久没就绪」
    打进日志，避免同类问题再次变成「什么都没发生」。
13. **`WDA_EXCLUDEFROMCAPTURE` 恢复后要等一帧** → 截图前 `SetWindowDisplayAffinity(WDA_NONE)`
    后立刻 `BitBlt`，DWM 还没合成新帧，抓到的是窗口仍然隐形的上一帧，截图上就是「一个组件都没有」。
    等 180ms 再抓。这个现象极容易被误判成「渲染挂了」。
14. **多开写同一份 `config.json`** → 连点两次图标起两个实例，两组窗口叠在一起，谁写谁覆盖。
    命名互斥体 `Local\fy-desktop-single-instance` 保证单实例；`FY_SHOT` / `FY_SELFTEST` /
    `FY_ALLOW_MULTI=1` 下放行（调试必须能起第二份，见第 34 条）。
    第二实例**不能只是静默退出**：用户点图标就是想看到界面，进程没了、屏幕上没任何变化，
    报障会变成「程序打不开」。改成命名事件 `Local\fy-desktop-open-hub`：第二进程
    `OpenEventW` + `SetEvent` 后退出，主实例里一个线程 `WaitForSingleObject` 等这个事件，
    等到就 `show` + `unminimize` + `set_focus` 控制中心。
    几个细节：事件用 **auto-reset**（连点几次只拉起一次，不排队）；**不用 `FindWindowW`
    找窗口发消息**——tao 的窗口类名不对外承诺，且主实例可能还没建完窗口；第二进程
    `OpenEventW` 失败（主实例还没挂上监听 / 正在退出）时只写日志、不弹框；Windows 的
    前台锁偶尔拦下 `set_focus`，表现是任务栏图标闪一下，属预期。事件监听线程用
    500ms 超时轮询退出信号，进程退出时不会留下一个等不到的线程。
15. **`alwaysOnBottom` 的窗口会被 Chromium 当成后台视图卸载** → 系统始终认为桌面层窗口被遮住，
    Chromium 的遮挡计算把它归类为隐藏视图，触发后台节流，几分钟后卸载视图释放资源，恢复时重载整页。
    肉眼是「组件闪一下再回来」，代价是指标历史、玻璃底图全部重来。修法是 `additionalBrowserArgs`：
    `--disable-features=...,CalculateNativeWinOcclusion` + 三个 `--disable-*-backgrounding/throttling`。
    注意 Tauri 默认会传 `msWebOOUI,msPdfOOUI,msSmartScreenProtection`，自己设置这个字段时要一并写回。
    另外 `backgroundThrottling` 配置项在 Windows **不生效**（官方标注 Unsupported），别指望它。
    定位手段：`[ui] ready` 打 `nav=导航类型` 与 `boots=会话内启动次数`，
    `nav=reload` + `boots>1` 就是重载，`nav=navigate` + `boots=1` 才是真正的首帧。
16. **穿透窗口里的弹层「输入不进去」** → 窗口按热区穿透，弹层在屏幕中央、不在任何热区里，
    鼠标一点就穿到桌面，焦点跟着跑掉；输入框还在，但键盘再也不认。
    修法：弹层打开期间把 `force` 置真（整窗接管鼠标），关闭时还原；点遮罩不关闭，
    而是 `preventDefault` + 把焦点还给输入框。这条对所有模态都适用，不是单个弹层的问题。
17. **网卡枚举顺序 ≠ 路由顺序** → 「取第一个非回环 IPv4」在有 VMware / Hyper-V / WSL 的机器上
    会命中虚拟网卡（本机就排在 `以太网` 前面的两块 `vEthernet`）。正确做法是让内核回答：
    对 `223.5.5.5:80` 做一次 UDP `connect`（不发包），`local_addr()` 即出口地址，
    再拿它去 `Networks` 里反查网卡名。兜底扫描时按名字跳过 `vEthernet/vmware/tun/tap` 等。
18. **Open-Meteo 的地理编码不认中文** → `name=西湖区` 返回空，只有拼音/英文能命中，
    做不到区县级。改用 photon（OSM）：`q=西湖区` 直接返回 `state/city/name` 三段，
    正好拼成「浙江省 · 杭州市 · 西湖区」；注意它不支持 `lang=zh` 参数，传了会报错。
19. **`mount()` 早于 `place()`** → 组件在挂载时读 `clientHeight` 拿到 0，如果按「量一次尺寸画一次」
    的写法（模拟时钟表盘就是这样），尺寸会永远停在最小档，只有用户手动拉一下才恢复。
    改成每次 `tick` 对一次尺寸、首帧再补一次 `requestAnimationFrame`。
20. **`cmd /c start` 在无窗口进程里派生出「隐藏的窗口」** → 「打开收纳文件夹」两个入口
    （面板按钮、托盘菜单）都表现为点了没反应。原因是 cmd 自己是以 `CREATE_NO_WINDOW` 起的，
    `start` 派生新进程时会继承「不要显示窗口」的启动信息，于是资源管理器窗口建好又立刻
    按隐藏状态显示。改成 `ShellExecuteW`（返回值 >32 才算成功），并保留 `explorer` 兜底、
    写 `launch.log`、前端 toast——「点了没反应」这种报障，没有日志就只能猜。
21. **`forecast_days=1` 会把「未来 6 小时」截成「今天剩下的小时」** → 22 点以后 hourly
    数组只剩 2 格。这不是边界情况，一天有一半时间会撞上。取 2 天数据、用接口返回的
    `current.time`（`timezone=auto`，就是当地时刻）对齐当前小时，再连取 6 格。
    顺带记一个：`<svg>` 不写 `height` 时的**默认对象高度是 150px**，弹性布局里它会通过
    `min-height: auto` 变成行的最小高度，把同一张卡里后面的行挤出去——必须显式 `min-height: 0`。
22. **`invoke` 失败是静默的** → 后端返回 `Result::Err` 时前端只拿到一个 rejected promise，
    页面上什么都不会发生，用户只能描述「点了没反应」。凡是会打开外部程序、改动文件系统的
    命令，失败都要走 toast（`guardOpen`），否则排查只能靠猜。
23. **一个「隐藏的」资源管理器窗口会把后续所有打开请求都吃掉** → 这是第 20 条的真凶。
    `ShellExecuteW` 在 explorer 已运行时**不新建窗口**，而是给已有窗口发导航消息；如果那个
    窗口是隐藏的（`cmd /c start` 留下的），文件夹就被导航进了一个看不见的窗口，返回值还是 42
    「成功」——日志上一切正常，屏幕上什么都没有。实测：调用前 `EnumWindows` 里有一个
    `IsWindowVisible == false` 的 `CabinetWClass`，调用后窗口数 +0。
    改法：`explorer.exe /n,<path>` 强制开新窗口，再轮询 `CabinetWClass` 找新出现的 HWND，
    `ShowWindow(SW_SHOWNORMAL)` + `SetForegroundWindow` 兜住「建好了但是隐藏的」。
    验证方式也是这条思路：枚举窗口看**新旧差集**和 `IsWindowVisible`，不能只看返回值。
24. **近白底放在深色壁纸上必然刺眼，靠调透明度救不回来** → 「原色」一直想做「素纸」，
    从 `rgba(252,247,240,.94)` 调到 `rgba(237,232,224,.9)` 用户还是说刺眼。亮色面在暗背景
    上的对比度是 10:1 级别，压不透明度只会变灰、不会变暗。最终改成深灰实底
    `rgba(43,40,37,.82)` + 浅字，对比度反而更高、又不抢视线。材质之间要有**明暗差**才分得开。
25. **自由缩放和「对齐」是矛盾的** → 拖角能拉成任意宽高，等于每张卡都是独一无二的尺寸，
    永远差几个像素。改成三档预设（a / 2a / 2a×1.5a）后，宽高只有 3 种取值，横竖自然对齐。
    产品层面的教训：能用一个离散集合表达的东西，别给连续自由度。
26. **`closest('[data-mat]')` 会命中自己** → 组件库的根节点 `.gal` 也带 `data-mat`
    （给 CSS 按材质换底色用），于是点击事件冒泡到 `#gallery` 时，`closest` 一路向上
    找到了 `.gal`，任何一次点击都被当成「点了材质按钮」并 `return`。表现是「点添加没
    任何反应」，而且不报错。改成只认具体类名 `.matbtn`：**给容器挂状态属性时，别再用
    同一个属性名做事件委托的判定依据。**
27. **图标里的文字不会自动视觉居中** → `text-anchor="middle"` 居中的是**字宽**，不是
    墨迹：`fy` 里 `f` 没有下降部、`y` 有，实际包围盒偏上偏左。直接写会顶到圆角边缘。
    用一次 `translate/scale/translate` 把墨迹框搬到画布正中（缩到 78%），四周留白才均匀。
28. **伪元素会盖住元素的 background** → 玻璃卡片的白膜原来写在 `.surface` 的
    `background: var(--fill)` 里，底图写在 `::before` 里。但定位伪元素永远画在
    元素背景**之上**，底图一铺就把白膜整个盖死了——「玻璃」实际渲染出来的就是
    壁纸原样，和「暮色」毫无区别，用户切材质等于没切。改法：白膜必须是
    `::before` 自己的 `background-image` 的**第一层**（`linear-gradient(var(--veil), …), var(--shot)`），
    多层 background 的第一层画在最上面。**「一层在元素上、一层在伪元素上」这种
    叠层结构，永远要检查谁先画谁后画。**
29. **自适应明暗会和材质选择器打架** → 原来有一套「采样底图，偏暗就把卡片翻成
    深色 + 浅字」的规则（`body[data-tone="dark"]`），本意是保证可读性，但它是
    **无条件全局选择器**，把「玻璃」也一起翻了——壁纸一暗，玻璃渲染出来就是石墨色，
    用户视角就是「选了玻璃没生效」。v0.8 一度把整条采样链路删掉，但那是把孩子
    和洗澡水一起倒了：用户明确要 0.7.0 的观感（含明暗自适应）。
    **v0.9 的正解是「收窄作用域」而不是「删功能」**：`data-tone` 只限定
    `.card[data-material="glass"]` 生效，作为玻璃内部的深浅变化；暮色 / 石墨是用户
    明确选的身份，绝不被亮度改写。教训：一个「自动」规则和「用户显式选择」冲突时，
    先问能不能给自动规则划边界，别急着砍掉它。
30. **资源管理器的图标缓存按路径记，不认文件内容** → exe 换了图标但路径没变，
    桌面快捷方式会一直显示旧图标（签名信息都对、exe 里也确实嵌着新图标，
    就是不显示）。给快捷方式一个**独立的 ico 文件**当 `IconLocation`，缓存键变了，
    新图标立刻出现；NSIS 钩子里再跑 `ie4uinit.exe -show` 兜底。
31. **PowerShell 5.1 按 ANSI 读没有 BOM 的 .ps1** → 脚本里的中文注释全部变成
    乱码，乱码里如果出现 `"` 就直接语法错误，脚本一行都跑不了。仓库里的
    `.ps1` 必须存成 UTF-8 **带 BOM**；同理，给 `Get-Content` 读的 JSON 配置
    别写中文（或统一 `-Encoding UTF8`）。另外 5.1 不支持 `?.` 这类 7 语法，
    脚本要按 5.1 的语法写。
32. **`explorer /n,<path>` 会把快捷方式当文件夹导航** → 这是 v0.8.1 修的严重
    bug：点收纳格子里的 `.lnk`，有的正常启动程序，有的却跳到用户目录的「文档」。
    看 `launch.log` 才发现分裂的根源——凡是日志里跟着 `new window shown` 的，
    都是 explorer 把 `.lnk` 当成文件夹、开了一个资源管理器窗口导航过去（它解析
    不了快捷方式目标就落到默认目录）；而那些回落到 `ShellExecute → 42` 的反而正常。
    `/n` 的语义本来就是「以文件夹方式开新窗口」，根本不该用在快捷方式上。
    修法：`open_path` **按类型分流**——`Path::new(path).is_dir()` 为真才用
    `/n`（保留 v0.6 的隐藏窗口修复），快捷方式和普通文件直接 `ShellExecuteW`，
    让 shell 按关联打开。**验证不能只看函数返回 Ok**——两种路径都返回成功，
    必须看日志里有没有 `new window shown`：修复后点 `.lnk` 只应出现
    `ShellExecute → 42`，不该再冒出新窗口。顺带解决了「explorer 开一次 +
    fallback 再开一次」的重复启动。
    （排查时的另一个小坑：Git Bash 会把环境变量里的 `C:\x` 自动转成 `C:/x`，
    要用 `MSYS_NO_PATHCONV=1` 才能把原生反斜杠路径传给程序。）
33. **把材质变量从 body 下沉到卡片时，`color` 不会跟着变量走** → 只在
    `.card[data-material=X]` 上重定义 `--ink` 是不够的：`color` 是从 `body` **继承**
    来的属性，body 上是玻璃的深色字，暮色卡就会「深底 + 深字」几乎看不清。
    必须给 `.surface` 显式写 `color: var(--ink)`，让每张卡用自己的 ink。
    发现手段是 dump 里同时记 `getComputedStyle(el).backgroundColor` 和 `.color`：
    背景是 `rgba(24,18,14,.62)`、文字却是 `rgba(26,22,19,.93)` 一眼就露馅。
    **只看截图容易被 0.45s 的 background 过渡动画骗过去**（截到中间态）。
34. **验证 debug 版时正式版还在跑，等于在测旧代码** → 单实例保护会让新起的
    debug 进程立刻退出，而 `FY_SHOT` 的截图 / dump 全来自那个已运行的正式版进程，
    表现是「改了 JS 完全没生效、dump 还是旧格式」。跑 debug 前要么先关掉正式版，
    要么带 `FY_ALLOW_MULTI=1`。另外 `spawn_shot` 截图后会 `app.exit(0)`，而
    `dumpLayout` 的 `invoke('dev_dump')` 是异步的，json 有时抢不到落盘——
    **dump 偶尔缺失不等于功能没生效**，以配置落盘 + computed style 为准。
    深挖一层：`dumpLayout` 挂在 `loadGlass().then(...)` 里，抓屏慢时两拍
    （400ms / 6s）都可能排在截图退出之后。所以要验证某个瞬时状态，
    就在调试分支里**自己同步 `invoke('dev_dump')`**，别等 boot 那两拍。
    第二实例现在还会顺手把已运行实例的控制中心叫到最前面（见第 14 条），
    于是「看起来启动了」这件事比从前更能骗人：屏幕上出现的那扇窗户完全是旧进程的，
    改动一处没生效也会显得「窗口都弹出来了，应该没问题」。
35. **只改 `body` 上的 CSS 变量，不会让「渲染时固化」的 DOM 属性跟着变** →
    卡片的 `data-material` 是 `buildCard` 里 `w.material || cfg.material`
    求一次值写死的。改全局材质后 body 变量换了、浮层全变色，唯独桌面组件
    纹丝不动，用户视角就是「改材质没一起改」。**凡是 CSS 靠属性选择器命中，
    JS 就得显式刷新那个属性**；变量继承只能救「用 var() 取值的地方」。
36. **模态遮罩上的 `e.target === host → close()` 是误关重灾区** → 桌面常驻
    程序里点一下窗口外的桌面是极自然的动作，窗口却整个消失。改成只有
    `x` / Esc / 取消才关；同时把窗口做成可拖动的（translate 偏移），
    用户才能把它挪到不挡事的地方，而不是被迫关掉重开。
37. **`WDA_EXCLUDEFROMCAPTURE` 是常开不起的「全局隐身开关」** → v0.1 为了抓
    底图时拍不到自己，启动就给窗口设了这个标志。它确实让 `BitBlt` 拍到纯桌面，
    但副作用是**所有**截图链路（Windows 截图工具、PrintScreen、第三方工具、
    别的进程的屏幕 DC）都拍不到小组件——用户视角「一截图组件就消失」。
    正确姿势是**瞬时开关**：默认 `WDA_NONE`，抓底图前设排除、抓完立刻还原，
    全程 ~150ms；设置排除后要等 DWM 合成一帧（留 150ms）再 BitBlt，
    否则抓到的还是「没排除」的上一帧。验证要靠**另一个进程**的 GDI BitBlt
    截图对比，自己进程里的截图看不出差别（同一套屏幕 DC）。
38. **`Command::arg` 会给整串套引号，把 `/select,` 的参数切断** → 收纳格里右键
    「打开所在位置」跳到了「文档」。explorer 的分隔符是空格，正确写法是
    `/select,"C:\路径 with space\a.lnk"`——**引号只包路径**；而 Rust 的
    `Command::arg("/select,C:\… with space\a.lnk")` 遇到空格会把**整个参数**
    包成 `"/select,C:\… with space\a.lnk"`，explorer 在自己的解析器里按空格
    切开后 `/select,` 只剩半截，于是退化成打开默认文件夹（文档）。
    改用 `CommandExt::raw_arg` 自己拼引号。顺带两件事：
    - `/select,` 会**复用已有窗口**，不产生新 HWND，所以「轮询新窗口、等不到就
      报错」的逻辑必须放宽——等一小段、把仍隐藏的资源管理器窗口亮出来即可，
      否则每次定位都白等 1.5s 还弹失败 toast；
    - 文件夹的 `/n,<path>` 有同样的引号问题，一并改成 `/n,"<path>"`。
    验证手段：`FY_REVEAL_PATH=<含空格的 .lnk>` 起程序，看 `launch.log` 里
    `reveal … → Ok`，且没有新窗口落在文档。

39. **`#traymenu` 是铺满全屏的容器，`host.contains(e.target)` 恒为真** → 托盘菜单
    点哪儿都收不回，一直挂在桌面上。判断要落在 `.tm` 菜单盒上。另外点击**别的应用
    / 任务栏**时我们窗口根本收不到事件（桌面层 + 不激活），只靠前端 `mousedown`
    兜不住：把菜单矩形用 `set_menu_rect` 报给后端，`spawn_hit_guard` 的 30ms 轮询
    顺带读 `GetAsyncKeyState(VK_LBUTTON)`，在菜单外按下就 `emit("menu:outside")`。
    注意菜单刚弹出的那一拍左键可能还按着（托盘那一下），要先看到一次抬起再开始判，
    否则菜单会立刻把自己关掉。

40. **窗口铺满整屏，托盘菜单就会被任务栏「吃掉」** → 任务栏挪到左侧 / 右侧后，
    右键菜单跑屏幕外、或只露出一半。原来的定位只认两件事：「右对齐图标」和
    「图标在上半屏还是下半屏」。左侧任务栏的图标在 x≈0，右对齐等于把菜单整体推到
    屏幕左边；右侧任务栏的图标贴着右边缘，右对齐又让菜单压进任务栏那一条——
    窗口铺满整屏（含任务栏区域），任务栏永远在最上层，被盖住的部分就是「没画出来」。
    改法：**用图标自己的位置判断任务栏在哪条边**——托盘图标就画在任务栏里，
    离哪条屏幕边最近，任务栏就在哪条边。菜单往对面展开，竖排时底边与图标对齐；
    放不下就翻到图标另一侧，最后夹回屏幕内。
    方向**不能拿 `work_area` 判断**：它只反映「此刻」，而任务栏随时会被挪走；
    工作区只当兜底夹取（顺便兜住自动隐藏的任务栏）。
    两个容易踩的换算：`TrayIconEvent::Click.rect` 是 `Position` / `Size` **枚举**
    （物理值被包了一层），取值得走 `to_physical`；屏幕坐标必须先减窗口原点，
    才能和 `innerWidth / dpr` 对上。
    验证：真机上四种任务栏位置都试一遍，`FY_UI=traybottom` / `trayright` /
    `trayleft` / `traytop`（分别模拟任务栏贴四条边，`traymenu` 是 `traybottom` 的旧名）
    配合 `FY_SHOT` 出图，再看 dump 里 `probe.tray` 记下的菜单尺寸与落点。0.5 倍缩放的自绘菜单在 4K 上很小，只靠肉眼容易看错，
    数值对得上才算过。

41. **`decorations: false` 摘不掉标题栏，白条会在「层级一变」时从区域顶边冒出来** →
    「点一下组件、点别的窗口、点桌面，组件上边缘就出现一条白条，右上角还带着
    最小化 / 最大化 / 关闭」，那三个按钮就是标题栏本人。实测主窗口样式
    `0x14CB0000` = `WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX |
    WS_VISIBLE | WS_CLIPSIBLINGS`：`decorations: false` 只摘了 `WS_THICKFRAME`，
    `WS_CAPTION` 一直在。铺满全屏时标题栏正好压在屏幕顶上、被当成屏幕边缘；
    窗口一裁成区域，标题栏就只能从区域矩形里露头，而且**系统只在窗口被激活时
    才画它**——所以表现成「层级一变就冒白条」。那片 GDI 区域 WebView 层不会重画，
    白条于是长期留在那儿，直到碰巧有一次重绘。
    排查三件套：抓屏取像素比对（正常 `48,62,84`，出白条时 `91,108,132`，圆角缺口处
    直接是纯白）；`RedrawWindow(RDW_INVALIDATE|RDW_NOERASE|RDW_UPDATENOW)` 之后
    白条消失（证明是「画上去没被抹掉」而不是布局错）；`GetWindowLongPtr(GWL_STYLE)`
    打印样式，一眼看穿。`strip_caption()`（清 caption 一族样式、补 `WS_POPUP`、
    `SWP_FRAMECHANGED`）只能压住运行时样式回填，消不掉 DWM 在 `CreateWindowEx`
    时烘焙的那条标题栏。早期版本因此把整扇主窗口上移、渲染层再同步下移，
    代价是所有屏幕 / 窗口 / 热区坐标都要补偿。v1.5.2 改为创建期启用
    `noRedirectionBitmap`，让 WebView2 走 alpha 合成，标题栏从根上不生成，
    `TOP_CUT` 坐标绕行随之移除；侧窗再配 `WM_NCCALCSIZE` 接管，圆角切口直接
    透出桌面。顺手的好处：屏幕最上面那约 23 CSS px 从「标题栏」变回客户区，
    点那里不会再拖动 / 激活窗口。

42. **「N 秒没就绪就显示错误屏」会把慢启动永久固化成故障** → 开机自启时四套 WebView2
    同时冷启动，`boot` 超过 5 秒是常态，但 `fallback.js` 把它当成「模块加载失败」，
    直接 `document.body.innerHTML = …`。`#stage` 随之消失，`boot` 恢复后第一件事就是
    `$('#stage').style` → TypeError，一次慢启动永久停在「启动失败」；它还 `force`
    清空热区，整屏窗口把桌面点击一起吃掉，`boot` 失败后没人再上报热区，桌面就一直是死的。
    正解是**兜底只判断「模块到底跑没跑」**：`main.js` 在模块体第一行设
    `window.__fyBootStarted`（`import` 失败时这行不会执行，正好就是兜底该管的情况），
    兜底见到标记就让路，超时提示只 `append` 一层、绝不替换 DOM。判定「慢 / 死」要靠
    日志而不是计时器：`boot` 那一行 `[ui] boot 应答 +Nms` 出现 = 页面起来了只是慢。
43. **`CLSCTX_LOCAL_SERVER` 创建 WbemLocator 会报 `0x80040154`** → 「系统信息」页的
    主板 / BIOS / 内存条 / 显卡全部为空，只剩 `sysinfo` 能采到的 CPU 与内存。
    原因不是缺权限：WbemLocator 是**进程内** COM 组件（`wbemprox.dll`，注册在
    InprocServer32 下），必须用 `CLSCTX_INPROC_SERVER`。这个错误码看着像「类没注册」，
    极易被误判成「WMI 不可用 / 需要管理员」，但普通用户其实读得到所有硬件项。
44. **`Win32_VideoController.AdapterRAM` 是 32 位字段** → 8GB 显存的显卡读出来是 0 或
    溢出后的错值。显存要读显示适配器注册表项的 `HardwareInformation.qwMemorySize`（64 位）。
45. **WMI 返回的顺序不是磁盘顺序** → `Win32_DiskDrive` 给的是设备枚举序，实测为 index 倒序
    （3、2、1、0），既非盘符序也非容量序。必须按 `Index` 排。
    更隐蔽的是**卷到物理盘的型号映射**：按容量猜会让两块同容量的盘张冠李戴
    （E: 与 F: 容量接近却属不同盘），正解是关联类 `Win32_LogicalDiskToPartition`
    的 `Antecedent` 里的 `Disk #N`。注意它返回的是对象路径
    （`\\HOST\root\cimv2:Win32_LogicalDisk.DeviceID="C:"`），不是 PowerShell 展示的格式，
    得按 `.DeviceID=` 去切。
46. **用 `innerText` 验证显示会漏掉可见性问题** → `innerText` 对 `display: none` 的元素
    也能读到文本，于是「页面空白」这种问题在自动核对里显示为「内容都在」。查可见性必须用
    `getBoundingClientRect()` / 计算样式，再配一张截图。
47. **同优先级的媒体查询写在基础规则前面等于没写** → 「系统信息」页的窄屏降列
    （`@media (max-width: 560px)`）原本放在 `.sgrid` / `.sys-mods` 的基础规则之前，
    同优先级下后写的才生效，降列从来没起作用。媒体查询必须放在它要覆盖的规则之后。
48. **`sysinfo` 的 `Disk::name()` 在 Windows 上是卷标，不是型号** → 「系统信息」页把
    卷标和磁盘型号塞进同一个 `name` 字段，于是「卷标有值就不覆盖型号」这条规则让
    C: 显示成卷标而不是硬盘型号；自检再拿这个 `name` 去物理盘列表里比对型号，
    在 CI 的 `windows-latest` 上必然失败——那台机器 C: 的卷标就叫 `Windows`。
    本地机器卷标为空（走了型号兜底）所以一直侥幸通过，**本地绿 ≠ CI 绿**。
    解法是两个字段分开存：`label` 是卷标、`model` 是型号，型号只来自 WMI 关联映射。
    凡是把「卷标 / 别名 / 用户起的名字」当硬件身份用的地方，都要先问一句：
    这个值在目标机器上会不会恰好是别的意思。

## 10. 后续路线

| 版本 | 内容 |
| --- | --- |
| v0.9.2 | 修复：截图工具拍不到桌面组件（`WDA_EXCLUDEFROMCAPTURE` 改为抓底图时瞬时开关） |
| v0.9.9 | 收纳格子改正方形 / 每排 7 个、单行标签、面板「全部折叠/展开」、面板右键菜单与组件统一 |
| v1.0.0 | 正式版基线：最小 CSP、路径归属校验、配置版本号与增量写回、备忘录落盘、测试与 CI 门禁 |
| v1.1.0 | 分组标题行整行折叠、格子内拖拽排序、图标白底抠除（`SIIGBF_BIGGERSIZEOK` + 边缘检测）、多屏支持、备忘录可编辑、模糊强度可调、正式代码签名证书 |
| v1.4.0 | 系统入口白名单与 10 常用位、可拖动的全部入口浮层、卡片顶部拖拽条、控制中心「系统入口 / 使用文档」两页、移除「调整布局」入口 |
| v1.5.0 | 五档圆角风格、控制中心新增「设置」页并重组「外观与行为」、配置新增 `corners` |
| v1.5.1 | 收纳面板宽度 = 两张中号 + 一条缝（426）、每排 6 个、配置版本升到 6 |
| v1.5.2 | 四窗创建期 alpha 合成，移除 `TOP_CUT` 坐标绕行；圆角切口不再露白底 / 黑底 / 暗边 |
| v1.6.0 | 第四套「色谱」材质：透明卡面 + 按组件区分的折射光；网络上行走势与下行分色，组件库预览改用组件图标 |
| v1.7.0 | 控制中心按「桌面 / 应用」重排导航，新增天气地区与游戏性能页；设置页改整宽单排卡片，开机自启移入关于、图标标签移入收纳文件夹；天气支持多地区与逐卡绑定 |
| v1.7.1 | 修复开机自启后首屏被误判成故障：兜底屏只在模块没执行时介入，看门狗放宽到 10s 并补 `boot` 耗时日志 |
| v1.8.0 | 色谱各表面各有专属色与折射光；游戏性能移出添加组件画廊，指标与位置跨显示开关和重启保留 |
| v1.9.0 | 控制中心新增「系统信息」页（第十页）：基础信息走 `sysinfo`、硬件详情走 WMI，只读不可配置；整卡共用 6 列网格，内存条明细与物理磁盘的第二列与上方对齐 |
| v1.9.1 | 修复磁盘的卷标与型号混存：拆成 `label` / `model` 两个字段，型号只来自 WMI 关联映射，磁盘卡片先显示型号再显示卷标 |
