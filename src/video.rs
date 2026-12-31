use crate::buffer::{SECOND, Shared, VideoFormat};
use crate::config::Config;
use crate::duplicate::{Duplicate, Next};
use crate::encoder::{Encoder, Settings};
use crate::game::{self, Game};
use crate::{now, screens};
use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::*;
use windows::Graphics::SizeInt32;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIDevice, IDXGIFactory1, IDXGIOutput6};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::{
    GdipCreateBitmapFromScan0, GdipDisposeImage, GdipSaveImageToFile, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput,
};
use windows::Win32::System::Threading::*;
use windows::Win32::System::WinRT::Direct3D11::*;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, IsIconic, IsWindow, SM_CMONITORS};
use windows::core::{GUID, HSTRING, IInspectable, Interface, Result, factory};

/// A request from the main thread to save the latest captured frame as a PNG.
pub struct ShotRequest {
    pub folder: PathBuf,
    pub kind: String,
    pub done: Box<dyn FnOnce(std::result::Result<PathBuf, String>) + Send>,
}

pub fn run(shared: &Shared, config: &Config, stop: &AtomicBool, shots: mpsc::Receiver<ShotRequest>, report: impl Fn(&str)) {
    if config.priority_boost {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
    }
    let mut last_error = String::new();
    let mut active_game = None;
    while !stop.load(Ordering::Relaxed) {
        // Ends normally when the display changes, then starts again with the new size.
        if let Err(e) = session(shared, config, stop, &mut active_game, &shots) {
            let text = format!("{} ({:#010x})", e.message(), e.code().0);
            if text != last_error {
                report(&text);
                last_error = text;
            }
            while let Ok(req) = shots.try_recv() {
                (req.done)(Err("Nothing captured yet".into()));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// Changes when another monitor should be recorded. Cheap enough to ask every second.
fn screens_now(config: &Config) -> (HMONITOR, i32) {
    // Only a chosen monitor can come back when one is plugged in.
    let count = if config.monitor.is_empty() { 0 } else { unsafe { GetSystemMetrics(SM_CMONITORS) } };
    (screens::main(), count)
}

/// Picks the monitor for `monitor = "auto"` (follows the active game) or falls back to `screens::find`.
fn pick_monitor(config: &Config, active_game: &mut Option<Game>) -> (HMONITOR, i32) {
    if !config.monitor.eq_ignore_ascii_case("auto") {
        return screens::find(&config.monitor);
    }
    if let Some(current) = game::current() {
        *active_game = Some(current);
    } else if active_game.is_some_and(|g| !g.is_running()) {
        *active_game = None;
    }
    if let Some(g) = *active_game {
        let monitor = g.monitor();
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !monitor.is_invalid() && unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            return (monitor, screens::rate(monitor));
        }
    }
    let main = screens::main();
    (main, screens::rate(main))
}

/// Picks a recording frame rate that evenly divides `refresh_hz` within encoder limits (10..=240).
fn synced_fps(refresh_hz: i32) -> u32 {
    if refresh_hz <= 0 {
        return 60;
    }
    let hz = refresh_hz as u32;
    if hz <= 240 {
        return hz.clamp(10, 240);
    }
    let divisor = hz.div_ceil(240);
    (hz / divisor).clamp(10, 240)
}

fn open_encoder(device: &ID3D11Device, width: u32, height: u32, fps: u32, bitrate: u32, hevc: bool, allow_step_down: bool) -> Result<(Encoder, u32)> {
    match Encoder::new(device, Settings { width, height, fps, bitrate, hevc }) {
        Ok(encoder) => Ok((encoder, fps)),
        Err(first_err) if allow_step_down && fps > 60 => {
            // If the hardware encoder rejects a high monitor refresh rate, try half Hz (exact 2:1 sync), then 60.
            let mut candidates = Vec::new();
            let half = fps / 2;
            if half >= 30 {
                candidates.push(half);
            }
            if half != 60 {
                candidates.push(60);
            }
            for fallback in candidates {
                if let Ok(encoder) = Encoder::new(device, Settings { width, height, fps: fallback, bitrate, hevc }) {
                    return Ok((encoder, fallback));
                }
            }
            Err(first_err)
        }
        Err(e) => Err(e),
    }
}

fn session(
    shared: &Shared,
    config: &Config,
    stop: &AtomicBool,
    active_game: &mut Option<Game>,
    shots: &mpsc::Receiver<ShotRequest>,
) -> Result<()> {
    unsafe {
        let game_window_mode = config.monitor.eq_ignore_ascii_case("game");
        let screens_before = screens_now(config);
        let (monitor, screen, mut captured_window) = if game_window_mode {
            // Wait quietly until a game window is open and visible (not minimized).
            let game = loop {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                while let Ok(req) = shots.try_recv() {
                    (req.done)(Err("No game window captured yet".into()));
                }
                if let Some(current) = game::current() {
                    *active_game = Some(current);
                } else if active_game.is_some_and(|g| !g.is_running() || !IsWindow(Some(g.window())).as_bool()) {
                    *active_game = None;
                }
                if let Some(g) = *active_game
                    && IsWindow(Some(g.window())).as_bool()
                    && !IsIconic(g.window()).as_bool()
                {
                    break g;
                }
                std::thread::sleep(Duration::from_millis(250));
            };
            let mon = game.monitor();
            (mon, screens::rate(mon), Some(game.window()))
        } else {
            let (mon, hz) = pick_monitor(config, active_game);
            (mon, hz, None)
        };

        let (adapter, is_hdr) = match adapter_for_monitor(monitor) {
            Some((adapter, hdr)) => (Some(adapter), hdr),
            None => (None, false),
        };
        if is_hdr {
            log_aside("The captured monitor has HDR enabled. Clips are recorded in 8-bit SDR, so bright areas may look washed out.".into());
        }
        let (device, context) = create_device_for(adapter.as_ref()).or_else(|_| create_device())?;
        let requested_fps = config.fps.unwrap_or_else(|| synced_fps(screen));
        let bitrate = config.bitrate_mbps * 1_000_000;

        let mut source = Source::new(&device, &context, monitor, &mut captured_window, config)?;
        let (screen_width, screen_height) = source.size();
        if screen_width < 2 || screen_height < 2 {
            std::thread::sleep(Duration::from_millis(250));
            return Ok(());
        }
        // H.264 needs even sizes.
        let (width, height) =
            config.video_size.unwrap_or((screen_width & !1, screen_height & !1));

        let (mut encoder, fps) = open_encoder(&device, width, height, requested_fps, bitrate, config.hevc, config.fps.is_none())?;
        if config.fps.is_none() {
            log_aside(format!("Synced recording frame rate to {screen} Hz monitor ({fps} FPS)."));
        }
        let mut converter = Converter::new(&device, &context, screen_width, screen_height, width, height, fps, config.stretch)?;
        let period = SECOND / fps as i64;
        let sync_arrivals = screen > 0 && fps as i32 == screen && source.is_newer();
        let signal = source.start(fps, screen, sync_arrivals)?;
        let (encoder_hevc, bitrate) = (encoder.hevc, encoder.bitrate);

        let timer = Timer::new()?;
        let mut start = now();
        let mut frame = 0i64;
        let mut last_pts = i64::MIN;
        let mut last_new = false;
        let mut synced_first = false;
        let mut have_format = false;
        // Stays set while the encoder is too busy to take it.
        let mut is_new = false;
        let (mut new, mut late, mut refused) = (0, 0, 0);
        let _ = SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS);
        let mut help = Help::default();

        while !stop.load(Ordering::Relaxed) {
            // If the PC fell behind, skip to the current frame instead of rushing through old ones.
            let next = (frame + 1).max((now() - start) * fps as i64 / SECOND);
            late += next - frame - 1;
            help.lost += next - frame - 1;
            help.frames += next - frame;
            let minute = next / (60 * fps as i64) > frame / (60 * fps as i64);
            frame = next;
            if minute {
                // Tells where a choppy video comes from: few new pictures in a moving game mean that the game itself was slow.
                log_aside(format!(
                    "Last minute at {fps} FPS on a {screen} Hz screen: {} new pictures a second, {late} frames skipped because Crust ran late, {refused} because the encoder was busy",
                    new / 60
                ));
                (new, late, refused) = (0, 0, 0);
            }
            let mut pts = start + frame * SECOND / fps as i64;
            let got_new = if let Some(sig) = &signal {
                let earliest = pts - period / 3;
                let deadline = if last_new { pts + period / 3 } else { pts };
                let mut got = if now() >= earliest {
                    sig.reset();
                    match source.next(&mut converter)? {
                        Next::New => true,
                        Next::Same => false,
                        Next::Changed => return Ok(()),
                    }
                } else {
                    false
                };
                if !got {
                    // Single wait per frame: wakes directly on FrameArrived or the static-screen deadline.
                    loop {
                        let signaled = timer.wait_until_or_signal(deadline, sig.handle())?;
                        let after = match source.next(&mut converter)? {
                            Next::New => true,
                            Next::Same => false,
                            Next::Changed => return Ok(()),
                        };
                        if after {
                            if now() < earliest {
                                timer.wait_until(earliest)?;
                                if matches!(source.next(&mut converter)?, Next::Changed) {
                                    return Ok(());
                                }
                            }
                            got = true;
                            break;
                        }
                        if !signaled || now() >= deadline {
                            break;
                        }
                    }
                }
                if got {
                    let arrived = now();
                    if !synced_first {
                        start = arrived - frame * SECOND / fps as i64;
                        synced_first = true;
                    } else {
                        start += phase_nudge(arrived - pts, period);
                    }
                    pts = start + frame * SECOND / fps as i64;
                }
                got
            } else {
                timer.wait_until(pts)?;
                match source.next(&mut converter)? {
                    Next::New => true,
                    Next::Same => false,
                    Next::Changed => return Ok(()),
                }
            };
            last_new = got_new;
            if got_new {
                new += 1;
                is_new = true;
            }

            while let Ok(req) = shots.try_recv() {
                match source.current_texture() {
                    Ok(None) => (req.done)(Err("Nothing captured yet".into())),
                    Ok(Some(tex)) => match read_bgra_texture(&device, &context, &tex) {
                        Ok((w, h, pixels)) => {
                            std::thread::spawn(move || {
                                let res = crate::mp4::new_path_ext(&req.folder, &req.kind, "png")
                                    .map_err(|e| e.to_string())
                                    .and_then(|path| save_png(&path, w, h, pixels).map(|()| path));
                                (req.done)(res);
                            });
                        }
                        Err(e) => (req.done)(Err(e.message().to_string())),
                    },
                    Err(e) => (req.done)(Err(e.message().to_string())),
                }
            }

            encoder.poll(|p| {
                let mut buffer = shared.lock().unwrap();
                if !have_format {
                    let header = parameter_sets(&p.data, encoder_hevc);
                    if !p.key || header.is_empty() {
                        return;
                    }
                    buffer.set_format(VideoFormat { width, height, fps, bitrate, hevc: encoder_hevc, header });
                    have_format = true;
                }
                buffer.push_video(p);
            })?;

            // A still screen is encoded again, so the video keeps a constant frame rate for editors.
            if converter.input.is_some() {
                // In synced mode the frame just arrived; in timer mode it arrived right after the previous tick.
                let raw_pts = if signal.is_some() { pts } else { pts - period };
                let sample_pts = raw_pts.max(last_pts.saturating_add(1));
                last_pts = sample_pts;
                let taken = encoder.encode(&converter, is_new, sample_pts)?;
                is_new &= !taken;
                refused += !taken as i64;
                help.lost += !taken as i64;
            }
            if config.priority_boost && encoder.is_chip() && help.is_needed(fps) {
                let _ = SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS);
                log_aside("The PC is too busy to record every frame, so Crust now runs before other programs.".into());
            }

            if frame % (3 * fps as i64) == 0 {
                device.GetDeviceRemovedReason()?;
                if config.fps.is_none() && screens::rate(monitor) != screen {
                    return Ok(());
                }
                if let Some(hwnd) = captured_window {
                    let switched = game::current().is_some_and(|g| g.window() != hwnd);
                    let gone = !IsWindow(Some(hwnd)).as_bool() || active_game.is_some_and(|g| !g.is_running());
                    if switched || gone {
                        return Ok(());
                    }
                } else if game_window_mode {
                    let switched = game::current().is_some_and(|g| active_game.is_none_or(|a| a.window() != g.window()));
                    let gone = active_game.is_none_or(|g| !g.is_running());
                    if switched || gone {
                        return Ok(());
                    }
                } else if config.monitor.eq_ignore_ascii_case("auto") {
                    if pick_monitor(config, active_game).0 != monitor {
                        return Ok(());
                    }
                } else if screens_now(config) != screens_before {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// Copies a captured BGRA texture from the GPU into tightly packed opaque BGRA bytes.
unsafe fn read_bgra_texture(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
) -> Result<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: desc.Format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        context.CopyResource(&staging, texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let (w, h) = (desc.Width as usize, desc.Height as usize);
        let mut out = vec![0u8; w * h * 4];
        for row in 0..h {
            let src = std::slice::from_raw_parts((mapped.pData as *const u8).add(row * mapped.RowPitch as usize), w * 4);
            let dst = &mut out[row * w * 4..(row + 1) * w * 4];
            dst.copy_from_slice(src);
            for px in dst.chunks_exact_mut(4) {
                px[3] = 0xFF;
            }
        }
        context.Unmap(&staging, 0);
        Ok((desc.Width, desc.Height, out))
    }
}

/// Encodes opaque BGRA pixels to a PNG file using Windows GDI+.
fn save_png(path: &Path, width: u32, height: u32, mut pixels: Vec<u8>) -> std::result::Result<(), String> {
    // Built-in Windows GDI+ PNG encoder CLSID: {557CF406-1A04-11D3-9A73-0000F81EF32E}.
    const PNG_ENCODER: GUID = GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
    const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x26200A;
    for px in pixels.chunks_exact_mut(4) {
        px[3] = 0xFF;
    }
    unsafe {
        let mut token = 0;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()).0 != 0 {
            return Err("Could not start GDI+".into());
        }
        let mut bitmap = std::ptr::null_mut();
        let created = GdipCreateBitmapFromScan0(
            width as i32,
            height as i32,
            (width * 4) as i32,
            PIXEL_FORMAT_32BPP_ARGB,
            Some(pixels.as_mut_ptr()),
            &mut bitmap,
        );
        let saved = if created.0 == 0 && !bitmap.is_null() {
            let status = GdipSaveImageToFile(bitmap as _, &HSTRING::from(path), &PNG_ENCODER, std::ptr::null());
            GdipDisposeImage(bitmap as _);
            status.0 == 0
        } else {
            false
        };
        GdiplusShutdown(token);
        if saved { Ok(()) } else { Err("Could not save PNG".into()) }
    }
}

/// Logs without waiting for the disk: on a USB hard disk one line stopped the video for a quarter of a second.
fn log_aside(text: String) {
    std::thread::spawn(move || crate::log(&text));
}

/// Decides when Crust must run before other programs. On a full CPU the driver feeds the video chip too late
/// without it. But it took 3% of the FPS in VALORANT and 10% of the slowest ones, so only when frames get lost.
#[derive(Default)]
struct Help {
    frames: i64,
    lost: i64,
    given: bool,
}

impl Help {
    /// True once, after 5 seconds in which one frame in ten was lost.
    fn is_needed(&mut self, fps: u32) -> bool {
        if self.given || self.frames < 5 * fps as i64 {
            return false;
        }
        self.given = self.lost * 10 >= self.frames;
        (self.frames, self.lost) = (0, 0);
        self.given
    }
}

/// Where the pictures of the screen come from.
enum Source {
    Newer(Newer),
    Older(Duplicate),
}

impl Source {
    fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        monitor: HMONITOR,
        captured_window: &mut Option<HWND>,
        config: &Config,
    ) -> Result<Self> {
        let newer = Newer::new(device, monitor, captured_window, config);
        // The newer way costs a little less and knows every screen and window, so the older one is only for a border
        // that can't be hidden on full-monitor capture, or when Windows refuses.
        if captured_window.is_none() && !newer.as_ref().is_ok_and(|n| n.no_border) {
            match Duplicate::new(device, context, monitor, config.mouse) {
                Ok(d) => return Ok(Source::Older(d)),
                Err(e) => log_aside(format!("Older screen capture: {}", e.message())),
            }
        }
        Ok(Source::Newer(newer?))
    }

    fn is_newer(&self) -> bool {
        matches!(self, Source::Newer(_))
    }

    fn start(&mut self, fps: u32, screen: i32, sync_arrivals: bool) -> Result<Option<Arc<FrameSignal>>> {
        match self {
            Source::Newer(n) => n.start(fps, screen, sync_arrivals),
            Source::Older(_) => Ok(None),
        }
    }

    fn size(&self) -> (u32, u32) {
        match self {
            Source::Newer(n) => (n.size.Width as u32, n.size.Height as u32),
            Source::Older(o) => (o.width, o.height),
        }
    }

    /// Hands the newest picture to the converter.
    fn next(&mut self, converter: &mut Converter) -> Result<Next> {
        match self {
            Source::Newer(n) => n.next(converter),
            Source::Older(o) => {
                let next = o.next()?;
                if let Next::New = next {
                    converter.set_input(&o.picture)?;
                }
                Ok(next)
            }
        }
    }

    fn current_texture(&self) -> Result<Option<ID3D11Texture2D>> {
        match self {
            Source::Newer(n) => match &n.picture {
                None => Ok(None),
                Some(f) => {
                    let access: IDirect3DDxgiInterfaceAccess = f.Surface()?.cast()?;
                    Ok(Some(unsafe { access.GetInterface::<ID3D11Texture2D>()? }))
                }
            },
            Source::Older(o) => Ok(Some(o.picture.clone())),
        }
    }
}

struct Newer {
    pool: Direct3D11CaptureFramePool,
    capture: GraphicsCaptureSession,
    size: SizeInt32,
    no_border: bool,
    arrived_token: Option<i64>,
    /// Kept until the next one arrives for still-screen repeats and screenshots. With 3 pool buffers,
    /// Windows still has 2 free buffers to pipeline the next refreshes without stalling.
    picture: Option<Direct3D11CaptureFrame>,
}

impl Newer {
    fn new(device: &ID3D11Device, monitor: HMONITOR, captured_window: &mut Option<HWND>, config: &Config) -> Result<Self> {
        unsafe {
            let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = match *captured_window {
                Some(hwnd) => match interop.CreateForWindow(hwnd) {
                    Ok(item) => item,
                    Err(e) => {
                        log_aside(format!("Game window capture unavailable ({}), falling back to monitor.", e.message()));
                        *captured_window = None;
                        interop.CreateForMonitor(monitor)?
                    }
                },
                None => interop.CreateForMonitor(monitor)?,
            };
            let size = item.Size()?;
            let winrt: IDirect3DDevice =
                CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &winrt,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                3,
                size,
            )?;
            let capture = pool.CreateCaptureSession(&item)?;
            // Hides the yellow border. Windows 10 does not have this switch.
            let no_border = capture.SetIsBorderRequired(false).is_ok();
            if !config.mouse {
                let _ = capture.SetIsCursorCaptureEnabled(false);
            }
            Ok(Newer { pool, capture, size, no_border, arrived_token: None, picture: None })
        }
    }

    fn start(&mut self, fps: u32, screen: i32, sync_arrivals: bool) -> Result<Option<Arc<FrameSignal>>> {
        // Windows throttles WGC to 60 Hz unless SetMinUpdateInterval is set. When matching or exceeding the
        // display refresh rate, ask for 1 ms so DWM delivers every refresh without rounding up to 2 refreshes.
        let min_interval = if screen > 0 && fps as i32 >= screen {
            10_000
        } else {
            (SECOND / fps as i64 / 2).max(10_000)
        };
        if let Err(e) = self.capture.SetMinUpdateInterval(TimeSpan { duration: min_interval })
            && fps > 60
        {
            log_aside(format!("Could not set high-FPS capture interval ({}).", e.message()));
        }
        let signal = if sync_arrivals {
            let signal = Arc::new(FrameSignal::new()?);
            let signal_cb = signal.clone();
            let token = self.pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                move |_, _| {
                    signal_cb.set();
                    Ok(())
                },
            ))?;
            self.arrived_token = Some(token);
            Some(signal)
        } else {
            None
        };
        self.capture.StartCapture()?;
        Ok(signal)
    }

    fn next(&mut self, converter: &mut Converter) -> Result<Next> {
        let mut next = Next::Same;
        for _ in 0..4 {
            let Ok(f) = self.pool.TryGetNextFrame() else { break };
            if f.ContentSize()? != self.size {
                let _ = f.Close();
                return Ok(Next::Changed);
            }
            if let Some(old) = self.picture.replace(f) {
                old.Close()?;
            }
            next = Next::New;
        }
        if matches!(next, Next::New)
            && let Some(f) = &self.picture
        {
            let access: IDirect3DDxgiInterfaceAccess = f.Surface()?.cast()?;
            converter.set_input(&unsafe { access.GetInterface::<ID3D11Texture2D>()? })?;
        }
        Ok(next)
    }
}

impl Drop for Newer {
    fn drop(&mut self) {
        if let Some(token) = self.arrived_token {
            let _ = self.pool.RemoveFrameArrived(token);
        }
        let _ = self.capture.Close();
        let _ = self.pool.Close();
    }
}

/// Auto-reset Win32 event signaled by WGC's free-threaded FrameArrived callback.
struct FrameSignal(HANDLE);

unsafe impl Send for FrameSignal {}
unsafe impl Sync for FrameSignal {}

impl FrameSignal {
    fn new() -> Result<Self> {
        unsafe { CreateEventW(None, false, false, None).map(Self) }
    }

    fn set(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }

    fn reset(&self) {
        let _ = unsafe { ResetEvent(self.0) };
    }

    fn handle(&self) -> HANDLE {
        self.0
    }
}

impl Drop for FrameSignal {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Gently pulls the frame grid toward WGC arrival times so VSync drift never causes duplicate or skipped bursts.
fn phase_nudge(err: i64, period: i64) -> i64 {
    if err.abs() <= period / 20 {
        return 0;
    }
    let limit = (period / 8).max(1);
    (err / 4).clamp(-limit, limit)
}

/// Finds the DXGI adapter driving `monitor` (and whether that output is in HDR10 mode) so capture and encoding stay on the same GPU.
fn adapter_for_monitor(monitor: HMONITOR) -> Option<(IDXGIAdapter, bool)> {
    if monitor.is_invalid() {
        return None;
    }
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
        let mut a = 0;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                if let Ok(desc) = output.GetDesc()
                    && desc.Monitor == monitor
                {
                    let is_hdr = output
                        .cast::<IDXGIOutput6>()
                        .and_then(|o6| o6.GetDesc1())
                        .is_ok_and(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
                    return Some((adapter.into(), is_hdr));
                }
                o += 1;
            }
            a += 1;
        }
    }
    None
}

pub fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    create_device_for(None)
}

fn create_device_for(adapter: Option<&IDXGIAdapter>) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    unsafe {
        let (mut device, mut context) = (None, None);
        // D3D11 requires D3D_DRIVER_TYPE_UNKNOWN whenever an explicit adapter is supplied.
        let driver = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
        D3D11CreateDevice(
            adapter,
            driver,
            HMODULE::default(),
            // The driver's helper thread costs more CPU than this little work is worth.
            D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS
                | D3D11_CREATE_DEVICE_BGRA_SUPPORT
                | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (device, context) = (device.unwrap(), context.unwrap());
        // The encoder uses the device from its own threads.
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        // The GPU priority stays normal: raising it cost the game FPS and saved no video frames.
        Ok((device, context))
    }
}

/// Scales the BGRA screen to the video size and makes the NV12 the encoder wants, on the GPU.
pub struct Converter {
    context: ID3D11VideoContext1,
    device: ID3D11VideoDevice,
    list: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input: Option<ID3D11VideoProcessorInputView>,
    /// Windows reuses a few textures, so their views are made once and kept.
    inputs: Vec<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
    outputs: RefCell<Vec<(ID3D11Texture2D, u32, ID3D11VideoProcessorOutputView)>>,
}

/// More textures than Windows should ever rotate through. Past this the old views are let go.
const MAX_VIEWS: usize = 16;

impl Converter {
    fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        screen_width: u32,
        screen_height: u32,
        width: u32,
        height: u32,
        fps: u32,
        stretch: bool,
    ) -> Result<Self> {
        unsafe {
            let video: ID3D11VideoDevice = device.cast()?;
            let context: ID3D11VideoContext1 = context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
            let list = video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: screen_width,
                InputHeight: screen_height,
                OutputFrameRate: rate,
                OutputWidth: width,
                OutputHeight: height,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            })?;
            let processor = video.CreateVideoProcessor(&list, 0)?;
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            // The whole screen is scaled to fill the whole video, unless told where to go.
            if !stretch {
                let area = fit(screen_width, screen_height, width, height);
                context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&area));
                let black = D3D11_VIDEO_COLOR {
                    Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } },
                };
                context.VideoProcessorSetOutputBackgroundColor(&processor, false, &black);
            }
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            context.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            Ok(Converter { context, device: video, list, processor, input: None, inputs: Vec::new(), outputs: RefCell::default() })
        }
    }

    fn set_input(&mut self, texture: &ID3D11Texture2D) -> Result<()> {
        if let Some((_, view)) = self.inputs.iter().find(|(t, _)| t == texture) {
            self.input = Some(view.clone());
            return Ok(());
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let mut view = None;
        unsafe { self.device.CreateVideoProcessorInputView(texture, &self.list, &desc, Some(&mut view))? };
        if self.inputs.len() == MAX_VIEWS {
            self.inputs.clear();
        }
        self.inputs.extend(view.clone().map(|v| (texture.clone(), v)));
        self.input = view;
        Ok(())
    }

    fn output(&self, texture: &ID3D11Texture2D, slice: u32) -> Result<ID3D11VideoProcessorOutputView> {
        let mut outputs = self.outputs.borrow_mut();
        if let Some((.., view)) = outputs.iter().find(|(t, s, _)| t == texture && *s == slice) {
            return Ok(view.clone());
        }
        unsafe {
            let mut desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            if slice > 0 {
                desc.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2DARRAY;
                desc.Anonymous.Texture2DArray =
                    D3D11_TEX2D_ARRAY_VPOV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 };
            }
            let mut output = None;
            self.device.CreateVideoProcessorOutputView(texture, &self.list, &desc, Some(&mut output))?;
            let output = output.unwrap();
            if outputs.len() == MAX_VIEWS {
                outputs.clear();
            }
            outputs.push((texture.clone(), slice, output.clone()));
            Ok(output)
        }
    }

    pub fn convert(&self, texture: &ID3D11Texture2D, slice: u32) -> Result<()> {
        let output = self.output(texture, slice)?;
        unsafe {
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(self.input.clone()),
                ..Default::default()
            };
            let result =
                self.context.VideoProcessorBlt(&self.processor, &output, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result
        }
    }
}

/// The largest centred area with the screen's shape. Even numbers, because colour is stored in 2x2 blocks.
fn fit(screen_width: u32, screen_height: u32, width: u32, height: u32) -> RECT {
    let w = (height * screen_width / screen_height).min(width) & !1;
    let h = (width * screen_height / screen_width).min(height) & !1;
    let (left, top) = (((width - w) / 2 & !1) as i32, ((height - h) / 2 & !1) as i32);
    RECT { left, top, right: left + w as i32, bottom: top + h as i32 }
}

/// Copies the SPS and PPS units (and the VPS of HEVC) out of a frame.
fn parameter_sets(data: &[u8], hevc: bool) -> Vec<u8> {
    let starts: Vec<usize> = (0..data.len().saturating_sub(3)).filter(|&i| data[i..i + 3] == [0, 0, 1]).collect();
    let mut header = Vec::new();
    for (n, &start) in starts.iter().enumerate() {
        let first = data[start + 3];
        if if hevc { matches!(first >> 1 & 63, 32..=34) } else { matches!(first & 31, 7 | 8) } {
            let mut end = starts.get(n + 1).copied().unwrap_or(data.len());
            // The next start code may be the 4-byte form.
            while end > start + 4 && data[end - 1] == 0 {
                end -= 1;
            }
            header.push(0);
            header.extend_from_slice(&data[start..end]);
        }
    }
    header
}

/// Precise timer that does not raise the timer speed of the whole PC.
struct Timer(HANDLE);

impl Timer {
    fn new() -> Result<Self> {
        let access = TIMER_ALL_ACCESS.0;
        unsafe { CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, access).map(Timer) }
    }

    fn wait_until(&self, time: i64) -> Result<()> {
        let left = time - now();
        if left > 0 {
            unsafe {
                SetWaitableTimer(self.0, &-left, 0, None, None, false)?;
                WaitForSingleObject(self.0, 1000);
            }
        }
        Ok(())
    }

    fn wait_until_or_signal(&self, time: i64, signal: HANDLE) -> Result<bool> {
        let left = time - now();
        if left <= 0 {
            return Ok(false);
        }
        unsafe {
            SetWaitableTimer(self.0, &-left, 0, None, None, false)?;
            let handles = [signal, self.0];
            Ok(WaitForMultipleObjects(&handles, false, 1000) == WAIT_OBJECT_0)
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFShutdown, MFStartup};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    /// Closing an encoder that was still working crashed the app. Needs a graphics card, so run it with
    /// `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn encoder_can_be_closed_while_busy() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            for round in 0..60 {
                MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
                {
                    let (device, context) = create_device().unwrap();
                    let mut converter = Converter::new(&device, &context, 1280, 720, 1920, 1080, 60, true).unwrap();
                    let desc = D3D11_TEXTURE2D_DESC {
                        Width: 1280,
                        Height: 720,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                        ..Default::default()
                    };
                    let mut texture = None;
                    device.CreateTexture2D(&desc, None, Some(&mut texture)).unwrap();
                    converter.set_input(&texture.unwrap()).unwrap();
                    let settings = Settings { width: 1920, height: 1080, fps: 60, bitrate: 20_000_000, hevc: round % 2 == 1 };
                    let mut encoder = Encoder::new(&device, settings).unwrap();
                    for i in 0..40 {
                        encoder.poll(|_| {}).unwrap();
                        encoder.encode(&converter, i % 3 != 2, i * SECOND / 60).unwrap();
                        // A different moment to close at every round.
                        std::thread::sleep(Duration::from_micros(500 + round * 37));
                    }
                }
                MFShutdown().unwrap();
            }
        }
    }

    /// Calm menus must not let the match after them go over the chosen bit rate. Needs a graphics card.
    #[test]
    #[ignore]
    fn busy_scenes_stay_at_the_bit_rate() {
        const SIZE: (u32, u32) = (2560, 1440);
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
            for hevc in [false, true] {
                let (device, context) = create_device().unwrap();
                let mut converter = Converter::new(&device, &context, SIZE.0, SIZE.1, SIZE.0, SIZE.1, 60, true).unwrap();
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: SIZE.0,
                    Height: SIZE.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    ..Default::default()
                };
                let mut texture = None;
                device.CreateTexture2D(&desc, None, Some(&mut texture)).unwrap();
                let texture = texture.unwrap();
                converter.set_input(&texture).unwrap();
                // Noise that starts at another place in every busy frame, so nothing can be reused.
                let mut seed = 1u32;
                let noise: Vec<u32> = (0..SIZE.0 * (SIZE.1 + 64))
                    .map(|_| {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        0xFF606060 + (seed >> 27) * 0x010101
                    })
                    .collect();
                let mut encoder = Encoder::new(&device, Settings { width: SIZE.0, height: SIZE.1, fps: 60, bitrate: 28_000_000, hevc }).unwrap();
                let wanted = encoder.bitrate as f64 / 1e6;
                let (calm, busy) = (40, 15);
                let mut seconds = vec![0; calm + busy + 1];
                for i in 0..(calm + busy) as i64 * 60 {
                    if i >= calm as i64 * 60 {
                        let from = &noise[(i * 7919 % (SIZE.0 as i64 * 64)) as usize..];
                        context.UpdateSubresource(&texture, 0, None, from.as_ptr() as _, SIZE.0 * 4, 0);
                    }
                    loop {
                        encoder.poll(|p| seconds[(p.pts / SECOND) as usize] += p.data.len() * 8).unwrap();
                        if encoder.encode(&converter, true, i * SECOND / 60).unwrap() {
                            break;
                        }
                        std::thread::sleep(Duration::from_micros(500));
                    }
                }
                let rates: Vec<_> = seconds.iter().map(|b| (*b as f64 / 1e6).round()).collect();
                println!("hevc {hevc}, wanted {wanted} Mbps, each second: {:?}", &rates[calm - 2..]);
                let average = seconds[calm..calm + busy - 1].iter().sum::<usize>() as f64 / 1e6 / (busy - 1) as f64;
                println!("average {average:.1}");
                assert!(average < wanted * 1.1, "{average} instead of {wanted} Mbps");
            }
        }
    }

    #[test]
    fn runs_before_others_only_when_frames_get_lost() {
        let mut help = Help::default();
        let mut five_seconds = |lost| {
            help.frames += 300;
            help.lost += lost;
            help.is_needed(60)
        };
        assert!(!five_seconds(0));
        assert!(!five_seconds(29), "a short hiccup is not enough");
        assert!(!five_seconds(29), "every 5 seconds count alone");
        assert!(five_seconds(30));
        assert!(!five_seconds(300), "only once");
    }

    #[test]
    fn keeps_the_shape_when_not_stretched() {
        let area = |r: super::RECT| (r.left, r.top, r.right, r.bottom);
        assert_eq!(area(fit(1568, 1080, 3840, 2160)), (352, 0, 3488, 2160)); // bars left and right
        assert_eq!(area(fit(2560, 1080, 1920, 1080)), (0, 134, 1920, 944)); // bars above and below
        assert_eq!(area(fit(1920, 1080, 1280, 720)), (0, 0, 1280, 720)); // same shape, no bars
    }

    #[test]
    fn syncs_fps_to_monitor_refresh_rate() {
        assert_eq!(synced_fps(0), 60);
        assert_eq!(synced_fps(60), 60);
        assert_eq!(synced_fps(75), 75);
        assert_eq!(synced_fps(144), 144);
        assert_eq!(synced_fps(165), 165);
        assert_eq!(synced_fps(240), 240);
        assert_eq!(synced_fps(360), 180);
        assert_eq!(synced_fps(480), 240);
        assert_eq!(synced_fps(540), 180);
    }

    #[test]
    fn phase_nudge_tracks_vsync_without_jumping() {
        let period = SECOND / 120;
        assert_eq!(phase_nudge(period / 30, period), 0);
        assert_eq!(phase_nudge(-period / 30, period), 0);
        assert!(phase_nudge(period / 4, period) > 0);
        assert!(phase_nudge(-period / 4, period) < 0);
        assert_eq!(phase_nudge(period, period), period / 8);
        assert_eq!(phase_nudge(-period, period), -(period / 8));
    }

    #[test]
    fn saves_valid_png_file() {
        let path = std::env::temp_dir().join(format!("crust-shot-{}.png", std::process::id()));
        let pixels = vec![0x40, 0x80, 0xFF, 0x00].repeat(16);
        save_png(&path, 4, 4, pixels).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn invalid_monitor_has_no_dxgi_adapter() {
        assert!(adapter_for_monitor(HMONITOR::default()).is_none());
    }

    #[test]
    fn finds_sps_and_pps() {
        let frame = [
            0, 0, 0, 1, 9, 16, // access unit delimiter
            0, 0, 0, 1, 0x67, 1, 2, // SPS
            0, 0, 0, 1, 0x68, 3, // PPS
            0, 0, 1, 0x65, 9, 9, // picture
        ];
        assert_eq!(parameter_sets(&frame, false), [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]);
        assert!(parameter_sets(&[0, 0, 1], false).is_empty());
        let hevc = [0, 0, 0, 1, 0x40, 1, 5, 0, 0, 0, 1, 0x42, 1, 6, 0, 0, 0, 1, 0x44, 1, 7, 0, 0, 1, 0x26, 1, 9];
        assert_eq!(parameter_sets(&hevc, true), hevc[..21]); // VPS, SPS and PPS, not the picture
    }
}
