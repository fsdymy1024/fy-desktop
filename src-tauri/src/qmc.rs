//! QQ 音乐加密音频（QMC2 / `musicex`）的本机解密。
//!
//! 会员下载的 `.mflac` / `.mgg` 是 QMC2 加密容器：文件尾跟着 `musicex`
//! 元数据（资源文件名 + 歌曲 mid，有时叠两段），密钥（ekey）不在文件里，要拿本机 QQ 音乐的
//! 登录态向 `music.vkey.GetEVkey` 换一次。整条链：
//!
//! 1. [`read_tag`] 剥掉尾部元数据，算出真正的音频区长度；
//! 2. [`fetch_ekey`] 读 `QQMusicServiceConfig.ini` 的 UIN + 扫 QQMusic.exe 内存里的
//!    authst，换 ekey（按 mid 在进程内缓存一份，重复播放不再联网）；
//! 3. [`derive_key`] 把 ekey 还原成 QMC2 原始密钥（Base64 → TEA → 头部 8 字节 + 主体）；
//! 4. 按密钥长度选 Map（≤300 字节）或分段 RC4（>300）流密码，边读边解到缓存目录。
//!
//! 算法与格式参考 unlock-music（MIT）与 ownlight6/qmc-decoder 的公开文档，代码为自写。
//! 只处理用户本机上自己下载的、自己能播的文件：ekey 仍然要靠本机客户端的登录态
//! 和账号权限换，这里不做任何绕过。

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine as _;

/// `musicex` 尾部的固定尾巴：`[长度 u32][版本 u32]["musicex\0"]`
const TRAILER_LEN: usize = 16;
const MAGIC: &[u8; 8] = b"musicex\0";
/// 一条 musicex 记录里，元数据之后就是这 16 字节尾巴，所以最小长度是 192。
const MIN_RECORD: u64 = 192;

/// 文件尾元数据。
pub struct Tag {
    /// 歌曲 mid，换 ekey 要用
    pub mid: String,
    /// 资源文件名（`O4M0xxxx.mgg`），换 ekey 要用，扩展名决定输出格式
    pub file_name: String,
    /// 真正参与解密的字节数：元数据（可能叠了好几层）不算
    pub audio_len: u64,
}

/// 读尾部元数据。QQ 音乐有时会把同一条记录写两遍，所以这里循环往前剥，
/// 直到尾巴对不上 `musicex\0` 为止——只按最后一层的 `footer_size` 算，会漏掉
/// 前一层的 192 字节，解出来的尾巴是垃圾。
pub fn read_tag(path: &Path) -> Result<Tag, String> {
    let mut f = File::open(path).map_err(|e| format!("打开失败：{e}"))?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let mut end = size;
    let mut record: Option<(u64, u64)> = None; // (起点, 长度)
    loop {
        if end < TRAILER_LEN as u64 + 1 {
            return Err("文件太短，不像是 QQ 音乐加密文件".into());
        }
        f.seek(SeekFrom::Start(end - TRAILER_LEN as u64))
            .map_err(|e| e.to_string())?;
        let mut tr = [0u8; TRAILER_LEN];
        f.read_exact(&mut tr).map_err(|e| e.to_string())?;
        if &tr[8..16] != MAGIC {
            break;
        }
        let len = u32::from_le_bytes([tr[0], tr[1], tr[2], tr[3]]) as u64;
        if len < MIN_RECORD || len > end {
            return Err(format!("musicex 尾部长度异常：{len}"));
        }
        if record.is_none() {
            record = Some((end - len, len));
        }
        end -= len;
    }
    let Some((start, len)) = record else {
        return Err("没有 musicex 尾部（不是 QMC2 加密文件，或版本更老）".into());
    };

    // 元数据区不含最后那 16 字节尾巴
    let body_len = (len - TRAILER_LEN as u64) as usize;
    let mut body = vec![0u8; body_len];
    f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    f.read_exact(&mut body).map_err(|e| e.to_string())?;

    let mid = utf16_field(&body, 0x0C, 60);
    let file_name = utf16_field(&body, 0x48, 68);
    if mid.is_empty() || file_name.is_empty() {
        return Err("musicex 元数据缺歌曲 mid 或资源文件名".into());
    }
    Ok(Tag {
        mid,
        file_name,
        audio_len: end,
    })
}

/// 定长 UTF-16LE 字段，遇到 `\0` 截断。
fn utf16_field(buf: &[u8], off: usize, len: usize) -> String {
    let Some(slice) = buf.get(off..off + len) else {
        return String::new();
    };
    let units: Vec<u16> = slice
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|u| *u != 0)
        .collect();
    String::from_utf16_lossy(&units).trim().to_string()
}

/// 解密并写进缓存，返回可以直接交给播放器的路径。同名的完整文件直接复用。
pub fn decrypt_to_cache(src: &Path) -> Result<PathBuf, String> {
    let tag = read_tag(src)?;
    if tag.audio_len == 0 {
        return Err("音频区是空的".into());
    }
    let ekey = fetch_ekey(&tag.mid, &tag.file_name)?;
    decrypt_with(src, &tag, ekey.as_bytes())
}

/// 已经解好、躺在缓存里的那份；没有就返回 `None`（不会联网）。
/// 曲库扫描和重复播放都走它，免得每次都要先扫内存换 ekey。
pub fn cached(src: &Path) -> Option<PathBuf> {
    let tag = read_tag(src).ok()?;
    let out = cache_dir().join(cache_name(src, &tag));
    let ok = fs::metadata(&out).map(|m| m.len() > 0).unwrap_or(false);
    ok.then_some(out)
}

/// 拿到 ekey 之后的部分：推导密钥、流式解密、写缓存。
fn decrypt_with(src: &Path, tag: &Tag, ekey: &[u8]) -> Result<PathBuf, String> {
    let dir = cache_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("建缓存目录失败：{e}"))?;
    let out = dir.join(cache_name(src, tag));
    if fs::metadata(&out).map(|m| m.len() > 0).unwrap_or(false) {
        return Ok(out);
    }

    let key = derive_key(ekey)?;
    let cipher = Cipher::new(&key)?;

    // 先写 .part 再改名：中途崩了不会留下半截文件被下次当成缓存
    let part = out.with_extension("part");
    {
        let mut fin = BufReader::new(File::open(src).map_err(|e| format!("打开失败：{e}"))?);
        let mut fout = BufWriter::new(File::create(&part).map_err(|e| format!("写缓存失败：{e}"))?);
        let mut buf = vec![0u8; 64 * 1024];
        let mut left = tag.audio_len;
        let mut pos = 0u64;
        let mut head = Vec::with_capacity(16);
        while left > 0 {
            let n = buf.len().min(left as usize);
            fin.read_exact(&mut buf[..n])
                .map_err(|e| format!("读源文件失败：{e}"))?;
            cipher.decrypt(&mut buf[..n], pos);
            if head.len() < 16 {
                let take = (16 - head.len()).min(n);
                head.extend_from_slice(&buf[..take]);
            }
            fout.write_all(&buf[..n]).map_err(|e| format!("写缓存失败：{e}"))?;
            pos += n as u64;
            left -= n as u64;
        }
        fout.flush().map_err(|e| format!("写缓存失败：{e}"))?;
        if !looks_like_audio(&head) {
            let _ = fs::remove_file(&part);
            return Err("解出来不是音频（ekey 不对，或这个文件不是 QMC2）".into());
        }
    }
    fs::rename(&part, &out).map_err(|e| format!("落盘失败：{e}"))?;
    Ok(out)
}

fn looks_like_audio(head: &[u8]) -> bool {
    head.starts_with(b"fLaC")
        || head.starts_with(b"OggS")
        || head.starts_with(b"ID3")
        || head.starts_with(b"RIFF")
        || (head.len() >= 8 && &head[4..8] == b"ftyp")
        || (head.len() >= 2 && head[0] == 0xFF && (head[1] & 0xE0) == 0xE0)
}

fn cache_dir() -> PathBuf {
    crate::config::config_path().join("qmc")
}

/// 缓存名带上音频区长度，源文件换了（重新下载）就不会误用旧缓存。
fn cache_name(src: &Path, tag: &Tag) -> String {
    let stem: String = src
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
        .chars()
        .take(60)
        .collect();
    let ext = out_ext(&tag.file_name);
    format!("{stem}-{}.{ext}", tag.audio_len)
}

fn out_ext(file_name: &str) -> &'static str {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".mflac") || lower.contains(".mflac") {
        "flac"
    } else if lower.contains(".mmp4") {
        "m4a"
    } else {
        "ogg"
    }
}

/* ------------------------------ ekey ------------------------------ */

static EKEY: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
/// 扫一次内存要几秒，凭据也不常变，进程内只留一份。
static CREDS: Mutex<Option<(Vec<String>, Vec<String>)>> = Mutex::new(None);

fn fetch_ekey(mid: &str, file_name: &str) -> Result<String, String> {
    if let Ok(g) = EKEY.lock() {
        if let Some(c) = g.as_ref() {
            if let Some(k) = c.get(mid) {
                return Ok(k.clone());
            }
        }
    }
    let (uins, tokens) = credentials()?;
    // 内存里躺着的那几份凭据不一定都还有效（过期的、别的账号的），
    // 只能挨个试，第一个换回 ekey 的就是对的那份。
    let mut last = "拿不到 ekey".to_string();
    for token in &tokens {
        for uin in &uins {
            match fetch_ekey_raw(uin, token, mid, file_name) {
                Ok(ekey) => {
                    if let Ok(mut g) = EKEY.lock() {
                        g.get_or_insert_with(HashMap::new)
                            .insert(mid.to_string(), ekey.clone());
                    }
                    return Ok(ekey);
                }
                Err(e) => last = e,
            }
        }
    }
    Err(last)
}

/// 一次 `GetEVkey` 调用。`file_name` 必须带扩展名，`songtype` 必须是 1，
/// 否则服务端只回 vkey 不回 ekey。
fn fetch_ekey_raw(
    uin: &str,
    authst: &str,
    mid: &str,
    file_name: &str,
) -> Result<String, String> {
    let body = serde_json::json!({
        "comm": {
            "authst": authst,
            "ct": "19",
            "cv": "1859",
            "uin": uin,
            "tmeLoginType": "3",
        },
        "req_1": {
            "module": "music.vkey.GetEVkey",
            "method": "CgiGetEVkey",
            "param": {
                "filename": [file_name],
                "guid": "10000",
                "songmid": [mid],
                "songtype": [1],
                "uin": uin,
                "loginflag": 1,
                "platform": "27",
                "ctx": 1,
            },
        },
    });
    let text = tauri::async_runtime::block_on(async {
        crate::http::client()
            .post("https://u.y.qq.com/cgi-bin/musicu.fcg")
            .header("Referer", "https://y.qq.com/")
            .header("Accept", "application/json, text/plain, */*")
            .json(&body)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()
    })
    .ok_or_else(|| "请求 ekey 失败（网络不通）".to_string())?;

    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "ekey 响应不是 JSON".to_string())?;
    let item = &v["req_1"]["data"]["midurlinfo"][0];
    let ekey = item["ekey"].as_str().unwrap_or("").trim().to_string();
    if ekey.is_empty() {
        let code = item["result"].as_i64().unwrap_or(-1);
        return Err(if code == 104005 {
            "这首拿不到 ekey（QQ 音乐返回 104005：要会员权限，或资源文件名不对）".into()
        } else {
            format!("这首拿不到 ekey（result={code}），检查 QQ 音乐是否已登录、账号有没有权限")
        });
    }
    Ok(ekey)
}

/// authst 只在运行中的 QQMusic.exe 内存里，所以客户端得开着（登录态也顺带是
/// 拿 ekey 的前提）。UIN 以配置里的为准，凭据旁边的 `<qq>` 兜底。
fn credentials() -> Result<(Vec<String>, Vec<String>), String> {
    if let Ok(g) = CREDS.lock() {
        if let Some(c) = g.as_ref() {
            return Ok(c.clone());
        }
    }
    let found = platform::collect_creds(4);
    if found.is_empty() {
        return Err("没在 QQ 音乐进程里找到登录凭据，先把 QQ 音乐打开并确认已登录".into());
    }
    let mut uins = Vec::new();
    if let Some(u) = read_uin() {
        uins.push(u);
    }
    for (qq, _) in &found {
        if let Some(q) = qq {
            if !uins.contains(q) {
                uins.push(q.clone());
            }
        }
    }
    if uins.is_empty() {
        return Err("没找到 QQ 音乐的登录账号（QQMusicServiceConfig.ini 里没有 Uin）".into());
    }
    let tokens: Vec<String> = found.into_iter().map(|(_, t)| t).collect();
    let out = (uins, tokens);
    if let Ok(mut g) = CREDS.lock() {
        *g = Some(out.clone());
    }
    Ok(out)
}

fn read_uin() -> Option<String> {
    let base = std::env::var("APPDATA").ok()?;
    let path = PathBuf::from(base)
        .join("Tencent")
        .join("QQMusic")
        .join("QQMusicServiceConfig.ini");
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("Uin=") {
            let v = v.trim();
            if !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) {
                return Some(v.to_string());
            }
        }
    }
    None
}

#[cfg(windows)]
mod platform {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Memory::{
        VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, MEM_PRIVATE, PAGE_GUARD,
        PAGE_NOACCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
    };

    /// QQ 音乐把 authst 放在主进程内存里，网页壳（qmbrowser）里也可能有一份。
    const NAMES: [&str; 3] = ["qqmusic.exe", "qmbrowser.exe", "wechatappex.exe"];
    /// 一次读 1MB；扫完整个进程读得太多，给个上限免得卡住。
    const CHUNK: usize = 1 << 20;
    const BUDGET: usize = 1536 << 20;

    /// 收集最多 `max` 个不同的凭据。内存里往往同时躺着好几份（过期的、
    /// 别的账号的），只能靠调用方一个个去试。
    ///
    /// 先只扫堆/栈（`MEM_PRIVATE`）：凭据是解析出来的字符串，一定在堆上，
    /// 全量扫 DLL 数据段要多花几倍时间。
    pub fn collect_creds(max: usize) -> Vec<(Option<String>, String)> {
        let mut out: Vec<(Option<String>, String)> = Vec::new();
        for private_only in [true, false] {
            walk_memory(private_only, |b| {
                if let Some(c) = crate::qmc::scan_creds(b) {
                    if !out.iter().any(|(_, t)| *t == c.1) {
                        out.push(c);
                    }
                    if out.len() >= max {
                        return Some(());
                    }
                }
                None
            });
            if !out.is_empty() {
                break;
            }
        }
        out
    }

    /// 把 QQ 音乐进程的内存按块喂给 `visit`，命中就提前返回。
    fn walk_memory<T>(private_only: bool, mut visit: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
        for pid in pids() {
            if let Some(t) = unsafe { scan(pid, private_only, &mut visit) } {
                return Some(t);
            }
        }
        None
    }

    fn pids() -> Vec<u32> {
        let mut out = Vec::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return out;
            };
            let mut e = PROCESSENTRY32W::default();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    let name = String::from_utf16_lossy(&e.szExeFile)
                        .trim_end_matches('\0')
                        .to_ascii_lowercase();
                    if NAMES.contains(&name.as_str()) {
                        out.push(e.th32ProcessID);
                    }
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        out
    }

    unsafe fn scan<T>(
        pid: u32,
        private_only: bool,
        visit: &mut impl FnMut(&[u8]) -> Option<T>,
    ) -> Option<T> {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).ok()?;
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        let mbi_size = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
        let mut buf = vec![0u8; CHUNK + 256];
        let mut addr = 0usize;
        let mut scanned: u64 = 0;
        let mut budget = BUDGET;
        loop {
            if VirtualQueryEx(h, Some(addr as *const _), &mut mbi, mbi_size) == 0 {
                break;
            }
            let base = mbi.BaseAddress as usize;
            let size = mbi.RegionSize;
            if size == 0 {
                break;
            }
            // 只看提交过、可读的区域；第一轮只要堆/栈（MEM_PRIVATE），
            // 没找到再退到 DLL 数据段（MEM_IMAGE）
            let readable = mbi.State == MEM_COMMIT
                && if private_only {
                    mbi.Type == MEM_PRIVATE
                } else {
                    mbi.Type == MEM_PRIVATE || mbi.Type == MEM_IMAGE
                }
                && (mbi.Protect.0 & (PAGE_GUARD.0 | PAGE_NOACCESS.0)) == 0;
            if readable {
                let mut off = 0usize;
                // 上一块末尾的 256 字节搬到新块前面，凭据正好跨块时也切得准
                let mut carry = 0usize;
                while off < size && budget > 0 {
                    let n = CHUNK.min(size - off);
                    let ok = ReadProcessMemory(
                        h,
                        (base + off) as *const _,
                        buf[carry..].as_mut_ptr() as *mut _,
                        n,
                        None,
                    )
                    .is_ok();
                    if ok {
                        if let Some(t) = visit(&buf[..carry + n]) {
                            if std::env::var("FY_QMC_TRACE").is_ok() {
                                eprintln!(
                                    "[trace] hit pid={pid} type={:#x} scanned={}",
                                    mbi.Type.0, scanned
                                );
                            }
                            let _ = CloseHandle(h);
                            return Some(t);
                        }
                        let keep = 256.min(carry + n);
                        let from = carry + n - keep;
                        buf.copy_within(from..carry + n, 0);
                        carry = keep;
                    } else {
                        carry = 0;
                    }
                    off += n;
                    scanned += n as u64;
                    budget = budget.saturating_sub(n);
                }
            }
            addr = base.saturating_add(size);
            if addr == 0 {
                break;
            }
        }
        let _ = CloseHandle(h);
        None
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn collect_creds(_max: usize) -> Vec<(Option<String>, String)> {
        Vec::new()
    }
}

/// 在一段内存里找 authst 凭据。客户端把这段存成 XML 片段
/// （`<qq>…</qq><authst>…</authst>`），旧版本/网页壳里也可能是 JSON，
/// 而且 ASCII 和 UTF-16LE 宽字符两种编码都要试。
fn scan_creds(buf: &[u8]) -> Option<(Option<String>, String)> {
    let wide_xml = utf16le("<authst>");
    let (at, token) = find_xml_authst(buf, b"<authst>", false)
        .or_else(|| find_xml_authst(buf, &wide_xml, true))
        .or_else(|| find_json_authst(buf, b"authst\"", false))
        .or_else(|| find_json_authst(buf, &utf16le("authst\""), true))?;
    Some((nearby_qq(buf, at), token))
}

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// 凭据所在的 XML 里，紧挨着前面就有 `<qq>` —— 那才是和它配对的账号，
/// 配置里的 Uin 可能是上一次登录留下的。
fn nearby_qq(buf: &[u8], at: usize) -> Option<String> {
    let lo = at.saturating_sub(300);
    let win = &buf[lo..at];
    let rel = win.windows(4).rposition(|w| w == b"<qq>")?;
    let start = lo + rel + 4;
    let end = buf[start..at]
        .iter()
        .position(|b| !b.is_ascii_digit())
        .map(|p| start + p)?;
    if end > start {
        std::str::from_utf8(&buf[start..end]).ok().map(|s| s.to_string())
    } else {
        None
    }
}

/// `<authst>token</authst>`：token 是十六进制/Base64 字符。
fn find_xml_authst(buf: &[u8], open: &[u8], wide: bool) -> Option<(usize, String)> {
    let step = if wide { 2 } else { 1 };
    let mut i = 0usize;
    while i + open.len() <= buf.len() {
        let rel = buf[i..].windows(open.len()).position(|w| w == open)?;
        let at = i + rel;
        let mut p = at + open.len();
        let mut tok = Vec::new();
        while p + step <= buf.len() {
            let (lo, hi) = (buf[p], if wide { buf[p + 1] } else { 0 });
            if wide && hi != 0 {
                break;
            }
            if lo.is_ascii_alphanumeric() || lo == b'-' || lo == b'_' || lo == b'+' || lo == b'=' {
                tok.push(lo);
                p += step;
            } else {
                break;
            }
        }
        if tok.len() >= 32 {
            return String::from_utf8(tok).ok().map(|t| (at, t));
        }
        i = at + 1;
    }
    None
}

/// `"authst":"token"`：`:` 和空格可有可无。
fn find_json_authst(buf: &[u8], pat: &[u8], wide: bool) -> Option<(usize, String)> {
    let step = if wide { 2 } else { 1 };
    let mut i = 0usize;
    while i + pat.len() <= buf.len() {
        let rel = buf[i..].windows(pat.len()).position(|w| w == pat)?;
        let at = i + rel;
        let mut p = at + pat.len();
        while p + step <= buf.len() {
            let (lo, hi) = (buf[p], if wide { buf[p + 1] } else { 0 });
            if wide && hi != 0 {
                break;
            }
            if lo == b':' || lo == b'"' || lo == b' ' {
                p += step;
            } else {
                break;
            }
        }
        let mut tok = Vec::new();
        while p + step <= buf.len() {
            let (lo, hi) = (buf[p], if wide { buf[p + 1] } else { 0 });
            if wide && hi != 0 {
                break;
            }
            if lo.is_ascii_alphanumeric() || lo == b'-' || lo == b'_' {
                tok.push(lo);
                p += step;
            } else {
                break;
            }
        }
        if tok.len() >= 32 {
            return String::from_utf8(tok).ok().map(|t| (at, t));
        }
        i = at + 1;
    }
    None
}

/* ------------------------------ 密钥推导 ------------------------------ */

const RAW_KEY_PREFIX_V2: &[u8] = b"QQMusic EncV2,Key:";

/// ekey → QMC2 原始密钥。ekey 是 Base64；前缀 `QQMusic EncV2,Key:` 表示还要再套一层。
fn derive_key(raw: &[u8]) -> Result<Vec<u8>, String> {
    let dec = decode_b64(raw)?;
    let dec = match dec.strip_prefix(RAW_KEY_PREFIX_V2) {
        Some(rest) => decode_b64(&derive_v2(rest)?)?,
        None => dec,
    };
    derive_v1(&dec)
}

fn decode_b64(raw: &[u8]) -> Result<Vec<u8>, String> {
    let s = std::str::from_utf8(raw).map_err(|_| "ekey 不是文本".to_string())?;
    STANDARD
        .decode(s.trim())
        .or_else(|_| STANDARD_NO_PAD.decode(s.trim()))
        .map_err(|_| "ekey 不是合法的 Base64".to_string())
}

fn derive_v1(raw: &[u8]) -> Result<Vec<u8>, String> {
    if raw.len() < 16 {
        return Err("ekey 太短".into());
    }
    let simple = simple_make_key(106, 8);
    let mut tea_key = [0u8; 16];
    for i in 0..8 {
        tea_key[i * 2] = simple[i];
        tea_key[i * 2 + 1] = raw[i];
    }
    let body = tencent_tea_decrypt(&raw[8..], &tea_key)?;
    let mut out = raw[..8].to_vec();
    out.extend_from_slice(&body);
    Ok(out)
}

const V2_KEY1: [u8; 16] = [
    0x33, 0x38, 0x36, 0x5A, 0x4A, 0x59, 0x21, 0x40, 0x23, 0x2A, 0x24, 0x25, 0x5E, 0x26, 0x29, 0x28,
];
const V2_KEY2: [u8; 16] = [
    0x2A, 0x2A, 0x23, 0x21, 0x28, 0x23, 0x24, 0x25, 0x26, 0x5E, 0x61, 0x31, 0x63, 0x5A, 0x2C, 0x54,
];

fn derive_v2(raw: &[u8]) -> Result<Vec<u8>, String> {
    let buf = tencent_tea_decrypt(raw, &V2_KEY1)?;
    tencent_tea_decrypt(&buf, &V2_KEY2)
}

/// `byte(abs(tan(salt + i * 0.1)) * 100)`，跟服务端那段固定密钥表对得上。
fn simple_make_key(salt: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((salt as f64 + i as f64 * 0.1).tan().abs() * 100.0) as u8)
        .collect()
}

const TEA_DELTA: u32 = 0x9E37_79B9;
/// 腾讯改过的 TEA：**16 轮**（标准 TEA 是 32 轮），CBC 也换成了双 IV 的形式。
const TEA_ROUNDS: u32 = 16;
const TEA_SALT_LEN: usize = 2;
const TEA_ZERO_LEN: usize = 7;

/// 腾讯的 TEA-CBC 解密。明文布局是 `[padLen][pad][salt 2][body][0 * 7]`，
/// 返回中间的 body（长度 = 密文长度 − 填充头 − 尾）。
fn tencent_tea_decrypt(inbuf: &[u8], key: &[u8; 16]) -> Result<Vec<u8>, String> {
    if inbuf.len() % 8 != 0 || inbuf.len() < 1 + TEA_SALT_LEN + TEA_ZERO_LEN {
        return Err("TEA 输入长度不对".into());
    }
    let k: [u32; 4] = [
        u32::from_be_bytes([key[0], key[1], key[2], key[3]]),
        u32::from_be_bytes([key[4], key[5], key[6], key[7]]),
        u32::from_be_bytes([key[8], key[9], key[10], key[11]]),
        u32::from_be_bytes([key[12], key[13], key[14], key[15]]),
    ];
    let mut plain = vec![0u8; inbuf.len()];
    // 两个 IV 交替：iv1 是上一块密文，iv2 是上一块的中间值
    let (mut iv1, mut iv2) = (0u64, 0u64);
    for (i, chunk) in inbuf.chunks_exact(8).enumerate() {
        let mut block = [0u8; 8];
        block.copy_from_slice(chunk);
        let c = u64::from_be_bytes(block);
        let mid = tea_decrypt_block(c ^ iv2, &k);
        let p = mid ^ iv1;
        plain[i * 8..i * 8 + 8].copy_from_slice(&p.to_be_bytes());
        iv1 = c;
        iv2 = mid;
    }
    let pad = (plain[0] & 0x7) as usize;
    let start = 1 + pad + TEA_SALT_LEN;
    let end = plain.len() - TEA_ZERO_LEN;
    if start > end {
        return Err("TEA 填充长度不对".into());
    }
    if plain[end..].iter().any(|b| *b != 0) {
        return Err("TEA 尾部校验不过".into());
    }
    Ok(plain[start..end].to_vec())
}

/// 16 轮 TEA 解密一块（大端字）。
fn tea_decrypt_block(v: u64, k: &[u32; 4]) -> u64 {
    let mut v0 = (v >> 32) as u32;
    let mut v1 = v as u32;
    let mut sum = TEA_DELTA.wrapping_mul(TEA_ROUNDS);
    for _ in 0..TEA_ROUNDS {
        v1 = v1.wrapping_sub(
            (v0.wrapping_shl(4).wrapping_add(k[2]))
                ^ v0.wrapping_add(sum)
                ^ (v0.wrapping_shr(5).wrapping_add(k[3])),
        );
        v0 = v0.wrapping_sub(
            (v1.wrapping_shl(4).wrapping_add(k[0]))
                ^ v1.wrapping_add(sum)
                ^ (v1.wrapping_shr(5).wrapping_add(k[1])),
        );
        sum = sum.wrapping_sub(TEA_DELTA);
    }
    ((v0 as u64) << 32) | v1 as u64
}

/* ------------------------------ 流密码 ------------------------------ */

/// 密钥短的用 Map（按绝对偏移查表异或），长的用分段 RC4 变体。
enum Cipher {
    Map(Vec<u8>),
    Rc4(Rc4),
}

impl Cipher {
    fn new(key: &[u8]) -> Result<Self, String> {
        if key.is_empty() {
            return Err("密钥长度为 0".into());
        }
        if key.len() > 300 {
            Ok(Cipher::Rc4(Rc4::new(key)))
        } else {
            Ok(Cipher::Map(key.to_vec()))
        }
    }

    fn decrypt(&self, buf: &mut [u8], offset: u64) {
        match self {
            Cipher::Map(key) => {
                for (i, b) in buf.iter_mut().enumerate() {
                    *b ^= map_mask(key, offset + i as u64);
                }
            }
            Cipher::Rc4(c) => c.decrypt(buf, offset as usize),
        }
    }
}

fn map_mask(key: &[u8], offset: u64) -> u8 {
    let mut off = offset as usize;
    if off > 0x7FFF {
        off %= 0x7FFF;
    }
    let idx = off.wrapping_mul(off).wrapping_add(71214) % key.len();
    let bits = ((idx as u8) & 0x7) + 4;
    let bits = bits % 8;
    // 注意不是循环移位：左右各移 bits 位再或起来，右移不带回来的高位
    key[idx].wrapping_shl(bits as u32) | key[idx].wrapping_shr(bits as u32)
}

const RC4_SEGMENT: usize = 5120;
const RC4_FIRST_SEGMENT: usize = 128;

struct Rc4 {
    key: Vec<u8>,
    box_: Vec<u8>,
    hash: u32,
    n: usize,
}

impl Rc4 {
    fn new(key: &[u8]) -> Self {
        let n = key.len();
        let mut box_ = vec![0u8; n];
        for (i, b) in box_.iter_mut().enumerate() {
            *b = i as u8;
        }
        let mut j = 0usize;
        for i in 0..n {
            j = (j + box_[i] as usize + key[i % n] as usize) % n;
            box_.swap(i, j);
        }
        let mut hash: u32 = 1;
        for i in 0..n {
            let v = key[i] as u32;
            if v == 0 {
                continue;
            }
            let next = hash.wrapping_mul(v);
            if next == 0 || next <= hash {
                break;
            }
            hash = next;
        }
        Rc4 {
            key: key.to_vec(),
            box_,
            hash,
            n,
        }
    }

    fn decrypt(&self, buf: &mut [u8], offset: usize) {
        let mut off = offset;
        let mut pos = 0usize;
        if off < RC4_FIRST_SEGMENT {
            let n = (buf.len() - pos).min(RC4_FIRST_SEGMENT - off);
            self.first_segment(&mut buf[pos..pos + n], off);
            pos += n;
            off += n;
            if pos == buf.len() {
                return;
            }
        }
        if off % RC4_SEGMENT != 0 {
            let n = (buf.len() - pos).min(RC4_SEGMENT - off % RC4_SEGMENT);
            self.a_segment(&mut buf[pos..pos + n], off);
            pos += n;
            off += n;
            if pos == buf.len() {
                return;
            }
        }
        while buf.len() - pos > RC4_SEGMENT {
            self.a_segment(&mut buf[pos..pos + RC4_SEGMENT], off);
            pos += RC4_SEGMENT;
            off += RC4_SEGMENT;
        }
        if pos < buf.len() {
            self.a_segment(&mut buf[pos..], off);
        }
    }

    fn first_segment(&self, buf: &mut [u8], offset: usize) {
        for (i, b) in buf.iter_mut().enumerate() {
            *b ^= self.key[self.segment_skip(offset + i)];
        }
    }

    fn a_segment(&self, buf: &mut [u8], offset: usize) {
        let mut box_ = self.box_.clone();
        let (mut j, mut k) = (0usize, 0usize);
        let skip = offset % RC4_SEGMENT + self.segment_skip(offset / RC4_SEGMENT);
        for i in 0..(skip + buf.len()) {
            j = (j + 1) % self.n;
            k = (box_[j] as usize + k) % self.n;
            box_.swap(j, k);
            if i >= skip {
                let m = (box_[j] as usize + box_[k] as usize) % self.n;
                buf[i - skip] ^= box_[m];
            }
        }
    }

    fn segment_skip(&self, id: usize) -> usize {
        let seed = self.key[id % self.n] as usize;
        if seed == 0 {
            return 0;
        }
        let idx = (self.hash as f64 / ((id as f64 + 1.0) * seed as f64) * 100.0) as i64;
        let mut skip = idx % self.n as i64;
        if skip < 0 {
            skip += self.n as i64;
        }
        skip as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 尾部字段：定长 UTF-16LE，遇到 0 截断
    #[test]
    fn utf16_field_stops_at_nul() {
        let mut buf = vec![0u8; 60];
        for (i, u) in "002pjUZG3IDITo".encode_utf16().enumerate() {
            buf[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        assert_eq!(utf16_field(&buf, 0, 60), "002pjUZG3IDITo");
        assert_eq!(utf16_field(&buf, 0, 0), "");
        assert_eq!(utf16_field(&buf, 100, 60), "");
    }

    /// 固定盐表：跨平台 libm 的 tan 必须得到同一组字节，否则密钥全错
    #[test]
    fn simple_key_matches_reference_table() {
        assert_eq!(
            simple_make_key(106, 8),
            vec![105u8, 86, 70, 56, 43, 32, 21, 11]
        );
    }

    /// 腾讯 TEA 的分组向量（公开用例：16 轮、大端）
    #[test]
    fn tea_block_matches_reference_vector() {
        let k = [0x0102_0304u32, 0x0506_0708, 0x090a_0b0c, 0x0d0e_0f00];
        assert_eq!(
            tea_decrypt_block(0x5627_6ba9_80b9_ec16, &k),
            0x0102_0304_0506_0708
        );
    }

    /// 整条 ekey → 密钥 的推导，用的是公开的测试 ekey（明文是写死的）
    #[test]
    fn ekey_derives_to_reference_key() {
        let ekey = b"VGhpcyBpcyBHFWEh4cjZ1Vi7rJ56XeoPlqGM1sxBGPg7mt89umKclFBr9iqfmFdS";
        let key = derive_key(ekey).unwrap();
        assert_eq!(key, b"This is a test key for test purpose :D");
    }

    /// Map 密码：首字节掩码来自固定算法，换个密钥长度也得稳定
    #[test]
    fn map_mask_is_stable() {
        let key = [0x11u8, 0x22, 0x33, 0x44];
        let first = map_mask(&key, 0);
        assert_eq!(first, map_mask(&key, 0));
        // 偏移换算子后不该 panic，也不该取到越界下标
        for off in [0u64, 1, 0x7FFF, 0x8000, 0xFFFF_FFFF] {
            let _ = map_mask(&key, off);
        }
    }

    /// RC4 分段在任意切块下都得和一次性解完一致
    #[test]
    fn rc4_chunking_is_offset_stable() {
        let key: Vec<u8> = (0..=255u8).chain((0..64u8).map(|b| b.wrapping_mul(3))).collect();
        let c = Rc4::new(&key);
        let plain: Vec<u8> = (0..20000u32).map(|i| (i * 7) as u8).collect();

        let mut whole = plain.clone();
        c.decrypt(&mut whole, 0);

        let mut chunked = plain.clone();
        let mut pos = 0;
        for step in [1usize, 63, 5119, 128, 7000] {
            let end = (pos + step).min(chunked.len());
            if end <= pos {
                break;
            }
            let mut part = chunked[pos..end].to_vec();
            c.decrypt(&mut part, pos);
            chunked[pos..end].copy_from_slice(&part);
            pos = end;
        }
        assert_eq!(whole[..pos], chunked[..pos]);
    }

    /// 头部识别：认得出 flac / ogg / m4a / mp3，乱码一律不认
    #[test]
    fn audio_sniffing() {
        assert!(looks_like_audio(b"fLaC\0\0\0\x22"));
        assert!(looks_like_audio(b"OggS\0\x02"));
        assert!(looks_like_audio(b"ID3\x03\0\0"));
        assert!(looks_like_audio(b"\0\0\0\x20ftypM4A "));
        assert!(looks_like_audio(b"\xFF\xFB\x90\x64"));
        assert!(!looks_like_audio(b"\x04{$0deX0\x12"));
    }

    /// 输出扩展名按资源文件名走；认不出来就按 ogg
    #[test]
    fn out_ext_follows_resource_name() {
        assert_eq!(out_ext("F0M001iueA50BxbtH.mflac"), "flac");
        assert_eq!(out_ext("O6M0001rw8l3qmwU.mgg"), "ogg");
        assert_eq!(out_ext("X.mmp4"), "m4a");
        assert_eq!(out_ext("怪名字"), "ogg");
    }

    /// 内存里那串 authst 要从 JSON 片段里切准
    #[test]
    fn authst_is_extracted_from_memory_blob() {
        let blob = br#"junk{"authst":"QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo","uin":1}junk"#;
        assert_eq!(
            scan_creds(blob).map(|(_, t)| t).as_deref(),
            Some("QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo")
        );
        assert!(scan_creds(br#"{"authst":""}"#).is_none());
    }

    /// 真文件端到端：要联网 + 本机 QQ 音乐登录态，所以默认不跑。
    ///   PowerShell: `$env:FY_QMC_FILE="D:\...\x.mgg"` 再跑 `cargo test -- --ignored real_file`
    #[test]
    #[ignore]
    fn decrypts_a_real_file_when_asked() {
        let path = std::env::var("FY_QMC_FILE").expect("没设 FY_QMC_FILE");
        let tag = read_tag(Path::new(&path)).expect("读尾部失败");
        eprintln!(
            "[qmc] mid={} file={} audio_len={}",
            tag.mid, tag.file_name, tag.audio_len
        );
        let ekey = match (
            std::env::var("FY_QMC_UIN"),
            std::env::var("FY_QMC_AUTHST"),
        ) {
            (Ok(u), Ok(a)) => {
                eprintln!("[qmc] 用环境变量里的凭据（uin={u}）");
                fetch_ekey_raw(&u, &a, &tag.mid, &tag.file_name)
            }
            _ => fetch_ekey(&tag.mid, &tag.file_name),
        }
        .expect("取 ekey 失败");
        eprintln!("[qmc] ekey 长度 {}", ekey.len());
        let key = derive_key(ekey.as_bytes()).expect("推导密钥失败");
        eprintln!("[qmc] key 长度 {}", key.len());
        let out = decrypt_with(Path::new(&path), &tag, ekey.as_bytes()).expect("解密失败");
        let head = fs::read(&out).map(|b| b[..16.min(b.len())].to_vec()).unwrap();
        eprintln!("[qmc] 输出 {} head={:02x?}", out.display(), head);
        assert!(looks_like_audio(&head));
    }

    /// 诊断用：把进程内存里找到的凭据全打出来。
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn dumps_authst_context() {
        let found = super::platform::collect_creds(8);
        for (qq, tok) in &found {
            eprintln!("[hit] qq={qq:?} token={tok} len={}", tok.len());
        }
        eprintln!("[qmc] distinct={}", found.len());
    }
}
