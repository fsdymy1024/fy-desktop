//! 本地歌词目录。
//!
//! 用户可以把装着 .lrc 的文件夹加进来：换歌时先在这些目录里按「歌名 / 歌手」
//! 找同名歌词，命中了就不联网；没命中才走 `music.rs` 的在线匹配。
//! 卡片上的「保存歌词」也写到这里配置的默认目录。
//!
//! 目录可能很大（几千个 .lrc），所以索引是后台线程扫的，换歌时只在内存里做
//! 一次线性匹配；扫描结果按「代」校验，连点几次「重新扫描」不会被旧结果覆盖。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use crate::music::{parse_lrc, LyricLine};

struct Entry {
    /// 归一化后的文件名（不含扩展名）：小写、只留字母数字与汉字
    stem: String,
    path: PathBuf,
}

static INDEX: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
/// 每次重建 +1；扫描线程只在代数没变时落盘，避免旧结果盖新结果
static GEN: AtomicU64 = AtomicU64::new(0);
static SCANNING: AtomicBool = AtomicBool::new(false);

/// 归一化：去掉空格与标点，统一小写。`周杰伦 - 晴天` 与 `周杰伦-晴天` 因此等价。
pub fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 重建索引。目录列表变了（或用户手动重扫）时调用，扫描在后台跑。
pub fn rebuild(folders: Vec<String>) {
    let generation = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    SCANNING.store(true, Ordering::SeqCst);
    let _ = std::thread::Builder::new()
        .name("fy-lrc-scan".into())
        .spawn(move || {
            let list = scan(&folders);
            if GEN.load(Ordering::SeqCst) == generation {
                if let Ok(mut g) = INDEX.lock() {
                    *g = list;
                }
            }
            SCANNING.store(false, Ordering::SeqCst);
        });
}

/// 当前索引里的文件数（控制中心显示用）。
pub fn count() -> usize {
    INDEX.lock().map(|g| g.len()).unwrap_or(0)
}

/// 是否正在扫描。
pub fn scanning() -> bool {
    SCANNING.load(Ordering::SeqCst)
}

/// 按歌名 / 歌手找一份本地歌词。返回文件路径与解析后的行。
pub fn find(title: &str, artist: &str) -> Option<(PathBuf, Vec<LyricLine>)> {
    let nt = norm(title);
    if nt.is_empty() {
        return None;
    }
    let na = norm(artist);
    let path = {
        let g = INDEX.lock().ok()?;
        let mut best: Option<(u8, usize, &PathBuf)> = None;
        for e in g.iter() {
            let score = score_of(&e.stem, &nt, &na);
            if score == 0 {
                continue;
            }
            // 同分取文件名更短的：「歌手 - 歌名」通常比「歌名 (Live) 2019」更准
            let better = match best {
                None => true,
                Some((bs, blen, _)) => score > bs || (score == bs && e.stem.len() < blen),
            };
            if better {
                best = Some((score, e.stem.len(), &e.path));
            }
        }
        best?.2.clone()
    };
    let text = read_text(&path)?;
    let lines = parse_lrc(&text);
    if lines.is_empty() {
        None
    } else {
        Some((path, lines))
    }
}

fn score_of(stem: &str, nt: &str, na: &str) -> u8 {
    if stem == nt {
        return 4; // 文件名就是歌名
    }
    if !na.is_empty() && stem.contains(nt) && stem.contains(na) {
        return 3;
    }
    // 歌手对不上但歌名对得上：翻唱、合集里常见，给一个低分兜底
    if stem.contains(nt) {
        return 1;
    }
    0
}

/// 把歌词写成 LRC 放到目录里，并立刻把这份文件塞进索引。
pub fn save(
    dir: &str,
    title: &str,
    artist: &str,
    lines: &[LyricLine],
) -> Result<PathBuf, String> {
    if lines.is_empty() {
        return Err("当前歌曲还没有歌词".into());
    }
    let dir = Path::new(dir);
    if !dir.is_dir() {
        return Err(format!("歌词目录不存在：{}", dir.display()));
    }
    let path = dir.join(file_name(title, artist));
    std::fs::write(&path, to_lrc(lines)).map_err(|e| format!("写入失败：{e}"))?;
    let stem = path
        .file_stem()
        .map(|s| norm(&s.to_string_lossy()))
        .unwrap_or_default();
    if let Ok(mut g) = INDEX.lock() {
        g.retain(|e| e.path != path);
        g.insert(0, Entry { stem, path: path.clone() });
    }
    Ok(path)
}

/// 保存用的文件名：`歌手 - 歌名.lrc`，去掉 Windows 不认的字符。
fn file_name(title: &str, artist: &str) -> String {
    let clean = |s: &str| {
        s.chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
                c if (c as u32) < 0x20 => ' ',
                c => c,
            })
            .collect::<String>()
            .trim()
            .trim_end_matches('.')
            .to_string()
    };
    let t = clean(title.trim());
    let a = clean(artist.trim());
    let t = if t.is_empty() { "未命名".to_string() } else { t };
    if a.is_empty() {
        format!("{t}.lrc")
    } else {
        format!("{a} - {t}.lrc")
    }
}

/// 行 → LRC 文本。时间戳统一 `[mm:ss.xx]`，和在线接口给的格式一致。
fn to_lrc(lines: &[LyricLine]) -> String {
    let mut out = String::with_capacity(lines.len() * 32);
    for l in lines {
        let ms = l.t.max(0);
        out.push_str(&format!(
            "[{:02}:{:05.2}]{}\n",
            ms / 60_000,
            (ms % 60_000) as f64 / 1000.0,
            l.s
        ));
    }
    out
}

/// 读文本：优先 UTF-8（含 BOM），失败按 GBK 解——中文 .lrc 里这俩最常见。
fn read_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if let Ok(s) = std::str::from_utf8(&bytes) {
        return Some(s.trim_start_matches('\u{feff}').to_string());
    }
    let (text, _, _) = encoding_rs::GBK.decode(&bytes);
    Some(text.trim_start_matches('\u{feff}').to_string())
}

fn scan(folders: &[String]) -> Vec<Entry> {
    let mut out = Vec::new();
    for folder in folders {
        walk(Path::new(folder), 0, &mut out);
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// 手写递归：歌词目录不依赖 `walkdir`（那个 crate 只在本地播放器特性下编译）。
fn walk(dir: &Path, depth: usize, out: &mut Vec<Entry>) {
    // 深度与总量都设上限：误把整个盘符加进来时别把内存吃光
    if depth > 6 || out.len() >= 30_000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= 30_000 {
            return;
        }
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            walk(&path, depth + 1, out);
        } else if path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("lrc"))
            .unwrap_or(false)
        {
            if let Some(stem) = path.file_stem() {
                out.push(Entry {
                    stem: norm(&stem.to_string_lossy()),
                    path,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn norm_strips_punctuation_and_case() {
        assert_eq!(norm("Jay Chou - 晴天 (Live)"), norm("jaychou晴天live"));
        assert_eq!(norm("周杰伦 - 晴天"), "周杰伦晴天");
    }

    #[test]
    fn score_prefers_artist_match_then_exact_title() {
        assert_eq!(score_of("周杰伦晴天", "晴天", "周杰伦"), 3);
        assert_eq!(score_of("晴天", "晴天", "周杰伦"), 4);
        assert_eq!(score_of("晴天live", "晴天", "周杰伦"), 1);
        assert_eq!(score_of("稻香", "晴天", "周杰伦"), 0);
    }

    #[test]
    fn lrc_round_trip_keeps_timestamps() {
        let lines = vec![
            LyricLine {
                t: 0,
                s: "第一句".into(),
            },
            LyricLine {
                t: 65_430,
                s: "第二句".into(),
            },
        ];
        let text = to_lrc(&lines);
        assert!(text.starts_with("[00:00.00]第一句"));
        assert!(text.contains("[01:05.43]第二句"));
        assert_eq!(parse_lrc(&text), lines);
    }

    #[test]
    fn file_name_removes_illegal_chars() {
        assert_eq!(file_name("晴天/前奏", "周杰伦"), "周杰伦 - 晴天_前奏.lrc");
        assert_eq!(file_name("晴天", ""), "晴天.lrc");
    }
}
