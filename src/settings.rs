//! The settings window: groups on the left, their names and values on the right, drawn by the app itself. It exists only while open.

use crate::audio::MUTED;
use crate::config::{self, Config, Hotkey};
use crate::others::{self, Others};
use crate::update::{self, Release};
use std::cell::{Cell, RefCell};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::{
    DashCapFlat, FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateBitmapFromHBITMAP, GdipCreateTexture, GdipDisposeImage, GdipScaleTextureTransform, GdipTranslateTextureTransform, GpPath, MatrixOrderPrepend, WrapModeClamp, GdipCreateFromHDC, GdipCreateLineBrush, GdipCreatePath, GdipCreatePen1,
    GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDrawBezier, GdipDrawEllipse, GdipDrawLine, GdipDrawPolygon,
    GdipDrawPath, GdipFillEllipse, GdipFillPath, GdipFillPolygon, GdipSetInterpolationMode, GdipSetPenLineCap197819, GdipSetPenLineJoin, GdipSetSmoothingMode, GdiplusShutdown, GdiplusStartup,
    GdiplusStartupInput, GpGraphics, InterpolationModeHighQualityBicubic, LineCapRound, LineJoinRound, PointF, SmoothingModeAntiAlias, UnitPixel,
    WrapModeTileFlipXY,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

// The windows crate has it under the common controls, which nothing else here needs.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The new version is downloaded.
const WM_FETCHED: u32 = WM_APP;
/// The timer that looks whether other recorders closed.
const CLOSED: usize = 2;

// Colours as 0xRRGGBB.
const BACK: u32 = 0x111113;
const SIDE: u32 = 0x0C0C0E;
/// Behind the rows that belong together.
const GROUP: u32 = 0x18181B;
const LINE: u32 = 0x25252A;
const SELECTED: u32 = 0x1F1F23;
const TEXT: u32 = 0xE8E8EA;
const WHITE: u32 = 0xFFFFFF;
const DIM: u32 = 0x9C9CA2;
const TRACK: u32 = 0x3A3A3F;
/// The middle of the orange in the app's icon.
const ACCENT: u32 = 0xF0702C;
/// What is filled with the accent goes softly from the first to the second.
const SOFT: (u32, u32) = (0xF78B3C, 0xE8501F);
/// A filled button under the mouse.
const BRIGHT: (u32, u32) = (0xFFA25C, 0xF26A3A);
const ERROR: u32 = 0xFF7070;

// Positions are for a 96 DPI screen and scaled when used.
/// The size the controls are placed for. They move when the window is another size.
const WIDTH: i32 = 620;
const HEIGHT: i32 = 608;
/// The smallest size where everything still fits.
const MIN: (i32, i32) = (580, 608);
const HEADER_HEIGHT: i32 = 56;
const SIDE_WIDTH: i32 = 168;
const LEFT: i32 = 192;
/// Free space at the right side.
const MARGIN: i32 = 20;
/// Free space between the edge of a group and its rows.
const INSET: i32 = 14;

/// Rows that belong together: their title, and where the first one starts and each one ends.
type Group = (&'static str, &'static [i32]);
/// Every page: its name and its groups.
const PAGES: [(&str, &[Group]); 7] = [
    ("Recording", &[("Replay", &[84, 146]), ("Video", &[180, 258, 298, 338, 378, 418, 458, 498, 538])]),
    ("Clips", &[]),
    ("Screenshots", &[]),
    ("Sound", &[("PC", &[84, 124, 186]), ("Microphone", &[220, 260, 300, 362, 402]), ("Crust", &[436, 498])]),
    ("Hotkeys", &[("Clips", &[84, 124, 164, 204, 244, 284]), ("Crust", &[318, 358])]),
    ("App", &[("Start", &[84, 124, 164]), ("Files", &[198, 238, 278, 318]), ("Performance", &[352, 392]), ("Update", &[426, 466, 506])]),
    ("Help", &[("Found a problem?", &[84, 124, 164]), ("Support", &[198, 238])]),
];
const RECORDING: usize = 0;
const CLIPS: usize = 1;
const SCREENSHOTS: usize = 2;
const SOUND: usize = 3;
const HOTKEYS: usize = 4;
const APP: usize = 5;
const HELP: usize = 6;
/// Controls with this are on every page.
const ALL: usize = 7;
/// The narrowest a clip's card gets, the space between two and the room under the picture.
const CARD: i32 = 170;
const GAP: i32 = 14;
const CAPTION: i32 = 48;
/// Where the first row of clips starts.
const CLIPS_TOP: i32 = 84;
/// The size clips' pictures are made in.
const PICTURE: (i32, i32) = (288, 162);
/// How close to the edge the mouse resizes the window.
const EDGE: i32 = 6;
const CLEARS: &str = "clears the replay so far and ends a recording. Its file is kept.";

// Fonts, in the order they are created.
const TITLE: usize = 0;
const PLAIN: usize = 1;
const SMALL: usize = 2;
const HEADING: usize = 3;
const ICON: usize = 4;

const BITRATES: std::ops::RangeInclusive<u32> = 1..=150;
const QUALITIES: [(u32, &str); 5] =
    [(5, "Very low"), (10, "Low"), (20, "Medium"), (28, "High"), (50, "Very high")];
/// None matches the captured monitor's refresh rate.
const RATES: [Option<u32>; 7] = [None, Some(30), Some(45), Some(50), Some(60), Some(120), Some(144)];
/// None is the game's own size.
const SIZES: [Option<(u32, u32)>; 5] =
    [None, Some((1280, 720)), Some((1920, 1080)), Some((2560, 1440)), Some((3840, 2160))];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    /// Opens a group.
    Page(usize),
    Minimize,
    /// Fills the screen, or goes back to the size before.
    Maximize,
    Close,
    Stretch,
    Hevc,
    Mouse,
    Length,
    Quality,
    Monitor,
    Resolution,
    Rate,
    Bitrate,
    PcSound,
    PcVolume,
    Mic,
    MicDevice,
    MicVolume,
    MicFile,
    OwnVolume,
    SaveKey,
    RecordKey,
    OnOffKey,
    DiscordKey,
    ScreenshotKey,
    MicKey,
    Startup,
    Auto,
    Browse,
    DesktopFolder,
    Storage,
    /// Closes other recorders.
    Recorders,
    /// Checks GitHub for updates automatically.
    AutoUpdate,
    /// Looks for a new version, then installs it.
    Update,
    /// Opens the page to report a bug.
    Report,
    /// Shows the log in its folder.
    Log,
    /// Opens the page for donations.
    Donate,
    /// Plays a clip of the list.
    Play(usize),
    /// Copies it for Discord.
    ForDiscord(usize),
    /// Asks first, then moves it to the Recycle Bin.
    Delete(usize),
    /// Moves only the Discord copy of a clip there.
    DeleteCopy(usize),
    ClipFilter,
    Folder,
    Save,
    Cancel,
}

use Item::*;

/// Every control, its page and its clickable area (left, top, right, bottom), in Tab order.
const ITEMS: [(Item, usize, [i32; 4]); 47] = [
    (Page(RECORDING), ALL, [10, 64, 158, 100]),
    (Page(CLIPS), ALL, [10, 102, 158, 138]),
    (Page(SCREENSHOTS), ALL, [10, 140, 158, 176]),
    (Page(SOUND), ALL, [10, 178, 158, 214]),
    (Page(HOTKEYS), ALL, [10, 216, 158, 252]),
    (Page(APP), ALL, [10, 254, 158, 290]),
    (Page(HELP), ALL, [10, 292, 158, 328]),
    (Length, RECORDING, [206, 118, 586, 142]),
    (Bitrate, RECORDING, [206, 232, 586, 256]),
    (Quality, RECORDING, [426, 264, 586, 292]),
    (Monitor, RECORDING, [316, 304, 586, 332]),
    (Resolution, RECORDING, [426, 344, 586, 372]),
    (Rate, RECORDING, [426, 384, 586, 412]),
    (Stretch, RECORDING, [550, 424, 586, 452]),
    (Hevc, RECORDING, [550, 464, 586, 492]),
    (Mouse, RECORDING, [550, 504, 586, 532]),
    (PcSound, SOUND, [426, 90, 586, 118]),
    (PcVolume, SOUND, [206, 158, 586, 182]),
    (Mic, SOUND, [550, 226, 586, 254]),
    (MicDevice, SOUND, [316, 266, 586, 294]),
    (MicVolume, SOUND, [206, 334, 586, 358]),
    (MicFile, SOUND, [550, 368, 586, 396]),
    (OwnVolume, SOUND, [206, 470, 586, 494]),
    (RecordKey, HOTKEYS, [446, 90, 586, 118]),
    (SaveKey, HOTKEYS, [446, 130, 586, 158]),
    (MicKey, HOTKEYS, [446, 170, 586, 198]),
    (DiscordKey, HOTKEYS, [446, 210, 586, 238]),
    (ScreenshotKey, HOTKEYS, [446, 250, 586, 278]),
    (OnOffKey, HOTKEYS, [446, 324, 586, 352]),
    (Startup, APP, [426, 90, 586, 118]),
    (Auto, APP, [550, 130, 586, 158]),
    (Browse, APP, [316, 204, 586, 232]),
    (DesktopFolder, APP, [550, 244, 586, 272]),
    (Storage, APP, [426, 284, 586, 312]),
    (Recorders, APP, [446, 358, 586, 386]),
    (AutoUpdate, APP, [550, 432, 586, 460]),
    (Update, APP, [446, 472, 586, 500]),
    (Report, HELP, [446, 90, 586, 118]),
    (Log, HELP, [446, 130, 586, 158]),
    (Donate, HELP, [446, 204, 586, 232]),
    (ClipFilter, CLIPS, [248, 14, 390, 42]),
    (Folder, CLIPS, [398, 14, 488, 42]),
    (Save, ALL, [508, 556, 600, 588]),
    (Cancel, ALL, [420, 556, 500, 588]),
    (Minimize, ALL, [500, 10, 536, 46]),
    (Maximize, ALL, [536, 10, 572, 46]),
    (Close, ALL, [572, 10, 608, 46]),
];

/// What a setting does, shown when the mouse rests on its name.
fn about(item: Item) -> Option<&'static str> {
    Some(match item {
        Length => "How much of your game is saved when you press the save key. Longer takes more room.",
        Bitrate => "Higher looks sharper, but makes bigger files and takes more room.",
        Quality => "Quick choices for the bit rate above.",
        Monitor => "What to record. Main monitor is chosen in Windows, Active game follows your game's monitor, Game window captures only the game window.",
        Resolution => "The size of the video. In-game keeps the size your game runs at.",
        Rate => "How smooth the video is, in pictures a second. Match Hz syncs to your monitor's refresh rate.",
        Stretch => "Stretches the picture over the whole video, so there are no black bars.",
        Hevc => "Files are about a third smaller. Some players and editors can't open them.",
        Mouse => "Shows the mouse in your clips. Turn it off if the mouse disappears in an old game.",
        PcVolume => "How loud the game and other apps are in your clips. What you hear stays the same.",
        DesktopFolder => "Puts clips made without a game in a folder named Desktop, instead of loose between your game folders.",
        PcSound => "Game + Discord keeps your game and Discord voice while leaving out music and browsers. Game only records just the game. Off records only your microphone.",
        Mic => "Adds your voice to your clips.",
        MicDevice => "The microphone that is recorded.",
        MicVolume => "How loud your voice is in your clips.",
        MicFile => "Also saves your voice and the game as two sound files next to the clip, for editing.",
        OwnVolume => "How loud Crust's own sounds are, like the one for a saved replay. They play when you let go.",
        RecordKey => "Records everything from the first press until you press it again.",
        SaveKey => "Saves what just happened, as far back as the replay length.",
        DiscordKey => "Makes a copy under 20 MB of your newest clip. Paste it in Discord with Ctrl+V.",
        ScreenshotKey => "Saves a PNG screenshot of what Crust is currently capturing.",
        MicKey => "Leaves your voice out of your clips until you press it again. Works while Record microphone is on, on the Sound page.",
        OnOffKey => "Turns Crust itself on or off. It only keeps a replay while it is on.",
        Browse => "The folder for your clips. Click it to pick another one.",
        Storage => "RAM is best for most PCs. Drive needs less RAM, but writes to your drive all the time.",
        Startup => "Opens Crust with Windows. Turned on keeps a replay right away. Turned off waits until you or a game turns it on.",
        Report => "Opens a page on GitHub where you can write what happened, and shows the log so you can add it. Needs a free account.",
        Log => "What Crust did and what went wrong, with the time. Good to add when you report a bug.",
        Donate => "Opens our Ko-fi page in your browser. Crust is free and stays free, so only if you want to.",
        Recorders => "Quits Medal, OBS and Overwolf (Outplayed), because two recorders at once cost more FPS. Finish your recordings in them first.",
        AutoUpdate => "Looks for new versions on GitHub at startup and once a day. Never checks while a game is running.",
        Auto => "Turns Crust on when a game opens, and off when it closes.",
        _ => return None,
    })
}

/// Where everything is in a window of this size.
#[derive(Clone, Copy)]
struct Layout {
    width: i32,
    height: i32,
    /// How far the clips are scrolled down.
    scroll: i32,
    /// Whether there is something to show under the settings: Save and Cancel, or an error.
    footer: bool,
}

impl Layout {
    fn right(self) -> i32 {
        self.width - MARGIN
    }

    /// The end of the space for clips.
    fn bottom(self) -> i32 {
        if self.footer { self.height - 60 } else { self.height }
    }

    fn area(self, item: Item) -> [i32; 4] {
        let (dx, dy) = (self.width - WIDTH, self.height - HEIGHT);
        if let Play(n) | ForDiscord(n) | Delete(n) | DeleteCopy(n) = item {
            let [l, t, r, b] = self.card(n);
            let icons = b - CAPTION + 9;
            return match item {
                Delete(_) => [r - 26, icons, r, icons + 28],
                ForDiscord(_) => [r - 54, icons, r - 28, icons + 28],
                DeleteCopy(_) => [r - 82, icons, r - 56, icons + 28],
                _ => [l, t, r, b],
            };
        }
        let [l, t, r, b] = ITEMS.iter().find(|(i, ..)| *i == item).unwrap().2;
        match item {
            Page(_) => [l, t, r, b],
            Save | Cancel => [l + dx, t + dy, r + dx, b + dy],
            // These get wider.
            Length | Bitrate | Monitor | MicDevice | MicVolume | PcVolume | OwnVolume | Browse => [l, t, r + dx, b],
            _ => [l + dx, t, r + dx, b],
        }
    }

    /// Where the name of a setting is. Sliders have it above them.
    fn name_area(self, item: Item) -> [i32; 4] {
        let [l, t, r, b] = self.area(item);
        match item {
            // There is a note in between.
            Bitrate => [l, t - 42, r - 80, t - 22],
            Length | MicVolume | PcVolume | OwnVolume => [l, t - 24, r - 80, t - 4],
            _ => [LEFT + INSET, t, l - 4, b],
        }
    }

    fn columns(self) -> i32 {
        ((self.right() - LEFT + GAP) / (CARD + GAP)).max(1)
    }

    fn card_size(self) -> (i32, i32) {
        let width = (self.right() - LEFT + GAP) / self.columns() - GAP;
        (width, width * 9 / 16 + CAPTION)
    }

    /// A clip with its name under it.
    fn card(self, n: usize) -> [i32; 4] {
        let (width, height) = self.card_size();
        let (column, row) = (n as i32 % self.columns(), n as i32 / self.columns());
        let (l, t) = (LEFT + column * (width + GAP), CLIPS_TOP + row * (height + GAP) - self.scroll);
        [l, t, l + width, t + height]
    }

    fn max_scroll(self, clips: usize) -> i32 {
        let rows = (clips as i32 + self.columns() - 1) / self.columns();
        (CLIPS_TOP + rows * (self.card_size().1 + GAP) - self.bottom()).max(0)
    }

    /// Where the middle of a slider's knob can be: left and right end.
    fn track(self, item: Item) -> (i32, i32) {
        let [l, _, r, _] = self.area(item);
        (l + 7, r - 7)
    }
}

/// The settings being edited.
#[derive(Clone, PartialEq, Debug)]
struct Draft {
    config: Config,
    /// Ids and names, looked up when the page is opened.
    microphones: Vec<(String, String)>,
    monitors: Vec<(String, String)>,
}

impl Draft {
    fn new(config: &Config) -> Self {
        Draft { config: config.clone(), microphones: Vec::new(), monitors: Vec::new() }
    }

    /// What a list has to choose from, as ids and names, and the id it is now. The one chosen in Windows has no id.
    fn choices(&self, item: Item) -> (Vec<(String, String)>, String) {
        let c = &self.config;
        match item {
            Rate => {
                let all = RATES
                    .into_iter()
                    .map(|r| match r {
                        None => ("auto".into(), "Match Hz".into()),
                        Some(n) => (n.to_string(), format!("{n} FPS")),
                    })
                    .collect();
                let current = c.fps.map_or_else(|| "auto".into(), |n| n.to_string());
                (all, current)
            }
            Monitor => {
                let mut all = vec![
                    (String::new(), "Main monitor".into()),
                    ("auto".into(), "Active game".into()),
                    ("game".into(), "Game window".into()),
                ];
                all.extend(self.monitors.iter().cloned());
                (all, c.monitor.clone())
            }
            _ => {
                let mut all = vec![(String::new(), "Windows default".into())];
                all.extend(self.microphones.iter().cloned());
                (all, c.mic_device.clone())
            }
        }
    }

    fn choose(&mut self, item: Item, id: &str) {
        match item {
            Rate => {
                self.config.fps = if id.eq_ignore_ascii_case("auto") { None } else { id.parse().ok().or(self.config.fps) };
            }
            Monitor => self.config.monitor = id.into(),
            _ => self.config.mic_device = id.into(),
        }
    }

    /// Moves a value one step, for the arrow buttons and arrow keys.
    fn step(&mut self, item: Item, up: bool) {
        let c = &mut self.config;
        let nudge = |value: u32, by: u32| if up { value + by } else { value.saturating_sub(by) };
        match item {
            Length => {
                c.replay_seconds = nudge(c.replay_seconds, 5).clamp(*config::SECONDS.start(), *config::SECONDS.end())
            }
            Bitrate => c.bitrate_mbps = nudge(c.bitrate_mbps, 1).clamp(*BITRATES.start(), *BITRATES.end()),
            Quality => c.bitrate_mbps = next(&QUALITIES.map(|q| q.0), c.bitrate_mbps, up),
            Rate => c.fps = next(&RATES, c.fps, up),
            Resolution => c.video_size = next(&SIZES, c.video_size, up),
            // The game's own size has nothing to stretch.
            Stretch if c.video_size.is_some() => c.stretch = !c.stretch,
            Hevc => c.hevc = !c.hevc,
            Mouse => c.mouse = !c.mouse,
            DesktopFolder => c.desktop_folder = !c.desktop_folder,
            Storage => c.drive = up,
            PcSound => {
                let at = next(&[0, 1, 2, 3], pc_sound(c), up);
                (c.pc_sound, c.game_only, c.discord_sound) = (at < 3, at == 1 || at == 2, at == 1);
            }
            Mic => c.mic = !c.mic,
            MicFile if c.mic => c.mic_file = !c.mic_file,
            OwnVolume => {
                c.own_volume = nudge(c.own_volume, 5).clamp(*config::OWN_VOLUMES.start(), *config::OWN_VOLUMES.end())
            }
            Startup => {
                let at = next(&[0, 1, 2], startup(c), up);
                (c.autostart, c.autostart_on) = (at > 0, at == 2);
            }
            PcVolume if c.pc_sound => {
                c.pc_volume = nudge(c.pc_volume, 5).clamp(*config::PC_VOLUMES.start(), *config::PC_VOLUMES.end())
            }
            Auto => c.auto_on_off = !c.auto_on_off,
            AutoUpdate => c.auto_update = !c.auto_update,
            MicDevice if c.mic => c.mic_device = next_device(&self.microphones, &c.mic_device, up),
            Monitor => {
                let mut all = vec![("auto".into(), "Active game".into()), ("game".into(), "Game window".into())];
                all.extend(self.monitors.iter().cloned());
                c.monitor = next_device(&all, &c.monitor, up);
            }
            MicVolume if c.mic => {
                c.mic_volume = nudge(c.mic_volume, 5).clamp(*config::MIC_VOLUMES.start(), *config::MIC_VOLUMES.end())
            }
            _ => {}
        }
    }

    /// Sets a slider from a mouse position.
    fn slide(&mut self, item: Item, x: i32, (left, right): (i32, i32)) {
        let part = ((x - left) as f32 / (right - left) as f32).clamp(0.0, 1.0);
        let value = |r: std::ops::RangeInclusive<u32>| (*r.start() as f32 + part * (r.end() - r.start()) as f32).round() as u32;
        match item {
            Length => self.config.replay_seconds = value(config::SECONDS).next_multiple_of(5).min(*config::SECONDS.end()),
            Bitrate => self.config.bitrate_mbps = value(BITRATES),
            MicVolume if self.config.mic => self.config.mic_volume = value(config::MIC_VOLUMES) / 5 * 5,
            PcVolume if self.config.pc_sound => self.config.pc_volume = value(config::PC_VOLUMES) / 5 * 5,
            OwnVolume => self.config.own_volume = value(config::OWN_VOLUMES) / 5 * 5,
            _ => {}
        }
    }

    /// Where the slider knob is, from 0 to 1.
    fn part(&self, item: Item) -> f32 {
        let (value, range) = match item {
            Length => (self.config.replay_seconds, config::SECONDS),
            MicVolume => (self.config.mic_volume, config::MIC_VOLUMES),
            PcVolume => (self.config.pc_volume, config::PC_VOLUMES),
            OwnVolume => (self.config.own_volume, config::OWN_VOLUMES),
            _ => (self.config.bitrate_mbps, BITRATES),
        };
        (value - range.start()) as f32 / (range.end() - range.start()) as f32
    }

    fn label(&self, item: Item) -> String {
        let c = &self.config;
        match item {
            Length => format!("{}:{:02}", c.replay_seconds / 60, c.replay_seconds % 60),
            Bitrate => format!("{} Mbps", c.bitrate_mbps),
            MicDevice if c.mic_device.is_empty() => "Windows default".into(),
            MicDevice => device_name(&self.microphones, &c.mic_device),
            Monitor if c.monitor.is_empty() => "Main monitor".into(),
            Monitor if c.monitor.eq_ignore_ascii_case("auto") => "Active game".into(),
            Monitor if c.monitor.eq_ignore_ascii_case("game") => "Game window".into(),
            Monitor => device_name(&self.monitors, &c.monitor),
            MicVolume => format!("{}%", c.mic_volume),
            PcVolume => format!("{}%", c.pc_volume),
            Startup => ["No", "Turned off", "Turned on"][startup(c)].into(),
            OwnVolume if c.own_volume == 0 => "Off".into(),
            OwnVolume => format!("{}%", c.own_volume),
            Quality => {
                QUALITIES.iter().find(|q| q.0 == c.bitrate_mbps).map_or("Custom", |q| q.1).into()
            }
            Rate => c.fps.map_or_else(|| "Match Hz".into(), |n| format!("{n} FPS")),
            PcSound => ["Everything", "Game + Discord", "Game only", "Off"][pc_sound(c)].into(),
            Storage => if c.drive { "Drive" } else { "RAM" }.into(),
            Resolution => size_name(c.video_size),
            SaveKey => c.save_key.text.clone(),
            RecordKey => c.record_key.text.clone(),
            OnOffKey => c.on_off_key.text.clone(),
            DiscordKey => c.discord_key.text.clone(),
            ScreenshotKey => c.screenshot_key.text.clone(),
            MicKey => c.mic_key.text.clone(),
            _ => String::new(),
        }
    }
}

/// The id of the next device in the list. The first choice, without an id, is the one chosen in Windows.
fn next_device(list: &[(String, String)], current: &str, up: bool) -> String {
    let at = list.iter().position(|d| d.0 == current).map_or(0, |n| n + 1);
    let at = if up { (at + 1).min(list.len()) } else { at.saturating_sub(1) };
    if at == 0 { String::new() } else { list[at - 1].0.clone() }
}

fn device_name(list: &[(String, String)], id: &str) -> String {
    list.iter().find(|d| d.0 == id).map_or("Not plugged in", |d| &d.1).into()
}

/// Which of the choices for the sound of the PC is set.
fn pc_sound(c: &Config) -> usize {
    if !c.pc_sound {
        3
    } else if !c.game_only {
        0
    } else if c.discord_sound {
        1
    } else {
        2
    }
}

/// No, turned off or turned on.
fn startup(c: &Config) -> usize {
    if !c.autostart { 0 } else { 1 + c.autostart_on as usize }
}

/// Splits "VALORANT 2026-12-28 08-36-38" into the game and a friendly time. None for a renamed clip.
fn name_and_time(name: &str, today: (i32, i32, i32)) -> Option<(&str, String)> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut parts = name.rsplitn(3, ' ');
    let (time, date, game) = (parts.next()?, parts.next()?, parts.next()?);
    let numbers = |s: &str| s.split('-').map(|n| n.parse::<i32>().ok()).collect::<Option<Vec<_>>>();
    let [year, month, day] = numbers(date)?[..] else { return None };
    let [hour, minute, _] = numbers(time)?[..] else { return None };
    let name = MONTHS.get(usize::try_from(month - 1).ok()?)?;
    let day = match days(today) - days((year, month, day)) {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ if year == today.0 => format!("{name} {day}"),
        _ => format!("{name} {day}, {year}"),
    };
    Some((game, format!("{day}  {hour:02}:{minute:02}")))
}

/// Counts days, so two dates can be compared.
fn days((year, month, day): (i32, i32, i32)) -> i32 {
    // Years start in March here, so a leap day is the last one.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day
}

fn size_name(size: Option<(u32, u32)>) -> String {
    match size {
        None => "In-game".into(),
        Some((3840, 2160)) => "4K".into(),
        size @ Some((_, h)) if SIZES.contains(&size) => format!("{h}p"),
        Some((w, h)) => format!("{w} x {h}"),
    }
}

/// The nearest listed value above or below. Stays put at the ends.
fn next<T: PartialOrd + Copy>(list: &[T], current: T, up: bool) -> T {
    let found = if up { list.iter().find(|v| **v > current) } else { list.iter().rev().find(|v| **v < current) };
    found.copied().unwrap_or(current)
}

/// A picture of a clip, freed when it is no longer near the visible ones.
struct Picture(HBITMAP);

// A bitmap can be used from any thread, one at a time.
unsafe impl Send for Picture {}

impl Drop for Picture {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

/// Clips with their pictures. None is one that is still being made.
type Pictures = Arc<Mutex<Vec<(PathBuf, Option<Picture>)>>>;

/// Windows makes the picture, the same one as in its folders.
fn picture(clip: &Path, dpi: i32) -> Result<Picture> {
    let size = SIZE { cx: PICTURE.0 * dpi / 96, cy: PICTURE.1 * dpi / 96 };
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(clip), None)?;
        item.GetImage(size, SIIGBF_THUMBNAILONLY).map(Picture)
    }
}

/// How far the user is with getting a new version.
#[derive(Clone, PartialEq)]
enum News {
    Unknown,
    Looking,
    Newest,
    Ready(Release),
    Fetching,
}

/// Whether a pixel of a box is not cut off by its round corners.
fn inside(area: &RECT, radius: i32, x: i32, y: i32) -> bool {
    // How far it is from the straight parts of the edges.
    let dx = (area.left + radius - x).max(x + 1 - area.right + radius).max(0);
    let dy = (area.top + radius - y).max(y + 1 - area.bottom + radius).max(0);
    dx * dx + dy * dy <= radius * radius
}

fn make_fonts(dpi: i32) -> [HFONT; 5] {
    [(16, 600, "Segoe UI"), (14, 400, "Segoe UI"), (12, 400, "Segoe UI"), (18, 600, "Segoe UI"), (16, 400, "Segoe MDL2 Assets")].map(|(size, weight, face)| {
        let mut f = LOGFONTW { lfHeight: -size * dpi / 96, lfWeight: weight, ..Default::default() };
        // ClearType gives thin icons coloured edges.
        f.lfQuality = if face == "Segoe UI" { CLEARTYPE_QUALITY } else { ANTIALIASED_QUALITY };
        for (to, from) in f.lfFaceName.iter_mut().zip(face.encode_utf16()) {
            *to = from;
        }
        unsafe { CreateFontIndirectW(&f) }
    })
}

/// How far closing other recorders is.
#[derive(Clone, Copy, PartialEq, Default)]
enum Closing {
    #[default]
    No,
    Asked,
    /// Those that only hid were ended.
    Ended,
    /// OBS is still open. It stays open to ask about a recording or stream.
    ObsStays,
    /// OBS was ended too.
    ObsEnded,
}

/// Formats a file size in bytes as a compact human-readable label.
fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{} MB", (bytes + MB / 2) / MB)
    } else if bytes >= KB {
        format!("{} KB", (bytes + KB / 2) / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Extracts the game folder name for a file under `root`, or None if it sits in `root` directly.
fn clip_game(root: &Path, clip: &Path) -> Option<String> {
    let rel = clip.strip_prefix(root).ok()?;
    let mut parts = rel.components();
    let first = parts.next()?;
    parts.next()?;
    Some(first.as_os_str().to_string_lossy().into_owned())
}

struct Form {
    window: HWND,
    dpi: Cell<i32>,
    /// The size in pixels.
    size: Cell<(i32, i32)>,
    scroll: Cell<i32>,
    /// What the mouse is on.
    hover: Cell<Option<Item>>,
    /// The setting whose name the mouse is on, and whether it has been there long enough to explain it.
    resting: Cell<(Option<Item>, bool)>,
    gdi_plus: usize,
    /// The blur behind the window shows through its background.
    glass: bool,
    fonts: RefCell<[HFONT; 5]>,
    /// The group that is open.
    page: Cell<usize>,
    file: PathBuf,
    /// What is saved now.
    original: RefCell<Config>,
    draft: RefCell<Draft>,
    /// Shown in red at the bottom.
    error: RefCell<String>,
    focus: Cell<Option<Item>>,
    /// The focus outline shows only for people using the keyboard.
    keyboard: Cell<bool>,
    dragging: Cell<Option<Item>>,
    /// The hotkey box waiting for a key press.
    listening: Cell<Option<Item>>,
    /// All clips or screenshots found on disk, before applying the game filter.
    all_clips: RefCell<Vec<PathBuf>>,
    /// Sorted unique game folder names found in `all_clips`.
    games: RefCell<Vec<String>>,
    /// Active game filter (empty means all games).
    game_filter: RefCell<String>,
    /// The newest clips or screenshots currently shown, after filtering.
    clips: RefCell<Vec<PathBuf>>,
    /// Cached formatted file size for each entry in `clips`.
    clip_sizes: RefCell<Vec<String>>,
    pictures: Pictures,
    /// The clip whose delete button was clicked once.
    deleting: Cell<Option<usize>>,
    /// Which clips have a Discord copy.
    copies: RefCell<Vec<bool>>,
    others: RefCell<Others>,
    closing: Cell<Closing>,
    /// Changed by the thread that downloads, with what went wrong.
    news: Arc<Mutex<(News, String)>>,
    on_active: Box<dyn Fn(bool)>,
    on_done: Box<dyn Fn(bool)>,
}

thread_local! {
    // Shared out as Rc, because the folder picker delivers more messages to this window while open.
    static FORM: RefCell<Option<Rc<Form>>> = const { RefCell::new(None) };
}

fn form() -> Option<Rc<Form>> {
    FORM.with_borrow(|f| f.clone())
}

/// Shows the window. `on_active` tells whether the user is in it, and `on_done` is called with
/// true when new settings were saved, and with false when the window closed.
pub fn open(
    file: &Path,
    config: &Config,
    on_active: impl Fn(bool) + 'static,
    on_done: impl Fn(bool) + 'static,
) -> Result<()> {
    if let Some(f) = form() {
        unsafe {
            if IsIconic(f.window).as_bool() {
                let _ = ShowWindow(f.window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(f.window);
        }
        return Ok(());
    }
    unsafe {
        // Shrinks to fit between the taskbar and the top of a small laptop screen.
        let mut desk = RECT::default();
        let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut desk as *mut _ as _), flags)?;
        let dpi = (GetDpiForSystem() as i32)
            .min((desk.bottom - desk.top) * 96 / HEIGHT)
            .min((desk.right - desk.left) * 96 / WIDTH);
        // From the file, because the size may have changed since the app read it.
        let size = config::load(file, false).map_or((WIDTH as u32, HEIGHT as u32), |c| c.window_size);
        let width = (size.0.min(9999) as i32 * dpi / 96).clamp(MIN.0 * dpi / 96, desk.right - desk.left);
        let height = (size.1.min(9999) as i32 * dpi / 96).clamp(MIN.1 * dpi / 96, desk.bottom - desk.top);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        // Fails harmlessly when it is already registered.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), windows::core::PCWSTR(1 as _))?,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("CrustSettings"),
            ..Default::default()
        });
        let window = CreateWindowExW(
            WS_EX_APPWINDOW,
            w!("CrustSettings"),
            w!("Crust settings"),
            // Windows only resizes a window with a thick frame. WM_NCCALCSIZE hides the frame.
            WS_POPUP | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX,
            (desk.left + desk.right - width) / 2,
            (desk.top + desk.bottom - height) / 2,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?;
        let window_dpi = GetDpiForWindow(window) as i32;
        let dpi = if window_dpi > 0 {
            window_dpi
                .min((desk.bottom - desk.top) * 96 / HEIGHT)
                .min((desk.right - desk.left) * 96 / WIDTH)
        } else {
            dpi
        };
        let glass = crate::glass::enable(window);

        let mut gdi_plus = 0;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        GdiplusStartup(&mut gdi_plus, &input, std::ptr::null_mut());

        FORM.set(Some(Rc::new(Form {
            window,
            dpi: Cell::new(dpi),
            size: Cell::new((width, height)),
            scroll: Cell::new(0),
            hover: Cell::new(None),
            resting: Cell::default(),
            gdi_plus,
            glass,
            fonts: RefCell::new(make_fonts(dpi)),
            page: Cell::new(RECORDING),
            file: file.into(),
            original: RefCell::new(config.clone()),
            draft: RefCell::new(Draft::new(config)),
            error: RefCell::default(),
            focus: Cell::new(None),
            keyboard: Cell::new(false),
            dragging: Cell::new(None),
            listening: Cell::new(None),
            all_clips: RefCell::default(),
            games: RefCell::default(),
            game_filter: RefCell::default(),
            clips: RefCell::default(),
            clip_sizes: RefCell::default(),
            pictures: Pictures::default(),
            deleting: Cell::new(None),
            copies: RefCell::new(Vec::new()),
            others: RefCell::default(),
            closing: Cell::default(),
            news: Arc::new(Mutex::new((News::Unknown, String::new()))),
            on_active: Box::new(on_active),
            on_done: Box::new(on_done),
        })));
        if let Some(f) = form() {
            f.look_for_monitors();
        }
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
    }
    Ok(())
}

/// Goes to the update button and looks for the new version, when the window is open.
pub fn show_update() {
    if let Some(f) = form() {
        f.page.set(APP);
        f.look_for_others();
        // A version that was found already waits for the user's click.
        if !matches!(f.news.lock().unwrap().0, News::Ready(_)) {
            f.update();
        }
        f.redraw();
    }
}

/// Whether the user is in the settings.
pub fn is_active() -> bool {
    form().is_some_and(|f| f.window == unsafe { GetForegroundWindow() })
}

fn color(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16)
}

const CENTER: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0);

/// Draws one frame of the window.
struct Painter<'a> {
    form: &'a Form,
    at: Layout,
    dc: HDC,
    graphics: *mut GpGraphics,
}

impl Painter<'_> {
    fn px(&self, n: i32) -> i32 {
        n * self.form.dpi.get() / 96
    }

    fn fill(&self, [l, t, r, b]: [i32; 4], rgb: u32) {
        let rect = RECT { left: self.px(l), top: self.px(t), right: self.px(r), bottom: self.px(b) };
        unsafe {
            let brush = CreateSolidBrush(color(rgb));
            FillRect(self.dc, &rect, brush);
            let _ = DeleteObject(brush.into());
        }
    }

    /// The outline of a box with round corners.
    fn round_path(&self, [l, t, r, b]: [i32; 4], radius: i32) -> *mut GpPath {
        let [l, t, r, b] = [l, t, r, b].map(|n| self.px(n) as f32);
        let d = (self.px(radius) * 2) as f32;
        let mut path = std::ptr::null_mut();
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            for (x, y, start) in [(l, t, 180.0), (r - d, t, 270.0), (r - d, b - d, 0.0), (l, b - d, 90.0)] {
                GdipAddPathArc(path, x, y, d, d, start, 90.0);
            }
            GdipClosePathFigure(path);
        }
        path
    }

    /// A box with round corners, filled or as an outline.
    fn round(&self, area: [i32; 4], radius: i32, rgb: u32, filled: bool) {
        let path = self.round_path(area, radius);
        unsafe {
            if filled {
                let mut brush = std::ptr::null_mut();
                GdipCreateSolidFill(0xFF000000 | rgb, &mut brush);
                GdipFillPath(self.graphics, brush as _, path);
                GdipDeleteBrush(brush as _);
            } else {
                let mut pen = std::ptr::null_mut();
                GdipCreatePen1(0xFF000000 | rgb, 1.6 * self.form.dpi.get() as f32 / 96.0, UnitPixel, &mut pen);
                GdipDrawPath(self.graphics, pen, path);
                GdipDeletePen(pen);
            }
            GdipDeletePath(path);
        }
    }

    /// A box with round corners, filled from one color at its left to another at its right.
    fn soft(&self, area @ [l, _, r, _]: [i32; 4], radius: i32, (left, right): (u32, u32)) {
        // A bit wider than the box, or its first column gets the last color.
        let [from, to] = [self.px(l) - 1, self.px(r) + 1].map(|x| PointF { X: x as f32, Y: 0.0 });
        let path = self.round_path(area, radius);
        unsafe {
            let mut brush = std::ptr::null_mut();
            GdipCreateLineBrush(&from, &to, 0xFF000000 | left, 0xFF000000 | right, WrapModeTileFlipXY, &mut brush);
            GdipFillPath(self.graphics, brush as _, path);
            GdipDeleteBrush(brush as _);
            GdipDeletePath(path);
        }
    }

    fn text(&self, text: &str, [l, t, r, b]: [i32; 4], font: usize, rgb: u32, format: DRAW_TEXT_FORMAT) {
        let mut rect = RECT { left: self.px(l), top: self.px(t), right: self.px(r), bottom: self.px(b) };
        let mut text: Vec<u16> = text.encode_utf16().collect();
        if text.is_empty() {
            return;
        }
        let hfont = self.form.fonts.borrow()[font];
        unsafe {
            if self.form.glass && font != ICON {
                return crate::glass::text(self.dc, hfont, &mut text, rect, (rgb, rgb), format | DT_NOPREFIX);
            }
            SelectObject(self.dc, hfont.into());
            SetTextColor(self.dc, color(rgb));
            DrawTextW(self.dc, &mut text, &mut rect, format | DT_NOPREFIX);
        }
    }

    /// Smooth filled circle.
    fn circle(&self, x: i32, y: i32, radius: i32, rgb: u32) {
        let (x, y, r) = (self.px(x) as f32, self.px(y) as f32, self.px(radius) as f32);
        unsafe {
            let mut brush = std::ptr::null_mut();
            GdipCreateSolidFill(0xFF000000 | rgb, &mut brush);
            GdipFillEllipse(self.graphics, brush as _, x - r, y - r, r * 2.0, r * 2.0);
            GdipDeleteBrush(brush as _);
        }
    }

    /// Smooth connected lines.
    fn lines(&self, points: &[(i32, i32)], rgb: u32) {
        unsafe {
            let mut pen = std::ptr::null_mut();
            GdipCreatePen1(0xFF000000 | rgb, 1.6 * self.form.dpi.get() as f32 / 96.0, UnitPixel, &mut pen);
            for p in points.windows(2) {
                let [a, b] = [p[0], p[1]].map(|(x, y)| (self.px(x) as f32, self.px(y) as f32));
                GdipDrawLine(self.graphics, pen, a.0, a.1, b.0, b.1);
            }
            GdipDeletePen(pen);
        }
    }

    /// The logo and the name, with "rust" in the colors of the logo.
    fn title(&self) {
        const LOGO: i32 = 24;
        const START: i32 = 20;
        let left = START + LOGO + 8;
        self.text("C", [left, 0, 300, HEADER_HEIGHT], TITLE, TEXT, DT_VCENTER | DT_SINGLELINE);
        unsafe {
            if let Ok(icon) = crate::load_icon(5, self.px(LOGO)) {
                let (x, y, size) = (self.px(START), self.px((HEADER_HEIGHT - LOGO) / 2), self.px(LOGO));
                let _ = DrawIconEx(self.dc, x, y, icon, size, size, 0, None, DI_NORMAL);
                let _ = DestroyIcon(icon);
            }
            let title_font = self.form.fonts.borrow()[TITLE];
            SelectObject(self.dc, title_font.into());
            let mut wide = [0; 2].map(|_| SIZE::default());
            let _ = GetTextExtentPoint32W(self.dc, &[b'C' as u16], &mut wide[0]);
            let mut rust = "rust".encode_utf16().collect::<Vec<_>>();
            let _ = GetTextExtentPoint32W(self.dc, &rust, &mut wide[1]);
            let from = self.px(left) + wide[0].cx;
            let area = RECT { left: from, top: 0, right: from + wide[1].cx + 1, bottom: self.px(HEADER_HEIGHT) };
            crate::glass::text(self.dc, title_font, &mut rust, area, (0xFFC04D, 0xE8401C), DT_VCENTER | DT_SINGLELINE);
        }
    }

    fn hover(&self, item: Item) -> bool {
        self.form.hover.get() == Some(item)
    }

    fn name(&self, item: Item, name: &str, rgb: u32) {
        self.text(name, self.at.name_area(item), PLAIN, rgb, DT_VCENTER | DT_SINGLELINE);
    }

    /// A name and value with a slider under them, and maybe a small note with its color in between.
    fn slider(&self, item: Item, name: &str, draft: &Draft, note: Option<(&str, u32)>) {
        let [l, t, r, b] = self.at.area(item);
        let usable = match item {
            MicVolume => draft.config.mic,
            PcVolume => draft.config.pc_sound,
            _ => true,
        };
        let (rgb, knob_rgb) = if usable { (TEXT, WHITE) } else { (DIM, DIM) };
        let name_area @ [_, top, ..] = self.at.name_area(item);
        self.text(name, name_area, PLAIN, rgb, DT_LEFT);
        self.text(&draft.label(item), [r - 80, top, r, top + 20], PLAIN, rgb, DT_RIGHT);
        if let Some((note, rgb)) = note {
            self.text(note, [l, top + 20, r, top + 38], SMALL, rgb, DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        let y = (t + b) / 2;
        let (left, right) = self.at.track(item);
        let knob = left + (draft.part(item) * (right - left) as f32) as i32;
        self.fill([l, y - 1, r, y + 2], TRACK);
        if usable {
            self.soft([l, y - 1, knob, y + 2], 1, SOFT);
        }
        self.circle(knob, y, 7, knob_rgb);
    }

    fn group_title(&self, title: &str, top: i32) {
        self.text(title, [LEFT + 2, top - 24, self.at.right(), top - 4], SMALL, DIM, DT_VCENTER | DT_SINGLELINE);
    }

    fn stepper(&self, item: Item, name: &str, draft: &Draft) {
        let [l, t, r, b] = self.at.area(item);
        let arrows = if self.hover(item) { WHITE } else { DIM };
        self.name(item, name, TEXT);
        self.text(&draft.label(item), [l + 24, t, r - 24, b], PLAIN, TEXT, CENTER | DT_END_ELLIPSIS);
        let y = (t + b) / 2;
        self.lines(&[(l + 20, y - 4), (l + 16, y), (l + 20, y + 4)], arrows);
        self.lines(&[(r - 6, y - 4), (r - 2, y), (r - 6, y + 4)], arrows);
    }

    /// Opens a list of choices.
    fn dropdown(&self, item: Item, name: &str, usable: bool, draft: &Draft) {
        let [l, t, r, b] = self.at.area(item);
        let rgb = if usable { TEXT } else { DIM };
        self.name(item, name, rgb);
        self.text(&draft.label(item), [l, t, r - 20, b], PLAIN, rgb, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let y = (t + b) / 2;
        self.lines(&[(r - 10, y - 1), (r - 6, y + 3), (r - 2, y - 1)], if !usable { TRACK } else if self.hover(item) { WHITE } else { DIM });
    }

    fn switch(&self, item: Item, name: &str, usable: bool, on: bool) {
        let [l, t, r, b] = self.at.area(item);
        self.name(item, name, if usable { TEXT } else { DIM });
        let y = (t + b) / 2;
        if on {
            self.soft([l, y - 9, r, y + 9], 9, SOFT);
        } else {
            self.round([l, y - 9, r, y + 9], 9, TRACK, true);
        }
        self.circle(if on { r - 9 } else { l + 9 }, y, 6, if !usable { BACK } else if on { 0xFFFFFF } else { DIM });
    }

    /// A folder, or a button with a hotkey or what it does.
    fn link(&self, item: Item, name: &str, value: &str) {
        self.name(item, name, TEXT);
        let listening = self.form.listening.get() == Some(item);
        let is_key = matches!(item, SaveKey | RecordKey | OnOffKey | DiscordKey | ScreenshotKey | MicKey);
        let (value, rgb) = match () {
            _ if listening => ("Press the new keys", DIM),
            // People thought that the keys were fixed.
            _ if is_key && self.hover(item) => ("Click to change", ACCENT),
            _ => (value, TEXT),
        };
        if item == Browse {
            self.text(value, self.at.area(item), PLAIN, if self.hover(item) { WHITE } else { ACCENT }, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS);
        } else {
            let [l, t, r, b] = self.at.area(item);
            self.round([l, t + 1, r, b - 1], 6, if listening { ACCENT } else if self.hover(item) { DIM } else { TRACK }, false);
            self.text(value, self.at.area(item), PLAIN, rgb, CENTER);
        }
    }

    /// The button that quits other recorders. The note at its name tells which one runs.
    fn recorders(&self) {
        const NAME: &str = "Maximum performance";
        let button = match self.form.closing.get() {
            Closing::No => "Optimize",
            Closing::ObsStays => "Quit OBS anyway",
            _ => "Closing...",
        };
        if *self.form.others.borrow() != Others::Nobody {
            return self.link(Recorders, NAME, button);
        }
        self.name(Recorders, NAME, TEXT);
        let area @ [l, t, r, b] = self.at.area(Recorders);
        self.round([l, t + 1, r, b - 1], 6, TRACK, false);
        self.text("Optimized", area, PLAIN, DIM, CENTER);
    }

    /// This version, and what can be done to get a newer one.
    fn update(&self) {
        self.name(Update, &format!("Version {}", update::VERSION), TEXT);
        let (news, problem) = self.form.news.lock().unwrap().clone();
        let (text, usable) = match &news {
            News::Unknown => ("Check for updates".into(), true),
            News::Looking => ("Checking...".into(), false),
            News::Newest => ("This is the newest".into(), false),
            News::Ready(r) => (format!("Update to {}", r.version), true),
            News::Fetching => ("Updating...".into(), false),
        };
        let area @ [l, t, r, b] = self.at.area(Update);
        let (hover, button) = (usable && self.hover(Update), [l, t + 1, r, b - 1]);
        if matches!(news, News::Ready(_)) {
            self.soft(button, 6, if hover { BRIGHT } else { SOFT });
            self.text(&text, area, PLAIN, WHITE, CENTER);
        } else {
            self.round(button, 6, if hover { DIM } else { TRACK }, false);
            self.text(&text, area, PLAIN, if usable { TEXT } else { DIM }, CENTER);
        }
        let (note, rgb) = match news {
            _ if !problem.is_empty() => (problem, ERROR),
            News::Ready(_) => (format!("Updating {CLEARS}"), DIM),
            _ => return,
        };
        self.text(&note, [LEFT + 2, t + 40, r, t + 76], SMALL, rgb, DT_WORDBREAK | DT_END_ELLIPSIS);
    }

    /// The picture of a clip, or an empty box until there is one.
    fn picture(&self, clip: &Path, area: [i32; 4]) {
        self.round(area, 7, SELECTED, true);
        let pictures = self.form.pictures.lock().unwrap();
        let Some((_, Some(picture))) = pictures.iter().find(|p| p.0 == clip) else { return };
        unsafe {
            let mut size = BITMAP::default();
            GetObjectW(picture.0.into(), size_of::<BITMAP>() as i32, Some(&mut size as *mut _ as _));
            // Fills the box. What does not fit is cut off at both sides, because not every video is 16:9.
            let [l, t, r, b] = area.map(|n| self.px(n) as f32);
            let (width, height) = (size.bmWidth as f32, size.bmHeight as f32);
            let scale = ((r - l) / width).max((b - t) / height);
            let (x, y) = (l + (r - l - width * scale) / 2.0, t + (b - t - height * scale) / 2.0);
            let (mut image, mut brush) = (std::ptr::null_mut(), std::ptr::null_mut());
            GdipCreateBitmapFromHBITMAP(picture.0, HPALETTE::default(), &mut image);
            GdipCreateTexture(image as _, WrapModeClamp, &mut brush);
            GdipTranslateTextureTransform(brush, x, y, MatrixOrderPrepend);
            GdipScaleTextureTransform(brush, scale, scale, MatrixOrderPrepend);
            let path = self.round_path(area, 7);
            GdipFillPath(self.graphics, brush as _, path);
            GdipDeletePath(path);
            GdipDeleteBrush(brush as _);
            GdipDisposeImage(image as _);
        }
    }

    fn clips(&self, draft: &Draft) {
        let shots = self.form.page.get() == SCREENSHOTS;
        let clips = self.form.clips.borrow();
        let sizes = self.form.clip_sizes.borrow();
        let today = unsafe { GetLocalTime() };
        let today = (today.wYear as i32, today.wMonth as i32, today.wDay as i32);
        for (n, path) in clips.iter().enumerate() {
            let [l, t, r, b] = self.at.card(n);
            if b < 0 || t > self.at.bottom() {
                continue;
            }
            let below = b - CAPTION;
            self.picture(path, [l, t, r, below]);
            if self.hover(Play(n)) {
                let (x, y) = ((l + r) / 2, (t + below) / 2);
                self.circle(x, y, 17, SIDE);
                let icon = if shots { "\u{E8A7}" } else { "\u{E768}" };
                self.text(icon, [x - 16, y - 17, x + 18, y + 17], ICON, WHITE, CENTER);
            }
            let file = path.file_stem().unwrap_or_default().to_string_lossy();
            let (name, time) = name_and_time(&file, today).unwrap_or((&file, String::new()));
            let size = sizes.get(n).map(String::as_str).unwrap_or("");
            let meta = match (time.is_empty(), size.is_empty()) {
                (false, false) => format!("{time}  {size}"),
                (false, true) => time,
                (true, false) => size.into(),
                (true, true) => String::new(),
            };
            // The small line also tells what the icon under the mouse does.
            let asking = self.form.deleting.get() == Some(n);
            let (copy, delete) = (self.hover(ForDiscord(n)), self.hover(Delete(n)));
            let (has_copy, delete_copy) = (!shots && self.form.copies.borrow().get(n) == Some(&true), self.hover(DeleteCopy(n)));
            let (small, rgb) = match () {
                _ if asking => ("Click again to delete", ERROR),
                _ if delete => ("Delete", ERROR),
                _ if delete_copy => ("Delete copy", ERROR),
                _ if copy => (if shots { "Copy to clipboard" } else { "Copy for Discord" }, ACCENT),
                _ => (meta.as_str(), DIM),
            };
            let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
            let end = if has_copy { r - 86 } else { r - 58 };
            self.text(name, [l, below + 5, end, below + 25], PLAIN, TEXT, line);
            self.text(small, [l, below + 25, end, below + 42], SMALL, rgb, line);
            if has_copy {
                // The copy icon with a small cross on its corner.
                let area = self.at.area(DeleteCopy(n));
                let rgb = if delete_copy { ERROR } else { DIM };
                self.text("\u{E8C8}", area, ICON, rgb, CENTER);
                let (x, y) = (area[2] - 7, area[3] - 8);
                self.circle(x, y, 6, BACK);
                self.lines(&[(x - 3, y - 3), (x + 3, y + 3)], rgb);
                self.lines(&[(x + 3, y - 3), (x - 3, y + 3)], rgb);
            }
            self.text("\u{E8C8}", self.at.area(ForDiscord(n)), ICON, if copy { ACCENT } else { DIM }, CENTER);
            self.text("\u{E74D}", self.at.area(Delete(n)), ICON, if asking || delete { ERROR } else { DIM }, CENTER);
        }
        let (one, many) = if shots { ("screenshot", "screenshots") } else { ("clip", "clips") };
        match clips.len() {
            0 => {}
            1 => self.group_title(&format!("1 {one}  (right-click to show in folder)"), CLIPS_TOP - self.at.scroll),
            n => self.group_title(&format!("{n} {many}  (right-click to show in folder)"), CLIPS_TOP - self.at.scroll),
        }
        // Clips scroll under the header and the buttons.
        self.fill([SIDE_WIDTH, 0, self.at.width + 1, HEADER_HEIGHT], BACK);
        self.fill([SIDE_WIDTH, self.at.bottom(), self.at.width + 1, self.at.height + 1], BACK);
        let max = self.at.max_scroll(clips.len());
        if max > 0 {
            let (top, space) = (HEADER_HEIGHT, self.at.bottom() - HEADER_HEIGHT - 6);
            let length = (space * space / (space + max)).max(24);
            let y = top + (space - length) * self.at.scroll / max;
            self.round([self.at.width - 9, y, self.at.width - 5, y + length], 2, TRACK, true);
        }
        if clips.is_empty() {
            let filter = self.form.game_filter.borrow();
            let text = if filter.is_empty() {
                if shots {
                    format!("No screenshots yet. {} takes one.", draft.label(ScreenshotKey))
                } else {
                    format!("No clips yet. {} saves one.", draft.label(SaveKey))
                }
            } else {
                format!("No {many} for {filter}.")
            };
            self.text(&text, [LEFT, HEADER_HEIGHT, self.at.right(), self.at.bottom()], PLAIN, DIM, CENTER);
        }
        if !self.form.games.borrow().is_empty() {
            let filter = self.form.game_filter.borrow();
            let label = if filter.is_empty() { "All games" } else { filter.as_str() };
            let [l, t, r, b] = self.at.area(ClipFilter);
            self.round([l, t + 1, r, b - 1], 6, if self.hover(ClipFilter) { DIM } else { TRACK }, false);
            self.text(label, [l + 20, t, r - 20, b], SMALL, TEXT, CENTER | DT_END_ELLIPSIS);
            let arrows = if self.hover(ClipFilter) { WHITE } else { DIM };
            let y = (t + b) / 2;
            self.lines(&[(l + 12, y - 4), (l + 8, y), (l + 12, y + 4)], arrows);
            self.lines(&[(r - 12, y - 4), (r - 8, y), (r - 12, y + 4)], arrows);
        }
        let rgb = if self.hover(Folder) { WHITE } else { ACCENT };
        self.text("Open folder", self.at.area(Folder), PLAIN, rgb, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    }

    /// The curve of the logo, next to the page that is open.
    fn crust(&self, left: i32, top: i32) {
        let dpi = self.form.dpi.get() as f32 / 96.0;
        let at = |x: f32, y: f32| (self.px(left) as f32 + x * dpi, self.px(top) as f32 + y * dpi);
        let [a, b, c, d] = [(3.6, 1.6), (1.4, 7.0), (1.4, 15.0), (3.6, 20.4)].map(|(x, y)| at(x, y));
        unsafe {
            let mut pen = std::ptr::null_mut();
            GdipCreatePen1(0xFF000000 | ACCENT, 2.6 * dpi, UnitPixel, &mut pen);
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            GdipDrawBezier(self.graphics, pen, a.0, a.1, b.0, b.1, c.0, c.1, d.0, d.1);
            GdipDeletePen(pen);
        }
    }

    /// The icon of a page, 20 wide and high. It is drawn on a grid of 24.
    fn icon(&self, page: usize, left: i32, top: i32, rgb: u32) {
        let scale = 20.0 / 24.0 * self.form.dpi.get() as f32 / 96.0;
        let (left, top) = (self.px(left) as f32, self.px(top) as f32);
        unsafe {
            let (mut pen, mut brush) = (std::ptr::null_mut(), std::ptr::null_mut());
            GdipCreatePen1(0xFF000000 | rgb, 1.7 * scale, UnitPixel, &mut pen);
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            GdipSetPenLineJoin(pen, LineJoinRound);
            GdipCreateSolidFill(0xFF000000 | rgb, &mut brush);
            let line = |x1: f32, y1: f32, x2: f32, y2: f32| {
                GdipDrawLine(self.graphics, pen, left + x1 * scale, top + y1 * scale, left + x2 * scale, top + y2 * scale);
            };
            let circle = |x: f32, y: f32, radius: f32| {
                GdipDrawEllipse(self.graphics, pen, left + (x - radius) * scale, top + (y - radius) * scale, 2.0 * radius * scale, 2.0 * radius * scale);
            };
            let square = |x: f32, y: f32, width: f32, height: f32, radius: f32| {
                let path = crate::popup::rounded(left + x * scale, top + y * scale, width * scale, height * scale, radius * scale);
                GdipDrawPath(self.graphics, pen, path);
                GdipDeletePath(path);
            };
            match page {
                RECORDING => {
                    circle(12.0, 12.0, 8.0);
                    GdipFillEllipse(self.graphics, brush as _, left + 9.0 * scale, top + 9.0 * scale, 6.0 * scale, 6.0 * scale);
                }
                CLIPS => {
                    square(3.5, 5.5, 17.0, 13.0, 3.2);
                    let points = [(10.5, 9.7), (14.2, 12.0), (10.5, 14.3)].map(|(x, y)| PointF { X: left + x * scale, Y: top + y * scale });
                    GdipFillPolygon(self.graphics, brush as _, points.as_ptr(), 3, FillModeAlternate);
                    GdipDrawPolygon(self.graphics, pen, points.as_ptr(), 3);
                }
                SCREENSHOTS => {
                    square(3.5, 6.5, 17.0, 12.0, 2.8);
                    line(8.2, 6.5, 9.4, 4.5);
                    line(9.4, 4.5, 14.6, 4.5);
                    line(14.6, 4.5, 15.8, 6.5);
                    circle(12.0, 12.5, 3.0);
                }
                SOUND => {
                    for (x, half) in [(4.5, 1.7), (8.25, 4.5), (12.0, 7.2), (15.75, 3.7), (19.5, 1.7)] {
                        line(x, 12.0 - half, x, 12.0 + half);
                    }
                }
                HOTKEYS => {
                    square(4.2, 4.2, 15.6, 15.6, 4.0);
                    line(9.0, 15.3, 15.0, 15.3);
                }
                HELP => {
                    circle(12.0, 12.0, 8.0);
                    // A question mark.
                    for [x1, y1, x2, y2, x3, y3, x4, y4] in [[9.7, 10.0, 9.7, 7.0, 14.3, 7.0, 14.3, 10.0], [14.3, 10.0, 14.3, 11.7, 12.0, 11.6, 12.0, 13.4]] {
                        let (x, y) = (|n: f32| left + n * scale, |n: f32| top + n * scale);
                        GdipDrawBezier(self.graphics, pen, x(x1), y(y1), x(x2), y(y2), x(x3), y(y3), x(x4), y(y4));
                    }
                    GdipFillEllipse(self.graphics, brush as _, left + 11.0 * scale, top + 15.2 * scale, 2.0 * scale, 2.0 * scale);
                }
                _ => {
                    for (x, y) in [(14.5, 8.0), (9.5, 16.0)] {
                        line(4.0, y, x - 2.5, y);
                        circle(x, y, 2.5);
                        line(x + 2.5, y, 20.0, y);
                    }
                }
            }
            GdipDeleteBrush(brush as _);
            GdipDeletePen(pen);
        }
    }

    fn sidebar(&self) {
        self.fill([0, 0, SIDE_WIDTH, self.at.height + 1], SIDE);
        self.fill([SIDE_WIDTH - 1, 0, SIDE_WIDTH, self.at.height + 1], LINE);
        self.title();
        for (n, (name, _)) in PAGES.iter().enumerate() {
            let a @ [l, t, r, b] = self.at.area(Page(n));
            let open = self.form.page.get() == n;
            if open {
                self.round(a, 7, SELECTED, true);
                self.crust(l + 3, t + 7);
            }
            let rgb = if open || self.hover(Page(n)) { WHITE } else { DIM };
            self.icon(n, l + 14, t + 8, rgb);
            self.text(name, [l + 45, t, r, b], PLAIN, rgb, DT_VCENTER | DT_SINGLELINE);
        }
    }

    fn paint(&self) {
        let draft = self.form.draft.borrow();
        let page = self.form.page.get();
        self.fill([0, 0, self.at.width + 1, self.at.height + 1], BACK);
        if self.form.is_gallery() {
            self.clips(&draft);
        }
        self.sidebar();
        self.text(PAGES[page].0, [LEFT, 0, LEFT + 200, HEADER_HEIGHT], HEADING, TEXT, DT_VCENTER | DT_SINGLELINE);
        for item in [Minimize, Maximize, Close] {
            let [l, t, r, b] = self.at.area(item);
            if self.hover(item) {
                self.round([l + 2, t + 2, r - 2, b - 2], 6, SELECTED, true);
            }
            let (x, rgb) = (l + 13, if self.hover(item) { WHITE } else { DIM });
            match item {
                Minimize => self.lines(&[(x, 28), (x + 10, 28)], rgb),
                Maximize if unsafe { IsZoomed(self.form.window) }.as_bool() => {
                    self.round([x, 26, x + 7, 33], 2, rgb, false);
                    self.lines(&[(x + 3, 23), (x + 10, 23), (x + 10, 30)], rgb);
                }
                Maximize => self.round([x, 23, x + 10, 33], 2, rgb, false),
                _ => {
                    self.lines(&[(x, 23), (x + 10, 33)], rgb);
                    self.lines(&[(x + 10, 23), (x, 33)], rgb);
                }
            }
        }
        let right = self.at.right();
        for (name, rows) in PAGES[page].1 {
            let (top, bottom) = (rows[0], rows[rows.len() - 1]);
            self.group_title(name, top);
            self.round([LEFT, top, right, bottom], 8, GROUP, true);
            if self.form.glass {
                self.round([LEFT, top, right, bottom], 8, LINE, false);
            }
            for y in &rows[1..rows.len() - 1] {
                self.fill([LEFT + INSET, *y, right - INSET, y + 1], LINE);
            }
        }

        let ram = draft.config.replay_seconds as u64 * draft.config.bitrate_mbps as u64 / 8;
        let ram = if draft.config.hevc { ram * 2 / 3 } else { ram };
        let (note, rgb) = if draft.config.drive {
            (" on the drive", DIM)
        } else if ram > crate::total_memory() / 8 {
            (", a lot for this PC. Lower the length or bit rate.", ERROR)
        } else {
            (" of RAM", DIM)
        };
        let ram = format!("Up to {ram} MB{note}");
        match page {
            RECORDING => {
                self.slider(Length, "Replay length", &draft, None);
                self.slider(Bitrate, "Bit rate", &draft, Some((&ram, rgb)));
                self.stepper(Quality, "Quality", &draft);
                self.dropdown(Monitor, "Monitor", true, &draft);
                self.stepper(Resolution, "Resolution", &draft);
                self.dropdown(Rate, "Frame rate", true, &draft);
                // The game's own size has nothing to stretch.
                let usable = draft.config.video_size.is_some();
                self.switch(Stretch, "Stretch to fill", usable, usable && draft.config.stretch);
                self.switch(Hevc, "Smaller video (HEVC)", true, draft.config.hevc);
                self.switch(Mouse, "Show the mouse", true, draft.config.mouse);
            }
            SOUND => {
                self.stepper(PcSound, "Sound to record", &draft);
                self.slider(PcVolume, "Game volume", &draft, None);
                let muted = draft.config.mic && self.form.original.borrow().mic && MUTED.load(Ordering::Relaxed);
                self.switch(Mic, if muted { "Record microphone (off by hotkey)" } else { "Record microphone" }, true, draft.config.mic);
                self.dropdown(MicDevice, "Input", draft.config.mic, &draft);
                self.slider(MicVolume, "Microphone volume", &draft, None);
                self.switch(MicFile, "Separate file", draft.config.mic, draft.config.mic && draft.config.mic_file);
                self.slider(OwnVolume, "Notification sounds", &draft, None);
            }
            HOTKEYS => {
                self.text("Click a key to change it", [LEFT + 100, 60, right - 2, 80], SMALL, TEXT, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                self.link(RecordKey, "Start or stop recording", &draft.label(RecordKey));
                self.link(SaveKey, "Save replay", &draft.label(SaveKey));
                self.link(MicKey, "Turn microphone on or off", &draft.label(MicKey));
                self.link(DiscordKey, "Copy last clip for Discord", &draft.label(DiscordKey));
                self.link(ScreenshotKey, "Take screenshot", &draft.label(ScreenshotKey));
                self.link(OnOffKey, "Turn on or off", &draft.label(OnOffKey));
            }
            APP => {
                self.recorders();
                self.link(Browse, "Save to", &draft.config.output.display().to_string());
                self.stepper(Storage, "Keep replay in", &draft);
                self.switch(DesktopFolder, "Own folder for desktop clips", true, draft.config.desktop_folder);
                self.stepper(Startup, "Start with Windows", &draft);
                self.switch(Auto, "Turn on and off with games", true, draft.config.auto_on_off);
                self.switch(AutoUpdate, "Check for updates automatically", true, draft.config.auto_update);
                self.update();
            }
            HELP => {
                self.link(Report, "Report a bug", "Open GitHub");
                self.link(Log, "Log file", "Show in folder");
                self.link(Donate, "Like Crust?", "Donate");
                let thanks = "Thank you for helping us make Crust better. We appreciate every report, even a small one.";
                self.text(thanks, [LEFT + 2, 248, right, 284], SMALL, DIM, DT_WORDBREAK);
            }
            _ => {}
        }
        if self.at.footer {
            self.footer();
        }
        if let (true, Some(item)) = (self.form.keyboard.get(), self.form.focus.get()) {
            let [l, t, r, b] = self.at.area(item);
            self.round([l - 3, t - 1, r + 3, b + 1], 6, TEXT, false);
        }
        if let (Some(item), true) = self.form.resting.get() {
            self.explain(item);
        }
    }

    /// A small box with what a setting does, under its name, or above it when there is no room.
    fn explain(&self, item: Item) {
        const PAD: i32 = 10;
        let Some(text) = about(item) else { return };
        let running = match &*self.form.others.borrow() {
            Others::Apps(apps) => apps.join(", "),
            Others::Xbox => "Xbox recording".into(),
            Others::Nvidia => "NVIDIA overlay".into(),
            Others::Nobody => "no other recorder".into(),
        };
        let text = &if item == Recorders { format!("{text} Running now: {running}.") } else { text.into() };
        let [l, t, _, b] = self.at.name_area(item);
        let mut size = RECT { right: self.px(270), ..Default::default() };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            SelectObject(self.dc, self.form.fonts.borrow()[SMALL].into());
            DrawTextW(self.dc, &mut wide, &mut size, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        }
        // Rounded up, or the last word may not fit.
        let [width, height] = [size.right, size.bottom].map(|n| n * 96 / self.form.dpi.get() + 2);
        let box_height = height + 2 * PAD - 4;
        let top = if b + 4 + box_height > self.at.height - 4 { t - 4 - box_height } else { b + 4 };
        let area = [l, top, l + width + 2 * PAD, top + box_height];
        self.round(area, 7, TRACK, true);
        self.round([area[0] + 1, area[1] + 1, area[2] - 1, area[3] - 1], 6, SELECTED, true);
        self.text(text, [l + PAD, top + PAD - 2, l + PAD + width, top + PAD + height], SMALL, TEXT, DT_WORDBREAK);
    }

    fn footer(&self) {
        let error = self.form.error.borrow();
        let saving = format!("Saving {CLEARS}");
        let (note, rgb, top) = if !error.is_empty() {
            (error.as_str(), ERROR, 60)
        } else {
            (saving.as_str(), DIM, 52)
        };
        self.text(note, [LEFT, self.at.height - top, self.at.area(Cancel)[0] - 4, self.at.height - 10], SMALL, rgb, DT_WORDBREAK | DT_END_ELLIPSIS);
        if !self.form.changed() {
            return;
        }
        self.text("Cancel", self.at.area(Cancel), PLAIN, if self.hover(Cancel) { DIM } else { WHITE }, CENTER);
        self.soft(self.at.area(Save), 7, if self.hover(Save) { BRIGHT } else { SOFT });
        self.text("Save", self.at.area(Save), PLAIN, WHITE, CENTER);
    }
}

impl Form {
    fn is_gallery(&self) -> bool {
        matches!(self.page.get(), CLIPS | SCREENSHOTS)
    }

    fn layout(&self) -> Layout {
        // Rounded up, because sizes in pixels are rounded down.
        let dpi = self.dpi.get();
        let unscaled = |n: i32| (n * 96 + dpi - 1) / dpi;
        let (width, height) = self.size.get();
        let footer = self.changed() || !self.error.borrow().is_empty();
        Layout { width: unscaled(width), height: unscaled(height), scroll: self.scroll.get(), footer }
    }

    /// Whether there is something to save.
    fn changed(&self) -> bool {
        self.draft.borrow().config != *self.original.borrow()
    }

    /// The controls that can be used now.
    fn items(&self) -> Vec<(Item, [i32; 4])> {
        let (at, page) = (self.layout(), self.page.get());
        let gallery = self.is_gallery();
        let has_games = !self.games.borrow().is_empty();
        let fixed = ITEMS.iter().filter(|(i, p, _)| {
            (*p == page || *p == ALL || (gallery && *p == CLIPS))
                && (self.changed() || !matches!(i, Save | Cancel))
                && (has_games || *i != ClipFilter)
        });
        let mut items: Vec<_> = fixed.map(|(i, ..)| (*i, at.area(*i))).collect();
        if gallery {
            let shots = page == SCREENSHOTS;
            for n in 0..self.clips.borrow().len() {
                items.extend([Play(n), ForDiscord(n), Delete(n)].map(|i| (i, at.area(i))));
                if !shots && self.copies.borrow().get(n) == Some(&true) {
                    items.push((DeleteCopy(n), at.area(DeleteCopy(n))));
                }
            }
        }
        items
    }

    fn hit(&self, (x, y): (i32, i32)) -> Option<(Item, [i32; 4])> {
        let clips = HEADER_HEIGHT..self.layout().bottom();
        // The last one, because the icons are on top of their card.
        self.items().into_iter().rfind(|(i, [l, t, r, b])| {
            (*l..*r).contains(&x) && (*t..*b).contains(&y) && (!matches!(i, Play(_) | ForDiscord(_) | Delete(_) | DeleteCopy(_)) || clips.contains(&y))
        })
    }

    /// The setting whose name is there.
    fn name_at(&self, (x, y): (i32, i32)) -> Option<Item> {
        let (at, page) = (self.layout(), self.page.get());
        ITEMS.iter().filter(|(i, p, _)| *p == page && about(*i).is_some()).map(|i| i.0).find(|i| {
            let [l, t, r, b] = at.name_area(*i);
            (l..r).contains(&x) && (t..b).contains(&y)
        })
    }

    /// Hides the explanation, and shows the one of `item` if the mouse stays there.
    fn rest_on(&self, item: Option<Item>) {
        if self.resting.get().0 == item {
            return;
        }
        if self.resting.replace((item, false)).1 {
            self.redraw();
        }
        unsafe {
            if item.is_some() {
                SetTimer(Some(self.window), 1, 450, None);
            } else {
                let _ = KillTimer(Some(self.window), 1);
            }
        }
    }

    fn look_for_microphones(&self) {
        self.draft.borrow_mut().microphones = crate::audio::microphones().unwrap_or_default();
    }

    fn look_for_monitors(&self) {
        self.draft.borrow_mut().monitors = crate::screens::all().into_iter().map(|s| (s.id, s.name)).collect();
    }

    /// Lets the user pick from a list under it.
    fn choose(&self, item: Item) {
        match item {
            Monitor => self.look_for_monitors(),
            MicDevice => self.look_for_microphones(),
            _ => {}
        }
        let dpi = self.dpi.get();
        let [l, t, r, b] = self.layout().area(item).map(|n| n * dpi / 96);
        let mut corner = POINT { x: l, y: t };
        let _ = unsafe { ClientToScreen(self.window, &mut corner) };
        let under = RECT { left: corner.x, top: corner.y, right: corner.x + r - l, bottom: corner.y + b - t + 3 * dpi / 96 };
        let (all, current) = self.draft.borrow().choices(item);
        let mark = |id: &str| if *id == current { "\u{2713}" } else { "" }.to_string();
        let entries: Vec<_> = all.iter().enumerate().map(|(n, (id, name))| (n + 1, name.clone(), mark(id))).collect();
        // Messages of this window go on meanwhile, so nothing may be borrowed here.
        let picked = crate::menu::show(&entries, Some(under)).unwrap_or_else(|| crate::windows_menu(self.window, &entries));
        if picked > 0 {
            self.draft.borrow_mut().choose(item, &all[picked - 1].0);
        }
    }

    fn look_for_others(&self) {
        let found = others::look();
        // An app that was just opened is asked to close first, too.
        let before = self.others.replace(found.clone());
        let nothing_new = matches!((&before, &found), (Others::Apps(old), Others::Apps(now)) if now.iter().all(|a| old.contains(a)));
        if !nothing_new && self.closing.replace(Closing::No) != Closing::No {
            self.error.borrow_mut().clear();
        }
    }

    /// Asks other recorders to close.
    fn close_others(&self) {
        match (&*self.others.borrow(), self.closing.get()) {
            (Others::Apps(apps), Closing::No) => {
                others::close(apps);
                self.closing.set(Closing::Asked);
            }
            (Others::Apps(apps), Closing::ObsStays) => {
                others::end(apps);
                self.closing.set(Closing::ObsEnded);
            }
            (Others::Xbox, _) => return crate::open("ms-settings:gaming-gamedvr".as_ref()),
            (Others::Nvidia, _) => {
                *self.error.borrow_mut() = "Only NVIDIA's own menu can turn off Instant Replay. Press Alt+Z.".into();
                return;
            }
            _ => return,
        }
        self.error.borrow_mut().clear();
        unsafe { SetTimer(Some(self.window), CLOSED, 2500, None) };
    }

    /// Looks whether they closed, and ends those that only hid.
    fn others_closed(&self) {
        self.look_for_others();
        let Others::Apps(apps) = self.others.borrow().clone() else { return };
        let hidden: Vec<_> = apps.iter().copied().filter(|a| *a != "OBS").collect();
        let (next, error) = match self.closing.get() {
            Closing::Asked if !hidden.is_empty() => {
                others::end(&hidden);
                self.closing.set(Closing::Ended);
                unsafe { SetTimer(Some(self.window), CLOSED, 1000, None) };
                return;
            }
            Closing::Asked | Closing::Ended if hidden.is_empty() => (Closing::ObsStays, "OBS is still open. Quitting it can break a recording."),
            Closing::Ended | Closing::ObsEnded => (Closing::No, "Could not close it. Please close it yourself."),
            _ => return,
        };
        self.closing.set(next);
        *self.error.borrow_mut() = error.into();
    }

    fn look_for_copies(&self) {
        if self.page.get() == SCREENSHOTS {
            self.copies.borrow_mut().clear();
            return;
        }
        self.copies.replace(self.clips.borrow().iter().map(|c| crate::small::copy_name(c).exists()).collect());
    }

    fn apply_clip_filter(&self) {
        let root = self.original.borrow().output.clone();
        let filter = self.game_filter.borrow().clone();
        let filtered: Vec<PathBuf> = self
            .all_clips
            .borrow()
            .iter()
            .filter(|c| filter.is_empty() || clip_game(&root, c).as_deref() == Some(filter.as_str()))
            .cloned()
            .collect();
        let sizes: Vec<String> = filtered
            .iter()
            .map(|c| std::fs::metadata(c).map(|m| format_size(m.len())).unwrap_or_default())
            .collect();
        self.clips.replace(filtered);
        self.clip_sizes.replace(sizes);
        self.look_for_copies();
        self.deleting.set(None);
        self.scroll_to(self.scroll.get());
    }

    fn step_clip_filter(&self, up: bool) {
        let games = self.games.borrow();
        if games.is_empty() {
            return;
        }
        let mut filter = self.game_filter.borrow_mut();
        let pos = games.iter().position(|g| g == &*filter).map_or(0, |i| i + 1);
        let total = games.len() + 1;
        let next = if up { (pos + 1) % total } else { (pos + total - 1) % total };
        *filter = if next == 0 { String::new() } else { games[next - 1].clone() };
        drop(filter);
        drop(games);
        self.scroll.set(0);
        self.apply_clip_filter();
    }

    fn look_for_clips(&self) {
        let root = self.original.borrow().output.clone();
        let all = if self.page.get() == SCREENSHOTS {
            crate::small::screenshots(&root)
        } else {
            crate::small::clips(&root)
        };
        let mut games: Vec<String> = all.iter().filter_map(|c| clip_game(&root, c)).collect();
        games.sort_by_key(|g| g.to_ascii_lowercase());
        games.dedup();
        if !games.contains(&self.game_filter.borrow()) {
            self.game_filter.borrow_mut().clear();
        }
        self.games.replace(games);
        self.all_clips.replace(all);
        self.apply_clip_filter();
    }

    fn scroll_to(&self, scroll: i32) {
        if !self.is_gallery() {
            return;
        }
        let at = self.layout();
        let clips = self.clips.borrow();
        self.scroll.set(scroll.clamp(0, at.max_scroll(clips.len())));
        let at = self.layout();
        // One row more at both sides, so scrolling shows them right away.
        let near = -at.card_size().1..at.bottom() + at.card_size().1;
        let near: Vec<_> = clips.iter().enumerate().filter(|(n, _)| near.contains(&at.card(*n)[1])).map(|(_, c)| c.clone()).collect();
        self.make_pictures(&near);
        self.redraw();
    }

    /// Makes the missing pictures on a thread of its own, because a sleeping drive takes seconds to wake up.
    fn make_pictures(&self, clips: &[PathBuf]) {
        let mut pictures = self.pictures.lock().unwrap();
        pictures.retain(|p| clips.contains(&p.0));
        let missing: Vec<_> = clips.iter().filter(|c| !pictures.iter().any(|p| p.0 == **c)).cloned().collect();
        if missing.is_empty() {
            return;
        }
        pictures.extend(missing.iter().map(|c| (c.clone(), None)));
        let (pictures, window, dpi) = (self.pictures.clone(), self.window.0 as usize, self.dpi.get());
        std::thread::spawn(move || unsafe {
            let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            for clip in missing {
                // Only this thread is left when the window has closed.
                if Arc::strong_count(&pictures) == 1 {
                    break;
                }
                let made = picture(&clip, dpi);
                let mut pictures = pictures.lock().unwrap();
                match made {
                    Ok(made) => {
                        if let Some(p) = pictures.iter_mut().find(|p| p.0 == clip) {
                            p.1 = Some(made);
                        }
                    }
                    // Tried again the next time, since a clip may still be being written.
                    Err(_) => pictures.retain(|p| p.0 != clip),
                }
                drop(pictures);
                let _ = InvalidateRect(Some(HWND(window as _)), None, false);
            }
            if ready {
                CoUninitialize();
            }
        });
    }

    /// Looks for a new version, or downloads the one that was found. On a thread, because it takes seconds.
    fn update(&self) {
        let mut news = self.news.lock().unwrap();
        let release = match &news.0 {
            News::Unknown => None,
            // The app starts again after an update.
            News::Ready(_) if self.changed() => {
                news.1 = "Save or cancel your changes first.".into();
                return;
            }
            News::Ready(r) => Some(r.clone()),
            _ => return,
        };
        *news = (if release.is_some() { News::Fetching } else { News::Looking }, String::new());
        let (news, window) = (self.news.clone(), self.window.0 as usize);
        std::thread::spawn(move || {
            let window = Some(HWND(window as _));
            let result = match &release {
                None => update::look().map(|found| found.map_or(News::Newest, News::Ready)),
                Some(r) => update::fetch(r).map(|()| News::Fetching),
            };
            let fetched = release.is_some() && result.is_ok();
            *news.lock().unwrap() = result.map_or_else(
                |e| {
                    crate::log(&format!("Update: {e}"));
                    let what = if release.is_some() { "update. Try again, or get it from the GitHub page." } else { "check. Is the internet working?" };
                    (release.map_or(News::Unknown, News::Ready), format!("Could not {what}"))
                },
                |news| (news, String::new()),
            );
            unsafe {
                if fetched {
                    let _ = PostMessageW(window, WM_FETCHED, WPARAM(0), LPARAM(0));
                }
                let _ = InvalidateRect(window, None, false);
            }
        });
    }

    /// Puts the downloaded version in place and starts it.
    fn install(&self) {
        match update::install() {
            Ok(()) => crate::restart_updated(),
            Err(e) => {
                crate::log(&format!("Update: {e}"));
                *self.news.lock().unwrap() = (News::Unknown, "Could not replace Crust.exe in its folder.".into());
                self.redraw();
            }
        }
    }

    fn redraw(&self) {
        let _ = unsafe { InvalidateRect(Some(self.window), None, false) };
    }

    fn paint(&self) {
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let screen = BeginPaint(self.window, &mut paint);
            // Drawn off screen first, so it does not flicker.
            let (width, height) = self.size.get();
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0) else {
                let _ = DeleteDC(dc);
                let _ = EndPaint(self.window, &paint);
                return;
            };
            let old = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            let old_font = SelectObject(dc, self.fonts.borrow()[0].into());
            let mut graphics = std::ptr::null_mut();
            GdipCreateFromHDC(dc, &mut graphics);
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
            Painter { form: self, at: self.layout(), dc, graphics }.paint();
            GdipDeleteGraphics(graphics);
            if self.glass {
                let _ = GdiFlush();
                let (pictures, radius) = (self.picture_areas(), 7 * self.dpi.get() / 96);
                let pixels = std::slice::from_raw_parts_mut(pixels as *mut u32, (width * height) as usize);
                crate::glass::soften(pixels, width as usize, |x, y| pictures.iter().any(|(rows, p)| rows.contains(&y) && (p.left..p.right).contains(&x) && inside(p, radius, x, y)));
            }
            let _ = BitBlt(screen, 0, 0, width, height, Some(dc), 0, 0, SRCCOPY);
            SelectObject(dc, old_font);
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            let _ = EndPaint(self.window, &paint);
        }
    }

    /// Where pictures of clips are in pixels, with the rows that are visible. Their dark parts must not let the blur through.
    fn picture_areas(&self) -> Vec<(std::ops::Range<i32>, RECT)> {
        if !self.is_gallery() {
            return Vec::new();
        }
        let at = self.layout();
        let dpi = self.dpi.get();
        let px = |n: i32| n * dpi / 96;
        let cards = (0..self.clips.borrow().len()).map(|n| at.card(n));
        let areas = cards.map(|[l, t, r, b]| {
            let bottom = b - CAPTION;
            (px(t.max(HEADER_HEIGHT))..px(bottom.min(at.bottom())), RECT { left: px(l), top: px(t), right: px(r), bottom: px(bottom) })
        });
        areas.filter(|a| !a.0.is_empty()).collect()
    }

    /// Mouse position in unscaled units.
    fn point(&self, lparam: LPARAM) -> (i32, i32) {
        let (x, y) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
        let dpi = self.dpi.get();
        (x * 96 / dpi, y * 96 / dpi)
    }

    fn right_click(&self, point: (i32, i32)) {
        if !self.is_gallery() {
            return;
        }
        if let Some((Play(n) | ForDiscord(n) | Delete(n) | DeleteCopy(n), _)) = self.hit(point) {
            let clip = self.clips.borrow()[n].clone();
            crate::report::show_in_folder(&clip);
        }
    }

    fn mouse_down(&self, (x, y): (i32, i32)) {
        self.keyboard.set(false);
        self.rest_on(None);
        self.listening.set(None);
        let hit = self.hit((x, y));
        self.focus.set(hit.map(|h| h.0));
        self.redraw();
        if hit.is_none() {
            self.deleting.set(None);
        }
        match hit {
            Some((item @ (Length | Bitrate | MicVolume | PcVolume | OwnVolume), _)) => {
                self.dragging.set(Some(item));
                let track = self.layout().track(item);
                self.draft.borrow_mut().slide(item, x, track);
                unsafe { SetCapture(self.window) };
            }
            Some((ClipFilter, [l, _, r, _])) => self.step_clip_filter(x > (l + r) / 2),
            Some((item @ (Quality | Resolution | Storage | PcSound | Startup), [l, _, r, _])) => {
                self.draft.borrow_mut().step(item, x > (l + r) / 2);
            }
            Some((item, _)) => self.press(item),
            None => {}
        }
    }

    fn mouse_move(&self, (x, y): (i32, i32)) {
        if let Some(item) = self.dragging.get() {
            let track = self.layout().track(item);
            self.draft.borrow_mut().slide(item, x, track);
            return self.redraw();
        }
        let hover = self.hit((x, y)).map(|h| h.0);
        if self.hover.replace(hover) != hover {
            if self.page.get() == CLIPS {
                // One may have been finished meanwhile.
                self.look_for_copies();
            }
            self.redraw();
        }
        self.rest_on(self.name_at((x, y)));
        // Asks for WM_MOUSELEAVE.
        let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.window, dwHoverTime: 0 };
        let _ = unsafe { TrackMouseEvent(&mut track) };
    }

    fn mouse_up(&self) {
        if let Some(item) = self.dragging.take() {
            let _ = unsafe { ReleaseCapture() };
            if item == OwnVolume {
                // Lets the user hear how loud it is now.
                let volume = self.draft.borrow().config.own_volume;
                std::thread::spawn(move || crate::sound::play(crate::sound::SAVED, volume));
            }
        }
    }

    fn press(&self, item: Item) {
        // Anything but the same clip's bin is a no.
        let deleting = self.deleting.take();
        match item {
            Delete(n) if deleting == Some(n) => {
                let clip = self.clips.borrow()[n].clone();
                if self.page.get() == SCREENSHOTS {
                    *self.error.borrow_mut() = recycle(self.window, &[clip]).err().unwrap_or_default();
                } else {
                    let [game, microphone] = crate::mp4::part_names(&clip);
                    let files = [clip.clone(), crate::small::copy_name(&clip), game, microphone];
                    *self.error.borrow_mut() = recycle(self.window, &files).err().unwrap_or_default();
                }
                self.look_for_clips();
                self.focus.set(None);
            }
            Delete(n) => self.deleting.set(Some(n)),
            // No need to ask, because another one can be made.
            DeleteCopy(n) => {
                let copy = crate::small::copy_name(&self.clips.borrow()[n]);
                *self.error.borrow_mut() = recycle(self.window, &[copy]).err().unwrap_or_default();
                self.look_for_copies();
                self.hover.set(None);
                self.focus.set(None);
            }
            Minimize => {
                let _ = unsafe { ShowWindow(self.window, SW_MINIMIZE) };
            }
            Maximize => {
                let to = if unsafe { IsZoomed(self.window) }.as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
                let _ = unsafe { ShowWindow(self.window, to) };
                // The button moved away from the mouse.
                self.hover.set(None);
            }
            Close => self.close(),
            // Back to what is saved. The window stays open, like after saving.
            Cancel => {
                self.draft.borrow_mut().config = self.original.borrow().clone();
                self.error.borrow_mut().clear();
                self.news.lock().unwrap().1.clear();
                // The button is gone now.
                self.focus.set(None);
                self.hover.set(None);
            }
            Save => self.save(),
            Page(n) => {
                self.page.set(n);
                if n == RECORDING {
                    self.look_for_monitors();
                }
                if n == SOUND {
                    self.look_for_microphones();
                }
                if n == APP {
                    self.look_for_others();
                }
                if self.is_gallery() {
                    self.scroll.set(0);
                    self.look_for_clips();
                }
            }
            Play(n) => {
                let clip = self.clips.borrow()[n].clone();
                crate::open(&clip);
            }
            ForDiscord(n) => {
                let clip = self.clips.borrow()[n].clone();
                if self.page.get() == SCREENSHOTS {
                    match crate::small::to_clipboard(&clip) {
                        Ok(()) => {
                            let volume = self.original.borrow().own_volume;
                            std::thread::spawn(move || crate::sound::play(crate::sound::SAVED, volume));
                            crate::toast::show("Copied screenshot", crate::toast::Look::On, None);
                        }
                        Err(e) => *self.error.borrow_mut() = e.message().to_string(),
                    }
                } else if let Err(e) = crate::start_again(&["small", &clip.display().to_string()]) {
                    *self.error.borrow_mut() = e;
                }
            }
            ClipFilter => self.step_clip_filter(true),
            Folder => {
                let folder = self.original.borrow().output.clone();
                let _ = std::fs::create_dir_all(&folder);
                crate::open(&folder);
            }
            Browse => {
                let current = self.draft.borrow().config.output.clone();
                // An error here also means the user pressed Cancel.
                if let Ok(folder) = pick_folder(self.window, &current) {
                    self.draft.borrow_mut().config.output = folder;
                }
            }
            SaveKey | RecordKey | OnOffKey | DiscordKey | ScreenshotKey | MicKey => {
                self.error.borrow_mut().clear();
                self.listening.set(Some(item));
            }
            MicDevice if !self.draft.borrow().config.mic => {}
            Rate | Monitor | MicDevice => self.choose(item),
            Recorders => self.close_others(),
            Update => self.update(),
            Report => crate::report::open_page(),
            Log => crate::report::show_log(),
            Donate => crate::open("https://ko-fi.com/kleowo".as_ref()),
            _ => self.draft.borrow_mut().step(item, true),
        }
        self.redraw();
    }

    fn key(&self, vk: VIRTUAL_KEY) {
        if let Some(item) = self.listening.get() {
            return self.new_hotkey(item, vk);
        }
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        match (vk, self.focus.get()) {
            (VK_ESCAPE, _) => return self.close(),
            (VK_TAB, focus) => {
                let items: Vec<_> = self.items().into_iter().map(|(i, _)| i).collect();
                let count = items.len();
                let at = focus.and_then(|f| items.iter().position(|i| *i == f));
                let at = match (at, down(VK_SHIFT)) {
                    (None, false) => 0,
                    (None, true) => count - 1,
                    (Some(n), false) => (n + 1) % count,
                    (Some(n), true) => (n + count - 1) % count,
                };
                self.focus.set(Some(items[at]));
                self.keyboard.set(true);
                if let item @ (Play(_) | ForDiscord(_) | Delete(_) | DeleteCopy(_)) = items[at] {
                    // Scrolls to it.
                    let layout = self.layout();
                    let [_, t, _, b] = layout.area(item);
                    let by = (b + GAP - layout.bottom()).max(0).min(t - CLIPS_TOP) + (t - CLIPS_TOP).min(0);
                    self.scroll_to(layout.scroll + by);
                }
            }
            (VK_LEFT | VK_RIGHT, Some(ClipFilter)) => self.step_clip_filter(vk == VK_RIGHT),
            (VK_LEFT | VK_RIGHT, Some(item @ (Length | Quality | Monitor | Resolution | Rate | Bitrate | MicVolume | PcVolume | OwnVolume | MicDevice | Storage | PcSound | Startup))) => {
                self.draft.borrow_mut().step(item, vk == VK_RIGHT)
            }
            (VK_SPACE | VK_RETURN, Some(item @ (Page(_) | Rate | Monitor | MicDevice | Stretch | Hevc | Mouse | Mic | MicFile | DesktopFolder | Auto | AutoUpdate | SaveKey | RecordKey | OnOffKey | DiscordKey | ScreenshotKey | MicKey | Browse | Recorders | Update | Report | Log | Donate | Play(_) | ForDiscord(_) | Delete(_) | DeleteCopy(_) | ClipFilter | Folder | Cancel | Minimize | Maximize | Close | Save))) => {
                return self.press(item);
            }
            (VK_RETURN, _) => return self.save(),
            _ => {}
        }
        self.redraw();
    }

    fn new_hotkey(&self, item: Item, vk: VIRTUAL_KEY) {
        // Wait for the main key while Ctrl, Alt, Shift or the Windows key is held.
        if matches!(vk, VK_CONTROL | VK_MENU | VK_SHIFT | VK_LWIN | VK_RWIN) {
            return;
        }
        let bit = |k: VIRTUAL_KEY, bit: u32| if unsafe { GetKeyState(k.0 as i32) } < 0 { bit } else { 0 };
        if vk != VK_ESCAPE {
            match config::hotkey_from(bit(VK_MENU, 1) | bit(VK_CONTROL, 2) | bit(VK_SHIFT, 4), vk.0 as u32) {
                Ok(key) => {
                    let warning = if key.takes_a_key() { format!("Crust takes {} for itself now. It won't work in games or for typing.", key.text) } else { String::new() };
                    let mut draft = self.draft.borrow_mut();
                    *match item {
                        SaveKey => &mut draft.config.save_key,
                        RecordKey => &mut draft.config.record_key,
                        DiscordKey => &mut draft.config.discord_key,
                        ScreenshotKey => &mut draft.config.screenshot_key,
                        MicKey => &mut draft.config.mic_key,
                        _ => &mut draft.config.on_off_key,
                    } = key;
                    *self.error.borrow_mut() = warning;
                }
                // Keep listening, so another key can be tried right away.
                Err(e) => {
                    *self.error.borrow_mut() = e;
                    return self.redraw();
                }
            }
        }
        self.listening.set(None);
        self.redraw();
    }

    fn check(&self, c: &Config) -> std::result::Result<(), String> {
        // An error is shown on the page where it can be fixed.
        let page = self.page.replace(HOTKEYS);
        let keys = [&c.save_key, &c.record_key, &c.on_off_key, &c.discord_key, &c.screenshot_key, &c.mic_key];
        if (1..keys.len()).any(|i| keys[..i].contains(&keys[i])) {
            return Err("The hotkeys must be different from each other.".into());
        }
        // The last one is not taken without a microphone.
        for Hotkey { text, modifiers, vk } in keys.into_iter().take(if c.mic { 6 } else { 5 }) {
            // The app's own hotkeys are off while this window is open, so a failure means another app.
            unsafe {
                RegisterHotKey(Some(self.window), 1, HOT_KEY_MODIFIERS(*modifiers), *vk)
                    .map_err(|_| format!("{text} is already used by another app. Pick another."))?;
                let _ = UnregisterHotKey(Some(self.window), 1);
            }
        }
        self.page.set(APP);
        std::fs::create_dir_all(&c.output).map_err(|e| format!("Cannot use that folder: {e}"))?;
        self.page.set(page);
        Ok(())
    }

    fn save(&self) {
        let mut config = self.draft.borrow().config.clone();
        // Nothing changed, so there is no reason to clear the replay.
        if !self.changed() {
            return;
        }
        if let Some(size) = self.new_size(&config) {
            config.window_size = size;
        }
        // The hotkey may have changed it meanwhile. One that was just turned on should be heard.
        config.mic_muted = self.original.borrow().mic && MUTED.load(Ordering::Relaxed);
        match self.check(&config).and_then(|()| config::save(&self.file, &config)) {
            // The window stays open, so more can be changed.
            Ok(()) => {
                self.error.borrow_mut().clear();
                self.draft.borrow_mut().config = config.clone();
                self.original.replace(config);
                // The button is gone now.
                self.focus.set(None);
                self.hover.set(None);
                if self.is_gallery() {
                    self.look_for_clips();
                }
                (self.on_done)(true);
            }
            Err(e) => *self.error.borrow_mut() = e,
        }
        self.redraw();
    }

    /// The size to remember, if it changed. Filling the screen is not remembered, also when it is minimized from there.
    fn new_size(&self, c: &Config) -> Option<(u32, u32)> {
        let at = self.layout();
        let size = (at.width as u32, at.height as u32);
        (size != c.window_size && !unsafe { IsZoomed(self.window).as_bool() || IsIconic(self.window).as_bool() }).then_some(size)
    }

    fn update_dpi(&self, new_dpi: i32, suggested: RECT) {
        if new_dpi <= 0 || new_dpi == self.dpi.get() {
            return;
        }
        self.dpi.set(new_dpi);
        let old_fonts = self.fonts.replace(make_fonts(new_dpi));
        unsafe {
            for f in old_fonts {
                let _ = DeleteObject(f.into());
            }
            let _ = SetWindowPos(
                self.window,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        self.pictures.lock().unwrap().clear();
        if self.is_gallery() {
            self.scroll_to(self.scroll.get());
        } else {
            self.redraw();
        }
    }

    fn close(&self) {
        // Only the size, so everything else in the file stays as it was.
        if let Ok(mut c) = config::load(&self.file, false) {
            if let Some(size) = self.new_size(&c) {
                c.window_size = size;
                let _ = config::save(&self.file, &c);
            }
        }
        FORM.set(None);
        unsafe {
            let _ = DestroyWindow(self.window);
            for f in *self.fonts.borrow() {
                let _ = DeleteObject(f.into());
            }
            GdiplusShutdown(self.gdi_plus);
        }
        (self.on_done)(false);
    }
}

/// Moves the files that are there to the Recycle Bin. Windows asks first if the drive has none.
fn recycle(owner: HWND, wanted: &[PathBuf]) -> std::result::Result<(), String> {
    let mut files = Vec::new();
    for file in wanted.iter().filter(|f| f.exists()) {
        files.extend(file.as_os_str().encode_wide());
        files.push(0);
    }
    if files.is_empty() {
        return Ok(());
    }
    files.push(0);
    let mut job = SHFILEOPSTRUCTW {
        hwnd: owner,
        wFunc: FO_DELETE,
        pFrom: windows::core::PCWSTR(files.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    let result = unsafe { SHFileOperationW(&mut job) };
    if result != 0 && !job.fAnyOperationsAborted.as_bool() && wanted[0].exists() {
        return Err("Could not delete it. Close it in other apps and try again.".into());
    }
    Ok(())
}

fn pick_folder(owner: HWND, current: &Path) -> Result<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(current), None) {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(owner))?;
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = name.to_string().unwrap_or_default();
        CoTaskMemFree(Some(name.0 as _));
        Ok(text.into())
    }
}

extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(window, message, wparam, lparam) };
    match message {
        WM_NCCALCSIZE if wparam.0 != 0 => return LRESULT(0),
        // -1 keeps Windows from drawing the hidden frame.
        WM_NCACTIVATE => return unsafe { DefWindowProcW(window, message, wparam, LPARAM(-1)) },
        _ => {}
    }
    let Some(f) = form() else { return default() };
    match message {
        WM_PAINT => f.paint(),
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => f.mouse_down(f.point(lparam)),
        WM_RBUTTONUP => f.right_click(f.point(lparam)),
        WM_MOUSEMOVE => f.mouse_move(f.point(lparam)),
        WM_MOUSELEAVE => {
            f.hover.set(None);
            f.rest_on(None);
            f.redraw();
        }
        WM_MOUSEWHEEL => {
            f.hover.set(None);
            f.scroll_to(f.scroll.get() - (wparam.0 >> 16) as i16 as i32 * 80 / 120);
        }
        WM_TIMER if wparam.0 == CLOSED => {
            let _ = unsafe { KillTimer(Some(window), CLOSED) };
            f.others_closed();
            f.redraw();
        }
        WM_TIMER => {
            let _ = unsafe { KillTimer(Some(window), 1) };
            f.resting.set((f.resting.get().0, true));
            f.redraw();
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => f.mouse_up(),
        WM_KEYDOWN => {
            f.rest_on(None);
            f.key(VIRTUAL_KEY(wparam.0 as u16))
        }
        // Alt combinations and F10 arrive here. Alt+F4 still closes the window otherwise.
        WM_SYSKEYDOWN if f.listening.get().is_some() => f.key(VIRTUAL_KEY(wparam.0 as u16)),
        // PrintScreen only fires WM_KEYUP / WM_SYSKEYUP in Win32.
        WM_KEYUP | WM_SYSKEYUP if f.listening.get().is_some() && VIRTUAL_KEY(wparam.0 as u16) == VK_SNAPSHOT => f.key(VK_SNAPSHOT),
        WM_ACTIVATE => {
            let active = wparam.0 & 0xFFFF != 0;
            (f.on_active)(active);
            // Something may have been plugged in meanwhile.
            if active && f.page.get() == RECORDING {
                f.look_for_monitors();
                f.redraw();
            }
            if active && f.page.get() == SOUND {
                f.look_for_microphones();
                f.redraw();
            }
            if active && f.page.get() == APP {
                f.look_for_others();
                f.redraw();
            }
            // A clip or screenshot may have been saved or deleted meanwhile.
            if active && f.is_gallery() {
                f.look_for_clips();
            }
            return default();
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as i32;
            let suggested = unsafe { *(lparam.0 as *const RECT) };
            f.update_dpi(new_dpi, suggested);
        }
        WM_KILLFOCUS => {
            f.listening.set(None);
            f.redraw();
        }
        WM_SIZE if wparam.0 as u32 != SIZE_MINIMIZED => {
            f.size.set((lparam.0 as u16 as i32, (lparam.0 >> 16) as u16 as i32));
            f.scroll_to(f.scroll.get());
            f.redraw();
        }
        WM_GETMINMAXINFO => {
            let limits = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let dpi = f.dpi.get();
            limits.ptMinTrackSize = POINT { x: MIN.0 * dpi / 96, y: MIN.1 * dpi / 96 };
            // Without this a full window would cover the taskbar.
            let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if unsafe { GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen) }.as_bool() {
                let (all, work) = (screen.rcMonitor, screen.rcWork);
                limits.ptMaxPosition = POINT { x: work.left - all.left, y: work.top - all.top };
                limits.ptMaxSize = POINT { x: work.right - work.left, y: work.bottom - work.top };
            }
        }
        // The edges resize the window. The header moves it, except for its buttons.
        WM_NCHITTEST => {
            let mut corner = RECT::default();
            let _ = unsafe { GetWindowRect(window, &mut corner) };
            let (x, y) = (lparam.0 as i16 as i32 - corner.left, (lparam.0 >> 16) as i16 as i32 - corner.top);
            let full = unsafe { IsZoomed(window) }.as_bool();
            let dpi = f.dpi.get();
            let edge = if full { 0 } else { EDGE * dpi / 96 };
            let (left, right) = (x < edge, x >= corner.right - corner.left - edge);
            let (top, bottom) = (y < edge, y >= corner.bottom - corner.top - edge);
            let side = match (left, right, top, bottom) {
                (true, _, true, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, true, _, true) => HTBOTTOMRIGHT,
                (true, ..) => HTLEFT,
                (_, true, ..) => HTRIGHT,
                (_, _, true, _) => HTTOP,
                (_, _, _, true) => HTBOTTOM,
                _ => 0,
            };
            if side != 0 {
                return LRESULT(side as isize);
            }
            let point = (x * 96 / dpi, y * 96 / dpi);
            let header = point.1 < HEADER_HEIGHT && f.hit(point).is_none();
            return LRESULT(if header { HTCAPTION } else { HTCLIENT } as isize);
        }
        WM_FETCHED => f.install(),
        WM_CLOSE => f.close(),
        _ => return default(),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_corners_are_cut_off() {
        let area = RECT { left: 10, top: 10, right: 50, bottom: 40 };
        for (x, y) in [(10, 10), (49, 10), (10, 39), (49, 39)] {
            assert!(!inside(&area, 7, x, y));
        }
        for (x, y) in [(10, 20), (30, 10), (49, 25), (13, 13), (30, 39)] {
            assert!(inside(&area, 7, x, y));
        }
    }

    #[test]
    fn every_setting_is_explained_at_its_own_name() {
        for (width, height) in [MIN, (WIDTH, HEIGHT), (1400, 900)] {
            let at = Layout { width, height, scroll: 0, footer: false };
            for page in [RECORDING, SOUND, HOTKEYS, APP, HELP] {
                let items: Vec<_> = ITEMS.iter().filter(|(i, p, _)| *p == page && *i != Update).map(|i| i.0).collect();
                let areas: Vec<_> = items.iter().flat_map(|i| [at.name_area(*i), at.area(*i)]).collect();
                assert!(items.iter().all(|i| about(*i).is_some()));
                for (n, a) in areas.iter().enumerate() {
                    assert!(a[0] < a[2] && a[1] < a[3], "{:?}", items[n / 2]);
                    for b in &areas[..n] {
                        assert!(a[0] >= b[2] || b[0] >= a[2] || a[1] >= b[3] || b[1] >= a[3], "{:?} overlaps", items[n / 2]);
                    }
                }
            }
        }
    }

    const NORMAL: Layout = Layout { width: WIDTH, height: HEIGHT, scroll: 0, footer: true };

    #[test]
    fn clip_names_split_into_game_and_time() {
        let read = |name| name_and_time(name, (2027, 1, 1));
        assert_eq!(read("My Game 2027-01-01 08-36-38"), Some(("My Game", "Today  08:36".into())));
        assert_eq!(read("My Game 2026-12-31 08-36-38"), Some(("My Game", "Yesterday  08:36".into())));
        assert_eq!(read("My Game 2026-12-28 08-36-38"), Some(("My Game", "Dec 28, 2026  08:36".into())));
        for renamed in ["my best ace", "ace", "a 2026-00-10 08-36-38", "a 2026-13-10 08-36-38", "a b-c-d 1-2-3", ""] {
            assert_eq!(read(renamed), None, "{renamed}");
        }
        assert_eq!(days((2028, 3, 1)) - days((2028, 2, 28)), 2);
        assert_eq!(days((2027, 3, 1)) - days((2027, 2, 28)), 1);
    }

    #[test]
    fn formats_clip_sizes_and_extracts_game_folder() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1500), "1 KB");
        assert_eq!(format_size(25 * 1024 * 1024), "25 MB");
        assert_eq!(format_size(1536 * 1024 * 1024), "1.5 GB");
        let root = Path::new("X:\\clips");
        assert_eq!(clip_game(root, Path::new("X:\\clips\\VALORANT\\a.mp4")).as_deref(), Some("VALORANT"));
        assert_eq!(clip_game(root, Path::new("X:\\clips\\Replay.mp4")), None);
    }

    fn draft() -> Draft {
        let key = |vk| config::hotkey_from(2, vk).unwrap();
        Draft::new(&Config {
            replay_seconds: 60,
            bitrate_mbps: 26,
            fps: Some(60),
            monitor: String::new(),
            video_size: Some((1920, 1080)),
            stretch: true,
            hevc: false,
            mouse: true,
            drive: false,
            pc_sound: true,
            game_only: false,
            discord_sound: false,
            pc_volume: 100,
            mic: false,
            mic_muted: false,
            mic_volume: 100,
            mic_device: String::new(),
            mic_file: false,
            own_volume: 100,
            save_key: key(0x46),
            record_key: key(0x78),
            on_off_key: key(0x77),
            discord_key: key(0x76),
            screenshot_key: key(0x7A),
            mic_key: key(0x75),
            autostart: false,
            autostart_on: false,
            auto_on_off: false,
            auto_update: true,
            recording_indicator: false,
            priority_boost: false,
            include_games: Vec::new(),
            exclude_apps: Vec::new(),
            output: "X:\\clips".into(),
            desktop_folder: false,
            window_size: (620, 608),
        })
    }

    #[test]
    fn arrows_go_to_the_nearest_choice_and_stop_at_the_ends() {
        let mut d = draft();
        assert_eq!(d.label(Quality), "Custom");
        d.step(Quality, true);
        assert_eq!((d.config.bitrate_mbps, d.label(Quality)), (28, "High".into()));
        d.step(Quality, false);
        assert_eq!(d.config.bitrate_mbps, 20);
        for _ in 0..5 {
            d.step(Rate, true);
        }
        assert_eq!(d.config.fps, Some(144));
        for _ in 0..10 {
            d.step(Rate, false);
        }
        assert_eq!((d.config.fps, d.label(Rate)), (None, "Match Hz".into()));
    }

    #[test]
    fn resolutions_run_from_in_game_to_4k() {
        let mut d = draft();
        d.config.video_size = None;
        let mut names = vec![d.label(Resolution)];
        for _ in 0..5 {
            d.step(Resolution, true);
            names.push(d.label(Resolution));
        }
        assert_eq!(names, ["In-game", "720p", "1080p", "1440p", "4K", "4K"]);
    }

    #[test]
    fn stretch_works_with_every_fixed_size() {
        let mut d = draft();
        d.config.video_size = Some((3840, 2160));
        d.step(Stretch, true);
        assert!(!d.config.stretch);
        d.config.video_size = None;
        d.step(Stretch, true);
        assert!(!d.config.stretch, "not used with In-game");
    }

    #[test]
    fn sliders_stay_in_range() {
        let mut d = draft();
        for (item, range) in [(Length, config::SECONDS), (Bitrate, BITRATES)] {
            let (left, right) = NORMAL.track(item);
            for (x, value) in [(-500, range.start()), (left, range.start()), (right, range.end()), (9999, range.end())] {
                d.slide(item, x, (left, right));
                assert_eq!(if item == Length { d.config.replay_seconds } else { d.config.bitrate_mbps }, *value);
            }
        }
        d.slide(Length, 9999, (0, 100));
        d.step(Length, true);
        assert_eq!(d.label(Length), "20:00");
        let (left, right) = NORMAL.track(Length);
        for x in left..right {
            d.slide(Length, x, (left, right));
            assert_eq!(d.config.replay_seconds % 5, 0);
        }
    }

    #[test]
    fn microphones_start_with_the_windows_default() {
        let mut d = draft();
        d.microphones = vec![("1".into(), "One".into()), ("2".into(), "Two".into())];
        d.step(MicDevice, true);
        assert_eq!(d.label(MicDevice), "Windows default", "the microphone is off");
        d.config.mic = true;
        let names = [true, true, true, false, false, false].map(|up| {
            d.step(MicDevice, up);
            d.label(MicDevice)
        });
        assert_eq!(names, ["One", "Two", "Two", "One", "Windows default", "Windows default"]);
        d.config.mic_device = "gone".into();
        assert_eq!(d.label(MicDevice), "Not plugged in");
        d.step(MicDevice, true);
        assert_eq!(d.label(MicDevice), "One");
    }

    #[test]
    fn pc_sound_goes_from_everything_to_off() {
        let mut d = draft();
        let seen = [true, true, true, true, false, false, false, false].map(|up| {
            d.step(PcSound, up);
            (d.label(PcSound), d.config.pc_sound, d.config.game_only, d.config.discord_sound)
        });
        let [all, discord, game, off] = [
            ("Everything".into(), true, false, false),
            ("Game + Discord".into(), true, true, true),
            ("Game only".into(), true, true, false),
            ("Off".into(), false, false, false),
        ];
        assert_eq!(seen, [discord.clone(), game.clone(), off.clone(), off, game, discord, all.clone(), all]);
    }

    #[test]
    fn windows_can_start_it_on_or_off() {
        let mut d = draft();
        let seen = [true, true, true, false, false, false].map(|up| {
            d.step(Startup, up);
            (d.label(Startup), d.config.autostart, d.config.autostart_on)
        });
        let [no, off, on] = [("No".into(), false, false), ("Turned off".into(), true, false), ("Turned on".into(), true, true)];
        assert_eq!(seen, [off.clone(), on.clone(), on, off, no.clone(), no]);
        d.config.pc_sound = false;
        d.slide(PcVolume, 0, (0, 100));
        assert_eq!(d.label(PcVolume), "100%", "nothing is recorded");
        d.config.pc_sound = true;
        d.slide(PcVolume, 9999, (0, 100));
        assert_eq!(d.label(PcVolume), "200%");
    }

    #[test]
    fn lists_start_with_the_one_chosen_in_windows() {
        let mut d = draft();
        d.monitors = vec![("1".into(), "One".into())];
        let (all, current) = d.choices(Monitor);
        assert_eq!(
            all,
            [("", "Main monitor"), ("auto", "Active game"), ("game", "Game window"), ("1", "One")]
                .map(|(id, name)| (id.into(), name.into()))
        );
        assert_eq!(current, "");
        d.choose(Monitor, "1");
        assert_eq!((d.label(Monitor), d.label(MicDevice)), ("One".into(), "Windows default".into()));
        assert_eq!(d.choices(MicDevice).0.len(), 1);
        assert_eq!(d.choices(Rate).1, "60");
        d.choose(Rate, "45");
        assert_eq!((d.config.fps, d.label(Rate)), (Some(45), "45 FPS".into()));
        d.choose(Rate, "auto");
        assert_eq!((d.config.fps, d.label(Rate)), (None, "Match Hz".into()));
    }

    #[test]
    fn microphone_volume_needs_the_microphone_on() {
        let mut d = draft();
        d.slide(MicVolume, 9999, (0, 100));
        assert_eq!(d.label(MicVolume), "100%");
        d.step(Mic, true);
        d.slide(MicVolume, 9999, (0, 100));
        d.step(MicVolume, true);
        assert_eq!(d.label(MicVolume), "300%");
        d.slide(MicVolume, 0, (0, 100));
        assert_eq!(d.label(MicVolume), "0%");
        d.slide(OwnVolume, 52, (0, 100));
        assert_eq!(d.label(OwnVolume), "50%");
        d.slide(OwnVolume, 0, (0, 100));
        assert_eq!(d.label(OwnVolume), "Off");
    }

    #[test]
    fn controls_do_not_overlap() {
        for (width, height) in [MIN, (WIDTH, HEIGHT), (751, 608), (1100, 900), (2560, 1400)] {
            let at = Layout { width, height, ..NORMAL };
            let mut items: Vec<_> = ITEMS.iter().map(|(i, p, _)| (*i, *p, at.area(*i))).collect();
            // The icons are on top of their own card, so the cards are checked apart.
            items.extend((0..6).flat_map(|n| [ForDiscord(n), Delete(n), DeleteCopy(n)]).map(|i| (i, ALL + 1, at.area(i))));
            items.extend((0..6).map(|n| (Play(n), ALL + 2, at.area(Play(n)))));
            for (n, (a, page, [l, t, r, b])) in items.iter().enumerate() {
                assert!(*l >= 0 && *t >= 0 && l < r && t < b && *r <= width && (*page > ALL || *b <= height), "{a:?}");
                for (c, page2, [l2, t2, r2, b2]) in &items[n + 1..] {
                    let apart = page != page2 && (*page != ALL && *page2 != ALL || *page2 > ALL);
                    assert!(apart || r <= l2 || r2 <= l || b <= t2 || b2 <= t, "{a:?} overlaps {c:?} at {width}x{height}");
                }
            }
            for (i, page, [l, t, r, b]) in items.iter().filter(|i| i.1 < ALL && !matches!(i.0, Folder | ClipFilter)) {
                let inside = PAGES[*page].1.iter().any(|(_, rows)| rows.windows(2).any(|w| w[0] < *t && *b < w[1]));
                assert!(inside && *l >= LEFT + INSET && *r <= at.right() - INSET, "{i:?} is not in a row");
            }
            // The last clip can be scrolled into view.
            let end = Layout { scroll: at.max_scroll(50), ..at };
            assert!(end.card(49)[3] <= end.bottom());
        }
    }
}
