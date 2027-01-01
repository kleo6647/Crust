//! Manual, anonymous 24-hour uploads to Litterbox. Runs in a helper process so
//! network activity and clipboard work do not block capture or the settings UI.

use crate::{config::Config, toast::{self, Look}};
use std::fs::{File, OpenOptions};
use std::os::windows::{fs::OpenOptionsExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, GlobalFree, HANDLE};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, CreateMutexW};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};
use windows::core::{Result, w};

const API: &str = "https://litterbox.catbox.moe/resources/internals/api.php";
const FILES: &str = "https://litter.catbox.moe/";
const LIMIT: u64 = 1_000_000_000;
const KEEP: u64 = 24 * 60 * 60;

pub fn link_file(clip: &Path) -> PathBuf {
    clip.with_extension("share.txt")
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Reuse only links for this exact local file, before their requested expiry.
fn identity(file: &File) -> std::io::Result<String> {
    let info = file.metadata()?;
    let modified = info.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    Ok(format!("{}:{modified}", info.len()))
}

fn response(text: &str) -> std::result::Result<String, String> {
    let url = text.trim();
    let name = url.strip_prefix(FILES).and_then(|n| n.strip_suffix(".mp4"));
    if !name.is_some_and(|n| (6..=64).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return Err("Litterbox did not return a valid clip link. Try again later.".into());
    }
    Ok(url.into())
}

fn cached(text: &str, id: &str, now: u64) -> Option<String> {
    let mut lines = text.lines();
    let url = response(lines.next()?).ok()?;
    let expires: u64 = lines.next()?.strip_prefix("expires_unix=")?.parse().ok()?;
    if expires <= now || expires > now.saturating_add(KEEP) || lines.next()?.strip_prefix("file=")? != id {
        return None;
    }
    Some(url)
}

fn saved_link(clip: &Path, id: &str) -> Option<String> {
    let path = link_file(clip);
    if std::fs::metadata(&path).ok()?.len() > 4096 {
        return None;
    }
    cached(&std::fs::read_to_string(path).ok()?, id, seconds())
}

pub fn has_link(clip: &Path) -> bool {
    File::open(clip).ok().and_then(|f| identity(&f).ok()).and_then(|id| saved_link(clip, &id)).is_some()
}

/// Quote curl's multipart filename syntax as well as passing it as one OS
/// argument. Commas, semicolons, Unicode and spaces in local paths must work.
fn form_file(clip: &Path) -> String {
    let path = clip.as_os_str().to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    format!("fileToUpload=@\"{path}\";filename=clip.mp4;type=video/mp4")
}

fn request(clip: &Path) -> Command {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
    let mut cmd = Command::new(windows.join("System32\\curl.exe"));
    cmd.args(["--disable", "--fail", "--silent", "--show-error", "--proto", "=https"])
        .args(["--connect-timeout", "15", "--max-time", "900", "--max-filesize", "4096"])
        .args(["--form-string", "reqtype=fileupload", "--form-string", "time=24h"])
        .args(["--form-string", "fileNameLength=16", "--form", &form_file(clip), API])
        .creation_flags(CREATE_NO_WINDOW.0);
    cmd
}

fn upload(clip: &Path, config: &Config) -> std::result::Result<String, String> {
    upload_with(clip, config.sharing, |clip| {
        toast::show("Uploading clip|Litterbox, available for 24 hours", Look::On, None);
        let output = request(clip).output().map_err(|e| format!("Could not start the upload: {e}"))?;
        if !output.status.success() {
            crate::log(&format!("Temporary upload: curl exited with {}", output.status));
            return Err("The upload failed. Check your connection and try again. Your local clip is kept.".into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    })
}

fn upload_with(clip: &Path, enabled: bool, send: impl FnOnce(&Path) -> std::result::Result<String, String>) -> std::result::Result<String, String> {
    if !enabled {
        return Err("Enable temporary sharing in Settings and save first.".into());
    }
    if !clip.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
        return Err("Choose an MP4 clip to upload.".into());
    }
    let clip = std::path::absolute(clip).map_err(|e| e.to_string())?;
    // Refuse unfinished files, and keep the selected file unchanged while curl
    // reads it. Another reader (curl) is allowed; writes and deletes are not.
    let file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(&clip)
        .map_err(|_| "The clip is still being saved or cannot be read. Try again when it is finished.".to_string())?;
    let info = file.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() || info.len() == 0 || info.len() > LIMIT {
        return Err("Litterbox accepts clips up to 1 GB. Trim a larger clip before uploading.".into());
    }
    let id = identity(&file).map_err(|e| e.to_string())?;
    if let Some(url) = saved_link(&clip, &id) {
        return Ok(url);
    }
    let expires = seconds() + KEEP;
    let url = response(&send(&clip)?)?;
    let note = format!("{url}\nexpires_unix={expires}\nfile={id}\n\nLitterbox link requested for 24 hours. Anyone with the link can view the clip.\nDeleting this file or the local clip does not remove the hosted copy.\n");
    if let Err(e) = std::fs::write(link_file(&clip), note) {
        crate::log(&format!("Could not save temporary clip link: {e}"));
    }
    Ok(url)
}

fn copy_link(url: &str) -> Result<()> {
    let text: Vec<u16> = url.encode_utf16().chain([0]).collect();
    unsafe {
        let owner = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)?;
        let put = || -> Result<()> {
            let mut opened = OpenClipboard(Some(owner));
            for _ in 0..20 {
                if opened.is_ok() { break; }
                std::thread::sleep(Duration::from_millis(50));
                opened = OpenClipboard(Some(owner));
            }
            opened?;
            let write = || -> Result<()> {
                let memory = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2)?;
                let to = GlobalLock(memory) as *mut u16;
                if to.is_null() {
                    let error = windows::core::Error::from_thread();
                    let _ = GlobalFree(Some(memory));
                    return Err(error);
                }
                std::ptr::copy_nonoverlapping(text.as_ptr(), to, text.len());
                let _ = GlobalUnlock(memory);
                if let Err(e) = EmptyClipboard().and_then(|_| SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(memory.0))).map(|_| ())) {
                    let _ = GlobalFree(Some(memory));
                    return Err(e);
                }
                Ok(())
            };
            let result = write();
            let _ = CloseClipboard();
            result
        };
        let result = put();
        let _ = DestroyWindow(owner);
        result
    }
}

pub fn run(clip: &Path, config: &Config) {
    let single = match unsafe { CreateMutexW(None, false, w!("CrustTemporaryUpload")) } {
        Ok(handle) => handle,
        Err(e) => { crate::log(&format!("Temporary upload: {e}")); return; }
    };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        let _ = unsafe { CloseHandle(single) };
        let _ = toast::show("An upload is already running|Wait for it to finish", Look::Off, None).join();
        return;
    }
    let notice = match upload(clip, config) {
        Ok(url) => match copy_link(&url) {
            Ok(()) => toast::show("Link copied|Paste to share. Expires within 24 hours.", Look::On, Some(link_file(clip))),
            Err(e) => {
                crate::log(&format!("Temporary link clipboard: {e}"));
                // Also works when the clip folder is read-only or its link file could not be saved.
                unsafe {
                    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_OK};
                    MessageBoxW(None, &windows::core::HSTRING::from(format!("Your clip link:\n\n{url}\n\nThe clipboard is busy. Copy this link, or find it in the .share.txt file beside your clip.")), w!("Temporary clip link"), MB_OK);
                }
                toast::show("Clip uploaded|The clipboard was busy", Look::Off, Some(link_file(clip)))
            }
        },
        Err(e) => {
            crate::log(&format!("Temporary upload: {e}"));
            toast::show(format!("Clip not uploaded|{e}"), Look::Problem, None)
        }
    };
    let _ = notice.join();
    let _ = unsafe { CloseHandle(single) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_are_explicit_and_links_are_reused_without_sending_again() {
        let folder = std::env::temp_dir().join(format!("crust-share-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let clip = folder.join("game, match; 試合.mp4");
        std::fs::write(&clip, b"offline upload fixture").unwrap();
        let local = std::fs::read(&clip).unwrap();
        let url = "https://litter.catbox.moe/abcdef.mp4";
        let never_send = |_: &Path| -> std::result::Result<String, String> { panic!("must not upload") };

        assert!(upload_with(&clip, false, never_send).is_err());
        assert!(!link_file(&clip).exists());
        assert!(upload_with(&clip, true, |_| Err("offline".into())).is_err());
        assert_eq!(std::fs::read(&clip).unwrap(), local);
        assert!(!link_file(&clip).exists());
        assert!(upload_with(&clip, true, |_| Ok("host error".into())).is_err());
        assert!(!link_file(&clip).exists());

        // An open writer means the recorder is still saving this clip.
        let writer = OpenOptions::new().write(true).open(&clip).unwrap();
        assert!(upload_with(&clip, true, never_send).is_err());
        drop(writer);
        assert_eq!(upload_with(&clip, true, |_| Ok(url.into())).unwrap(), url);
        assert_eq!(std::fs::read(&clip).unwrap(), local);
        assert!(has_link(&clip));
        assert_eq!(upload_with(&clip, true, never_send).unwrap(), url);
        assert!(upload_with(&clip, false, never_send).is_err());

        std::fs::write(&clip, b"a changed offline upload fixture").unwrap();
        assert!(!has_link(&clip));
        assert!(upload_with(&clip, true, |_| Err("needs another upload".into())).is_err());
        std::fs::remove_file(link_file(&clip)).unwrap();
        std::fs::remove_file(&clip).unwrap();
        std::fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn only_accepts_clip_links_from_the_upload_host() {
        assert_eq!(response(" https://litter.catbox.moe/Abc123.mp4\n").unwrap(), "https://litter.catbox.moe/Abc123.mp4");
        for text in ["Upload failed", "http://litter.catbox.moe/abcdef.mp4", "https://litter.catbox.moe.evil.org/abcdef.mp4", "https://evil.org/abcdef.mp4", "https://litter.catbox.moe/../abcdef.mp4", "https://litter.catbox.moe/abcdef.mp4\nanything", "https://litter.catbox.moe/abcdef.exe"] {
            assert!(response(text).is_err(), "{text}");
        }
    }

    #[test]
    fn expired_links_and_changed_clips_are_not_reused() {
        let text = "https://litter.catbox.moe/abcdef.mp4\nexpires_unix=100000\nfile=123:456\n";
        assert!(cached(text, "123:456", 99999).is_some());
        assert!(cached(text, "123:456", 100000).is_none());
        assert!(cached(text, "123:457", 99999).is_none());
        assert!(cached(text, "124:456", 99999).is_none());
        assert!(cached(text, "123:456", 1).is_none());
    }

    #[test]
    fn multipart_paths_cannot_add_form_fields() {
        assert_eq!(form_file(Path::new("C:\\Clips\\game, match; @a.mp4")), "fileToUpload=@\"C:\\\\Clips\\\\game, match; @a.mp4\";filename=clip.mp4;type=video/mp4");
        let cmd = request(Path::new("C:\\Clips\\試合.mp4"));
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(args[0], "--disable");
        assert!(args.contains(&"time=24h".into()));
        assert!(args.contains(&"fileToUpload=@\"C:\\\\Clips\\\\試合.mp4\";filename=clip.mp4;type=video/mp4".into()));
        assert!(!args.contains(&"--location".into()));
    }
}
