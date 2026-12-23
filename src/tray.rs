//! Icône Centre PC dans la zone de notification de Windows.

use std::cell::Cell;
use std::io;
use std::mem::size_of;
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    BOOL, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HDC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NINF_KEY, NIN_SELECT, NOTIFYICONDATAW,
    NOTIFYICONIDENTIFIER, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const WINDOW_CLASS: PCWSTR = w!("CentrePC.NotificationArea");
const ICON_ID: u32 = 1;
const ICON_MESSAGE: u32 = WM_APP + 1;
const HIDDEN_ROOT_MESSAGE: u32 = WM_APP + 2;
const RETRY_TIMER: usize = 1;
const HIDDEN_ROOT_TIMER: usize = 2;
const RETRY_MS: u32 = 3000;
const HIDDEN_ROOT_MS: u32 = 150;
const MIXER_ROOT_MS: u32 = 16;
const STARTUP_WAIT: Duration = Duration::from_secs(2);
const SHUTDOWN_WAIT: Duration = Duration::from_millis(300);
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    OpenMain,
    OpenQuick(RECT),
    OpenMixer(RECT),
}

pub struct Tray {
    hwnd: HWND,
    actions: mpsc::Receiver<TrayAction>,
    active: Arc<AtomicBool>,
    finished: mpsc::Receiver<()>,
}

impl Tray {
    pub fn new(ctx: egui::Context) -> Result<Self, String> {
        let (send_action, actions) = mpsc::channel();
        let (send_ready, ready) = mpsc::sync_channel(0);
        let (send_finished, finished) = mpsc::channel();
        let active = Arc::new(AtomicBool::new(false));
        let worker_active = Arc::clone(&active);
        thread::Builder::new()
            .name("centre-pc-tray".to_owned())
            .spawn(move || {
                match TrayWindow::new(ctx, send_action, worker_active) {
                    Ok(window) => {
                        if send_ready.send(Ok(window.hwnd)).is_ok() {
                            window.state.register_icon(window.hwnd);
                            window.run();
                        }
                    }
                    Err(error) => {
                        let _ = send_ready.send(Err(error));
                    }
                }
                let _ = send_finished.send(());
            })
            .map_err(|error| error.to_string())?;

        let hwnd = ready
            .recv_timeout(STARTUP_WAIT)
            .map_err(|_| "La zone de notification n’a pas démarré".to_owned())??;
        Ok(Self {
            hwnd,
            actions,
            active,
            finished,
        })
    }

    pub fn try_action(&self) -> Option<TrayAction> {
        self.actions.try_recv().ok()
    }

    pub fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn shutdown(&self) {
        let _ = unsafe { PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }

    pub fn hidden_root(&self, root: Option<HWND>, live_mixer: bool) {
        let root = root.unwrap_or_default();
        let period = if live_mixer {
            MIXER_ROOT_MS
        } else {
            HIDDEN_ROOT_MS
        };
        let _ = unsafe {
            PostMessageW(
                self.hwnd,
                HIDDEN_ROOT_MESSAGE,
                WPARAM(period as usize),
                LPARAM(root.0),
            )
        };
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if self.finished.try_recv() == Err(mpsc::TryRecvError::Empty) {
            self.shutdown();
            let _ = self.finished.recv_timeout(SHUTDOWN_WAIT);
        }
    }
}

struct TrayWindow {
    hwnd: HWND,
    instance: HINSTANCE,
    state: Box<WindowState>,
}

impl TrayWindow {
    fn new(
        ctx: egui::Context,
        actions: mpsc::Sender<TrayAction>,
        active: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let instance = HINSTANCE(
            unsafe { GetModuleHandleW(None) }
                .map_err(|e| e.to_string())?
                .0,
        );
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        if taskbar_created == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        let state = Box::new(WindowState {
            ctx,
            actions,
            active,
            icon: NativeIcon::new().map_err(|e| e.to_string())?,
            taskbar_created,
            hidden_root: Cell::new(HWND(0)),
            closing: Cell::new(false),
            destroyed: Cell::new(false),
        });
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: WINDOW_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(io::Error::last_os_error().to_string());
        }

        // Une fenêtre de premier niveau reçoit le message diffusé TaskbarCreated.
        // Son contexte DPI est indépendant de celui de la fenêtre eframe.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                WINDOW_CLASS,
                w!("Centre PC"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                HWND(0),
                HMENU(0),
                instance,
                None,
            )
        };
        if hwnd.0 == 0 {
            let error = io::Error::last_os_error().to_string();
            let _ = unsafe { UnregisterClassW(WINDOW_CLASS, instance) };
            return Err(error);
        }

        // La boîte reste en place jusqu’à la destruction de la fenêtre.
        let state_ptr = state.as_ref() as *const WindowState as isize;
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr) };
        if unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } != state_ptr {
            let _ = unsafe { DestroyWindow(hwnd) };
            let _ = unsafe { UnregisterClassW(WINDOW_CLASS, instance) };
            return Err("Impossible d’associer l’icône à sa fenêtre Windows".to_owned());
        }

        Ok(Self {
            hwnd,
            instance,
            state,
        })
    }

    fn run(&self) {
        let mut message = MSG::default();
        while unsafe { GetMessageW(&mut message, HWND(0), 0, 0) }.0 > 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

impl Drop for TrayWindow {
    fn drop(&mut self) {
        if !self.state.destroyed.get() {
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
        let _ = unsafe { UnregisterClassW(WINDOW_CLASS, self.instance) };
    }
}

struct WindowState {
    ctx: egui::Context,
    actions: mpsc::Sender<TrayAction>,
    active: Arc<AtomicBool>,
    icon: NativeIcon,
    taskbar_created: u32,
    hidden_root: Cell<HWND>,
    closing: Cell<bool>,
    destroyed: Cell<bool>,
}

impl WindowState {
    fn icon_data(&self, hwnd: HWND) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: ICON_MESSAGE,
            hIcon: self.icon.0,
            ..Default::default()
        };
        for (dest, unit) in data.szTip.iter_mut().zip("Centre PC".encode_utf16()) {
            *dest = unit;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        data
    }

    fn register_icon(&self, hwnd: HWND) {
        let data = self.icon_data(hwnd);
        let present = unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool()
            || unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool();
        let active = present && unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) }.as_bool();
        self.active.store(active, Ordering::Release);
        if active {
            let _ = unsafe { KillTimer(hwnd, RETRY_TIMER) };
        } else {
            if present {
                unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
            }
            unsafe { SetTimer(hwnd, RETRY_TIMER, RETRY_MS, None) };
        }
    }

    fn send(&self, action: TrayAction) {
        if self.actions.send(action).is_ok() {
            let root = self.hidden_root.get();
            if root.0 != 0 {
                let _ = unsafe { PostMessageW(root, WM_PAINT, WPARAM(0), LPARAM(0)) };
            } else {
                self.ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        }
    }

    fn anchor(hwnd: HWND, event_point: [i32; 2]) -> RECT {
        let identifier = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            ..Default::default()
        };
        if let Ok(rect) = unsafe { Shell_NotifyIconGetRect(&identifier) } {
            if rect.left < rect.right && rect.top < rect.bottom {
                return rect;
            }
        }

        let mut point = POINT::default();
        let [x, y] = if event_point != [-1, -1] {
            event_point
        } else if unsafe { GetPhysicalCursorPos(&mut point) }.is_ok() {
            [point.x, point.y]
        } else {
            event_point
        };
        RECT {
            left: x,
            right: x + 1,
            top: y,
            bottom: y + 1,
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowState;
    let Some(state) = (unsafe { state_ptr.as_ref() }) else {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    };

    match message {
        msg if msg == state.taskbar_created => {
            if !state.closing.get() {
                state.register_icon(hwnd);
            }
        }
        WM_TIMER if wparam.0 == RETRY_TIMER => {
            if !state.closing.get() && !state.active.load(Ordering::Acquire) {
                state.register_icon(hwnd);
            }
        }
        HIDDEN_ROOT_MESSAGE => {
            state.hidden_root.set(HWND(lparam.0));
            if lparam.0 == 0 {
                let _ = unsafe { KillTimer(hwnd, HIDDEN_ROOT_TIMER) };
            } else {
                unsafe { SetTimer(hwnd, HIDDEN_ROOT_TIMER, wparam.0 as u32, None) };
            }
        }
        WM_TIMER if wparam.0 == HIDDEN_ROOT_TIMER => {
            let root = state.hidden_root.get();
            if root.0 != 0 && !unsafe { IsWindowVisible(root) }.as_bool() {
                // winit 0.28 can leave eframe polling an internal redraw request
                // while this HWND is hidden. Deliver a paint event explicitly.
                let _ = unsafe { PostMessageW(root, WM_PAINT, WPARAM(0), LPARAM(0)) };
            }
        }
        ICON_MESSAGE if !state.closing.get() => {
            let icon_id = (lparam.0 as u32) >> 16;
            if icon_id == ICON_ID {
                let event = lparam.0 as u16 as u32;
                let event_point = [wparam.0 as i16 as i32, (wparam.0 >> 16) as i16 as i32];
                match event {
                    NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP => state.send(TrayAction::OpenMain),
                    WM_MBUTTONUP => state.send(TrayAction::OpenMixer(WindowState::anchor(
                        hwnd,
                        event_point,
                    ))),
                    WM_CONTEXTMENU => state.send(TrayAction::OpenQuick(WindowState::anchor(
                        hwnd,
                        event_point,
                    ))),
                    _ => {}
                }
            }
        }
        WM_CLOSE => {
            state.closing.set(true);
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        WM_DESTROY => {
            state.destroyed.set(true);
            if state.active.swap(false, Ordering::AcqRel) {
                unsafe { Shell_NotifyIconW(NIM_DELETE, &state.icon_data(hwnd)) };
            }
            unsafe { PostQuitMessage(0) };
        }
        WM_NCDESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
        }
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

const ICON_PIXELS: [[u8; 16]; 16] = [
    *b"................",
    *b"...dddddddddd...",
    *b"..dddddddddddd..",
    *b".ddccccccccccdd.",
    *b".ddcsssssssscdd.",
    *b".ddcssssssgscdd.",
    *b".ddcsssgssgscdd.",
    *b".ddcsssgssgscdd.",
    *b".ddcsgsgssgscdd.",
    *b".ddcsssssssscdd.",
    *b".ddccccccccccdd.",
    *b".ddddddccdddddd.",
    *b".ddddccccccdddd.",
    *b"..dddddddddddd..",
    *b"...dddddddddd...",
    *b"................",
];

const ICON_SIDE: usize = 32;

pub fn app_icon() -> egui::IconData {
    let mut rgba = Vec::with_capacity(ICON_SIDE * ICON_SIDE * 4);
    for y in 0..ICON_SIDE {
        for x in 0..ICON_SIDE {
            let pixel = match ICON_PIXELS[y / 2][x / 2] {
                b'd' => [15, 25, 42, 255],
                b'c' => [114, 248, 218, 255],
                b's' => [27, 55, 75, 255],
                b'g' => [166, 236, 255, 255],
                _ => [0, 0, 0, 0],
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    egui::IconData {
        rgba,
        width: ICON_SIDE as u32,
        height: ICON_SIDE as u32,
    }
}

struct NativeIcon(HICON);

impl NativeIcon {
    fn new() -> windows::core::Result<Self> {
        let mut icon = app_icon();
        let mut mask = [0_u8; ICON_SIDE * ICON_SIDE / 8];
        for (index, pixel) in icon.rgba.chunks_exact_mut(4).enumerate() {
            // DIB 32 bits BGRA et masque monochrome pour les pixels transparents.
            pixel.swap(0, 2);
            if pixel[3] == 0 {
                mask[index / 8] |= 0x80 >> (index % 8);
            }
        }
        let side = ICON_SIDE as i32;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side,
                biHeight: -side,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = ptr::null_mut();
        let color =
            unsafe { CreateDIBSection(HDC(0), &info, DIB_RGB_COLORS, &mut bits, HANDLE(0), 0) }?;
        unsafe { slice::from_raw_parts_mut(bits.cast::<u8>(), icon.rgba.len()) }
            .copy_from_slice(&icon.rgba);
        let mask = unsafe { CreateBitmap(side, side, 1, 1, Some(mask.as_ptr().cast())) };
        let result = if mask.0 == 0 {
            Err(windows::core::Error::from_win32())
        } else {
            let result = unsafe {
                CreateIconIndirect(&ICONINFO {
                    fIcon: BOOL(1),
                    hbmMask: mask,
                    hbmColor: color,
                    ..Default::default()
                })
            };
            unsafe { DeleteObject(mask) };
            result.map(Self)
        };
        unsafe { DeleteObject(color) };
        result
    }
}

impl Drop for NativeIcon {
    fn drop(&mut self) {
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the interactive Windows notification area"]
    fn shell_notifications_dispatch_actions_and_shutdown_removes_icon() {
        let tray = Tray::new(egui::Context::default()).unwrap();
        let deadline = std::time::Instant::now() + STARTUP_WAIT;
        while !tray.active() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(tray.active(), "the shell did not register the icon");

        for message in [WM_LBUTTONUP, WM_CONTEXTMENU] {
            let event = LPARAM(((ICON_ID << 16) | message) as isize);
            unsafe { PostMessageW(tray.hwnd, ICON_MESSAGE, WPARAM(0), event) }.unwrap();
            let action = tray.actions.recv_timeout(STARTUP_WAIT).unwrap();
            if message == WM_LBUTTONUP {
                assert_eq!(action, TrayAction::OpenMain);
            } else {
                assert!(matches!(action, TrayAction::OpenQuick(rect) if rect.right > rect.left));
            }
        }

        let hwnd = tray.hwnd;
        drop(tray);
        assert!(!unsafe { IsWindow(hwnd) }.as_bool());
    }
}
