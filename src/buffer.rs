use crate::audio::{BLOCK, RATE, end};
use crate::config::Apart;
use crate::drive::Place;
use crate::pack::Packed;
use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// All times are in 100 ns units on the Windows performance counter clock.
pub const SECOND: i64 = 10_000_000;

#[derive(Clone)]
pub struct Packet {
    pub pts: i64,
    pub key: bool,
    pub data: Arc<[u8]>,
}

/// What the PC plays, and the microphone if it is kept apart. Both cover the same time.
pub type Sound = (Packet, Option<Packet>);
/// The same, the way the replay keeps it.
pub type PackedSound = (Packed, Option<Packed>);

/// A frame of the replay.
#[derive(Clone)]
pub struct Frame {
    pub pts: i64,
    pub key: bool,
    data: Data,
}

#[derive(Clone)]
enum Data {
    Memory(Arc<[u8]>),
    Drive(Place),
}

impl Frame {
    pub fn load(&self) -> std::io::Result<Packet> {
        let data = match &self.data {
            Data::Memory(d) => d.clone(),
            Data::Drive(place) => place.read()?,
        };
        Ok(Packet { pts: self.pts, key: self.key, data })
    }
}

#[derive(Debug, PartialEq)]
pub struct VideoFormat {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub hevc: bool,
    /// SPS and PPS (and VPS for HEVC), which the MP4 file needs up front.
    pub header: Vec<u8>,
}

pub enum Event {
    /// The second one tells how the microphone is kept apart.
    Format(Arc<VideoFormat>, Apart),
    Video(Packet),
    Audio(Sound),
}

#[derive(Default)]
pub struct Buffer {
    keep: i64,
    format: Option<Arc<VideoFormat>>,
    video: VecDeque<Frame>,
    audio: VecDeque<PackedSound>,
    /// How the microphone is kept apart.
    apart: Apart,
    recorder: Option<Sender<Event>>,
    /// The sound that came in since the game was minimized, with its own times. Most of it is never used.
    pause: Option<VecDeque<Sound>>,
    /// How much time was left out so far. What comes in from `resumed` on is moved back by it.
    skipped: i64,
    resumed: i64,
    sound_end: i64,
}

pub type Shared = Arc<Mutex<Buffer>>;

pub struct Snapshot {
    pub format: Arc<VideoFormat>,
    pub video: Vec<Frame>,
    pub audio: Vec<PackedSound>,
    pub apart: Apart,
}

impl Buffer {
    pub fn new(seconds: u32, apart: Apart) -> Self {
        Buffer { keep: seconds as i64 * SECOND, apart, ..Default::default() }
    }

    /// A new encoder session started, such as after the user was in another window. Old frames can share a file with the
    /// new ones only when nothing about the video changed.
    pub fn set_format(&mut self, format: VideoFormat) {
        if self.format.as_deref() == Some(&format) {
            return;
        }
        let format = Arc::new(format);
        self.video.clear();
        self.send(|| Event::Format(format.clone(), self.apart));
        self.format = Some(format);
    }

    /// The game is minimized, so there is nothing to see. This time is left out of the video and the sound.
    pub fn pause(&mut self) {
        if self.pause.is_none() && !self.video.is_empty() {
            self.pause = Some(VecDeque::new());
        }
    }

    /// Goes on with what comes in from `at` on, right after the last picture and sound. Does nothing without a pause.
    pub fn resume(&mut self, at: i64) {
        let Some(held) = self.pause.take() else { return };
        self.skipped = at - self.video_end().max(self.sound_end);
        self.resumed = at;
        for s in held {
            self.push_audio(s);
        }
    }

    fn video_end(&self) -> i64 {
        let fps = self.format.as_ref().map_or(1, |f| f.fps) as i64;
        self.video.back().map_or(0, |v| v.pts + SECOND / fps)
    }

    pub fn push_video(&mut self, mut p: Packet) {
        self.resume(p.pts);
        p.pts -= self.skipped;
        self.send(|| Event::Video(p.clone()));
        let (key, oldest_wanted) = (p.key, p.pts - self.keep);
        self.video.push_back(Frame { pts: p.pts, key, data: Data::Memory(p.data) });
        if !key {
            return;
        }
        // Playback must start on a keyframe, so drop only whole groups of frames.
        while let Some(next) = self.video.iter().skip(1).position(|p| p.key) {
            // The last one of the group, because a break can follow it.
            if self.video[next].pts >= oldest_wanted {
                break;
            }
            self.video.drain(..=next);
        }
    }

    /// The newest frames, which are not on the drive yet.
    pub fn in_memory(&self) -> Vec<Packet> {
        let new = self.video.iter().rev().map_while(|f| match &f.data {
            Data::Memory(d) => Some(Packet { pts: f.pts, key: f.key, data: d.clone() }),
            Data::Drive(_) => None,
        });
        let mut list: Vec<_> = new.collect();
        list.reverse();
        list
    }

    /// Lets go of the memory of frames that are on the drive now.
    pub fn moved(&mut self, places: Vec<(i64, Place)>) {
        let mut places = places.into_iter().rev().peekable();
        for f in self.video.iter_mut().rev() {
            // Newer frames came in meanwhile, and some of the written ones may be gone already.
            while places.next_if(|p| p.0 > f.pts).is_some() {}
            match places.peek() {
                None => break,
                Some(p) if p.0 == f.pts => f.data = Data::Drive(places.next().unwrap().1),
                Some(_) => {}
            }
        }
    }

    pub fn push_audio(&mut self, s: Sound) {
        let video_end = self.video_end();
        if let Some(held) = &mut self.pause
            && s.0.pts - self.skipped >= video_end
        {
            // Pictures of the game come a moment after their sound, but never this much.
            while held.front().is_some_and(|h| h.0.pts < s.0.pts - 2 * SECOND) {
                held.pop_front();
            }
            return held.push_back(s);
        }
        let Some(pc) = self.place(s.0) else { return };
        let s = (pc, s.1.and_then(|mic| self.place(mic)));
        self.sound_end = end(&s.0);
        self.send(|| Event::Audio(s.clone()));
        // The user is in another window for so long that no replay can reach back over it. The sound would fill the memory.
        if self.video.back().is_some_and(|v| s.0.pts - v.pts > self.keep) {
            return;
        }
        let oldest_wanted = self.video.front().map_or(s.0.pts - self.keep, |v| v.pts) - SECOND;
        self.audio.push_back((Packed::new(&s.0), s.1.as_ref().map(Packed::new)));
        while self.audio.front().is_some_and(|a| a.0.pts < oldest_wanted) {
            self.audio.pop_front();
        }
    }

    /// Moves sound to its time in the video. Nothing is left of it when all of it was in the pause.
    fn place(&self, p: Packet) -> Option<Packet> {
        let early = ((self.resumed - p.pts).max(0) * RATE / SECOND * BLOCK) as usize;
        let data = if early == 0 { p.data } else { p.data.get(early..).filter(|d| !d.is_empty())?.into() };
        Some(Packet { pts: p.pts.max(self.resumed) - self.skipped, data, ..p })
    }

    pub fn has_video(&self) -> bool {
        !self.video.is_empty()
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        if self.video.is_empty() {
            return None;
        }
        Some(Snapshot {
            format: self.format.clone()?,
            video: self.video.iter().cloned().collect(),
            audio: self.audio.iter().cloned().collect(),
            apart: self.apart,
        })
    }

    pub fn start_recording(&mut self, sender: Sender<Event>) {
        self.recorder = Some(sender);
        if let Some(f) = self.format.clone() {
            self.send(|| Event::Format(f, self.apart));
        }
    }

    /// Dropping the sender tells the recording thread to finish its file.
    pub fn stop_recording(&mut self) {
        self.recorder = None;
    }

    fn send(&self, event: impl FnOnce() -> Event) {
        if let Some(r) = &self.recorder {
            // Fails only when the recording thread died, and that thread reports its own error.
            let _ = r.send(event());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(pts: i64, key: bool) -> Packet {
        Packet { pts, key, data: Arc::from([0u8].as_slice()) }
    }

    #[test]
    fn keeps_requested_length_and_starts_on_keyframe() {
        let mut b = Buffer::new(5, Apart::No);
        b.set_format(VideoFormat { width: 2, height: 2, fps: 10, bitrate: 1, hevc: false, header: vec![] });
        for i in 0..200 {
            b.push_video(packet(i * SECOND / 10, i % 10 == 0));
            b.push_audio((packet(i * SECOND / 10, false), None));
            let s = b.snapshot().unwrap();
            assert!(s.video[0].key);
            let length = s.video.last().unwrap().pts - s.video[0].pts;
            assert!(length <= 6 * SECOND);
            assert!(i < 50 || length >= 5 * SECOND);
            assert!(s.audio[0].0.pts <= s.video[0].pts, "audio must cover the whole clip");
        }
        assert!(b.audio.len() <= 75);
    }

    #[test]
    fn a_new_start_with_the_same_format_keeps_the_video() {
        let format = || VideoFormat { width: 2, height: 2, fps: 10, bitrate: 1, hevc: false, header: vec![1] };
        for (away, first) in [(2, 0), (4, 0), (5, 5), (60, 60)] {
            let mut b = Buffer::new(5, Apart::No);
            let (sender, events) = std::sync::mpsc::channel();
            b.start_recording(sender);
            b.set_format(format());
            b.push_video(packet(0, true));
            b.push_video(packet(SECOND / 10, false));
            b.set_format(format());
            for i in 0..20 {
                b.push_video(packet(away * SECOND + i * SECOND / 10, i % 10 == 0));
            }
            let s = b.snapshot().unwrap();
            assert_eq!(s.video[0].pts, first * SECOND, "{away} seconds away");
            b.stop_recording();
            assert_eq!(events.iter().filter(|e| matches!(e, Event::Format(..))).count(), 1, "one file");
        }
    }

    #[test]
    fn the_time_in_a_minimized_game_is_left_out() {
        let mut b = Buffer::new(60, Apart::No);
        let (sender, events) = std::sync::mpsc::channel();
        b.start_recording(sender);
        b.set_format(VideoFormat { width: 2, height: 2, fps: 10, bitrate: 1, hevc: false, header: vec![] });
        let tenth = SECOND / 10;
        // Each tenth of a second has its own number as sound.
        let sound = |i: i64| (Packet { pts: i * tenth, key: false, data: (0..4800).flat_map(|_| (i as i16).to_le_bytes().repeat(2)).collect() }, None);
        // Away from 2 to 30 seconds and from 32 to 33. The sound of a moment is always in before its picture, and the new
        // pictures start in the middle of a sound.
        let shown = |i: i64| !(20..300).contains(&i) && !(320..330).contains(&i);
        for i in 0..400 {
            b.push_audio(sound(i));
            if shown(i) {
                b.push_video(packet(i * tenth + if i >= 300 { tenth / 2 } else { 0 }, i % 10 == 0));
            } else {
                b.pause();
            }
        }
        b.stop_recording();
        let s = b.snapshot().unwrap();
        let times: Vec<_> = s.video.iter().map(|v| v.pts).collect();
        assert!(times.windows(2).all(|w| (tenth..=3 * tenth).contains(&(w[1] - w[0]))), "no long stop: {times:?}");
        assert_eq!(times.len(), 110);
        let kept: Vec<_> = s.audio.iter().map(|a| a.0.open()).collect();
        assert!(kept.windows(2).all(|w| end(&w[0]) == w[1].pts), "the sound has no gaps");
        // At every picture after the pauses the sound of the same moment is heard.
        for (v, i) in s.video.iter().zip((0..400).filter(|i| shown(*i))) {
            let a = kept.iter().find(|a| (a.pts..end(a)).contains(&v.pts)).map(|a| i16::from_le_bytes([a.data[0], a.data[1]]) as i64);
            assert_eq!(a, (i < 399 || a.is_some()).then_some(i));
        }
        let (mut pictures, mut sounds) = (Vec::new(), Vec::new());
        for e in events {
            match e {
                Event::Video(p) => pictures.push(p.pts),
                Event::Audio(s) => sounds.push(s.0.pts),
                Event::Format(..) => {}
            }
        }
        assert_eq!((pictures, sounds), (times, kept.iter().map(|a| a.pts).collect()), "a recording gets the same");
    }

    #[test]
    fn sound_stays_small_while_the_video_pauses() {
        let mut b = Buffer::new(5, Apart::No);
        b.set_format(VideoFormat { width: 2, height: 2, fps: 10, bitrate: 1, hevc: false, header: vec![] });
        b.push_video(packet(0, true));
        for i in 0..6000 {
            b.push_audio((packet(i * SECOND / 10, false), None));
        }
        assert!(b.audio.len() <= 51, "{}", b.audio.len());
        b.push_video(packet(600 * SECOND, true));
        b.push_audio((packet(600 * SECOND, false), None));
        let s = b.snapshot().unwrap();
        assert_eq!((s.video.len(), s.audio.len()), (1, 1), "only what came after the pause");
    }

    #[test]
    fn format_change_drops_old_video() {
        let mut b = Buffer::new(5, Apart::No);
        let f = |w| VideoFormat { width: w, height: 2, fps: 10, bitrate: 1, hevc: false, header: vec![] };
        b.set_format(f(2));
        b.push_video(packet(0, true));
        b.set_format(f(4));
        assert!(b.snapshot().is_none());
    }
}
