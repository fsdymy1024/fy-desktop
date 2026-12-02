//! 用 Windows ETW 读取真实 FPS。
//!
//! 这个模块只在提权助手里跑：实时 ETW 会话需要管理员权限。
//! 不碰游戏进程、不注入 DLL、不 hook Present，只被动订阅系统发出的呈现事件：
//! - `Microsoft-Windows-DXGI` Event 42：DX10/11/12，以及多数现代引擎
//! - `Microsoft-Windows-D3D9` Event 1：老 DX9 游戏
//!
//! 只统计前景窗口的 PID，并按 swapchain 分组。一个进程里内嵌浏览器 UI
//! 常常有自己的 swapchain，不分组会把主画面和 UI 的帧数加在一起，读数翻倍。

use windows::core::{GUID, PCWSTR, PWSTR};
use windows::Win32::System::Diagnostics::Etw::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const SESSION_NAME: &str = "fy-desktop-fps-session";

/// 1 秒 = 10,000,000 个 100ns tick。窗口取 2 秒，跟传感器上报间隔对齐。
const TICKS_PER_SEC: f64 = 10_000_000.0;
const WINDOW_TICKS: i64 = 20_000_000;

const DXGI_GUID: GUID = GUID::from_values(
    0xCA11C036,
    0x0102,
    0x4A2D,
    [0xA6, 0xAD, 0xF0, 0x3C, 0xFE, 0xD5, 0xD3, 0xC9],
);
const D3D9_GUID: GUID = GUID::from_values(
    0x783ACA0A,
    0x790E,
    0x4D7F,
    [0x84, 0x51, 0xAA, 0x85, 0x01, 0x1C, 0x6B, 0x9],
);

/// 当前要统计的进程。0 = 没有有效前景窗口。
static TARGET_PID: AtomicU32 = AtomicU32::new(0);
/// 最近算出的 FPS，存 bits，0 bits 表示 N/A。
static FPS_BITS: AtomicU32 = AtomicU32::new(0);
/// 最后一次算出 FPS 的时刻（ms）。超过 2.5s 就当 N/A，避免游戏关掉后留着旧值。
static LAST_FPS_MS: AtomicI64 = AtomicI64::new(0);
/// 只在首帧算出来时写一行，方便确认 ETW 真的收到了 Present 事件。
static FPS_LOGGED: AtomicBool = AtomicBool::new(false);

type Buckets = HashMap<(u32, u64), VecDeque<i64>>;
static BUCKETS: OnceLock<Mutex<Buckets>> = OnceLock::new();
static SESSION: Mutex<Option<CONTROLTRACE_HANDLE>> = Mutex::new(None);
static TRACE: Mutex<Option<PROCESSTRACE_HANDLE>> = Mutex::new(None);

fn buckets() -> &'static Mutex<Buckets> {
    BUCKETS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 启动实时 ETW 会话。失败时 FPS 保持 N/A，不影响其他传感器。
pub fn start() -> bool {
    #[cfg(windows)]
    unsafe {
        let name = wide(SESSION_NAME);
        let name_ptr = PCWSTR::from_raw(name.as_ptr());

        // 上次助手异常退出可能留下同名会话，先清掉再建。
        let stale = props_buffer(&name);
        let _ = ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            name_ptr,
            stale.as_ptr() as *mut EVENT_TRACE_PROPERTIES,
            EVENT_TRACE_CONTROL_STOP,
        );

        let mut props = props_buffer(&name);
        let mut session = CONTROLTRACE_HANDLE::default();
        let rc = StartTraceW(
            &mut session,
            name_ptr,
            props.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES,
        );
        if rc.0 != 0 {
            crate::desktop::log_launch(&format!("[fps] ETW 会话启动失败：{:?}", rc));
            return false;
        }

        if let Err(which) = enable_providers(session) {
            crate::desktop::log_launch(&format!("[fps] 启用 {which} provider 失败"));
            stop_session(session);
            return false;
        }

        let mut logfile: EVENT_TRACE_LOGFILEW = std::mem::zeroed();
        logfile.LoggerName = PWSTR::from_raw(name.as_ptr() as *mut u16);
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(on_event);
        let trace = OpenTraceW(&mut logfile);
        if trace.Value == u64::MAX {
            let err = windows::Win32::Foundation::GetLastError();
            crate::desktop::log_launch(&format!("[fps] OpenTraceW 失败：{:?}", err));
            stop_session(session);
            return false;
        }

        if let Ok(mut guard) = SESSION.lock() {
            *guard = Some(session);
        }
        if let Ok(mut guard) = TRACE.lock() {
            *guard = Some(trace);
        }
        std::thread::spawn(move || {
            let handles = [trace];
            let _ = ProcessTrace(&handles, None, None);
            let _ = CloseTrace(trace);
        });

        crate::desktop::log_launch("[fps] ETW 会话已启动");
        true
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// 关闭会话。助手退出时调用；没调用也没事，下次 start() 会清残留。
pub fn stop() {
    #[cfg(windows)]
    unsafe {
        if let Ok(mut guard) = TRACE.lock() {
            if let Some(trace) = guard.take() {
                let _ = CloseTrace(trace);
            }
        }
        if let Ok(mut guard) = SESSION.lock() {
            if let Some(session) = guard.take() {
                stop_session(session);
            }
        }
    }
    clear();
}

fn enable_providers(session: CONTROLTRACE_HANDLE) -> Result<(), &'static str> {
    #[cfg(windows)]
    unsafe {
        for (guid, label) in [(&DXGI_GUID, "DXGI"), (&D3D9_GUID, "D3D9")] {
            let rc = EnableTraceEx2(
                session,
                guid,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                0,
                0,
                0,
                None,
            );
            if rc.0 != 0 {
                return Err(label);
            }
        }
    }
    Ok(())
}

/// EVENT_TRACE_PROPERTIES 后面要跟上会话名，StartTraceW 按这个偏移读。
#[cfg(windows)]
fn props_buffer(name: &[u16]) -> Vec<u8> {
    let name_offset = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() as u32;
    let total = name_offset as usize + name.len() * std::mem::size_of::<u16>();
    let mut buf = vec![0u8; total];
    unsafe {
        let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        (*props).Wnode.BufferSize = total as u32;
        (*props).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        // 1 = QPC 时间基，EVENT_RECORD.TimeStamp 的 100ns 单位才稳定。
        (*props).Wnode.ClientContext = 1;
        (*props).LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        (*props).BufferSize = 64;
        (*props).MinimumBuffers = 8;
        (*props).MaximumBuffers = 16;
        (*props).FlushTimer = 1;
        (*props).LoggerNameOffset = name_offset;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            buf.as_mut_ptr().add(name_offset as usize) as *mut u16,
            name.len(),
        );
    }
    buf
}

#[cfg(windows)]
unsafe fn stop_session(session: CONTROLTRACE_HANDLE) {
    let name = wide(SESSION_NAME);
    let mut props = props_buffer(&name);
    let _ = ControlTraceW(
        session,
        PCWSTR::null(),
        props.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES,
        EVENT_TRACE_CONTROL_STOP,
    );
}

/// 采样前刷新一次前景窗口 PID；换了窗口就把旧分桶清掉。
pub fn refresh_target() {
    #[cfg(windows)]
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0u32;
        if !hwnd.is_invalid() {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid != TARGET_PID.swap(pid, Ordering::Relaxed) {
            clear();
        }
    }
}

fn clear() {
    TARGET_PID.store(0, Ordering::Relaxed);
    FPS_BITS.store(0, Ordering::Relaxed);
    LAST_FPS_MS.store(0, Ordering::Relaxed);
    if let Ok(mut guard) = buckets().lock() {
        guard.clear();
    }
}

/// 最近一次 FPS；超过 2.5 秒没有新 Present 事件就是 N/A。
pub fn latest() -> Option<f32> {
    let bits = FPS_BITS.load(Ordering::Relaxed);
    if bits == 0 {
        return None;
    }
    let last = LAST_FPS_MS.load(Ordering::Relaxed);
    if now_ms().saturating_sub(last) > 2500 {
        FPS_BITS.store(0, Ordering::Relaxed);
        return None;
    }
    Some(f32::from_bits(bits))
}

unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
    let Some(r) = record.as_ref() else {
        return;
    };
    let pid = r.EventHeader.ProcessId;
    if pid == 0 || pid != TARGET_PID.load(Ordering::Relaxed) {
        return;
    }

    let id = r.EventHeader.EventDescriptor.Id;
    let is_present = (r.EventHeader.ProviderId == DXGI_GUID && id == 42)
        || (r.EventHeader.ProviderId == D3D9_GUID && id == 1);
    if !is_present {
        return;
    }

    let Some(swapchain) = swapchain_key(r) else {
        return;
    };
    let ts = r.EventHeader.TimeStamp;

    let mut map = match buckets().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let cutoff = ts - WINDOW_TICKS;
    map.retain(|_, q| {
        while q.front().is_some_and(|t| *t < cutoff) {
            q.pop_front();
        }
        !q.is_empty()
    });
    let queue = map.entry((pid, swapchain)).or_default();
    queue.push_back(ts);
    while queue.front().is_some_and(|t| *t < cutoff) {
        queue.pop_front();
    }
    if let Some(fps) = fps_from_queue(queue, ts) {
        FPS_BITS.store(fps.to_bits(), Ordering::Relaxed);
        LAST_FPS_MS.store(now_ms(), Ordering::Relaxed);
        if !FPS_LOGGED.swap(true, Ordering::Relaxed) {
            crate::desktop::log_launch(&format!("[fps] 首帧 pid={pid} fps={fps:.1}"));
        }
    }
}

/// 从 schema 里找名字含 swap 的指针字段，按名字取值。
/// 字段名在 Windows 版本间换过几次，不写死偏移，不然会把所有事件归到同一桶。
#[cfg(windows)]
unsafe fn swapchain_key(record: &EVENT_RECORD) -> Option<u64> {
    let mut size = 0u32;
    let _ = TdhGetEventInformation(record, None, None, &mut size);
    if size == 0 {
        return None;
    }
    let mut storage = vec![0u64; (size as usize + 7) / 8];
    let info_ptr = storage.as_mut_ptr() as *mut TRACE_EVENT_INFO;
    if TdhGetEventInformation(record, None, Some(info_ptr), &mut size) != 0 {
        return None;
    }

    let info = &*info_ptr;
    let base = info_ptr as *const u8;
    let count = info.TopLevelPropertyCount.min(info.PropertyCount);
    for i in 0..count as usize {
        let prop = &info.EventPropertyInfoArray[i];
        let name_ptr = base.add(prop.NameOffset as usize) as *const u16;
        let name = PCWSTR::from_raw(name_ptr).to_string().ok()?;
        if !name.to_ascii_lowercase().contains("swap") {
            continue;
        }
        if prop.Anonymous1.nonStructType.InType as i32 != TDH_INTYPE_POINTER.0 {
            continue;
        }
        let desc = PROPERTY_DATA_DESCRIPTOR {
            PropertyName: name_ptr as u64,
            ArrayIndex: u32::MAX,
            Reserved: 0,
        };
        let mut value = [0u8; 8];
        if TdhGetProperty(record, None, &[desc], &mut value) != 0 {
            return None;
        }
        return Some(u64::from_ne_bytes(value));
    }
    None
}

#[cfg(not(windows))]
unsafe fn swapchain_key(_record: &EVENT_RECORD) -> Option<u64> {
    None
}

/// 用时间窗内相邻帧间隔算 FPS；只有一帧时宁可 N/A，也不猜。
fn fps_from_queue(queue: &VecDeque<i64>, _now: i64) -> Option<f32> {
    if queue.len() < 2 {
        return None;
    }
    let first = *queue.front()?;
    let last = *queue.back()?;
    if last <= first {
        return None;
    }
    let span = (last - first) as f64 / TICKS_PER_SEC;
    let fps = ((queue.len() as f64 - 1.0) / span).clamp(0.0, 1000.0) as f32;
    Some(fps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn fps_from_sixty_hz_timestamps() {
        let tick = (TICKS_PER_SEC / 60.0) as i64;
        let q: VecDeque<i64> = (0..61).map(|i| i * tick).collect();
        let fps = fps_from_queue(&q, 60 * tick).unwrap();
        assert!((fps - 60.0).abs() < 1.0, "60Hz 算出来是 {fps}");
    }

    #[test]
    fn fps_needs_two_frames() {
        let q: VecDeque<i64> = [0i64].into_iter().collect();
        assert!(fps_from_queue(&q, TICKS_PER_SEC as i64).is_none());
    }
}
