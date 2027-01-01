//! Cuts a clip shorter without encoding it again. The pictures for the settings come from a process that lives only
//! while a clip is being trimmed (`Crust.exe look`), because video drivers keep memory until their process ends. The new file
//! is made by another one (`Crust.exe trim`).

use crate::buffer::SECOND;
use crate::toast::Look;
use crate::{game, mp4, sound, toast, video};
use std::path::{Path, PathBuf};
use std::io::{BufRead, Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{CreateBitmap, InvalidateRect};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, PROCESS_MODE_BACKGROUND_BEGIN, PROCESS_MODE_BACKGROUND_END, SetPriorityClass,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
use windows::core::{GUID, HSTRING, Interface, Result, w};

/// Added to the name of the clip.
pub const MARK: &str = " trimmed";
/// The shortest clip that can be made.
pub const SHORTEST: i64 = SECOND;
/// The widest picture shown while trimming.
const WIDEST: u32 = 960;

/// A clip can only start at a keyframe, so that is where the start goes. The end can be anywhere.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum End {
    Start,
    Stop,
}

/// What the settings show of the clip that is being trimmed. Times are in units of 100 ns.
#[derive(Default)]
pub struct View {
    /// 0 until the clip is open.
    pub length: i64,
    pub start: i64,
    pub stop: i64,
    pub picture: Option<crate::settings::Picture>,
    /// The user is dragging an end. The start goes to its keyframe after that, or it would jump under the mouse.
    pub held: bool,
    /// It can't be opened.
    pub failed: bool,
    /// Windows has nothing to show its picture with, but it can be cut.
    pub blind: bool,
}

pub struct Trimmer {
    pub clip: PathBuf,
    pub view: Arc<Mutex<View>>,
    /// How big the clip is.
    pub bytes: u64,
    /// The other process ends when this is gone.
    ask: Option<ChildStdin>,
}

/// What the other process sends, before the pixels of a picture: what it is, two values, and the size of the picture.
type Message = [i64; 5];
/// The clip is open: its length, and whether there are no pictures.
const OPENED: i64 = 0;
/// The picture for a start: the time that was asked for, and the one it is at.
const STARTS: i64 = 1;
/// Another picture.
const SHOWS: i64 = 2;

impl Trimmer {
    pub fn new(clip: PathBuf, window: HWND) -> Self {
        let view = Arc::new(Mutex::new(View::default()));
        let start = || Command::new(std::env::current_exe()?).arg("look").arg(&clip).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let ask = match start() {
            Ok(mut looker) => {
                let ask = looker.stdin.take();
                let (shown, window, from) = (view.clone(), window.0 as usize, looker.stdout.take().unwrap());
                std::thread::spawn(move || {
                    receive(from, &shown, || {
                        let _ = unsafe { InvalidateRect(Some(HWND(window as _)), None, false) };
                    });
                    // Lets Windows forget it.
                    let _ = looker.wait();
                });
                ask
            }
            Err(e) => {
                crate::log(&format!("Trim: {e}"));
                view.lock().unwrap().failed = true;
                None
            }
        };
        let bytes = std::fs::metadata(&clip).map_or(0, |m| m.len());
        Trimmer { clip, view, bytes, ask }
    }

    /// The mouse let go of an end.
    pub fn let_go(&mut self) {
        let start = {
            let mut view = self.view.lock().unwrap();
            view.held = false;
            view.start
        };
        if start > 0 {
            self.go(End::Start, start);
        }
    }

    /// Moves one end, as far as the other one allows, and shows the picture there.
    pub fn go(&mut self, end: End, time: i64) {
        let mut view = self.view.lock().unwrap();
        if view.length <= SHORTEST {
            return;
        }
        let time = match end {
            End::Start => time.clamp(0, view.stop - SHORTEST),
            End::Stop => time.clamp(view.start + SHORTEST, view.length),
        };
        *match end {
            End::Start => &mut view.start,
            End::Stop => &mut view.stop,
        } = time;
        drop(view);
        if let Some(ask) = &mut self.ask {
            let _ = writeln!(ask, "{} {time}", if end == End::Start { "start" } else { "stop" });
        }
    }
}

/// Takes what the other process sends until it ends.
fn receive(mut from: impl Read, view: &Mutex<View>, redraw: impl Fn()) {
    let mut next = || -> std::io::Result<(Message, Vec<u8>)> {
        let mut message = [0; 5];
        for value in &mut message {
            let mut bytes = [0; 8];
            from.read_exact(&mut bytes)?;
            *value = i64::from_le_bytes(bytes);
        }
        let mut pixels = vec![0; (message[3] * message[4] * 4) as usize];
        from.read_exact(&mut pixels)?;
        Ok((message, pixels))
    };
    while let Ok(([what, a, b, width, height], pixels)) = next() {
        let made = (!pixels.is_empty()).then(|| unsafe { CreateBitmap(width as i32, height as i32, 1, 32, Some(pixels.as_ptr() as _)) });
        let mut view = view.lock().unwrap();
        match what {
            OPENED => (view.length, view.stop, view.blind) = (a, a, b != 0),
            // Unless it was moved again meanwhile.
            STARTS if view.start == a && !view.held => view.start = b,
            _ => {}
        }
        if let Some(made) = made.filter(|m| !m.is_invalid()) {
            view.picture = Some(crate::settings::Picture(made));
        }
        drop(view);
        redraw();
    }
    let mut view = view.lock().unwrap();
    if view.length == 0 {
        view.failed = true;
        drop(view);
        redraw();
    }
}

/// The other process: sends the pictures that are asked for.
pub fn look(clip: &Path) {
    let (ask, asked) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(std::result::Result::ok) {
            if let Some((end, Ok(time))) = line.split_once(' ').map(|(end, time)| (end, time.parse())) {
                let _ = ask.send((if end == "start" { End::Start } else { End::Stop }, time));
            }
        }
        // Nobody looks anymore.
        std::process::exit(0);
    });
    let watching = unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).and_then(|_| watch(clip, &asked))
    };
    if let Err(e) = watching {
        crate::log(&format!("Trim: {}", e.message()));
    }
}

fn send(message: Message, pixels: &[u8]) -> Result<()> {
    let mut out = std::io::stdout().lock();
    let head: Vec<u8> = message.iter().flat_map(|v| v.to_le_bytes()).collect();
    Ok(out.write_all(&head).and_then(|_| out.write_all(pixels)).and_then(|_| out.flush())?)
}

/// The clip as pictures that fit the settings, or as it is in the file when Windows can't decode it.
struct Pictures {
    reader: IMFSourceReader,
    size: Option<(u32, u32)>,
    length: i64,
    frame: i64,
    device: Option<IDXGIDevice>,
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

unsafe fn open(clip: &Path, chip: bool) -> Result<Pictures> {
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 4)?;
        let attributes = attributes.unwrap();
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        // Or the decoder holds back every picture until it has several more: 100 ms instead of 15 for each.
        attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;
        let mut device = None;
        if chip {
            let made = video::create_device(None)?.0;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&made, token)?;
            attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
            device = Some(made.cast()?);
        }
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(clip), &attributes)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        let native = reader.GetNativeMediaType(VIDEO, 0)?;
        let (size, rate) = (native.GetUINT64(&MF_MT_FRAME_SIZE)?, native.GetUINT64(&MF_MT_FRAME_RATE)?);
        let (width, height) = ((size >> 32) as u32, size as u32);
        // Never made bigger. Video needs even sizes.
        let to = width.min(WIDEST);
        let (to, high) = (to & !1, (height as u64 * to as u64 / width.max(1) as u64) as u32 & !1);
        let rgb = MFCreateMediaType()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        rgb.SetUINT64(&MF_MT_FRAME_SIZE, mp4::pack(to, high))?;
        rgb.SetUINT32(&MF_MT_DEFAULT_STRIDE, to * 4)?;
        let size = reader.SetCurrentMediaType(VIDEO, None, &rgb).is_ok().then_some((to, high));
        let length = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?;
        let length = length.Anonymous.Anonymous.Anonymous.uhVal as i64;
        let frame = SECOND * (rate as u32).max(1) as i64 / (rate >> 32).max(1) as i64;
        Ok(Pictures { reader, size, length, frame, device })
    }
}

impl Pictures {
    fn seek(&self, time: i64) -> Result<()> {
        unsafe {
            if let Some(device) = &self.device {
                // A game that is being played goes first.
                let _ = device.SetGPUThreadPriority(if game::current().is_some() { -7 } else { 0 });
            }
            // Past the last picture there would be nothing.
            let time = time.min(self.length - 2 * self.frame).max(0);
            self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(time))
        }
    }

    /// The next picture and its time. None at the end.
    fn next(&self) -> Result<Option<(i64, IMFSample)>> {
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            unsafe { self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))? };
            if let Some(sample) = sample {
                return Ok(Some((time, sample)));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    }

    /// Sends a picture, or only the message when there is none.
    fn show(&self, what: i64, a: i64, b: i64, sample: &IMFSample) -> Result<()> {
        let Some((width, height)) = self.size else { return send([what, a, b, 0, 0], &[]) };
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut bytes) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut bytes))?;
            let need = width as usize * height as usize * 4;
            let sent = if bytes as usize >= need {
                send([what, a, b, width as i64, height as i64], std::slice::from_raw_parts(data, need))
            } else {
                Err(MF_E_BUFFERTOOSMALL.into())
            };
            buffer.Unlock()?;
            sent
        }
    }
}

/// Opens the clip and shows what is asked for. Only the newest question counts.
unsafe fn watch(clip: &Path, asked: &Receiver<(End, i64)>) -> Result<()> {
    let mut pictures = unsafe { open(clip, true).ok().filter(|p| p.size.is_some()).map_or_else(|| open(clip, false), Ok)? };
    send([OPENED, pictures.length, pictures.size.is_none() as i64, 0, 0], &[])?;
    let mut chip = pictures.device.is_some();
    let mut question = Some((End::Start, 0));
    loop {
        let Some((end, time)) = question.take().or_else(|| asked.recv().ok()) else { return Ok(()) };
        // More may have come while the last picture was made.
        let (end, time) = asked.try_iter().last().unwrap_or((end, time));
        let mut look = || -> Result<()> {
            pictures.seek(time)?;
            let mut last = None;
            while let Some((at, sample)) = pictures.next()? {
                if end == End::Start {
                    return pictures.show(STARTS, time, at.min(time), &sample);
                }
                // The keyframe first, so there is something to see while dragging.
                if last.is_none() {
                    pictures.show(SHOWS, 0, 0, &sample)?;
                }
                last = Some(sample);
                question = asked.try_iter().last();
                if question.is_some() {
                    return Ok(());
                }
                if at + pictures.frame * 3 / 2 >= time {
                    break;
                }
            }
            last.map_or(Ok(()), |sample| pictures.show(SHOWS, 0, 0, &sample))
        };
        if let Err(e) = look() {
            if !chip {
                return Err(e);
            }
            // Some video chips say they can and then don't.
            crate::log(&format!("Trim: without the video chip, because: {}", e.message()));
            chip = false;
            pictures = unsafe { open(clip, false)? };
            question = Some((end, time));
        }
    }
}

/// The name for a cut clip, next to the one it comes from.
fn new_name(clip: &Path) -> PathBuf {
    let stem = clip.file_stem().unwrap_or_default().to_string_lossy();
    // Cut again: the mark is there already.
    let stem = stem.split_once(MARK).map_or(&*stem, |(before, _)| before);
    let name = |end: &str| clip.with_file_name(format!("{stem}{MARK}{end}.mp4"));
    std::iter::once(name("")).chain((2..).map(|n| name(&format!(" ({n})")))).find(|p| !p.exists()).unwrap()
}

/// Makes a new clip of a part of another one, and tells about it. `volume` is for Crust's own sounds.
pub fn run(arguments: &[String], volume: u32) {
    let [start, stop, clip] = arguments else { return };
    let (Ok(start), Ok(stop)) = (start.parse(), stop.parse()) else { return };
    let clip = Path::new(clip);
    let playing = game::current().is_some();
    unsafe {
        // The game goes first, also on the drive.
        let _ = SetPriorityClass(GetCurrentProcess(), if playing { PROCESS_MODE_BACKGROUND_BEGIN } else { BELOW_NORMAL_PRIORITY_CLASS });
        crate::screens::be_sharp();
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if playing || std::fs::metadata(clip).is_ok_and(|m| m.len() > 500_000_000) {
        toast::show(if playing { "Trimming your clip|Slower while you play" } else { "Trimming your clip" }, Look::On, None);
    }
    let made = cut(clip, start, stop);
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_END) };
    let (text, look, notes) = match &made {
        Ok(_) => ("Trimmed clip saved", Look::On, sound::SAVED),
        Err(e) => {
            crate::log(&format!("Trim: {e}"));
            ("Could not trim the clip", Look::Problem, sound::PROBLEM)
        }
    };
    unsafe {
        // The list of clips may be open.
        if let Ok(settings) = FindWindowW(w!("CrustSettings"), None) {
            let _ = PostMessageW(Some(settings), crate::settings::WM_TRIMMED, WPARAM(0), LPARAM(0));
        }
    }
    let toast = toast::show(text, look, made.ok());
    sound::play(notes, volume);
    let _ = toast.join();
}

fn cut(clip: &Path, start: i64, stop: i64) -> std::result::Result<PathBuf, String> {
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| e.message().to_string())? };
    let to = new_name(clip);
    let result = cut_file(clip, &to, start, stop, None).map(|from| {
        for (old, new) in mp4::part_names(clip).iter().zip(mp4::part_names(&to)).filter(|(old, _)| old.exists()) {
            // The clip itself matters more.
            if let Err(e) = cut_file(old, &new, start, stop, Some(from)) {
                crate::log(&format!("Trim: sound file: {e}"));
            }
        }
        to
    });
    let _ = unsafe { MFShutdown() };
    result
}

/// Gets its real name when it is complete.
fn cut_file(from: &Path, to: &Path, start: i64, stop: i64, zero: Option<i64>) -> std::result::Result<i64, String> {
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let made = unsafe { copy(from, &part, start, stop, zero) }.map_err(|e| format!("{} ({:#010x})", e.message(), e.code().0));
    let made = made.and_then(|zero| std::fs::rename(&part, to).map(|_| zero).map_err(|e| e.to_string()));
    if made.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    made
}

fn is_key(sample: &IMFSample) -> bool {
    unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint) }.is_ok_and(|k| k != 0)
}

/// Copies the video and sound between two times into a new file, from the last keyframe before the start.
/// `zero` is the time that becomes 0, for sound without video. Returns that time.
#[allow(non_upper_case_globals)] // Windows' own names
unsafe fn copy(from: &Path, to: &Path, start: i64, stop: i64, mut zero: Option<i64>) -> Result<i64> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(from), None)?;
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.unwrap();
        // The name does not tell yet. Writing may slow down reading, or a slow drive would fill the memory.
        attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(to), None, &attributes)?;

        // For every track of the clip: its number in the new file and whether it is video. None once it is done.
        let mut tracks = Vec::new();
        for stream in 0.. {
            let Ok(kind) = reader.GetNativeMediaType(stream, 0) else { break };
            let video = match kind.GetGUID(&MF_MT_MAJOR_TYPE)? {
                MFMediaType_Video => true,
                MFMediaType_Audio => false,
                _ => {
                    reader.SetStreamSelection(stream, false)?;
                    tracks.push(None);
                    continue;
                }
            };
            reader.SetStreamSelection(stream, true)?;
            // Same type in and out: it is copied, not encoded again.
            let track = writer.AddStream(&kind)?;
            writer.SetInputMediaType(track, &kind, None)?;
            tracks.push(Some((track, video)));
        }
        // The video goes to the keyframe before the time asked for, but the sound to that time itself. So the keyframe is
        // looked up first, and then both go there. A little later, or rounding could end at the keyframe before it.
        let mut first = zero.unwrap_or(start);
        if zero.is_none() {
            reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(start))?;
            let mut flags = 0;
            while flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 == 0 {
                let (mut time, mut sample) = (0, None);
                reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
                if sample.is_some_and(|s| is_key(&s)) {
                    first = time.min(start) + 1_000;
                    break;
                }
            }
        }
        reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(first))?;
        writer.BeginWriting()?;

        let write = |track: u32, video: bool, time: i64, sample: &IMFSample, zero: i64| -> Result<()> {
            let time = time - zero;
            // Sound that is mostly from before the first picture.
            if !video && time < -sample.GetSampleDuration().unwrap_or(0) / 2 {
                return Ok(());
            }
            sample.SetSampleTime(time.max(0))?;
            if let Ok(decode) = sample.GetUINT64(&MFSampleExtension_DecodeTimestamp) {
                sample.SetUINT64(&MFSampleExtension_DecodeTimestamp, (decode as i64 - zero).max(0) as u64)?;
            }
            writer.WriteSample(track, sample)
        };
        // Sound that came before the first picture.
        let mut early = Vec::new();
        while tracks.iter().any(Option::is_some) {
            let (mut stream, mut flags, mut time, mut sample) = (0, 0, 0, None);
            let all = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
            reader.ReadSample(all, 0, Some(&mut stream), Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            let Some((track, video)) = tracks[stream as usize] else { continue };
            if let Some(sample) = sample {
                // Pictures can be in another order than they are shown in. Cut in the order they are stored in, all that
                // the last ones need is there.
                let decode = sample.GetUINT64(&MFSampleExtension_DecodeTimestamp).map_or(time, |t| t as i64);
                if decode >= stop {
                    tracks[stream as usize] = None;
                    reader.SetStreamSelection(stream, false)?;
                    continue;
                }
                if video && zero.is_none() {
                    // Windows sometimes starts a few pictures too early. Without their keyframe they are useless.
                    if !is_key(&sample) {
                        continue;
                    }
                    zero = Some(time.min(decode));
                    for (track, time, sample) in early.drain(..) {
                        write(track, false, time, &sample, zero.unwrap())?;
                    }
                }
                match zero {
                    Some(zero) => write(track, video, time, &sample, zero)?,
                    None => early.push((track, time, sample)),
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                tracks[stream as usize] = None;
            }
        }
        writer.Finalize()?;
        zero.ok_or_else(|| MF_E_INVALIDMEDIATYPE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_clip_gets_a_free_name() {
        let folder = std::env::temp_dir().join(format!("crust-trim-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let clip = folder.join("GAME 1.mp4");
        assert_eq!(new_name(&clip), folder.join("GAME 1 trimmed.mp4"));
        std::fs::write(folder.join("GAME 1 trimmed.mp4"), "").unwrap();
        for from in [clip, folder.join("GAME 1 trimmed.mp4"), folder.join("GAME 1 trimmed (2).mp4")] {
            assert_eq!(new_name(&from), folder.join("GAME 1 trimmed (2).mp4"));
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// CRUST_CLIP, CRUST_START and CRUST_STOP in seconds. Makes the new clip next to it.
    #[test]
    #[ignore = "needs a clip"]
    fn cut_a_clip() {
        let seconds = |name: &str| (std::env::var(name).unwrap().parse::<f64>().unwrap() * SECOND as f64) as i64;
        let clip = PathBuf::from(std::env::var("CRUST_CLIP").unwrap());
        let began = std::time::Instant::now();
        println!("made {:?} in {:?}", cut(&clip, seconds("CRUST_START"), seconds("CRUST_STOP")).unwrap(), began.elapsed());
    }

    #[test]
    fn the_settings_get_what_the_other_process_sends() {
        let bytes = |m: Message| m.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        let sent = [bytes([OPENED, 900, 0, 0, 0]), bytes([STARTS, 70, 60, 2, 1]), vec![9; 8], bytes([STARTS, 80, 60, 0, 0])].concat();
        let view = Mutex::new(View { start: 70, ..Default::default() });
        receive(&sent[..], &view, || {});
        let v = view.lock().unwrap();
        // The last one is about a start that was left again.
        assert_eq!((v.length, v.stop, v.start, v.picture.is_some(), v.failed), (900, 900, 60, true, false));
        drop(v);
        let view = Mutex::new(View { start: 70, held: true, ..Default::default() });
        receive(&sent[..], &view, || {});
        assert_eq!(view.lock().unwrap().start, 70, "it stays under the mouse");
        let view = Mutex::new(View::default());
        receive(&[][..], &view, || {});
        assert!(view.lock().unwrap().failed);
    }
}
