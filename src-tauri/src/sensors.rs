//! 硬件传感器采集与提权通道。
//!
//! 这里有两个角色：
//! - **主进程**（普通权限）：只负责「申请提权 + 收数据」，自己不碰传感器。
//! - **提权助手**（管理员权限）：还是这个 exe，用 `--fy-sensor-helper <管道名>`
//!   启动，由它真正去读传感器，把结果按行 JSON 通过命名管道发回来。
//!
//! 为什么不把整个应用提权：桌面程序要常驻托盘、铺满整屏，整体以管理员身份跑
//! 既没好处，又把一大片攻击面抬高了。真正需要提权的只有「读传感器」这一件事，
//! 单独一个小进程就够了。
//!
//! 数据来源全部是真实的系统接口，没有模拟值：
//! - GPU 使用率：PDH `\GPU Engine(*)\Utilization Percentage`
//! - CPU 温度：PDH `\Thermal Zone Information(*)\Temperature`（开尔文，换算成 ℃）
//! - 硬盘温度：`IOCTL_STORAGE_QUERY_PROPERTY` + `StorageDeviceTemperatureProperty`
//!   （SMART 温度，只有管理员能打开 `\\.\PhysicalDriveN`）
//! - GPU 温度：`nvidia-smi`（只有 NVIDIA 卡有；别的卡这一项就是拿不到）

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

/// 一次采样的结果。字段名直接对齐前端的指标 key，省掉一层映射。
///
/// 拿不到的项是 `None`（序列化成 null），前端据此显示 N/A。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct SensorReading {
    /// CPU 温度（℃）
    #[serde(rename = "cpuTemp", default)]
    pub cpu_temp: Option<f32>,
    /// 硬盘温度（℃）
    #[serde(rename = "diskTemp", default)]
    pub disk_temp: Option<f32>,
    /// GPU 使用率（%）
    #[serde(default)]
    pub gpu: Option<f32>,
    /// GPU 温度（℃）
    #[serde(rename = "gpuTemp", default)]
    pub gpu_temp: Option<f32>,
    /// 前景窗口的 Present 帧率（ETW 真值）
    #[serde(default)]
    pub fps: Option<f32>,
}

/// 助手连上后的第一句话：告诉主进程「我是不是真的提权了」。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Hello {
    hello: bool,
    elevated: bool,
}

/// 最近一次采样（助手发来的）。
static LATEST: Mutex<Option<SensorReading>> = Mutex::new(None);

/// 助手是否还连着。连着 = 传感器权限有效。
static CONNECTED: AtomicBool = AtomicBool::new(false);

/// 每次授权请求用独立管道名，避免刚撤销就重新授权时撞上还没释放的旧实例。
static PIPE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 只给前三轮采样写逐项阶段日志，足以定位原生崩溃点，又不会把日志刷爆。
static HELPER_SAMPLE_ROUND: AtomicU32 = AtomicU32::new(0);

/// 助手进程句柄，撤销授权时用来把它掐掉。
static HELPER_PROC: Mutex<Option<SendHandle>> = Mutex::new(None);

/// `HANDLE` 里是裸指针，Windows 不会自动给它 Send/Sync。
/// 这里只在进程内传递、不跨进程共享，手动标记是安全的。
struct SendHandle(windows::Win32::Foundation::HANDLE);
unsafe impl Send for SendHandle {}

/// UTF-16 字符串（带结尾的 0）。
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/* ============================ 提权检测 ============================ */

/// 当前进程是不是管理员。
///
/// 查的是令牌的「已提升」标志位，而不是「这个账户属于管理员组」——
/// 后者在 UAC 默认开启时对普通管理员账户同样为真，用它判断会把
/// 「没提权」误判成「有权限」。
#[cfg(windows)]
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = windows::Win32::Foundation::HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut return_length = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut return_length,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

/* ============================ 助手模式 ============================ */

/// 命令行里带 `--fy-sensor-helper <管道名>` 时，返回那个管道名。
///
/// 必须在单实例检查之前分流：助手不是第二个主程序，
/// 不能去抢单实例互斥体，也不该开出任何窗口。
pub fn helper_pipe_from_args() -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--fy-sensor-helper" {
            return args.next();
        }
    }
    None
}

/// 提权助手的全部工作：连上主进程的管道 → 报一次到 → 不停采样上报。
#[cfg(windows)]
pub fn run_helper(pipe_name: &str) {
    use windows::Win32::Foundation::CloseHandle;

    // 管道由普通权限的主进程先建好，再弹 UAC。高权限进程连低权限管道是
    // 允许的；反过来让普通进程连高权限进程创建的管道会被完整性级别挡住。
    let mut pipe = None;
    for _ in 0..60 {
        if let Ok(h) = connect_to_pipe(pipe_name) {
            pipe = Some(h);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let Some(handle) = pipe else {
        eprintln!("[sensors] 助手连不上主进程管道");
        crate::desktop::log_launch("[sensors:helper] 连不上主进程管道");
        return;
    };
    crate::desktop::log_launch("[sensors:helper] 已连接主进程管道");

    unsafe {
        // 先报一次到，让主进程确认这货确实是管理员。
        let hello = Hello {
            hello: true,
            elevated: is_elevated(),
        };
        if write_line(handle, &serde_json::to_string(&hello).unwrap_or_default()).is_err() {
            crate::desktop::log_launch("[sensors:helper] 报到写入失败");
            let _ = CloseHandle(handle);
            return;
        }
        crate::desktop::log_launch("[sensors:helper] 报到已发送");
        if !crate::fps::start() {
            crate::desktop::log_launch("[sensors:helper] ETW FPS 会话启动失败，FPS 显示 N/A");
        }

        loop {
            let round = HELPER_SAMPLE_ROUND.fetch_add(1, Ordering::Relaxed) + 1;
            crate::fps::refresh_target();
            let verbose = round <= 3;
            if verbose {
                crate::desktop::log_launch(&format!("[sensors:helper] 第{round}轮采样开始"));
            }

            // 某一项传感器 panic 不该拖垮整个助手；降级成 N/A 继续供数。
            let reading = SensorReading {
                cpu_temp: safe_sample(round, "cpuTemp", cpu_temp_celsius),
                disk_temp: safe_sample(round, "diskTemp", disk_temp_celsius),
                gpu: safe_sample(round, "gpu", gpu_util_percent),
                gpu_temp: safe_sample(round, "gpuTemp", gpu_temp_celsius),
                fps: crate::fps::latest(),
            };
            if verbose {
                crate::desktop::log_launch(&format!("[sensors:helper] 第{round}轮采样完成，准备写入"));
            }
            let line = serde_json::to_string(&reading).unwrap_or_default();
            if write_line(handle, &line).is_err() {
                // 管道断了 = 主进程没了，收工。
                crate::desktop::log_launch("[sensors:helper] 采样写入失败，退出");
                break;
            }
            if verbose {
                crate::desktop::log_launch(&format!("[sensors:helper] 第{round}轮写入完成"));
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        crate::fps::stop();
        crate::desktop::log_launch("[sensors:helper] 退出");
        let _ = CloseHandle(handle);
    }
}

/// 单项采样隔离：某个厂商接口 panic 时只让这一项变 N/A，助手继续活着。
#[cfg(windows)]
fn safe_sample<F>(round: u32, name: &str, f: F) -> Option<f32>
where
    F: FnOnce() -> Option<f32> + std::panic::UnwindSafe,
{
    let verbose = round <= 3;
    if verbose {
        crate::desktop::log_launch(&format!("[sensors:helper] 第{round}轮开始 {name}"));
    }
    let value = match std::panic::catch_unwind(f) {
        Ok(v) => v,
        Err(_) => {
            crate::desktop::log_launch(&format!(
                "[sensors:helper] {name} 采样 panic，已降级为 N/A"
            ));
            None
        }
    };
    if verbose {
        crate::desktop::log_launch(&format!(
            "[sensors:helper] 第{round}轮完成 {name} -> {value:?}"
        ));
    }
    value
}

#[cfg(not(windows))]
pub fn run_helper(_pipe_name: &str) {}

/// 往管道写一行（补上换行符）。
#[cfg(windows)]
unsafe fn write_line(
    handle: windows::Win32::Foundation::HANDLE,
    line: &str,
) -> Result<(), ()> {
    use windows::Win32::Storage::FileSystem::WriteFile;

    let mut buf = line.as_bytes().to_vec();
    buf.push(b'\n');
    let mut written = 0u32;
    WriteFile(
        handle,
        Some(&buf),
        Some(&mut written),
        None,
    )
    .map_err(|_| ())
}

/* ============================ 主进程侧 ============================ */

/// 传感器是否可用（助手连着）。
pub fn connected() -> bool {
    CONNECTED.load(Ordering::Relaxed)
}

/// 最近一次采样。
pub fn latest() -> Option<SensorReading> {
    match LATEST.lock() {
        Ok(g) => *g,
        Err(p) => *p.into_inner(),
    }
}

/// 申请提权：拉起助手、等它连上、确认它确实是管理员。
///
/// 会弹 UAC。用户在弹窗上点「否」时返回 Err，前端把这句话原样显示出来。
#[cfg(windows)]
pub fn start(app: &tauri::AppHandle) -> Result<(), String> {
    use std::sync::mpsc;
    use windows::Win32::Foundation::CloseHandle;

    if connected() {
        return Ok(());
    }

    let seq = PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pipe_name = format!(
        "\\\\.\\pipe\\fy-desktop-sensor-{}-{seq}",
        std::process::id()
    );
    let exe = std::env::current_exe().map_err(|e| format!("找不到程序路径：{e}"))?;

    // 主进程先建管道，助手随后作为客户端连进来。顺序很关键：UAC 可能卡
    // 很久，先建好管道就不会错过助手的连接请求。
    let server = create_server_pipe(&pipe_name)?;
    eprintln!("[sensors] 管道已创建：{pipe_name}");

    // 用 ShellExecuteEx + runas 拉起助手：这一步就是「申请提权」，
    // UAC 弹窗由系统自己弹，用户点否的话这里会失败。
    if let Err(e) = launch_elevated(&exe, &pipe_name) {
        unsafe {
            let _ = CloseHandle(server);
        }
        return Err(e);
    }
    eprintln!("[sensors] 提权助手已拉起，等待报到");

    // 读线程自己负责 ConnectNamedPipe（会阻塞到助手连上），再按行收数据。
    let (tx, rx) = mpsc::channel::<Result<bool, String>>();
    let app2 = app.clone();
    let pipe = SendHandle(server);
    std::thread::spawn(move || {
        reader_loop(pipe, tx, app2);
    });

    // 第一条必须是「到」：里面带助手自己查的提权状态。
    match rx.recv_timeout(std::time::Duration::from_secs(30)) {
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => {
            stop();
            Err("提权失败：助手没有拿到管理员权限".into())
        }
        Ok(Err(e)) => {
            stop();
            Err(e)
        }
        Err(_) => {
            // 自连一次，把还卡在 ConnectNamedPipe 的线程唤醒；立刻断开，
            // 让它读到 EOF 后收尾退出，不留悬挂线程。
            if let Ok(h) = connect_to_pipe(&pipe_name) {
                unsafe {
                    let _ = CloseHandle(h);
                }
            }
            stop();
            Err("提权助手没有响应".into())
        }
    }
}

#[cfg(not(windows))]
pub fn start(_app: &tauri::AppHandle) -> Result<(), String> {
    Err("当前系统不支持硬件传感器提权".into())
}

/// 撤销授权：掐掉助手进程，断掉管道。
pub fn stop() {
    #[cfg(windows)]
    if let Ok(mut guard) = HELPER_PROC.lock() {
        if let Some(h) = guard.take() {
            unsafe {
                let _ = windows::Win32::System::Threading::TerminateProcess(h.0, 1);
                let _ = windows::Win32::Foundation::CloseHandle(h.0);
            }
        }
    }
    CONNECTED.store(false, Ordering::Relaxed);
    if let Ok(mut g) = LATEST.lock() {
        *g = None;
    }
}

/// 拉起提权助手（UAC 弹窗在这里）。
#[cfg(windows)]
fn launch_elevated(exe: &std::path::Path, pipe_name: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };

    let file = wide(&exe.to_string_lossy());
    let verb = wide("runas");
    let params = wide(&format!("--fy-sensor-helper \"{pipe_name}\""));

    unsafe {
        let mut info = SHELLEXECUTEINFOW::default();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        // NOCLOSEPROCESS：留着进程句柄，撤销授权时才能把它掐掉。
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = PCWSTR::from_raw(verb.as_ptr());
        info.lpFile = PCWSTR::from_raw(file.as_ptr());
        info.lpParameters = PCWSTR::from_raw(params.as_ptr());
        info.nShow = 0; // SW_HIDE

        match ShellExecuteExW(&mut info) {
            Ok(()) => {
                if !info.hProcess.is_invalid() {
                    if let Ok(mut guard) = HELPER_PROC.lock() {
                        *guard = Some(SendHandle(info.hProcess));
                    }
                }
                Ok(())
            }
            Err(e) => {
                let code = e.code().0 as u32;
                // 0x800704C7 = ERROR_CANCELLED：用户在 UAC 上点了「否」。
                if code == 0x8007_04C7 {
                    Err("已取消授权".into())
                } else {
                    Err(format!("无法启动提权助手（{e}）"))
                }
            }
        }
    }
}

/// 主进程先建好管道，等着提权助手连进来。
#[cfg(windows)]
fn create_server_pipe(pipe_name: &str) -> Result<windows::Win32::Foundation::HANDLE, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    let name = wide(pipe_name);
    unsafe {
        let h = CreateNamedPipeW(
            PCWSTR::from_raw(name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            1,
            64 * 1024,
            64 * 1024,
            0,
            None,
        );
        if h.is_invalid() {
            Err(format!("创建传感器管道失败：{:?}", h))
        } else {
            Ok(h)
        }
    }
}

/// 助手作为客户端连上主进程的管道。
#[cfg(windows)]
fn connect_to_pipe(pipe_name: &str) -> Result<windows::Win32::Foundation::HANDLE, ()> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};

    let name = wide(pipe_name);
    unsafe {
        let h = CreateFileW(
            PCWSTR::from_raw(name.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            windows::Win32::Storage::FileSystem::FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .map_err(|_| ())?;
        Ok(h)
    }
}

/// 读循环：按行解析，收到一条就更新状态。
#[cfg(windows)]
fn reader_loop(
    pipe: SendHandle,
    tx: std::sync::mpsc::Sender<Result<bool, String>>,
    app: tauri::AppHandle,
) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::ReadFile;
    use windows::Win32::System::Pipes::ConnectNamedPipe;

    // 这一步会阻塞到助手连上，所以必须由独立线程做，不能卡住命令调用。
    if let Err(e) = unsafe { ConnectNamedPipe(pipe.0, None) } {
        let _ = tx.send(Err(format!("等待提权助手连接失败：{e}")));
        unsafe {
            let _ = CloseHandle(pipe.0);
        }
        return;
    }

    let mut pending: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    let mut greeted = false;
    let reason;

    'read: loop {
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(
                pipe.0,
                Some(&mut buf),
                Some(&mut read),
                None,
            )
            .is_ok()
        };
        if !ok || read == 0 {
            reason = if ok { "管道 EOF" } else { "ReadFile 失败" };
            break 'read;
        }
        pending.extend_from_slice(&buf[..read as usize]);
        while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - 1]).to_string();
            if line.trim().is_empty() {
                continue;
            }
            if !greeted {
                greeted = true;
                match serde_json::from_str::<Hello>(&line) {
                    Ok(h) => {
                        let elevated = h.elevated;
                        eprintln!("[sensors] 助手报到 elevated={elevated}");
                        if elevated {
                            // 必须先落状态和配置，再通知 start() 成功。
                            // 反过来的话，命令层读 connected() 会抢在置位前，
                            // 刚写的授权会被立刻改回 false。
                            CONNECTED.store(true, Ordering::Relaxed);
                            refresh_config(&app, true);
                        }
                        let _ = tx.send(Ok(elevated));
                        if !elevated {
                            reason = "助手没有管理员权限";
                            break 'read;
                        }
                    }
                    Err(_) => {
                        reason = "助手报到数据无效";
                        let _ = tx.send(Err("提权助手返回了看不懂的数据".into()));
                        break 'read;
                    }
                }
                continue;
            }
            if let Ok(reading) = serde_json::from_str::<SensorReading>(&line) {
                if let Ok(mut g) = LATEST.lock() {
                    *g = Some(reading);
                }
            } else {
                crate::desktop::log_launch(&format!("[sensors] 助手发来未知行：{line}"));
            }
        }
    }

    eprintln!("[sensors] 助手连接断开（{reason}），撤销授权");
    crate::desktop::log_launch(&format!("[sensors] 助手连接断开（{reason}），撤销授权"));
    CONNECTED.store(false, Ordering::Relaxed);
    if let Ok(mut g) = LATEST.lock() {
        *g = None;
    }
    unsafe {
        let _ = CloseHandle(pipe.0);
    }
    refresh_config(&app, false);
    let _ = tx.send(Err("提权助手已断开".into()));
}

/// 把「传感器是否可用」写回配置并广播，前端据此决定 N/A 还是真值。
fn refresh_config(app: &tauri::AppHandle, authorized: bool) {
    use crate::state::AppState;
    use tauri::{Emitter, Manager};

    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let mut changed = false;
    state.with_config(|c| {
        if c.perf_admin != authorized {
            c.perf_admin = authorized;
            changed = true;
        }
    });
    if changed {
        let _ = app.emit("config:changed", state.config());
    }
}

/* ============================ 传感器采集 ============================ */

/// PDH 查询句柄的包装，负责收尾。
#[cfg(windows)]
struct PdhQuery(windows::Win32::System::Performance::PDH_HQUERY);

#[cfg(windows)]
impl Drop for PdhQuery {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Performance::PdhCloseQuery(self.0);
        }
    }
}

/// 用 PDH 直接读通配符计数器，返回 (实例名, 数值) 列表。
///
/// 不必先展开通配符：计数器本身接受 `\Foo(*)\Bar`，再由
/// `PdhGetFormattedCounterArrayW` 一次拿到所有实例。sysinfo 也是这么读的。
///
/// `None` = 计数器本身不存在；`Some(空)` = 计数器存在，但当前没有实例/数据。
/// GPU 空闲时属于后者，必须跟「取不到」区分开，否则使用率会闪成 N/A。
#[cfg(windows)]
fn pdh_read_wildcard(
    query: windows::Win32::System::Performance::PDH_HQUERY,
    pattern: &str,
) -> Option<Vec<(String, f64)>> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER,
    };

    unsafe {
        let p = wide(pattern);
        let mut counter = PDH_HCOUNTER::default();
        let rc = PdhAddEnglishCounterW(query, PCWSTR::from_raw(p.as_ptr()), 0, &mut counter);
        if rc != 0 {
            return None;
        }

        // 速率型计数器要两次采样才有值。
        PdhCollectQueryData(query);
        std::thread::sleep(std::time::Duration::from_millis(150));
        PdhCollectQueryData(query);

        // 第一次只问要多大。返回 PDH_MORE_DATA 是正常情况，所以只看 size/count。
        let mut size = 0u32;
        let mut count = 0u32;
        let _ = PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut size,
            &mut count,
            None,
        );
        if count == 0 || size == 0 {
            return Some(Vec::new());
        }

        // size 是「字节数」，除了 item 数组还包含实例名字符串。
        // 按 count 个结构体分配会让 API 写越界、把助手进程搞崩；
        // 用 u64 词分配既有足够字节，也保证 8 字节对齐。
        let mut buffer = vec![0u64; (size as usize + 7) / 8];
        let mut size2 = size;
        let mut count2 = count;
        let rc = PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut size2,
            &mut count2,
            Some(buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
        );
        if rc != 0 {
            return None;
        }

        let items = std::slice::from_raw_parts(
            buffer.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
            count2 as usize,
        );
        let mut out = Vec::new();
        for item in items {
            if item.FmtValue.CStatus != PDH_CSTATUS_VALID_DATA {
                continue;
            }
            let v = item.FmtValue.Anonymous.doubleValue;
            if !v.is_finite() {
                continue;
            }
            let name = if item.szName.is_null() {
                String::new()
            } else {
                item.szName.to_string().unwrap_or_default()
            };
            out.push((name, v));
        }
        Some(out)
    }
}

/// 开一个 PDH 查询。
#[cfg(windows)]
fn pdh_open() -> Option<PdhQuery> {
    use windows::Win32::System::Performance::{PdhOpenQueryW, PDH_HQUERY};
    use windows::core::PCWSTR;

    unsafe {
        let mut query = PDH_HQUERY::default();
        let rc = PdhOpenQueryW(PCWSTR::null(), 0, &mut query);
        if rc != 0 {
            return None;
        }
        Some(PdhQuery(query))
    }
}

/// GPU 使用率（%）。
///
/// `\GPU Engine(*)\Utilization Percentage` 是「每进程每引擎」的一组计数器。
/// 任务管理器的口径是：同一种引擎先按进程求和，再在各种引擎里取最大的那个。
/// 这里照抄这个口径，不然一个进程拆成多个引擎时数值会偏小。
#[cfg(windows)]
pub fn gpu_util_percent() -> Option<f32> {
    let query = pdh_open()?;
    // None = 计数器不存在；Some(空) = GPU 空闲，按 0% 算。
    let values = pdh_read_wildcard(query.0, "\\GPU Engine(*)\\Utilization Percentage")?;
    gpu_util_from_values(&values)
}

/// 把 PDH 的每引擎实例值折算成任务管理器口径的使用率。
/// 空列表是有计数器但没活动实例，返回 0%，不能当 N/A。
#[cfg(windows)]
fn gpu_util_from_values(values: &[(String, f64)]) -> Option<f32> {
    use std::collections::BTreeMap;

    if values.is_empty() {
        return Some(0.0);
    }

    let mut per_engine: BTreeMap<String, f64> = BTreeMap::new();
    let mut recognized = false;
    for (path, v) in values {
        let Some(engine) = engine_type(path) else {
            continue;
        };
        recognized = true;
        *per_engine.entry(engine).or_insert(0.0) += *v;
    }
    if !recognized {
        return None;
    }

    let busiest = per_engine.values().copied().fold(0.0f64, f64::max);
    if !busiest.is_finite() {
        return None;
    }
    Some(busiest.min(100.0) as f32)
}

/// 从实例路径里抠出引擎类型：`\GPU Engine(pid_1_eng_0_phys_0_engtype_3d)\...`
/// → `3d`。本机实测计数器给的是小写，统一转小写才能把同类引擎合并。
#[cfg(windows)]
fn engine_type(path: &str) -> Option<String> {
    let lower = path.to_ascii_lowercase();
    let start = lower.find("engtype_")? + "engtype_".len();
    let rest = &lower[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    if end == 0 {
        None
    } else {
        Some(rest[..end].to_string())
    }
}

/// CPU 温度（℃）。
///
/// 走 PDH 的 `Thermal Zone Information`（ACPI 热区，单位开尔文）。
/// 这是普通用户也能读到的 CPU 温度来源，笔记本上通常就是 CPU 封装温度。
#[cfg(windows)]
pub fn cpu_temp_celsius() -> Option<f32> {
    let query = pdh_open()?;
    let values = pdh_read_wildcard(query.0, "\\Thermal Zone Information(*)\\Temperature")?;
    let kelvin = values
        .iter()
        .map(|(_, v)| *v)
        .filter(|v| *v > 200.0 && *v < 400.0)
        .fold(f64::NEG_INFINITY, f64::max);
    if !kelvin.is_finite() {
        return None;
    }
    let celsius = kelvin - 273.15;
    if !(-50.0..=150.0).contains(&celsius) {
        return None;
    }
    Some(celsius as f32)
}

/// 硬盘温度（℃）。
///
/// `\\.\PhysicalDriveN` 只有管理员能打开，所以这一项必然要在助手里采。
/// 先用 `IOCTL_STORAGE_GET_DEVICE_NUMBER` 找出系统盘对应的是第几块物理盘，
/// 再查它的温度属性。
#[cfg(windows)]
pub fn disk_temp_celsius() -> Option<f32> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{
        IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY,
        PropertyStandardQuery, STORAGE_DEVICE_NUMBER, STORAGE_PROPERTY_QUERY,
        STORAGE_TEMPERATURE_DATA_DESCRIPTOR, StorageDeviceTemperatureProperty,
    };

    unsafe {
        // 1) 卷 → 物理盘号
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let volume_path = wide(&format!("\\\\.\\{drive}"));
        let volume = CreateFileW(
            PCWSTR::from_raw(volume_path.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()?;

        let mut number = STORAGE_DEVICE_NUMBER::default();
        let mut returned = 0u32;
        let ok = DeviceIoControl(
            volume,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some(&mut number as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<STORAGE_DEVICE_NUMBER>() as u32,
            Some(&mut returned),
            None,
        )
        .is_ok();
        let _ = CloseHandle(volume);
        if !ok {
            return None;
        }

        // 2) 物理盘 → SMART 温度
        let disk_path = wide(&format!("\\\\.\\PhysicalDrive{}", number.DeviceNumber));
        let disk = CreateFileW(
            PCWSTR::from_raw(disk_path.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()?;

        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceTemperatureProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut descriptor = STORAGE_TEMPERATURE_DATA_DESCRIPTOR::default();
        let mut returned = 0u32;
        let ok = DeviceIoControl(
            disk,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query as *const _ as *const core::ffi::c_void),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(&mut descriptor as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>() as u32,
            Some(&mut returned),
            None,
        )
        .is_ok();
        let _ = CloseHandle(disk);
        if !ok
            || (returned as usize) < std::mem::size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>()
            || descriptor.InfoCount == 0
        {
            return None;
        }
        normalize_disk_temp(descriptor.TemperatureInfo[0].Temperature)
    }
}

/// 磁盘驱动返回的温度有 Celsius 和 Kelvin 两种口径。
///
/// Celsius 的话 30~80 是正常值；Kelvin 的话 300 出头。
/// 按量级判断一下，免得出现「显示 300℃」这种一眼假的数据。
pub fn normalize_disk_temp(raw: i16) -> Option<f32> {
    let v = raw as f64;
    let celsius = if v > 200.0 { v - 273.15 } else { v };
    if !(1.0..=150.0).contains(&celsius) {
        return None;
    }
    Some(celsius as f32)
}

/// GPU 温度（℃）。
///
/// 只有 NVIDIA 卡能通过 `nvidia-smi` 拿到；别的显卡这一项就是拿不到，
/// 显示 N/A，不猜。
#[cfg(windows)]
pub fn gpu_temp_celsius() -> Option<f32> {
    use std::os::windows::process::CommandExt;

    let out = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=temperature.gpu",
            "--format=csv,noheader,nounits",
        ])
        // CREATE_NO_WINDOW：别在桌面上闪一个黑框
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next()?.trim();
    let v: f32 = first.parse().ok()?;
    if !(1.0..=150.0).contains(&v) {
        return None;
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_temp_detects_kelvin() {
        // 313 开尔文 = 39.85℃（按开尔文口径处理）
        let c = normalize_disk_temp(313).unwrap();
        assert!((c - 39.85).abs() < 0.2, "开尔文没换算对：{c}");
    }

    #[test]
    fn disk_temp_keeps_celsius() {
        let c = normalize_disk_temp(39).unwrap();
        assert!((c - 39.0).abs() < 0.01, "摄氏度被误换了：{c}");
    }

    #[test]
    fn disk_temp_rejects_impossible_values() {
        // 驱动用 0 表示「不支持」，负数同样是无效值
        assert!(normalize_disk_temp(0).is_none());
        assert!(normalize_disk_temp(-1).is_none());
        assert!(normalize_disk_temp(32767).is_none());
    }

    #[test]
    fn engine_type_is_parsed_from_instance_path() {
        let p = "\\GPU Engine(pid_1234_eng_0_phys_0_engtype_3D)\\Utilization Percentage";
        assert_eq!(engine_type(p).as_deref(), Some("3d"));
        let p2 = "\\GPU Engine(pid_9_eng_1_engtype_3d)\\Utilization Percentage";
        assert_eq!(engine_type(p2).as_deref(), Some("3d"));
        assert_eq!(engine_type("\\Whatever"), None);
    }

    #[test]
    fn gpu_util_reports_zero_when_idle() {
        assert_eq!(gpu_util_from_values(&[]), Some(0.0));
        let idle = [(
            "\\GPU Engine(pid_1_eng_0_engtype_3d)\\Utilization Percentage".to_string(),
            0.0,
        )];
        assert_eq!(gpu_util_from_values(&idle), Some(0.0));
    }

    #[test]
    fn gpu_util_sums_same_engine_and_takes_busiest() {
        let values = [
            ("\\GPU Engine(pid_1_eng_0_engtype_3d)".to_string(), 20.0),
            ("\\GPU Engine(pid_2_eng_0_engtype_3d)".to_string(), 10.0),
            (
                "\\GPU Engine(pid_3_eng_0_engtype_video_decode)".to_string(),
                5.0,
            ),
        ];
        assert_eq!(gpu_util_from_values(&values), Some(30.0));
        let unknown = [("\\Other".to_string(), 10.0)];
        assert_eq!(gpu_util_from_values(&unknown), None);
    }

    #[test]
    fn reading_serializes_with_frontend_keys() {
        let r = SensorReading {
            cpu_temp: Some(50.0),
            disk_temp: Some(39.0),
            gpu: Some(12.5),
            gpu_temp: Some(60.0),
            fps: Some(60.0),
        };
        let text = serde_json::to_string(&r).unwrap();
        assert!(text.contains("\"cpuTemp\":50.0"), "{text}");
        assert!(text.contains("\"diskTemp\":39.0"), "{text}");
        assert!(text.contains("\"gpu\":12.5"), "{text}");
        assert!(text.contains("\"gpuTemp\":60.0"), "{text}");
        assert!(text.contains("\"fps\":60.0"), "{text}");
    }

    #[test]
    fn missing_values_deserialize_to_none() {
        let r: SensorReading = serde_json::from_str("{\"cpuTemp\":null}").unwrap();
        assert!(r.cpu_temp.is_none());
        assert!(r.gpu.is_none());
    }
}
