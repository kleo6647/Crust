//! Live multi-monitor region picker overlay: single-click snaps to a window's client area,
//! holding left-click drags a fixed screen region on the starting monitor.

use crate::config::{Config, MIN_REGION, RegionTarget, normalize_rect};
use crate::popup::fill;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::{
    FontStyleRegular, GdipCreateBitmapFromScan0, GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreatePen1, GdipCreateSolidFill,
    GdipDeleteBrush, GdipDeleteFont, GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePen, GdipDisposeImage, GdipDrawEllipse,
    GdipDrawLine, GdipDrawRectangle, GdipDrawString, GdipFillRectangle, GdipGetImageGraphicsContext, GdipGraphicsClear,
    GdipMeasureString, GdipSetSmoothingMode, GdipSetTextRenderingHint, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput,
    GpGraphics, RectF, SmoothingModeAntiAlias, TextRenderingHintAntiAlias, UnitPixel,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

const WM_MOUSELEAVE: u32 = 0x02A3;
const CLICK_SLOP: i32 = 8;
const HIT_CLEAR: u32 = 0x01000000;
const MENU_WIDTH: i32 = 276;

const BACKDROP: u32 = 0x7A08080A;
const ACCENT: u32 = 0xFFF0702C;
const ERROR_COLOR: u32 = 0xFFFF7070;
const SOFT: (u32, u32) = (0xFFF78B3C, 0xFFE8501F);
const BRIGHT: (u32, u32) = (0xFFFFA25C, 0xFFF26A3A);
const PANEL: u32 = 0xF018181B;
const PANEL_LINE: u32 = 0xFF34343B;
const ITEM_HOVER: u32 = 0xFF2B2B32;
const TEXT: u32 = 0xFFE8E8EA;
const DIM: u32 = 0xFFA2A2AA;

static OPEN: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    pub target: RegionTarget,
    pub auto_balance: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct WindowBox {
    file: String,
    name: String,
    rect: RECT,
}

#[derive(Clone, Debug, PartialEq)]
struct MonitorBox {
    id: String,
    rect: RECT,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Use,
    Gear,
    Auto,
    Keep,
    Redraw,
}

#[derive(Clone, Debug, PartialEq)]
enum Mode {
    Hover,
    Dragging { monitor: MonitorBox, start: POINT, now: POINT },
    Chosen {
        target: RegionTarget,
        rect: RECT,
        auto: bool,
        preview: ((u32, u32), u32, u32),
        menu_open: bool,
        menu_pinned: bool,
        hover: Option<Hit>,
    },
}

struct State {
    config: Config,
    virtual_rect: RECT,
    monitors: Vec<MonitorBox>,
    windows: Vec<WindowBox>,
    cursor: POINT,
    mode: Mode,
}

struct PillLayout {
    pill: RECT,
    use_btn: RECT,
    gear_btn: RECT,
    menu: RECT,
    bridge: RECT,
    items: [(Hit, RECT); 3],
}

/// Shows the live region picker across all monitors until the user confirms or cancels.
pub fn pick(config: &Config) -> Option<Picked> {
    if OPEN.swap(true, Ordering::AcqRel) {
        return None;
    }
    let result = unsafe { run(config) };
    OPEN.store(false, Ordering::Release);
    match result {
        Ok(picked) => picked,
        Err(e) => {
            crate::log(&format!("Region picker: {}", e.message()));
            None
        }
    }
}

fn clamp_to_monitor(p: POINT, m: RECT) -> POINT {
    POINT { x: p.x.clamp(m.left, m.right), y: p.y.clamp(m.top, m.bottom) }
}

fn monitor_at(monitors: &[MonitorBox], p: POINT) -> Option<MonitorBox> {
    monitors
        .iter()
        .find(|m| p.x >= m.rect.left && p.x < m.rect.right && p.y >= m.rect.top && p.y < m.rect.bottom)
        .or_else(|| monitors.first())
        .cloned()
}

fn window_at(windows: &[WindowBox], p: POINT) -> Option<&WindowBox> {
    windows.iter().find(|w| p.x >= w.rect.left && p.x < w.rect.right && p.y >= w.rect.top && p.y < w.rect.bottom)
}

fn raw_drag_rect(start: POINT, now: POINT) -> RECT {
    RECT { left: start.x.min(now.x), top: start.y.min(now.y), right: start.x.max(now.x), bottom: start.y.max(now.y) }
}

fn is_click(start: POINT, now: POINT) -> bool {
    (now.x - start.x).abs().max((now.y - start.y).abs()) < CLICK_SLOP
}

fn drag_target(monitor: &MonitorBox, start: POINT, now: POINT) -> Option<(RegionTarget, RECT)> {
    let clamped = clamp_to_monitor(now, monitor.rect);
    let raw = raw_drag_rect(start, clamped);
    let [lx, ty, w, h] = normalize_rect(
        raw.left - monitor.rect.left,
        raw.top - monitor.rect.top,
        raw.right - raw.left,
        raw.bottom - raw.top,
        ((monitor.rect.right - monitor.rect.left) as u32, (monitor.rect.bottom - monitor.rect.top) as u32),
    )?;
    let rect = RECT {
        left: monitor.rect.left + lx as i32,
        top: monitor.rect.top + ty as i32,
        right: monitor.rect.left + (lx + w) as i32,
        bottom: monitor.rect.top + (ty + h) as i32,
    };
    Some((RegionTarget::Screen { monitor: monitor.id.clone(), x: lx, y: ty, width: w, height: h }, rect))
}

fn pt_in(r: RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

fn rect_of(l: i32, t: i32, w: i32, h: i32) -> RECT {
    RECT { left: l, top: t, right: l + w, bottom: t + h }
}

fn union_rect(a: RECT, b: RECT) -> RECT {
    RECT { left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom) }
}

/// Positions the compact `Use` + gear pill and its popover menu inside `bounds`.
fn place_pill(selection: RECT, bounds: RECT, dpi: i32, menu_width: i32) -> PillLayout {
    let px = |n: i32| n * dpi / 96;
    let (pad, gap, use_w, pill_h) = (px(6), px(6), px(68), px(38));
    let gear_w = px(28);
    let pill_w = pad + use_w + gap + gear_w + pad;
    let margin = px(8);

    // Prefer right side near bottom; fall back to below the box; then clamp inside the monitor.
    let mut left = selection.right + margin;
    let mut top = selection.bottom - pill_h;
    if left + pill_w > bounds.right - margin {
        left = selection.right - pill_w;
        top = selection.bottom + margin;
    }
    if top + pill_h > bounds.bottom - margin {
        top = (selection.top - pill_h - margin).max(bounds.top + margin);
    }
    left = left.clamp(bounds.left + margin, (bounds.right - pill_w - margin).max(bounds.left + margin));
    top = top.clamp(bounds.top + margin, (bounds.bottom - pill_h - margin).max(bounds.top + margin));

    let pill = rect_of(left, top, pill_w, pill_h);
    let use_btn = rect_of(left + pad, top + px(5), use_w, px(28));
    let gear_btn = rect_of(use_btn.right + gap, top + px(5), gear_w, px(28));

    let row_h = px(32);
    let menu_pad = px(6);
    let menu_h = menu_pad * 2 + row_h * 3;
    let menu_w = menu_width.max(px(230));
    let menu_left = (pill.right - menu_w).clamp(bounds.left + margin, (bounds.right - menu_w - margin).max(bounds.left + margin));
    let menu_top = if pill.bottom + px(4) + menu_h <= bounds.bottom - margin {
        pill.bottom + px(4)
    } else {
        (pill.top - px(4) - menu_h).max(bounds.top + margin)
    };
    let menu = rect_of(menu_left, menu_top, menu_w, menu_h);
    let bridge = union_rect(rect_of(gear_btn.left, pill.top, gear_btn.right - gear_btn.left, pill_h), menu);
    let item_w = menu_w - menu_pad * 2;
    let items = [
        (Hit::Auto, rect_of(menu_left + menu_pad, menu_top + menu_pad, item_w, row_h)),
        (Hit::Keep, rect_of(menu_left + menu_pad, menu_top + menu_pad + row_h, item_w, row_h)),
        (Hit::Redraw, rect_of(menu_left + menu_pad, menu_top + menu_pad + row_h * 2, item_w, row_h)),
    ];
    PillLayout { pill, use_btn, gear_btn, menu, bridge, items }
}

fn layout_for(monitors: &[MonitorBox], virtual_rect: RECT, rect: RECT, dpi: i32) -> PillLayout {
    let bounds = monitor_at(monitors, POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 })
        .map_or(virtual_rect, |m| m.rect);
    place_pill(rect, bounds, dpi, MENU_WIDTH * dpi / 96)
}

impl State {
    fn layout(&self, rect: RECT, dpi: i32) -> PillLayout {
        layout_for(&self.monitors, self.virtual_rect, rect, dpi)
    }

    fn hit_chosen(&self, p: POINT, dpi: i32) -> Option<Hit> {
        let Mode::Chosen { rect, menu_open, .. } = &self.mode else { return None };
        let l = self.layout(*rect, dpi);
        if *menu_open {
            for (hit, r) in l.items {
                if pt_in(r, p) {
                    return Some(hit);
                }
            }
        }
        if pt_in(l.use_btn, p) {
            Some(Hit::Use)
        } else if pt_in(l.gear_btn, p) {
            Some(Hit::Gear)
        } else {
            None
        }
    }

    fn handle_esc(&mut self) -> bool {
        if let Mode::Chosen { menu_open, menu_pinned, .. } = &mut self.mode
            && *menu_pinned
        {
            *menu_pinned = false;
            *menu_open = false;
            return false;
        }
        true
    }

    fn on_move(&mut self, p: POINT, dpi: i32) {
        self.cursor = p;
        match &mut self.mode {
            Mode::Hover => {}
            Mode::Dragging { monitor, now, .. } => *now = clamp_to_monitor(p, monitor.rect),
            Mode::Chosen { rect, menu_open, menu_pinned, hover, .. } => {
                let l = layout_for(&self.monitors, self.virtual_rect, *rect, dpi);
                let inside_menu = *menu_open && (pt_in(l.menu, p) || pt_in(l.bridge, p) || pt_in(l.gear_btn, p));
                if pt_in(l.gear_btn, p) {
                    *menu_open = true;
                } else if !*menu_pinned && !inside_menu {
                    *menu_open = false;
                }
                let next_hover = if *menu_open {
                    l.items.iter().find(|(_, r)| pt_in(*r, p)).map(|(h, _)| *h)
                } else {
                    None
                }
                .or_else(|| pt_in(l.use_btn, p).then_some(Hit::Use))
                .or_else(|| pt_in(l.gear_btn, p).then_some(Hit::Gear));
                *hover = next_hover;
            }
        }
    }

    /// Returns `Some(Picked)` when the user confirms, or `None` to stay open.
    fn on_click_menu(&mut self, hit: Hit) -> Option<Picked> {
        match hit {
            Hit::Use => {
                if let Mode::Chosen { target, auto, .. } = &self.mode {
                    return Some(Picked { target: target.clone(), auto_balance: *auto });
                }
            }
            Hit::Gear => {
                if let Mode::Chosen { menu_open, menu_pinned, .. } = &mut self.mode {
                    *menu_pinned = !*menu_pinned;
                    *menu_open = *menu_pinned;
                }
            }
            Hit::Auto => {
                if let Mode::Chosen { auto, .. } = &mut self.mode {
                    *auto = true;
                }
            }
            Hit::Keep => {
                if let Mode::Chosen { auto, .. } = &mut self.mode {
                    *auto = false;
                }
            }
            Hit::Redraw => self.mode = Mode::Hover,
        }
        None
    }

    fn finish_drag(&mut self, monitor: MonitorBox, start: POINT, now: POINT) {
        if is_click(start, now) {
            if let Some(w) = window_at(&self.windows, start) {
                let target = RegionTarget::Window { file: w.file.clone(), name: w.name.clone() };
                let size = ((w.rect.right - w.rect.left).max(2) as u32, (w.rect.bottom - w.rect.top).max(2) as u32);
                let (ps, _, br, _) = crate::video::preview_auto_balanced(size, &self.config);
                self.mode = Mode::Chosen {
                    target,
                    rect: w.rect,
                    auto: self.config.region_auto,
                    preview: (ps, br, 0),
                    menu_open: false,
                    menu_pinned: false,
                    hover: None,
                };
            } else {
                self.mode = Mode::Hover;
            }
        } else if let Some((target, rect)) = drag_target(&monitor, start, now) {
            let size = ((rect.right - rect.left) as u32, (rect.bottom - rect.top) as u32);
            let (ps, _, br, _) = crate::video::preview_auto_balanced(size, &self.config);
            self.mode = Mode::Chosen {
                target,
                rect,
                auto: self.config.region_auto,
                preview: (ps, br, 0),
                menu_open: false,
                menu_pinned: false,
                hover: None,
            };
        } else {
            self.mode = Mode::Hover;
        }
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn cursor_dpi(p: POINT) -> i32 {
    unsafe { crate::screens::dpi(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST)) }
}

unsafe fn run(config: &Config) -> Result<Option<Picked>> {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        let virtual_rect = RECT { left: vx, top: vy, right: vx + vw, bottom: vy + vh };

        let class = w!("CrustRegionPicker");
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_CROSS)?,
            lpszClassName: class,
            ..Default::default()
        });
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class,
            w!("Crust region picker"),
            WS_POPUP,
            vx,
            vy,
            vw,
            vh,
            None,
            None,
            Some(instance),
            None,
        )?;
        let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);

        let mut gdi_plus = 0;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        GdiplusStartup(&mut gdi_plus, &input, std::ptr::null_mut());

        let monitors = crate::screens::with_bounds().into_iter().map(|(id, rect)| MonitorBox { id, rect }).collect();
        let windows = crate::game::open_regions().into_iter().map(|(file, name, rect)| WindowBox { file, name, rect }).collect();
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);

        let mut state = State { config: config.clone(), virtual_rect, monitors, windows, cursor, mode: Mode::Hover };
        let result = talk(window, &mut state);

        GdiplusShutdown(gdi_plus);
        let _ = DestroyWindow(window);
        result
    }
}

unsafe fn talk(window: HWND, state: &mut State) -> Result<Option<Picked>> {
    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(Some(window));
        present(window, state)?;

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.hwnd != window {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                continue;
            }
            let client_p = POINT { x: msg.lParam.0 as i16 as i32, y: (msg.lParam.0 >> 16) as i16 as i32 };
            let screen_p = POINT { x: state.virtual_rect.left + client_p.x, y: state.virtual_rect.top + client_p.y };
            let dpi = cursor_dpi(screen_p);
            match msg.message {
                WM_MOUSEMOVE => {
                    let mut leave = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: window, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut leave);
                    state.on_move(screen_p, dpi);
                    present(window, state)?;
                }
                WM_MOUSELEAVE => {
                    if let Mode::Chosen { menu_open, menu_pinned, hover, .. } = &mut state.mode {
                        *hover = None;
                        if !*menu_pinned {
                            *menu_open = false;
                        }
                        present(window, state)?;
                    }
                }
                WM_LBUTTONDOWN => {
                    if let Some(hit) = state.hit_chosen(screen_p, dpi) {
                        if let Some(picked) = state.on_click_menu(hit) {
                            return Ok(Some(picked));
                        }
                        present(window, state)?;
                    } else if let Some(monitor) = monitor_at(&state.monitors, screen_p) {
                        state.mode = Mode::Dragging { monitor, start: screen_p, now: screen_p };
                        SetCapture(window);
                        present(window, state)?;
                    }
                }
                WM_LBUTTONUP => {
                    if let Mode::Dragging { monitor, start, now } = state.mode.clone() {
                        let _ = ReleaseCapture();
                        state.finish_drag(monitor, start, now);
                        present(window, state)?;
                    }
                }
                WM_CAPTURECHANGED => {
                    if matches!(state.mode, Mode::Dragging { .. }) {
                        state.mode = Mode::Hover;
                        present(window, state)?;
                    }
                }
                WM_RBUTTONUP => return Ok(None),
                WM_KEYDOWN => match VIRTUAL_KEY(msg.wParam.0 as u16) {
                    VK_ESCAPE => {
                        if state.handle_esc() {
                            return Ok(None);
                        }
                        present(window, state)?;
                    }
                    VK_RETURN => {
                        if let Mode::Chosen { target, auto, .. } = &state.mode {
                            return Ok(Some(Picked { target: target.clone(), auto_balance: *auto }));
                        }
                    }
                    _ => {}
                },
                WM_PAINT => {
                    let _ = ValidateRect(Some(window), None);
                    present(window, state)?;
                }
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        Ok(None)
    }
}

unsafe fn draw_text(graphics: *mut GpGraphics, text: &str, dpi: i32, rect: RECT, (size, bold, color, center): (i32, bool, u32, bool)) {
    unsafe {
        let (mut family, mut font, mut bounds) = (std::ptr::null_mut(), std::ptr::null_mut(), RectF::default());
        GdipCreateFontFamilyFromName(if bold { w!("Segoe UI Semibold") } else { w!("Segoe UI") }, std::ptr::null_mut(), &mut family);
        GdipCreateFont(family, (size * dpi / 96) as f32, FontStyleRegular.0, UnitPixel, &mut font);
        GdipDeleteFontFamily(family);
        let wide = HSTRING::from(text);
        let (w, h) = ((rect.right - rect.left) as f32, (rect.bottom - rect.top) as f32);
        let room = RectF { X: 0.0, Y: 0.0, Width: w, Height: h };
        GdipMeasureString(graphics, &wide, -1, font, &room, std::ptr::null(), &mut bounds, &mut 0, &mut 0);
        let x = if center { rect.left as f32 + (w - bounds.Width) / 2.0 } else { rect.left as f32 };
        let y = rect.top as f32 + (h - bounds.Height) / 2.0;
        let place = RectF { X: x, Y: y, Width: w, Height: h };
        let mut brush = std::ptr::null_mut();
        GdipCreateSolidFill(color, &mut brush);
        GdipDrawString(graphics, &wide, -1, font, &place, std::ptr::null(), brush as _);
        GdipDeleteBrush(brush as _);
        GdipDeleteFont(font);
    }
}

unsafe fn draw_gear(graphics: *mut GpGraphics, r: RECT, dpi: i32, color: u32) {
    let cx = (r.left + r.right) as f32 / 2.0;
    let cy = (r.top + r.bottom) as f32 / 2.0;
    let rad = 5.0 * dpi as f32 / 96.0;
    let tick = 2.6 * dpi as f32 / 96.0;
    unsafe {
        let mut pen = std::ptr::null_mut();
        GdipCreatePen1(color, (1.7 * dpi as f32 / 96.0).max(1.2), UnitPixel, &mut pen);
        GdipDrawEllipse(graphics, pen, cx - rad, cy - rad, rad * 2.0, rad * 2.0);
        for i in 0..8 {
            let (s, c) = ((i as f32) * std::f32::consts::FRAC_PI_4).sin_cos();
            GdipDrawLine(graphics, pen, cx + c * rad, cy + s * rad, cx + c * (rad + tick), cy + s * (rad + tick));
        }
        GdipDeletePen(pen);
    }
}

unsafe fn present(window: HWND, state: &State) -> Result<()> {
    unsafe {
        let vr = state.virtual_rect;
        let (width, height) = (vr.right - vr.left, vr.bottom - vr.top);
        if width <= 0 || height <= 0 {
            return Ok(());
        }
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
        let dc = CreateCompatibleDC(None);
        let mut pixels = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0) {
            Ok(b) => b,
            Err(e) => {
                let _ = DeleteDC(dc);
                return Err(e);
            }
        };
        const PREMULTIPLIED: i32 = 0xE200B;
        let (mut image, mut graphics) = (std::ptr::null_mut(), std::ptr::null_mut());
        GdipCreateBitmapFromScan0(width, height, width * 4, PREMULTIPLIED, Some(pixels as _), &mut image);
        GdipGetImageGraphicsContext(image as _, &mut graphics);
        GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
        GdipSetTextRenderingHint(graphics, TextRenderingHintAntiAlias);

        let local = |r: RECT| RECT { left: r.left - vr.left, top: r.top - vr.top, right: r.right - vr.left, bottom: r.bottom - vr.top };
        let (highlight, outline, badge) = match &state.mode {
            Mode::Hover => match window_at(&state.windows, state.cursor) {
                Some(w) => (Some(w.rect), ACCENT, Some(format!("{}x{} · {}", w.rect.right - w.rect.left, w.rect.bottom - w.rect.top, w.name))),
                None => (None, ACCENT, Some("Click a window or drag a region · Esc to cancel".into())),
            },
            Mode::Dragging { monitor, start, now } => {
                if is_click(*start, *now) {
                    match window_at(&state.windows, *start) {
                        Some(w) => (Some(w.rect), ACCENT, Some(format!("{}x{} · {}", w.rect.right - w.rect.left, w.rect.bottom - w.rect.top, w.name))),
                        None => (None, ACCENT, None),
                    }
                } else {
                    let raw = raw_drag_rect(*start, clamp_to_monitor(*now, monitor.rect));
                    let (rw, rh) = (raw.right - raw.left, raw.bottom - raw.top);
                    if rw < MIN_REGION as i32 || rh < MIN_REGION as i32 {
                        (Some(raw), ERROR_COLOR, Some(format!("{rw}x{rh} · Min {MIN_REGION}x{MIN_REGION}")))
                    } else {
                        (Some(raw), ACCENT, Some(format!("{rw}x{rh}")))
                    }
                }
            }
            Mode::Chosen { rect, .. } => (Some(*rect), ACCENT, Some(format!("{}x{}", rect.right - rect.left, rect.bottom - rect.top))),
        };

        GdipGraphicsClear(graphics, HIT_CLEAR);
        let mut dim = std::ptr::null_mut();
        GdipCreateSolidFill(BACKDROP, &mut dim);
        match highlight.map(local) {
            Some(c) => {
                // Draw 4 strips around the cutout so the live game shines through cleanly.
                let (l, t, r, b) = (c.left.clamp(0, width) as f32, c.top.clamp(0, height) as f32, c.right.clamp(0, width) as f32, c.bottom.clamp(0, height) as f32);
                GdipFillRectangle(graphics, dim as _, 0.0, 0.0, width as f32, t);
                GdipFillRectangle(graphics, dim as _, 0.0, b, width as f32, height as f32 - b);
                GdipFillRectangle(graphics, dim as _, 0.0, t, l, b - t);
                GdipFillRectangle(graphics, dim as _, r, t, width as f32 - r, b - t);
                let mut pen = std::ptr::null_mut();
                GdipCreatePen1(outline, 2.0, UnitPixel, &mut pen);
                GdipDrawRectangle(graphics, pen, l, t, r - l, b - t);
                GdipDeletePen(pen);
            }
            None => {
                GdipFillRectangle(graphics, dim as _, 0.0, 0.0, width as f32, height as f32);
            }
        }
        GdipDeleteBrush(dim as _);

        let dpi = cursor_dpi(state.cursor);
        let px = |n: i32| n * dpi / 96;
        if let Some(label) = badge {
            let (bw, bh) = (px(if label.len() > 24 { 320 } else { 150 }), px(28));
            let anchor = highlight.map_or(
                RECT { left: state.cursor.x + px(12), top: state.cursor.y + px(12), right: state.cursor.x + px(12) + bw, bottom: state.cursor.y + px(12) + bh },
                |r| {
                    let y = if r.top - bh - px(6) >= vr.top { r.top - bh - px(6) } else { r.top + px(6) };
                    RECT { left: r.left, top: y, right: r.left + bw, bottom: y + bh }
                },
            );
            let box_r = local(anchor);
            fill(graphics, [box_r.left as f32, box_r.top as f32, (box_r.right - box_r.left) as f32, (box_r.bottom - box_r.top) as f32], px(7) as f32, (PANEL, PANEL), true);
            draw_text(graphics, &label, dpi, RECT { left: box_r.left + px(10), right: box_r.right - px(10), ..box_r }, (13, false, if outline == ERROR_COLOR { ERROR_COLOR } else { TEXT }, false));
        }

        if let Mode::Chosen { rect, auto, preview, menu_open, hover, .. } = &state.mode {
            let dpi = cursor_dpi(POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 });
            let px = |n: i32| n * dpi / 96;
            let layout = state.layout(*rect, dpi);
            let p = local(layout.pill);
            let (pw, ph) = ((p.right - p.left) as f32, (p.bottom - p.top) as f32);
            fill(graphics, [p.left as f32, p.top as f32, pw, ph], px(10) as f32, (PANEL_LINE, PANEL_LINE), true);
            fill(graphics, [p.left as f32 + 1.0, p.top as f32 + 1.0, pw - 2.0, ph - 2.0], px(9) as f32, (PANEL, PANEL), true);

            let u = local(layout.use_btn);
            let colors = if *hover == Some(Hit::Use) { BRIGHT } else { SOFT };
            fill(graphics, [u.left as f32, u.top as f32, (u.right - u.left) as f32, (u.bottom - u.top) as f32], px(7) as f32, colors, true);
            draw_text(graphics, "Use", dpi, u, (13, true, 0xFFFFFFFF, true));

            let g = local(layout.gear_btn);
            if *hover == Some(Hit::Gear) || *menu_open {
                fill(graphics, [g.left as f32, g.top as f32, (g.right - g.left) as f32, (g.bottom - g.top) as f32], px(7) as f32, (ITEM_HOVER, ITEM_HOVER), true);
            }
            draw_gear(graphics, g, dpi, if *hover == Some(Hit::Gear) || *menu_open { 0xFFFFFFFF } else { DIM });

            if *menu_open {
                let m = local(layout.menu);
                let (mw, mh) = ((m.right - m.left) as f32, (m.bottom - m.top) as f32);
                fill(graphics, [m.left as f32, m.top as f32, mw, mh], px(9) as f32, (PANEL_LINE, PANEL_LINE), true);
                fill(graphics, [m.left as f32 + 1.0, m.top as f32 + 1.0, mw - 2.0, mh - 2.0], px(8) as f32, (PANEL, PANEL), true);

                let auto_label = format!("Auto-balanced · {}x{} · {} Mbps", preview.0.0, preview.0.1, preview.1);
                let labels = [
                    (Hit::Auto, auto_label, *auto),
                    (Hit::Keep, "Keep my settings".into(), !*auto),
                    (Hit::Redraw, "Redraw".into(), false),
                ];
                for ((hit, r), (_, label, checked)) in layout.items.iter().zip(labels) {
                    let ir = local(*r);
                    if *hover == Some(*hit) {
                        fill(graphics, [ir.left as f32, ir.top as f32, (ir.right - ir.left) as f32, (ir.bottom - ir.top) as f32], px(6) as f32, (ITEM_HOVER, ITEM_HOVER), true);
                    }
                    let text_r = RECT { left: ir.left + px(12), right: ir.right - px(24), ..ir };
                    draw_text(graphics, &label, dpi, text_r, (13, false, if *hit == Hit::Redraw { DIM } else { TEXT }, false));
                    if checked {
                        let (cx, cy) = (ir.right - px(16), (ir.top + ir.bottom) / 2);
                        let s = dpi as f32 / 96.0;
                        let mut pen = std::ptr::null_mut();
                        GdipCreatePen1(ACCENT, 1.8 * s, UnitPixel, &mut pen);
                        GdipDrawLine(graphics, pen, cx as f32 - 3.5 * s, cy as f32, cx as f32 - 0.5 * s, cy as f32 + 3.5 * s);
                        GdipDrawLine(graphics, pen, cx as f32 - 0.5 * s, cy as f32 + 3.5 * s, cx as f32 + 5.0 * s, cy as f32 - 3.5 * s);
                        GdipDeletePen(pen);
                    }
                }
            }
        }

        GdipDeleteGraphics(graphics);
        GdipDisposeImage(image as _);

        let old = SelectObject(dc, bitmap.into());
        let to = POINT { x: vr.left, y: vr.top };
        let size = SIZE { cx: width, cy: height };
        let from = POINT::default();
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        let shown = UpdateLayeredWindow(window, None, Some(&to), Some(&size), Some(dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA);
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_drag_to_starting_monitor_and_enforces_min_size() {
        let left_mon = MonitorBox { id: "left".into(), rect: RECT { left: -1920, top: 0, right: 0, bottom: 1080 } };
        assert!(is_click(POINT { x: -500, y: 200 }, POINT { x: -495, y: 205 }));
        assert!(!is_click(POINT { x: -500, y: 200 }, POINT { x: -492, y: 200 }));
        assert!(drag_target(&left_mon, POINT { x: -500, y: 200 }, POINT { x: -420, y: 280 }).is_none(), "too small");
        let (target, rect) = drag_target(&left_mon, POINT { x: -500, y: 200 }, POINT { x: 300, y: 800 }).unwrap();
        assert_eq!(rect, RECT { left: -500, top: 200, right: 0, bottom: 800 });
        assert_eq!(target, RegionTarget::Screen { monitor: "left".into(), x: 1420, y: 200, width: 500, height: 600 });
    }

    #[test]
    fn picks_topmost_window_under_cursor() {
        let windows = [
            WindowBox { file: "top".into(), name: "Top".into(), rect: RECT { left: 100, top: 100, right: 500, bottom: 500 } },
            WindowBox { file: "back".into(), name: "Back".into(), rect: RECT { left: 0, top: 0, right: 900, bottom: 900 } },
        ];
        assert_eq!(window_at(&windows, POINT { x: 200, y: 200 }).map(|w| w.file.as_str()), Some("top"));
        assert_eq!(window_at(&windows, POINT { x: 600, y: 600 }).map(|w| w.file.as_str()), Some("back"));
        assert!(window_at(&windows, POINT { x: 950, y: 600 }).is_none());
    }

    #[test]
    fn pill_and_menu_stay_inside_monitor() {
        let bounds = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let l = place_pill(RECT { left: 1600, top: 900, right: 1910, bottom: 1070 }, bounds, 96, 240);
        assert!(l.pill.right <= bounds.right - 8 && l.pill.bottom <= bounds.bottom - 8);
        assert!(l.menu.left >= bounds.left + 8 && l.menu.right <= bounds.right - 8 && l.menu.top >= bounds.top + 8 && l.menu.bottom <= bounds.bottom - 8);
    }

    #[test]
    fn esc_closes_pinned_menu_before_canceling_and_menu_keeps_overlay_open() {
        let folder = std::env::temp_dir().join(format!("crust-region-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let config = crate::config::load(&folder.join("config.txt"), false).unwrap();
        let _ = std::fs::remove_dir_all(&folder);
        let mut s = State {
            config,
            virtual_rect: RECT { right: 1920, bottom: 1080, ..Default::default() },
            monitors: vec![MonitorBox { id: "m".into(), rect: RECT { right: 1920, bottom: 1080, ..Default::default() } }],
            windows: Vec::new(),
            cursor: POINT::default(),
            mode: Mode::Chosen {
                target: RegionTarget::Screen { monitor: "m".into(), x: 0, y: 0, width: 800, height: 600 },
                rect: RECT { right: 800, bottom: 600, ..Default::default() },
                auto: true,
                preview: ((800, 600), 6, 0),
                menu_open: false,
                menu_pinned: false,
                hover: None,
            },
        };
        assert!(s.on_click_menu(Hit::Gear).is_none());
        assert!(s.on_click_menu(Hit::Keep).is_none());
        assert!(matches!(&s.mode, Mode::Chosen { auto: false, menu_open: true, menu_pinned: true, .. }));
        assert!(!s.handle_esc(), "first Esc closes pinned menu");
        assert!(s.handle_esc(), "second Esc cancels picker");
        assert!(s.on_click_menu(Hit::Redraw).is_none());
        assert!(matches!(s.mode, Mode::Hover));
    }
}
