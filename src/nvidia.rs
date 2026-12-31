//! HEVC from the encoder in NVIDIA's driver, asked directly. Windows can use the same encoder, but not its
//! B-frames, and those look much better in small files. The layouts and numbers come from NVIDIA's nvEncodeAPI.h.

use crate::buffer::{Packet, SECOND};
use crate::scale::{self, Scaler, Target};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::mem::{size_of, transmute, zeroed};
use std::ptr::null_mut;
use windows::Win32::Foundation::{E_FAIL, FreeLibrary, HMODULE};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{Error, GUID, Interface, Result, s, w};

const API_MAJOR: u32 = 13;
const API_MINOR: u32 = 1;
const API: u32 = API_MAJOR | API_MINOR << 24;

fn supports_api(packed: u32) -> bool {
    let (major, minor) = (packed >> 4, packed & 0xF);
    (major, minor) >= (API_MAJOR, API_MINOR)
}

struct Library(HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

const fn version(n: u32) -> u32 {
    API | n << 16 | 7 << 28
}

/// Some structures also have this in their version.
const EXTENDED: u32 = 1 << 31;

const HEVC: GUID = GUID::from_u128(0x790cdc88_4522_4d7b_9425_bda9975f7603);
const HEVC_MAIN: GUID = GUID::from_u128(0xb514c39a_b55b_40fa_878f_f1253b4dfdec);
const PRESET_P5: GUID = GUID::from_u128(0x21c6e6b4_297a_4cba_998f_b6cbde72ade3);
const HIGH_QUALITY: u32 = 1;
const VARIABLE_BITRATE: u32 = 1;
const NV12: u32 = 1;
const WHOLE_FRAME: u32 = 1;
const KEYFRAME: u32 = 3;
const END_OF_STREAM: u32 = 8;
const NEED_MORE_INPUT: i32 = 17;
const MAX_B_FRAMES: u32 = 0;

// Places in `RateControl::rest`. The lookahead is the upper half of its number.
const LOOKAHEAD: usize = 12;
const MULTI_PASS: usize = 15;
/// In `RateControl::switches`.
const TEMPORAL_AQ: u32 = 1 << 8;

// Places in the driver's list of functions.
const GET_CAPS: usize = 7;
const INITIALIZE: usize = 11;
const CREATE_BITSTREAM: usize = 14;
const DESTROY_BITSTREAM: usize = 15;
const ENCODE_PICTURE: usize = 16;
const LOCK_BITSTREAM: usize = 17;
const UNLOCK_BITSTREAM: usize = 18;
const GET_SEQUENCE_PARAMS: usize = 22;
const MAP_INPUT: usize = 25;
const UNMAP_INPUT: usize = 26;
const DESTROY_ENCODER: usize = 27;
const OPEN_SESSION: usize = 29;
const REGISTER_RESOURCE: usize = 30;
const UNREGISTER_RESOURCE: usize = 31;
const GET_PRESET_CONFIG: usize = 39;

type Pointer = *mut c_void;

#[repr(C)]
struct Functions {
    version: u32,
    reserved: u32,
    list: [Pointer; 318],
}

#[repr(C)]
struct Caps {
    version: u32,
    which: u32,
    reserved: [u32; 62],
}

#[repr(C)]
struct OpenSession {
    version: u32,
    device_type: u32,
    device: Pointer,
    reserved: Pointer,
    api: u32,
    reserved1: [u32; 253],
    reserved2: [Pointer; 64],
}

#[repr(C)]
struct RateControl {
    version: u32,
    mode: u32,
    constant_qp: [u32; 3],
    average: u32,
    max: u32,
    buffer: u32,
    buffer_start: u32,
    switches: u32,
    rest: [u32; 22],
}

#[repr(C)]
struct Colors {
    overscan: [u32; 2],
    signal_present: u32,
    format: u32,
    full_range: u32,
    description_present: u32,
    primaries: u32,
    transfer: u32,
    matrix: u32,
    rest: [u32; 19],
}

#[repr(C)]
struct HevcConfig {
    level_to_switches: [u32; 5],
    keyframe_period: u32,
    refresh_to_layers: [u32; 10],
    colors: Colors,
    rest: [u32; 218],
    // The driver's structure is a union, and another codec needs the most room.
    reserved: [Pointer; 93],
}

#[repr(C)]
struct Config {
    version: u32,
    profile: GUID,
    gop: u32,
    /// 1 without B-frames, 2 with one between the others, and so on.
    interval: i32,
    monochrome: u32,
    field_mode: u32,
    motion_precision: u32,
    rate: RateControl,
    hevc: HevcConfig,
    reserved: [u32; 278],
    reserved2: [Pointer; 64],
}

#[repr(C)]
struct PresetConfig {
    version: u32,
    reserved: u32,
    config: Config,
    reserved1: [u32; 256],
    reserved2: [Pointer; 64],
}

#[repr(C)]
struct Initialize {
    version: u32,
    codec: GUID,
    preset: GUID,
    size: [u32; 2],
    shape: [u32; 2],
    fps: [u32; 2],
    asynchronous: u32,
    /// The driver decides which frames become B-frames.
    decides_types: u32,
    switches: u32,
    private_size: u32,
    reserved: u32,
    private: Pointer,
    config: *mut Config,
    max_size: [u32; 2],
    hints: [u32; 8],
    tuning: u32,
    rest: [u32; 287],
    reserved2: [Pointer; 64],
}

#[repr(C)]
struct SequenceParams {
    version: u32,
    room: u32,
    ids: [u32; 2],
    data: Pointer,
    length: *mut u32,
    reserved: [u32; 250],
    reserved2: [Pointer; 64],
}

#[repr(C)]
struct CreateBitstream {
    version: u32,
    old: [u32; 3],
    bitstream: Pointer,
    old_pointer: Pointer,
    reserved: [u32; 58],
    reserved2: [Pointer; 64],
}

#[repr(C)]
struct Register {
    version: u32,
    kind: u32,
    size: [u32; 2],
    pitch: u32,
    slice: u32,
    resource: Pointer,
    registered: Pointer,
    format: u32,
    usage: u32,
    fence: Pointer,
    reserved: [u32; 248],
    reserved2: [Pointer; 61],
}

#[repr(C)]
struct Map {
    version: u32,
    slice: u32,
    old: Pointer,
    registered: Pointer,
    mapped: Pointer,
    format: u32,
    reserved: [u32; 251],
    reserved2: [Pointer; 63],
}

#[repr(C)]
struct Picture {
    version: u32,
    size: [u32; 2],
    pitch: u32,
    flags: u32,
    index: u32,
    time: u64,
    duration: u64,
    input: Pointer,
    output: Pointer,
    event: Pointer,
    format: u32,
    structure: u32,
    kind: u32,
    rest: [u64; 409],
}

#[repr(C)]
struct Lock {
    version: u32,
    switches: u32,
    bitstream: Pointer,
    slices: Pointer,
    index_to_slices: [u32; 3],
    length: u32,
    time: u64,
    duration: u64,
    data: *const u8,
    kind: u32,
    rest: [u32; 13],
    stats: Pointer,
    reserved: [u32; 220],
    reserved2: [Pointer; 63],
    reserved3: [u32; 8],
}

// The driver trusts these sizes.
const _: () = {
    assert!(size_of::<Functions>() == 2552);
    assert!(size_of::<Caps>() == 256);
    assert!(size_of::<OpenSession>() == 1552);
    assert!(size_of::<RateControl>() == 128);
    assert!(size_of::<Colors>() == 112);
    assert!(size_of::<HevcConfig>() == 1792);
    assert!(size_of::<Config>() == 3584);
    assert!(size_of::<PresetConfig>() == 5128);
    assert!(size_of::<Initialize>() == 1800);
    assert!(size_of::<SequenceParams>() == 1544);
    assert!(size_of::<CreateBitstream>() == 776);
    assert!(size_of::<Register>() == 1536);
    assert!(size_of::<Map>() == 1544);
    assert!(size_of::<Picture>() == 3352);
    assert!(size_of::<Lock>() == 1544);
};

/// One frame on its way through the encoder.
struct Slot {
    /// Keeps the texture alive too.
    target: Target,
    registered: Pointer,
    mapped: Pointer,
    bitstream: Pointer,
}

pub struct Encoder {
    functions: Box<Functions>,
    session: Pointer,
    scaler: Scaler,
    size: [u32; 2],
    frame_time: i64,
    slots: Vec<Slot>,
    /// Slots whose frame has not come out yet, oldest first.
    busy: VecDeque<usize>,
    /// When the next frames have to be decoded. Frames come out in the order they are decoded, so these are the
    /// times the frames went in with, moved back by `ahead` places: a frame is never shown before it is decoded.
    times: VecDeque<i64>,
    ahead: i64,
    count: usize,
    /// What a player needs before the first frame.
    pub header: Vec<u8>,
    // Kept last so the DLL stays loaded until `Drop` destroys the encoder session.
    _library: Library,
}

fn check(status: i32, what: usize) -> Result<()> {
    if status == 0 { Ok(()) } else { Err(Error::new(E_FAIL, format!("NVIDIA encoder error {status} in step {what}"))) }
}

impl Encoder {
    /// Fails on other cards, on cards without B-frames and with old drivers.
    pub fn new(device: &ID3D11Device, from: [u32; 2], size: [u32; 2], fps: u32, bitrate: u32) -> Result<Self> {
        unsafe {
            // Check driver and NVENC version first so non-NVIDIA cards or old drivers skip shader compilation.
            let library = Library(LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?);
            if let Some(get_max) = GetProcAddress(library.0, s!("NvEncodeAPIGetMaxSupportedVersion")) {
                let get_max: unsafe extern "system" fn(*mut u32) -> i32 = transmute(get_max);
                let mut supported = 0u32;
                check(get_max(&mut supported), 0)?;
                if !supports_api(supported) {
                    return Err(Error::new(
                        E_FAIL,
                        format!(
                            "NVIDIA driver supports NVENC {}.{}, need {}.{}",
                            supported >> 4,
                            supported & 0xF,
                            API_MAJOR,
                            API_MINOR
                        ),
                    ));
                }
            }
            let create = GetProcAddress(library.0, s!("NvEncodeAPICreateInstance")).ok_or_else(Error::from_thread)?;
            let create: unsafe extern "system" fn(*mut Functions) -> i32 = transmute(create);
            let mut functions: Box<Functions> = Box::new(zeroed());
            functions.version = version(2);
            check(create(&mut *functions), 0)?;

            let scaler = Scaler::new(device, from, size)?;
            let mut open: OpenSession = zeroed();
            (open.version, open.device, open.api) = (version(1), device.as_raw(), API);
            let start: unsafe extern "system" fn(*mut OpenSession, *mut Pointer) -> i32 = transmute(functions.list[OPEN_SESSION]);
            let mut session = null_mut();
            let status = start(&mut open, &mut session);
            // From here on, dropping it closes the session.
            let mut e = Encoder {
                functions,
                session,
                scaler,
                size,
                frame_time: SECOND / fps as i64,
                slots: Vec::new(),
                busy: VecDeque::new(),
                times: VecDeque::new(),
                ahead: 0,
                count: 0,
                header: Vec::new(),
                _library: library,
            };
            check(status, OPEN_SESSION)?;
            if e.caps(MAX_B_FRAMES)? == 0 {
                return Err(Error::new(E_FAIL, "This NVIDIA card has no B-frames for HEVC"));
            }

            let mut preset: Box<PresetConfig> = Box::new(zeroed());
            (preset.version, preset.config.version) = (version(5) | EXTENDED, version(9) | EXTENDED);
            let get: unsafe extern "system" fn(Pointer, GUID, GUID, u32, *mut PresetConfig) -> i32 =
                transmute(e.functions.list[GET_PRESET_CONFIG]);
            check(get(e.session, HEVC, PRESET_P5, HIGH_QUALITY, &mut *preset), GET_PRESET_CONFIG)?;
            let config = &mut preset.config;
            config.profile = HEVC_MAIN;
            config.gop = fps * 5;
            config.hevc.keyframe_period = config.gop;
            let rate = &mut config.rate;
            (rate.mode, rate.average, rate.max, rate.buffer) = (VARIABLE_BITRATE, bitrate, bitrate * 2, bitrate * 3);
            // Looks at every frame twice, at full size. Sharper for the same number of bytes.
            rate.rest[MULTI_PASS] = 2;
            // Gives more bytes to the parts that stay the same over several frames.
            rate.switches |= TEMPORAL_AQ;
            let colors = &mut config.hevc.colors;
            (colors.signal_present, colors.format, colors.full_range) = (1, 5, 0);
            (colors.description_present, colors.primaries, colors.transfer, colors.matrix) = (1, 1, 1, 1); // BT.709
            e.ahead = (config.interval - 1).max(0) as i64;
            let lookahead = config.rate.rest[LOOKAHEAD] >> 16;

            let mut first: Box<Initialize> = Box::new(zeroed());
            first.version = version(7) | EXTENDED;
            (first.codec, first.preset, first.tuning) = (HEVC, PRESET_P5, HIGH_QUALITY);
            (first.size, first.shape, first.max_size) = (e.size, e.size, e.size);
            (first.fps, first.decides_types, first.config) = ([fps, 1], 1, config);
            check(e.call(INITIALIZE, &mut *first), INITIALIZE)?;

            let (mut header, mut length) = (vec![0u8; 512], 0);
            let mut params: SequenceParams = zeroed();
            (params.version, params.room) = (version(1), header.len() as u32);
            (params.data, params.length) = (header.as_mut_ptr() as _, &mut length);
            check(e.call(GET_SEQUENCE_PARAMS, &mut params), GET_SEQUENCE_PARAMS)?;
            header.truncate(length as usize);
            e.header = header;

            for _ in 0..e.ahead as u32 + lookahead + 4 {
                e.add_slot(device)?;
            }
            Ok(e)
        }
    }

    /// For the functions that take the session and one pointer.
    unsafe fn call<T>(&self, function: usize, data: *mut T) -> i32 {
        unsafe {
            let f: unsafe extern "system" fn(Pointer, Pointer) -> i32 = transmute(self.functions.list[function]);
            f(self.session, data as Pointer)
        }
    }

    fn caps(&self, which: u32) -> Result<i32> {
        unsafe {
            let mut caps: Caps = zeroed();
            (caps.version, caps.which) = (version(1), which);
            let mut value = 0;
            let get: unsafe extern "system" fn(Pointer, GUID, *mut Caps, *mut i32) -> i32 = transmute(self.functions.list[GET_CAPS]);
            check(get(self.session, HEVC, &mut caps, &mut value), GET_CAPS)?;
            Ok(value)
        }
    }

    fn add_slot(&mut self, device: &ID3D11Device) -> Result<()> {
        unsafe {
            let texture = scale::texture(device, self.size, D3D11_BIND_RENDER_TARGET)?;
            let target = self.scaler.target(device, &texture)?;
            let mut register: Register = zeroed();
            (register.version, register.size, register.format) = (version(5), self.size, NV12);
            register.resource = texture.as_raw();
            check(self.call(REGISTER_RESOURCE, &mut register), REGISTER_RESOURCE)?;
            self.slots.push(Slot { target, registered: register.registered, mapped: null_mut(), bitstream: null_mut() });
            let mut bitstream: CreateBitstream = zeroed();
            bitstream.version = version(1);
            check(self.call(CREATE_BITSTREAM, &mut bitstream), CREATE_BITSTREAM)?;
            self.slots.last_mut().unwrap().bitstream = bitstream.bitstream;
        }
        Ok(())
    }

    /// Takes a picture and hands over the frames that are finished, each with the time it has to be decoded.
    pub fn encode(&mut self, texture: &ID3D11Texture2D, slice: u32, pts: i64, out: impl FnMut(Packet, i64) -> Result<()>) -> Result<()> {
        let n = self.count % self.slots.len();
        if self.busy.contains(&n) {
            return Err(Error::new(E_FAIL, "The NVIDIA encoder holds on to too many frames"));
        }
        unsafe {
            self.scaler.draw(texture, slice, &self.slots[n].target);

            let mut map: Map = zeroed();
            (map.version, map.registered) = (version(4), self.slots[n].registered);
            check(self.call(MAP_INPUT, &mut map), MAP_INPUT)?;
            self.slots[n].mapped = map.mapped;

            let mut picture: Picture = zeroed();
            (picture.version, picture.size, picture.pitch) = (version(7) | EXTENDED, self.size, self.size[0]);
            (picture.index, picture.time, picture.duration) = (self.count as u32, pts as u64, self.frame_time as u64);
            (picture.input, picture.output) = (map.mapped, self.slots[n].bitstream);
            (picture.format, picture.structure) = (map.format, WHOLE_FRAME);
            if self.count == 0 {
                // Windows throws away frames from before the start, so the first ones share the time of one frame.
                self.times.extend((0..=self.ahead).map(|n| pts + n * self.frame_time / (self.ahead + 1)));
            } else {
                self.times.push_back(pts);
            }
            self.count += 1;
            self.busy.push_back(n);
            match self.call(ENCODE_PICTURE, &mut picture) {
                NEED_MORE_INPUT => Ok(()),
                status => {
                    check(status, ENCODE_PICTURE)?;
                    self.collect(out)
                }
            }
        }
    }

    pub fn finish(&mut self, out: impl FnMut(Packet, i64) -> Result<()>) -> Result<()> {
        unsafe {
            let mut end: Picture = zeroed();
            (end.version, end.flags) = (version(7) | EXTENDED, END_OF_STREAM);
            check(self.call(ENCODE_PICTURE, &mut end), ENCODE_PICTURE)?;
        }
        self.collect(out)
    }

    /// Every frame that went in is ready once the encoder stops asking for more.
    fn collect(&mut self, mut out: impl FnMut(Packet, i64) -> Result<()>) -> Result<()> {
        while let Some(n) = self.busy.pop_front() {
            unsafe {
                let mut lock: Lock = zeroed();
                (lock.version, lock.bitstream) = (version(2) | EXTENDED, self.slots[n].bitstream);
                check(self.call(LOCK_BITSTREAM, &mut lock), LOCK_BITSTREAM)?;
                let data = std::slice::from_raw_parts(lock.data, lock.length as usize).into();
                let packet = Packet { pts: lock.time as i64, key: lock.kind == KEYFRAME, data };
                self.call(UNLOCK_BITSTREAM, self.slots[n].bitstream);
                let mapped = std::mem::replace(&mut self.slots[n].mapped, null_mut());
                self.call(UNMAP_INPUT, mapped);
                let decode = self.times.pop_front().unwrap_or(packet.pts);
                out(packet, decode)?;
            }
        }
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if self.session.is_null() {
            return;
        }
        unsafe {
            for s in &self.slots {
                if !s.mapped.is_null() {
                    self.call(UNMAP_INPUT, s.mapped);
                }
                self.call(UNREGISTER_RESOURCE, s.registered);
                if !s.bitstream.is_null() {
                    self.call(DESTROY_BITSTREAM, s.bitstream);
                }
            }
            self.call::<c_void>(DESTROY_ENCODER, null_mut());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_packed_nvenc_api_version() {
        assert!(!supports_api((12 << 4) | 2));
        assert!(!supports_api(13 << 4));
        assert!(supports_api((13 << 4) | 1));
        assert!(supports_api((13 << 4) | 2));
        assert!(supports_api(14 << 4));
    }
}
