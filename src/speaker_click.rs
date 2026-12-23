use crate::windows_speaker::{SpeakerDiscovery, SpeakerTarget};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetAncestor, GetClassNameW, GetMessageW, PeekMessageW, PostThreadMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, WindowFromPhysicalPoint, GA_ROOT, HC_ACTION, HHOOK,
    MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
    WM_QUIT, WM_RBUTTONDOWN, WM_XBUTTONDOWN,
};

const SCAN_PERIOD: Duration = Duration::from_millis(250);
const MAX_TARGET_AGE: Duration = Duration::from_millis(750);

type Targets = Arc<RwLock<Option<Snapshot>>>;

#[derive(Clone, Copy)]
pub(crate) enum PopupEvent {
    Speaker(SpeakerTarget),
    Outside(HWND),
}

pub struct SpeakerClick {
    targets: Targets,
    active: Arc<AtomicBool>,
    intercept: Arc<AtomicBool>,
    popup: Arc<AtomicIsize>,
    thread_id: u32,
    hook_thread: Option<JoinHandle<()>>,
    _scan_stop: Sender<()>,
    events: Receiver<PopupEvent>,
}

impl SpeakerClick {
    pub fn new(ctx: egui::Context, enabled: bool) -> Result<Self, String> {
        let targets = Targets::default();
        let active = Arc::new(AtomicBool::new(true));
        let intercept = Arc::new(AtomicBool::new(enabled));
        let popup = Arc::new(AtomicIsize::new(0));
        let (click_tx, click_rx) = mpsc::sync_channel(16);
        let (event_tx, events) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (scan_stop, scan_stop_rx) = mpsc::channel();

        // Requesting a repaint can lock egui's context. Keep it off the hook thread.
        thread::Builder::new()
            .name("speaker-click-repaint".into())
            .spawn(move || {
                while let Ok(event) = click_rx.recv() {
                    if event_tx.send(event).is_ok() {
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                    } else {
                        break;
                    }
                }
            })
            .map_err(|error| error.to_string())?;

        let hook_state = HookState {
            targets: Arc::clone(&targets),
            active: Arc::clone(&active),
            intercept: Arc::clone(&intercept),
            popup: Arc::clone(&popup),
            clicks: click_tx,
            pressed: None,
        };
        let hook_thread = thread::Builder::new()
            .name("speaker-click-hook".into())
            .spawn(move || run_hook(hook_state, ready_tx))
            .map_err(|error| error.to_string())?;
        let thread_id = ready_rx.recv().map_err(|error| error.to_string())??;

        let interceptor = Self {
            targets: Arc::clone(&targets),
            active,
            intercept: Arc::clone(&intercept),
            popup,
            thread_id,
            hook_thread: Some(hook_thread),
            _scan_stop: scan_stop,
            events,
        };
        thread::Builder::new()
            .name("speaker-click-discovery".into())
            .spawn(move || scan_targets(targets, intercept, scan_stop_rx))
            .map_err(|error| error.to_string())?;

        Ok(interceptor)
    }

    pub fn try_event(&self) -> Option<PopupEvent> {
        self.events.try_recv().ok()
    }

    pub fn watch_popup(&self, hwnd: HWND) {
        self.popup.store(hwnd.0, Ordering::Release);
    }

    pub fn enable_interception(&self, enabled: bool) {
        self.intercept.store(enabled, Ordering::Release);
    }

    pub fn detected(&self) -> bool {
        self.hook_thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
            && self.targets.try_read().is_ok_and(|targets| {
                targets
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.is_fresh() && !snapshot.targets.is_empty())
            })
    }
}

impl Drop for SpeakerClick {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        if let Some(thread) = self.hook_thread.take() {
            let ready_to_join = thread.is_finished()
                || unsafe {
                    PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)).is_ok()
                };
            if ready_to_join {
                let _ = thread.join();
            }
        }
    }
}

struct Snapshot {
    targets: Vec<SpeakerTarget>,
    observed_at: Instant,
}

impl Snapshot {
    fn is_fresh(&self) -> bool {
        self.observed_at.elapsed() <= MAX_TARGET_AGE
    }

    fn target_at(&self, point: POINT) -> Option<SpeakerTarget> {
        if !self.is_fresh() {
            return None;
        }
        let mut matches = self.targets.iter().filter(|target| {
            let rect = target.rect;
            (rect.left..rect.right).contains(&point.x) && (rect.top..rect.bottom).contains(&point.y)
        });
        let target = *matches.next()?;
        matches.next().is_none().then_some(target)
    }
}

fn scan_targets(targets: Targets, intercept: Arc<AtomicBool>, stop: Receiver<()>) {
    let mut discovery = None;
    loop {
        let enabled = intercept.load(Ordering::Acquire);
        if enabled && discovery.is_none() {
            discovery = SpeakerDiscovery::new().ok();
        }
        if let Some(discovery) = discovery.as_ref().filter(|_| enabled) {
            let observed_at = Instant::now();
            let fresh_targets = discovery.scan();
            if let Ok(mut snapshot) = targets.write() {
                *snapshot = Some(Snapshot {
                    targets: fresh_targets,
                    observed_at,
                });
            }
        }
        if !matches!(
            stop.recv_timeout(SCAN_PERIOD),
            Err(RecvTimeoutError::Timeout)
        ) {
            return;
        }
    }
}

struct HookState {
    targets: Targets,
    active: Arc<AtomicBool>,
    intercept: Arc<AtomicBool>,
    popup: Arc<AtomicIsize>,
    clicks: SyncSender<PopupEvent>,
    pressed: Option<SpeakerTarget>,
}

impl HookState {
    fn target_at(&self, point: POINT) -> Option<SpeakerTarget> {
        if !self.intercept.load(Ordering::Acquire) {
            return None;
        }
        let target = self.targets.try_read().ok()?.as_ref()?.target_at(point)?;
        let root = unsafe { GetAncestor(WindowFromPhysicalPoint(point), GA_ROOT) };
        if root != target.taskbar {
            return None;
        }

        let mut class = [0; 32];
        let len = unsafe { GetClassNameW(root, &mut class) } as usize;
        let class = class.get(..len)?;
        ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"]
            .into_iter()
            .any(|expected| class.iter().copied().eq(expected.bytes().map(u16::from)))
            .then_some(target)
    }

    fn handle_button(&mut self, message: u32, point: POINT) -> bool {
        if !self.active.load(Ordering::Acquire) {
            return false;
        }

        if message == WM_LBUTTONUP {
            if let Some(pressed) = self.pressed.take() {
                if let Some(target) = self.target_at(point).filter(|target| *target == pressed) {
                    let _ = self.clicks.try_send(PopupEvent::Speaker(target));
                }
                return true;
            }
            return false;
        }

        if message == WM_LBUTTONDOWN {
            self.pressed = self.target_at(point);
            if self.pressed.is_some() {
                return true;
            }
        }
        let popup = HWND(self.popup.load(Ordering::Acquire));
        if popup.0 != 0 && unsafe { GetAncestor(WindowFromPhysicalPoint(point), GA_ROOT) } != popup
        {
            // Report the click without consuming it. The shell or other app still receives it.
            let _ = self.clicks.try_send(PopupEvent::Outside(popup));
        }
        false
    }
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

struct InstalledHook(HHOOK);

impl Drop for InstalledHook {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

fn run_hook(state: HookState, ready: Sender<Result<u32, String>>) {
    let active = Arc::clone(&state.active);
    HOOK_STATE.with(|slot| slot.replace(Some(state)));
    let _installed = match install_hook() {
        Ok(hook) => hook,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    if ready.send(Ok(unsafe { GetCurrentThreadId() })).is_err() {
        return;
    }

    // GetMessage dispatches the low-level hook callbacks sent to this thread.
    // This thread owns no windows.
    let mut message = MSG::default();
    while active.load(Ordering::Acquire)
        && unsafe { GetMessageW(&mut message, HWND::default(), 0, 0) }.0 > 0
    {}
}

fn install_hook() -> Result<InstalledHook, String> {
    unsafe {
        // Match the physical coordinates supplied by MSLLHOOKSTRUCT.
        if SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).0 == 0 {
            return Err(windows::core::Error::from_win32().to_string());
        }
        let module = GetModuleHandleW(None).map_err(|error| error.to_string())?;
        let mut message = MSG::default();
        // Create the thread message queue before another thread can post WM_QUIT.
        let _ = PeekMessageW(&mut message, HWND::default(), 0, 0, PM_NOREMOVE);
        SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), HINSTANCE(module.0), 0)
            .map(InstalledHook)
            .map_err(|error| error.to_string())
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let message = wparam.0 as u32;
    if code == HC_ACTION as i32
        && matches!(
            message,
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        )
        && lparam.0 != 0
    {
        let point = (*(lparam.0 as *const MSLLHOOKSTRUCT)).pt;
        let handled = HOOK_STATE
            .try_with(|slot| {
                slot.try_borrow_mut().is_ok_and(|mut state| {
                    state
                        .as_mut()
                        .is_some_and(|state| state.handle_button(message, point))
                })
            })
            .unwrap_or(false);
        if handled {
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::RECT;

    fn target(taskbar: isize) -> SpeakerTarget {
        SpeakerTarget {
            taskbar: HWND(taskbar),
            rect: RECT {
                left: -40,
                top: -30,
                right: -24,
                bottom: -14,
            },
        }
    }

    #[test]
    fn only_points_inside_the_glyph_match() {
        let snapshot = Snapshot {
            targets: vec![target(1)],
            observed_at: Instant::now(),
        };
        assert_eq!(
            snapshot.target_at(POINT { x: -40, y: -30 }),
            Some(target(1))
        );
        assert_eq!(snapshot.target_at(POINT { x: -41, y: -26 }), None);
        assert_eq!(snapshot.target_at(POINT { x: -24, y: -26 }), None);
        assert_eq!(snapshot.target_at(POINT { x: -28, y: -14 }), None);
    }

    #[test]
    fn stale_or_overlapping_targets_do_not_match() {
        let point = POINT { x: -30, y: -20 };
        let stale = Snapshot {
            targets: vec![target(1)],
            observed_at: Instant::now() - MAX_TARGET_AGE - Duration::from_millis(1),
        };
        assert_eq!(stale.target_at(point), None);

        let overlap = Snapshot {
            targets: vec![target(1), target(2)],
            observed_at: Instant::now(),
        };
        assert_eq!(overlap.target_at(point), None);
    }
}
