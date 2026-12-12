//! Running from one of the self-contained packages (the Flatpak, the
//! AppImage): the tools that ship next to the program (yt-dlp, deno).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The bundled yt-dlp, and the folder of its self-updating copy.
static UPDATE: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();

/// Call first thing, while the process has a single thread.
pub fn setup() {
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) else { return };
    // Tools next to the program come after the system's own (those are
    // usually kept up to date); yt-dlp finds deno through PATH too.
    let mut paths: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if !paths.contains(&dir) {
        paths.push(dir.clone());
    }
    // The bundled yt-dlp is as old as the package, and YouTube breaks old
    // ones every few weeks (the Flatpak can't see the system's). Without a
    // system yt-dlp, a copy that updates itself goes right before it.
    let at = paths.iter().position(|p| *p == dir).unwrap_or_default();
    let packaged = Path::new("/.flatpak-info").exists() || std::env::var_os("APPIMAGE").is_some();
    let own = crate::config::data_dir().join("bin");
    let update = packaged && dir.join("yt-dlp").is_file() && !paths[..at].iter().any(|p| p.join("yt-dlp").is_file());
    if update {
        paths.insert(at, own.clone());
    }
    if let Ok(joined) = std::env::join_paths(&paths) {
        // SAFETY: no other threads exist yet.
        unsafe { std::env::set_var("PATH", joined) };
    }
    if update {
        let _ = UPDATE.set((dir.join("yt-dlp"), own));
    }
}

/// Brings the self-updating yt-dlp up to date (in the background, at most
/// once a day). Only the primary instance calls this: `gtube <link>` while
/// GTube runs exits right away and would cut it short.
pub fn update_tools() {
    if let Some((bundled, own)) = UPDATE.get() {
        std::thread::spawn(|| update_ytdlp(bundled, own));
    }
}

/// Makes `own`/yt-dlp a copy of `bundled` and runs its self-update.
fn update_ytdlp(bundled: &Path, own: &Path) {
    let stamp = own.join("checked");
    let fresh = std::fs::metadata(&stamp).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if fresh.is_some_and(|age| age.as_secs() < 24 * 3600) || std::fs::create_dir_all(own).is_err() {
        return;
    }
    let exe = own.join("yt-dlp");
    if !exe.is_file() {
        // Under another name until complete: PATH must never find half a file.
        let tmp = own.join("yt-dlp.part");
        if let Err(e) = std::fs::copy(bundled, &tmp).and_then(|_| std::fs::rename(&tmp, &exe)) {
            crate::log::warn(&format!("yt-dlp: could not copy {} to {}: {e}", bundled.display(), own.display()));
            return;
        }
    }
    match std::process::Command::new(&exe).arg("-U").stdin(std::process::Stdio::null()).output() {
        Ok(out) => {
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            crate::log::info(&format!("yt-dlp -U: {last}"));
            let _ = std::fs::write(&stamp, "");
        }
        Err(e) => crate::log::warn(&format!("yt-dlp -U: {e}")),
    }
}
