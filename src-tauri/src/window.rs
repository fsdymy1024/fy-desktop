//! 窗口定位与「窗口区域」守卫。
//!
//! 桌面层铺满整屏，但只应该占住「真正画了东西」的地方：窗口区域之外的
//! 像素不属于我们，点击直接落到桌面，也不用再靠 `set_ignore_cursor_events`
//! 翻转 `WS_EX_LAYERED` 来实现穿透——那个样式和窗口区域一起用会在窗口顶部
//! 漏出一条浅色横杠（见 `apply_window_region`），而且每次翻转都让 DWM 重算合成。
//!
//! 后台线程留着，但只干一件事：自绘菜单开着时盯全局按键，点在菜单外面就
//! 通知前端收起。菜单外的点击我们窗口根本收不到，只能靠这一手。

use crate::state::AppState;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

#[cfg(windows)]
use windows::Win32::Foundation::{HWND, POINT, RECT};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, RedrawWindow, SetWindowRgn, HGDIOBJ, RDW_ALLCHILDREN,
    RDW_INVALIDATE, RDW_UPDATENOW, RGN_OR,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};


/// 窗口顶部要让给系统标题栏的高度（物理像素）。
///
/// **卡片顶边那条浅色横杠，就是 DWM 给这扇窗画的标题栏**，实测（2026-11-29 23:23
/// 的原生像素截图，`FY_REGION_OFF=1` 让窗口铺满后整条带子就整条露出来了）：
/// 窗口顶部 23px 是 Mica 浅蓝 `(154,181,210)`，左上角还写着窗口标题 "fy-desktop"，
/// 高度正好等于 `SM_CYCAPTION`(23)；卡片顶边线只有 `(90,105,129)`，圆角切口里
/// 却被填成 `(197,215,235)` —— 带子在卡片之下、窗口之上，只有圆角切开的那一小块
/// 能看见。窗口裁成组件矩形之后，它只在卡片顶边的两个圆角处露出一点，
/// 看起来就是「圆角处渗出来的白条」。
///
/// 为什么关不掉：`WS_CAPTION` 摘了（风格实测 0x94000000 = POPUP|VISIBLE|CLIPSIBLINGS）、
/// `DWMWA_NCRENDERING_POLICY=DISABLED`、`DwmExtendFrameIntoClientArea(0,0,0,0)`、
/// `DWMWA_SYSTEMBACKDROP_TYPE=NONE`、`DWMWA_BORDER_COLOR=NONE` 全部返回 Ok，
/// 也都用 `SWP_FRAMECHANGED` 重算了框，带子**照样在**（DWM 在窗口创建时按带标题栏
/// 的样子建过一帧，之后不再重建）。
///
/// 既然杀不掉，就把它挪出屏幕：窗口整体上移 TOP_CUT，渲染层再同步下移 TOP_CUT
/// （`#stage` 的 translate + 设计画布高度），卡片在屏幕上的位置一个像素都不动，
/// 而那条标题栏落在屏幕顶边之外。`FY_NOCUT=1` 可以关掉这一档做对照。
///
/// **和分辨率 / 缩放的关系**：这里用的是物理像素，而系统标题栏在放大显示时
/// 会跟着 DPI 长高（`SM_CYCAPTION` 按 `MulDiv(23, dpi, 96)` 缩放：100% → 23，
/// 125% → 29，150% → 35，200% → 46）。所以不能写死 26，否则在 150% 缩放的机器
/// 上带子还会剩 9px 露在屏幕顶边。真实值由 `measure_cut` 按主屏缩放算出来，
/// 再留 4px 余量。多切一点是安全的：多出来的那段在屏幕外，也不在窗口区域里。
pub const TOP_CUT_MIN: i32 = 26;

/// 系统标题栏在当前主屏缩放下的高度（物理像素），`SM_CYCAPTION` 在 96dpi 是 23。
/// 和系统一样按 DPI 等比换算，不额外依赖 `Win32_UI_HiDpi` 特性里的
/// `GetSystemMetricsForDpi`（为了这一个数让整个 windows crate 多编一遍不值）。
fn caption_height(win: &WebviewWindow) -> i32 {
    let scale = win
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| m.scale_factor())
        .or_else(|| win.scale_factor().ok())
        .unwrap_or(1.0);
    (23.0 * scale).ceil() as i32
}

/// 实际要上移多少（`FY_NOCUT=1` 时给 0，用于对照实验），由 `fill_screen` 算好存下。
static TOP_CUT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(TOP_CUT_MIN);

/// 已经定下来的上移量（`boot` 命令和设计画布计算都读这个，保证三处一致）。
pub fn top_cut() -> i32 {
    TOP_CUT.load(std::sync::atomic::Ordering::Relaxed)
}

/// 铺满整个屏幕（含任务栏区域）。坐标与抓屏底图完全对齐，
/// 毛玻璃才能一像素不差地贴到桌面内容上。
pub fn fill_screen(win: &WebviewWindow) -> tauri::Result<()> {
    // 必须用主屏：扩展屏在虚拟坐标里可能是负偏移，
    // 那样「光标坐标」和「窗口内坐标」就对不上，热区判定会整体偏移。
    let monitor = match win.primary_monitor()? {
        Some(m) => m,
        None => return Ok(()),
    };
    let pos = monitor.position();
    let size = monitor.size();
    // 顶边挪到屏幕外 cut 个像素，窗口相应长高 cut —— 底部仍然铺满。
    // 渲染层会把内容整体下移同样的距离（见 main.js 的 layoutStage / applyScale），
    // 所以卡片在屏幕上的位置不变。cut 按主屏缩放算，别的分辨率/DPI 也成立。
    let cut = if std::env::var_os("FY_NOCUT").is_some() {
        0
    } else {
        (caption_height(win) + 4).max(TOP_CUT_MIN)
    };
    TOP_CUT.store(cut, std::sync::atomic::Ordering::Relaxed);
    win.set_position(PhysicalPosition::new(pos.x, pos.y - cut))?;
    win.set_size(PhysicalSize::new(
        size.width,
        (size.height as i32 + cut).max(0) as u32,
    ))?;
    Ok(())
}

pub fn spawn_hit_guard(app: AppHandle) {
    std::thread::spawn(move || {
        // 主窗口句柄只解析一次：这个线程每 30ms 转一圈，没必要每次都查一遍窗口表。
        #[cfg(windows)]
        let main_hwnd = app
            .get_webview_window("main")
            .map(|w| crate::commands::hwnd_of(&w));
        // 控制中心 / 托盘菜单 / 独立弹窗同样会被 tao 把 WS_CAPTION 加回来（每次 show
        // / 激活都会按 window_state 重算一遍样式）。它们一有标题栏，DWM 就画 30px
        // 标题栏 + 四周 7px 边框，偏偏这几扇窗的内容是透明/圆角的，那圈白底就露出来了。
        #[cfg(windows)]
        let side_hwnds: Vec<(&'static str, isize)> = ["hub", "traypop", "dlg"]
            .into_iter()
            .filter_map(|l| {
                app.get_webview_window(l)
                    .map(|w| (l, crate::commands::hwnd_of(&w)))
            })
            .collect();
        #[cfg(windows)]
        let mut was_drag = false;

        loop {
            std::thread::sleep(std::time::Duration::from_millis(30));
            if crate::is_shutting_down() {
                return;
            }

            // 标题栏自愈：卡片顶边那条浅色横杠就是窗口标题栏从区域顶边露出来的
            // （高度正好是系统标题栏的 22~23px，颜色是 Mica 底 + 壁纸透过来的浅色）。
            // 启动时摘过一次，但窗口被激活 / 系统重算非客户区之后还会被加回来，
            // 表现就是「点一下组件顶边、或者拖一下，顶上浮出一条白条，然后一直留着」。
            // 这里每圈只做一次 GetWindowLongPtr 比对；真的回来了才去动窗口。
            #[cfg(windows)]
            if let Some(hwnd) = main_hwnd {
                if caption_back(hwnd) {
                    crate::desktop::log_launch("[window] 标题栏被系统加回来了，重新摘一次");
                    strip_caption(hwnd);
                }
            }

            // 侧窗（控制中心 / 托盘菜单）同理。一圈只是两次 GetWindowLongPtr，
            // 真的被加回来时才动窗口。
            #[cfg(windows)]
            for (label, hwnd) in &side_hwnds {
                if caption_back(*hwnd) {
                    crate::desktop::log_launch(&format!(
                        "[window] {label} 标题栏被系统加回来了，重新摘一次"
                    ));
                    strip_caption(*hwnd);
                    make_client_full(*hwnd);
                }
            }

            let state = app.state::<AppState>();

            // 拖拽真正开始的那一下量一遍矩形：白条基本都是在拖动时才被看见的，
            // 这一刻的几何最有参考价值（去重后一次拖拽最多写一行）。
            #[cfg(windows)]
            if let Some(hwnd) = main_hwnd {
                let dragging = crate::state::lock(&state.hit).drag;
                if dragging && !was_drag {
                    dump_frames(hwnd, "拖拽开始");
                }
                was_drag = dragging;
            }

            // 菜单有两种坐标系：主窗口里的卡片菜单按 getBoundingClientRect 上报（窗口内），
            // 托盘菜单住在独立小窗里、上报屏幕坐标。主窗口被 TOP_CUT 挪出屏幕后原点不再是 0，
            // 两种光标都要留着，按 HitState::menu_screen 选一种去比。
            #[cfg(windows)]
            let cursors = {
                let mut pt = POINT::default();
                if unsafe { GetCursorPos(&mut pt) }.is_err() {
                    None
                } else {
                    let sx = pt.x as f64;
                    let sy = pt.y as f64;
                    let mut ox = 0;
                    let mut oy = 0;
                    if let Some(hwnd) = main_hwnd {
                        let mut r = RECT::default();
                        if unsafe { GetWindowRect(HWND(hwnd as *mut _), &mut r) }.is_ok() {
                            ox = r.left;
                            oy = r.top;
                        }
                    }
                    Some(((sx, sy), (sx - ox as f64, sy - oy as f64)))
                }
            };
            #[cfg(not(windows))]
            let cursors: Option<((f64, f64), (f64, f64))> = None;

            let mut menu_outside = false;
            #[cfg(windows)]
            let mut drag_stuck = false;
            {
                let mut h = crate::state::lock(&state.hit);
                // 自绘菜单（卡片右键菜单 / 托盘菜单）开着时盯全局按键：点在菜单外就通知前端收起。
                // 点别的应用 / 任务栏 / 桌面空白时我们窗口收不到任何事件，前端全靠这一手。
                // 左右键都算：右键点菜单外面那一刻，桌面自己的右键菜单会同时弹出来，
                // 我们的菜单得让位（与 Windows 上其它软件的菜单行为一致）。
                #[cfg(windows)]
                if let Some((screen, local)) = cursors {
                    use windows::Win32::UI::Input::KeyboardAndMouse::{
                        GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
                    };
                    let lb = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
                    let rb = (unsafe { GetAsyncKeyState(VK_RBUTTON.0 as i32) } as u16 & 0x8000) != 0;
                    let down = lb || rb;
                    if let Some(rect) = h.menu {
                        let (x, y) = if h.menu_screen { screen } else { local };
                        let outside =
                            !(x >= rect[0] && x <= rect[2] && y >= rect[1] && y <= rect[3]);
                        if !h.menu_armed {
                            // 弹出菜单的那一下左键可能还没松，等一次抬起再开始判
                            if !down {
                                h.menu_armed = true;
                            }
                        } else if down && !h.last_down && outside {
                            h.menu = None;
                            menu_outside = true;
                        }
                    }
                    h.last_down = down;

                    // 拖拽兜底：pointerup 可能在窗口外（副屏、任务栏）松手时收不到，
                    // force 就会一直卡在整屏——窗口把整个桌面的点击都吃掉，看起来
                    // 就是「桌面卡死」。左键已经抬起 1.5 秒还没收到复位，就自己裁回去。
                    if h.drag {
                        if down {
                            h.drag_released = None;
                        } else {
                            let since =
                                *h.drag_released.get_or_insert_with(std::time::Instant::now);
                            if since.elapsed() > std::time::Duration::from_millis(1500) {
                                h.force = false;
                                h.drag = false;
                                h.drag_released = None;
                                drag_stuck = true;
                            }
                        }
                    } else {
                        h.drag_released = None;
                    }
                }
            }

            #[cfg(windows)]
            if drag_stuck {
                apply_window_region(&app, &state);
                crate::desktop::log_launch("[window] 拖拽 1.5s 未复位热区，已自动裁回组件区域");
            }

            if menu_outside {
                use tauri::Emitter;
                let _ = app.emit("menu:outside", ());
            }
        }
    });
}

/// 显示窗口但不激活它。
///
/// 开机自启时如果直接 show()，窗口会抢走前台焦点，把用户正在打的字顶掉。
/// 桌面层本来就不需要键盘焦点，所以统一用 SW_SHOWNOACTIVATE。
#[cfg(windows)]
pub fn show_no_activate(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
    unsafe {
        let _ = ShowWindow(windows::Win32::Foundation::HWND(hwnd as *mut _), SW_SHOWNOACTIVATE);
    }
}

#[cfg(not(windows))]
pub fn show_no_activate(_hwnd: isize) {}

/// 隐藏窗口。和 `show_no_activate` 一样直接走 Win32，不经 tao。
///
/// 必须绕过 `window.hide()`：tao 的可见性只是一个**内部标志**，真正的
/// `ShowWindow(SW_HIDE)` 要等标志发生变化才执行（`apply_diff` 里 diff 为空直接返回）。
/// 托盘菜单小窗是用 `show_no_activate` 显示的，tao 那边始终认为它「不可见」，
/// 再调 `hide()` 就等于空转——菜单会一直挂在屏幕上。
#[cfg(windows)]
pub fn hide_window(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    unsafe {
        let _ = ShowWindow(windows::Win32::Foundation::HWND(hwnd as *mut _), SW_HIDE);
    }
}

#[cfg(not(windows))]
pub fn hide_window(_hwnd: isize) {}

/// 显示并激活窗口 —— 全程 Win32，**不经过 tao**。
///
/// 为什么不能直接用 `window.show()`：tao 的 `set_visible` 走
/// `WindowState::set_window_flags` → `apply_diff`，那里按
/// `to_window_styles()` 把样式整份重写一遍；而 `to_window_styles()`
/// 对非 CHILD 窗口**无条件**先加上 `WS_CAPTION | WS_SYSMENU`
/// （tao-0.37.2 `window_state.rs:241`，只有 `CHILD` 才在 268~271 行摘掉）。
/// 也就是说 `decorations:false` 只是把 `WS_THICKFRAME` 拿掉了，标题栏从没真删过：
/// 每次 `show()` 都在我们刚摘干净之后把 `WS_CAPTION` 写回去，紧接着
/// `SetWindowPos(SWP_FRAMECHANGED)` + `ShowWindow`。
///
/// 绕开 tao 仍然值得：它会在每次 show / hide / unminimize 时把样式整份写回去，
/// 让样式在「已摘干净」和「带标题栏」之间来回跳，白白引起 DWM 重算和闪烁。
/// 但**这并不能消掉那条浅蓝带子**：实测控制中心 `visible:false`、第一次显示时样式
/// 已经是 `WS_POPUP`，带子照样在，还带着窗口标题文字 —— DWM 是在 `CreateWindowEx`
/// 那一刻按 styles 建好帧的，之后改样式/改 DWM 属性都换不掉（见 `TOP_CUT` 的注释）。
/// 对浮动的侧窗，解法是别露出那一块：窗口尺寸贴合内容、让不透明内容盖住它
/// （托盘菜单和独立弹窗小窗都是这么做的），或者像主窗口那样把它挪出屏幕。
///
/// 代价：tao 那边的 VISIBLE / MINIMIZED 标志永远停在 false，判断可见性必须用
/// `is_visible()`（它查的是 `IsWindowVisible`），最小化也要走 `minimize_window`。
#[cfg(windows)]
pub fn show_and_activate(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    let h = HWND(hwnd as *mut _);
    unsafe {
        if IsIconic(h).as_bool() {
            // 最小化过：SW_RESTORE 顺手还原并激活
            let _ = ShowWindow(h, SW_RESTORE);
        } else {
            // SW_SHOW 会激活窗口，键盘输入才进得来
            let _ = ShowWindow(h, SW_SHOW);
        }
        // 托盘点击 / 二次启动通常已经给了前台权限；拿不到时补一次 BringWindowToTop，
        // 最差情况窗口只是没抢到焦点，内容照常可见。
        if !SetForegroundWindow(h).as_bool() {
            let _ = BringWindowToTop(h);
            let _ = SetForegroundWindow(h);
        }
    }
}

#[cfg(not(windows))]
pub fn show_and_activate(_hwnd: isize) {}

/// 最小化，同样绕开 tao（理由见 `show_and_activate`）。
#[cfg(windows)]
pub fn minimize_window(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_MINIMIZE};
    unsafe {
        let _ = ShowWindow(HWND(hwnd as *mut _), SW_MINIMIZE);
    }
}

#[cfg(not(windows))]
pub fn minimize_window(_hwnd: isize) {}

/// 量一遍「窗口 / 客户区 / WebView2 子窗口」三者的真实矩形，写进 launch.log。
///
/// 「组件顶边那条白条」排到现在，卡片 CSS（inset 高光、sheen、描边）、
/// `WS_CAPTION`、DWM 非客户区、窗口区域外扩都逐一排除了，还剩下的高频嫌疑
/// 只有一个：**WebView2 子窗口没有铺满窗口**。顶上留一条谁也画不到的带子，
/// DWM 就一直把上一帧的像素留在那里——卡片挪走了它还留在旧位置，
/// 只在区域盖到窗口最顶上（顶排卡片、拖拽整窗）时才露出来。
///
/// 这条日志把三个矩形并排打出来，谁短了、短了多少一眼就能看出来；
/// 后面那句「症状」是给人看的结论，正常时不会出现。
///
/// 只在内容变化时才写日志（`LAST` 去重），所以可以在激活、拖拽、区域变化处随便调。
#[cfg(windows)]
pub fn dump_frames(hwnd: isize, tag: &str) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindow, GetWindowLongPtrW, GetWindowRect, GWL_EXSTYLE, GWL_STYLE, GW_CHILD,
        GW_HWNDNEXT,
    };

    let h = HWND(hwnd as *mut _);
    let mut wr = RECT::default();
    let mut cr = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut wr);
        let _ = GetClientRect(h, &mut cr);
    }
    if wr.right == wr.left || wr.bottom == wr.top {
        return;
    }
    let ww = wr.right - wr.left;
    let wh = wr.bottom - wr.top;
    let cw = cr.right - cr.left;
    let ch = cr.bottom - cr.top;

    // 风格 / 扩展风格也打出来：WS_EX_LAYERED(0x80000) 在不在，决定「页面透明的地方
    // 到底露出桌面、还是露出窗口自己的底色」——顶部那条浅蓝色带子就卡在这个区别上。
    let style = unsafe { GetWindowLongPtrW(h, GWL_STYLE) } as u32;
    let ex = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;

    let mut line = format!(
        "[window] {tag} 窗口 {ww}x{wh}@({},{}) 客户区 {cw}x{ch} 风格 0x{style:08X} 扩展 0x{ex:08X}{}",
        wr.left,
        wr.top,
        if ex & 0x0008_0000 != 0 { "(分层)" } else { "" }
    );

    // 子窗口逐个量（WebView2 只有一个；多列几个只为万一冒出别的子窗口）
    let mut child = unsafe { GetWindow(h, GW_CHILD) }.ok().filter(|c| !c.0.is_null());
    let mut n = 0;
    let mut worst: Option<(i32, i32, i32, i32)> = None; // (dx, dy, dw, dh)
    while let Some(c) = child {
        let mut r = RECT::default();
        if unsafe { GetWindowRect(c, &mut r) }.is_ok() {
            let (dx, dy) = (r.left - wr.left, r.top - wr.top);
            let (dw, dh) = (r.right - r.left, r.bottom - r.top);
            line.push_str(&format!(" 子{n} {dw}x{dh}@({dx},{dy})"));
            worst = Some((dx, dy, cw - dw, ch - dh));
        }
        n += 1;
        if n >= 4 {
            break;
        }
        child = unsafe { GetWindow(c, GW_HWNDNEXT) }.ok().filter(|c| !c.0.is_null());
    }

    // DWM 眼里的窗口框（含阴影保留量）：和 GetWindowRect 差一圈 = 有非客户区
    let mut ef = RECT::default();
    let got = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ef as *mut _ as *mut core::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if got.is_ok() {
        line.push_str(&format!(
            " dwm {}x{}@({},{})",
            ef.right - ef.left,
            ef.bottom - ef.top,
            ef.left,
            ef.top
        ));
    }

    if let Some((dx, dy, dw, dh)) = worst {
        if dy > 1 || dh.abs() > 1 || dw.abs() > 1 || dx > 1 {
            line.push_str(&format!(
                "\n[window] 症状：WebView2 没盖住窗口（偏 {dx},{dy}，少 {dw}x{dh}）——顶上那条白条就是这块没人画的残留"
            ));
        }
    }

    use std::sync::Mutex;
    static LAST: Mutex<String> = Mutex::new(String::new());
    // tag（启动/激活/失活/拖拽开始）只用于日志可读性，不能进去重键：
    // 否则每次焦点切换 tag 都变，下面的去重永远不生效，launch.log 会一直增长。
    let key = line
        .strip_prefix(&format!("[window] {tag} "))
        .unwrap_or(&line)
        .to_string();
    if let Ok(mut last) = LAST.lock() {
        if *last == key {
            return;
        }
        *last = key;
    }
    crate::desktop::log_launch(&line);
}

#[cfg(not(windows))]
pub fn dump_frames(_hwnd: isize, _tag: &str) {}

/// 临时置顶（自检截图、托盘菜单展开时用）。
///
/// 调用方必须**先**把窗口的 `always_on_bottom` 关掉：tao 在 `WM_WINDOWPOSCHANGING`
/// 里会把任何 z-order 请求改写成 `HWND_BOTTOM`，标志还在时这一步抬不上去。
#[cfg(windows)]
pub fn raise_temporarily(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };
    unsafe {
        let _ = SetWindowPos(
            windows::Win32::Foundation::HWND(hwnd as *mut _),
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// 放回桌面层
#[cfg(windows)]
pub fn restore_to_desktop(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };
    unsafe {
        let _ = SetWindowPos(
            windows::Win32::Foundation::HWND(hwnd as *mut _),
            Some(HWND_BOTTOM),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

#[cfg(not(windows))]
pub fn raise_temporarily(_hwnd: isize) {}

#[cfg(not(windows))]
pub fn restore_to_desktop(_hwnd: isize) {}

#[cfg(windows)]
pub fn is_visible(hwnd: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
    unsafe { IsWindowVisible(windows::Win32::Foundation::HWND(hwnd as *mut _)).as_bool() }
}

#[cfg(not(windows))]
pub fn is_visible(_hwnd: isize) -> bool {
    false
}

/// 这扇窗是不是当前前台窗口。tao 的 `is_focused()` 查的是它自己的焦点状态，
/// 而侧窗是用 Win32 显示/激活的，那边记不到，所以统一问系统。
#[cfg(windows)]
pub fn is_foreground(hwnd: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    unsafe { GetForegroundWindow() == HWND(hwnd as *mut _) }
}

#[cfg(not(windows))]
pub fn is_foreground(_hwnd: isize) -> bool {
    false
}

/// 前端就绪看门狗。
///
/// 窗口已经不再依赖前端来显示（见 `setup` 里的即时 `show_no_activate`），
/// 这里守的是另一件事：前端到点还没跑到 `ui_ready`，说明渲染层卡住或崩了，
/// 此时把耗时和窗口状态打进日志——否则用户只会说「桌面上什么都没有」，
/// 而日志里一片干净，根本无从下手。
pub fn spawn_show_watchdog(app: AppHandle, delay_ms: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        if crate::UI_READY.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let ms = crate::BORN
            .get()
            .map(|t| t.elapsed().as_millis())
            .unwrap_or(delay_ms as u128);
        eprintln!("[window] 看门狗：+{ms}ms 前端仍未就绪（渲染层可能卡住或报错）");

        // 兜一手：万一窗口因为别的原因被藏了，这里补一次显示
        if let Some(win) = app.get_webview_window("main") {
            let hwnd = crate::commands::hwnd_of(&win);
            if !is_visible(hwnd) {
                eprintln!("[window] 看门狗：窗口不可见，强制显示");
                show_no_activate(hwnd);
            }
        }
    });
}

/// 单实例互斥体句柄。活到进程结束（或退出流程里显式释放）。
///
/// `HANDLE` 内部是裸指针，不实现 Send/Sync，放不进 static；
/// 这里包一层并显式声明「跨线程使用是安全的」——它只是个内核对象句柄，
/// 只在退出时被 CloseHandle 一次。
#[cfg(windows)]
struct MutexHandle(windows::Win32::Foundation::HANDLE);
#[cfg(windows)]
unsafe impl Send for MutexHandle {}
#[cfg(windows)]
unsafe impl Sync for MutexHandle {}

#[cfg(windows)]
static INSTANCE: std::sync::OnceLock<MutexHandle> = std::sync::OnceLock::new();

/// 单实例检测。用命名互斥体，第二次启动直接退出。
///
/// 多开会同时写同一份 config.json，两组窗口叠在同一块屏幕上，
/// 用户点哪张卡片都可能落到上面那个实例的窗口里，表现就是「点了没反应」
/// 或者「配置自己变回去了」。
#[cfg(windows)]
pub fn already_running() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    unsafe {
        // bInitialOwner = true：创建即持有，进程退出时系统自动释放
        let h = CreateMutexW(None, true, w!("Local\\fy-desktop-single-instance"));
        match h {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = windows::Win32::Foundation::CloseHandle(handle);
                    return true;
                }
                // 句柄按真实类型存下来（以前存成 usize，将来若加了主动释放路径，
                // 类型对不上就容易漏关或重复关）。退出时由 release_single_instance 关。
                let _ = INSTANCE.set(MutexHandle(handle));
                false
            }
            Err(e) => {
                // 建不出互斥体时保持「允许启动」：把用户挡在门外比多开更糟。
                // 这条日志是排查「为什么能开两个」的唯一线索。
                eprintln!("[window] 单实例互斥体创建失败，本次不阻止多开：{e}");
                false
            }
        }
    }
}

/// 主动放掉单实例互斥体（退出流程用）。进程自然退出时系统也会回收，
/// 这里显式关一次，便于自检/重启场景下马上能再起来。
#[cfg(windows)]
pub fn release_single_instance() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RELEASED: AtomicBool = AtomicBool::new(false);

    // `begin_shutdown` 声称幂等，但 `CloseHandle` 对同一个句柄第二次调用会失败；
    // 若句柄值已被系统复用，那一次失败反倒会误关别的内核对象。用一次性开关挡住。
    if RELEASED.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(h) = INSTANCE.get() {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(h.0);
        }
    }
}

#[cfg(not(windows))]
pub fn already_running() -> bool {
    false
}

#[cfg(not(windows))]
pub fn release_single_instance() {}

/// 二次启动时，通知已经在跑的那个实例「把控制中心打开」。
///
/// 用命名事件而不是给窗口发消息：Tauri 的窗口类名由 tao 生成、不对外承诺，
/// `FindWindowW` 找不到稳定目标；命名事件是内核对象，两边各自 Create / Open
/// 就行，也不用关心窗口是否已经建好。
#[cfg(windows)]
pub fn signal_open_hub() {
    use windows::core::w;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};

    unsafe {
        match OpenEventW(EVENT_MODIFY_STATE, false, w!("Local\\fy-desktop-open-hub")) {
            Ok(h) => {
                let _ = SetEvent(h);
                let _ = CloseHandle(h);
            }
            // 对方还没走到监听的挂载点（或已经退出）：静默放弃，
            // 用户再点一次快捷方式即可，不必拿一个弹窗打扰他
            Err(_) => eprintln!("[window] 已有实例没在监听，本次启动直接退出"),
        }
    }
}

/// 监听「打开控制中心」信号。只在主实例里挂一次。
///
/// 事件用 auto-reset：一次 SetEvent 唤醒一次等待，连续点几次快捷方式
/// 只会把控制中心拉起/聚焦一次，不会排队。
#[cfg(windows)]
pub fn watch_open_hub<F: Fn() + Send + 'static>(f: F) {
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, WAIT_FAILED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    std::thread::spawn(move || unsafe {
        let h = match CreateEventW(None, false, false, w!("Local\\fy-desktop-open-hub")) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("[window] 创建「打开控制中心」事件失败：{e}");
                return;
            }
        };
        loop {
            if crate::is_shutting_down() {
                break;
            }
            // 500ms 超时只为让线程能感知退出；正常路径是事件一到就返回
            let r = WaitForSingleObject(h, 500);
            if r == WAIT_OBJECT_0 {
                f();
            } else if r == WAIT_FAILED {
                break;
            }
        }
        let _ = CloseHandle(h);
    });
}

#[cfg(not(windows))]
pub fn signal_open_hub() {}

#[cfg(not(windows))]
pub fn watch_open_hub<F: Fn() + Send + 'static>(_f: F) {}

/// 前端把热区上报上来（物理像素）。窗口铺满主屏，所以等价于屏幕坐标。
///
/// `paint` 是「只画不收鼠标」的矩形（toast 一类临时浮层）：窗口被裁成区域窗口后，
/// 没报上来的部分会被整块裁掉，所以看得见的东西必须跟着一起报。
pub fn set_regions(
    state: &AppState,
    rects: Vec<[f64; 4]>,
    paint: Vec<[f64; 4]>,
    force: bool,
    drag: bool,
) {
    if let Ok(mut h) = state.hit.lock() {
        h.regions = rects;
        h.paint = paint;
        h.force = force;
        h.drag = force && drag;
        if !h.drag {
            h.drag_released = None;
        }
    }
}

/// 摘掉窗口的标题栏（caption）样式。
///
/// `decorations: false` 在 Windows 上只摘掉了可拖拽边框，`WS_CAPTION` 还在：
/// 实测主窗口样式是 `0x14CB0000` = `WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX |
/// WS_MAXIMIZEBOX | WS_VISIBLE | WS_CLIPSIBLINGS`，等于一个「有完整标题栏、
/// 只是拉不动边框」的窗口。
///
/// 铺满全屏时这个标题栏看不出来（它正好压在屏幕最顶上，被当成屏幕边缘）；
/// 可窗口被裁成区域之后，标题栏就只能从区域矩形里露头——**窗口一被激活
/// （点组件、点别的窗口再点回来、点桌面再点回来），区域顶边就浮出一条白条，
/// 右上角还能看到最小化 / 最大化 / 关闭三个按钮**。WebView 层不重画那一块，
/// 白条就一直留着，直到碰巧有一次重绘才消失，这就是「层级一变就冒白条」。
///
/// 修法是彻底不要非客户区：清掉 caption 一族样式、补上 `WS_POPUP`，再用
/// `SWP_FRAMECHANGED` 让系统重算一次非客户区。窗口依旧铺满全屏、依旧在桌面层。
/// 窗口样式里还有没有「标题栏那一族」的位。
///
/// 只读一次 `GWL_STYLE`，不碰窗口——给 `spawn_hit_guard` 的自愈检查用：
/// 安静的时候这一圈就是一次 GetWindowLongPtr，不会让 DWM 重算任何东西。
#[cfg(windows)]
fn caption_back(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, GWL_STYLE, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU,
        WS_THICKFRAME,
    };

    let style = unsafe { GetWindowLongPtrW(HWND(hwnd as *mut _), GWL_STYLE) } as u32;
    let kill = WS_CAPTION.0
        | WS_THICKFRAME.0
        | WS_SYSMENU.0
        | WS_MINIMIZEBOX.0
        | WS_MAXIMIZEBOX.0;
    style & kill != 0
}

#[cfg(not(windows))]
fn caption_back(_hwnd: isize) -> bool {
    false
}

#[cfg(windows)]
pub fn strip_caption(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_CAPTION, WS_MAXIMIZEBOX,
        WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };

    let h = HWND(hwnd as *mut _);
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        let kill = WS_CAPTION.0
            | WS_THICKFRAME.0
            | WS_SYSMENU.0
            | WS_MINIMIZEBOX.0
            | WS_MAXIMIZEBOX.0;
        let want = (style & !kill) | WS_POPUP.0;
        if want == style {
            crate::desktop::log_launch(&format!("[window] 标题栏已干净 0x{style:08X}"));
            return;
        }
        // 改样式不会自己生效，必须 SWP_FRAMECHANGED 让系统把非客户区重算一遍
        SetWindowLongPtrW(h, GWL_STYLE, want as isize);
        let _ = SetWindowPos(
            h,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let msg = format!("[window] 去掉标题栏：0x{style:08X} → 0x{want:08X}");
        println!("{msg}");
        crate::desktop::log_launch(&msg);
    }
}

#[cfg(not(windows))]
pub fn strip_caption(_hwnd: isize) {}

/// 侧窗专用：接管 `WM_NCCALCSIZE`，让客户区覆盖整个窗口。
///
/// 光摘 `WS_CAPTION` 不够：DWM 在 `CreateWindowEx` 时就已经按当时的样式建好了帧，
/// 那层标题栏/边框是烘焙进去的，之后改样式或 DWM 属性都去不掉（见本文件顶部注释）。
/// 标准无边框窗口的做法就是 subclass 窗口过程，在 `WM_NCCALCSIZE` 返回 0，
/// 让系统别再预留非客户区。这样 WebView 能画满整个窗口，CSS 圆角仍然决定形状，
/// 不需要对窗口做任何固定裁剪。
#[cfg(windows)]
pub fn make_client_full(hwnd: isize) {
    use std::sync::Mutex;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos,
        GWLP_WNDPROC, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        WM_NCCALCSIZE, WNDPROC,
    };

    static PROCS: Mutex<Vec<(isize, WNDPROC, isize)>> = Mutex::new(Vec::new());
    static NCC_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    unsafe extern "system" fn side_proc(
        h: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCCALCSIZE && wparam.0 != 0 {
            if NCC_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 3 {
                let msg = format!("[window] 侧窗 WM_NCCALCSIZE 已接管 hwnd={:x}", h.0 as isize);
                eprintln!("{msg}");
                crate::desktop::log_launch(&msg);
            }
            return LRESULT(0);
        }
        let key = h.0 as isize;
        let prev = PROCS
            .lock()
            .ok()
            .and_then(|g| g.iter().find(|(k, _, _)| *k == key).map(|(_, p, _)| *p));
        match prev {
            Some(p) => CallWindowProcW(p, h, msg, wparam, lparam),
            None => DefWindowProcW(h, msg, wparam, lparam),
        }
    }

    let h = HWND(hwnd as *mut _);
    let key = hwnd;
    unsafe {
        let new: WNDPROC = Some(side_proc);
        let new_raw: isize = std::mem::transmute(new);
        let current = GetWindowLongPtrW(h, GWLP_WNDPROC);
        // tao 在 set_size / 激活时可能重新设置 WNDPROC，发现被覆盖就重新挂。
        let already = PROCS
            .lock()
            .map(|g| g.iter().any(|(k, _, ours)| *k == key && *ours == current))
            .unwrap_or(false);
        if already {
            return;
        }
        let prev: WNDPROC = if current == new_raw {
            // 已经是自己的过程但记录丢了：别把ours当prev，否则会递归。
            PROCS
                .lock()
                .ok()
                .and_then(|g| g.iter().find(|(k, _, _)| *k == key).map(|(_, p, _)| *p))
                .unwrap_or(None)
        } else {
            std::mem::transmute(current)
        };
        if let Ok(mut g) = PROCS.lock() {
            g.retain(|(k, _, _)| *k != key);
            g.push((key, prev, new_raw));
        }
        SetWindowLongPtrW(h, GWLP_WNDPROC, new_raw);
        let msg = format!("[window] 侧窗 subclass 安装/刷新 hwnd={hwnd:x}");
        eprintln!("{msg}");
        crate::desktop::log_launch(&msg);
        let _ = SetWindowPos(
            h,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

#[cfg(not(windows))]
pub fn make_client_full(_hwnd: isize) {}

/// 关掉 DWM 给窗口画的非客户区（标题栏 / 边框 / 圆角）。
///
/// **卡片顶边那条白条就是没关 NC 渲染造成的**：窗口被激活时 DWM 会在窗口顶部
/// 画一条 22~23px 的标题栏（浅色底，左上角是窗口标题 "fy-desktop"，最上面还有
/// 一条强调色细边）。窗口铺满全屏时它压在屏幕顶边看不出来；一旦用 `SetWindowRgn`
/// 把窗口裁成卡片形状，它就只剩卡片顶边那一块露在外面 —— 也就是「组件顶边白条」。
/// 摘 `WS_CAPTION` 挡不住它：那是在改窗口样式，而这条带子是 DWM 的 NC 渲染。
///
/// 三个属性都要设，且**设完必须 `SWP_FRAMECHANGED`**：DWM 只在窗口框需要重算时
/// 才去读 `DWMWA_NCRENDERING_POLICY`，光设属性不改位置/大小的话它不会重新生成
/// 那一帧——之前只设属性、靠启动时那次 `strip_caption` 的 FRAMECHANGED，
/// 顺序反了，所以 `nc=Ok(())` 却依然有带子。
///
/// `verbose` 只控制是否写日志：启动、激活时各写一次够用，别每圈都写。
#[cfg(windows)]
pub(crate) fn strip_dwm_frame(hwnd: isize, verbose: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
        DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE, DWMNCRP_DISABLED,
        DWMWCP_DONOTROUND, DWMWINDOWATTRIBUTE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    };

    // 和 Win32 的 MARGINS 同布局；crate 把 MARGINS 放在 Win32::UI::Controls 里，
    // 为了这一处不出一个结构体去多开整个 Controls 特性，本地声明一份。
    #[repr(C)]
    struct Margins {
        cx_left: i32,
        cy_top: i32,
        cx_right: i32,
        cy_bottom: i32,
    }

    let h = HWND(hwnd as *mut _);
    let border = DWMWA_COLOR_NONE;
    let corner = DWMWCP_DONOTROUND;
    let policy = DWMNCRP_DISABLED;
    // DWMWA_SYSTEMBACKDROP_TYPE(38) = DWMSBT_NONE(1)：把系统的 Mica / 亚克力背板关掉。
    // 实测窗口顶部 22px 里有一套浅蓝色（167,192,224）——同一张卡片底角是干净的，
    // 说明它画在客户区边缘而不是卡片里；Tauri 的透明窗口会带上系统背板，背板颜色
    // 是整套壁纸的模糊平均色，正好就是这种浅蓝。用常量字面量而不是具名常量，
    // 免得不同 windows crate 版本里这个枚举还没生成。
    let backdrop = 1i32;
    // tao 建透明窗口时调过 DwmEnableBlurBehindWindow（空区域 = 整窗逐像素透明，
    // 见 tao-0.37.2 的 on_create）。副作用是 DWM 会把客户区边缘当成「玻璃框」来画：
    // 窗口顶部 22px 那条浅蓝色带子就是它。把扩展边框收成 0 边距，DWM 就不再往
    // 客户区里画框；逐像素透明由 blur-behind 那一份继续负责。
    // 万一收掉之后卡片圆角变成黑楔形，用 FY_KEEPFRAME=1 原样跑（不必重编）对比。
    let keep_frame = std::env::var_os("FY_KEEPFRAME").is_some();
    unsafe {
        let margins = Margins {
            cx_left: 0,
            cy_top: 0,
            cx_right: 0,
            cy_bottom: 0,
        };
        let rf = if keep_frame {
            None
        } else {
            Some(DwmExtendFrameIntoClientArea(
                h,
                &margins as *const Margins as *const _,
            ))
        };
        // FY_NOBLUR=1：连 tao 的 DwmEnableBlurBehindWindow 也一并关掉。
        // 这是判断「带子到底出自扩展边框还是 blur-behind」的那一刀——两者都关掉
        // 之后圆角还发白，就说明它根本不在这个窗口里。
        let no_blur = std::env::var_os("FY_NOBLUR").is_some();
        let rbl = if no_blur {
            use windows::Win32::Graphics::Dwm::{
                DwmEnableBlurBehindWindow, DWM_BLURBEHIND, DWM_BB_ENABLE,
            };
            let bb = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE,
                fEnable: windows::core::BOOL(0),
                hRgnBlur: Default::default(),
                fTransitionOnMaximized: windows::core::BOOL(0),
            };
            Some(DwmEnableBlurBehindWindow(h, &bb))
        } else {
            None
        };
        let rn = DwmSetWindowAttribute(
            h,
            DWMWA_NCRENDERING_POLICY,
            &policy as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&policy) as u32,
        );
        let rbd = DwmSetWindowAttribute(
            h,
            DWMWINDOWATTRIBUTE(38),
            &backdrop as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&backdrop) as u32,
        );
        let rb = DwmSetWindowAttribute(
            h,
            DWMWA_BORDER_COLOR,
            &border as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let rc = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&corner) as u32,
        );
        // 让 DWM 真的按新策略重算一次窗口框（否则属性只是记下来，画面上不动）
        let _ = SetWindowPos(
            h,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        if verbose {
            // 0x80070057（E_INVALIDARG）= 当前系统不认识这个属性，那条带子就还在。
            crate::desktop::log_launch(&format!(
                "[window] DWM 非客户区：frame={:?} blur={rbl:?} nc={rn:?} backdrop={rbd:?} border={rb:?} corner={rc:?}",
                if keep_frame { "保持(环境变量)".to_string() } else { format!("{rf:?}") }
            ));
        }
    }
}

/// 重新压一遍 DWM 的非客户区设置。
///
/// 窗口每次被激活，系统都会按「激活态」再渲染一次 NC——标题栏就是这么回来的。
/// 所以激活时调一次（不写日志），启动时由 `apply_window_region` 带日志调一次。
#[cfg(windows)]
pub fn reassert_dwm_frame(hwnd: isize) {
    strip_dwm_frame(hwnd, false);
}

#[cfg(not(windows))]
pub fn reassert_dwm_frame(_hwnd: isize) {}

/// 屏幕坐标的热区 → 窗口内的区域矩形（物理像素）。
///
/// 只做坐标平移、阴影外扩和窗口裁剪，不碰窗口句柄，便于单测。
fn window_rects(
    rects: &[[f64; 4]],
    origin: (i32, i32),
    size: PhysicalSize<u32>,
    pad: i32,
) -> Vec<[i32; 4]> {
    let (ox, oy) = (origin.0 as f64, origin.1 as f64);
    let (w, h) = (size.width as i32, size.height as i32);
    let mut list: Vec<[i32; 4]> = Vec::new();
    for r in rects {
        let x0 = ((r[0] - ox).round() as i32 - pad).max(0);
        let y0 = ((r[1] - oy).round() as i32 - pad).max(0);
        let x1 = ((r[2] - ox).round() as i32 + pad).min(w);
        let y1 = ((r[3] - oy).round() as i32 + pad).min(h);
        if x1 > x0 && y1 > y0 {
            list.push([x0, y0, x1, y1]);
        }
    }
    // 排序只为了缓存比对稳定：并集和顺序无关
    list.sort_unstable();
    list.dedup();
    list
}

/// 把主窗口裁成「只覆盖真正画了东西的地方」。
///
/// 铺满全屏的透明窗口会一直挂在 DWM 的合成树上：下面放全屏视频时，视频回不到
/// 硬件叠加层，只能每帧走 GPU 合成，机器一忙就掉帧。裁成组件矩形的并集之后，
/// 空白处根本不属于这个窗口，桌面和视频照旧直接扫描输出。
///
/// 附带的好处：区域外的点击天然落到桌面，不再需要用 `WS_EX_LAYERED` 做穿透——
/// 那个样式和窗口区域一起用会在窗口顶部漏出一条浅色横杠（用户看到的「白框」）。
///
/// `force`（编辑、拖拽、文件拖入）时恢复整窗——这些交互本来就要接管鼠标，
/// 而且拖动过程中卡片会跑到任何位置，跟着裁反而会把自己裁掉。
#[cfg(windows)]
pub fn apply_window_region(app: &AppHandle, state: &AppState) {
    use windows::Win32::Foundation::HWND;

    // 出问题时先在命令行设 FY_REGION_OFF=1 跑一次：整窗恢复，用来确认
    // 症状是不是区域窗口带来的（对比截图时也用得上）。
    if std::env::var_os("FY_REGION_OFF").is_some() {
        return;
    }

    let Some(win) = app.get_webview_window("main") else {
        return;
    };

    let (rects, force) = {
        let h = crate::state::lock(&state.hit);
        let mut all = h.regions.clone();
        all.extend_from_slice(&h.paint);
        (all, h.force)
    };

    // None = 整窗（清掉区域）；Some(list) = 只保留这些矩形（空表示什么都不留）
    let outer = win.outer_size().unwrap_or(PhysicalSize::new(0, 0));
    let target: Option<Vec<[i32; 4]>> = if force {
        None
    } else {
        let size = outer;
        if size.width == 0 || size.height == 0 {
            // 量不出窗口尺寸时别裁：一个空区域等于把窗口整个抹掉
            return;
        }
        // 不再统一外扩：外扩出来的那圈虽然能画出阴影，但也会把旁边桌面的
        // 点击一起吃掉。需要留阴影的浮层（菜单 / toast）由前端自己把外扩算进矩形。
        // 排「顶部那条浅色横杠」时可以用 FY_REGION_PAD=44 现场把外扩加回来对比，不必重编。
        let pad = std::env::var("FY_REGION_PAD")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let top_min = std::env::var("FY_REGION_TOPMIN")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .unwrap_or(0);
        // 前端报上来的矩形是**窗口内**物理坐标（getBoundingClientRect × dpr），
        // 不是屏幕坐标。窗口顶边被挪到屏幕外 TOP_CUT 之后原点不再是 (0,0)，
        // 这里若再减一遍原点，整片区域会跟着窗口一起偏 26px（卡片顶边被切掉、
        // 卡片下面多出 26px 桌面）。所以要传零原点。
        let list: Vec<[i32; 4]> = window_rects(&rects, (0, 0), size, pad)
            .into_iter()
            .filter_map(|r| {
                let y0 = r[1].max(top_min);
                (r[3] > y0).then_some([r[0], y0, r[2], r[3]])
            })
            .collect();
        if !rects.is_empty() && list.is_empty() {
            // 报了热区却一个都落不进窗口：多半是窗口刚挪过屏、坐标还没对上。
            // 宁可这一轮不动，也不要把窗口裁空（裁空后它连自己都点不到）。
            return;
        }
        Some(list)
    };

    // 和上一次一样就别碰窗口：SetWindowRgn 每次都让 DWM 重算一遍合成
    if crate::state::lock(&state.hit).applied == target {
        return;
    }

    // bredraw 一律传 false：区域一变就让系统同步重画，透明窗口会先被抹上一层
    // 不透明底色、等 WebView 呈现过来才恢复（肉眼就是边缘闪一下）。
    // 交给 DWM 按下一帧合成，反而没有这一帧。
    let hwnd = HWND(crate::commands::hwnd_of(&win) as *mut _);

    // NC 渲染是窗口级属性，第一次动手时清一次就够（之后的激活由 reassert_dwm_frame 负责）
    // NC 渲染是窗口级属性：按 hwnd 记，窗口重建后还能再清一次。
    static FRAME_STRIPPED: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());
    let raw = crate::commands::hwnd_of(&win);
    let need = match FRAME_STRIPPED.lock() {
        Ok(mut done) if !done.contains(&raw) => {
            done.push(raw);
            true
        }
        _ => false,
    };
    if need {
        strip_dwm_frame(raw, true);
    }
    let ok = unsafe {
        match &target {
            // 整窗。这里**不用** `SetWindowRgn(hwnd, None)`：形状从「几个矩形」
            // 一步变成「没有形状」时，DWM 只把新补进来的那一块当作增量合成，
            // 形状外那些从来没被合成过的旧像素不会重算——「组件顶边那条白条」
            // 就是它们。改成「先缩 1px 的矩形、再整窗矩形」，形状连续变两次，
            // 整块窗口才会重走一遍合成。
            None => {
                let (w, h) = (outer.width as i32, outer.height as i32);
                if w > 2 && h > 2 {
                    let pre = CreateRectRgn(1, 1, w - 1, h - 1);
                    if !pre.0.is_null() && SetWindowRgn(hwnd, Some(pre), false) == 0 {
                        let _ = DeleteObject(HGDIOBJ(pre.0));
                    }
                }
                if w <= 0 || h <= 0 {
                    SetWindowRgn(hwnd, None, false) != 0
                } else {
                    let full = CreateRectRgn(0, 0, w, h);
                    if full.0.is_null() {
                        false
                    } else if SetWindowRgn(hwnd, Some(full), false) != 0 {
                        true
                    } else {
                        let _ = DeleteObject(HGDIOBJ(full.0));
                        false
                    }
                }
            }
            Some(list) => {
                let region = CreateRectRgn(0, 0, 0, 0);
                if region.0.is_null() {
                    return;
                }
                for r in list {
                    let part = CreateRectRgn(r[0], r[1], r[2], r[3]);
                    if part.0.is_null() {
                        continue;
                    }
                    CombineRgn(Some(region), Some(region), Some(part), RGN_OR);
                    let _ = DeleteObject(HGDIOBJ(part.0));
                }
                // 成功时区域的所有权交给窗口，失败时还在我们手里
                if SetWindowRgn(hwnd, Some(region), false) != 0 {
                    true
                } else {
                    let _ = DeleteObject(HGDIOBJ(region.0));
                    false
                }
            }
        }
    };

    if !ok {
        eprintln!("[window] 设置窗口区域失败，保持原样");
        return;
    }

    // 形状改完，让窗口和 WebView 子窗口立刻整块走一遍重画（RDW_UPDATENOW = 同步）。
    // 不带 RDW_ERASE：透明窗口被擦背景会先闪一层不透明底色。
    unsafe {
        let _ = RedrawWindow(
            Some(hwnd),
            None,
            None,
            RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
        );
    }


    // 排「视频还卡」时先看这一行：区域块数是不是真的跟着布局变了
    if std::env::var_os("FY_REGION_TRACE").is_some() {
        match &target {
            None => eprintln!("[window] 区域：整窗（force）"),
            Some(list) => {
                let area: i64 = list
                    .iter()
                    .map(|r| (r[2] - r[0]) as i64 * (r[3] - r[1]) as i64)
                    .sum();
                let rects: Vec<String> = list
                    .iter()
                    .take(8)
                    .map(|r| format!("({},{},{},{})", r[0], r[1], r[2], r[3]))
                    .collect();
                eprintln!("[window] 区域：{} 块，共 {} px² {}", list.len(), area, rects.join(" "));
            }
        }
    }
    crate::state::lock(&state.hit).applied = target;
}

#[cfg(not(windows))]
pub fn apply_window_region(_app: &AppHandle, _state: &AppState) {}

#[cfg(test)]
mod tests {
    use super::window_rects;
    use tauri::PhysicalSize;

    fn rects(list: &[[f64; 4]]) -> Vec<[i32; 4]> {
        window_rects(list, (0, 0), PhysicalSize::new(1920, 1080), 40)
    }

    #[test]
    fn pads_and_translates_to_window_coordinates() {
        // 窗口在主屏 (100, 50)：屏幕坐标要先减掉窗口原点，再按阴影外扩
        let list = window_rects(&[[200.0, 100.0, 400.0, 300.0]], (100, 50), PhysicalSize::new(1920, 1080), 40);
        assert_eq!(list, vec![[60, 10, 340, 290]]);
    }

    #[test]
    fn clips_to_window_bounds() {
        // 贴着屏幕左上角的卡片：外扩部分不许是负数
        assert_eq!(rects(&[[10.0, 10.0, 60.0, 60.0]]), vec![[0, 0, 100, 100]]);
        // 右下角同理，不许超出窗口
        assert_eq!(
            rects(&[[1880.0, 1040.0, 1950.0, 1100.0]]),
            vec![[1840, 1000, 1920, 1080]]
        );
    }

    #[test]
    fn drops_rectangles_outside_the_window() {
        assert!(rects(&[[5000.0, 5000.0, 5100.0, 5100.0]]).is_empty());
        assert!(rects(&[]).is_empty());
    }

    #[test]
    fn keeps_each_rectangle_separate() {
        // 两张不相连的卡片：不是外接大矩形，中间那块必须留给桌面
        assert_eq!(
            rects(&[[100.0, 100.0, 200.0, 200.0], [900.0, 700.0, 1000.0, 800.0]]),
            vec![[60, 60, 240, 240], [860, 660, 1040, 840]]
        );
    }
}
