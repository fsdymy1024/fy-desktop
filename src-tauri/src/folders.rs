//! 系统文件夹选择框。
//!
//! 曲库文件夹（本地播放器）和歌词目录（两种播放来源都要）都用它，所以不放进
//! `player.rs`——那个模块在 `--no-default-features` 下不编译，歌词目录仍得能选。

use std::sync::mpsc;

/// 弹系统原生文件夹选择框，返回绝对路径；用户取消返回空串。
///
/// 用独立 STA 线程跑：命令线程的 COM 套间不确定，Shell 对话框要 STA。
pub fn pick_folder() -> Result<String, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("fy-pick-folder".into())
        .spawn(move || {
            let _ = tx.send(pick_folder_blocking());
        })
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())?
}

#[cfg(windows)]
fn pick_folder_blocking() -> Result<String, String> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FILEOPENDIALOGOPTIONS, FOS_FORCEFILESYSTEM,
        FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };

    unsafe {
        // Shell 对话框建议 STA；若本线程已被初始化成别的套间，沿用即可
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| e.to_string())?;
        let opts = dialog.GetOptions().map_err(|e| e.to_string())?;
        let flags = opts.0 | FOS_PICKFOLDERS.0 | FOS_FORCEFILESYSTEM.0;
        dialog
            .SetOptions(FILEOPENDIALOGOPTIONS(flags))
            .map_err(|e| e.to_string())?;

        if let Err(e) = dialog.Show(None) {
            // 0x800704C7 = 用户取消，不当错误
            if e.code().0 as u32 == 0x8007_04C7 {
                return Ok(String::new());
            }
            return Err(e.to_string());
        }

        let item = dialog.GetResult().map_err(|e| e.to_string())?;
        let pw = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|e| e.to_string())?;
        let out = pw.to_string().map_err(|e| e.to_string())?;
        CoTaskMemFree(Some(pw.0 as *const core::ffi::c_void));
        Ok(out)
    }
}

#[cfg(not(windows))]
fn pick_folder_blocking() -> Result<String, String> {
    Err("当前平台不支持文件夹选择".into())
}
