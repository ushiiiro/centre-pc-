//! Fenêtres Win32 superposées, transparentes et traversantes aux clics.

use std::io;
use std::{mem, ptr, slice};
use windows::core::w;
use windows::Win32::Foundation::{
    COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::reticle_editor::{ReticleSettings, ReticleShape};

#[derive(Clone, Debug)]
pub(crate) struct Target {
    pub(crate) title: String,
    pub(crate) pid: u32,
    handle: HWND,
}

impl Target {
    pub(crate) fn same_window(&self, other: &Self) -> bool {
        self.handle == other.handle && self.pid == other.pid
    }

    pub(crate) fn is_open(&self) -> bool {
        unsafe { IsWindow(self.handle) }.as_bool() && owner(self.handle) == self.pid
    }

    pub(crate) fn focused_frame(&self) -> Option<Frame> {
        let foreground = unsafe { GetForegroundWindow() };
        if foreground != self.handle || !self.is_open() || unsafe { IsIconic(foreground) }.as_bool()
        {
            return None;
        }
        let mut client = RECT::default();
        unsafe { GetClientRect(foreground, &mut client) }.ok()?;
        let mut start = POINT {
            x: client.left,
            y: client.top,
        };
        let mut end = POINT {
            x: client.right,
            y: client.bottom,
        };
        if !unsafe { ClientToScreen(foreground, &mut start) }.as_bool()
            || !unsafe { ClientToScreen(foreground, &mut end) }.as_bool()
        {
            return None;
        }
        let width = end.x.checked_sub(start.x)?;
        let height = end.y.checked_sub(start.y)?;
        (width > 0 && height > 0).then_some(Frame {
            x: start.x,
            y: start.y,
            width,
            height,
        })
    }
}

pub(crate) fn windows() -> io::Result<Vec<Target>> {
    let mut targets: Vec<Target> = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect_target),
            LPARAM(&mut targets as *mut Vec<Target> as isize),
        )
    }
    .map_err(io::Error::other)?;
    targets.sort_by(|left, right| left.title.to_lowercase().cmp(&right.title.to_lowercase()));
    Ok(targets)
}

unsafe extern "system" fn collect_target(
    window: HWND,
    data: LPARAM,
) -> windows::Win32::Foundation::BOOL {
    use windows::Win32::Foundation::BOOL;
    if !unsafe { IsWindowVisible(window) }.as_bool() {
        return BOOL(1);
    }
    let pid = owner(window);
    if pid == 0 || pid == std::process::id() {
        return BOOL(1);
    }
    let mut title = [0_u16; 384];
    let length = unsafe { GetWindowTextW(window, &mut title) };
    if length > 0 {
        let title = String::from_utf16_lossy(&title[..length as usize]);
        let targets = unsafe { &mut *(data.0 as *mut Vec<Target>) };
        targets.push(Target {
            title,
            pid,
            handle: window,
        });
    }
    BOOL(1)
}

fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Frame {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Frame {
    fn panel(self, width: i32, height: i32, position: [f32; 2]) -> Self {
        let width = width.min(self.width);
        let height = height.min(self.height);
        Self {
            x: self.x + ((self.width - width) as f32 * position[0]).round() as i32,
            y: self.y + ((self.height - height) as f32 * position[1]).round() as i32,
            width,
            height,
        }
    }

    fn reticle(self, radius: i32, position: [f32; 2]) -> (Self, [i32; 2]) {
        let x = self.x + ((self.width - 1) as f32 * position[0]).round() as i32;
        let y = self.y + ((self.height - 1) as f32 * position[1]).round() as i32;
        let min_x = (x - radius).max(self.x);
        let min_y = (y - radius).max(self.y);
        let max_x = (x + radius + 1).min(self.x + self.width);
        let max_y = (y + radius + 1).min(self.y + self.height);
        (
            Self {
                x: min_x,
                y: min_y,
                width: max_x - min_x,
                height: max_y - min_y,
            },
            [x - min_x, y - min_y],
        )
    }
}

struct LayerWindow(HWND);

impl LayerWindow {
    fn new(name: windows::core::PCWSTR) -> io::Result<Self> {
        const CLASS: windows::core::PCWSTR = w!("CentrePC.ExternalOverlay");
        let instance = HINSTANCE(
            unsafe { GetModuleHandleW(None) }
                .map_err(io::Error::other)?
                .0,
        );
        let class = WNDCLASSW {
            lpfnWndProc: Some(overlay_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(1410) {
                return Err(error);
            }
        }
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                CLASS,
                name,
                WS_POPUP,
                0,
                0,
                1,
                1,
                HWND(0),
                HMENU(0),
                instance,
                None,
            )
        };
        if window.0 == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(window))
    }

    fn hide(&self) {
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }

    fn show(
        &self,
        frame: Frame,
        bitmap: &Surface,
        opacity: u8,
        insert_after: HWND,
    ) -> io::Result<()> {
        let destination = POINT {
            x: frame.x,
            y: frame.y,
        };
        let size = SIZE {
            cx: frame.width,
            cy: frame.height,
        };
        let source = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                self.0,
                HDC(0),
                Some(&destination),
                Some(&size),
                bitmap.dc,
                Some(&source),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .map_err(io::Error::other)?;
            SetWindowPos(
                self.0,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .map_err(io::Error::other)
        }
    }
}

impl Drop for LayerWindow {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, message, wp, lp) },
    }
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u32,
    width: usize,
    length: usize,
}

impl Surface {
    fn new(width: i32, height: i32) -> io::Result<Self> {
        let length = width
            .checked_mul(height)
            .filter(|length| *length > 0)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Dimensions d’overlay invalides",
                )
            })? as usize;
        let dc = unsafe { CreateCompatibleDC(HDC(0)) };
        if dc.0 == 0 {
            return Err(io::Error::last_os_error());
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = ptr::null_mut();
        let bitmap =
            match unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, HANDLE(0), 0) }
            {
                Ok(bitmap) => bitmap,
                Err(error) => {
                    let _ = unsafe { DeleteDC(dc) };
                    return Err(io::Error::other(error));
                }
            };
        let previous = unsafe { SelectObject(dc, bitmap) };
        if previous.0 == 0 || previous.0 == -1 || pixels.is_null() {
            let _ = unsafe { DeleteDC(dc) };
            let _ = unsafe { DeleteObject(bitmap) };
            return Err(io::Error::other("Surface de l’overlay inaccessible"));
        }
        let mut surface = Self {
            dc,
            bitmap,
            previous,
            pixels: pixels.cast(),
            width: width as usize,
            length,
        };
        surface.pixels().fill(0);
        Ok(surface)
    }

    fn pixels(&mut self) -> &mut [u32] {
        // GDI operations must be flushed before CPU writes to the selected DIB.
        unsafe { slice::from_raw_parts_mut(self.pixels, self.length) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap);
            let _ = DeleteDC(self.dc);
        }
    }
}

pub(crate) const HUD_SEPARATOR: &str = "  ·  ";

#[derive(PartialEq)]
pub(crate) struct HudLine {
    pub(crate) label: &'static str,
    pub(crate) value: String,
    pub(crate) label_color: [u8; 3],
    pub(crate) value_color: [u8; 3],
}

#[derive(PartialEq)]
struct HudFrame {
    frame: Frame,
    lines: Vec<HudLine>,
    font: i32,
    opacity: u8,
}

pub(crate) struct Layers {
    hud: LayerWindow,
    reticle: LayerWindow,
    last_hud: Option<HudFrame>,
    last_reticle: Option<(Frame, [i32; 2], ReticleSettings)>,
}

impl Layers {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            hud: LayerWindow::new(w!("Centre PC - Performances"))?,
            reticle: LayerWindow::new(w!("Centre PC - Réticule"))?,
            last_hud: None,
            last_reticle: None,
        })
    }

    pub(crate) fn hide_hud(&mut self) {
        if self.last_hud.take().is_some() {
            self.hud.hide();
        }
    }

    pub(crate) fn hide_reticle(&mut self) {
        if self.last_reticle.take().is_some() {
            self.reticle.hide();
        }
    }

    pub(crate) fn hide(&mut self) {
        self.hide_hud();
        self.hide_reticle();
    }

    pub(crate) fn hud(
        &mut self,
        game: Frame,
        lines: Vec<HudLine>,
        position: [f32; 2],
        size: u16,
        opacity: u8,
    ) -> io::Result<()> {
        if lines.is_empty() || opacity == 0 {
            self.hide_hud();
            return Ok(());
        }
        let font = (17 * i32::from(size) / 100).max(10);
        let line_height = font + 5;
        let frame = game.panel(font * 18, line_height * lines.len() as i32 + 16, position);
        let next = HudFrame {
            frame,
            lines,
            font,
            opacity,
        };
        if self.last_hud.as_ref() == Some(&next) {
            return Ok(());
        }
        let mut surface = Surface::new(frame.width, frame.height)?;
        draw_text(&mut surface, &next.lines, font, line_height)?;
        let insert_after = if self.last_reticle.is_some() {
            self.reticle.0
        } else {
            HWND_TOPMOST
        };
        self.hud
            .show(frame, &surface, scale_alpha(opacity), insert_after)?;
        self.last_hud = Some(next);
        Ok(())
    }

    pub(crate) fn reticle(&mut self, game: Frame, settings: &ReticleSettings) -> io::Result<()> {
        if settings.opacity == 0 {
            self.hide_reticle();
            return Ok(());
        }
        let radius = settings.size * 0.5;
        let (frame, origin) = game.reticle(
            (radius + settings.thickness / 2.0 + 1.0).ceil() as i32,
            settings.position,
        );
        let next = (frame, origin, settings.clone());
        if self.last_reticle.as_ref() == Some(&next) {
            return Ok(());
        }
        let mut surface = Surface::new(frame.width, frame.height)?;
        let color = settings.color;
        for (index, pixel) in surface.pixels().iter_mut().enumerate() {
            let x = ((index % frame.width as usize) as i32 - origin[0]).unsigned_abs() as f32;
            let y = ((index / frame.width as usize) as i32 - origin[1]).unsigned_abs() as f32;
            let half = settings.thickness.min(radius) / 2.0;
            let outside = match settings.shape {
                ReticleShape::Dot => x.hypot(y) - radius,
                ReticleShape::Circle => (x.hypot(y) - (radius - half)).abs() - half,
                ReticleShape::Cross => {
                    let gap = settings.gap.min(radius - half);
                    let h = (x - x.clamp(gap, radius)).hypot(y);
                    let v = (y - y.clamp(gap, radius)).hypot(x);
                    h.min(v) - half
                }
            };
            *pixel = pack(
                color,
                ((0.75 - outside).clamp(0.0, 1.0) * 255.0).round() as u8,
            );
        }
        self.reticle
            .show(frame, &surface, scale_alpha(settings.opacity), HWND_TOPMOST)?;
        self.last_reticle = Some(next);
        Ok(())
    }
}

fn draw_text(
    surface: &mut Surface,
    lines: &[HudLine],
    font: i32,
    line_height: i32,
) -> io::Result<()> {
    const LEFT: i32 = 10;
    const TOP: i32 = 8;

    let font_handle = unsafe {
        CreateFontW(
            -font,
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            0,
            0,
            ANTIALIASED_QUALITY.0 as u32,
            0,
            w!("Segoe UI"),
        )
    };
    if font_handle.0 == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut value_starts = Vec::with_capacity(lines.len());
    unsafe {
        let previous = SelectObject(surface.dc, font_handle);
        if previous.0 == 0 || previous.0 == -1 {
            let _ = DeleteObject(font_handle);
            return Err(io::Error::other("Police de l’overlay inaccessible"));
        }
        SetBkMode(surface.dc, TRANSPARENT);
        SetTextColor(surface.dc, COLORREF(0x00ff_ffff));
        let result = lines.iter().enumerate().try_for_each(|(index, line)| {
            let label: Vec<_> = line
                .label
                .encode_utf16()
                .chain(HUD_SEPARATOR.encode_utf16())
                .collect();
            let value: Vec<_> = line.value.encode_utf16().collect();
            let mut extent = SIZE::default();
            let y = TOP + index as i32 * line_height;
            if !GetTextExtentPoint32W(surface.dc, &label, &mut extent).as_bool()
                || !TextOutW(surface.dc, LEFT, y, &label).as_bool()
                || !TextOutW(surface.dc, LEFT + extent.cx, y, &value).as_bool()
            {
                return Err(io::Error::other("Tracé du texte de l’overlay impossible"));
            }
            value_starts.push((LEFT + extent.cx) as usize);
            Ok(())
        });
        let _ = GdiFlush();
        SelectObject(surface.dc, previous);
        let _ = DeleteObject(font_handle);
        result?;
    }
    // The white glyphs give GDI's antialias coverage before tinting the two runs.
    let width = surface.width;
    for (y, pixels) in surface.pixels().chunks_mut(width).enumerate() {
        let line_index = y.saturating_sub(TOP as usize) / line_height as usize;
        let Some(line) = lines.get(line_index) else {
            pixels.fill(u32::from_le_bytes([33, 23, 18, 225]));
            continue;
        };
        let (label, value) = pixels.split_at_mut(value_starts[line_index].min(width));
        for (pixels, color) in [(label, line.label_color), (value, line.value_color)] {
            let [r, g, b] = color.map(u16::from);
            for pixel in pixels {
                let coverage = (*pixel & 255) as u16;
                let over = |ink, background| {
                    ((ink * coverage + background * (255 - coverage) + 127) / 255) as u8
                };
                *pixel =
                    u32::from_le_bytes([over(b, 33), over(g, 23), over(r, 18), over(255, 225)]);
            }
        }
    }
    Ok(())
}

fn pack(color: [u8; 3], alpha: u8) -> u32 {
    let premultiply = |value| ((u16::from(value) * u16::from(alpha) + 127) / 255) as u8;
    u32::from_le_bytes([
        premultiply(color[2]),
        premultiply(color[1]),
        premultiply(color[0]),
        alpha,
    ])
}

fn scale_alpha(percent: u8) -> u8 {
    ((u16::from(percent) * 255 + 50) / 100) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_and_reticle_stay_inside_the_game_on_a_secondary_monitor() {
        let game = Frame {
            x: -2560,
            y: 120,
            width: 2560,
            height: 1440,
        };
        let panel = game.panel(500, 300, [1.0, 1.0]);
        assert_eq!((panel.x + panel.width, panel.y + panel.height), (0, 1560));
        let (reticle, center) = game.reticle(15, [0.0, 0.0]);
        assert_eq!((reticle.x, reticle.y, center), (-2560, 120, [0, 0]));
    }

    #[test]
    fn hud_draws_each_label_and_value_with_its_own_color() {
        let mut surface = Surface::new(240, 80).unwrap();
        let lines = [
            HudLine {
                label: "FPS",
                value: "60".into(),
                label_color: [255, 0, 0],
                value_color: [0, 255, 0],
            },
            HudLine {
                label: "RAM",
                value: "8 Gio".into(),
                label_color: [0, 0, 255],
                value_color: [0, 0, 0],
            },
        ];
        draw_text(&mut surface, &lines, 22, 27).unwrap();
        let (first, second) = surface.pixels().split_at(35 * 240);
        assert_eq!(first[0], u32::from_le_bytes([33, 23, 18, 225]));
        assert!(first.contains(&pack(lines[0].label_color, 255)));
        assert!(first.contains(&pack(lines[0].value_color, 255)));
        assert!(second.contains(&pack(lines[1].label_color, 255)));
        assert!(second.contains(&pack(lines[1].value_color, 255)));
    }
}
