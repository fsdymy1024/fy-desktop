//! 配置读写。
//!
//! 配置放在 `%APPDATA%\com.fy.desktop\config.json`。首次启动会尝试读取
//! v0.1（Electron 版本，`%APPDATA%\fy-desktop\config.json`）里的分组归属，
//! 免得老用户升级后桌面收纳全空。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const CONFIG_VERSION: u32 = 6;

/// 最小吸附网格 / 最小缝隙（设计像素）。和前端 main.js 的 GRID / GAP 是同一套数。
pub const GRID: f64 = 6.0;

/// 小号边长（设计像素）。102 是 6 的整数倍，两张小卡并排的宽度才有意义。
pub const S: f64 = 102.0;

/// 中号 / 大号的宽度（设计像素）= 两个小号 + 一条最小缝隙，2 × 102 + 6 = 210。
/// 这样「两张小卡并排」与「一张中卡」占同样的宽度、留同样的缝。
pub const MW: f64 = 2.0 * S + GRID;

/// 尺寸档位 → 宽高（设计像素）
pub fn dims(size: &str) -> (f64, f64) {
    match size {
        "s" => (S, S),
        "l" => (MW, S + 24.0),
        _ => (MW, S),
    }
}

/// 某个组件允许的尺寸档位。
///
/// v0.7 起除备忘录外一律取消「大」：210×126 在桌面上太占地方，而多出来的
/// 24px 高度只够把同样的内容排松一点。系统入口的 10 个常用位在中号 5×2
/// 刚好排满，所以也只有「中」一档；日历塞不下 102×102，同样只剩「中」。
pub fn sizes_for(kind: &str) -> &'static [&'static str] {
    match kind {
        "notes" => &["m", "l"],
        "launcher" | "calendar" | "perf" => &["m"],
        _ => &["s", "m"],
    }
}

/// 性能卡片：一列就是一个小尺寸组件（102×102），里面竖着叠两格，
/// 每格宽 = 小组件宽，高 =（小组件高 - 最小缝隙）/ 2 = 48；列间横向再留 GRID。
/// 与前端 widgets.js 的 perfDims() 是同一套数，normalize 用它重算 w/h。
pub const PERF_CELL: f64 = S;
pub const PERF_ROW_H: f64 = (S - GRID) / 2.0;
/// 每列两格，时间占第一格；列数 = ceil((指标数 + 1) / 2)。
pub fn perf_dims(count: usize) -> (f64, f64) {
    let n = count.min(12) as f64;
    // 时间列永远在，哪怕一个指标都没选
    let cols = ((n + 1.0) / 2.0).ceil();
    (cols * PERF_CELL + (cols - 1.0) * GRID, S)
}

/// 温度从前是独立指标（cpuTemp / diskTemp / gpuTemp / memTemp），现在并进主指标列：
/// 老配置里的温度键拆成「主指标进 metrics + 该列的温度开关进 perf_temps」。
/// 不拆的话升级后会多出一列认不出来的指标——前端白名单会把它丢掉，
/// 但列数已经按旧 metrics 算过了，卡片宽度就会多一格。
/// memTemp 直接丢：普通内存条没有温度传感器，这一项从来没有数据。
fn normalize_perf_metrics(metrics: &mut Vec<String>, temps: &mut Vec<String>) {
    let base_of = |k: &str| match k {
        "cpuTemp" => Some("cpu"),
        "diskTemp" => Some("disk"),
        "gpuTemp" => Some("gpu"),
        _ => None,
    };
    let mut kept: Vec<String> = Vec::with_capacity(metrics.len());
    let mut next_temps: Vec<String> = Vec::new();
    for k in metrics.drain(..) {
        match base_of(&k) {
            Some(base) => {
                let b = base.to_string();
                if !kept.contains(&b) {
                    kept.push(b.clone());
                }
                if !next_temps.contains(&b) {
                    next_temps.push(b);
                }
            }
            None => {
                if k != "memTemp" && !kept.contains(&k) {
                    kept.push(k);
                }
            }
        }
    }
    // 开关必须挂在真的选中的主指标上：指标被移掉，剩下的开关就没意义了
    for t in temps.drain(..) {
        if kept.contains(&t) && !next_temps.contains(&t) {
            next_temps.push(t);
        }
    }
    *metrics = kept;
    *temps = next_temps;
}

pub fn default_size(kind: &str) -> &'static str {
    match kind {
        // 数字钟只有一串时间，给中号纯属浪费桌面
        "digital" => "s",
        _ => "m",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WidgetCfg {
    pub id: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    /// s | m | l。w/h 是它的推导结果，前端按档位重算，不单独调
    #[serde(default = "d_size")]
    pub size: String,
    pub w: f64,
    pub h: f64,
    /// glass | dusk | solid | spectrum。空 = 跟随全局 cfg.material（老配置兼容）
    #[serde(default)]
    pub material: String,
    /// perf 组件横排显示的指标 key（cpu / mem / fps 等）。空 = 用默认三项。
    /// 老配置没有这个字段，serde default 保证升级后不丢。
    #[serde(default)]
    pub metrics: Vec<String>,
    /// perf 组件里哪些列要显示温度（存的是主指标的 key：cpu / disk / gpu）。
    /// 温度不是独立指标，只能挂在已选中的主指标上，所以它不占列、也不进 metrics。
    /// 老配置里温度是独立 key（cpuTemp 等），normalize 会拆到这两个数组里。
    #[serde(default)]
    pub perf_temps: Vec<String>,
    /// 天气组件用的地区 id（见 `Config::weather_regions`）。
    /// 空或指向已删除的地区 = 跟随第一个地区。
    #[serde(default)]
    pub weather_region: String,
    /// 是否显示在桌面。游戏性能关掉桌面展示时只改成 false，
    /// 卡片连同 metrics/x/y 一起留住，下次打开或重启都能恢复。
    #[serde(default = "d_true")]
    pub visible: bool,
}

fn d_size() -> String {
    "m".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupCfg {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizerCfg {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub groups: Vec<GroupCfg>,
    #[serde(default)]
    pub folded: Vec<String>,
    /// 收纳根目录。空 = 桌面下的 fy-desktop 文件夹
    #[serde(default)]
    pub root: String,
    /// 桌面上是否显示收纳面板。false = 在面板右键菜单里「移除」了它，
    /// 从控制中心「分组」页再加回来（配置本身保留，分组和文件都不动）
    #[serde(default = "d_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeatherCfg {
    /// 地区 id（r1、r2…），天气组件靠它挑地区。老配置没有，normalize 补上。
    #[serde(default)]
    pub id: String,
    pub lat: f64,
    pub lon: f64,
    /// 末级地名，卡片标题显示它（如「西湖区」）
    pub city: String,
    /// 完整行政区划，鼠标悬停时显示（如「浙江省 · 杭州市 · 西湖区」）
    #[serde(default)]
    pub admin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub version: u32,
    /// 配置版本号（乐观锁）。
    ///
    /// 前端是「整份配置 + 320ms 防抖」回传的，而后端命令（建分组、换地区、
    /// 改材质）也会直接改配置。两边同时写就会出现「整份回传把后端刚做的改动抹掉」。
    /// 每次后端落盘都 +1，前端回传时带上自己拿到的值，不一致就说明中间有人改过。
    #[serde(default)]
    pub rev: u64,
    /// 界面缩放。0 = 按屏幕宽度自动
    #[serde(default)]
    pub scale: f64,
    /// glass | dusk | solid | spectrum
    #[serde(default = "d_material")]
    pub material: String,
    /// classic | soft | continuous
    #[serde(default = "d_corners")]
    pub corners: String,
    #[serde(default)]
    pub widgets: Vec<WidgetCfg>,
    pub organizer: OrganizerCfg,
    /// 天气地区列表。每张天气卡按 `WidgetCfg::weather_region` 取其中一个；
    /// 后端按地区各自缓存一份天气，改动列表不必重启进程。
    #[serde(default)]
    pub weather_regions: Vec<WeatherCfg>,
    /// 旧版单地区配置：只在升级时用来迁进 `weather_regions`，
    /// normalize 之后始终等于第一个地区，旧代码读它也不会错。
    #[serde(default = "d_weather")]
    pub weather: WeatherCfg,
    #[serde(default)]
    pub autostart: bool,
    /// 是否用抓屏底图做真毛玻璃。老机器上抓屏失败时前端自动降级
    #[serde(default = "d_true")]
    pub glass: bool,
    #[serde(default = "d_true")]
    pub show_labels: bool,
    /// 时钟要不要显示秒。模拟时钟的秒针不受此开关影响
    #[serde(default = "d_true")]
    pub show_seconds: bool,
    /// 启动后自动去 GitHub 看一眼有没有新版本（只提示，不自动替换）
    #[serde(default = "d_true")]
    pub auto_update: bool,
    /// 是否已授予硬件传感器访问权限。未授予时 perf 组件把温度 / GPU 显示为 N/A。
    #[serde(default)]
    pub perf_admin: bool,
    /// 备忘录内容，键是组件 id。
    ///
    /// 以前存在 WebView 的 localStorage 里：组件被移除后条目残留、WebView2 清理
    /// 缓存时正文直接丢，而其它状态都在 config.json 里——两套持久化策略不一致。
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    /// 系统入口组件的 10 个常用位，存入口 id。全局共用一份，控制中心可编辑。
    #[serde(default = "d_launcher_favorites")]
    pub launcher_favorites: Vec<String>,
    /// 音乐卡绑定的播放器：SMTC 的 AUMID（也可能是可执行文件路径）。
    /// 空 = 自动匹配——谁在放就控制谁，同等情况下优先认得的音乐播放器。
    #[serde(default)]
    pub music_source: String,
    /// 音乐卡歌词配色：正在播放的一句 / 前后两句，#rrggbb。
    /// 空 = 跟随当前材质的文字色，不写死颜色。
    #[serde(default)]
    pub lyric_now: String,
    #[serde(default)]
    pub lyric_side: String,
    /// 用户手动选中的歌词候选：键是「歌名|歌手」，值是 `LyricCandidate.id`。
    /// 删掉某个键 = 这首歌恢复自动匹配。
    #[serde(default)]
    pub lyric_picks: BTreeMap<String, String>,
    /// 音乐来源模式：`smtc`（默认，接管系统里的播放器）或 `local`（内置播放器放本地文件）。
    /// 两种模式产出同形的 `music` 快照，卡片不感知来源。
    #[serde(default = "d_music_mode")]
    pub music_mode: String,
    /// 本地播放器的音乐文件夹（绝对路径）。`local` 模式下递归扫描其中的音频文件。
    #[serde(default)]
    pub music_folders: Vec<String>,
    /// 本地播放器的音量 0..1。不影响系统音量，只乘在解码输出上。
    #[serde(default = "d_music_volume")]
    pub music_volume: f64,
    /// 本地播放顺序：`order`（顺序，默认）或 `shuffle`（随机）。
    #[serde(default = "d_music_order")]
    pub music_order: String,
    /// 内置播放器最后播到的那首（文件绝对路径）。冷启动扫完曲库就定位到它，
    /// 播放键接着往下走，不必每次从第一首开始；文件不在了就当没记过。
    #[serde(default)]
    pub music_last_path: String,
    /// 本地歌词目录（绝对路径）。换歌时先在这些目录里找同名 .lrc，找不到才走在线匹配。
    #[serde(default)]
    pub lyric_folders: Vec<String>,
    /// 保存歌词的默认目录，必须是 `lyric_folders` 里的一项；空 = 用第一个目录。
    #[serde(default)]
    pub lyric_save_dir: String,
    /// 默认音乐目录是否已经铺过一次。铺过之后用户再删掉就不自动加回来，
    /// 否则「移除 Music 文件夹」下次启动又会原地出现。
    #[serde(default)]
    pub music_seeded: bool,
}

fn d_material() -> String {
    "glass".into()
}
fn d_corners() -> String {
    "continuous".into()
}
fn d_true() -> bool {
    true
}
fn d_weather() -> WeatherCfg {
    WeatherCfg {
        id: "r1".into(),
        lat: 31.2304,
        lon: 121.4737,
        city: "上海".into(),
        admin: "上海市".into(),
    }
}
fn d_launcher_favorites() -> Vec<String> {
    crate::launcher::default_favorites()
}
fn d_music_mode() -> String {
    "smtc".into()
}
fn d_music_volume() -> f64 {
    0.8
}
fn d_music_order() -> String {
    "order".into()
}

/// 收纳面板的宽度（设计像素）：两张中号组件并排 + 一条最小缝隙。
///
/// 2 × 210 + 6 = 426。和卡片共用同一套网格，面板左右边缘才能和卡片边缘落在
/// 同一条线上。v2.4 起面板宽度固定为 426、高度随内容自适应，不再允许拖拽改尺寸；
/// 宽度不变的前提下每排改为 7 个正方形格子（organizer.js 的 COLS），
/// 格子约 53px 见方，图标、圆角与标签按比例缩小，风格比例保持不变。
pub const ORG_W: f64 = 2.0 * MW + GRID;

impl Config {
    /// 首次运行的默认布局：左列小组件，右侧收纳面板。
    /// 坐标是「设计像素」——屏幕实际像素除以缩放比之后的坐标系。
    pub fn default_for(design_w: f64, design_h: f64) -> Self {
    let _ = design_h;
        let groups = default_groups();
        let org_w = ORG_W;
        // 0 = 高度跟内容走。面板里 5 个分组通常只占半屏，
        // 固定成整屏高会留下一大片死白。
        let org_h = 0.0;
        let org_x = (design_w - org_w - 36.0).round();

        // 左列让开桌面图标的第一列（图标列含文字标签约 130 设计像素宽）。
        // 窗口在桌面层之下，图标永远画在卡片上面；默认位置贴边就等于让图标压住整列卡片。
        // 起点与间距都取吸附网格（6）的整数倍：竖排每张卡之间正好留出 6 的缝。
        let col_x = 186.0;

        Self {
            version: CONFIG_VERSION,
            rev: 1,
            scale: 0.0,
            material: d_material(),
            corners: d_corners(),
            widgets: vec![
                widget("weather", col_x, 42.0),
                widget("clock", col_x, 150.0),
                widget("calendar", col_x, 258.0),
                widget("system", col_x, 366.0),
                widget("network", col_x, 474.0),
            ],
            organizer: OrganizerCfg {
                x: org_x,
                y: 36.0,
                w: org_w,
                h: org_h,
                groups,
                folded: vec!["archive".into()],
                root: String::new(),
                enabled: true,
            },
            weather_regions: vec![d_weather()],
            weather: d_weather(),
            // 桌面小组件装完就该跟着系统起来，默认开；托盘里随时能关。
            autostart: true,
            glass: true,
            show_labels: true,
            show_seconds: true,
            auto_update: true,
            perf_admin: false,
            notes: BTreeMap::new(),
            launcher_favorites: d_launcher_favorites(),
            music_source: String::new(),
            lyric_now: String::new(),
            lyric_side: String::new(),
            lyric_picks: BTreeMap::new(),
            music_mode: d_music_mode(),
            music_folders: Vec::new(),
            music_volume: d_music_volume(),
            music_order: d_music_order(),
            music_last_path: String::new(),
            lyric_folders: Vec::new(),
            lyric_save_dir: String::new(),
            music_seeded: false,
        }
    }
}

/// 歌词配色只接受 `#rrggbb`，空串表示跟随材质。
/// 取色器给的格式是固定的，但配置文件是文本，手改/老版本都要兜住。
fn normalize_color(s: &mut String) {
    let v = s.trim().to_ascii_lowercase();
    let ok = v.is_empty()
        || (v.len() == 7
            && v.starts_with('#')
            && v[1..].bytes().all(|b| b.is_ascii_hexdigit()));
    *s = if ok { v } else { String::new() };
}

fn widget(kind: &str, x: f64, y: f64) -> WidgetCfg {
    let size = default_size(kind).to_string();
    let (w, h) = dims(&size);
    WidgetCfg {
        id: format!("{kind}-{}", next_seq()),
        kind: kind.into(),
        x,
        y,
        size,
        w,
        h,
        material: String::new(),
        metrics: Vec::new(),
        perf_temps: Vec::new(),
        weather_region: String::new(),
        visible: true,
    }
}

fn next_seq() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

pub fn default_groups() -> Vec<GroupCfg> {
    vec![
        GroupCfg {
            id: "dev".into(),
            name: "开发工具".into(),
            color: "#3d8bf0".into(),
        },
        GroupCfg {
            id: "design".into(),
            name: "设计素材".into(),
            color: "#b16ce0".into(),
        },
        GroupCfg {
            id: "docs".into(),
            name: "常用文档".into(),
            color: "#2fa27c".into(),
        },
        GroupCfg {
            id: "media".into(),
            name: "影音图像".into(),
            color: "#e2712c".into(),
        },
        GroupCfg {
            id: "archive".into(),
            name: "归档".into(),
            color: "#8d9aa6".into(),
        },
    ]
}

pub fn config_path() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("com.fy.desktop")
}

fn file() -> PathBuf {
    config_path().join("config.json")
}

pub fn load_or_default(design_w: f64, design_h: f64) -> Config {
    let p = file();
    if let Ok(text) = std::fs::read_to_string(&p) {
        if let Ok(mut cfg) = serde_json::from_str::<Config>(&text) {
            // v5 → v6：收纳面板收窄到「两张中号 + 一条缝」（426）。旧配置的宽度
            // （常见 486 / 520）会让 6 个格子摊成大方块，所以按新宽度重算一次；
            // 右边缘保持不动，视觉上只是左边收窄一条。v3 及更早的 600 宽面板
            // 也走这一步，不必再单独迁移。
            if cfg.version < 6 {
                let right = cfg.organizer.x + cfg.organizer.w;
                cfg.organizer.w = ORG_W;
                cfg.organizer.x = (right - ORG_W).max(0.0);
            }
            cfg.version = CONFIG_VERSION;
            // 老配置只有单份 weather：启动时就并进地区列表，
            // 否则后台天气循环会因为没有地区而一份都不拉。
            normalize_weather(&mut cfg);
            if seed_music_dirs(&mut cfg, default_music_dir().as_deref()) {
                save(&cfg);
            }
            return cfg;
        }
        // 配置坏了不至于打不开：备份一份再重建
        let _ = std::fs::copy(&p, p.with_extension("json.bak"));
    }

    // v0.1（Electron 版）只做虚拟分组，没真正移动过文件，
    // 布局与尺寸规范也全变了，所以不做迁移，直接从默认布局开始。
    let mut cfg = Config::default_for(design_w, design_h);
    seed_music_dirs(&mut cfg, default_music_dir().as_deref());
    save(&cfg);
    cfg
}

/* ------------------------- 默认音乐目录 ------------------------- */

/// 用户目录下的 `Music`。不在就返回 `None`：那是用户自己的文件夹，
/// 没有也不该替他建一个空的 Music——只在它已经存在时拿来当默认曲库。
fn default_music_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").filter(|s| !s.is_empty())?;
    let music = PathBuf::from(home).join("Music");
    if music.is_dir() {
        Some(music)
    } else {
        None
    }
}

/// 首次运行铺默认目录：曲库 = `<用户目录>\Music`，歌词 = 它下面的 `Lrc`。
/// `Lrc` 在 `Music` 已经存在时补建（用户要求「没有就建」），`Music` 本身不建。
/// 只铺一次（`music_seeded`），之后用户删掉哪个都不会自动加回来。
/// 返回值表示配置是否被改动，调用方据此决定要不要立刻落盘。
fn seed_music_dirs(cfg: &mut Config, music: Option<&std::path::Path>) -> bool {
    if cfg.music_seeded {
        return false;
    }
    // Music 不存在：这次什么都不动，也不打标记——用户以后建了它，下次启动还能铺上
    let Some(music) = music else { return false };
    let mut changed = false;
    let music_s = music.to_string_lossy().to_string();
    if cfg.music_folders.is_empty() {
        cfg.music_folders.push(music_s.clone());
        changed = true;
    }
    if cfg.lyric_folders.is_empty() {
        // 目录在 Music 里面，父目录已经有了，create_dir_all 只会补这一层；
        // 建不出来（权限 / 只读盘）就干脆不加，免得索引每次扫一个不存在的路径
        let lrc = music.join("Lrc");
        if std::fs::create_dir_all(&lrc).is_ok() {
            let lrc_s = lrc.to_string_lossy().to_string();
            cfg.lyric_folders.push(lrc_s.clone());
            if cfg.lyric_save_dir.trim().is_empty() {
                cfg.lyric_save_dir = lrc_s;
            }
            changed = true;
        }
    }
    cfg.music_seeded = true;
    changed
}

pub fn save(cfg: &Config) {
    let dir = config_path();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(cfg) {
        // 先写临时文件再改名，避免掉电/崩溃留下半截 JSON
        let tmp = dir.join("config.json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join("config.json"));
        }
    }
}

/* ------------------------- 配置校验与归一化 ------------------------- */

fn clamp_num(v: f64, lo: f64, hi: f64, fallback: f64) -> f64 {
    if !v.is_finite() {
        return fallback;
    }
    v.clamp(lo, hi)
}

fn is_hex_color(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7 && b[0] == b'#' && b[1..].iter().all(|c| c.is_ascii_hexdigit())
}

/// 收纳根目录允许任意盘符的绝对路径，但不接受相对路径和 `..`：
/// 前者取决于进程 cwd（开机自启时是 system32），后者会跳出预期目录。
fn is_safe_root(p: &str) -> bool {
    let t = p.trim();
    if t.is_empty() {
        return true;
    }
    let path = std::path::Path::new(t);
    path.is_absolute()
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
}

/// 分组名会变成磁盘上的目录名，先洗一遍并去掉重名：
/// 两个分组同名就会写到同一个文件夹，之后改名/删除会互相打架。
fn normalize_groups(groups: &mut Vec<GroupCfg>) {
    let bad = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    let mut seen_ids: Vec<String> = Vec::new();
    let mut seen_names: Vec<String> = Vec::new();
    groups.retain_mut(|g| {
        let name: String = g
            .name
            .chars()
            .map(|c| if bad.contains(&c) { '_' } else { c })
            .collect();
        let name = name.trim().trim_end_matches('.').to_string();
        if name.is_empty() {
            return false;
        }
        let id = g.id.trim().to_string();
        if id.is_empty() || seen_ids.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
            return false;
        }
        let lower = name.to_lowercase();
        if seen_names.iter().any(|x| x.eq_ignore_ascii_case(&lower)) {
            return false;
        }
        seen_ids.push(id.clone());
        seen_names.push(lower);
        g.id = id;
        g.name = name;
        if !is_hex_color(&g.color) {
            let i = seen_ids.len() - 1;
            g.color = crate::consts::GROUP_COLORS[i % crate::consts::GROUP_COLORS.len()].to_string();
        }
        true
    });
}

/// 天气地区与组件绑定。
///
/// 老配置只有单份 `weather`，先并进列表；之后列表才是唯一事实来源，
/// `weather` 只做第一个地区的镜像，旧代码读它不会读错。
fn normalize_weather(cfg: &mut Config) {
    if cfg.weather_regions.is_empty() {
        let mut w = cfg.weather.clone();
        if w.city.trim().is_empty()
            || !(-90.0..=90.0).contains(&w.lat)
            || !(-180.0..=180.0).contains(&w.lon)
        {
            w = d_weather();
        }
        w.id = "r1".into();
        cfg.weather_regions.push(w);
    }

    let mut seen: Vec<String> = Vec::new();
    let mut next_id = 1usize;
    cfg.weather_regions.retain_mut(|r| {
        if !(-90.0..=90.0).contains(&r.lat) || !(-180.0..=180.0).contains(&r.lon) {
            return false;
        }
        r.city = r.city.trim().to_string();
        r.admin = r.admin.trim().to_string();
        if r.city.is_empty() {
            return false;
        }
        let mut id = r.id.trim().to_string();
        if id.is_empty() || seen.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
            loop {
                id = format!("r{next_id}");
                next_id += 1;
                if !seen.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
                    break;
                }
            }
        }
        r.id = id.clone();
        seen.push(id);
        true
    });
    if cfg.weather_regions.is_empty() {
        cfg.weather_regions.push(d_weather());
    }

    cfg.weather = cfg.weather_regions[0].clone();

    // 天气组件指向已删除的地区时回落到第一个地区：删地区不必再改组件配置
    let first = cfg.weather_regions[0].id.clone();
    let ids: Vec<String> = cfg.weather_regions.iter().map(|r| r.id.clone()).collect();
    for w in cfg.widgets.iter_mut() {
        if w.kind == "weather" && !ids.iter().any(|x| x == &w.weather_region) {
            w.weather_region = first.clone();
        }
    }
}

/// 把前端回传的整份配置按「不信任」处理：越界坐标夹回屏幕、非法枚举回退默认、
/// 多余的字段丢掉。宁可丢一个字段，也不要一个坏值反复落盘。
pub fn normalize(cfg: &mut Config, design_w: f64, design_h: f64) {
    let dw = if design_w.is_finite() && design_w > 0.0 { design_w } else { 1920.0 };
    let dh = if design_h.is_finite() && design_h > 0.0 { design_h } else { 1080.0 };

    cfg.version = CONFIG_VERSION;
    cfg.scale = if cfg.scale == 0.0 {
        0.0
    } else {
        clamp_num(cfg.scale, 1.0, 2.0, 1.0)
    };
    if !crate::consts::MATERIALS.contains(&cfg.material.as_str()) {
        cfg.material = d_material();
    }
    if !crate::consts::CORNERS.contains(&cfg.corners.as_str()) {
        cfg.corners = d_corners();
    }

    let mut seen = std::collections::HashSet::new();
    cfg.widgets
        .retain(|w| !w.id.trim().is_empty() && !w.kind.trim().is_empty() && seen.insert(w.id.clone()));
    for w in cfg.widgets.iter_mut() {
        let allowed = sizes_for(&w.kind);
        if !allowed.contains(&w.size.as_str()) {
            w.size = default_size(&w.kind).to_string();
        }
        // perf 是动态尺寸：宽度跟指标数走，不能被 dims(size) 拉回中号固定宽
        let (cw, ch) = if w.kind == "perf" {
            // 温度是主指标的开关，不是一列：先把老配置里的独立温度键拆掉再算列数
            normalize_perf_metrics(&mut w.metrics, &mut w.perf_temps);
            perf_dims(w.metrics.len())
        } else {
            dims(&w.size)
        };
        w.w = cw;
        w.h = ch;
        w.x = clamp_num(w.x, 0.0, (dw - cw).max(0.0), 0.0).round();
        w.y = clamp_num(w.y, 0.0, (dh - ch).max(0.0), 0.0).round();
        if !w.material.is_empty() && !crate::consts::MATERIALS.contains(&w.material.as_str()) {
            w.material = String::new();
        }
    }

    normalize_groups(&mut cfg.organizer.groups);
    {
        let ids: Vec<String> = cfg.organizer.groups.iter().map(|g| g.id.clone()).collect();
        cfg.organizer
            .folded
            .retain(|id| ids.iter().any(|x| x == id));
    }

    let o = &mut cfg.organizer;
    // 宽度固定为两张中号 + 一条缝，不再接受拖拽改宽度；高度始终由内容决定
    // （h 字段只为兼容老配置保留，统一归零），全部收起时不留多余空白。
    o.w = ORG_W;
    o.h = 0.0;
    o.x = clamp_num(o.x, 0.0, (dw - o.w).max(0.0), 0.0).round();
    // 自动高度按半屏预留位置估算：面板渲染后会再按实际内容高度与屏幕可视区收紧
    let oh = dh * 0.5;
    o.y = clamp_num(o.y, 0.0, (dh - oh).max(0.0), 0.0).round();
    // 收纳根：去掉首尾空白 → 不接受相对路径/`..` → 已存在但不是目录（盘符被拔掉、
    // 或被改成同名文件）就退回默认桌面，避免每次启动都对着一个死路径建目录失败
    let root = o.root.trim().to_string();
    o.root = if root.is_empty() || !is_safe_root(&root) {
        String::new()
    } else {
        let p = std::path::Path::new(&root);
        if p.exists() && !p.is_dir() {
            String::new()
        } else {
            root
        }
    };

    normalize_weather(cfg);

    // 备忘录键跟着组件走：组件删了正文也不该一直躺在配置里
    let ids: Vec<String> = cfg.widgets.iter().map(|w| w.id.clone()).collect();
    cfg.notes.retain(|id, _| ids.iter().any(|x| x == id));

    // 常用项只能来自白名单，最多 10 个；后端命令值允许改它，这里兜住脏配置
    crate::launcher::normalize_favorites(&mut cfg.launcher_favorites);

    // 音乐绑定是个外部标识（AUMID / 路径），没有白名单可查——只做长度和空白兜底。
    // 指向的播放器不在了也不用清空：后端匹配不到会自动落回「自动」，
    // 用户下次打开那个播放器还能接上。
    cfg.music_source = cfg.music_source.trim().chars().take(260).collect();
    normalize_color(&mut cfg.lyric_now);
    normalize_color(&mut cfg.lyric_side);

    // 手动选过的歌词：键和值都来自外部配置/命令，只留非空且有长度上限的条目。
    // BTreeMap 没有插入顺序，超限就按 key 顺序丢，保证数量有界即可。
    let picks = std::mem::take(&mut cfg.lyric_picks);
    for (mut key, mut id) in picks {
        key = key.trim().chars().take(200).collect();
        id = id.trim().chars().take(120).collect();
        if !key.is_empty() && !id.is_empty() {
            cfg.lyric_picks.insert(key, id);
        }
    }
    while cfg.lyric_picks.len() > 64 {
        let Some(key) = cfg.lyric_picks.keys().next().cloned() else {
            break;
        };
        cfg.lyric_picks.remove(&key);
    }

    // 播放模式只认两个值，其余（含老配置缺字段）一律落回自动接管。
    // 没编进本地播放器的版本里，「local」也没有意义，直接按自动接管存。
    cfg.music_mode = match cfg.music_mode.trim().to_ascii_lowercase().as_str() {
        #[cfg(feature = "local-player")]
        "local" => "local".into(),
        _ => "smtc".into(),
    };

    // 音乐文件夹：去空白、去重、只留绝对存在的目录——曲库扫描每次启动都跑，
    // 留着已删除的路径只会白扫一遍。上限 32 个，防止脏配置把曲库撑爆。
    prune_dirs(&mut cfg.music_folders, 32);

    // 播放顺序：只认顺序 / 随机，其余落回顺序
    cfg.music_order = match cfg.music_order.trim().to_ascii_lowercase().as_str() {
        "shuffle" => "shuffle".into(),
        _ => d_music_order(),
    };

    // 上次播到的那首：只是个定位线索，截长度即可；文件不在了由播放线程自己忽略。
    cfg.music_last_path = cfg.music_last_path.trim().chars().take(520).collect();

    // 歌词目录：同上，上限 16 个（歌词查找是每次换歌的线性匹配，不宜太多）
    prune_dirs(&mut cfg.lyric_folders, 16);
    // 默认保存目录必须是上面列表里的一个；列表空了就一并清空。
    // 用户只是把它从列表里移掉时，退到第一个目录，别让「保存」按钮直接失效。
    cfg.lyric_save_dir = cfg.lyric_save_dir.trim().chars().take(512).collect();
    if !cfg.lyric_folders.iter().any(|f| f == &cfg.lyric_save_dir) {
        cfg.lyric_save_dir = cfg.lyric_folders.first().cloned().unwrap_or_default();
    }

    // 音量是非负数，越界钳到 0..1。
    if !cfg.music_volume.is_finite() {
        cfg.music_volume = d_music_volume();
    }
    cfg.music_volume = cfg.music_volume.clamp(0.0, 1.0);
}

/// 目录列表归一化：去空白、去重、只留当前仍存在的目录，并截断到上限。
fn prune_dirs(list: &mut Vec<String>, max: usize) {
    let raw = std::mem::take(list);
    let mut seen = std::collections::BTreeSet::new();
    for item in raw {
        let p = item.trim().chars().take(512).collect::<String>();
        if p.is_empty() {
            continue;
        }
        if !std::path::Path::new(&p).is_dir() || !seen.insert(p.clone()) {
            continue;
        }
        list.push(p);
        if list.len() >= max {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Config {
        Config::default_for(1920.0, 1080.0)
    }

    #[test]
    fn normalize_clamps_widgets_into_screen() {
        let mut c = sample();
        c.widgets[0].x = 99_999.0;
        c.widgets[0].y = -50.0;
        c.widgets[0].size = "huge".into();
        normalize(&mut c, 1920.0, 1080.0);
        let w = &c.widgets[0];
        assert!(sizes_for(&w.kind).contains(&w.size.as_str()));
        assert!(w.x >= 0.0 && w.x + w.w <= 1920.0);
        assert!(w.y >= 0.0);
        assert_eq!((w.w, w.h), dims(&w.size));
    }

    #[test]
    fn normalize_keeps_perf_width_in_sync_with_metrics() {
        let mut c = sample();
        c.widgets.push(WidgetCfg {
            id: "perf-1".into(),
            kind: "perf".into(),
            x: 20.0,
            y: 24.0,
            size: "m".into(),
            w: 210.0,
            h: 102.0,
            material: String::new(),
            metrics: vec!["cpu".into(), "mem".into(), "fps".into()],
            perf_temps: Vec::new(),
            weather_region: String::new(),
            visible: true,
        });
        normalize(&mut c, 1920.0, 1080.0);
        let w = c.widgets.last().unwrap();
        assert_eq!((w.w, w.h), perf_dims(3));
        // 3 个指标 + 一列固定时间 = 4 格，两格一列 → 两列小尺寸组件
        assert_eq!(w.w, 2.0 * S + GRID, "两列小组件中间留一条最小缝隙");
        assert_eq!(w.h, S, "整卡高度就是小尺寸组件的高度");
        assert_eq!(PERF_ROW_H, (S - GRID) / 2.0, "单格高 =（小组件高 - 缝）/ 2");
    }

    #[test]
    fn perf_dims_packs_two_cells_per_small_component() {
        // 时间格恒在；每格 (102 - 6) / 2 = 48 高，两格叠成一个 102 高的小组件
        assert_eq!(PERF_CELL, S);
        assert_eq!(PERF_ROW_H, 48.0);
        for (metrics, cols) in [(0, 1), (1, 1), (2, 2), (3, 2), (4, 3), (5, 3)] {
            let (w, h) = perf_dims(metrics);
            let expected = cols as f64 * S + (cols as f64 - 1.0) * GRID;
            assert_eq!(w, expected, "{metrics} 个指标应排成 {cols} 列");
            assert_eq!(h, S, "卡片高度始终是一个小尺寸组件的高度");
        }
        assert_eq!(perf_dims(99), perf_dims(12), "指标数封顶 12");
    }

    #[test]
    fn music_widget_uses_small_and_medium_sizes() {
        assert_eq!(sizes_for("music"), &["s", "m"]);
        let mut c = sample();
        c.widgets.push(WidgetCfg {
            id: "music-1".into(),
            kind: "music".into(),
            x: 186.0,
            y: 600.0,
            size: "s".into(),
            // 老版本写死 642×102，升级后按当前档位重算
            w: 642.0,
            h: 102.0,
            material: String::new(),
            metrics: Vec::new(),
            perf_temps: Vec::new(),
            weather_region: String::new(),
            visible: true,
        });
        normalize(&mut c, 1920.0, 1080.0);
        let w = c.widgets.last().unwrap();
        assert_eq!((w.w, w.h), dims("s"), "小号 102×102");
        assert_eq!(w.size, "s");

        c.widgets.last_mut().unwrap().size = "m".into();
        c.widgets.last_mut().unwrap().w = 642.0;
        normalize(&mut c, 1920.0, 1080.0);
        let w = c.widgets.last().unwrap();
        assert_eq!((w.w, w.h), dims("m"), "中号 210×102");
        assert_eq!(w.size, "m");
    }

    #[test]
    fn lyric_colors_only_accept_hex_or_empty() {
        let mut c = sample();
        c.lyric_now = " #FF00AA ".into();
        c.lyric_side = "rgb(1,2,3)".into();
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.lyric_now, "#ff00aa");
        assert_eq!(c.lyric_side, "", "非法配色清空，回落到材质自带颜色");
    }

    #[test]
    fn lyric_picks_keep_only_valid_song_and_candidate_ids() {
        let mut c = sample();
        c.lyric_picks.insert(" 晴天|周杰伦 ".into(), " netease:123 ".into());
        c.lyric_picks.insert("晴天|周杰伦".into(), "".into());
        c.lyric_picks.insert("".into(), "qq:abc".into());
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.lyric_picks.len(), 1);
        assert_eq!(
            c.lyric_picks.get("晴天|周杰伦").map(String::as_str),
            Some("netease:123")
        );
    }

    #[test]
    fn music_mode_falls_back_to_smtc_for_unknown_values() {
        let mut c = sample();
        #[cfg(feature = "local-player")]
        {
            c.music_mode = " LOCAL ".into();
            normalize(&mut c, 1920.0, 1080.0);
            assert_eq!(c.music_mode, "local");
        }

        c.music_mode = "开个播放器".into();
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.music_mode, "smtc", "不认识的值一律回自动接管");
    }

    #[test]
    fn music_folders_drop_missing_dirs_and_duplicates() {
        let mut c = sample();
        // 拿配置目录自己当存在的目录，避免依赖跑测试时的外部路径
        let dir = std::env::temp_dir();
        let existing = dir.to_string_lossy().to_string();
        c.music_folders = vec![
            existing.clone(),
            format!(" {existing} "),
            String::new(),
            dir.join("fy-不存在的目录-zzz").to_string_lossy().to_string(),
        ];
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.music_folders, vec![existing], "只留存在且去重后的绝对目录");
    }

    #[test]
    fn music_volume_is_clamped_to_unit_range() {
        let mut c = sample();
        c.music_volume = 3.5;
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.music_volume, 1.0);

        c.music_volume = f64::NAN;
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.music_volume, 0.8, "非有限值回默认");
    }

    #[test]
    fn music_order_falls_back_to_sequential() {
        let mut c = sample();
        c.music_order = " Shuffle ".into();
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.music_order, "shuffle");

        c.music_order = "random".into();
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.music_order, "order", "不认识的值回顺序播放");
    }

    /// 默认保存目录必须落在已添加的歌词目录里：目录被移掉就退到第一个，
    /// 一个都没有就留空（卡片上的「保存歌词」据此提示先加目录）。
    #[test]
    fn lyric_save_dir_stays_inside_lyric_folders() {
        let dir = std::env::temp_dir();
        let a = dir.join("fy-lrc-a");
        let b = dir.join("fy-lrc-b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let a = a.to_string_lossy().to_string();
        let b = b.to_string_lossy().to_string();

        let mut c = sample();
        c.lyric_folders = vec![a.clone(), b.clone(), a.clone()];
        c.lyric_save_dir = b.clone();
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.lyric_folders, vec![a.clone(), b.clone()], "去重后仍保留两个");
        assert_eq!(c.lyric_save_dir, b, "指定的默认目录保留");

        // 默认目录被移出列表 → 退回第一个
        c.lyric_folders.retain(|f| f != &b);
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.lyric_save_dir, a);

        // 一个目录都不剩 → 清空
        c.lyric_folders.clear();
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.lyric_save_dir, "");
    }

    #[test]
    fn seed_music_dirs_skips_missing_music_folder() {
        let mut c = sample();
        assert!(!seed_music_dirs(&mut c, None));
        assert!(c.music_folders.is_empty(), "Music 不在时不拿它当默认曲库");
        assert!(c.lyric_folders.is_empty(), "更不该替用户建目录");
        assert!(!c.music_seeded, "也不打标记——用户以后建了 Music 还能铺上");
    }

    #[test]
    fn seed_music_dirs_adds_music_and_lrc_only_once() {
        let root = std::env::temp_dir().join("fy-seed-music");
        let music = root.join("Music");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&music).unwrap();

        let mut c = sample();
        assert!(seed_music_dirs(&mut c, Some(&music)));
        assert_eq!(c.music_folders, vec![music.to_string_lossy().to_string()]);
        let lrc = music.join("Lrc");
        assert!(lrc.is_dir(), "Music 在的时候顺手把 Lrc 建出来");
        assert_eq!(c.lyric_folders, vec![lrc.to_string_lossy().to_string()]);
        assert_eq!(c.lyric_save_dir, lrc.to_string_lossy(), "默认保存目录就是它");

        // 用户删干净之后不再自动加回来
        c.music_folders.clear();
        c.lyric_folders.clear();
        c.lyric_save_dir.clear();
        assert!(!seed_music_dirs(&mut c, Some(&music)));
        assert!(c.music_folders.is_empty());
        assert!(c.lyric_folders.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_temp_metrics_fold_into_their_parent() {
        let mut c = sample();
        c.widgets.push(WidgetCfg {
            id: "perf-old".into(),
            kind: "perf".into(),
            x: 0.0,
            y: 0.0,
            size: "m".into(),
            w: 0.0,
            h: 0.0,
            material: String::new(),
            metrics: vec![
                "cpuTemp".into(),
                "cpu".into(),
                "memTemp".into(),
                "gpu".into(),
            ],
            perf_temps: Vec::new(),
            weather_region: String::new(),
            visible: true,
        });
        normalize(&mut c, 1920.0, 1080.0);
        let w = c.widgets.last().unwrap();
        // cpuTemp 不是独立一列：折成 CPU 列 + 该列的温度开关；memTemp 没有传感器，直接丢
        assert_eq!(w.metrics, vec!["cpu".to_string(), "gpu".to_string()]);
        assert_eq!(w.perf_temps, vec!["cpu".to_string()]);
        assert_eq!(w.w, 2.0 * S + GRID, "两列指标 + 时间共 3 格，拼成两列小组件");
    }

    #[test]
    fn temp_switch_without_its_metric_is_dropped() {
        let mut metrics = vec!["cpu".to_string()];
        let mut temps = vec!["cpu".to_string(), "disk".to_string()];
        normalize_perf_metrics(&mut metrics, &mut temps);
        assert_eq!(temps, vec!["cpu".to_string()], "主指标没选，温度开关跟着作废");
    }

    #[test]
    fn hidden_perf_widget_keeps_metrics_and_position_roundtrip() {
        let mut c = sample();
        let (pw, ph) = perf_dims(2);
        c.widgets.push(WidgetCfg {
            id: "perf-hidden".into(),
            kind: "perf".into(),
            x: 312.0,
            y: 96.0,
            size: "m".into(),
            w: pw,
            h: ph,
            material: String::new(),
            metrics: vec!["cpu".into(), "down".into()],
            perf_temps: Vec::new(),
            weather_region: String::new(),
            visible: false,
        });
        // 模拟写盘 → 应用/电脑重启后重新读盘
        let json = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        let w = back.widgets.iter().find(|w| w.id == "perf-hidden").unwrap();
        assert!(!w.visible, "关掉桌面展示不能把卡片从配置里删掉");
        assert_eq!(w.metrics, vec!["cpu".to_string(), "down".to_string()]);
        assert_eq!((w.x, w.y), (312.0, 96.0));

        // 老配置没有 visible 字段时按显示处理，升级不会把卡片藏掉
        let old = json.replace(",\"visible\":false", "");
        let back2: Config = serde_json::from_str(&old).unwrap();
        let w2 = back2.widgets.iter().find(|w| w.id == "perf-hidden").unwrap();
        assert!(w2.visible);
    }

    #[test]
    fn normalize_rejects_bad_root_and_material() {
        let mut c = sample();
        c.organizer.root = r"..\..\Windows".into();
        c.material = "rainbow".into();
        normalize(&mut c, 1920.0, 1080.0);
        assert!(c.organizer.root.is_empty());
        assert_eq!(c.material, "glass");
    }

    #[test]
    fn normalize_drops_duplicate_groups() {
        let mut c = sample();
        c.organizer.groups.push(GroupCfg {
            id: c.organizer.groups[0].id.clone(),
            name: "  开发工具  ".into(),
            color: "nope".into(),
        });
        normalize(&mut c, 1920.0, 1080.0);
        let names: Vec<&str> = c.organizer.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names.len(), 5, "重复 id / 名字的分组应该被丢掉");
    }

    #[test]
    fn normalize_drops_notes_of_removed_widgets() {
        let mut c = sample();
        let alive = c.widgets[0].id.clone();
        c.notes.insert(alive.clone(), "留着".into());
        c.notes.insert("ghost-1".into(), "该删".into());
        normalize(&mut c, 1920.0, 1080.0);
        assert!(c.notes.contains_key(&alive));
        assert!(!c.notes.contains_key("ghost-1"));
    }

    #[test]
    fn normalize_keeps_valid_weather() {
        let mut c = sample();
        c.weather.lat = 200.0;
        normalize(&mut c, 1920.0, 1080.0);
        assert!(c.weather.lat.abs() <= 90.0);
        assert!(c.weather.lon.abs() <= 180.0);
    }

    #[test]
    fn normalize_migrates_single_weather_into_regions() {
        let mut c = sample();
        c.weather_regions.clear();
        c.weather = WeatherCfg {
            id: String::new(),
            lat: 30.2617,
            lon: 120.1257,
            city: "西湖区".into(),
            admin: "浙江省 · 杭州市".into(),
        };
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.weather_regions.len(), 1);
        assert_eq!(c.weather_regions[0].id, "r1");
        assert_eq!(c.weather_regions[0].city, "西湖区");
        assert_eq!(c.widgets[0].weather_region, "r1", "老组件的空绑定应补成第一个地区");
    }

    #[test]
    fn normalize_falls_back_when_widget_region_deleted() {
        let mut c = sample();
        c.weather_regions.push(WeatherCfg {
            id: "r2".into(),
            lat: 22.5,
            lon: 114.0,
            city: "南山区".into(),
            admin: "广东省 · 深圳市".into(),
        });
        c.widgets[0].weather_region = "gone".into();
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.weather_regions.len(), 2);
        assert_eq!(c.widgets[0].weather_region, "r1");
        assert_eq!(c.weather.city, "上海", "weather 始终镜像第一个地区");
    }

    #[test]
    fn normalize_drops_bad_weather_regions_and_reassigns_ids() {
        let mut c = sample();
        c.weather_regions.push(WeatherCfg {
            id: "r2".into(),
            lat: 999.0,
            lon: 0.0,
            city: "越界".into(),
            admin: String::new(),
        });
        c.weather_regions.push(WeatherCfg {
            id: "r1".into(),
            lat: 20.0,
            lon: 110.0,
            city: "海口".into(),
            admin: String::new(),
        });
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.weather_regions.len(), 2, "越界地区应被丢掉");
        assert!(c.weather_regions.iter().all(|r| r.lat.abs() <= 90.0));
        assert_eq!(c.weather_regions[1].id, "r2", "重复 id 应换成没被占用的号");
        assert_eq!(c.weather_regions[1].city, "海口");
    }

    #[test]
    fn normalize_launcher_favorites_filters_and_caps() {
        let mut c = sample();
        c.launcher_favorites = vec![
            "settings".into(),
            "settings".into(),
            "calc".into(),
            "cmd.exe /c del".into(),
            "display".into(),
        ];
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.launcher_favorites, vec!["settings", "calc", "display"]);

        c.launcher_favorites = vec!["__bad__".into()];
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.launcher_favorites.len(), 10, "全非法时退回默认 10 项");
    }

    #[test]
    fn launcher_only_allows_medium_size() {
        assert_eq!(sizes_for("launcher"), &["m"]);
        assert_eq!(dims("m"), (210.0, 102.0));
    }

    #[test]
    fn organizer_width_is_two_medium_plus_gap() {
        assert_eq!(ORG_W, 2.0 * MW + GRID);
        assert_eq!((S, MW, GRID, ORG_W), (102.0, 210.0, 6.0, 426.0));
        assert_eq!(sample().organizer.w, ORG_W, "默认宽度就该是两张中号 + 一条缝");
    }

    #[test]
    fn normalize_forces_organizer_width_and_auto_height() {
        let mut c = sample();
        c.organizer.w = 999.0;
        c.organizer.h = 500.0;
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.organizer.w, ORG_W, "宽度固定不可修改");
        assert_eq!(c.organizer.h, 0.0, "高度改为随内容自适应");
        assert!(c.organizer.x + c.organizer.w <= 1920.0);

        c.organizer.w = 320.0;
        normalize(&mut c, 1920.0, 1080.0);
        assert_eq!(c.organizer.w, ORG_W, "收窄同样会被拉回固定宽度");
    }
}
