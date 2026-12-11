//! 暴露给前端的命令。命名统一 `域:动作`。

use crate::config::{Config, WeatherCfg};
use crate::consts::{CORNERS, MATERIALS};
use crate::desktop::{self, glass, icons, DesktopView};
use crate::state::{AppState, DlgPending, HubPending};
use crate::weather::{self, Weather};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Serialize)]
pub struct Boot {
    pub config: Config,
    pub design: (f64, f64),
    pub scale: f64,
    pub version: String,
    pub root: String,
    pub autostart: bool,
    /// 分组配色由后端下发。以前前端 organizer.js 和 commands.rs 各写一份，
    /// 加一个颜色就得改两处，迟早漂移。
    pub palette: Vec<String>,
    /// 系统入口清单：卡片和控制中心共用，避免两边各写一份命令表
    pub launcher_entries: Vec<crate::launcher::LauncherEntry>,
    /// 本次是否自检截图模式（截图时要等数据齐了再拍）
    pub shot: bool,
    /// 调试：启动后自动打开某个弹层（FY_UI=place|group），配合截图核对用
    pub uitest: String,
}

#[tauri::command]
pub fn boot(state: State<'_, AppState>) -> Boot {
    let t0 = std::time::Instant::now();
    let cfg = state.config();
    let design = *crate::state::lock(&state.design);
    let scale = *crate::state::lock(&state.scale);

    let autostart = crate::autostart::is_enabled();

    let out = Boot {
        root: desktop::root_dir(&cfg).to_string_lossy().to_string(),
        config: cfg,
        design,
        scale,
        version: env!("CARGO_PKG_VERSION").into(),
        autostart,
        palette: crate::consts::GROUP_COLORS.iter().map(|c| c.to_string()).collect(),
        launcher_entries: crate::launcher::entries(),
        shot: std::env::var("FY_SHOT").is_ok(),
        uitest: std::env::var("FY_UI").unwrap_or_default(),
    };

    // 「首屏慢」与「渲染层根本没跑」在日志里长得一样（都只有看门狗那一行）。
    // 这行是分界线：出现了说明页面已经跑起来、IPC 也通了，只是数据给得慢；
    // 一直不出现，问题就在 WebView2 / 模块加载那一层。
    let ms = crate::BORN.get().map(|t| t.elapsed().as_millis()).unwrap_or(0);
    eprintln!("[ui] boot 应答 +{ms}ms（本命令 {}ms）", t0.elapsed().as_millis());
    out
}

/* ---------------------------- 控制中心（hub） ----------------------------
   控制中心是独立的普通窗口（label = hub）：托盘左键呼出，桌面上的卡片、
   收纳面板完全不受影响。它不直接改配置的布局部分——把「加组件 / 换尺寸 /
   换材质 / 换缩放」当意图发给 main，由桌面窗口用自己那套空位、吸附、热区
   逻辑执行，避免两份布局算法各自漂移。 */

#[derive(Serialize)]
pub struct HubBoot {
    pub config: Config,
    pub version: String,
    pub root: String,
    pub autostart: bool,
    pub palette: Vec<String>,
    pub launcher_entries: Vec<crate::launcher::LauncherEntry>,
    /// 窗口还没加载完时攒下的「打开哪一页 / 弹哪个框」
    pub pending: Option<serde_json::Value>,
}

#[tauri::command]
pub fn hub_boot(state: State<'_, AppState>, pending: State<'_, HubPending>) -> HubBoot {
    let cfg = state.config();
    let pending = pending.0.lock().ok().and_then(|mut g| g.take());
    HubBoot {
        root: desktop::root_dir(&cfg).to_string_lossy().to_string(),
        autostart: crate::autostart::is_enabled(),
        palette: crate::consts::GROUP_COLORS.iter().map(|c| c.to_string()).collect(),
        launcher_entries: crate::launcher::entries(),
        version: env!("CARGO_PKG_VERSION").into(),
        config: cfg,
        pending,
    }
}

/// 显示并聚焦控制中心。托盘点击带来前台权限，set_focus 通常能生效。
///
/// 窗口在 tauri.conf.json 里声明，启动时以 visible:false 建好：
/// 运行时再建第二套 WebView2 会拿到一个不绘制内容的空白窗口（这台机器上实测），
/// 而两套窗口的 additionalBrowserArgs 不一致又会直接创建失败。
pub fn show_hub(app: &AppHandle) {
    show_label(app, "hub");
}

/// 显示并聚焦一扇侧窗。
///
/// 绕开 tao 的 show()：tao 0.37.2 的 `to_window_styles()` 对所有非 CHILD 窗口都
/// 无条件写回 `WS_CAPTION`（window_state.rs:241），`decorations:false` 只摘掉了
/// `WS_THICKFRAME`。而 `set_visible()` 会在 `ShowWindow` 之前把整份样式重写一遍，
/// 标题栏样式来回跳只会让 DWM 反复重算、闪烁。这里统一用 Win32 显示/激活，
/// 并挪到窗口所属的主线程上（托盘回调已在主线程，二次启动信号和 IPC 则不是）。
///
/// 注意：这并不能消掉 DWM 在创建窗口时画死的那条浅蓝系统标题栏（截图实测，
/// 显示前样式已是 WS_POPUP 仍然在）。侧窗要么让内容盖住它，要么像主窗口那样
/// 把它挪出屏幕；不能靠改样式 or DWM  attributes 解决。
fn show_label(app: &AppHandle, label: &'static str) {
    eprintln!("[window] 显示 {label}");
    #[cfg(windows)]
    {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Some(w) = handle.get_webview_window(label) else {
                return;
            };
            let hwnd = hwnd_of(&w);
            crate::window::strip_caption(hwnd);
            crate::window::show_and_activate(hwnd);
            // tao 的 set_focus 只做前台激活、不碰样式；WebView 子窗口的焦点还要它给。
            let _ = w.set_focus();
        });
    }
    #[cfg(not(windows))]
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// 打开控制中心；桌面卡片点出来的那三个框走独立弹窗窗口，控制中心全程不出现。
///
/// 事件用于「窗口已加载」的常规路径，pending 用于「窗口还没加载完」的冷启动。
#[tauri::command]
pub fn open_hub(
    app: AppHandle,
    pending: State<'_, HubPending>,
    dlg_pending: State<'_, DlgPending>,
    view: Option<String>,
    dialog: Option<serde_json::Value>,
) {
    let compact = dialog
        .as_ref()
        .and_then(|d| d.get("compact"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if compact {
        // 事件和 pending 兜底可能送到同一份意图，前端按 seq 丢弃重复的那份。
        static DLG_INTENT_SEQ: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let seq = DLG_INTENT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let intent = serde_json::json!({ "seq": seq, "dialog": dialog });
        if let Ok(mut g) = dlg_pending.0.lock() {
            *g = Some(intent.clone());
        }
        eprintln!("[dlg] 转发意图 {}", intent);
        let _ = app.emit_to("dlg", "dlg:intent", &intent);
        return;
    }
    let intent = serde_json::json!({ "view": view, "dialog": dialog });
    if let Ok(mut g) = pending.0.lock() {
        *g = Some(intent.clone());
    }
    open_hub_intent(&app, intent);
}

/// 命令与调试入口共用：先攒 pending（给还没加载完的页面），再广播并显示。
pub fn open_hub_intent(app: &AppHandle, intent: serde_json::Value) {
    if let Some(p) = app.try_state::<HubPending>() {
        if let Ok(mut g) = p.0.lock() {
            *g = Some(intent.clone());
        }
    }
    let _ = app.emit("hub:intent", &intent);
    show_hub(app);
}

/* ------------------------- 独立弹窗窗口（dlg） -------------------------
 * 桌面上的天气地区 / 新建分组 / 重命名分组用的小窗口。
 * 不复用控制中心、不裁剪窗口形状：窗口尺寸就是弹窗卡片本身，卡片不透明地铺满，
 * DWM 那条约 30px 的系统标题栏被卡片盖在下面；卡片四角按全局圆角预设绘制，
 * 角上透出来的是与屏幕对齐的桌面底图（页面自己贴），所以直角 / 圆角 / 超椭圆
 * 五种预设都按 CSS 走，不依赖任何 Win32 区域裁剪。
 */

/// 独立弹窗的启动数据。配置里带着圆角预设与分组 / 天气，页面据此画表单。
#[derive(Serialize)]
pub struct DlgBoot {
    pub config: Config,
    pub version: String,
    pub pending: Option<serde_json::Value>,
}

#[tauri::command]
pub fn dlg_boot(state: State<'_, AppState>, pending: State<'_, DlgPending>) -> DlgBoot {
    let cfg = state.config();
    let pending = pending.0.lock().ok().and_then(|mut g| g.take());
    eprintln!("[dlg] boot pending={}", pending.is_some());
    DlgBoot {
        config: cfg,
        version: env!("CARGO_PKG_VERSION").into(),
        pending,
    }
}

/// 当前配置。弹窗每次打开都重新取一次，圆角 / 材质跟着控制中心即时生效。
#[tauri::command]
pub fn dlg_config(state: State<'_, AppState>) -> Config {
    state.config()
}

/// 页面量好卡片尺寸后把窗口挪到位并显示。CSS 逻辑像素，由页面算居中。
///
/// 定位 + 显示合成一次主线程任务：少一次 IPC 往返，弹窗出来得更跟手。
#[tauri::command]
pub fn dlg_fit(app: AppHandle, w: f64, h: f64, x: f64, y: f64) -> Result<(), String> {
    if ![w, h, x, y].iter().all(|v| v.is_finite()) {
        return Err("弹窗坐标或尺寸不是有限数".into());
    }
    eprintln!("[dlg] 定位 {w:.0}x{h:.0} @ ({x:.0},{y:.0})");
    #[cfg(windows)]
    {
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let Some(win) = handle.get_webview_window("dlg") else {
                return;
            };
            use tauri::{LogicalPosition, LogicalSize};
            let _ = win.set_size(LogicalSize::new(w.max(80.0), h.max(80.0)));
            let _ = win.set_position(LogicalPosition::new(x, y));
            let hwnd = hwnd_of(&win);
            crate::window::strip_caption(hwnd);
            crate::window::show_and_activate(hwnd);
            let _ = win.set_focus();
        })
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    if let Some(win) = app.get_webview_window("dlg") {
        let _ = win.set_size(tauri::LogicalSize::new(w.max(80.0), h.max(80.0)));
        let _ = win.set_position(tauri::LogicalPosition::new(x, y));
        let _ = win.show();
        let _ = win.set_focus();
    }
    Ok(())
}

#[tauri::command]
pub fn dlg_hide(app: AppHandle) {
    if let Some(w) = app.get_webview_window("dlg") {
        #[cfg(windows)]
        crate::window::hide_window(hwnd_of(&w));
        #[cfg(not(windows))]
        let _ = w.hide();
    }
}


/// 控制中心的日志出口。WebView2 的 console 不会进终端，自检时靠它确认脚本跑到哪一步。
#[tauri::command]
pub fn hub_log(msg: String) {
    eprintln!("[hub:js] {msg}");
}

#[tauri::command]
pub fn hide_hub(app: AppHandle) {
    if let Some(w) = app.get_webview_window("hub") {
        // 和托盘菜单一样用 Win32 藏：tao 的 hide() 会顺手把整份样式重写一遍
        // （`WS_CAPTION` 回填 + SWP_FRAMECHANGED），下次显示又得重新摘，见 window::show_and_activate。
        #[cfg(windows)]
        crate::window::hide_window(hwnd_of(&w));
        #[cfg(not(windows))]
        let _ = w.hide();
    }
}

/// 控制中心标题栏上的最小化按钮。
///
/// 不走 `appWindow.minimize()`：tao 的 `set_minimized` 同样会重写样式（`WS_CAPTION`
/// 回填），而且它把 MINIMIZED 标志记在内部状态里，之后 `SW_RESTORE` 还原时那套
/// 标志和真实状态就对不上了。这里只做 `ShowWindow(SW_MINIMIZE)`。
#[tauri::command]
pub fn hub_minimize(app: AppHandle) {
    if let Some(w) = app.get_webview_window("hub") {
        #[cfg(windows)]
        crate::window::minimize_window(hwnd_of(&w));
        #[cfg(not(windows))]
        let _ = w.minimize();
    }
}

/// 托盘左键：显示 / 收起。
///
/// Windows 下双击托盘会连发两次 Click——第一次收起、第二次又打开，
/// 用户看到的是闪一下。350ms 内的第二次点击只当作「确保显示」。
pub fn toggle_hub(app: &AppHandle) {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    static LAST: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

    let now = Instant::now();
    let double = {
        let m = LAST.get_or_init(|| Mutex::new(None));
        let mut g = crate::state::lock(m);
        let d = g
            .map(|t| now.duration_since(t) < Duration::from_millis(350))
            .unwrap_or(false);
        *g = Some(now);
        d
    };
    if double {
        show_hub(app);
        return;
    }
    if let Some(w) = app.get_webview_window("hub") {
        // 可见性 / 前台都以 Win32 为准：窗口是用 ShowWindow 显示的，tao 内部标志一直是「不可见」
        let hwnd = hwnd_of(&w);
        if crate::window::is_visible(hwnd) && crate::window::is_foreground(hwnd) {
            hide_hub(app.clone());
        } else {
            show_hub(app);
        }
    } else {
        show_hub(app);
    }
}

/// 控制中心发来的操作。转发给桌面窗口执行（见上面注释）。
#[tauri::command]
pub fn hub_action(app: AppHandle, action: serde_json::Value) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.emit("hub:action", action);
    }
}

/// 把后端当前配置推给所有窗口。控制中心靠它刷新列表与选中态，
/// 桌面窗口靠它同步「开机自启 / 自动更新 / 天气地区 / 分组」这些后端改过的字段。
pub(crate) fn broadcast_config(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        let _ = app.emit("config:changed", state.config());
    }
}

/// 渲染层就绪次数。进程内累加，用来区分「就绪一次」和「页面被重建了 N 次」。
/// WebView2 在渲染进程被回收后会自动重新加载页面，前端看不出原因，
/// 只有把计数和导航类型打出来才能判断是重载还是崩溃恢复。
static READY_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 第一次渲染完成后才显示窗口，避免白底闪一下
#[tauri::command]
pub fn ui_ready(app: AppHandle, nav: Option<String>, boots: Option<u32>) {
    // 回归测试用：故意不显示，验证后端看门狗能把窗口捞回来
    if std::env::var("FY_NO_UI_READY").is_ok() {
        eprintln!("[ui] FY_NO_UI_READY：跳过显示");
        return;
    }
    if let Some(win) = app.get_webview_window("main") {
        let hwnd = hwnd_of(&win);
        crate::UI_READY.store(true, std::sync::atomic::Ordering::SeqCst);
        crate::window::show_no_activate(hwnd);
        let ms = crate::BORN.get().map(|t| t.elapsed().as_millis()).unwrap_or(0);
        let n = READY_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        eprintln!(
            "[ui] ready #{n} +{ms}ms nav={} boots={} hwnd={hwnd:#x} pos={:?} size={:?} visible={}",
            nav.as_deref().unwrap_or("?"),
            boots.map(|b| b.to_string()).unwrap_or_else(|| "?".into()),
            win.outer_position().ok(),
            win.inner_size().ok(),
            crate::window::is_visible(hwnd)
        );
    }
}

/// 整份回传被判过期时，把这些**只由后端命令写**的字段以后端为准。
///
/// 桌面窗口手里拿的是它上次同步时的快照：控制中心加完音乐文件夹、切成内置播放器、
/// 改过歌词配色之后，桌面那份还是旧值。直接采纳会把这些改动静默抹掉
/// （曲库被清空、播放模式跳回系统播放器）。以后新增这类字段时记得同步加进来。
fn keep_backend_owned(target: &mut Config, cur: &Config) {
    // 控制中心「收纳文件夹」页与天气地区页只调命令，不整份回传
    target.organizer.groups = cur.organizer.groups.clone();
    target.weather = cur.weather.clone();
    target.weather_regions = cur.weather_regions.clone();
    target.launcher_favorites = cur.launcher_favorites.clone();
    // 音乐：绑定、来源、曲库文件夹、音量、顺序、上次播到的那首、歌词目录与配色
    // 都只有控制中心（或播放线程自己）会改，桌面那份回传的旧值一律不要
    target.music_source = cur.music_source.clone();
    target.music_mode = cur.music_mode.clone();
    target.music_folders = cur.music_folders.clone();
    target.music_volume = cur.music_volume;
    target.music_order = cur.music_order.clone();
    target.music_last_path = cur.music_last_path.clone();
    target.music_seeded = cur.music_seeded;
    target.lyric_now = cur.lyric_now.clone();
    target.lyric_side = cur.lyric_side.clone();
    target.lyric_picks = cur.lyric_picks.clone();
    target.lyric_folders = cur.lyric_folders.clone();
    target.lyric_save_dir = cur.lyric_save_dir.clone();
}

/// 前端整份回传配置。返回值是「后端最终采纳的那份」，前端拿它刷新自己的 `rev`。
///
/// 两条写路径（前端整份回传 / 后端命令增量改）同时存在时，靠 `rev` 判断新鲜度：
/// 版本对不上说明中间有命令改过配置，这时分组、天气、系统入口常用项与音乐相关设置
/// 以后端为准——否则一次防抖回传就会把它们抹掉。
#[tauri::command]
pub fn save_config(app: AppHandle, state: State<'_, AppState>, mut config: Config) -> Config {
    let design = *crate::state::lock(&state.design);
    crate::config::normalize(&mut config, design.0, design.1);

    let stale = {
        let cur = crate::state::lock(&state.cfg);
        if config.rev != cur.rev {
            keep_backend_owned(&mut config, &cur);
            true
        } else {
            false
        }
    };
    if stale {
        eprintln!(
            "[config] 回传的 rev 过期（{}），保留后端的分组 / 天气 / 音乐设置",
            config.rev
        );
    }
    let out = state.replace_config(config);
    broadcast_config(&app);
    out
}

#[tauri::command]
pub fn get_config(state: State<'_, AppState>) -> Config {
    state.config()
}

#[tauri::command]
pub fn desktop_view(state: State<'_, AppState>) -> DesktopView {
    desktop::view(&state.config())
}

/// 图标提取会走 COM，一次几十个要几百毫秒，放 blocking 线程池里跑。
/// 传空列表 = 「刷新」链路的一次空转：顺手清一遍过期缓存，把「只增不减」补上。
#[tauri::command]
pub async fn desktop_icons(paths: Vec<String>) -> Vec<(String, String)> {
    tauri::async_runtime::spawn_blocking(move || {
        if paths.is_empty() {
            icons::prune_cache();
            return Vec::new();
        }
        paths
            .into_iter()
            .filter_map(|p| icons::data_url(&p).map(|url| (p, url)))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// 打开类命令的审计：路径是否落在「桌面 / 收纳根 / 配置目录」之内。
///
/// 这些命令仍然放行任意路径（用户可能就是想打开某个目录），但越界会留一行
/// 日志——真被注入时至少能在 launch.log 里看到痕迹。
fn audit_path(state: &AppState, kind: &str, path: &str) {
    let cfg = state.config();
    let p = std::path::Path::new(path);
    let allowed = desktop::is_within(p, &desktop::root_dir(&cfg))
        || desktop::desktop_dirs().iter().any(|d| desktop::is_within(p, d))
        || desktop::is_within(p, &crate::config::config_path())
        || desktop::is_within(p, &std::env::temp_dir());
    if !allowed {
        desktop::log_launch(&format!("[audit] {kind} 越界路径：{path}"));
    }
}

#[tauri::command]
pub fn open_path(state: State<'_, AppState>, path: String) -> Result<(), String> {
    audit_path(&state, "open", &path);
    desktop::open_path(&path)
}

#[tauri::command]
pub fn reveal_path(state: State<'_, AppState>, path: String) -> Result<(), String> {
    audit_path(&state, "reveal", &path);
    desktop::reveal_path(&path)
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    desktop::open_url(&url)
}

/// 打开 Windows 自带的对应界面：任务管理器 / 网络和 Internet / 时钟。
/// 允许值由 desktop::open_system 的白名单决定，前端只传组件对应的常量。
#[tauri::command]
pub fn open_system(target: String) -> Result<(), String> {
    desktop::open_system(&target)
}

/// 打开「系统入口」组件里的某项。前端只传 id，白名单在 crate::launcher。
#[tauri::command]
pub fn open_launcher_entry(id: String) -> Result<(), String> {
    desktop::open_launcher_entry(&id)
}

/// 控制中心改系统入口的常用项。走后端命令而不是整份回传：这里会校验白名单、
/// 限制 10 个，并立刻广播给桌面窗口刷新卡片。
#[tauri::command]
pub fn set_launcher_favorites(
    app: AppHandle,
    state: State<'_, AppState>,
    favorites: Vec<String>,
) -> Result<(), String> {
    let design = *crate::state::lock(&state.design);
    state.with_config(|c| {
        c.launcher_favorites = favorites;
        crate::config::normalize(c, design.0, design.1);
    });
    broadcast_config(&app);
    Ok(())
}

#[tauri::command]
pub fn open_root(state: State<'_, AppState>) -> Result<(), String> {
    let root = desktop::root_dir(&state.config());
    if let Err(e) = std::fs::create_dir_all(&root) {
        desktop::log_launch(&format!("open_root 建目录失败 {}：{e}", root.display()));
        return Err(format!("收纳目录不可用：{e}"));
    }
    desktop::open_path(&root.to_string_lossy())
}

#[tauri::command]
pub fn open_config_dir() -> Result<(), String> {
    desktop::open_path(&crate::config::config_path().to_string_lossy())
}

#[tauri::command]
pub fn move_into(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
    group: String,
) -> Result<usize, String> {
    let n = desktop::move_into(&state.config(), &paths, &group)?;
    refresh(&app);
    Ok(n)
}

#[tauri::command]
pub fn move_out(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<usize, String> {
    let n = desktop::move_out(&state.config(), &paths)?;
    refresh(&app);
    Ok(n)
}

#[derive(Serialize)]
pub struct TidyBucket {
    pub group: String,
    pub name: String,
    pub color: String,
    pub count: usize,
}

#[tauri::command]
pub fn tidy_preview(state: State<'_, AppState>) -> Vec<TidyBucket> {
    let cfg = state.config();
    let view = desktop::view(&cfg);
    desktop::classify(&cfg, &view.loose)
        .into_iter()
        .map(|(gid, paths)| {
            let g = cfg.organizer.groups.iter().find(|g| g.id == gid);
            TidyBucket {
                name: g.map(|g| g.name.clone()).unwrap_or_else(|| gid.clone()),
                color: g.map(|g| g.color.clone()).unwrap_or_default(),
                group: gid,
                count: paths.len(),
            }
        })
        .collect()
}

#[tauri::command]
pub fn tidy_apply(app: AppHandle, state: State<'_, AppState>) -> Result<usize, String> {
    let cfg = state.config();
    let view = desktop::view(&cfg);
    let mut total = 0;
    for (gid, paths) in desktop::classify(&cfg, &view.loose) {
        total += desktop::move_into(&cfg, &paths, &gid)?;
    }
    refresh(&app);
    Ok(total)
}

#[tauri::command]
pub fn create_group(app: AppHandle, state: State<'_, AppState>, name: String) -> Result<String, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("分组名不能为空".into());
    }
    let cfg = state.config();
    // 分组名就是磁盘上的目录名，重名会让两个分组写进同一个文件夹
    if cfg
        .organizer
        .groups
        .iter()
        .any(|g| g.name.eq_ignore_ascii_case(&name))
    {
        return Err(format!("已经有叫「{name}」的分组了"));
    }
    let id = format!("g{}", now_ms());
    let color = pick_color(cfg.organizer.groups.len());
    let group = crate::config::GroupCfg {
        id: id.clone(),
        name: name.clone(),
        color,
    };
    let dir = desktop::group_dir(&desktop::root_dir(&cfg), &group);
    std::fs::create_dir_all(&dir).map_err(|e| format!("建目录失败: {e}"))?;
    state.with_config(|c| c.organizer.groups.push(group));
    refresh(&app);
    broadcast_config(&app);
    Ok(id)
}

#[tauri::command]
pub fn rename_group(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<(), String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("分组名不能为空".into());
    }
    let cfg = state.config();
    if cfg
        .organizer
        .groups
        .iter()
        .any(|g| g.id != id && g.name.eq_ignore_ascii_case(&name))
    {
        return Err(format!("已经有叫「{name}」的分组了"));
    }
    let root = desktop::root_dir(&cfg);
    let old = cfg
        .organizer
        .groups
        .iter()
        .find(|g| g.id == id)
        .ok_or_else(|| "分组不存在".to_string())?
        .clone();

    let from = desktop::group_dir(&root, &old);
    let mut next = old.clone();
    next.name = name;
    let to = desktop::group_dir(&root, &next);
    if from.exists() && from != to {
        std::fs::create_dir_all(to.parent().unwrap_or(&root)).ok();
        std::fs::rename(&from, &to).map_err(|e| format!("重命名目录失败: {e}"))?;
    }
    state.with_config(|c| {
        if let Some(g) = c.organizer.groups.iter_mut().find(|g| g.id == id) {
            g.name = next.name;
        }
    });
    refresh(&app);
    broadcast_config(&app);
    Ok(())
}

/// 调整分组顺序。前端以前只在内存里交换数组再整份回传，配合防抖很容易和
/// 后端命令打架；改成命令式之后顺序由后端持有。
#[tauri::command]
pub fn move_group(app: AppHandle, state: State<'_, AppState>, id: String, delta: i32) -> Result<(), String> {
    let mut order_err = None;
    state.with_config(|c| {
        let arr = &mut c.organizer.groups;
        let Some(i) = arr.iter().position(|g| g.id == id) else {
            order_err = Some("分组不存在".to_string());
            return;
        };
        let j = i as i32 + delta;
        if j < 0 || j as usize >= arr.len() {
            order_err = Some("已经到头了".to_string());
            return;
        }
        arr.swap(i, j as usize);
    });
    if let Some(e) = order_err {
        return Err(e);
    }
    refresh(&app);
    broadcast_config(&app);
    Ok(())
}

/// 删分组：格子里的东西先搬回桌面，绝不静默删文件。
#[tauri::command]
pub fn delete_group(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<usize, String> {
    let cfg = state.config();
    let root = desktop::root_dir(&cfg);
    let Some(group) = cfg.organizer.groups.iter().find(|g| g.id == id).cloned() else {
        return Err("分组不存在".into());
    };
    let dir = desktop::group_dir(&root, &group);
    let mut moved = 0;
    if dir.is_dir() {
        let items = std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path().to_string_lossy().to_string())
            .collect::<Vec<_>>();
        moved = desktop::move_out(&cfg, &items)?;
        let _ = std::fs::remove_dir(&dir); // 空目录才删得掉，非空说明还有残留，留着更安全
    }
    state.with_config(|c| c.organizer.groups.retain(|g| g.id != id));
    refresh(&app);
    broadcast_config(&app);
    Ok(moved)
}

/// 备忘录正文写进配置（跟着 config.json 落盘）。
/// 以前在 localStorage 里：组件删了条目还留着、WebView2 清缓存就丢。
#[tauri::command]
pub fn set_note(state: State<'_, AppState>, id: String, text: String) {
    if id.trim().is_empty() {
        return;
    }
    // 正文只有前端会写，这里不推进 `rev`：否则用户每打几个字就发一次命令，
    // 每次都会把前端手里的版本号顶掉，后面的整份回传全被判成「过期」。
    let mut c = crate::state::lock(&state.cfg);
    if text.is_empty() {
        c.notes.remove(&id);
    } else {
        c.notes.insert(id, text);
    }
    crate::config::save(&c);
}

/// 前端上报热区。`drag` 表示这次 `force` 是一次性拖拽（不是编辑态）：
/// 拖拽靠前端 pointerup 复位，事件丢了窗口会一直整屏接管鼠标（桌面看着卡死），
/// 后端据此做超时回落。
#[tauri::command]
pub fn set_hit_regions(
    app: AppHandle,
    state: State<'_, AppState>,
    rects: Vec<[f64; 4]>,
    paint: Option<Vec<[f64; 4]>>,
    force: bool,
    drag: Option<bool>,
) {
    crate::window::set_regions(
        &state,
        rects,
        paint.unwrap_or_default(),
        force,
        drag.unwrap_or(false),
    );
    // 热区变了，窗口形状跟着变：空白处不属于我们，DWM 才能把视频放回叠加层
    crate::window::apply_window_region(&app, &state);
}

/// 主窗口内的浮层菜单（卡片右键菜单、系统入口浮层）上报自己的矩形。
/// 坐标是窗口内物理像素（getBoundingClientRect × dpr），和托盘菜单的屏幕坐标区分开。
/// 传 null 表示菜单已收起，后台不再监听全局左键。
#[tauri::command]
pub fn set_menu_rect(state: State<'_, AppState>, rect: Option<[f64; 4]>) {
    let mut h = crate::state::lock(&state.hit);
    h.menu = rect;
    h.menu_screen = false;
    h.menu_armed = false;
    h.last_down = false;
}

/// 托盘菜单小窗的前端就绪了（由 `js/traymenu.js` 在挂完监听后调用）。
///
/// 开机后头一两秒点托盘图标时，这个小窗的 WebView 可能还没跑起来，
/// 那时 `tray::open_menu` 只能把请求攒进 `state.tray_pending`。这里补发一次。
#[tauri::command]
pub fn traypop_ready(app: AppHandle) {
    crate::TRAY_READY.store(true, std::sync::atomic::Ordering::SeqCst);
    eprintln!("[tray] 菜单小窗就绪");
    crate::flush_tray_pending(&app);
}

/// 摆好并显示托盘菜单小窗（物理像素、屏幕坐标，全部由前端算好）。
///
/// 定位逻辑留在前端：任务栏可能在四条边上的任意一条，方向要靠图标矩形现场判断，
/// 而且要按菜单实测尺寸夹回屏幕——这些都在 `js/traymenu.js` 里做完了。
///
/// 尺寸/位置/显示必须在主线程上按顺序执行：`set_size` / `set_position` 在 IPC 线程上
/// 只是往事件循环里排任务，而 `show_no_activate` 是直接调 Win32——跑在 IPC 线程就会
/// 出现「先显示、后挪位置」，肉眼看就是菜单从上一个位置闪一下再跳过去。
#[tauri::command]
pub fn traypop_show(
    app: AppHandle,
    state: State<'_, AppState>,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    rect: Option<[f64; 4]>,
) -> Result<(), String> {
    // 菜单外的点击只能靠后端轮询全局按键（见 window::spawn_hit_guard）：
    // 点别的应用 / 任务栏时，我们根本收不到事件。所以这里顺手把菜单矩形交出去。
    {
        let mut hs = crate::state::lock(&state.hit);
        hs.menu = rect;
        // traymenu.js 传的是屏幕物理像素（独立小窗自己的 x/y + 菜单尺寸），
        // 不能拿主窗口内坐标换算；两套坐标系要按 menu_screen 分开判。
        hs.menu_screen = true;
        hs.menu_armed = false;
        hs.last_down = false;
    }

    let handle = app.clone();
    app.run_on_main_thread(move || {
        let Some(win) = handle.get_webview_window("traypop") else {
            eprintln!("[tray] traypop 窗口不存在，菜单无法显示（检查 tauri.conf.json）");
            return;
        };
        eprintln!("[tray] 菜单小窗 {w}x{h} @ ({x},{y})");
        let _ = win.set_size(tauri::PhysicalSize::new(
            w.max(32.0) as u32,
            h.max(32.0) as u32,
        ));
        let _ = win.set_position(tauri::PhysicalPosition::new(x as i32, y as i32));
        let hwnd = hwnd_of(&win);
        // 不抢焦点：托盘菜单弹出来时用户可能正在别的窗口里打字
        crate::window::show_no_activate(hwnd);
        // 已经是 topmost 了，再抬一次是为了压过「别的 topmost 窗口」（比如置顶播放器）
        crate::window::raise_temporarily(hwnd);
    })
    .map_err(|e| e.to_string())
}

/// 收起托盘菜单小窗。
#[tauri::command]
pub fn traypop_hide(app: AppHandle, state: State<'_, AppState>) {
    if let Some(win) = app.get_webview_window("traypop") {
        // 用 Win32 直接藏：tao 的 hide() 依赖内部可见性标志的变化，
        // 而这个窗口是 show_no_activate 显示的，tao 认为它一直不可见（见 window.rs）。
        crate::window::hide_window(hwnd_of(&win));
    }
    let mut h = crate::state::lock(&state.hit);
    h.menu = None;
    h.menu_screen = false;
}

/// 抓一张不含本窗口的桌面底图，给前端做毛玻璃背景
#[tauri::command]
pub fn glass_snapshot(app: AppHandle) -> Result<String, String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "窗口不存在".to_string())?;
    let hwnd = hwnd_of(&win);

    // 所有可能浮在主窗口之上的窗口都要从底图里排除，否则玻璃卡会透出它们的影子。
    // traypop / dlg 是用 ShowWindow 直接显隐的，tao 那边一直认为它们不可见，
    // 所以只要窗口存在就排除；hub 用 tao 的可见标志过滤，避免隐藏时也白排一次。
    let mut others: Vec<isize> = Vec::new();
    for label in ["hub", "traypop", "dlg"] {
        if let Some(win) = app.get_webview_window(label) {
            if label == "hub" && !win.is_visible().unwrap_or(false) {
                continue;
            }
            others.push(hwnd_of(&win));
        }
    }
    for h in &others {
        glass::exclude_hwnd(*h);
    }
    let shot = glass::snapshot(hwnd, false);
    for h in &others {
        glass::include_hwnd(*h);
    }

    match shot {
        Ok(url) => Ok(url),
        Err(e) => {
            eprintln!("[glass] 抓屏失败: {e} (hwnd={hwnd:#x})");
            Err(e)
        }
    }
}

/// 改开机自启。注册表是唯一事实来源，改完把真实值写回配置：
/// 下次启动 `lib.rs` 会按 `cfg.autostart` 同步注册表，配置落后就会把用户的手动
/// 改动覆盖回去（比如用任务管理器禁用过启动项）。
#[tauri::command]
pub fn set_autostart(app: AppHandle, state: State<'_, AppState>, on: bool) -> Result<bool, String> {
    crate::autostart::set(on)?;
    let real = crate::autostart::is_enabled();
    if state.config().autostart != real {
        state.with_config(|c| c.autostart = real);
    }
    broadcast_config(&app);
    Ok(real)
}

/// 读系统的真实自启状态。托盘菜单打开时对一次账，
/// 免得「注册表里其实已经关了，菜单上还打着勾」。
#[tauri::command]
pub fn get_autostart(state: State<'_, AppState>) -> bool {
    let real = crate::autostart::is_enabled();
    if state.config().autostart != real {
        state.with_config(|c| c.autostart = real);
    }
    real
}

#[tauri::command]
pub fn weather_now() -> Vec<Weather> {
    weather::latest_all()
}

/// 地名搜索：中文区县级也能命中（走 photon / OSM）
#[tauri::command]
pub async fn geo_search(q: String) -> Result<Vec<crate::geo::Place>, String> {
    crate::geo::search(&q).await
}

fn check_place(lat: f64, lon: f64, name: &str) -> Result<(), String> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err("经纬度超出范围".into());
    }
    if name.trim().is_empty() {
        return Err("地区名不能为空".into());
    }
    Ok(())
}

fn next_region_id(cfg: &Config) -> String {
    let mut n = 1usize;
    loop {
        let id = format!("r{n}");
        if !cfg.weather_regions.iter().any(|r| r.id == id) {
            return id;
        }
        n += 1;
    }
}

/// `weather` 字段是第一个地区的镜像，旧代码读它不会读错。
fn mirror_weather(c: &mut Config) {
    if let Some(first) = c.weather_regions.first() {
        c.weather = first.clone();
    }
}

/// 拉取指定地区并广播。改完地区不必等 15 分钟的轮询周期。
fn refresh_regions(app: AppHandle, places: Vec<WeatherCfg>) {
    tauri::async_runtime::spawn(async move {
        for p in places {
            match weather::fetch(&p).await {
                Some(w) => {
                    weather::store(&w);
                    let _ = app.emit("weather", &w);
                }
                None => {
                    let _ = app.emit("weather:error", serde_json::json!({ "region": p.id }));
                }
            }
        }
    });
}

/// 新增一个天气地区，返回它的 id，方便前端马上把某张天气卡绑过去。
#[tauri::command]
pub fn add_weather_region(
    app: AppHandle,
    state: State<'_, AppState>,
    label: String,
    name: String,
    lat: f64,
    lon: f64,
) -> Result<String, String> {
    check_place(lat, lon, &name)?;
    let id = state.with_config(|c| {
        let id = next_region_id(c);
        c.weather_regions.push(WeatherCfg {
            id: id.clone(),
            lat,
            lon,
            city: name.trim().to_string(),
            admin: label.trim().to_string(),
        });
        mirror_weather(c);
        id
    });
    broadcast_config(&app);
    let place = state
        .config()
        .weather_regions
        .into_iter()
        .find(|r| r.id == id);
    if let Some(p) = place {
        refresh_regions(app, vec![p]);
    }
    Ok(id)
}

#[tauri::command]
pub fn update_weather_region(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    label: String,
    name: String,
    lat: f64,
    lon: f64,
) -> Result<(), String> {
    check_place(lat, lon, &name)?;
    let mut found: Option<WeatherCfg> = None;
    state.with_config(|c| {
        if let Some(r) = c.weather_regions.iter_mut().find(|r| r.id == id) {
            r.lat = lat;
            r.lon = lon;
            r.city = name.trim().to_string();
            r.admin = label.trim().to_string();
            found = Some(r.clone());
            mirror_weather(c);
        }
    });
    let place = found.ok_or_else(|| "地区不存在".to_string())?;
    broadcast_config(&app);
    refresh_regions(app, vec![place]);
    Ok(())
}

#[tauri::command]
pub fn remove_weather_region(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let cfg = state.config();
    if cfg.weather_regions.len() <= 1 {
        return Err("至少保留一个地区".into());
    }
    if !cfg.weather_regions.iter().any(|r| r.id == id) {
        return Err("地区不存在".into());
    }
    state.with_config(|c| {
        c.weather_regions.retain(|r| r.id != id);
        let first = c.weather_regions[0].id.clone();
        // 绑在这个地区上的天气卡直接跟第一个地区走，不用前端再逐个改
        for w in c.widgets.iter_mut() {
            if w.kind == "weather" && w.weather_region == id {
                w.weather_region = first.clone();
            }
        }
        mirror_weather(c);
    });
    weather::forget(&id);
    broadcast_config(&app);
    Ok(())
}

/// 把某张天气卡绑到一个地区。卡片配置归桌面层所有，这里只改这一个字段。
#[tauri::command]
pub fn set_widget_weather_region(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    region: String,
) -> Result<(), String> {
    let cfg = state.config();
    if region.is_empty() || !cfg.weather_regions.iter().any(|r| r.id == region) {
        return Err("地区不存在".into());
    }
    if !cfg.widgets.iter().any(|w| w.id == id && w.kind == "weather") {
        return Err("天气组件不存在".into());
    }
    state.with_config(|c| {
        if let Some(w) = c.widgets.iter_mut().find(|w| w.id == id) {
            w.weather_region = region.clone();
        }
    });
    broadcast_config(&app);
    Ok(())
}

/// 只刷新指定地区（刚把某张卡绑过去、还没缓存时用）；不传就全刷。
#[tauri::command]
pub fn weather_refresh(app: AppHandle, state: State<'_, AppState>, region: Option<String>) {
    let places = state.config().weather_regions;
    let places = match region {
        Some(id) if !id.is_empty() => places.into_iter().filter(|r| r.id == id).collect(),
        _ => places,
    };
    refresh_regions(app, places);
}

#[tauri::command]
pub fn set_material(app: AppHandle, state: State<'_, AppState>, material: String) {
    if !MATERIALS.contains(&material.as_str()) {
        eprintln!("[config] 忽略非法材质：{material}");
        return;
    }
    state.with_config(|c| c.material = material);
    broadcast_config(&app);
}

/// 圆角预设：白名单校验后再落盘，和材质走同一条广播路径
#[tauri::command]
pub fn set_corners(app: AppHandle, state: State<'_, AppState>, corners: String) {
    if !CORNERS.contains(&corners.as_str()) {
        eprintln!("[config] 忽略非法圆角预设：{corners}");
        return;
    }
    state.with_config(|c| c.corners = corners);
    broadcast_config(&app);
}

/// 游戏性能页的「硬件传感器权限」开关。
///
/// 只有提权助手真的连上、并确认自己拿到了管理员令牌，配置才会写成 true。
/// UAC 取消或助手超时一律保持未授权，桌面 perf 组件继续显示 N/A。
#[tauri::command]
pub async fn set_perf_admin(app: AppHandle, on: bool) -> Result<(), String> {
    eprintln!("[sensors] set_perf_admin 收到请求 on={on}");

    // start() 里会等 UAC 和助手报到，最长 30s。同步命令会占住主线程，
    // WebView 来不及把「正在请求」画出来，用户看到的就是点了没反应。
    let result = if on {
        let app2 = app.clone();
        match tauri::async_runtime::spawn_blocking(move || crate::sensors::start(&app2)).await {
            Ok(r) => r,
            Err(e) => Err(format!("权限任务启动失败：{e}")),
        }
    } else {
        crate::sensors::stop();
        Ok(())
    };

    // start() 返回 Ok 已经代表助手报到成功；reader_loop 会先置位再通知，
    // 这里不能再读 connected() 复核，否则会读到尚未置位的旧值。
    let authorized = on && result.is_ok();
    if let Some(state) = app.try_state::<AppState>() {
        if state.config().perf_admin != authorized {
            state.with_config(|c| c.perf_admin = authorized);
            broadcast_config(&app);
        }
    }
    if let Err(e) = &result {
        eprintln!("[sensors] set_perf_admin 失败：{e}");
    }
    result
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    eprintln!("[quit] 收到退出命令 pid={}", std::process::id());
    // 先通知后台线程收工、放掉单实例互斥体
    crate::begin_shutdown();
    // app.exit() 只是往事件循环发 RequestExit；这条消息在这台机器上会丢
    // （托盘点退出没反应）。这里清理完直接结束进程，保证「退出」一定生效。
    app.cleanup_before_exit();
    std::process::exit(0);
}

/* ------------------------------- 更新 ------------------------------- */

use crate::update::{self, Update};

#[tauri::command]
pub async fn check_update() -> Update {
    // 手动检查有 30s 冷却：连点几下不该连着打 GitHub
    update::check_throttled(update::MANUAL_COOLDOWN).await
}

/// 下载安装包。返回本地路径，前端拿到之后再问用户要不要现在装。
/// 下载过程会持续 emit `update:download`，关于页拿它画进度条。
#[tauri::command]
pub async fn download_update(
    app: AppHandle,
    asset: String,
    version: String,
) -> Result<String, String> {
    update::download(&app, &asset, &version).await
}

/// 拉起安装程序并退出。装完由安装包自己重启（NSIS 的 run-after-install）。
#[tauri::command]
pub fn install_update(app: AppHandle, path: String) -> Result<(), String> {
    update::run_installer(&path)?;
    // 给安装程序一点时间起来，再退出，避免它抢不到文件锁
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(900));
        app.exit(0);
    });
    Ok(())
}

#[tauri::command]
pub fn set_auto_update(app: AppHandle, state: State<'_, AppState>, on: bool) {
    state.with_config(|c| c.auto_update = on);
    broadcast_config(&app);
}

/// 自检时把布局坐标落盘，方便无人值守核对
#[tauri::command]
pub fn dev_dump(json: String) {
    if let Ok(path) = std::env::var("FY_SHOT") {
        let target = std::path::Path::new(&path).with_extension("json");
        let _ = std::fs::write(target, json);
    }
}

fn refresh(app: &AppHandle) {
    // 广播：控制中心开着时也要刷新分组计数
    let _ = app.emit("desktop:changed", ());
}

fn pick_color(i: usize) -> String {
    let c = crate::consts::GROUP_COLORS;
    c[i % c.len()].to_string()
}

/// 控制中心「系统信息」页：每次调用采一次快照，不做轮询（FR-32）。
#[tauri::command]
pub fn sys_info() -> crate::sysinfo::SysInfo {
    crate::sysinfo::collect()
}

/* ---------------------------- 音乐卡片 ----------------------------
   采集在 music.rs 的后台线程里跑，这里只做「读缓存 / 入队 / 写绑定」。
   播放控制不直接调 WinRT：SMTC 对象始终待在那一个线程里，
   命令只把动作排进队列并唤醒它，避免跨套间调用。 */

#[tauri::command]
pub fn music_snapshot() -> Option<crate::music::MusicSnapshot> {
    crate::music::snapshot()
}

/// 控制中心「音乐控制」页的播放器列表
#[tauri::command]
pub fn music_sessions() -> Vec<crate::music::MusicSession> {
    crate::music::sessions()
}

/// 「重新检测」：叫状态线程丢掉缓存的会话管理器，按现在的会话重来一遍。
/// 旧管理器上枚举可能一直是空列表，换一个新的才看得到刚打开的播放器（含浏览器）。
#[tauri::command]
pub fn music_relist() {
    crate::music::request(crate::music::Action::Refresh);
}

#[tauri::command]
pub fn music_control(
    state: State<'_, AppState>,
    action: String,
    position: Option<i64>,
) -> Result<(), String> {
    // 本地模式整条控制链都走内置播放器；SMTC 的队列在这里不该被碰到
    if state.config().music_mode == "local" {
        #[cfg(feature = "local-player")]
        {
            return crate::player::control(&action, position);
        }
        #[cfg(not(feature = "local-player"))]
        {
            return Err("本地播放器未编译进来".into());
        }
    }
    let a = match action.as_str() {
        "toggle" => crate::music::Action::Toggle,
        "next" => crate::music::Action::Next,
        "prev" => crate::music::Action::Prev,
        "seek" => crate::music::Action::Seek(position.unwrap_or(0).max(0)),
        other => return Err(format!("未知的音乐操作：{other}")),
    };
    crate::music::request(a);
    Ok(())
}

/// 绑定（或解绑）音乐卡要控制的播放器。空串 = 自动匹配。
#[tauri::command]
pub fn set_music_source(
    app: AppHandle,
    state: State<'_, AppState>,
    source: String,
) -> Result<(), String> {
    let design = *crate::state::lock(&state.design);
    state.with_config(|c| {
        c.music_source = source;
        crate::config::normalize(c, design.0, design.1);
    });
    // 换绑后立刻重读一次，卡片不必等下一个轮询周期才换播放器
    crate::music::request(crate::music::Action::Refresh);
    broadcast_config(&app);
    Ok(())
}

/// 音乐卡歌词配色。空串 = 跟随材质；具体校验交给 config::normalize。
#[tauri::command]
pub fn set_lyric_colors(
    app: AppHandle,
    state: State<'_, AppState>,
    now: String,
    side: String,
) -> Result<(), String> {
    let design = *crate::state::lock(&state.design);
    state.with_config(|c| {
        c.lyric_now = now;
        c.lyric_side = side;
        crate::config::normalize(c, design.0, design.1);
    });
    broadcast_config(&app);
    Ok(())
}

/// 控制中心读取当前歌曲的歌词候选。缓存空时起后台检索，
/// 结果通过 `music:lyric-candidates` 事件补推。
#[tauri::command]
pub fn music_lyric_candidates(
    app: AppHandle,
    title: String,
    artist: String,
    refresh: Option<bool>,
) -> Vec<crate::music::LyricCandidate> {
    crate::music::ensure_lyric_candidates(app, &title, &artist, refresh.unwrap_or(false))
}

/// 手动切换歌词候选。`key` 是「歌名|歌手」，`candidate_id` 空 = 恢复自动匹配。
#[tauri::command]
pub fn set_lyric_pick(
    app: AppHandle,
    state: State<'_, AppState>,
    key: String,
    candidate_id: String,
) -> Result<(), String> {
    let design = *crate::state::lock(&state.design);
    let lines = crate::music::apply_lyric_pick(&key, &candidate_id);
    state.with_config(|c| {
        if candidate_id.is_empty() {
            c.lyric_picks.remove(&key);
        } else {
            c.lyric_picks.insert(key.clone(), candidate_id.clone());
        }
        crate::config::normalize(c, design.0, design.1);
    });
    if let Some(lines) = lines {
        let _ = app.emit(
            "music:lyric",
            serde_json::json!({ "id": key, "lines": lines }),
        );
    }
    broadcast_config(&app);
    Ok(())
}

/* ------------------------- 本地播放器（local-player） ------------------------- */

/// 切换音乐来源：`smtc` 接管系统播放器，`local` 用内置播放器放本地文件。
#[tauri::command]
pub fn set_music_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: String,
) -> Result<(), String> {
    // 没编进本地播放器的版本直接拒绝，别让界面切过去看到一片空
    #[cfg(not(feature = "local-player"))]
    if mode.trim().eq_ignore_ascii_case("local") {
        return Err("本地播放器未编译进来".into());
    }
    let design = *crate::state::lock(&state.design);
    state.with_config(|c| {
        c.music_mode = mode;
        crate::config::normalize(c, design.0, design.1);
    });
    #[cfg(feature = "local-player")]
    {
        if state.config().music_mode == "local" {
            crate::player::rescan(&app);
        } else {
            // 切回系统播放器：本地引擎还在放的话要先停下，别两路声音叠在一起
            crate::player::stop();
        }
    }
    // 叫醒状态线程，卡片不必等下一个轮询周期才切换来源
    crate::music::request(crate::music::Action::Refresh);
    broadcast_config(&app);
    Ok(())
}

/// 本地曲库：曲目列表 + 扫描状态 + 最近一次错误 + 正在忙的事 + 需解密的加密文件数。
#[tauri::command]
pub fn music_library() -> serde_json::Value {
    #[cfg(feature = "local-player")]
    {
        let (scanning, error) = crate::player::scan_state();
        serde_json::json!({
            "tracks": crate::player::library(),
            "scanning": scanning,
            "error": error,
            "note": crate::player::note(),
            "locked": crate::player::locked(),
        })
    }
    #[cfg(not(feature = "local-player"))]
    {
        serde_json::json!({
            "tracks": [],
            "scanning": false,
            "error": "本地播放器未编译进来",
            "note": "",
            "locked": 0
        })
    }
}

/// 弹系统文件夹选择框并加入曲库。取消时原样返回现有列表。
#[tauri::command]
pub fn music_add_folder(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    #[cfg(feature = "local-player")]
    {
        let picked = crate::folders::pick_folder()?;
        if picked.trim().is_empty() {
            return Ok(state.config().music_folders);
        }
        let design = *crate::state::lock(&state.design);
        state.with_config(|c| {
            c.music_folders.push(picked.clone());
            crate::config::normalize(c, design.0, design.1);
        });
        broadcast_config(&app);
        crate::player::rescan(&app);
        Ok(state.config().music_folders)
    }
    #[cfg(not(feature = "local-player"))]
    {
        let _ = (&app, &state);
        Err("本地播放器未编译进来".into())
    }
}

/// 从曲库移除一个文件夹并重扫。
#[tauri::command]
pub fn music_remove_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    folder: String,
) -> Result<(), String> {
    let design = *crate::state::lock(&state.design);
    state.with_config(|c| {
        c.music_folders.retain(|f| f != &folder);
        crate::config::normalize(c, design.0, design.1);
    });
    #[cfg(feature = "local-player")]
    crate::player::rescan(&app);
    broadcast_config(&app);
    Ok(())
}

/// 手动重扫曲库。
#[tauri::command]
pub fn music_rescan(app: AppHandle) {
    #[cfg(feature = "local-player")]
    crate::player::rescan(&app);
    let _ = &app;
}

/// 播放曲库第 index 首。
#[tauri::command]
pub fn music_play_index(index: usize) -> Result<(), String> {
    #[cfg(feature = "local-player")]
    {
        crate::player::play_index(index)
    }
    #[cfg(not(feature = "local-player"))]
    {
        let _ = index;
        Err("本地播放器未编译进来".into())
    }
}

/// 设置本地播放器音量（持久化到配置）。
#[tauri::command]
pub fn music_set_volume(
    app: AppHandle,
    state: State<'_, AppState>,
    volume: f64,
) -> Result<(), String> {
    let design = *crate::state::lock(&state.design);
    state.with_config(|c| {
        c.music_volume = volume;
        crate::config::normalize(c, design.0, design.1);
    });
    #[cfg(feature = "local-player")]
    crate::player::set_volume(state.config().music_volume)?;
    broadcast_config(&app);
    Ok(())
}

/// 切换播放顺序（顺序 / 随机）并持久化。
#[tauri::command]
pub fn music_set_order(
    app: AppHandle,
    state: State<'_, AppState>,
    order: String,
) -> Result<(), String> {
    let design = *crate::state::lock(&state.design);
    state.with_config(|c| {
        c.music_order = order;
        crate::config::normalize(c, design.0, design.1);
    });
    #[cfg(feature = "local-player")]
    crate::player::set_order(state.config().music_order)?;
    broadcast_config(&app);
    Ok(())
}

/* ------------------------- 歌词目录（本地 .lrc） ------------------------- */

/// 控制中心「歌词目录」区要的全部状态：目录列表、默认保存目录、索引数量。
fn lyric_dirs_payload(state: &AppState) -> serde_json::Value {
    let cfg = state.config();
    serde_json::json!({
        "folders": cfg.lyric_folders,
        "save": cfg.lyric_save_dir,
        "count": crate::lrc_dir::count(),
        "scanning": crate::lrc_dir::scanning(),
    })
}

#[tauri::command]
pub fn music_lyric_dirs(state: State<'_, AppState>) -> serde_json::Value {
    lyric_dirs_payload(&state)
}

/// 添加一个歌词目录并重建索引。取消选择时原样返回现有状态。
#[tauri::command]
pub fn music_add_lyric_folder(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let picked = crate::folders::pick_folder()?;
    if !picked.trim().is_empty() {
        let design = *crate::state::lock(&state.design);
        state.with_config(|c| {
            c.lyric_folders.push(picked.clone());
            crate::config::normalize(c, design.0, design.1);
        });
        crate::lrc_dir::rebuild(state.config().lyric_folders);
        crate::music::invalidate_lyric();
        broadcast_config(&app);
    }
    Ok(lyric_dirs_payload(&state))
}

/// 移除一个歌词目录。
#[tauri::command]
pub fn music_remove_lyric_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    folder: String,
) -> Result<serde_json::Value, String> {
    let design = *crate::state::lock(&state.design);
    state.with_config(|c| {
        c.lyric_folders.retain(|f| f != &folder);
        crate::config::normalize(c, design.0, design.1);
    });
    crate::lrc_dir::rebuild(state.config().lyric_folders);
    crate::music::invalidate_lyric();
    broadcast_config(&app);
    Ok(lyric_dirs_payload(&state))
}

/// 指定默认保存目录（必须是已添加的歌词目录之一）。
#[tauri::command]
pub fn music_set_lyric_save_dir(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: String,
) -> Result<serde_json::Value, String> {
    if !state.config().lyric_folders.iter().any(|f| f == &dir) {
        return Err("这个目录还没加到歌词目录里".into());
    }
    let design = *crate::state::lock(&state.design);
    state.with_config(|c| {
        c.lyric_save_dir = dir.clone();
        crate::config::normalize(c, design.0, design.1);
    });
    broadcast_config(&app);
    Ok(lyric_dirs_payload(&state))
}

/// 把当前这首歌的歌词存到默认目录，返回落盘路径。
#[tauri::command]
pub fn music_save_lyric(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let snap = crate::music::current_snapshot()
        .filter(|s| !s.lyric_id.is_empty())
        .ok_or_else(|| "还没有正在播放的歌曲".to_string())?;
    let cfg = state.config();
    let dir = cfg.lyric_save_dir.trim().to_string();
    if dir.is_empty() {
        return Err("先在控制中心的「歌词目录」里加一个目录".into());
    }
    // 已经在这个目录里（或别的歌词目录里）就不重复写盘
    if let Some(path) = crate::music::lyric_origin(&snap.lyric_id) {
        if path.starts_with(std::path::Path::new(&dir)) {
            return Ok(serde_json::json!({
                "path": path.to_string_lossy(),
                "created": false,
            }));
        }
    }
    let lines = crate::music::lyric_lines(&snap.lyric_id).unwrap_or_default();
    let path = crate::lrc_dir::save(&dir, &snap.title, &snap.artist, &lines)?;
    crate::music::remember_local(&snap.lyric_id, path.clone());
    Ok(serde_json::json!({
        "path": path.to_string_lossy(),
        "created": true,
    }))
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub fn hwnd_of(win: &tauri::WebviewWindow) -> isize {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        let raw = win.hwnd().map(|h| h.0 as isize).unwrap_or(0);
        let _ = HWND::default();
        raw
    }
    #[cfg(not(windows))]
    {
        let _ = win;
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 桌面窗口的旧快照（音乐字段还是默认值）被判过期并回传时，不能把控制中心
    /// 刚改的播放模式 / 曲库文件夹 / 音量 / 歌词配色盖回默认——这正是「切到内置
    /// 播放器后文件夹被清空」的成因。
    #[test]
    fn stale_snapshot_keeps_backend_music_settings() {
        let mut cur = Config::default_for(1920.0, 1080.0);
        cur.music_mode = "local".into();
        cur.music_folders = vec!["D://Music".into()];
        cur.music_volume = 0.35;
        cur.music_source = "cloudmusic.exe".into();
        cur.lyric_now = "#ff0000".into();
        cur.lyric_side = "#00ff00".into();
        cur.lyric_picks
            .insert("晴天|周杰伦".into(), "netease:1".into());

        // 桌面窗口那份：这些字段还停在默认值，rev 也落后
        let mut stale = Config::default_for(1920.0, 1080.0);
        stale.music_mode = "smtc".into();
        stale.rev = cur.rev + 3;

        keep_backend_owned(&mut stale, &cur);

        assert_eq!(stale.music_mode, "local");
        assert_eq!(stale.music_folders, vec!["D://Music".to_string()]);
        assert!((stale.music_volume - 0.35).abs() < 1e-9);
        assert_eq!(stale.music_source, "cloudmusic.exe");
        assert_eq!(stale.lyric_now, "#ff0000");
        assert_eq!(stale.lyric_side, "#00ff00");
        assert_eq!(
            stale.lyric_picks.get("晴天|周杰伦").map(String::as_str),
            Some("netease:1")
        );
    }
}
