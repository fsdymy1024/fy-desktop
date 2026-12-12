//! 音乐桌面组件的数据源。
//!
//! 三件事各自独立，互不阻塞：
//!
//! - **播放状态**：Windows 的 SMTC（`GlobalSystemMediaTransportControlsSessionManager`）。
//!   QQ音乐、网易云音乐、酷狗、Spotify、系统播放器、浏览器都实现了它，所以
//!   「绑定哪个播放器」就是「盯哪个会话」，不必给每家播放器写驱动，也不必读它们的
//!   私有内存。播放/暂停/上一首/下一首/拖动进度也走同一套接口。
//! - **音频电平**：WASAPI 回环（loopback）抓系统正在播放的声音，算低/中/高三段
//!   能量，给卡片顶部的音符用。走共享模式的默认渲染设备，不需要管理员权限，
//!   也不改变音量。
//! - **歌词**：按「歌名 + 歌手」搜网易云与 QQ音乐，合并成最多三条候选；
//!   自动按贴合度选一条，用户也能在控制中心改选并持久化。结果按歌名缓存，
//!   下一遍同一首歌不再联网。
//!
//! 采集全在后台线程，结果通过 `music` / `music:level` / `music:lyric` /
//! `music:lyric-candidates` 事件推给前端。
//! 桌面上没有音乐卡时状态线程降频、电平线程直接停掉——不抓音频、不占设备。

use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

use windows_future::{AsyncStatus, IAsyncOperation};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};

/* ---------------------------- 对前端的数据 ---------------------------- */

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct LyricLine {
    /// 这一行开始的时间（毫秒，从整首开头算）
    pub t: i64,
    pub s: String,
}

/// 控制中心里一首歌的候选歌词。用户选中的 `id` 写进配置，
/// 下次同一首歌直接按这个 id 取正文，不再依赖自动打分。
#[derive(Debug, Clone, Serialize)]
pub struct LyricCandidate {
    /// `netease:<song id>` / `qq:<songmid>`
    pub id: String,
    pub source: String,
    pub source_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub lines: Vec<LyricLine>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct MusicSnapshot {
    /// 会话的 AUMID / 可执行文件路径，用于「绑定」与识别
    pub source: String,
    /// 给人看的播放器名（QQ音乐 / 网易云音乐 / …）
    pub app: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    /// 这一路是浏览器（网页里放的歌）：歌词不联网匹配，区域里显示一句固定说明
    pub browser: bool,
    /// 当前进度与总长（毫秒）
    pub pos: i64,
    pub dur: i64,
    pub prev: bool,
    pub next: bool,
    /// 歌词归属（歌名|歌手）。跟上一拍相同说明还是同一首，前端别清屏重来
    pub lyric_id: String,
    /// 当前歌词来自哪个本地 `.lrc`（只存文件名）；空 = 用的是在线那份。
    /// 控制中心据此说清楚「现在用的是本地还是在线」，不必让用户猜。
    pub lyric_src: String,
    /// 只在这一拍换了歌、或刚查到歌词时才带内容，平时是空数组
    pub lyric: Vec<LyricLine>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MusicSession {
    pub id: String,
    pub app: String,
    pub playing: bool,
    pub title: String,
    pub artist: String,
}

#[derive(Debug, Clone, Copy, Serialize, Default)]
pub struct Level {
    pub low: f32,
    pub mid: f32,
    pub high: f32,
}

/* ------------------------------ 进程内状态 ------------------------------ */

/// 最近一份完整快照（含歌词）。卡片挂载时先用它填一屏，不必等下一拍广播。
static LAST: Mutex<Option<MusicSnapshot>> = Mutex::new(None);
/// 最近一次枚举到的会话，控制中心的绑定页直接读它
static SESSIONS: Mutex<Vec<MusicSession>> = Mutex::new(Vec::new());
/// 待执行的播放控制。命令只入队，统一在状态线程里调 WinRT——
/// SMTC 对象始终待在一个线程里，不用管 COM 套间
static QUEUE: Mutex<Vec<Action>> = Mutex::new(Vec::new());
/// 入队后立刻唤醒状态线程，别让「点暂停」等满一个轮询周期
static WAKE: Mutex<()> = Mutex::new(());
static WAKE_CV: Condvar = Condvar::new();
/// 歌词缓存与「正在查」的记录，避免连着几拍重复请求同一首歌
static LYRIC_CACHE: Mutex<Vec<(String, Vec<LyricLine>)>> = Mutex::new(Vec::new());
static LYRIC_BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// 一首歌最多三条候选，和用户选中的 id 一起缓存；选错时切换不用重新联网
static LYRIC_CANDIDATES: Mutex<Vec<(String, Vec<LyricCandidate>)>> = Mutex::new(Vec::new());
/// 这句话的歌词来自本地哪个 .lrc（在线匹配来的没有这条记录），保存时用来判断重复
static LYRIC_LOCAL: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());
/// 歌词目录变了：下一拍强制重算当前这首歌的歌词
static LYRIC_RELOAD: AtomicBool = AtomicBool::new(false);
/// 会话的曲目缓存：AUMID → (歌名, 歌手)。媒体属性是异步取回来的，
/// 还没完成的那一拍先拿它顶着，卡片不会一换歌就闪成「未在播放」。
static META: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
/// 还没返回的媒体属性请求。属性由对方进程现准备，浏览器常常几百毫秒才给，
/// 这里只发起、不干等：下一拍再看结果，状态线程照常按 600ms 广播。
static PROPS: Mutex<Vec<PendingProps>> = Mutex::new(Vec::new());

/// 一条在等的媒体属性请求。超时的单子直接丢掉，下拍重新发起——
/// 有的会话（网页切歌、标签页关掉）永远不回，不能一直等它。
struct PendingProps {
    id: String,
    at: Instant,
    op: IAsyncOperation<GlobalSystemMediaTransportControlsSessionMediaProperties>,
}

/// 歌词缓存上限：一首歌几十行，32 首足够来回切，也不至于常驻太多内存
const LYRIC_CACHE_MAX: usize = 32;
/// 候选比正文大，少留几首；控制中心只看最近听过的歌
const LYRIC_CANDIDATES_MAX: usize = 12;

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Toggle,
    Next,
    Prev,
    Seek(i64),
    /// 只把状态线程叫醒重读一次（换绑播放器后用），不碰播放器
    Refresh,
}

/* ------------------------------- 对外接口 ------------------------------- */

pub fn snapshot() -> Option<MusicSnapshot> {
    LAST.lock().ok()?.clone()
}

pub fn sessions() -> Vec<MusicSession> {
    SESSIONS.lock().map(|v| v.clone()).unwrap_or_default()
}

/// 控制中心读候选歌词：缓存有就直接给，没有就起一次后台检索，
/// 结果稍后通过 `music:lyric-candidates` 事件推过来。
///
/// `refresh` 是用户点了「重新匹配」：把这首歌的旧候选与旧正文都丢掉再搜一遍。
/// 搜索结果按接口给的先后排，同一首歌两轮之间可能不一样，用户要的正是「换一批看看」。
pub fn ensure_lyric_candidates(
    app: AppHandle,
    title: &str,
    artist: &str,
    refresh: bool,
) -> Vec<LyricCandidate> {
    let id = lyric_key(title, artist);
    if id.is_empty() {
        return Vec::new();
    }
    if refresh {
        // 只重搜候选，不动正在显示的那份词：用户还没决定要换成哪一份，
        // 先把候选换掉，选中的那条再由 `set_lyric_pick` 顶上（手动选择优先于本地文件）。
        if let Ok(mut g) = LYRIC_CANDIDATES.lock() {
            g.retain(|(k, _)| k != &id);
        }
        refetch_candidates(app, id, title.to_string(), artist.to_string());
        return Vec::new();
    }
    if let Some(v) = candidates_cached(&id) {
        return v;
    }
    fetch_lyric(app, id, title.to_string(), artist.to_string());
    Vec::new()
}

/// 只取已缓存的候选，不触发网络。
pub fn lyric_candidates(title: &str, artist: &str) -> Vec<LyricCandidate> {
    candidates_cached(&lyric_key(title, artist)).unwrap_or_default()
}

/// 应用用户选中的候选；空 id = 恢复自动（用排序第一的那条）。
pub fn apply_lyric_pick(key: &str, candidate_id: &str) -> Option<Vec<LyricLine>> {
    let list = candidates_cached(key)?;
    let hit = if candidate_id.is_empty() {
        list.first()
    } else {
        list.iter()
            .find(|c| c.id == candidate_id)
            .or_else(|| list.first())
    }?;
    let lines = hit.lines.clone();
    lyric_store(key, lines.clone());
    if let Ok(mut g) = LAST.lock() {
        if let Some(s) = g.as_mut() {
            if s.lyric_id == key {
                s.lyric = lines.clone();
            }
        }
    }
    Some(lines)
}

pub fn request(action: Action) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push(action);
    }
    WAKE_CV.notify_all();
}

pub fn spawn(app: AppHandle) {
    // 本地歌词目录的索引：启动就扫一遍，换歌时才不用等磁盘
    if let Some(st) = app.try_state::<crate::state::AppState>() {
        crate::lrc_dir::rebuild(st.config().lyric_folders);
    }
    let a = app.clone();
    std::thread::Builder::new()
        .name("music-status".into())
        .spawn(move || status_loop(a))
        .ok();
    std::thread::Builder::new()
        .name("music-level".into())
        .spawn(move || level_loop(app))
        .ok();
}

/* ------------------------------ 播放状态线程 ------------------------------ */

fn status_loop(app: AppHandle) {
    let mut manager: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
    let mut last_lyric_id = String::new();
    let mut last_pos_emit = Instant::now() - Duration::from_secs(1);
    // 连续多久枚举不到任何会话，就认为手上的管理器已经过期（见下面的注释）
    let mut empty_since: Option<Instant> = None;

    // WinRT 的激活工厂要求当前线程有 COM 套间。这条线程是裸 std::thread 起的，
    // 不初始化的话 RequestAsync 可能直接失败，表现就是一个播放器都看不到。
    // 已经初始化过会返回 RPC_E_CHANGED_MODE，沿用现有套间即可，忽略。
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    while !crate::is_shutting_down() {
        let wanted = music_widget_on(&app);
        // 没有音乐卡时仍然低频枚举：控制中心的「音乐控制」页要能看到播放器列表
        let tick = if wanted {
            crate::consts::MUSIC_INTERVAL
        } else {
            Duration::from_millis(1500)
        };

        let local = local_mode(&app);

        // 本地模式不碰 SMTC：控制命令已直接路由到 player，队列里不该有动作
        if !local {
            drain_actions(&mut manager, &app);
            if manager.is_none() {
                manager = request_manager();
            }
        }

        let prefer = prefer_source(&app);
        let mut snap = MusicSnapshot::default();
        if local {
            // 产出与 SMTC 同形的快照，交给下面同一套歌词/去重/广播逻辑
            #[cfg(feature = "local-player")]
            {
                snap = crate::player::snapshot().unwrap_or_default();
            }
        } else if let Some(m) = manager.as_ref() {
            match read_snapshot(m, &prefer) {
                Ok(s) => snap = s,
                Err(e) => {
                    // 会话管理器偶尔会在播放器重开时失效：丢掉重建
                    log_once(&format!("读取播放状态失败：{e}"));
                    manager = None;
                }
            }
        }

        // 管理器会「变旧」：应用起落多了以后，同一个对象上枚举可能一直返回空列表，
        // 表现就是「播放器在放，绑定列表却一个都没有」。连续空一段时间就换新的，
        // 用户不必自己去点「重新检测」。真的没在放时重建也没代价，几毫秒的事。
        if !local && manager.is_some() {
            let empty = sessions().is_empty();
            if empty {
                let since = *empty_since.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_secs(8) {
                    manager = None;
                    empty_since = None;
                }
            } else {
                empty_since = None;
            }
        }

        // 换歌：命中缓存直接带上，否则先空着并起一个后台请求。歌词只推这一次，
        // 之后每拍的 `music` 事件里正文是空的，别让几十行歌词跟着 600ms 心跳反复搬。
        let lyric_id = snap.lyric_id.clone();
        let mut with_lyric = false;
        if snap.browser {
            // 网页里放的歌不匹配歌词：歌名多是标签页标题、歌手常常没有，搜出来也是别人的词。
            // 清掉歌名键，切回音乐播放器时不会命中一份不相干的缓存；歌词区由前端按
            // `browser` 显示一句固定说明。
            last_lyric_id.clear();
            snap.lyric_src.clear();
            snap.lyric.clear();
        } else {
            // 快照每拍都是从零拼的，来源每拍都得重新问一次（缓存命中时也算数）
            let picked = pick_of(&app, &lyric_id);
            snap.lyric_src = if picked.is_empty() { local_name(&lyric_id) } else { String::new() };
            // 歌词目录改过：强制把当前这首歌当成「换歌」重新解析一遍
            if LYRIC_RELOAD.swap(false, Ordering::SeqCst) {
                last_lyric_id.clear();
            }
            if lyric_id != last_lyric_id {
                last_lyric_id = lyric_id.clone();
                with_lyric = true;
                snap.lyric = lyric_cached(&lyric_id).unwrap_or_default();
                if snap.lyric.is_empty() && !lyric_id.is_empty() {
                    // 手动选过在线那份就按用户的选择来，本地目录里有同名文件也先让开；
                    // 没选过才先看本地目录，命中就不联网，没命中再走在线匹配。
                    if picked.is_empty() {
                        if let Some((path, lines)) = crate::lrc_dir::find(&snap.title, &snap.artist) {
                            lyric_store(&lyric_id, lines.clone());
                            local_mark(&lyric_id, path);
                            snap.lyric = lines;
                        }
                    }
                    if snap.lyric.is_empty() {
                        fetch_lyric(
                            app.clone(),
                            lyric_id.clone(),
                            snap.title.clone(),
                            snap.artist.clone(),
                        );
                    }
                }
            }
        }

        let changed = {
            let prev = LAST.lock().ok().and_then(|g| g.clone());
            match prev {
                None => true,
                Some(p) => {
                    p.source != snap.source
                        || p.title != snap.title
                        || p.artist != snap.artist
                        || p.playing != snap.playing
                        || p.dur != snap.dur
                        || (p.pos - snap.pos).abs() > 900
                        || last_pos_emit.elapsed() > Duration::from_secs(1)
                }
            }
        };

        if changed {
            last_pos_emit = Instant::now();
            if let Ok(mut g) = LAST.lock() {
                *g = Some(snap.clone());
            }
            if wanted || hub_open(&app) {
                let mut out = snap.clone();
                if !with_lyric {
                    out.lyric.clear();
                }
                let _ = app.emit("music", &out);
            }
        }

        wait_tick(tick);
    }
}

/// 睡到下一拍，但控制请求一来就提前醒。
fn wait_tick(tick: Duration) {
    if let Ok(g) = WAKE.lock() {
        let _ = WAKE_CV.wait_timeout(g, tick);
    }
}

/// 把排队的控制请求交给 WinRT。找不到会话时静默丢弃——按钮本来就该是禁用的，
/// 能点到这里通常只是「刚关掉播放器」。
fn drain_actions(manager: &mut Option<GlobalSystemMediaTransportControlsSessionManager>, app: &AppHandle) {
    let acts: Vec<Action> = match QUEUE.lock() {
        Ok(mut q) if !q.is_empty() => std::mem::take(&mut *q),
        _ => return,
    };
    // 「重新检测」：把缓存的会话管理器丢掉，下面重新申请一个。
    // 管理器是长寿命对象，播放器起落多了会变旧，旧对象上枚举可能一直是空列表——
    // 表现就是「列表里一个播放器都没有」，换一个新的立刻能看到现在的会话。
    if acts.iter().any(|a| matches!(a, Action::Refresh)) {
        *manager = None;
    }
    if manager.is_none() {
        *manager = request_manager();
    }
    let Some(m) = manager.as_ref() else { return };
    let prefer = prefer_source(app);
    let Ok(session) = pick_session(m, &prefer) else { return };
    for a in acts {
        let r = match a {
            Action::Toggle => session.TryTogglePlayPauseAsync().and_then(|o| o.join()).map(|_| ()),
            Action::Next => session.TrySkipNextAsync().and_then(|o| o.join()).map(|_| ()),
            Action::Prev => session.TrySkipPreviousAsync().and_then(|o| o.join()).map(|_| ()),
            // 前端按「相对曲首」给毫秒，SMTC 要的是时间线上的绝对刻度。
            // 多数播放器 StartTime=0 正好相等，但有的从非零起点报进度，
            // 不补上就会跳到曲首附近（看起来像点了没反应）。
            Action::Seek(ms) => {
                let start = session
                    .GetTimelineProperties()
                    .ok()
                    .and_then(|t| t.StartTime().ok())
                    .map(|v| v.Duration)
                    .unwrap_or(0);
                let target = start.saturating_add(ms.max(0).saturating_mul(10_000));
                let accepted = session
                    .TryChangePlaybackPositionAsync(target)
                    .and_then(|o| o.join())
                    .unwrap_or(false);
                // 播放器可以选择不支持拖进度：把这个结果告诉前端，好立刻回弹并提示
                let _ = app.emit(
                    "music:seek-result",
                    &serde_json::json!({ "ok": accepted, "pos": ms }),
                );
                if !accepted {
                    eprintln!("[music] 播放器拒绝了进度跳转：{ms}ms");
                }
                Ok(())
            }
            Action::Refresh => windows::core::Result::Ok(()),
        };
        if let Err(e) = r {
            eprintln!("[music] 播放控制失败：{e}");
        }
    }
    // 这里**不**更新 LAST：状态线程紧接着会重读一次并和自己的上一拍比对，
    // 提前写进去会让「刚点了暂停」这一刻被判成「没变化」，前端要等一秒才看到。
}

/// 同一条错误只落一次日志：这条线程每拍都可能撞上同一个问题。
fn log_once(msg: &str) {
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let fresh = SAID
        .lock()
        .map(|mut g| {
            if g.iter().any(|m| m == msg) {
                false
            } else {
                g.push(msg.to_string());
                g.truncate(8);
                true
            }
        })
        .unwrap_or(true);
    if fresh {
        eprintln!("[music] {msg}");
        crate::desktop::log_launch(&format!("[music] {msg}"));
    }
}

fn request_manager() -> Option<GlobalSystemMediaTransportControlsSessionManager> {
    match GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|o| o.join()) {
        Ok(m) => Some(m),
        Err(e) => {
            log_once(&format!("SMTC 会话管理器不可用：{e}"));
            None
        }
    }
}

/// 枚举全部会话 → 按绑定挑一个 → 读出这一拍的状态。
fn read_snapshot(
    m: &GlobalSystemMediaTransportControlsSessionManager,
    prefer: &str,
) -> Result<MusicSnapshot, String> {
    let list: Vec<GlobalSystemMediaTransportControlsSession> = enumerate(m)?;
    // 先把这一拍的媒体属性收一遍 / 补发起一遍，再拼行：歌名来自缓存，
    // 没就绪的会话用上一次读到的顶着
    let ids: Vec<String> = list
        .iter()
        .map(|s| s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default())
        .collect();
    pump_props(&list, &ids);

    let mut rows = Vec::with_capacity(list.len());
    for (s, id) in list.iter().zip(ids.iter()) {
        let playing = status_of(s) == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
        let (title, artist) = meta_of(id);
        rows.push(MusicSession {
            app: app_name(id),
            id: id.clone(),
            playing,
            title,
            artist,
        });
    }
    if let Ok(mut g) = SESSIONS.lock() {
        *g = rows.clone();
    }
    note_sessions(&rows);

    // 一个会话都没有（播放器全关着）不是错误：返回空快照，卡片显示「未在播放」。
    // 这里若返回 Err，上层会把会话管理器也丢掉重建，白白多一轮激活。
    let Some(idx) = choose(&rows, prefer) else {
        return Ok(MusicSnapshot::default());
    };
    let s = &list[idx];
    let row = &rows[idx];

    // 播放信息读不出来不算这一拍失败：浏览器偶尔会短暂拒绝，拿列表里那一轮
    // 已经读到的状态顶上，至少歌名、按钮和下一首还在，别整块变回「未在播放」。
    let playback = s.GetPlaybackInfo().ok();
    let playing = playback
        .as_ref()
        .and_then(|p| p.PlaybackStatus().ok())
        .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(row.playing);
    let (prev, next) = match playback.as_ref().and_then(|p| p.Controls().ok()) {
        Some(c) => (
            c.IsPreviousEnabled().unwrap_or(false),
            c.IsNextEnabled().unwrap_or(false),
        ),
        None => (false, false),
    };

    let (mut pos, mut dur) = (0i64, 0i64);
    if let Ok(t) = s.GetTimelineProperties() {
        let start = t.StartTime().map(|v| v.Duration).unwrap_or(0);
        let end = t.EndTime().map(|v| v.Duration).unwrap_or(0);
        let cur = t.Position().map(|v| v.Duration).unwrap_or(0);
        pos = ((cur - start).max(0) / 10_000) as i64;
        dur = ((end - start).max(0) / 10_000) as i64;
    }

    Ok(MusicSnapshot {
        source: row.id.clone(),
        app: row.app.clone(),
        title: row.title.clone(),
        artist: row.artist.clone(),
        album: String::new(),
        playing,
        browser: is_browser(&row.id),
        pos,
        dur,
        prev,
        next,
        lyric_id: lyric_key(&row.title, &row.artist),
        // 来源由状态线程每拍按索引补上，这里不知道
        lyric_src: String::new(),
        lyric: Vec::new(),
    })
}

/// 会话集合变了就记一行，排查「某个浏览器 / 播放器看不到」时先看这里：
/// 打印了名字说明枚举到了，问题在读属性或绑定；一行都没有说明系统那边压根没登记。
/// 走 [`log_once`] 去重：属性这一拍读到了、下一拍超时，不该变成每秒一行。
fn note_sessions(rows: &[MusicSession]) {
    if rows.is_empty() {
        log_once("没有枚举到任何播放会话");
        return;
    }
    let names: Vec<String> = rows
        .iter()
        .map(|r| {
            let mut s = format!("{}（{}）", r.app, r.id);
            if r.playing {
                s.push_str(" 播放中");
            }
            if r.title.is_empty() {
                s.push_str(" 未取到曲目");
            }
            s
        })
        .collect();
    log_once(&format!("会话 {} 个：{}", rows.len(), names.join("；")));
}

/// 媒体属性这一拍的状态。
#[derive(Clone, Copy, PartialEq)]
enum PropState {
    Ready,
    /// 出错 / 被取消：这一单作废，下拍重新发起
    Failed,
    Waiting,
}

/// 发起时先当场等一小会儿：本地播放器的属性几毫秒就有，卡片的歌名不必等到下一拍。
/// 超过 [`PROPS_WAIT`] 就先把请求挂着，交给下一拍收——浏览器往往要几百毫秒，
/// 干等会把整条音乐线程（连着卡片、按钮、歌词）一起拖住。
const PROPS_WAIT: Duration = Duration::from_millis(30);
/// 一单最多等这么久。网页切歌、标签页关掉时对方可能永远不回，
/// 到期就丢掉重新发起，不至于这个会话再也读不到歌名。
const PROPS_GIVEUP: Duration = Duration::from_secs(5);

fn prop_state(
    op: &IAsyncOperation<GlobalSystemMediaTransportControlsSessionMediaProperties>,
) -> PropState {
    // WinRT 的枚举是「结构体 + 关联常量」，只能比相等，不能写进 match 的模式
    match op.Status() {
        Ok(st) if st == AsyncStatus::Completed => PropState::Ready,
        Ok(st) if st == AsyncStatus::Error || st == AsyncStatus::Canceled => PropState::Failed,
        _ => PropState::Waiting,
    }
}

fn meta_of(id: &str) -> (String, String) {
    META.lock()
        .ok()
        .and_then(|g| {
            g.iter()
                .find(|(k, _, _)| k == id)
                .map(|(_, t, a)| (t.clone(), a.clone()))
        })
        .unwrap_or_default()
}

fn meta_store(id: &str, title: String, artist: String) {
    if let Ok(mut g) = META.lock() {
        g.retain(|(k, _, _)| k != id);
        g.insert(0, (id.to_string(), title, artist));
        g.truncate(16);
    }
}

/// 把一条已经就绪的请求读成歌名 / 歌手。空标题不算数（网页有时只给歌手）。
fn take_props(
    id: &str,
    op: &IAsyncOperation<GlobalSystemMediaTransportControlsSessionMediaProperties>,
) {
    let Ok(p) = op.GetResults() else { return };
    let title = p.Title().map(|h| h.to_string()).unwrap_or_default();
    let artist = p.Artist().map(|h| h.to_string()).unwrap_or_default();
    if title.is_empty() && artist.is_empty() {
        return;
    }
    meta_store(id, title, artist);
}

/// 一拍的媒体属性维护：先收已经回来的，再给还没结果的会话补发一次。
///
/// v1.11 之前是 `join()` 无限等，浏览器能读到歌名，但某个会话不回调就把整条线程冻住；
/// 2.0 改成只等 30ms，线程是不卡了，可浏览器常常超过这 30ms，歌名于是长期为空——
/// 卡片看着像「没匹配到浏览器」。现在两条路都留着：30ms 内回来的当场用，
/// 回来慢的挂在 [`PROPS`] 里，下一拍继续收。
fn pump_props(list: &[GlobalSystemMediaTransportControlsSession], ids: &[String]) {
    // 1. 收单。锁里只查状态、取结果，绝不 sleep；停了的会话与超时的单子直接丢掉。
    let mut done: Vec<(String, IAsyncOperation<GlobalSystemMediaTransportControlsSessionMediaProperties>)> =
        Vec::new();
    if let Ok(mut g) = PROPS.lock() {
        g.retain(|p| p.at.elapsed() < PROPS_GIVEUP && ids.iter().any(|i| i == &p.id));
        let mut i = 0;
        while i < g.len() {
            match prop_state(&g[i].op) {
                PropState::Waiting => i += 1,
                state => {
                    let p = g.remove(i);
                    if state == PropState::Ready {
                        done.push((p.id, p.op));
                    }
                }
            }
        }
    }
    for (id, op) in &done {
        take_props(id, op);
    }

    // 2. 还没有结果的会话补一单
    for (s, id) in list.iter().zip(ids.iter()) {
        let already = PROPS.lock().map(|g| g.iter().any(|p| &p.id == id)).unwrap_or(false);
        if already {
            continue;
        }
        let Ok(op) = s.TryGetMediaPropertiesAsync() else { continue };
        let deadline = Instant::now() + PROPS_WAIT;
        loop {
            match prop_state(&op) {
                PropState::Ready => {
                    take_props(id, &op);
                    break;
                }
                PropState::Failed => break,
                PropState::Waiting if Instant::now() >= deadline => {
                    if let Ok(mut g) = PROPS.lock() {
                        g.push(PendingProps {
                            id: id.clone(),
                            at: Instant::now(),
                            op,
                        });
                    }
                    break;
                }
                PropState::Waiting => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }
}

/// 只按「谁在放、是不是音乐播放器」挑一个会话，供播放控制用。
/// 不读曲目信息：这条路径要在点按钮后立刻执行，别为了一次暂停去拉全部元数据。
fn pick_session(
    m: &GlobalSystemMediaTransportControlsSessionManager,
    prefer: &str,
) -> Result<GlobalSystemMediaTransportControlsSession, String> {
    let list = enumerate(m)?;
    let rows: Vec<MusicSession> = list
        .iter()
        .map(|s| {
            let id = s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
            MusicSession {
                app: app_name(&id),
                playing: status_of(s) == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing,
                id,
                title: String::new(),
                artist: String::new(),
            }
        })
        .collect();
    let idx = choose(&rows, prefer).ok_or_else(|| "没有可用的播放会话".to_string())?;
    Ok(list[idx].clone())
}

fn prefer_source(app: &AppHandle) -> String {
    app.try_state::<crate::state::AppState>()
        .map(|s| s.config().music_source)
        .unwrap_or_default()
}

/// 当前是否用内置本地播放器（而不是接管系统里的播放器）。
pub(crate) fn local_mode(app: &AppHandle) -> bool {
    app.try_state::<crate::state::AppState>()
        .map(|s| s.config().music_mode == "local")
        .unwrap_or(false)
}

fn enumerate(
    m: &GlobalSystemMediaTransportControlsSessionManager,
) -> Result<Vec<GlobalSystemMediaTransportControlsSession>, String> {
    let list = m.GetSessions().map_err(|e| e.to_string())?;
    let n = list.Size().map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(n as usize);
    for i in 0..n {
        if let Ok(s) = list.GetAt(i) {
            out.push(s);
        }
    }
    Ok(out)
}

fn status_of(s: &GlobalSystemMediaTransportControlsSession) -> GlobalSystemMediaTransportControlsSessionPlaybackStatus {
    s.GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .unwrap_or(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Closed)
}

/// 挑会话：绑定了就只认那一个（按 AUMID 精确匹配，其次按关键字包含，
/// 比如绑定串里只写了 `cloudmusic`）；没绑定就自动挑。
fn choose(rows: &[MusicSession], prefer: &str) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let p = prefer.trim().to_ascii_lowercase();
    if !p.is_empty() {
        if let Some(i) = rows.iter().position(|r| r.id.to_ascii_lowercase() == p) {
            return Some(i);
        }
        if let Some(i) = rows.iter().position(|r| r.id.to_ascii_lowercase().contains(&p)) {
            return Some(i);
        }
        // 绑定的播放器已经退出：落回自动，别让卡片一直空着
    }
    // 自动：正在放的最优先；同样播放状态时，认识的音乐播放器优先于浏览器之类
    let mut best: Option<(i32, usize)> = None;
    for (i, r) in rows.iter().enumerate() {
        let score = (r.playing as i32) * 4 + (is_music_app(&r.id) as i32) * 2;
        if best.map(|(s, _)| score > s).unwrap_or(true) {
            best = Some((score, i));
        }
    }
    best.map(|(_, i)| i)
}

/// 「这是音乐播放器，不是网页 / 视频」——自动匹配时给它加分。
fn is_music_app(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    [
        "qqmusic",
        "cloudmusic",
        "netease",
        "kugou",
        "kuwo",
        "spotify",
        "foobar",
        "musicbee",
        "aimp",
        "potplayer",
        "zunemusic",
        "mediaplayer",
    ]
    .iter()
    .any(|k| id.contains(k))
}

/// 「这是浏览器」：网页里放的歌不给歌词。
///
/// 网页音频报上来的歌名常常是标签页标题（`歌名_哔哩哔哩`、`歌名 - YouTube`），
/// 歌手还常常是空的，拿去搜歌词只会配到别人的版本，不如把话说清楚。
fn is_browser(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    ["msedge", "chrome", "firefox", "brave", "vivaldi", "opera"]
        .iter()
        .any(|k| id.contains(k))
}

/// AUMID / 可执行文件路径 → 用户认得出来的名字。
fn app_name(id: &str) -> String {
    let low = id.to_ascii_lowercase();
    let table = [
        ("qqmusic", "QQ音乐"),
        ("cloudmusic", "网易云音乐"),
        ("netease", "网易云音乐"),
        ("kugou", "酷狗音乐"),
        ("kuwo", "酷我音乐"),
        ("spotify", "Spotify"),
        ("foobar", "foobar2000"),
        ("musicbee", "MusicBee"),
        ("aimp", "AIMP"),
        ("potplayer", "PotPlayer"),
        ("zunemusic", "媒体播放器"),
        ("mediaplayer", "媒体播放器"),
        ("msedge", "Edge 浏览器"),
        ("chrome", "Chrome 浏览器"),
        ("firefox", "Firefox 浏览器"),
    ];
    for (k, name) in table {
        if low.contains(k) {
            return name.to_string();
        }
    }
    // 认不出来就拿可执行文件名当名字
    let tail = id.rsplit(['\\', '/']).next().unwrap_or(id);
    let stem = tail.split('.').next().unwrap_or(tail);
    if stem.is_empty() {
        "未知播放器".into()
    } else {
        stem.to_string()
    }
}

/// 歌词缓存键：歌名 + 歌手。同名不同歌手（翻唱）靠这个分开
pub(crate) fn lyric_key(title: &str, artist: &str) -> String {
    let t = title.trim();
    if t.is_empty() {
        return String::new();
    }
    format!("{}|{}", t, artist.trim())
}

/* ------------------------------- 歌词 ------------------------------- */

fn lyric_cached(id: &str) -> Option<Vec<LyricLine>> {
    if id.is_empty() {
        return None;
    }
    let g = LYRIC_CACHE.lock().ok()?;
    g.iter().find(|(k, _)| k == id).map(|(_, v)| v.clone())
}

fn lyric_store(id: &str, lines: Vec<LyricLine>) {
    if let Ok(mut g) = LYRIC_CACHE.lock() {
        g.retain(|(k, _)| k != id);
        g.insert(0, (id.to_string(), lines));
        g.truncate(LYRIC_CACHE_MAX);
    }
}

/// 记下这首歌的歌词来自哪个本地 .lrc（在线匹配来的没有记录）。
fn local_mark(id: &str, path: PathBuf) {
    if let Ok(mut g) = LYRIC_LOCAL.lock() {
        g.retain(|(k, _)| k != id);
        g.insert(0, (id.to_string(), path));
        g.truncate(LYRIC_CACHE_MAX);
    }
}

/// 这首歌手动选过哪份歌词（`LyricCandidate.id`）；空 = 自动。
fn pick_of(app: &AppHandle, id: &str) -> String {
    if id.is_empty() {
        return String::new();
    }
    app.try_state::<crate::state::AppState>()
        .map(|s| s.config().lyric_picks.get(id).cloned().unwrap_or_default())
        .unwrap_or_default()
}

/// 当前歌词若来自本地 `.lrc`，给出文件名（不含扩展名）；空 = 不是本地来的。
fn local_name(id: &str) -> String {
    let Ok(g) = LYRIC_LOCAL.lock() else {
        return String::new();
    };
    g.iter()
        .find(|(k, _)| k == id)
        .and_then(|(_, p)| p.file_stem())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// 当前歌词在本地的来源文件（保存歌词时判断是不是已经有了）。
pub fn lyric_origin(id: &str) -> Option<PathBuf> {
    let g = LYRIC_LOCAL.lock().ok()?;
    g.iter().find(|(k, _)| k == id).map(|(_, p)| p.clone())
}

/// 刚保存到本地的歌词，立刻记成「来自本地」，同一首歌不会重复写盘。
pub fn remember_local(id: &str, path: PathBuf) {
    local_mark(id, path);
}

/// 缓存里的歌词正文。
pub fn lyric_lines(id: &str) -> Option<Vec<LyricLine>> {
    lyric_cached(id)
}

/// 最近一份完整快照（含歌词），给命令用。
pub fn current_snapshot() -> Option<MusicSnapshot> {
    LAST.lock().ok().and_then(|g| g.clone())
}

/// 歌词目录变了：清掉当前这首歌的缓存，下一拍重新走「本地 → 在线」。
pub fn invalidate_lyric() {
    if let Ok(mut g) = LAST.lock() {
        if let Some(s) = g.as_mut() {
            let id = s.lyric_id.clone();
            s.lyric.clear();
            if let Ok(mut c) = LYRIC_CACHE.lock() {
                c.retain(|(k, _)| k != &id);
            }
            if let Ok(mut l) = LYRIC_LOCAL.lock() {
                l.retain(|(k, _)| k != &id);
            }
        }
    }
    LYRIC_RELOAD.store(true, Ordering::SeqCst);
    request(Action::Refresh);
}

fn candidates_cached(id: &str) -> Option<Vec<LyricCandidate>> {
    if id.is_empty() {
        return None;
    }
    let g = LYRIC_CANDIDATES.lock().ok()?;
    g.iter().find(|(k, _)| k == id).map(|(_, v)| v.clone())
}

fn candidates_store(id: &str, list: Vec<LyricCandidate>) {
    if id.is_empty() {
        return;
    }
    if let Ok(mut g) = LYRIC_CANDIDATES.lock() {
        g.retain(|(k, _)| k != id);
        g.insert(0, (id.to_string(), list));
        g.truncate(LYRIC_CANDIDATES_MAX);
    }
}

/// 查歌词走独立线程：网络慢的时候不能把播放状态和按钮一起拖住。
fn fetch_lyric(app: AppHandle, id: String, title: String, artist: String) {
    if id.is_empty() || title.trim().is_empty() {
        return;
    }
    {
        let Ok(mut busy) = LYRIC_BUSY.lock() else { return };
        if busy.iter().any(|x| x == &id) {
            return;
        }
        busy.push(id.clone());
    }

    std::thread::spawn(move || {
        let candidates = search_lyric_candidates(&title, &artist);
        // 用户选过就用选中的那条；没选（或候选已失效）才退回自动排序第一
        let pick = app
            .try_state::<crate::state::AppState>()
            .map(|s| {
                s.config()
                    .lyric_picks
                    .get(&id)
                    .cloned()
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let lines = candidates
            .iter()
            .find(|c| !pick.is_empty() && c.id == pick)
            .or_else(|| candidates.first())
            .map(|c| c.lines.clone())
            .unwrap_or_default();

        if let Ok(mut busy) = LYRIC_BUSY.lock() {
            busy.retain(|x| x != &id);
        }
        // 查不到也要记一笔（空数组）：下一拍不必再为同一首歌反复重试
        lyric_store(&id, lines.clone());
        candidates_store(&id, candidates.clone());
        // 缓存里那一帧也补上歌词：稍后才挂载的卡片走 music_snapshot 才拿得到正文
        if let Ok(mut g) = LAST.lock() {
            if let Some(s) = g.as_mut() {
                if s.lyric_id == id {
                    s.lyric = lines.clone();
                }
            }
        }
        let _ = app.emit(
            "music:lyric",
            &serde_json::json!({ "id": id, "lines": lines }),
        );
        let _ = app.emit(
            "music:lyric-candidates",
            &serde_json::json!({ "id": id, "candidates": candidates }),
        );
    });
}

/// 只重搜候选、不动正在显示的那份词。
///
/// 「重新匹配」要的是「换一批给我挑」：当前这版可能正是用户嫌错的那份，
/// 但在他选之前不该替他把卡片上的歌词换掉——尤其本地目录命中的情况。
fn refetch_candidates(app: AppHandle, id: String, title: String, artist: String) {
    if id.is_empty() || title.trim().is_empty() {
        return;
    }
    {
        let Ok(mut busy) = LYRIC_BUSY.lock() else { return };
        if busy.iter().any(|x| x == &id) {
            return; // 已经有一轮在搜，等它把结果推回去
        }
        busy.push(id.clone());
    }
    std::thread::spawn(move || {
        let candidates = search_lyric_candidates(&title, &artist);
        if let Ok(mut busy) = LYRIC_BUSY.lock() {
            busy.retain(|x| x != &id);
        }
        candidates_store(&id, candidates.clone());
        let _ = app.emit(
            "music:lyric-candidates",
            &serde_json::json!({ "id": id, "candidates": candidates }),
        );
    });
}

/// 搜索结果在取 LRC 之前的中间形态，rank 是搜索返回的先后。
#[derive(Clone)]
struct RawCandidate {
    id: String,
    source: &'static str,
    source_name: &'static str,
    title: String,
    artist: String,
    album: String,
    rank: usize,
}

/// 歌名/歌手越贴近正在播的曲目分越高；同分时搜索靠前、网易云略优先。
///
/// 括号里的版本说明（`(Live)` / `【伴奏】` / `[Remastered]`）先剥掉再比：
/// 播放器报的是「晴天」，搜索结果常是「晴天 (Live)」，只比原串会直接判成不匹配。
fn candidate_score(title: &str, artist: &str, c: &RawCandidate) -> i32 {
    let want_title = normalize(title);
    let got_title = normalize(&c.title);
    let want_bare = bare_title(title);
    let got_bare = bare_title(&c.title);
    let want_artist = normalize(artist);
    let got_artist = normalize(&c.artist);
    let mut score = 0;
    if got_title == want_title || (!want_bare.is_empty() && got_bare == want_bare) {
        score += 8;
    } else if !want_title.is_empty()
        && (got_title.contains(&want_title) || want_title.contains(&got_title))
    {
        score += 4;
    }
    if !want_artist.is_empty() {
        if got_artist == want_artist {
            score += 6;
        } else if got_artist.contains(&want_artist) || want_artist.contains(&got_artist) {
            score += 3;
        } else if got_artist.is_empty() {
            // 条目没写歌手，至少不算「明确是别人唱的」
            score -= 2;
        } else {
            // 同名不同人（翻唱、同名曲）是错词的主要来源，压一压
            score -= 4;
        }
    }
    score -= c.rank.min(5) as i32;
    if c.source == "netease" {
        score += 1;
    }
    score
}

/// 剥掉方括号 / 圆括号里的内容再归一化：`晴天 (Live)` → `晴天`。
fn bare_title(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '(' | '（' | '[' | '【' | '〔' | '《' => depth += 1,
            ')' | '）' | ']' | '】' | '〕' | '》' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    normalize(&out)
}

/// 网易云：搜索接口公开，一次拿八条歌，再由调用方取前几条的 LRC。
fn netease_candidates(title: &str, artist: &str) -> Vec<RawCandidate> {
    let q = enc(&format!("{title} {artist}"));
    let url = format!(
        "https://music.163.com/api/search/get/web?csrf_token=&s={q}&type=1&offset=0&total=true&limit=8"
    );
    let Some(json) = http_json(&url, "https://music.163.com/") else {
        return Vec::new();
    };
    let Some(songs) = json.pointer("/result/songs").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    songs
        .iter()
        .take(8)
        .enumerate()
        .filter_map(|(rank, s)| {
            let song_id = s.get("id")?.as_i64()?;
            let name = s.get("name")?.as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let artist_name = s
                .get("artists")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let album = s
                .get("album")
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            Some(RawCandidate {
                id: format!("netease:{song_id}"),
                source: "netease",
                source_name: "网易云音乐",
                title: name.to_string(),
                artist: artist_name.to_string(),
                album: album.to_string(),
                rank,
            })
        })
        .collect()
}

/// QQ音乐：网易云没凑够三条时补进来，两家都是公开接口。
fn qq_candidates(title: &str, artist: &str) -> Vec<RawCandidate> {
    let q = enc(&format!("{title} {artist}"));
    let url =
        format!("https://c.y.qq.com/soso/fcgi-bin/client_search_cp?w={q}&format=json&n=8&p=1&cr=1");
    let Some(json) = http_json(&url, "https://y.qq.com/") else {
        return Vec::new();
    };
    let Some(list) = json.pointer("/data/song/list").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .take(8)
        .enumerate()
        .filter_map(|(rank, s)| {
            let mid = s.get("songmid")?.as_str()?;
            let name = s.get("songname")?.as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let artist_name = s
                .get("singer")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let album = s
                .get("albumname")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            Some(RawCandidate {
                id: format!("qq:{mid}"),
                source: "qq",
                source_name: "QQ音乐",
                title: name.to_string(),
                artist: artist_name.to_string(),
                album: album.to_string(),
                rank,
            })
        })
        .collect()
}

/// 取一条候选的 LRC。取不到的候选直接丢掉，不让「暂无歌词」占掉三个位置。
fn candidate_lines(c: &RawCandidate) -> Vec<LyricLine> {
    if c.source == "netease" {
        let Some(song_id) = c.id.strip_prefix("netease:") else {
            return Vec::new();
        };
        let url = format!("https://music.163.com/api/song/lyric?id={song_id}&lv=1&kv=1&tv=-1");
        let Some(json) = http_json(&url, "https://music.163.com/") else {
            return Vec::new();
        };
        let Some(lrc) = json.pointer("/lrc/lyric").and_then(|v| v.as_str()) else {
            return Vec::new();
        };
        return parse_lrc(lrc);
    }
    let Some(mid) = c.id.strip_prefix("qq:") else {
        return Vec::new();
    };
    let url = format!(
        "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={mid}&format=json&nobase64=1"
    );
    let Some(json) = http_json(&url, "https://y.qq.com/portal/player.html") else {
        return Vec::new();
    };
    let Some(text) = json.get("lyric").and_then(|v| v.as_str()) else {
        return Vec::new();
    };
    parse_lrc(&unescape_entities(text))
}

/// 两家搜索结果合并、去重、打分，最多返回五条带正文的候选。
///
/// 五条而不是三条：同名不同版本（Live、翻唱、伴奏）很常见，三份经常不够用户挑；
/// 取 LRC 是逐条联网，所以上限压在八条、凑够五条就停。
fn search_lyric_candidates(title: &str, artist: &str) -> Vec<LyricCandidate> {
    let mut raw = netease_candidates(title, artist);
    raw.extend(qq_candidates(title, artist));
    let mut seen = std::collections::BTreeSet::new();
    raw.retain(|c| {
        let key = format!("{}|{}", normalize(&c.title), normalize(&c.artist));
        seen.insert(key)
    });
    raw.sort_by(|a, b| {
        candidate_score(title, artist, b).cmp(&candidate_score(title, artist, a))
    });

    let mut out = Vec::new();
    // 最多试八条：前五条没歌词时还有替补，但不至于为这首歌唱十几次网络请求
    for c in raw.into_iter().take(8) {
        let lines = candidate_lines(&c);
        if lines.is_empty() {
            continue;
        }
        out.push(LyricCandidate {
            id: c.id,
            source: c.source.to_string(),
            source_name: c.source_name.to_string(),
            title: c.title,
            artist: c.artist,
            album: c.album,
            lines,
        });
        if out.len() >= 5 {
            break;
        }
    }
    out
}

fn http_json(url: &str, referer: &str) -> Option<serde_json::Value> {
    let body = tauri::async_runtime::block_on(async {
        crate::http::get(url, Duration::from_secs(8))
            .header("Referer", referer)
            .header("Accept", "application/json, text/plain, */*")
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()
    })?;
    serde_json::from_str(&body).ok()
}

/// LRC → 带时间轴的行。支持一行挂多个时间戳（`[00:10.00][01:20.00]副歌`）。
pub fn parse_lrc(text: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim();
        if rest.is_empty() {
            continue;
        }
        let mut times = Vec::new();
        while rest.starts_with('[') {
            let Some(end) = rest.find(']') else { break };
            match parse_stamp(&rest[1..end]) {
                Some(ms) => {
                    times.push(ms);
                    rest = rest[end + 1..].trim_start();
                }
                // [ti:]、[ar:]、[by:] 这类标签直接跳过整行
                None => break,
            }
        }
        if times.is_empty() {
            continue;
        }
        let s = rest.trim();
        // 只有时间戳没有正文的行（间奏标记）不占歌词位
        if s.is_empty() {
            continue;
        }
        for t in times {
            out.push(LyricLine {
                t,
                s: s.to_string(),
            });
        }
    }
    out.sort_by_key(|l| l.t);
    out
}

/// `mm:ss` / `mm:ss.xx` / `mm:ss.xxx` → 毫秒
fn parse_stamp(tag: &str) -> Option<i64> {
    let (m, rest) = tag.split_once(':')?;
    let m: i64 = m.trim().parse().ok()?;
    let (s, frac) = match rest.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    let s: i64 = s.trim().parse().ok()?;
    let ms = match frac {
        Some(f) => {
            let digits: String = f.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                0
            } else {
                let v: i64 = digits.parse().ok()?;
                match digits.len() {
                    1 => v * 100,
                    2 => v * 10,
                    3 => v,
                    n => v / 10i64.pow((n - 3) as u32),
                }
            }
        }
        None => 0,
    };
    Some(m * 60_000 + s * 1000 + ms)
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn unescape_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';') else { break };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            _ => ent
                .strip_prefix('#')
                .and_then(|n| n.parse::<u32>().ok())
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 百分号编码。搜索词里有中文，不能直接拼进 URL。
fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/* ------------------------------ 音频电平线程 ------------------------------ */

fn level_loop(app: AppHandle) {
    while !crate::is_shutting_down() {
        if !music_widget_on(&app) {
            // 没有音乐卡：不抓音频，等一会儿再看一眼
            std::thread::sleep(Duration::from_millis(900));
            continue;
        }
        if let Err(e) = capture(&app) {
            eprintln!("[music] 音频回环中断：{e}");
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

/// 桌面上有没有（显示的）音乐卡。没有就不必抓音频。
fn music_widget_on(app: &AppHandle) -> bool {
    app.try_state::<crate::state::AppState>()
        .map(|s| {
            s.config()
                .widgets
                .iter()
                .any(|w| w.kind == "music" && w.visible)
        })
        .unwrap_or(false)
}

/// 控制中心的「音乐控制」页也要看实时状态：没有音乐卡但控制中心开着时照样推事件。
fn hub_open(app: &AppHandle) -> bool {
    app.get_webview_window("hub")
        .map(|w| w.is_visible().unwrap_or(false))
        .unwrap_or(false)
}

#[cfg(windows)]
fn capture(app: &AppHandle) -> Result<(), String> {
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    // 共享模式的混音格式：3 = IEEE float，1 = PCM。扩展格式（0xFFFE）按位深判断，
    // 实际桌面混音几乎全是 32 位浮点。
    const WAVE_FORMAT_PCM_TAG: u32 = 1;
    const WAVE_FORMAT_FLOAT_TAG: u32 = 3;
    const WAVE_FORMAT_EXTENSIBLE_TAG: u32 = 0xFFFE;

    unsafe {
        // 已经初始化过（或线程在别的套间）就沿用，不必强求
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| format!("没有可用的播放设备：{e}"))?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|e| e.to_string())?;
        let fmt = client.GetMixFormat().map_err(|e| e.to_string())?;
        let rate = (*fmt).nSamplesPerSec as f32;
        let channels = (*fmt).nChannels.max(1) as usize;
        let bits = (*fmt).wBitsPerSample as usize;
        let tag = (*fmt).wFormatTag as u32;
        let is_float = bits == 32 && (tag == WAVE_FORMAT_FLOAT_TAG || tag == WAVE_FORMAT_EXTENSIBLE_TAG);
        let is_pcm16 = bits == 16 && (tag == WAVE_FORMAT_PCM_TAG || tag == WAVE_FORMAT_EXTENSIBLE_TAG);

        // 回环只能共享模式；缓冲时长交给系统（0），每 50ms 取一次。
        let init = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            0,
            0,
            fmt,
            None,
        );
        // GetMixFormat 的内存是 CoTaskMemAlloc 出来的，Initialize 用完就该还
        CoTaskMemFree(Some(fmt as *const core::ffi::c_void));
        init.map_err(|e| format!("初始化回环失败：{e}"))?;
        let cap: IAudioCaptureClient = client.GetService().map_err(|e| e.to_string())?;
        client.Start().map_err(|e| e.to_string())?;

        // 一阶低通串出来的三段：低频 / 中频 / 高频。
        // 只有三个数，不需要 FFT，肉眼能看出鼓点和人声就够了。
        let a_low = 1.0 - (-2.0 * std::f32::consts::PI * 180.0 / rate).exp();
        let a_mid = 1.0 - (-2.0 * std::f32::consts::PI * 2200.0 / rate).exp();
        let mut lp_low = 0.0f32;
        let mut lp_mid = 0.0f32;

        let mut quiet = 0u32;
        let mut last_emit = Instant::now() - Duration::from_millis(60);
        // 卡片在不在每秒看一次就够：`config()` 是整份克隆，不能每 20ms 查一遍
        let mut tick = 0u32;

        while !crate::is_shutting_down() {
            if tick % 50 == 0 && !music_widget_on(app) {
                break;
            }
            tick = tick.wrapping_add(1);
            let packet = cap.GetNextPacketSize().map_err(|e| e.to_string())?;
            if packet == 0 {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames: u32 = 0;
            let mut flags: u32 = 0;
            cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                .map_err(|e| e.to_string())?;

            let (mut e_low, mut e_mid, mut e_high, mut n) = (0.0f64, 0.0f64, 0.0f64, 0usize);
            // AUDCLNT_BUFFERFLAGS_SILENT = 0x2：静音包里指针可能是空的，直接跳过
            let silent_packet = flags & 0x2 != 0;
            if !silent_packet && !data.is_null() && frames > 0 {
                for i in 0..frames as usize {
                    let mut mono = 0.0f32;
                    for c in 0..channels {
                        let idx = i * channels + c;
                        let v = if is_float {
                            let p = data.add(idx * 4) as *const f32;
                            *p
                        } else if is_pcm16 {
                            let p = data.add(idx * 2) as *const i16;
                            *p as f32 / 32768.0
                        } else {
                            0.0
                        };
                        mono += v;
                    }
                    mono /= channels as f32;

                    lp_low += a_low * (mono - lp_low);
                    lp_mid += a_mid * (mono - lp_mid);
                    let low = lp_low;
                    let mid = lp_mid - lp_low;
                    let high = mono - lp_mid;
                    e_low += (low * low) as f64;
                    e_mid += (mid * mid) as f64;
                    e_high += (high * high) as f64;
                    n += 1;
                }
            }
            cap.ReleaseBuffer(frames).map_err(|e| e.to_string())?;

            let norm = |e: f64, gain: f64| -> f32 {
                if n == 0 {
                    return 0.0;
                }
                let rms = (e / n as f64).sqrt() * gain;
                // 开方压一下动态，小音量也有起伏，大音量不顶着 1
                (rms.sqrt() as f32).clamp(0.0, 1.0)
            };
            let level = Level {
                low: norm(e_low, 3.2),
                mid: norm(e_mid, 5.0),
                high: norm(e_high, 7.0),
            };

            // 静音时不必 20Hz 空推事件：降到一个呼吸级
            let silent = level.low < 0.01 && level.mid < 0.01 && level.high < 0.01;
            quiet = if silent { quiet.saturating_add(1) } else { 0 };
            if quiet > 20 {
                if last_emit.elapsed() >= Duration::from_millis(200) {
                    last_emit = Instant::now();
                    let _ = app.emit("music:level", Level::default());
                }
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }

            if last_emit.elapsed() >= Duration::from_millis(50) {
                last_emit = Instant::now();
                let _ = app.emit("music:level", level);
            }
        }
        let _ = client.Stop();
    }
    Ok(())
}

#[cfg(not(windows))]
fn capture(_app: &AppHandle) -> Result<(), String> {
    Err("仅 Windows".into())
}

/* -------------------------------- 单测 -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrc_keeps_timeline_and_drops_metadata() {
        let text = "[ti:晴天]\n[ar:周杰伦]\n[00:00.000] 作词 : 周杰伦\n[00:12.34]故事的小黄花\n[01:02]从出生那年就飘着\n";
        let lines = parse_lrc(text);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].t, 0);
        assert_eq!(lines[1].t, 12_340);
        assert_eq!(lines[2].t, 62_000);
        assert_eq!(lines[2].s, "从出生那年就飘着");
    }

    #[test]
    fn lrc_doubles_up_shared_chorus_lines() {
        let lines = parse_lrc("[00:10.00][00:40.00]副歌\n");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].t, 10_000);
        assert_eq!(lines[1].t, 40_000);
        assert_eq!(lines[0].s, "副歌");
    }

    #[test]
    fn lrc_ignores_timestamp_only_lines() {
        assert!(parse_lrc("[00:01.00]\n[00:02.00]  \n").is_empty());
    }

    #[test]
    fn bare_title_drops_version_notes() {
        assert_eq!(bare_title("晴天 (Live)"), "晴天");
        assert_eq!(bare_title("晴天【伴奏】"), "晴天");
        assert_eq!(bare_title("晴天 [Remastered]"), "晴天");
        // 括号外还有字：括号里的内容整段丢掉，不把前后粘成一个词
        assert_eq!(bare_title("晴天（前奏）晴天"), "晴天晴天");
    }

    #[test]
    fn score_prefers_same_artist_and_punishes_other_singer() {
        let mk = |title: &str, artist: &str, rank: usize| RawCandidate {
            id: format!("{title}-{artist}"),
            source: "qq",
            source_name: "QQ音乐",
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            rank,
        };
        // 同名不同人排得更靠前（rank 0），也不该赢过歌手对得上的那条
        let other = mk("晴天", "张三", 0);
        let same = mk("晴天", "周杰伦", 2);
        assert!(candidate_score("晴天", "周杰伦", &same) > candidate_score("晴天", "周杰伦", &other));
        // 带版本说明的同一首歌仍按「歌名一致」算，不至于掉到 4 分那档
        let live = mk("晴天 (Live)", "周杰伦", 1);
        assert!(candidate_score("晴天", "周杰伦", &live) > candidate_score("晴天", "周杰伦", &other));
    }

    #[test]
    fn auto_pick_prefers_playing_music_app_over_paused_browser() {
        let rows = vec![
            MusicSession {
                id: "C:\\Program Files\\Google\\Chrome\\chrome.exe".into(),
                app: "Chrome 浏览器".into(),
                playing: false,
                title: "视频".into(),
                artist: String::new(),
            },
            MusicSession {
                id: "cloudmusic.exe".into(),
                app: "网易云音乐".into(),
                playing: true,
                title: "晴天".into(),
                artist: "周杰伦".into(),
            },
        ];
        assert_eq!(choose(&rows, ""), Some(1));
    }

    /// 浏览器在放、音乐播放器停着时，自动匹配要选中浏览器
    #[test]
    fn auto_pick_takes_the_playing_browser() {
        let rows = vec![
            MusicSession {
                id: "QQMusic.exe".into(),
                app: "QQ音乐".into(),
                playing: false,
                title: String::new(),
                artist: String::new(),
            },
            MusicSession {
                id: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe".into(),
                app: "Edge 浏览器".into(),
                playing: true,
                title: "晴天".into(),
                artist: "周杰伦".into(),
            },
        ];
        assert_eq!(choose(&rows, ""), Some(1));
    }

    #[test]
    fn browsers_are_told_apart_from_music_players() {
        for id in [
            "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
            "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
            "firefox.exe",
            "C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe",
            "MSEdge",
        ] {
            assert!(is_browser(id), "{id} 应该认成浏览器");
        }
        for id in ["QQMusic.exe", "cloudmusic.exe", "spotify.exe", "local"] {
            assert!(!is_browser(id), "{id} 不是浏览器");
        }
        // 浏览器不该被当成音乐播放器加分
        assert!(!is_music_app("C:\\Program Files\\Google\\Chrome\\chrome.exe"));
    }

    #[test]
    fn pinned_source_wins_over_a_playing_one() {
        let rows = vec![
            MusicSession {
                id: "QQMusic.exe".into(),
                app: "QQ音乐".into(),
                playing: false,
                title: String::new(),
                artist: String::new(),
            },
            MusicSession {
                id: "spotify.exe".into(),
                app: "Spotify".into(),
                playing: true,
                title: String::new(),
                artist: String::new(),
            },
        ];
        assert_eq!(choose(&rows, "qqmusic.exe"), Some(0));
        // 绑定串只写了一半关键字也能命中
        assert_eq!(choose(&rows, "QQMusic"), Some(0));
    }

    #[test]
    fn missing_pinned_app_falls_back_to_auto() {
        let rows = vec![MusicSession {
            id: "spotify.exe".into(),
            app: "Spotify".into(),
            playing: true,
            title: String::new(),
            artist: String::new(),
        }];
        assert_eq!(choose(&rows, "cloudmusic.exe"), Some(0));
        assert_eq!(choose(&rows, ""), Some(0));
        assert_eq!(choose(&[], ""), None);
    }

    #[test]
    fn names_are_recognised_from_aumid_or_path() {
        assert_eq!(app_name("QQMusic.exe"), "QQ音乐");
        assert_eq!(app_name("C:\\Program Files\\Netease\\CloudMusic\\cloudmusic.exe"), "网易云音乐");
        assert_eq!(app_name("SomePlayer.exe"), "SomePlayer");
        assert_eq!(app_name(""), "未知播放器");
    }

    #[test]
    fn search_terms_are_percent_encoded() {
        assert_eq!(enc("晴天 Jay"), "%E6%99%B4%E5%A4%A9%20Jay");
    }

    #[test]
    fn lyric_keys_separate_covers_by_artist() {
        assert_eq!(lyric_key("晴天", "周杰伦"), "晴天|周杰伦");
        assert_eq!(lyric_key("  ", "x"), "");
    }

    #[test]
    fn html_entities_in_qq_lyrics_are_unescaped() {
        assert_eq!(unescape_entities("a&#10;b&amp;c"), "a\nb&c");
    }

    #[test]
    fn lyric_candidates_prefer_exact_song_and_earlier_rank() {
        let first = RawCandidate {
            id: "netease:1".into(),
            source: "netease",
            source_name: "网易云音乐",
            title: "晴天".into(),
            artist: "周杰伦".into(),
            album: String::new(),
            rank: 0,
        };
        let exact = candidate_score("晴天", "周杰伦", &first);
        let wrong_artist = candidate_score("晴天", "其他歌手", &first);
        assert!(exact > wrong_artist, "歌手对得上的候选应该排在前面");

        let later = RawCandidate { rank: 4, ..first.clone() };
        assert!(
            exact > candidate_score("晴天", "周杰伦", &later),
            "同名同歌手时搜索靠前的候选优先"
        );
    }

    /// 诊断用：连读几拍，把枚举到的会话和媒体属性打出来，排查「某家浏览器不认识」。
    ///   `cargo test -- --ignored --nocapture dumps_sessions`
    /// 第一拍读不到歌名、第二拍才有的，就是这次改成「异步收起」的那种慢会话。
    #[test]
    #[ignore]
    fn dumps_sessions() {
        unsafe {
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let m = request_manager().expect("拿不到会话管理器");
        for round in 0..3 {
            let snap = read_snapshot(&m, "").expect("读快照失败");
            let rows = sessions();
            eprintln!(
                "[round {round}] 会话 {} 个，选中 {}({}) 「{}」",
                rows.len(),
                snap.app,
                snap.source,
                snap.title
            );
            for r in &rows {
                eprintln!(
                    "  - {}（{}）playing={} title={:?} artist={:?}",
                    r.app, r.id, r.playing, r.title, r.artist
                );
            }
            std::thread::sleep(Duration::from_millis(700));
        }
    }
}
