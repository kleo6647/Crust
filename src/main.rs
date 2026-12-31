#![windows_subsystem = "windows"]

mod audio;
mod buffer;
mod config;
mod drive;
mod duplicate;
mod encoder;
mod game;
mod glass;
mod menu;
mod mp4;
mod nvidia;
mod others;
mod popup;
mod report;
mod scale;
mod screens;
mod settings;
mod small;
mod sound;
mod toast;
mod update;
mod video;

use buffer::{Buffer, Shared};
use config::Config;
use game::Game;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use toast::Look;
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFShutdown, MFStartup};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows::Win32::System::SystemInformation::{GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

const WM_TRAY: u32 = WM_APP + 1;
const WM_NOTICE: u32 = WM_APP + 2;
/// With 1 when new settings were saved, and 0 when the window closed.
const WM_SETTINGS_DONE: u32 = WM_APP + 3;
const WM_SETTINGS_ACTIVE: u32 = WM_APP + 4;
const WM_UPDATED: u32 = WM_APP + 5;

// Shared by the hotkeys and the tray menu.
const SAVE: usize = 1;
const RECORD: usize = 2;
const FOLDER: usize = 3;
const SETTINGS: usize = 4;
const QUIT: usize = 5;
const ON_OFF: usize = 6;
const SMALL: usize = 7;
const UPDATE: usize = 8;
const MIC: usize = 9;
const SCREENSHOT: usize = 10;
/// The timer that gives back start-up memory.
const TRIM: usize = 2;
/// The timer that looks for a new version: right after the start, then every hour, in case it was not possible before.
const NEWS: usize = 3;
const NEWS_FIRST: u32 = 2_000;
const NEWS_AGAIN: u32 = 3_600_000;
/// Opened by the user or by Windows, and not looked for a new version yet.
static FRESH: AtomicBool = AtomicBool::new(false);

// In icon/app.res.
const ICON_ON: usize = 3;
const ICON_OFF: usize = 4;

/// Current time in 100 ns units, on the same clock the sound device uses.
pub fn now() -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    unsafe {
        let frequency = *FREQUENCY.get_or_init(|| {
            let mut f = 0;
            let _ = QueryPerformanceFrequency(&mut f);
            f
        });
        let mut ticks = 0;
        let _ = QueryPerformanceCounter(&mut ticks);
        (ticks as i128 * buffer::SECOND as i128 / frequency as i128) as i64
    }
}

fn app_folder() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Into::into)).unwrap_or_default()
}

/// Appends to log.txt next to the app, with the time.
pub fn log(text: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(report::log_file()) {
        let t = unsafe { GetLocalTime() };
        let _ = writeln!(f, "{}-{:02}-{:02} {:02}:{:02}:{:02}  {text}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    }
}

/// Keeps the newest lines of a log that got long: enough for about 6 hours of playing.
fn trim_log(file: &Path) {
    const MOST: usize = 128 * 1024;
    let Ok(text) = std::fs::read(file) else { return };
    if text.len() > MOST {
        let rest = &text[text.len() - MOST / 2..];
        let line = rest.iter().position(|b| *b == b'\n').map_or(0, |n| n + 1);
        let _ = std::fs::write(file, &rest[line..]);
    }
}

/// A message for the user, sent from a worker thread to the window.
struct Notice {
    title: &'static str,
    /// The saved files when `ok`, one per line.
    text: String,
    ok: bool,
    recording_ended: bool,
}

#[derive(Clone, Copy)]
struct Window(HWND);
// Only used with PostMessageW, which any thread may call.
unsafe impl Send for Window {}

impl Window {
    fn notify(self, notice: Notice) {
        log(&format!("{}: {}", notice.title, notice.text));
        let raw = Box::into_raw(Box::new(notice));
        unsafe {
            if PostMessageW(Some(self.0), WM_NOTICE, WPARAM(0), LPARAM(raw as isize)).is_err() {
                drop(Box::from_raw(raw));
            }
        }
    }
}

struct App {
    window: Window,
    /// Off only shows the tray icon: nothing is captured, and only the hotkeys for on/off and Discord are taken.
    on: bool,
    config: Config,
    shared: Shared,
    shots: Option<mpsc::Sender<video::ShotRequest>>,
    recording: bool,
    /// Files still being written. Quitting waits for them.
    writers: Vec<JoinHandle<()>>,
    /// Recording, on, off.
    icons: [HICON; 3],
    /// The game that was seen while on. When it closes, Crust turns off.
    game: Option<Game>,
    /// The process of a game the user turned Crust off in, so it stays off.
    skip: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// The hidden window of the app. Another one takes its place when new settings were saved.
    static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// Set when new settings were saved, to start again with them.
    static RESTART: Cell<bool> = const { Cell::new(false) };
    /// Set to start the app again, turned the other way.
    static SWITCH: Cell<bool> = const { Cell::new(false) };
    /// Set to start the app again as the version that took its place.
    static UPDATED: Cell<bool> = const { Cell::new(false) };
    /// The next `App::skip`.
    static SKIP: Cell<u32> = const { Cell::new(0) };
}

impl App {
    fn write_in_background(&mut self, work: impl FnOnce(Window) + Send + 'static) {
        self.writers.retain(|w| !w.is_finished());
        let window = self.window;
        self.writers.push(std::thread::spawn(move || {
            start_com();
            work(window);
        }));
    }

    /// The game being played, also while the user is briefly in another window.
    fn playing(&self) -> Option<Game> {
        game::current().or(self.game.filter(Game::is_running))
    }

    /// The folder and the start of the name for a new file: sorted by game when there is one.
    fn place(&self, kind: &str) -> (PathBuf, String) {
        let folder = &self.config.output;
        match self.playing().and_then(|g| g.name()) {
            Some(name) if kind == "Replay" => (folder.join(&name), name),
            Some(name) => (folder.join(&name), format!("{name} {}", kind.to_lowercase())),
            None if self.config.desktop_folder => (folder.join("Desktop"), kind.into()),
            None => (folder.clone(), kind.into()),
        }
    }

    /// Answers the key at once. The clip is safe from here on, but writing it can take seconds.
    fn saving(&self, text: &'static str) {
        let volume = self.config.own_volume;
        std::thread::spawn(move || sound::play(sound::SAVED, volume));
        toast::show(text, Look::On, None);
    }

    fn save_replay(&mut self) {
        let Some(snapshot) = self.shared.lock().unwrap().snapshot() else {
            self.window.notify(Notice {
                title: "Replay not saved",
                text: "Nothing captured yet".into(),
                ok: false,
                recording_ended: false,
            });
            return;
        };
        self.saving("Saving replay");
        let (folder, kind) = self.place("Replay");
        self.write_in_background(move |window| {
            // Background mode lowers both CPU and disk I/O priority so saving a replay does not disturb the game.
            let bg = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN).is_ok() };
            if !bg {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
                }
            }
            let result = mp4::save_replay(&folder, &kind, snapshot);
            if bg {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
                }
            }
            window.notify(match result {
                Ok(p) => Notice { title: "Replay saved", text: p.display().to_string(), ok: true, recording_ended: false },
                Err(text) => Notice { title: "Replay not saved", text, ok: false, recording_ended: false },
            });
        });
    }

    fn take_screenshot(&self) {
        let Some(shots) = &self.shots else { return };
        let (folder, kind) = self.place("Screenshot");
        let window = self.window;
        let volume = self.config.own_volume;
        let req = video::ShotRequest {
            folder,
            kind,
            done: Box::new(move |result| {
                if result.is_ok() {
                    std::thread::spawn(move || sound::play(sound::SAVED, volume));
                }
                window.notify(match result {
                    Ok(p) => Notice { title: "Screenshot saved", text: p.display().to_string(), ok: true, recording_ended: false },
                    Err(text) => Notice { title: "Screenshot not saved", text, ok: false, recording_ended: false },
                });
            }),
        };
        if shots.send(req).is_err() {
            window.notify(Notice {
                title: "Screenshot not saved",
                text: "Screen capture is not running".into(),
                ok: false,
                recording_ended: false,
            });
        }
    }

    fn toggle_recording(&mut self) {
        if self.recording {
            self.recording = false;
            toast::set_recording_indicator(false);
            self.shared.lock().unwrap().stop_recording();
            self.saving("Saving recording");
        } else {
            self.recording = true;
            if self.config.recording_indicator {
                toast::set_recording_indicator(true);
            }
            let volume = self.config.own_volume;
            std::thread::spawn(move || sound::play(sound::ON, volume));
            toast::show("Recording started", Look::On, None);
            let (sender, events) = mpsc::channel();
            self.shared.lock().unwrap().start_recording(sender);
            let (folder, kind) = self.place("Recording");
            self.write_in_background(move |window| {
                window.notify(match mp4::record(&folder, &kind, events) {
                    Ok(files) => {
                        let names: Vec<_> = files.iter().map(|p| p.display().to_string()).collect();
                        Notice {
                            title: "Recording saved",
                            text: names.join("\n"),
                            ok: !files.is_empty(),
                            recording_ended: false,
                        }
                    }
                    Err(text) => Notice { title: "Recording stopped", text, ok: false, recording_ended: true },
                });
            });
        }
        self.tray(NIM_MODIFY, None);
    }

    /// Leaves the microphone out, or adds it again. The replay goes on.
    fn toggle_mic(&mut self) {
        let muted = !self.config.mic_muted;
        self.config.mic_muted = muted;
        audio::MUTED.store(muted, Ordering::Relaxed);
        let volume = self.config.own_volume;
        std::thread::spawn(move || sound::play(if muted { sound::OFF } else { sound::ON }, volume));
        if muted { toast::show("Microphone is off", Look::Off, None) } else { toast::show("Microphone is on", Look::On, None) };
        self.tray(NIM_MODIFY, None);
        // Kept, or a voice could be in clips again after a restart without the user knowing.
        let file = config::file(&app_folder());
        let saved = config::load(&file, false).and_then(|c| config::save(&file, &Config { mic_muted: muted, ..c }));
        if let Err(e) = saved {
            log(&format!("Microphone key: {e}"));
        }
    }

    fn finish_files(&mut self) {
        self.recording = false;
        toast::set_recording_indicator(false);
        self.shared.lock().unwrap().stop_recording();
        for w in self.writers.drain(..) {
            let _ = w.join();
        }
    }

    fn tray(&self, action: NOTIFY_ICON_MESSAGE, notice: Option<&Notice>) {
        fn copy(text: &str, to: &mut [u16]) {
            let room = to.len() - 1;
            for (slot, c) in to[..room].iter_mut().zip(text.encode_utf16()) {
                *slot = c;
            }
        }
        let muted = self.config.mic && self.config.mic_muted;
        let (icon, tip) = match (self.on, self.recording) {
            (false, _) => (2, "Crust: off"),
            (true, true) if muted => (0, "Crust: recording, microphone off"),
            (true, true) => (0, "Crust: recording"),
            (true, false) if muted => (1, "Crust: on, microphone off"),
            (true, false) => (1, "Crust: on"),
        };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window.0,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.icons[icon],
            ..Default::default()
        };
        copy(tip, &mut data.szTip);
        if let Some(n) = notice {
            data.uFlags |= NIF_INFO;
            data.dwInfoFlags = NIIF_NOSOUND | if n.ok { NIIF_INFO } else { NIIF_ERROR };
            copy(n.title, &mut data.szInfoTitle);
            copy(&n.text, &mut data.szInfo);
        }
        let _ = unsafe { Shell_NotifyIconW(action, &data) };
    }

    fn show(&mut self, n: Notice) {
        if n.recording_ended {
            self.recording = false;
            toast::set_recording_indicator(false);
            self.shared.lock().unwrap().stop_recording();
        }
        // Some games hide everything on top of them, so there is a sound too. `saving` played the one for a clip.
        if !n.ok {
            let volume = self.config.own_volume;
            std::thread::spawn(move || sound::play(sound::PROBLEM, volume));
        }
        let clip = n.ok.then(|| n.text.lines().next().unwrap_or_default().into());
        toast::show(n.title, if n.ok { Look::On } else { Look::Problem }, clip);
        // Windows keeps its own notification, so a problem can be read after the game.
        self.tray(NIM_MODIFY, (!n.ok).then_some(&n));
    }
}

/// An icon from `icon/app.res`.
pub fn load_icon(id: usize, size: i32) -> Result<HICON> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = LoadImageW(Some(instance), PCWSTR(id as _), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)?;
        Ok(HICON(icon.0))
    }
}

fn start_com() {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

fn open(target: &std::path::Path) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL) };
}

fn menu_command(window: HWND) -> usize {
    let (on, recording, save_key, record_key, screenshot_key, on_off_key, discord_key) = APP.with_borrow(|a| {
        let a = a.as_ref().unwrap();
        let c = &a.config;
        (
            a.on,
            a.recording,
            c.save_key.text.clone(),
            c.record_key.text.clone(),
            c.screenshot_key.text.clone(),
            c.on_off_key.text.clone(),
            c.discord_key.text.clone(),
        )
    });
    let mic = APP.with_borrow(|a| a.as_ref().map(|a| a.config.clone()).filter(|c| c.mic));
    let entry = |id: usize, text: &str, key: &str| (id, text.to_string(), key.to_string());
    let line = || entry(0, "", "");
    let mut entries = vec![entry(ON_OFF, if on { "Turn off" } else { "Turn on" }, &on_off_key), line()];
    if on {
        entries.extend([
            entry(SAVE, "Save replay", &save_key),
            entry(RECORD, if recording { "Stop recording" } else { "Start recording" }, &record_key),
            entry(SCREENSHOT, "Take screenshot", &screenshot_key),
        ]);
        if let Some(c) = mic {
            entries.push(entry(MIC, if c.mic_muted { "Turn microphone on" } else { "Turn microphone off" }, &c.mic_key.text));
        }
        entries.push(line());
    }
    entries.extend([
        entry(SMALL, "Copy last clip for Discord", &discord_key),
        entry(FOLDER, "Open recordings folder", ""),
        entry(SETTINGS, "Settings", ""),
        entry(QUIT, "Quit", ""),
    ]);
    menu::show(&entries, None).unwrap_or_else(|| windows_menu(window, &entries))
}

/// For Windows 10, and when the user turned transparency off.
pub fn windows_menu(window: HWND, entries: &[menu::Entry]) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        for (id, text, key) in entries {
            let kind = if *id == 0 { MF_SEPARATOR } else { MF_STRING };
            let _ = AppendMenuW(menu, kind, *id, &HSTRING::from(if key.is_empty() { text.clone() } else { format!("{text}\t{key}") }));
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // Without this the menu does not close when clicking elsewhere.
        let _ = SetForegroundWindow(window);
        let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, window, None);
        let _ = DestroyMenu(menu);
        id.0 as usize
    }
}

/// Installed memory in MB.
pub fn total_memory() -> u64 {
    let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut memory) };
    memory.ullTotalPhys >> 20
}

/// Encoding 1080p at 60 FPS takes a chip next to no CPU, even in a cheap laptop, but without one it takes a lot.
fn has_no_chip() -> bool {
    encoder::available(true, false).is_ok_and(|e| e.is_empty())
}

fn unregister_hotkeys(window: HWND) {
    for id in [SAVE, RECORD, SCREENSHOT, ON_OFF, SMALL, MIC] {
        let _ = unsafe { UnregisterHotKey(Some(window), id as i32) };
    }
}

fn register_hotkeys(window: Window, on: bool, config: &Config) {
    unregister_hotkeys(window.0);
    let keys = [
        (ON_OFF, &config.on_off_key),
        (SMALL, &config.discord_key),
        (SAVE, &config.save_key),
        (RECORD, &config.record_key),
        (SCREENSHOT, &config.screenshot_key),
        (MIC, &config.mic_key),
    ];
    let count = if !on { 2 } else if config.mic { 6 } else { 5 };
    for (id, key) in keys.into_iter().take(count) {
        let modifiers = HOT_KEY_MODIFIERS(key.modifiers) | MOD_NOREPEAT;
        if unsafe { RegisterHotKey(Some(window.0), id as i32, modifiers, key.vk) }.is_err() {
            window.notify(Notice {
                title: "Hotkey not available",
                text: format!("{} is used by another app. Pick another in Settings.", key.text),
                ok: false,
                recording_ended: false,
            });
        }
    }
}

fn open_settings() {
    let config = APP.with_borrow(|a| {
        let a = a.as_ref().unwrap();
        a.config.clone()
    });
    // The settings stay open after saving, when a new window has taken the place of the one that opened them.
    let active = |active: bool| {
        let _ = unsafe { PostMessageW(Some(WINDOW.get()), WM_SETTINGS_ACTIVE, WPARAM(active as usize), LPARAM(0)) };
    };
    let done = |saved: bool| {
        let _ = unsafe { PostMessageW(Some(WINDOW.get()), WM_SETTINGS_DONE, WPARAM(saved as usize), LPARAM(0)) };
    };
    if let Err(e) = settings::open(&config::file(&app_folder()), &config, active, done) {
        log(&format!("Settings window: {}", e.message()));
        done(false);
    }
}

/// Starts another process of this app.
fn start_again(arguments: &[&str]) -> std::result::Result<(), String> {
    let app = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(app).args(arguments).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Tells about a new version at every start, and once a day while it keeps running. Never during a game.
fn look_for_news() {
    let enabled = APP.with_borrow(|a| a.as_ref().is_some_and(|a| a.config.auto_update));
    if !enabled {
        return;
    }
    let playing = game::current().is_some() || APP.with_borrow(|a| a.as_ref().is_some_and(|a| a.playing().is_some()));
    let fresh = FRESH.load(Ordering::Relaxed);
    if playing || !(fresh || update::is_due()) {
        return;
    }
    std::thread::spawn(move || {
        // The internet may still be connecting when Windows has just started.
        let tries = if fresh { 8 } else { 1 };
        let Some(found) = (0..tries).find_map(|n| {
            std::thread::sleep(std::time::Duration::from_secs(if n == 0 { 0 } else { 15 }));
            update::look().ok()
        }) else {
            return;
        };
        // One may have started meanwhile. Then it is told later.
        if found.is_some() && game::current().is_some() {
            return;
        }
        FRESH.store(false, Ordering::Relaxed);
        update::looked();
        if let Some(release) = found {
            popup::show(&release);
        }
    });
}

/// Opens the settings at the new version. For any thread.
pub fn open_update() {
    unsafe {
        if let Ok(window) = FindWindowW(w!("Crust"), None) {
            let _ = PostMessageW(Some(window), WM_COMMAND, WPARAM(UPDATE), LPARAM(0));
        }
    }
}

/// Ends this version, after a newer one took its place.
pub fn restart_updated() {
    let _ = unsafe { PostMessageW(Some(WINDOW.get()), WM_UPDATED, WPARAM(0), LPARAM(0)) };
}

/// Turns on when a game is in front, and off after it closed. Runs every few seconds.
fn watch(window: HWND) {
    let found = game::current();
    let switch = APP.with_borrow_mut(|a| {
        let Some(a) = a else { return false };
        match found {
            Some(g) if a.on => {
                a.game = Some(g);
                false
            }
            Some(g) => g.process != a.skip,
            None => a.game.take_if(|g| !g.is_running()).is_some(),
        }
    });
    if switch {
        command(window, ON_OFF);
    }
}

/// Written on every start, so it is still right after the app was moved.
fn set_autostart(on: bool, turned_on: bool) {
    let (key, name) = (w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"), w!("Crust"));
    unsafe {
        if !on {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, key, name);
        } else if let Ok(app) = std::env::current_exe() {
            let command = HSTRING::from(format!("\"{}\" {}", app.display(), if turned_on { "on" } else { "off" }));
            let bytes = (command.len() + 1) as u32 * 2;
            if RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_SZ.0, Some(command.as_ptr() as _), bytes).is_err() {
                log("Could not set Start with Windows");
            }
        }
    }
}

fn command(window: HWND, id: usize) {
    // Opening a file can deliver other messages to this window, so APP must not be borrowed then.
    match id {
        SAVE => APP.with_borrow_mut(|a| a.as_mut().unwrap().save_replay()),
        RECORD => APP.with_borrow_mut(|a| a.as_mut().unwrap().toggle_recording()),
        SCREENSHOT => APP.with_borrow(|a| a.as_ref().unwrap().take_screenshot()),
        MIC => APP.with_borrow_mut(|a| a.as_mut().unwrap().toggle_mic()),
        FOLDER => {
            let folder = APP.with_borrow(|a| a.as_ref().unwrap().config.output.clone());
            let _ = std::fs::create_dir_all(&folder);
            open(&folder);
        }
        SETTINGS => open_settings(),
        UPDATE => {
            open_settings();
            settings::show_update();
        }
        SMALL => {
            let _ = start_again(&["small"]).map_err(|e| log(&format!("Discord copy: {e}")));
        }
        ON_OFF => {
            // Turned off during a game: stay off until the next one.
            let playing = APP.with_borrow(|a| a.as_ref().filter(|a| a.on).and_then(App::playing));
            SKIP.set(playing.map_or(0, |g| g.process));
            SWITCH.set(true);
            let _ = unsafe { DestroyWindow(window) };
        }
        QUIT => unsafe {
            let _ = DestroyWindow(window);
        },
        _ => {}
    }
}

extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
    let taskbar_created = *TASKBAR_CREATED.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
    match message {
        WM_HOTKEY => command(window, wparam.0),
        WM_COMMAND => command(window, wparam.0 & 0xFFFF),
        WM_TRAY if lparam.0 as u32 == WM_LBUTTONUP => command(window, SETTINGS),
        WM_TRAY if lparam.0 as u32 == WM_RBUTTONUP => command(window, menu_command(window)),
        // Once: about 20 MB is used only while the graphics driver and encoder start, so Windows can have it back.
        // Later it would push the replay itself out of memory.
        WM_TIMER if wparam.0 == TRIM => unsafe {
            let _ = KillTimer(Some(window), TRIM);
            let _ = K32EmptyWorkingSet(GetCurrentProcess());
        },
        WM_TIMER if wparam.0 == NEWS => {
            unsafe { SetTimer(Some(window), NEWS, NEWS_AGAIN, None) };
            look_for_news();
        }
        WM_TIMER => watch(window),
        WM_NOTICE => {
            let notice = unsafe { Box::from_raw(lparam.0 as *mut Notice) };
            APP.with_borrow_mut(|a| {
                if let Some(a) = a {
                    a.show(*notice);
                }
            });
        }
        // Windows is shutting down: finish the video file first, or it would be unreadable.
        WM_ENDSESSION if wparam.0 != 0 => {
            APP.with_borrow_mut(|a| {
                if let Some(a) = a {
                    a.finish_files();
                }
            });
        }
        WM_SETTINGS_DONE if wparam.0 != 0 => {
            RESTART.set(true);
            let _ = unsafe { DestroyWindow(window) };
        }
        WM_UPDATED => {
            SKIP.set(APP.with_borrow(|a| a.as_ref().map_or(0, |a| a.skip)));
            UPDATED.set(true);
            let _ = unsafe { DestroyWindow(window) };
        }
        // Off while the user is in the settings, so the current keys can be pressed into its hotkey boxes.
        WM_SETTINGS_ACTIVE if wparam.0 != 0 => unregister_hotkeys(window),
        WM_SETTINGS_ACTIVE | WM_SETTINGS_DONE => {
            let (on, config) = APP.with_borrow(|a| a.as_ref().map(|a| (a.on, a.config.clone())).unwrap());
            register_hotkeys(Window(window), on, &config);
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        // Explorer restarted, so the tray icon has to be added again.
        m if m == taskbar_created => APP.with_borrow(|a| {
            if let Some(a) = a {
                a.tray(NIM_ADD, None);
            }
        }),
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

/// Runs until the user quits, turns it on or off, or saves new settings.
fn run(on: bool, show_settings: bool, skip: u32) -> std::result::Result<(), String> {
    let text = |e: windows::core::Error| e.message().to_string();
    unsafe {
        if on {
            MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(text)?;
        }
        let config = config::load(&config::file(&app_folder()), on && has_no_chip())?;
        game::set_lists(&config.include_games, &config.exclude_apps);
        set_autostart(config.autostart, config.autostart_on);
        audio::MUTED.store(config.mic_muted, Ordering::Relaxed);
        // On its own, because a sleeping drive takes seconds to wake up.
        let folder = config.output.clone();
        std::thread::spawn(move || small::clean_up(&folder));

        let instance: HINSTANCE = GetModuleHandleW(None).map_err(text)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            lpszClassName: w!("Crust"),
            ..Default::default()
        };
        RegisterClassW(&class);
        // Never shown. It only receives hotkeys and tray clicks.
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("Crust"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(text)?;
        let window = Window(hwnd);
        WINDOW.set(hwnd);

        let shared: Shared = Arc::new(Mutex::new(Buffer::new(config.replay_seconds, config.mic && config.mic_file)));
        let (shot_tx, shot_rx) = if on {
            let (tx, rx) = mpsc::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let tray_size = GetSystemMetrics(SM_CXSMICON);
        let app = App {
            window,
            on,
            config: config.clone(),
            shared: shared.clone(),
            shots: shot_tx,
            recording: false,
            writers: Vec::new(),
            icons: [
                load_icon(2, tray_size).map_err(text)?,
                load_icon(ICON_ON, tray_size).map_err(text)?,
                load_icon(ICON_OFF, tray_size).map_err(text)?,
            ],
            game: game::current().filter(|_| on && config.auto_on_off),
            skip,
        };
        app.tray(NIM_ADD, None);
        APP.set(Some(app));

        // Otherwise it happens when the user leaves the settings.
        if !settings::is_active() {
            register_hotkeys(window, on, &config);
        }
        if config.auto_on_off {
            SetTimer(Some(hwnd), 1, 3000, None);
        }
        if config.auto_update {
            SetTimer(Some(hwnd), NEWS, NEWS_FIRST, None);
        }
        if on {
            SetTimer(Some(hwnd), TRIM, 4000, None);
        }
        if show_settings {
            open_settings();
        }

        let stop = Arc::new(AtomicBool::new(false));
        let mut workers = Vec::new();
        if on {
            if config.drive {
                let (shared, stop, folder) = (shared.clone(), stop.clone(), config.output.clone());
                workers.push(std::thread::spawn(move || {
                    drive::run(&shared, &folder, &stop, |e| {
                        window.notify(Notice {
                            title: "Cannot keep the replay on the drive",
                            text: e.into(),
                            ok: false,
                            recording_ended: false,
                        })
                    });
                }));
            }
            workers.push(std::thread::spawn({
                let (shared, stop, config) = (shared.clone(), stop.clone(), config.clone());
                let shot_rx = shot_rx.unwrap();
                move || {
                    start_com();
                    video::run(&shared, &config, &stop, shot_rx, |e| {
                        window.notify(Notice {
                            title: "Screen capture problem",
                            text: e.into(),
                            ok: false,
                            recording_ended: false,
                        })
                    });
                }
            }));
            workers.push(std::thread::spawn({
                let stop = stop.clone();
                move || {
                    start_com();
                    audio::run(&shared, &config, &stop, |e| {
                        window.notify(Notice {
                            title: "Microphone problem",
                            text: e.into(),
                            ok: false,
                            recording_ended: false,
                        })
                    });
                }
            }));
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        if let Some(mut app) = APP.take() {
            app.tray(NIM_DELETE, None);
            app.finish_files();
        }
        stop.store(true, Ordering::Relaxed);
        for w in workers {
            let _ = w.join();
        }
        if on {
            let _ = MFShutdown();
        }
    }
    Ok(())
}

fn start() -> std::result::Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().is_some_and(|a| a == "small") {
        let config = config::load(&config::file(&app_folder()), false)?;
        small::run(&config.output, config.own_volume, arguments.get(1).map(Into::into));
        return Ok(());
    }
    let on = arguments.first().is_none_or(|a| a != "off");
    let skip = arguments.get(1).and_then(|a| a.parse().ok()).unwrap_or(0);
    let single = unsafe {
        let single = CreateMutexW(None, false, w!("cRustSingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Opened again: the running one shows its settings.
            if let Ok(running) = FindWindowW(w!("Crust"), None) {
                let mut process = 0;
                GetWindowThreadProcessId(running, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                if PostMessageW(Some(running), WM_COMMAND, WPARAM(SETTINGS), LPARAM(0)).is_ok() {
                    return Ok(());
                }
            }
            return Err("Crust is already running. Right-click its icon near the clock to turn it on or off.".into());
        }
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        }
        // The folder picker only works on this kind of thread.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        single
    };
    trim_log(&report::log_file());
    log(&format!("Crust {} is {}", env!("CARGO_PKG_VERSION"), if on { "on" } else { "off" }));
    // Opened by the user, not turned on or off by the process before this one, which tells it by itself.
    let updated = arguments.get(2).is_some_and(|a| a == "updated");
    let mut opened = arguments.is_empty() || updated;
    // Windows starts it with only "on" or "off". Turning it on or off gives two arguments.
    FRESH.store(arguments.len() < 2, Ordering::Relaxed);
    if updated {
        toast::show("Crust is updated", if on { Look::On } else { Look::Off }, None);
        std::thread::spawn(update::clean_up);
    } else if opened {
        toast::show("Crust is on", Look::On, None);
    }
    loop {
        run(on, std::mem::take(&mut opened), skip)?;
        let updated = UPDATED.take();
        if SWITCH.take() || updated {
            // A new process, because the video and graphics code stays in memory until this one ends.
            if let Ok(single) = single {
                let _ = unsafe { CloseHandle(single) };
            }
            if updated {
                let arguments = [if on { "on" } else { "off" }, &SKIP.get().to_string(), "updated"];
                return start_again(&arguments).or_else(|e| {
                    log(&format!("Update: {e}"));
                    update::undo();
                    start_again(&arguments[..2])
                });
            }
            start_again(&[if on { "off" } else { "on" }, &SKIP.get().to_string()])?;
            let toast = if on { toast::show("Crust is off", Look::Off, None) } else { toast::show("Crust is on", Look::On, None) };
            let volume = config::load(&config::file(&app_folder()), false).map_or(100, |c| c.own_volume);
            sound::play(if on { sound::OFF } else { sound::ON }, volume);
            let _ = toast.join();
            return Ok(());
        }
        if !RESTART.take() {
            return Ok(());
        }
    }
}

fn main() {
    if let Err(e) = start() {
        log(&e);
        let text = HSTRING::from(e);
        unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("Crust"), MB_ICONERROR) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_log_keeps_its_newest_lines() {
        let file = std::env::temp_dir().join(format!("crust-log-{}.txt", std::process::id()));
        std::fs::write(&file, "short\n").unwrap();
        trim_log(&file);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "short\n");
        std::fs::write(&file, (0..20_000).map(|n| format!("line {n}\n")).collect::<String>()).unwrap();
        trim_log(&file);
        let left = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(left.len() <= 64 * 1024 && left.starts_with("line ") && left.ends_with("line 19999\n"));
    }
}
