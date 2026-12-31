//! Clips of the best moments in VALORANT. The game's own log tells when a match and its rounds start and end. The video of the
//! match is kept on the drive meanwhile. After it, Riot is asked who killed whom and when, the way the game itself does for its
//! career page, and the moments are cut out. Nothing touches the game: it only reads the log and asks the Riot Client who is signed in.

use crate::buffer::{Event, Frame, Packet, SECOND, Shared, Snapshot, VideoFormat};
use crate::config::{Config, Moments};
use crate::drive::{Place, Writer};
use crate::{log, mp4, now, others};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Data::Json::JsonObject;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::core::HSTRING;

const GAME: &str = "valorant-win64-shipping.exe";
/// Modes without rounds, as the game calls them: Deathmatch, Team Deathmatch and Escalation.
const NO_ROUNDS: [&str; 3] = ["Deathmatch", "HURM", "GunGame"];
const RANGE: &str = "ShootingRange";
/// Kept before and after a moment.
const AROUND: i64 = 10 * SECOND;
/// Without rounds, kills with less than this in between count together. Half of it is kept around them, so clips never overlap.
const STREAK: i64 = 10 * SECOND;
/// The next round begins this long after one is won. The log only tells the first.
const CELEBRATION: i64 = 7 * SECOND;
/// After the end, the last moment still needs its `AROUND`. The game leaves the match by itself around then.
const AFTER_MATCH: i64 = 13 * SECOND;
/// A mode that had no round until then has none.
const FIRST_ROUND: i64 = 30 * 60 * SECOND;
/// Keeping a match stops when the drive has less than this left.
const LEAST_SPACE: u64 = 5 << 30;
/// Seconds to wait before each time Riot is asked. It needs a moment to count a match.
const TRIES: [u64; 7] = [2, 5, 10, 20, 20, 20, 20];
/// What the game says about the PC, as Riot wants it. The same for everyone.
const PLATFORM: &str = "eyJwbGF0Zm9ybVR5cGUiOiJQQyIsInBsYXRmb3JtT1MiOiJXaW5kb3dzIiwicGxhdGZvcm1PU1ZlcnNpb24iOiIxMC4wLjE5MDQyLjEuMjU2LjY0Yml0IiwicGxhdGZvcm1DaGlwc2V0IjoiVW5rbm93biJ9";

/// When a round was played: from when the barriers dropped until the next one began. In 100 ns units of the PC's clock, UTC.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Round {
    start: i64,
    end: Option<i64>,
}

#[derive(Clone, Default, Debug)]
struct Match {
    id: String,
    began: i64,
    rounds: BTreeMap<u32, Round>,
    /// When the game last let the players go. It does that at the start of the buy phase and again at its end.
    start: Option<i64>,
    /// Set when somebody won.
    ended: Option<i64>,
    /// A mode like Deathmatch.
    no_rounds: bool,
}

impl Match {
    fn end_round(&mut self, n: u32, end: Option<i64>) {
        if let Some(start) = self.start.take() {
            self.rounds.insert(n, Round { start, end });
        }
    }

    /// The round that never ended in the log.
    fn end_last_round(&mut self) {
        let next = self.rounds.last_key_value().map_or(0, |(n, _)| n + 1);
        self.end_round(next, self.ended);
    }

    /// Every round with kills, also the ones the log did not tell. Riot's clock knows when they began, from the end of the match.
    fn all_rounds(&self, d: &Details) -> BTreeMap<u32, Round> {
        let mut rounds = self.rounds.clone();
        for (ended, k) in self.ended.iter().flat_map(|ended| d.kills.iter().map(move |k| (ended, k))) {
            rounds.entry(k.round).or_insert(Round { start: ended - d.length + k.match_time - k.time, end: None });
        }
        rounds
    }
}

#[derive(PartialEq, Debug)]
enum News {
    Nothing,
    Began,
    /// The players went back to the menu.
    Left,
}

/// What the game's log told so far.
#[derive(Default)]
struct Log {
    /// The part of the world Riot keeps the match in, like `eu`.
    shard: String,
    version: String,
    game: Option<Match>,
}

impl Log {
    fn read(&mut self, line: &str) -> News {
        if let Some((_, states)) = line.split_once("Loopstate changed from ") {
            if states.trim_end().ends_with(" to INGAME") {
                self.game = time_of(line).map(|began| Match { began, ..Default::default() });
                return News::Began;
            }
            if states.starts_with("INGAME") {
                return News::Left;
            }
        } else if let Some((_, version)) = line.split_once("CI server version: ") {
            self.version = version.trim().into();
        } else if let Some((shard, _)) = line.split_once("https://pd.").and_then(|(_, l)| l.split_once(".a.pvp.net")) {
            self.shard = shard.into();
        }
        let Some(m) = &mut self.game else { return News::Nothing };
        if let Some((_, rest)) = line.split_once("/core-game/v1/matches/") {
            if let Some(id) = rest.get(..36).filter(|id| m.id.is_empty() && is_plain(id)) {
                m.id = id.into();
            }
        } else if let Some((_, rest)) = line.split_once("AShooterGameState::OnRoundEnded for round '") {
            if let Some(n) = rest.split('\'').next().and_then(|n| n.parse().ok()) {
                m.end_round(n, time_of(line));
            }
        } else if line.contains("LogShooterGameState: Match Ended:") {
            m.ended = time_of(line);
            m.end_last_round();
        } else if line.contains("Gameplay started at local time") {
            m.start = time_of(line);
        } else if let Some((_, mode)) = line.split_once("LogMapLoadModel: ").and_then(|(_, l)| l.split_once("?game=/Game/GameModes/")) {
            let mode = mode.split('/').next().unwrap_or_default();
            m.no_rounds = NO_ROUNDS.contains(&mode);
            if mode == RANGE {
                self.game = None;
            }
        }
        News::Nothing
    }
}

/// Reads `[2026.12.31-02.42.06:533]` at the start of a line.
fn time_of(line: &str) -> Option<i64> {
    let text = line.trim_start_matches('\u{feff}').strip_prefix('[')?.split(']').next()?;
    let numbers: Vec<i64> = text.split(['.', '-', ':']).map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let [year, month, day, hour, minute, second, ms] = numbers[..] else { return None };
    let days = crate::settings::days((year as i32, month as i32, day as i32)) - crate::settings::days((1601, 1, 1));
    Some((((days as i64 * 24 + hour) * 60 + minute) * 60 + second) * SECOND + ms * SECOND / 1000)
}

/// The PC's clock, like the times in the log.
fn clock() -> i64 {
    let t = unsafe { GetSystemTimePreciseAsFileTime() };
    (t.dwHighDateTime as i64) << 32 | t.dwLowDateTime as i64
}

fn local(time: i64) -> SYSTEMTIME {
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&FILETIME { dwLowDateTime: time as u32, dwHighDateTime: (time >> 32) as u32 }, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut local);
    }
    local
}

/// Reads the lines that are new in a file since the last time.
struct Tail {
    file: PathBuf,
    at: u64,
}

impl Tail {
    fn read(&mut self, mut each: impl FnMut(&str)) -> std::io::Result<()> {
        // Opened every time, because the game renames the old one at every start.
        let mut file = File::open(&self.file)?;
        let size = file.metadata()?.len();
        if size < self.at {
            self.at = 0;
        }
        if size == self.at {
            return Ok(());
        }
        file.seek(SeekFrom::Start(self.at))?;
        let (mut reader, mut line) = (BufReader::new(file), Vec::new());
        // The last one may be written only halfway.
        while reader.read_until(b'\n', &mut line)? > 0 && line.ends_with(b"\n") {
            self.at += line.len() as u64;
            each(&String::from_utf8_lossy(&line));
            line.clear();
        }
        Ok(())
    }
}

/// Video of one size. Another part starts when the display changes.
struct Part {
    format: Arc<VideoFormat>,
    apart: bool,
    video: Vec<Frame>,
    /// The sound of the PC and the microphone. Kept on the drive too, because a match has half a GB of it.
    sound: Vec<(i64, Place, Option<Place>)>,
}

impl Part {
    /// How much of this time it has.
    fn covers(&self, from: i64, to: i64) -> i64 {
        let (Some(first), Some(last)) = (self.video.first(), self.video.last()) else { return 0 };
        to.min(last.pts) - from.max(first.pts)
    }

    fn cut(&self, from: i64, to: i64) -> std::io::Result<Snapshot> {
        let end = self.video.partition_point(|f| f.pts <= to);
        let start = self.video.partition_point(|f| f.pts <= from).min(end);
        // Playback must start on a keyframe.
        let start = self.video[..start].iter().rposition(|f| f.key).unwrap_or(0);
        let video = self.video[start..end].to_vec();
        let from = video.first().map_or(from, |f| f.pts) - SECOND;
        let sound = &self.sound[self.sound.partition_point(|s| s.0 < from)..self.sound.partition_point(|s| s.0 <= to)];
        let load = |pts, place: &Place| std::io::Result::Ok(Packet { pts, key: false, data: place.read()? });
        let audio: std::io::Result<Vec<_>> =
            sound.iter().map(|(pts, pc, mic)| Ok((load(*pts, pc)?, mic.as_ref().map(|m| load(*pts, m)).transpose()?))).collect();
        Ok(Snapshot { format: self.format.clone(), video, audio: audio?, apart: self.apart })
    }
}

/// The match being played, on the drive.
struct Keeper<'a> {
    events: Receiver<Event>,
    writer: Writer<'a>,
    parts: Vec<Part>,
}

impl Keeper<'_> {
    fn add(&mut self, event: Event) -> std::io::Result<()> {
        if let Event::Format(format, apart) = event {
            self.parts.push(Part { format, apart, video: Vec::new(), sound: Vec::new() });
            return Ok(());
        }
        let Some(part) = self.parts.last_mut() else { return Ok(()) };
        match event {
            Event::Video(p) if p.key || !part.video.is_empty() => part.video.push(Frame::on_drive(p.pts, p.key, self.writer.write(&p)?)),
            Event::Audio((pc, mic)) => {
                let mic = mic.map(|m| self.writer.write(&m)).transpose()?;
                part.sound.push((pc.pts, self.writer.write(&pc)?, mic));
            }
            _ => {}
        }
        Ok(())
    }

    /// Writes what comes in during this time.
    fn work(&mut self, time: Duration) -> std::io::Result<()> {
        let end = Instant::now() + time;
        loop {
            match self.events.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(event) => self.add(event)?,
                Err(_) => return Ok(()),
            }
            // A slow drive must not stop the log from being read.
            if Instant::now() >= end {
                return Ok(());
            }
        }
    }
}

fn free_space(folder: &Path) -> u64 {
    let mut free = u64::MAX;
    let _ = unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None) };
    free
}

/// Reports the files of the clips after a match, one per line, or why there are none.
pub fn run(shared: &Shared, config: &Config, stop: &AtomicBool, report: impl Fn(Result<String, String>) + Sync) {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return };
    let mut tail = Tail { file: local.join("VALORANT\\Saved\\Logs\\ShooterGame.log"), at: 0 };
    let mut log_file = Log::default();
    // The match may have begun before Crust. The log can also be an old one.
    let _ = tail.read(|line| {
        if log_file.read(line) == News::Left {
            log_file.game = None;
        }
    });
    if log_file.game.as_ref().is_some_and(|m| m.ended.is_some()) || !others::is_running(GAME) {
        log_file.game = None;
    }
    let mut begin = log_file.game.is_some();
    let mut keeper: Option<Keeper> = None;
    let mut looked = Instant::now();
    std::thread::scope(|scope| {
        while !stop.load(Ordering::Relaxed) {
            if std::mem::take(&mut begin) {
                shared.lock().unwrap().stop_keeping();
                // Lets go of the files of a match that never ended.
                drop(keeper.take());
                keeper = match Writer::new(&config.output, "match") {
                    Ok(_) if free_space(&config.output) < LEAST_SPACE => {
                        report(Err("There is not enough free space to keep the match.".into()));
                        None
                    }
                    Ok(writer) => {
                        let (sender, events) = channel();
                        shared.lock().unwrap().start_keeping(sender);
                        Some(Keeper { events, writer, parts: Vec::new() })
                    }
                    Err(e) => {
                        report(Err(e.to_string()));
                        None
                    }
                };
            }
            const STEP: Duration = Duration::from_millis(250);
            let written = keeper.as_mut().map_or_else(|| Ok(std::thread::sleep(STEP)), |k| k.work(STEP));

            let mut left = false;
            let _ = tail.read(|line| {
                // One match can end and another begin at once, after the PC slept.
                match log_file.read(line) {
                    News::Began => (begin, left) = (true, false),
                    News::Left => left = true,
                    News::Nothing => {}
                }
            });
            if begin {
                continue;
            }
            let mut problem = written.err().map(|e| format!("The match could not be kept on the drive. {e}"));
            if keeper.is_some() && looked.elapsed().as_secs() >= 10 {
                looked = Instant::now();
                left |= !others::is_running(GAME);
                if free_space(&config.output) < LEAST_SPACE {
                    problem = Some("The drive got too full to keep the match.".into());
                }
            }
            if log_file.game.as_ref().is_some_and(|m| m.no_rounds && !config.moments.deathmatch) {
                log("VALORANT: not clipping this match, because Deathmatch is off in the settings");
                log_file.game = None;
            }
            if let Some(m) = &log_file.game {
                left |= m.ended.is_some_and(|t| clock() - t > AFTER_MATCH);
                if m.rounds.is_empty() && m.ended.is_none() && clock() - m.began > FIRST_ROUND {
                    log("VALORANT: not clipping this match, because it has no rounds");
                    log_file.game = None;
                }
            }
            if let Some(text) = problem {
                report(Err(text));
                log_file.game = None;
            }
            if left || log_file.game.is_none() {
                shared.lock().unwrap().stop_keeping();
                if let (Some(k), Some(mut m)) = (keeper.take(), log_file.game.take()) {
                    m.end_last_round();
                    let (shard, version, report) = (log_file.shard.clone(), log_file.version.clone(), &report);
                    if m.no_rounds && m.ended.is_none() {
                        log("VALORANT: no clips, because the match was left before its end");
                    } else if m.ended.is_some() || !m.rounds.is_empty() {
                        // Otherwise it was only a loading screen.
                        scope.spawn(move || {
                            match finish(config, stop, &m, k.parts, &shard, &version) {
                                Ok(files) if files.is_empty() => log("VALORANT: nothing to clip in this match"),
                                Ok(files) => report(Ok(files.join("\n"))),
                                Err(e) => report(Err(e)),
                            }
                        });
                    }
                }
            }
        }
        shared.lock().unwrap().stop_keeping();
    });
}

/// Finds the moments of a match and saves them.
fn finish(config: &Config, stop: &AtomicBool, m: &Match, parts: Vec<Part>, shard: &str, version: &str) -> Result<Vec<String>, String> {
    crate::start_com();
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
    let (me, details) = ask(stop, &m.id, shard, version)?;
    let clips = match m.ended.filter(|_| m.no_rounds) {
        // The log does not tell when it began, but Riot tells how long it was.
        Some(ended) => find_streaks(&details, &me, ended - details.length, &config.moments),
        None => find(&details, &me, &m.all_rounds(&details), &config.moments),
    };
    save(&config.output.join("VALORANT"), &clips, &parts, now() - clock())
}

/// `shift` turns times of the PC's clock into the ones of the video.
fn save(folder: &Path, clips: &[Clip], parts: &[Part], shift: i64) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for clip in clips {
        let (from, to) = (clip.from + shift, clip.to + shift);
        // Crust may have been turned on after it.
        let Some(part) = parts.iter().max_by_key(|p| p.covers(from, to)).filter(|p| p.covers(from, to) > SECOND) else { continue };
        let kind = format!("VALORANT {}", clip.name());
        let saved = part.cut(from, to).map_err(|e| e.to_string()).and_then(|s| mp4::save_clip(folder, &kind, local(clip.to), s))?;
        files.push(saved.display().to_string());
    }
    Ok(files)
}

struct Kill {
    round: u32,
    /// Since the barriers dropped.
    time: i64,
    /// Since the match began.
    match_time: i64,
    killer: String,
    victim: String,
    assistants: Vec<String>,
    knife: bool,
}

/// How a round ended.
struct Outcome {
    round: u32,
    winner: String,
    /// What the game celebrated, like `CeremonyClutch`, and who for.
    ceremony: String,
    player: String,
}

#[derive(Default)]
struct Details {
    kills: Vec<Kill>,
    outcomes: Vec<Outcome>,
    /// The team of every player. Everyone has their own in Deathmatch.
    teams: HashMap<String, String>,
    /// From when the match began until somebody won.
    length: i64,
}

/// Reads Riot's answer.
fn read_details(json: &str) -> windows::core::Result<Details> {
    let json = JsonObject::Parse(&HSTRING::from(json))?;
    let text = |o: &JsonObject, name: &str| o.GetNamedString(&HSTRING::from(name)).map(|t| t.to_string_lossy());
    let number = |o: &JsonObject, name: &str| o.GetNamedNumber(&HSTRING::from(name));
    let list = |name: &str| -> windows::core::Result<Vec<JsonObject>> {
        json.GetNamedArray(&HSTRING::from(name))?.into_iter().map(|v| v.GetObject()).collect()
    };
    let ms = |o: &JsonObject, name: &str| number(o, name).map(|n| n as i64 * SECOND / 1000);
    let mut details = Details { length: ms(&json.GetNamedObject(&HSTRING::from("matchInfo"))?, "gameLengthMillis")?, ..Default::default() };
    for p in list("players")? {
        details.teams.insert(text(&p, "subject")?, text(&p, "teamId")?);
    }
    for k in list("kills")? {
        let assistants = k.GetNamedArray(&HSTRING::from("assistants")).into_iter().flatten().filter_map(|a| a.GetString().ok());
        let damage = k.GetNamedObject(&HSTRING::from("finishingDamage")).and_then(|d| text(&d, "damageType"));
        details.kills.push(Kill {
            round: number(&k, "round")? as u32,
            time: ms(&k, "roundTime")?,
            match_time: ms(&k, "gameTime")?,
            killer: text(&k, "killer").unwrap_or_default(),
            victim: text(&k, "victim")?,
            assistants: assistants.map(|a| a.to_string_lossy()).collect(),
            knife: damage.is_ok_and(|d| d == "Melee"),
        });
    }
    for r in list("roundResults")? {
        let or_nothing = |name| text(&r, name).unwrap_or_default();
        details.outcomes.push(Outcome {
            round: number(&r, "roundNum")? as u32,
            winner: or_nothing("winningTeam"),
            ceremony: or_nothing("roundCeremony"),
            player: or_nothing("ceremonyPlayer"),
        });
    }
    details.kills.sort_by_key(|k| (k.round, k.match_time));
    Ok(details)
}

/// What a clip is of, the best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Moment {
    Ace,
    FiveK,
    FourK,
    Clutch,
    Knife,
    ThreeK,
    TwoK,
    FirstBlood,
    Thrifty,
    Flawless,
    Kill,
    Assist,
    Death,
}

#[derive(PartialEq, Debug)]
struct Clip {
    from: i64,
    to: i64,
    moments: Vec<Moment>,
}

impl Clip {
    /// The best two.
    fn name(&self) -> String {
        let name = |m: &Moment| match m {
            Moment::Ace => "Ace",
            Moment::FiveK => "5K",
            Moment::FourK => "4K",
            Moment::Clutch => "Clutch",
            Moment::Knife => "Knife",
            Moment::ThreeK => "3K",
            Moment::TwoK => "2K",
            Moment::FirstBlood => "First Blood",
            Moment::Thrifty => "Thrifty",
            Moment::Flawless => "Flawless",
            Moment::Kill => "Kill",
            Moment::Assist => "Assist",
            Moment::Death => "Death",
        };
        self.moments.iter().take(2).map(name).collect::<Vec<_>>().join(" ")
    }
}

/// The wanted moments of a player.
fn find(d: &Details, me: &str, rounds: &BTreeMap<u32, Round>, want: &Moments) -> Vec<Clip> {
    let team = d.teams.get(me);
    let mut found: Vec<(i64, i64, Moment)> = Vec::new();
    for (n, round) in rounds {
        let kills: Vec<&Kill> = d.kills.iter().filter(|k| k.round == *n).collect();
        let at = |k: &Kill| round.start + k.time;
        // Falling or the spike counts as killing yourself.
        let is_enemy = |k: &Kill| d.teams.get(&k.victim) != team;
        let mine: Vec<&&Kill> = kills.iter().filter(|k| k.killer == me && is_enemy(k)).collect();
        if let (Some(first), Some(last)) = (mine.first(), mine.last()) {
            if want.kills > 0 && mine.len() >= want.kills as usize {
                let name = [Moment::Kill, Moment::TwoK, Moment::ThreeK, Moment::FourK, Moment::Ace][mine.len().min(5) - 1];
                found.push((at(first), at(last), name));
            }
            if want.first_blood && kills.iter().find(|k| k.killer != k.victim).is_some_and(|k| std::ptr::eq(*k, **first)) {
                found.push((at(first), at(first), Moment::FirstBlood));
            }
            found.extend(mine.iter().filter(|k| want.knife && k.knife).map(|k| (at(k), at(k), Moment::Knife)));
        }
        let died = kills.iter().find(|k| k.victim == me);
        found.extend(died.filter(|_| want.death).map(|k| (at(k), at(k), Moment::Death)));
        let helped = kills.iter().filter(|k| want.assist && k.killer != me && k.assistants.iter().any(|a| a == me));
        found.extend(helped.map(|k| (at(k), at(k), Moment::Assist)));

        let Some(outcome) = d.outcomes.iter().find(|o| o.round == *n && Some(&o.winner) == team) else { continue };
        let last_kill = kills.last().map_or(round.start, |k| at(k));
        let won = round.end.map_or(last_kill, |end| last_kill.max(end - CELEBRATION));
        let first = mine.first().map_or(round.start, |k| at(k));
        match outcome.ceremony.as_str() {
            "CeremonyClutch" if want.clutch && outcome.player == me => {
                // From when the last teammate died.
                let alone = kills.iter().rfind(|k| k.victim != me && !is_enemy(k)).map_or(round.start, |k| at(k));
                found.push((alone, won, Moment::Clutch));
            }
            "CeremonyThrifty" if want.thrifty && died.is_none() => found.push((first, won, Moment::Thrifty)),
            "CeremonyFlawless" if want.flawless => found.push((first, won, Moment::Flawless)),
            _ => {}
        }
    }
    join(found, AROUND)
}

/// The same without rounds, where only kills count. `start` is when the match began.
fn find_streaks(d: &Details, me: &str, start: i64, want: &Moments) -> Vec<Clip> {
    let mine: Vec<&Kill> = d.kills.iter().filter(|k| k.killer == me && k.victim != me).collect();
    let at = |k: &Kill| start + k.match_time;
    let mut found: Vec<_> = mine.iter().filter(|k| want.knife && k.knife).map(|k| (at(k), at(k), Moment::Knife)).collect();
    for streak in mine.chunk_by(|a, b| b.match_time - a.match_time < STREAK) {
        if want.kills > 0 && streak.len() >= want.kills as usize {
            let name = [Moment::Kill, Moment::TwoK, Moment::ThreeK, Moment::FourK, Moment::FiveK][streak.len().min(5) - 1];
            found.push((at(streak[0]), at(streak[streak.len() - 1]), name));
        }
    }
    join(found, STREAK / 2)
}

/// Makes clips with some time around the moments. Ones that overlap become one.
fn join(mut found: Vec<(i64, i64, Moment)>, around: i64) -> Vec<Clip> {
    found.sort();
    let mut clips: Vec<Clip> = Vec::new();
    for (from, to, moment) in found {
        match clips.last_mut() {
            Some(c) if from - around < c.to => {
                c.to = c.to.max(to + around);
                c.moments.push(moment);
            }
            _ => clips.push(Clip { from: from - around, to: to + around, moments: vec![moment] }),
        }
    }
    for c in &mut clips {
        c.moments.sort();
        c.moments.dedup();
    }
    clips
}

/// Letters, numbers and what else is in an id, a version or a key. So it can't be anything else in an address or for curl.
fn is_plain(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
}

/// Who plays, and everything about the match. Keeps asking for a while, but only once more when Crust is turned off.
fn ask(stop: &AtomicBool, id: &str, shard: &str, version: &str) -> Result<(String, Details), String> {
    if !is_plain(id) || !is_plain(version) || !shard.bytes().all(|b| b.is_ascii_alphanumeric()) || shard.is_empty() {
        return Err("The log of the game does not tell which match it was.".into());
    }
    let mut problem = String::new();
    for wait in TRIES {
        for _ in 0..wait * 4 {
            if !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        let last = stop.load(Ordering::Relaxed);
        match ask_once(id, shard, version) {
            Ok(found) => return Ok(found),
            Err(e) => problem = e,
        }
        if last {
            break;
        }
    }
    Err(format!("Riot did not tell what happened in the match. {problem}"))
}

fn ask_once(id: &str, shard: &str, version: &str) -> Result<(String, Details), String> {
    let (me, answer) = fetch(id, shard, version)?;
    read_details(&answer).map(|d| (me, d)).map_err(|e| format!("Its answer changed. {}", e.message()))
}

/// Who plays, and Riot's answer about the match.
fn fetch(id: &str, shard: &str, version: &str) -> Result<(String, String), String> {
    // Made by the Riot Client while it runs: its name, process, port, password and protocol.
    let file = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("Riot Games\\Riot Client\\Config\\lockfile");
    let text = std::fs::read_to_string(file).map_err(|_| "The Riot Client is closed.")?;
    let [_, _, port, password, _] = text.trim().split(':').collect::<Vec<_>>()[..] else { return Err("The Riot Client changed.".into()) };
    if port.parse::<u16>().is_err() || !is_plain(password) {
        return Err("The Riot Client changed.".into());
    }
    let client = |path: &str, names: &[&str]| -> Result<Vec<String>, String> {
        // It made its own certificate, and it is on this PC.
        let answer = curl(&format!("url = \"https://127.0.0.1:{port}{path}\"\nuser = \"riot:{password}\"\ninsecure\n"))?;
        let json = JsonObject::Parse(&HSTRING::from(answer)).map_err(|e| e.message().to_string())?;
        let values = names.iter().map(|n| json.GetNamedString(&HSTRING::from(*n)).map(|t| t.to_string_lossy()).ok().filter(|t| is_plain(t)));
        values.collect::<Option<_>>().ok_or("Nobody is signed in to the Riot Client.".into())
    };
    let me = client("/chat/v1/session", &["puuid"])?.remove(0);
    let keys = client("/entitlements/v1/token", &["accessToken", "token"])?;
    let answer = curl(&format!(
        "url = \"https://pd.{shard}.a.pvp.net/match-details/v1/matches/{id}\"\nheader = \"Authorization: Bearer {}\"\n\
         header = \"X-Riot-Entitlements-JWT: {}\"\nheader = \"X-Riot-ClientVersion: {version}\"\nheader = \"X-Riot-ClientPlatform: {PLATFORM}\"\n",
        keys[0], keys[1]
    ))?;
    Ok((me, answer))
}

/// Windows' own curl, like in `update`. It gets the keys through its input, because every app can see how another one was started.
fn curl(request: &str) -> Result<String, String> {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| "C:\\Windows".into(), PathBuf::from);
    let mut curl = Command::new(windows.join("System32\\curl.exe"))
        .args(["--disable", "--fail", "--silent", "--show-error", "--proto", "=https", "--user-agent", "Crust"])
        .args(["--connect-timeout", "5", "--max-time", "30", "--max-filesize", "50000000", "--config", "-"])
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    // Dropped right away, which tells curl that this is all.
    curl.stdin.take().unwrap().write_all(request.as_bytes()).map_err(|e| e.to_string())?;
    let result = curl.wait_with_output().map_err(|e| e.to_string())?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    if result.status.success() { Ok(text(&result.stdout)) } else { Err(text(&result.stderr)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;
    use std::sync::Mutex;

    /// Lines of a real log, with other ids.
    const LOG: &str = "\
[2026.12.31-02.42.09:535][  0]LogShooter: Display: CI server version: release-13.11-shipping-8-6022148\r
[2026.12.31-02.42.24:467][814]LogPlatformCommon: Platform HTTP Query End. QueryName: [MatchDetails_FetchMatchDetails], URL [GET https://pd.ap.a.pvp.net/match-details/v1/matches/00000000-0000-0000-0000-00000000000a], Response Code: [200]\r
[2026.12.31-02.43.03:782][809]LogPlatformSessionManager: Loopstate changed from MENUS to PREGAME\r
[2026.12.31-02.43.57:314][852]LogPlatformSessionManager: Loopstate changed from PREGAME to INGAME\r
[2026.12.31-02.43.57:572][962]LogPlatformCommon: Platform HTTP Query End. QueryName: [CoreGame_FetchMatch], URL [GET https://glz-ap-1.ap.a.pvp.net/core-game/v1/matches/00000000-0000-0000-0000-00000000000b], Response Code: [200]\r
[2026.12.31-02.43.57:708][ 87]LogPlatformCommon: Platform HTTP Query End. QueryName: [CoreGame_FetchAllChatMUCToken], URL [GET https://glz-ap-1.ap.a.pvp.net/core-game/v1/matches/00000000-0000-0000-0000-00000000000b/allchatmuctoken]\r
[2026.12.31-02.45.00:414][126]LogShooterGameState: Warning: Gameplay started at local time 0.062500 (server time 0.000000)\r
[2026.12.31-02.46.00:405][170]LogShooterGameState: Warning: AShooterGameState::OnRoundEnded for round '0'\r
[2026.12.31-02.46.00:805][ 47]LogShooterGameState: Warning: Gameplay started at local time 0.062500 (server time 0.000000)\r
[2026.12.31-02.46.30:705][126]LogShooterGameState: Warning: Gameplay started at local time 30.062500 (server time 30.000000)\r
[2026.12.31-02.47.21:902][207]LogShooterGameState: Warning: AShooterGameState::OnRoundEnded for round '1'\r
[2026.12.31-02.47.22:302][ 47]LogShooterGameState: Warning: Gameplay started at local time 0.062500 (server time 0.000000)\r
[2026.12.31-02.47.52:202][126]LogShooterGameState: Warning: Gameplay started at local time 30.062500 (server time 30.000000)\r
[2026.12.31-02.48.40:000][ 63]LogShooterGameState: Match Ended: Completion State: 'Completed'. Winning Team: 'Blue' (Attacker)\r
";

    fn at(clock: &str) -> i64 {
        time_of(&format!("[2026.12.31-{clock}]")).unwrap()
    }

    #[test]
    fn the_log_tells_the_match_and_its_rounds() {
        let mut log = Log::default();
        let news: Vec<_> = LOG.lines().map(|l| log.read(l)).filter(|n| *n != News::Nothing).collect();
        assert_eq!(news, [News::Began]);
        assert_eq!((log.shard.as_str(), log.version.as_str()), ("ap", "release-13.11-shipping-8-6022148"));
        let m = log.game.as_ref().unwrap();
        assert_eq!(m.id, "00000000-0000-0000-0000-00000000000b");
        // From the end of the buy phase, not its start.
        let round = |start, end| Round { start: at(start), end: Some(at(end)) };
        let rounds = [round("02.45.00:414", "02.46.00:405"), round("02.46.30:705", "02.47.21:902"), round("02.47.52:202", "02.48.40:000")];
        assert_eq!(m.rounds, (0..).zip(rounds).collect());
        assert_eq!(log.read("[2026.12.31-02.48.53:000][ 1]LogPlatformSessionManager: Loopstate changed from INGAME to MENUS"), News::Left);
    }

    #[test]
    fn the_log_tells_the_mode() {
        let mut log = Log::default();
        log.read("[2026.12.29-11.21.31:595][101]LogPlatformSessionManager: Loopstate changed from MENUS to INGAME");
        assert!(log.game.is_some());
        log.read("[2026.12.29-11.21.39:001][340]LogMapLoadModel: Update: [URL: 1.2.3.4:7411/Game/Maps/X/X?game=/Game/GameModes/Bomb/BombGameMode.BombGameMode_C#x]");
        assert!(log.game.as_ref().is_some_and(|m| !m.no_rounds));
        log.read("[2026.12.29-11.21.39:001][340]LogMapLoadModel: Update: [URL: /Game/Maps/X/X?game=/Game/GameModes/Deathmatch/DeathmatchGameMode.DeathmatchGameMode_C#x]");
        assert!(log.game.as_ref().is_some_and(|m| m.no_rounds));
        log.read("[2026.12.31-15.28.58:456][207]LogShooterGameState: Match Ended: Completion State: 'Completed'. Winning Team: 'x' (FreeForAll)");
        log.read("[2026.12.31-15.28.58:462][208]LogShooterGameState: Warning: AShooterGameState::OnRoundEnded for round '0'");
        assert!(log.game.as_ref().is_some_and(|m| m.ended.is_some() && m.rounds.is_empty()));
        log.read("[2026.12.29-11.21.39:001][340]LogMapLoadModel: Update: [URL: /Game/Maps/X/X?game=/Game/GameModes/ShootingRange/ShootingRangeGameMode.ShootingRangeGameMode_C]");
        assert!(log.game.is_none());
    }

    #[test]
    fn times_are_the_ones_of_windows() {
        assert_eq!(time_of("[1970.01.01-00.00.00:000][  0]x"), Some(116_444_736_000_000_000));
        assert_eq!(time_of("[2026.12.31-02.42.06:533][  0]x"), Some(116_444_736_000_000_000 + 1_798_684_926 * SECOND + 533 * SECOND / 1000));
        for bad in ["", "Log file open, 12/31/26 10:42:05", "[2026.12.31]", "[a.b.c-d.e.f:g]"] {
            assert_eq!(time_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_whole_new_lines_are_read() {
        let file = std::env::temp_dir().join(format!("crust-tail-{}.log", std::process::id()));
        let mut tail = Tail { file: file.clone(), at: 0 };
        let mut read = |text: &str| {
            std::fs::write(&file, text).unwrap();
            let mut lines = Vec::new();
            tail.read(|l| lines.push(l.trim().to_string())).unwrap();
            lines
        };
        assert_eq!(read("one\r\ntw"), ["one"]);
        assert_eq!(read("one\r\ntwo\r\n"), ["two"]);
        assert!(read("one\r\ntwo\r\n").is_empty());
        assert_eq!(read("new\r\n"), ["new"], "the game started again");
        std::fs::remove_file(&file).unwrap();
    }

    /// Two teams of five: me and a to d, against v to z.
    fn details(kills: &[(u32, i64, &str, &str)], outcomes: &[(u32, &str, &str, &str)]) -> Details {
        let team = |names: [&str; 5], team: &str| names.map(|n| format!(r#"{{"subject":"{n}","teamId":"{team}"}}"#)).join(",");
        let kills: Vec<_> = kills
            .iter()
            .map(|(round, seconds, killer, victim)| {
                let (killer, damage) = killer.strip_suffix(" knife").map_or((*killer, "Weapon"), |k| (k, "Melee"));
                let (killer, helper) = killer.split_once('+').map_or((killer, String::new()), |(k, h)| (k, format!("\"{h}\"")));
                format!(
                    r#"{{"gameTime":{0},"roundTime":{0},"round":{round},"killer":"{killer}","victim":"{victim}","assistants":[{helper}],"finishingDamage":{{"damageType":"{damage}"}}}}"#,
                    seconds * 1000
                )
            })
            .collect();
        let outcomes: Vec<_> = outcomes
            .iter()
            .map(|(n, winner, ceremony, player)| {
                format!(r#"{{"roundNum":{n},"winningTeam":"{winner}","roundCeremony":"{ceremony}","ceremonyPlayer":"{player}"}}"#)
            })
            .collect();
        let teams = [team(["me", "a", "b", "c", "d"], "Blue"), team(["v", "w", "x", "y", "z"], "Red")].join(",");
        read_details(&format!(r#"{{"matchInfo":{{"gameLengthMillis":1000}},"players":[{teams}],"kills":[{}],"roundResults":[{}]}}"#, kills.join(","), outcomes.join(","))).unwrap()
    }

    /// Rounds of 100 seconds that start at 1000, 2000 and so on.
    fn clips(d: &Details, want: &Moments) -> Vec<(i64, i64, String)> {
        let rounds = (0..4).map(|n| (n, Round { start: (n as i64 + 1) * 1000 * SECOND, end: Some(((n as i64 + 1) * 1000 + 100) * SECOND) })).collect();
        find(d, "me", &rounds, want).iter().map(|c| (c.from / SECOND, c.to / SECOND, c.name())).collect()
    }

    const NOTHING: Moments =
        Moments { kills: 0, clutch: false, knife: false, first_blood: false, thrifty: false, flawless: false, death: false, assist: false, deathmatch: true };

    #[test]
    fn kills_in_a_round_become_one_clip() {
        let d = details(
            &[
                (0, 20, "me", "v"), (0, 50, "me", "w"), (0, 60, "me", "x"), (0, 70, "me", "me"),
                (1, 10, "me", "v"), (1, 12, "me", "w"),
                (2, 5, "me", "v"), (2, 6, "me", "w"), (2, 7, "me", "x"), (2, 8, "me", "y"), (2, 9, "me", "z"),
                (7, 5, "me", "v"), (7, 6, "me", "w"), (7, 7, "me", "x"),
            ],
            &[],
        );
        let ace = (2995, 3019, "Ace".into());
        assert_eq!(clips(&d, &Moments { kills: 3, ..NOTHING }), [(1010, 1070, "3K".into()), ace.clone()], "round 7 was before Crust");
        assert_eq!(clips(&d, &Moments { kills: 2, ..NOTHING }), [(1010, 1070, "3K".into()), (2000, 2022, "2K".into()), ace.clone()]);
        assert_eq!(clips(&d, &Moments { kills: 5, ..NOTHING }), [ace]);
        assert!(clips(&d, &NOTHING).is_empty());
    }

    #[test]
    fn every_moment_is_found() {
        let d = details(
            &[
                // A clutch: alone from second 30 on.
                (0, 10, "v", "a"), (0, 15, "w", "b"), (0, 20, "x", "c"), (0, 30, "y", "d"), (0, 60, "me knife", "v"),
                (1, 5, "a", "a"), (1, 10, "me", "v"), (1, 50, "w", "me"),
                (2, 40, "a+me", "v"),
            ],
            &[(0, "Blue", "CeremonyClutch", "me"), (1, "Blue", "CeremonyThrifty", ""), (2, "Blue", "CeremonyThrifty", ""), (3, "Red", "CeremonyFlawless", "")],
        );
        assert_eq!(clips(&d, &Moments { clutch: true, ..NOTHING }), [(1020, 1103, "Clutch".into())]);
        assert_eq!(clips(&d, &Moments { knife: true, ..NOTHING }), [(1050, 1070, "Knife".into())]);
        assert_eq!(clips(&d, &Moments { clutch: true, knife: true, ..NOTHING }), [(1020, 1103, "Clutch Knife".into())], "one clip for both");
        assert_eq!(clips(&d, &Moments { first_blood: true, ..NOTHING }), [(2000, 2020, "First Blood".into())], "falling is not first blood");
        assert_eq!(clips(&d, &Moments { death: true, ..NOTHING }), [(2040, 2060, "Death".into())]);
        assert_eq!(clips(&d, &Moments { assist: true, ..NOTHING }), [(3030, 3050, "Assist".into())]);
        assert_eq!(clips(&d, &Moments { thrifty: true, ..NOTHING }), [(2990, 3103, "Thrifty".into())], "dead in round 1");
        assert!(clips(&d, &Moments { flawless: true, ..NOTHING }).is_empty(), "the other team did that");
    }

    #[test]
    fn swiftplay_has_rounds() {
        let mut log = Log::default();
        log.read("[2026.12.29-11.21.31:595][101]LogPlatformSessionManager: Loopstate changed from MENUS to INGAME");
        log.read("[2026.12.29-11.21.39:001][340]LogMapLoadModel: Update: [URL: /Game/Maps/X/X?game=/Game/GameModes/_Development/Swiftplay_EndOfRoundCredits/Swiftplay_EoRCredits_GameMode.Swiftplay_EoRCredits_GameMode_C#x]");
        assert!(log.game.is_some_and(|m| !m.no_rounds));
    }

    #[test]
    fn riot_tells_the_rounds_the_log_did_not() {
        let mut d = details(&[(0, 5, "me", "v"), (1, 7, "me", "v")], &[]);
        d.length = 300 * SECOND;
        d.kills[1].match_time = 107 * SECOND;
        let told = Round { start: 1, end: Some(2) };
        let mut m = Match { rounds: [(0, told)].into(), ..Default::default() };
        assert_eq!(m.all_rounds(&d), m.rounds, "the end of the match is not known");
        m.ended = Some(1000 * SECOND);
        assert_eq!(m.all_rounds(&d), [(0, told), (1, Round { start: 800 * SECOND, end: None })].into());
    }

    #[test]
    fn without_rounds_quick_kills_count_together() {
        let mine = [10, 15, 24, 34, 60, 100, 101, 102, 103, 104, 105].map(|t| (0, t, "me", "v"));
        let d = details(&[&mine[..], &[(0, 62, "me", "me"), (0, 63, "v", "me"), (0, 80, "me knife", "w")]].concat(), &[]);
        let clips = |want: Moments| -> Vec<_> {
            find_streaks(&d, "me", 1000 * SECOND, &want).iter().map(|c| (c.from / SECOND, c.to / SECOND, c.name())).collect()
        };
        let best = (1095, 1110, "5K".to_string());
        assert_eq!(clips(Moments { kills: 3, ..NOTHING }), [(1005, 1029, "3K".into()), best.clone()]);
        assert_eq!(clips(Moments { kills: 5, knife: true, ..NOTHING }), [(1075, 1085, "Knife".into()), best]);
        assert_eq!(clips(Moments { kills: 1, ..NOTHING }).len(), 5, "clips next to each other stay apart");
        assert!(clips(Moments { death: true, ..NOTHING }).is_empty());
    }

    #[test]
    fn a_clutch_of_a_teammate_is_not_mine() {
        let d = details(&[(0, 10, "v", "me")], &[(0, "Blue", "CeremonyClutch", "a")]);
        assert!(clips(&d, &Moments { clutch: true, ..NOTHING }).is_empty());
    }

    #[test]
    fn a_strange_answer_is_an_error() {
        for bad in ["", "Not found", "{}", r#"{"players":[],"kills":[{}],"roundResults":[]}"#] {
            assert!(read_details(bad).is_err(), "{bad}");
        }
        let stop = AtomicBool::new(true);
        for (id, shard) in [("", "eu"), ("a\"\nurl = \"b", "eu"), ("a", "evil.com/"), ("a", "")] {
            assert!(ask(&stop, id, shard, "1").is_err());
        }
    }

    #[test]
    fn a_match_is_kept_on_the_drive_and_cut() {
        let folder = std::env::temp_dir().join(format!("crust-match-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let shared: Shared = Arc::new(Mutex::new(Buffer::new(5, true)));
        let format = |width| VideoFormat { width, height: 2, fps: 10, bitrate: 1, hevc: false, header: vec![] };
        let packet = |i: i64, key| Packet { pts: i * SECOND / 10, key, data: vec![i as u8; 1 + i as usize % 5].into() };
        shared.lock().unwrap().set_format(format(2));
        let (sender, events) = channel();
        shared.lock().unwrap().start_keeping(sender);
        let mut keeper = Keeper { events, writer: Writer::new(&folder, "match").unwrap(), parts: Vec::new() };
        for i in 3..900 {
            if i == 600 {
                shared.lock().unwrap().set_format(format(4));
            }
            shared.lock().unwrap().push_video(packet(i, i % 10 == 0));
            shared.lock().unwrap().push_audio((packet(i, false), Some(packet(i + 1, false))));
        }
        shared.lock().unwrap().stop_keeping();
        keeper.work(Duration::from_secs(20)).unwrap();
        let parts = keeper.parts;
        drop(keeper.writer);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].video[0].pts, SECOND, "starts on a keyframe");
        assert!(parts[0].covers(50 * SECOND, 58 * SECOND) > parts[1].covers(50 * SECOND, 58 * SECOND));

        let clip = parts[0].cut(20 * SECOND + SECOND / 2, 30 * SECOND).unwrap();
        assert_eq!((clip.video[0].pts, clip.video[0].key, clip.video.last().unwrap().pts), (20 * SECOND, true, 30 * SECOND));
        for f in &clip.video {
            assert_eq!(f.load().unwrap().data, packet(f.pts * 10 / SECOND, false).data);
        }
        assert_eq!((clip.audio[0].0.pts, clip.audio.last().unwrap().0.pts), (19 * SECOND, 30 * SECOND));
        assert_eq!(clip.audio[0].1.as_ref().unwrap().data, packet(191, false).data);
        assert_eq!(parts[1].cut(0, 500 * SECOND).unwrap().video.len(), 300);
        drop((clip, parts));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "nothing is left behind");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Records the screen for a few seconds and cuts a clip out of it. Needs a graphics card, so run it with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn a_moment_becomes_a_video() {
        use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFShutdown, MFStartup};
        let folder = std::env::temp_dir().join(format!("crust-moment-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        crate::start_com();
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap() };
        let config = crate::config::load(&folder.join("config.txt"), false).unwrap();
        let shared: Shared = Arc::new(Mutex::new(Buffer::new(5, false)));
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let (shared, stop, config) = (&shared, &stop, &config);
            scope.spawn(move || (crate::start_com(), crate::video::run(shared, config, stop, |e| println!("{e}"))));
            scope.spawn(move || (crate::start_com(), crate::audio::run(shared, config, stop, |e| println!("{e}"))));
            let (sender, events) = channel();
            shared.lock().unwrap().start_keeping(sender);
            let mut keeper = Keeper { events, writer: Writer::new(&folder, "match").unwrap(), parts: Vec::new() };
            keeper.work(Duration::from_secs(14)).unwrap();
            stop.store(true, Ordering::Relaxed);
            let time = clock();
            let clips = [
                Clip { from: time - 9 * SECOND, to: time - 4 * SECOND, moments: vec![Moment::Ace, Moment::Clutch] },
                Clip { from: time - 900 * SECOND, to: time - 800 * SECOND, moments: vec![Moment::Kill] },
            ];
            let files = save(&folder.join("VALORANT"), &clips, &keeper.parts, now() - clock()).unwrap();
            println!("{files:?}");
            assert_eq!(files.len(), 1, "nothing was recorded of the second one");
            assert!(files[0].contains("VALORANT Ace Clutch 20"));
            assert!(std::fs::metadata(&files[0]).unwrap().len() > 50_000);
            if let Some(copy) = std::env::var_os("CRUST_TEST_CLIP") {
                std::fs::copy(&files[0], copy).unwrap();
            }
        });
        unsafe { MFShutdown().unwrap() };
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Reads every log VALORANT left on this PC. Run it with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn real_logs_give_whole_matches() {
        let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("VALORANT\\Saved\\Logs");
        let mut matches = 0;
        for entry in std::fs::read_dir(folder).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("ShooterGame")) {
            let mut log = Log::default();
            let mut check = |m: Option<Match>, log: &Log| {
                let Some(mut m) = m.filter(|m| !m.rounds.is_empty() || m.no_rounds && m.ended.is_some()) else { return };
                m.end_last_round();
                matches += 1;
                println!("{:?}: {} rounds, {} {}", entry.file_name(), m.rounds.len(), log.shard, log.version);
                if let (true, Some(ended)) = (others::is_running("riotclientservices.exe"), m.ended) {
                    let (me, d) = ask_once(&m.id, &log.shard, &log.version).unwrap();
                    // Riot's clock is the one of the log, by the rounds and by the end of the match.
                    for k in d.kills.iter().filter(|_| !m.no_rounds) {
                        let apart = m.rounds[&k.round].start + k.time - (ended - d.length + k.match_time);
                        assert!(apart.abs() < SECOND, "{} ms apart", apart / 10_000);
                    }
                    for kills in [1, 3] {
                        let want = Moments { kills, clutch: true, knife: true, thrifty: true, ..NOTHING };
                        let clips = if m.no_rounds { find_streaks(&d, &me, ended - d.length, &want) } else { find(&d, &me, &m.rounds, &want) };
                        println!("   {kills}K and up: {:?}", clips.iter().map(|c| format!("{} {}s", c.name(), (c.to - c.from) / SECOND)).collect::<Vec<_>>());
                    }
                }
                assert!(is_plain(&m.id) && is_plain(&log.shard) && is_plain(&log.version));
                assert!(m.rounds.keys().copied().eq(0..m.rounds.len() as u32), "no round is missing");
                let rounds: Vec<_> = m.rounds.values().collect();
                assert!(rounds.iter().all(|r| (5..400).contains(&((r.end.unwrap() - r.start) / SECOND))));
                assert!(rounds.windows(2).all(|r| (29..100).contains(&((r[1].start - r[0].end.unwrap()) / SECOND))));
            };
            let mut lines = Vec::new();
            Tail { file: entry.path(), at: 0 }.read(|l| lines.push(l.to_string())).unwrap();
            for line in lines {
                if log.read(&line) == News::Left {
                    let m = log.game.take();
                    check(m, &log);
                }
            }
            let m = log.game.take();
            check(m, &log);
        }
        println!("{matches} matches");
        assert!(matches > 0);
    }
}
