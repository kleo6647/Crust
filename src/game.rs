//! Finds the game being played: the window in front, when it covers its whole screen.
//! It only asks Windows about windows, never the game itself, so anti-cheat has nothing to see.

use std::sync::RwLock;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PWSTR;

/// Apps that can cover the whole screen without being a game, by lowercase file name (sorted).
const NOT_GAMES: &[&str] = &[
    "afterfx", "alacritty", "applicationframehost", "blender", "brave", "capcut", "chrome", "claude", "code",
    "discord", "discordcanary", "discordptb", "explorer", "firefox", "i_view64", "irfanview", "kitty", "kodi",
    "lockapp", "medal", "mpc-hc64", "mpv", "ms-teams", "msedge", "mstsc", "notion", "nvidia app", "nvidia overlay",
    "obs32", "obs64", "obsidian", "opera", "overwolf", "overwolfbrowser", "photos", "photosapp", "plex", "potplayer",
    "potplayermini", "potplayermini64", "powerpnt", "premiere pro", "resolve", "screenclippinghost", "searchhost",
    "shellexperiencehost", "slack", "snippingtool", "spotify", "startmenuexperiencehost", "steamwebhelper", "stremio",
    "teams", "telegram", "textinputhost", "vivaldi", "vlc", "wezterm-gui", "windowsterminal", "zen", "zoom",
];

#[derive(Clone, Copy)]
pub struct Game {
    window: HWND,
    pub process: u32,
}

static CUSTOM_LISTS: RwLock<(Vec<String>, Vec<String>)> = RwLock::new((Vec::new(), Vec::new()));

/// Updates custom include (always treated as games, even windowed) and exclude lists from config.
pub fn set_lists(include: &[String], exclude: &[String]) {
    if let Ok(mut lists) = CUSTOM_LISTS.write() {
        *lists = (include.to_vec(), exclude.to_vec());
    }
}

/// The game in front, if there is one.
pub fn current() -> Option<Game> {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() || !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return None;
        }
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        if process == GetCurrentProcessId() {
            return None;
        }
        // Without a file name it can't be told apart from an app of Windows itself.
        let name = file_name(process)?;
        let (included, excluded) = list_match(&name);
        if included {
            return Some(Game { window, process });
        }
        (!excluded && covers_screen(window)).then_some(Game { window, process })
    }
}

fn list_match(name: &str) -> (bool, bool) {
    if let Ok(lists) = CUSTOM_LISTS.read() {
        let included = lists.0.iter().any(|n| n == name);
        let excluded = !included && (is_excluded(name) || lists.1.iter().any(|n| n == name));
        (included, excluded)
    } else {
        (false, is_excluded(name))
    }
}

fn is_excluded(name: &str) -> bool {
    NOT_GAMES.binary_search(&name).is_ok()
}

unsafe fn covers_screen(window: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return false;
        }
        // A maximized app has a title bar. The desktop belongs to explorer, which is on the list.
        if GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0 {
            return false;
        }
        if GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
        let (mut r, mut screen) = (RECT::default(), MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() });
        if GetWindowRect(window, &mut r).is_err()
            || !GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen).as_bool()
        {
            return false;
        }
        let s = screen.rcMonitor;
        r.left <= s.left && r.top <= s.top && r.right >= s.right && r.bottom >= s.bottom
    }
}

/// Lowercase, without the folder and `.exe`.
unsafe fn file_name(process: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let (mut text, mut length) = ([0u16; 1024], 1024);
        let found = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(text.as_mut_ptr()), &mut length);
        let _ = CloseHandle(handle);
        found.ok()?;
        let path = String::from_utf16_lossy(&text[..length as usize]);
        Some(std::path::Path::new(&path).file_stem()?.to_string_lossy().to_lowercase())
    }
}

impl Game {
    #[cfg(test)]
    pub fn of(process: u32) -> Self {
        Game { window: HWND::default(), process }
    }

    pub fn is_running(&self) -> bool {
        unsafe {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, self.process) {
                Ok(handle) => {
                    let mut code = 0;
                    let known = GetExitCodeProcess(handle, &mut code);
                    let _ = CloseHandle(handle);
                    known.is_err() || code == STILL_ACTIVE.0 as u32
                }
                // Any other error means that it is there, but may not be opened.
                Err(e) => e.code() != ERROR_INVALID_PARAMETER.to_hresult(),
            }
        }
    }

    /// Its window title, made safe for a file name.
    pub fn name(&self) -> Option<String> {
        let mut text = [0u16; 256];
        let length = unsafe { GetWindowTextW(self.window, &mut text) };
        clean(&String::from_utf16_lossy(&text[..length.max(0) as usize]))
    }

    /// The monitor this game window is currently on.
    pub fn monitor(&self) -> HMONITOR {
        unsafe { MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST) }
    }

    /// The top-level window handle of this game.
    pub fn window(&self) -> HWND {
        self.window
    }
}

fn clean(title: &str) -> Option<String> {
    // "Minecraft 1.21 - Multiplayer" would make a folder for each part of the game.
    let title = title.split(" - ").next().unwrap_or_default();
    let safe: String = title.chars().filter(|c| c.is_alphanumeric() || " .,'&()!+-_".contains(*c)).take(60).collect();
    // Windows does not allow a dot or space at the end.
    let name = safe.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(['.', ' ']).to_string();
    let first = name.split('.').next().unwrap_or_default().to_uppercase();
    let reserved = matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || first.len() == 4 && (first.starts_with("COM") || first.starts_with("LPT")) && first.ends_with(|c: char| c.is_ascii_digit());
    name.contains(char::is_alphanumeric).then(|| if reserved { format!("{name}_") } else { name })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_become_safe_folder_names() {
        for (title, name) in [
            ("VALORANT  ", Some("VALORANT")),
            ("Counter-Strike 2", Some("Counter-Strike 2")),
            ("Minecraft* 1.21 - Multiplayer", Some("Minecraft 1.21")),
            ("Tom Clancy's: Siege\u{2122}", Some("Tom Clancy's Siege")),
            ("..\\..\\Windows", Some("....Windows")),
            ("What?...", Some("What")),
            ("NUL", Some("NUL_")),
            ("com1.exe", Some("com1.exe_")),
            ("", None),
            ("..", None),
        ] {
            assert_eq!(clean(title).as_deref(), name, "{title}");
        }
    }

    #[test]
    fn excluded_apps_list_is_sorted_and_lowercase() {
        for pair in NOT_GAMES.windows(2) {
            assert!(pair[0] < pair[1], "NOT_GAMES must be strictly sorted: {} >= {}", pair[0], pair[1]);
        }
        for app in NOT_GAMES {
            assert_eq!(*app, app.to_lowercase());
            assert!(is_excluded(app));
        }
        assert!(!is_excluded("valorant-win64-shipping"));
    }

    #[test]
    fn custom_lists_override_defaults() {
        set_lists(&["chrome".into(), "minecraft".into()], &["customapp".into()]);
        assert_eq!(list_match("chrome"), (true, false));
        assert_eq!(list_match("minecraft"), (true, false));
        assert_eq!(list_match("customapp"), (false, true));
        assert_eq!(list_match("valorant-win64-shipping"), (false, false));
        set_lists(&[], &[]);
    }

    #[test]
    fn knows_when_a_process_ended() {
        use std::os::windows::process::CommandExt;
        assert!(Game::of(std::process::id()).is_running());
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "exit"])
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .unwrap();
        child.wait().unwrap();
        assert!(!Game::of(child.id()).is_running());
    }
}
