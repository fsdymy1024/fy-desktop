//! 内置本地播放器（只在 `local-player` 特性下编译）。
//!
//! 和 `music.rs` 里那条 SMTC 链并存：`music_mode == "local"` 时由这里产出
//! **同形的 `MusicSnapshot`** 并接管播放控制，卡片、歌词、可视化都不感知来源。
//!
//! 分工：
//! - 一条播放线程独占 rodio 的 `MixerDeviceSink` + `Player`（音频流不是 `Send`，
//!   必须待在同一个线程里），命令走 `mpsc`，状态写回 `STATE`。
//! - 扫描线程递归读文件夹，`lofty` 取标签，扫完把曲库交给播放线程并发事件。
//! - 状态线程（`music.rs`）每拍读 [`snapshot`]，套上歌词管线，再统一广播。

use serde::Serialize;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use lofty::prelude::{Accessor, AudioFile, TaggedFileExt};
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use tauri::{AppHandle, Emitter, Manager};

use crate::music::MusicSnapshot;

/// 曲库里的一个文件。`dur` 来自标签，未知时是 0（播放中会退回解码时长）。
#[derive(Debug, Clone, Serialize, Default)]
pub struct Track {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub dur: i64,
}

/// 播放引擎的对外可见状态。状态线程只读，播放线程只写。
struct State {
    tracks: Vec<Track>,
    index: Option<usize>,
    playing: bool,
    pos: i64,
    /// 当前曲目的真实时长：标签里的时长缺失时用它兜底
    dur: i64,
    scanning: bool,
    error: String,
    /// 扫到但解不开的加密文件数（QQ 音乐 .mflac/.mgg 之类），只用来在界面上说明原因
    locked: usize,
}

static STATE: Mutex<State> = Mutex::new(State {
    tracks: Vec::new(),
    index: None,
    playing: false,
    pos: 0,
    dur: 0,
    scanning: false,
    error: String::new(),
    locked: 0,
});

/// 播放线程的命令入口。首次 [`spawn`] 时装上。
static CMD: OnceLock<Sender<Cmd>> = OnceLock::new();
/// 播放线程要用它读配置、发事件。
static APP: OnceLock<AppHandle> = OnceLock::new();

enum Cmd {
    PlayIndex(usize),
    Toggle,
    Next,
    Prev,
    Seek(i64),
    Volume(f64),
    Library(Vec<Track>),
    /// 停掉并清空当前曲目（切回系统播放器时用，别让两路声音叠在一起）
    Stop,
    /// 播放顺序：`order`（顺序）/ `shuffle`（随机）
    Order(String),
}

/* ------------------------------ 对外接口 ------------------------------ */

/// 起播放线程 + 首次扫描。进程启动调一次即可，重复调用没有副作用。
pub fn spawn(app: AppHandle) {
    let _ = APP.set(app.clone());

    let (tx, rx) = mpsc::channel();
    if CMD.set(tx).is_err() {
        return; // 已经起过一次
    }
    let _ = std::thread::Builder::new()
        .name("fy-player".into())
        .spawn(move || engine_loop(rx));

    if crate::music::local_mode(&app) {
        rescan(&app);
    }
}

/// 重新扫全部文件夹。扫描在独立线程里跑，别拖住命令/UI。
pub fn rescan(app: &AppHandle) {
    {
        let mut st = match STATE.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if st.scanning {
            return; // 正在扫，别叠一层
        }
        st.scanning = true;
        st.error.clear();
    }
    // 扫描开始时把上一轮的曲库带上：控制中心的列表不该在重扫期间闪成空
    let existing = library();
    let _ = app.emit(
        "music:library",
        &serde_json::json!({ "scanning": true, "tracks": existing, "locked": locked() }),
    );

    let folders = read_folders(app);
    let app2 = app.clone();
    let _ = std::thread::Builder::new()
        .name("fy-player-scan".into())
        .spawn(move || {
            let (tracks, locked) = scan_folders(&folders);
            if let Ok(mut st) = STATE.lock() {
                st.tracks = tracks.clone();
                st.locked = locked;
                st.scanning = false;
            }
            // 交给播放线程：曲库换了，当前索引可能失效
            if let Some(tx) = CMD.get() {
                let _ = tx.send(Cmd::Library(tracks.clone()));
            }
            let _ = app2.emit(
                "music:library",
                &serde_json::json!({ "scanning": false, "tracks": tracks, "locked": locked }),
            );
        });
}

/// 当前曲库（控制中心列表用）。
pub fn library() -> Vec<Track> {
    STATE.lock().map(|g| g.tracks.clone()).unwrap_or_default()
}

/// 被跳过的加密文件数：曲库里没有它们，但界面上要说清楚为什么。
pub fn locked() -> usize {
    STATE.lock().map(|g| g.locked).unwrap_or(0)
}

/// 当前扫描状态与错误，给控制中心显示。
pub fn scan_state() -> (bool, String) {
    STATE
        .lock()
        .map(|g| (g.scanning, g.error.clone()))
        .unwrap_or((false, String::new()))
}

/// 状态线程每拍调用：产出与 SMTC 同形的快照。
pub fn snapshot() -> Option<MusicSnapshot> {
    let st = STATE.lock().ok()?;
    let Some(i) = st.index else {
        return Some(MusicSnapshot::default());
    };
    let Some(t) = st.tracks.get(i) else {
        return Some(MusicSnapshot::default());
    };
    Some(MusicSnapshot {
        source: "local".into(),
        app: "本地音乐".into(),
        title: t.title.clone(),
        artist: t.artist.clone(),
        album: t.album.clone(),
        playing: st.playing,
        pos: st.pos,
        // 标签里没写时长的曲目退回解码器报的时长；都没有就留 0，卡片按未知处理
        dur: if t.dur > 0 { t.dur } else { st.dur },
        prev: !st.tracks.is_empty(),
        next: !st.tracks.is_empty(),
        lyric_id: crate::music::lyric_key(&t.title, &t.artist),
        // 本地播放器的词同样可能来自歌词目录，具体来源由状态线程按索引补
        lyric_src: String::new(),
        lyric: Vec::new(),
    })
}

/// 路由播放控制：动作名和 SMTC 那条保持一致。
pub fn control(action: &str, position: Option<i64>) -> Result<(), String> {
    let tx = CMD.get().ok_or_else(|| "本地播放器未启动".to_string())?;
    let cmd = match action {
        "toggle" => Cmd::Toggle,
        "next" => Cmd::Next,
        "prev" => Cmd::Prev,
        "seek" => Cmd::Seek(position.unwrap_or(0).max(0)),
        other => return Err(format!("未知的音乐操作：{other}")),
    };
    tx.send(cmd).map_err(|e| e.to_string())
}

/// 直接播曲库第 index 首（控制中心点列表用）。
pub fn play_index(index: usize) -> Result<(), String> {
    let tx = CMD.get().ok_or_else(|| "本地播放器未启动".to_string())?;
    tx.send(Cmd::PlayIndex(index)).map_err(|e| e.to_string())
}

/// 设置音量 0..1（调用方负责落盘到配置）。
pub fn set_volume(volume: f64) -> Result<(), String> {
    let tx = CMD.get().ok_or_else(|| "本地播放器未启动".to_string())?;
    tx.send(Cmd::Volume(volume.clamp(0.0, 1.0)))
        .map_err(|e| e.to_string())
}

/// 停止本地播放。切回系统播放器时调用，避免两路声音同时响。
pub fn stop() {
    if let Some(tx) = CMD.get() {
        let _ = tx.send(Cmd::Stop);
    }
}

/// 切换播放顺序（顺序 / 随机）。调用方负责落盘到配置。
pub fn set_order(order: String) -> Result<(), String> {
    let tx = CMD.get().ok_or_else(|| "本地播放器未启动".to_string())?;
    tx.send(Cmd::Order(order)).map_err(|e| e.to_string())
}

/* ------------------------------ 播放线程 ------------------------------ */

/// 音频输出。**只在真的要播时才打开**：默认走 SMTC 的用户不该被一个闲置的
/// 输出流一直占着音频设备（还会让系统音频引擎保持唤醒）。
struct Engine {
    // sink 必须活到 Player 用完，否则流一关就没声了
    _sink: MixerDeviceSink,
    player: Player,
}

impl Engine {
    fn open(volume: f64) -> Result<Engine, String> {
        let sink = DeviceSinkBuilder::open_default_sink()
            .map_err(|e| format!("打不开音频输出设备：{e}"))?;
        let player = Player::connect_new(sink.mixer());
        player.set_volume(volume as f32);
        Ok(Engine { _sink: sink, player })
    }
}

/// 拿到播放器；第一次用到时才开设备，失败把原因写进 STATE 给控制中心看。
fn with_engine<R>(
    engine: &mut Option<Engine>,
    volume: f64,
    f: impl FnOnce(&Player) -> R,
) -> Option<R> {
    if engine.is_none() {
        match Engine::open(volume) {
            Ok(e) => {
                *engine = Some(e);
                // 之前打不开设备的错误已经过时了
                if let Ok(mut st) = STATE.lock() {
                    st.error.clear();
                }
            }
            Err(msg) => {
                eprintln!("[player] {msg}");
                if let Ok(mut st) = STATE.lock() {
                    st.error = msg;
                }
                return None;
            }
        }
    }
    engine.as_ref().map(|e| f(&e.player))
}

fn engine_loop(rx: Receiver<Cmd>) {
    let mut engine: Option<Engine> = None;

    let mut tracks: Vec<Track> = library();
    let mut current: Option<usize> = None;
    let mut playing = false;
    let mut volume = APP
        .get()
        .map(|a| {
            a.try_state::<crate::state::AppState>()
                .map(|s| s.config().music_volume)
                .unwrap_or(0.8)
        })
        .unwrap_or(0.8);
    let mut order = APP
        .get()
        .and_then(|a| a.try_state::<crate::state::AppState>().map(|s| s.config().music_order))
        .unwrap_or_else(|| "order".into());
    // 随机模式下「上一首」要回到真正放过的那首，所以记一条历史栈
    let mut history: Vec<usize> = Vec::new();

    // 曲末判定：刚 append 后队列还没被消费，`empty()` 可能短暂为真，
    // 用一个宽限期避开这段，防止刚点播放就连跳好几首。
    let mut started_at = Instant::now() - Duration::from_secs(1);

    loop {
        match rx.recv_timeout(Duration::from_millis(120)) {
            Ok(Cmd::PlayIndex(i)) => {
                with_engine(&mut engine, volume, |p| {
                    play(p, &tracks, i, volume, &mut current, &mut playing, &mut started_at)
                });
            }
            Ok(Cmd::Toggle) => {
                with_engine(&mut engine, volume, |p| {
                    if current.is_none() {
                        play(p, &tracks, 0, volume, &mut current, &mut playing, &mut started_at);
                    } else if p.empty() {
                        // 上一首已经放完（或停在末尾）：重放当前这首
                        let i = current.unwrap_or(0);
                        play(p, &tracks, i, volume, &mut current, &mut playing, &mut started_at);
                    } else if p.is_paused() {
                        p.play();
                        playing = true;
                    } else {
                        p.pause();
                        playing = false;
                    }
                });
            }
            Ok(Cmd::Next) => {
                with_engine(&mut engine, volume, |p| {
                    if tracks.is_empty() {
                        return;
                    }
                    let len = tracks.len();
                    let from = current;
                    let target = if order == "shuffle" {
                        shuffle_pick(len, from)
                    } else {
                        (from.unwrap_or(0) + 1) % len
                    };
                    if let Some(i) = from {
                        history.push(i);
                    }
                    play(p, &tracks, target, volume, &mut current, &mut playing, &mut started_at);
                });
            }
            Ok(Cmd::Prev) => {
                with_engine(&mut engine, volume, |p| {
                    if tracks.is_empty() {
                        return;
                    }
                    let len = tracks.len();
                    let target = if order == "shuffle" {
                        match history.pop() {
                            Some(i) if i < len => i,
                            _ => shuffle_pick(len, current),
                        }
                    } else {
                        (current.unwrap_or(0) + len - 1) % len
                    };
                    play(p, &tracks, target, volume, &mut current, &mut playing, &mut started_at);
                });
            }
            Ok(Cmd::Seek(ms)) => {
                with_engine(&mut engine, volume, |p| {
                    let target = Duration::from_millis(ms.max(0) as u64);
                    let ok = p.try_seek(target).is_ok();
                    if let Some(app) = APP.get() {
                        let _ = app.emit(
                            "music:seek-result",
                            &serde_json::json!({ "ok": ok, "pos": ms }),
                        );
                    }
                });
            }
            Ok(Cmd::Volume(v)) => {
                volume = v.clamp(0.0, 1.0);
                // 设备还没开就只记下来，Engine::open 时会带上这个音量
                if let Some(e) = &engine {
                    e.player.set_volume(volume as f32);
                }
            }
            Ok(Cmd::Library(next)) => {
                tracks = next;
                let stale = current.map(|i| i >= tracks.len()).unwrap_or(false);
                if stale || tracks.is_empty() {
                    // 曲库缩水后当前索引越界：停掉，别让快照指到别人
                    if let Some(e) = &engine {
                        e.player.clear();
                    }
                    current = None;
                    playing = false;
                }
                // 刚启动 / 刚切到内置播放器：定位到上次播的那首，播放键接着往下走。
                // 只在没在放的时候做，重扫曲库不该把正在放的歌挪走。
                if current.is_none() {
                    current = last_index(&tracks);
                }
            }
            Ok(Cmd::Stop) => {
                if let Some(e) = &engine {
                    e.player.clear();
                }
                current = None;
                playing = false;
            }
            Ok(Cmd::Order(next)) => {
                order = if next.trim().eq_ignore_ascii_case("shuffle") {
                    "shuffle".into()
                } else {
                    "order".into()
                };
                history.clear();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        // 播完一首自动下一首。顺序模式到末尾就停下；随机模式一直随机往下走
        if playing && current.is_some() {
            if let Some(e) = &engine {
                if e.player.empty() && started_at.elapsed() > Duration::from_millis(400) {
                    let len = tracks.len();
                    let next = match current {
                        Some(i) if order == "shuffle" && len > 1 => Some(shuffle_pick(len, Some(i))),
                        Some(i) if i + 1 < len => Some(i + 1),
                        _ => None,
                    };
                    match next {
                        Some(n) => {
                            if let Some(i) = current {
                                history.push(i);
                            }
                            play(
                                &e.player,
                                &tracks,
                                n,
                                volume,
                                &mut current,
                                &mut playing,
                                &mut started_at,
                            );
                        }
                        None => {
                            playing = false;
                            e.player.pause();
                        }
                    }
                }
            }
        }

        publish(engine.as_ref().map(|e| &e.player), current, playing);
    }
}

/// 上次播到的那首在曲库里的位置。按路径找而不是记下标：曲库增删文件后
/// 下标会整体错位，路径至少不会指到别人身上。文件不在曲库里就返回 `None`。
fn last_index(tracks: &[Track]) -> Option<usize> {
    let app = APP.get()?;
    let st = app.try_state::<crate::state::AppState>()?;
    let want = st.config().music_last_path;
    if want.is_empty() {
        return None;
    }
    tracks.iter().position(|t| t.path == want)
}

/// 记住这次播的是哪首，下次启动接着这一首。每条只写一次配置，切歌才落盘。
fn remember_track(path: &str) {
    let Some(app) = APP.get() else { return };
    let Some(state) = app.try_state::<crate::state::AppState>() else {
        return;
    };
    if state.config().music_last_path == path {
        return;
    }
    state.with_config(|c| c.music_last_path = path.to_string());
    // 桌面窗口手里是整份配置的副本，不广播的话它下次保存会把这条旧值盖回去
    crate::commands::broadcast_config(app);
}

/// 播放第 i 首。解码失败就顺延到下一首，避免坏文件卡死整条链。
fn play(
    player: &Player,
    tracks: &[Track],
    i: usize,
    volume: f64,
    current: &mut Option<usize>,
    playing: &mut bool,
    started_at: &mut Instant,
) {
    if tracks.is_empty() {
        return;
    }
    let mut idx = i.min(tracks.len() - 1);
    // 最多顺着找一整圈，全是坏文件就放弃
    for _ in 0..tracks.len() {
        match open_decoder(&tracks[idx].path) {
            Ok(decoder) => {
                // 标签里常有时长缺失（自录的 wav/m4a 很常见），顺手问一下解码器
                let dur = decoder
                    .total_duration()
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                player.clear();
                player.append(decoder);
                player.set_volume(volume as f32);
                player.play();
                *current = Some(idx);
                *playing = true;
                *started_at = Instant::now();
                if let Ok(mut st) = STATE.lock() {
                    st.dur = dur;
                }
                remember_track(&tracks[idx].path);
                return;
            }
            Err(e) => {
                eprintln!("[player] 跳过无法解码的文件 {}：{e}", tracks[idx].path);
                if let Ok(mut st) = STATE.lock() {
                    st.error = format!("无法解码：{}", tracks[idx].path);
                }
                idx = (idx + 1) % tracks.len();
            }
        }
    }
}

/// 随机挑一首，尽量避开当前这首。没有 `rand` 依赖，用一个自播种的 xorshift。
fn shuffle_pick(len: usize, avoid: Option<usize>) -> usize {
    if len <= 1 {
        return 0;
    }
    let mut pick = rand_below(len);
    if Some(pick) == avoid {
        pick = (pick + 1) % len;
    }
    pick
}

static RNG: AtomicU64 = AtomicU64::new(0);

fn rand_below(n: usize) -> usize {
    if n <= 1 {
        return 0;
    }
    let mut x = RNG.load(Ordering::Relaxed);
    if x == 0 {
        x = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            | 1;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    RNG.store(x, Ordering::Relaxed);
    (x % n as u64) as usize
}

fn open_decoder(path: &str) -> Result<Decoder<BufReader<File>>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    Decoder::new(BufReader::new(file)).map_err(|e| e.to_string())
}

fn publish(player: Option<&Player>, current: Option<usize>, playing: bool) {
    if let Ok(mut st) = STATE.lock() {
        st.index = current;
        match player {
            Some(p) => {
                st.playing = playing && !p.is_paused();
                st.pos = p.get_pos().as_millis() as i64;
            }
            None => {
                st.playing = false;
                st.pos = 0;
            }
        }
    }
}

/* ------------------------------ 曲库扫描 ------------------------------ */

fn read_folders(app: &AppHandle) -> Vec<String> {
    app.try_state::<crate::state::AppState>()
        .map(|s| s.config().music_folders)
        .unwrap_or_default()
}

/// 这些扩展名 rodio 都能解（mp4/m4a 走 AAC），其余一律跳过。
fn is_audio(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("mp3") | Some("flac") | Some("wav") | Some("ogg") | Some("oga") | Some("m4a")
            | Some("mp4") | Some("aac")
    )
}

/// 国内音乐客户端下载的加密容器：QQ 音乐的 `.mflac` / `.mgg`、酷我的 `.tkm` / `.bkcmp3`。
/// 后缀认得出来，但内容是加过密的——密钥按账号在服务端下发，文件里只留了歌名和歌曲 mid，
/// `lofty` 读不出标签、`rodio` 也解不开。单独识别是为了在界面上说清楚「不是漏扫」，
/// 而不是让它们悄无声息地消失。
fn is_locked(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("mflac") | Some("mflac0") | Some("mflac2") | Some("mgg") | Some("mgg1")
            | Some("mggl") | Some("qmc0") | Some("qmc2") | Some("qmc3") | Some("qmc4")
            | Some("qmc6") | Some("qmc8") | Some("qmcflac") | Some("qmcogg") | Some("tkm")
            | Some("bkcmp3") | Some("bkcflac")
    )
}

/// 扫描结果：能放的曲目，以及被跳过的加密文件数。
fn scan_folders(folders: &[String]) -> (Vec<Track>, usize) {
    use std::collections::BTreeSet;
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut locked = 0usize;
    for folder in folders {
        for entry in walkdir::WalkDir::new(folder)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path().to_string_lossy().to_string();
            if !seen.insert(path.clone()) {
                continue; // 多个文件夹嵌套时去重
            }
            if is_locked(entry.path()) {
                locked += 1;
                continue;
            }
            if !is_audio(entry.path()) {
                continue;
            }
            out.push(read_track(entry.path()));
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path)); // 稳定顺序，列表不随扫描次序跳
    (out, locked)
}

fn read_track(path: &Path) -> Track {
    let mut title = String::new();
    let mut artist = String::new();
    let mut album = String::new();
    let mut dur = 0i64;

    if let Ok(tagged) = lofty::read_from_path(path) {
        dur = tagged.properties().duration().as_millis() as i64;
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            title = tag.title().map(|s| s.to_string()).unwrap_or_default();
            artist = tag.artist().map(|s| s.to_string()).unwrap_or_default();
            album = tag.album().map(|s| s.to_string()).unwrap_or_default();
        }
    }
    if title.trim().is_empty() {
        title = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
    }
    Track {
        path: path.to_string_lossy().to_string(),
        title: title.trim().to_string(),
        artist: artist.trim().to_string(),
        album: album.trim().to_string(),
        dur,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_extensions_are_recognized_case_insensitively() {
        for p in ["a.mflac", "b.MGG", "c.mgg1", "d.qmcflac", "e.Mflac0", "f.qmc3"] {
            assert!(is_locked(Path::new(p)), "{p} 应该被认成加密文件");
            assert!(!is_audio(Path::new(p)), "{p} 不该进曲库");
        }
    }

    #[test]
    fn plain_audio_is_never_locked() {
        for p in ["a.mp3", "b.FLAC", "c.ogg", "d.m4a", "e.wav", "f.aac"] {
            assert!(!is_locked(Path::new(p)), "{p} 是普通音频");
            assert!(is_audio(Path::new(p)), "{p} 应该能播");
        }
    }
}
