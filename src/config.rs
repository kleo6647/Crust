use std::path::{Path, PathBuf};

pub const SECONDS: std::ops::RangeInclusive<u32> = 5..=1200;
/// In percent. Quiet microphones need more than 100.
pub const MIC_VOLUMES: std::ops::RangeInclusive<u32> = 0..=300;
/// In percent.
pub const OWN_VOLUMES: std::ops::RangeInclusive<u32> = 0..=100;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub replay_seconds: u32,
    pub bitrate_mbps: u32,
    pub fps: u32,
    /// None keeps the screen's own size.
    pub video_size: Option<(u32, u32)>,
    /// Off keeps the game's shape and adds black bars.
    pub stretch: bool,
    /// Takes a third less memory and space, but some players cannot open it.
    pub hevc: bool,
    /// Keeps the replay on the drive of the output folder instead of in memory.
    pub drive: bool,
    /// Leaves other apps, such as a voice chat, out while a game is running.
    pub game_only: bool,
    pub mic: bool,
    pub mic_volume: u32,
    /// The id Windows gives the microphone. Empty is the one chosen in Windows.
    pub mic_device: String,
    /// Also saves the game and the microphone as sound files of their own, for editing.
    pub mic_file: bool,
    /// Of the sounds Crust itself makes.
    pub own_volume: u32,
    pub save_key: Hotkey,
    pub record_key: Hotkey,
    pub on_off_key: Hotkey,
    pub discord_key: Hotkey,
    /// Starts off and without the settings window.
    pub autostart: bool,
    /// Turns on when a game opens and off when it closes.
    pub auto_on_off: bool,
    /// Makes clips of the best moments after every match of VALORANT.
    pub valorant: bool,
    pub moments: Moments,
    pub output: PathBuf,
    /// How big the settings window is. The window itself keeps it inside the screen.
    pub window_size: (u32, u32),
}

/// What is worth a clip in VALORANT.
#[derive(Debug, Clone, PartialEq)]
pub struct Moments {
    /// This many kills in a round, or more. 0 is never.
    pub kills: u32,
    pub clutch: bool,
    pub knife: bool,
    pub first_blood: bool,
    pub thrifty: bool,
    pub flawless: bool,
    pub death: bool,
    pub assist: bool,
    /// Also in modes without rounds.
    pub deathmatch: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hotkey {
    pub text: String,
    pub modifiers: u32,
    pub vk: u32,
}

/// Reads the config, creating it on first run. no_chip picks lighter settings for that first run.
pub fn load(path: &Path, no_chip: bool) -> Result<Config, String> {
    if !path.exists() {
        let mut first = defaults(folder_of(path));
        if no_chip {
            (first.bitrate_mbps, first.fps, first.video_size) = (10, 30, Some((1280, 720)));
        }
        save(path, &first)?;
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    parse(&text, folder_of(path)).map_err(|e| format!("{e}\n\nFix config.txt, or delete it to go back to the defaults."))
}

pub fn save(path: &Path, config: &Config) -> Result<(), String> {
    std::fs::write(path, to_text(config, folder_of(path))).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

fn folder_of(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

fn defaults(base: &Path) -> Config {
    Config {
        replay_seconds: 60,
        bitrate_mbps: 20,
        fps: 60,
        video_size: Some((1920, 1080)),
        stretch: true,
        hevc: false,
        drive: false,
        game_only: false,
        // Recording a voice is something to choose.
        mic: false,
        mic_volume: 100,
        mic_device: String::new(),
        mic_file: false,
        own_volume: 100,
        save_key: hotkey_from(2, 0x79).unwrap(),
        record_key: hotkey_from(2, 0x78).unwrap(),
        on_off_key: hotkey_from(2, 0x77).unwrap(),
        discord_key: hotkey_from(2, 0x76).unwrap(),
        autostart: false,
        auto_on_off: false,
        // It asks Riot about the match, so it is something to choose.
        valorant: false,
        moments: Moments { kills: 3, clutch: true, knife: true, first_blood: false, thrifty: true, flawless: false, death: false, assist: false, deathmatch: false },
        output: base.join("Recordings"),
        window_size: (620, 528),
    }
}

fn to_text(c: &Config, base: &Path) -> String {
    let size = c.video_size.map_or("screen".into(), |(w, h)| format!("{w}x{h}"));
    // Folders next to the app stay relative, so the app can be moved.
    let output = match c.output.strip_prefix(base) {
        Ok(p) if p.as_os_str().is_empty() => Path::new("."),
        Ok(p) => p,
        Err(_) => &c.output,
    };
    format!(
        "# Written by the settings window. Right-click the Crust icon near the clock, then Settings.\n\
         replay_seconds = {}\nbitrate_mbps = {}\nfps = {}\nvideo_size = {size}\nstretch = {}\nhevc = {}\nreplay_in = {}\ngame_sound_only = {}\nmic = {}\nmic_volume = {}\nmic_device = {}\nmic_own_file = {}\ncrust_volume = {}\n\
         save_replay_key = {}\nrecord_key = {}\non_off_key = {}\ndiscord_copy_key = {}\nstart_with_windows = {}\nauto_on_off = {}\n\
         valorant_clips = {}\nvalorant_kills = {}\nvalorant_clutch = {}\nvalorant_knife = {}\nvalorant_first_blood = {}\nvalorant_thrifty = {}\nvalorant_flawless = {}\nvalorant_death = {}\nvalorant_assist = {}\nvalorant_deathmatch = {}\noutput_folder = {}\nsettings_window_size = {}x{}\n",
        c.replay_seconds,
        c.bitrate_mbps,
        c.fps,
        if c.stretch { "on" } else { "off" },
        if c.hevc { "on" } else { "off" },
        if c.drive { "drive" } else { "ram" },
        if c.game_only { "on" } else { "off" },
        if c.mic { "on" } else { "off" },
        c.mic_volume,
        c.mic_device,
        if c.mic_file { "on" } else { "off" },
        c.own_volume,
        c.save_key.text,
        c.record_key.text,
        c.on_off_key.text,
        c.discord_key.text,
        if c.autostart { "on" } else { "off" },
        if c.auto_on_off { "on" } else { "off" },
        if c.valorant { "on" } else { "off" },
        c.moments.kills,
        if c.moments.clutch { "on" } else { "off" },
        if c.moments.knife { "on" } else { "off" },
        if c.moments.first_blood { "on" } else { "off" },
        if c.moments.thrifty { "on" } else { "off" },
        if c.moments.flawless { "on" } else { "off" },
        if c.moments.death { "on" } else { "off" },
        if c.moments.assist { "on" } else { "off" },
        if c.moments.deathmatch { "on" } else { "off" },
        output.display(),
        c.window_size.0,
        c.window_size.1
    )
}

fn parse(text: &str, base: &Path) -> Result<Config, String> {
    let mut c = defaults(base);
    // Notepad may save a byte order mark.
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(format!("Bad line in config.txt: {line}"))?;
        let (key, value) = (key.trim(), value.trim());
        let number = |min: u32, max: u32| match value.parse::<u32>() {
            Ok(n) if (min..=max).contains(&n) => Ok(n),
            _ => Err(format!("{key} must be a whole number from {min} to {max}")),
        };
        let switch = || match value {
            "on" => Ok(true),
            "off" => Ok(false),
            _ => Err(format!("{key} must be on or off")),
        };
        match key {
            "replay_seconds" => c.replay_seconds = number(*SECONDS.start(), *SECONDS.end())?,
            "bitrate_mbps" => c.bitrate_mbps = number(1, 150)?,
            "fps" => c.fps = number(10, 240)?,
            "video_size" => c.video_size = parse_size(value)?,
            "stretch" => c.stretch = switch()?,
            "hevc" => c.hevc = switch()?,
            "replay_in" => {
                c.drive = match value {
                    "drive" => true,
                    "ram" => false,
                    _ => return Err("replay_in must be ram or drive".into()),
                }
            }
            "game_sound_only" => c.game_only = switch()?,
            "mic" => c.mic = switch()?,
            "mic_volume" => c.mic_volume = number(*MIC_VOLUMES.start(), *MIC_VOLUMES.end())?,
            "mic_device" => c.mic_device = value.into(),
            "mic_own_file" => c.mic_file = switch()?,
            "crust_volume" => c.own_volume = number(*OWN_VOLUMES.start(), *OWN_VOLUMES.end())?,
            "save_replay_key" => c.save_key = parse_hotkey(value)?,
            "record_key" => c.record_key = parse_hotkey(value)?,
            "on_off_key" => c.on_off_key = parse_hotkey(value)?,
            "discord_copy_key" => c.discord_key = parse_hotkey(value)?,
            "start_with_windows" => c.autostart = switch()?,
            "auto_on_off" => c.auto_on_off = switch()?,
            "valorant_clips" => c.valorant = switch()?,
            "valorant_kills" => c.moments.kills = number(0, 5)?,
            "valorant_clutch" => c.moments.clutch = switch()?,
            "valorant_knife" => c.moments.knife = switch()?,
            "valorant_first_blood" => c.moments.first_blood = switch()?,
            "valorant_thrifty" => c.moments.thrifty = switch()?,
            "valorant_flawless" => c.moments.flawless = switch()?,
            "valorant_death" => c.moments.death = switch()?,
            "valorant_assist" => c.moments.assist = switch()?,
            "valorant_deathmatch" => c.moments.deathmatch = switch()?,
            "output_folder" if !value.is_empty() => c.output = base.join(value),
            "settings_window_size" => {
                // Not worth stopping the app for, so anything else means the normal size.
                let size = value.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                c.window_size = size.unwrap_or(c.window_size);
            }
            _ => return Err(format!("Unknown setting in config.txt: {line}")),
        }
    }
    Ok(c)
}

fn parse_size(text: &str) -> Result<Option<(u32, u32)>, String> {
    if text.eq_ignore_ascii_case("screen") {
        return Ok(None);
    }
    // H.264 needs even sizes, and graphics card encoders stop at 4096.
    let side = |s: &str| s.trim().parse::<u32>().ok().filter(|n| n % 2 == 0 && (256..=4096).contains(n));
    let size = text.split_once(['x', 'X']).and_then(|(w, h)| Some((side(w)?, side(h)?)));
    size.map(Some).ok_or(format!("video_size must be like 1920x1080 or screen, not {text}"))
}

fn parse_hotkey(text: &str) -> Result<Hotkey, String> {
    let bad = || format!("Unknown hotkey: {text}. Use something like Ctrl+F10 or Ctrl+Shift+S");
    let (mut modifiers, mut vk) = (0, None);
    for part in text.split('+').map(|p| p.trim().to_ascii_uppercase()) {
        match part.as_str() {
            "ALT" => modifiers |= 1,
            "CTRL" => modifiers |= 2,
            "SHIFT" => modifiers |= 4,
            _ if vk.is_some() => return Err(bad()),
            p if p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric() => vk = Some(p.as_bytes()[0] as u32),
            p => match p.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
                Some(n @ 1..=24) => vk = Some(0x6F + n),
                _ => return Err(bad()),
            },
        }
    }
    hotkey_from(modifiers, vk.ok_or_else(bad)?)
}

/// `modifiers` uses the RegisterHotKey bits: 1 Alt, 2 Ctrl, 4 Shift.
pub fn hotkey_from(modifiers: u32, vk: u32) -> Result<Hotkey, String> {
    let name = match vk {
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        _ => return Err("Hotkeys can use letters, numbers and F1 to F24.".into()),
    };
    if vk < 0x70 && modifiers & 3 == 0 {
        // It would stop that key from typing in every app.
        return Err(format!("Add Ctrl or Alt to {name}, or you could not type it anymore."));
    }
    let mut text = String::new();
    for (bit, word) in [(2, "Ctrl+"), (1, "Alt+"), (4, "Shift+")] {
        if modifiers & bit != 0 {
            text += word;
        }
    }
    Ok(Hotkey { text: text + &name, modifiers, vk })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_read_back_the_same() {
        let base = Path::new("X:\\app");
        let mut c = defaults(base);
        assert_eq!(parse(&to_text(&c, base), base), Ok(c.clone()));
        c.video_size = None;
        c.stretch = false;
        c.hevc = true;
        c.drive = true;
        c.mic = true;
        c.mic_volume = 250;
        c.game_only = true;
        c.mic_file = true;
        c.own_volume = 35;
        c.mic_device = "{0.0.1.00000000}.{22e123ab-b54f}".into();
        c.autostart = true;
        c.auto_on_off = true;
        c.valorant = true;
        c.moments = Moments { kills: 0, clutch: false, knife: false, first_blood: true, thrifty: false, flawless: true, death: true, assist: true, deathmatch: true };
        c.window_size = (900, 700);
        c.save_key = hotkey_from(6, 0x46).unwrap();
        c.on_off_key = hotkey_from(3, 0x4F).unwrap();
        c.discord_key = hotkey_from(3, 0x44).unwrap();
        for output in ["X:\\app", "X:\\app\\My Clips", "E:\\Clips"] {
            c.output = output.into();
            // Compared as text, because "X:\app\." and "X:\app" are the same folder.
            let read = parse(&to_text(&c, base), base).unwrap();
            assert_eq!(to_text(&read, base), to_text(&c, base));
        }
    }

    #[test]
    fn rejects_bad_values() {
        for bad in ["fps = 0", "stretch = maybe", "mic = yes", "replay_in = on", "mic_volume = 301", "fps = abc", "nonsense", "typo_key = 1", "valorant_kills = 6", "record_key = Ctrl+", "record_key = F", "record_key = Shift+F", "record_key = A+B"] {
            assert!(parse(bad, Path::new(".")).is_err(), "{bad}");
        }
    }

    #[test]
    fn video_sizes() {
        assert_eq!(parse_size("1280x720"), Ok(Some((1280, 720))));
        assert_eq!(parse_size("screen"), Ok(None));
        for bad in ["1920", "1921x1080", "0x0", "9999x9999", "x"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hotkeys() {
        let k = parse_hotkey("Ctrl + shift+F10").unwrap();
        assert_eq!((k.modifiers, k.vk), (6, 0x79));
        assert_eq!(parse_hotkey("Alt+s").unwrap().vk, b'S' as u32);
    }

    #[test]
    fn absolute_output_folder_wins() {
        let c = parse("\u{feff}output_folder = E:\\Clips", Path::new("D:\\app")).unwrap();
        assert_eq!(c.output, Path::new("E:\\Clips"));
    }
}
