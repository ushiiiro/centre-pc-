//! Read-only discovery of the Windows taskbar's system volume button.

use windows::core::{w, Error, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{
    AutomationElementMode_None, CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest,
    IUIAutomationElement, TreeScope_Descendants, UIA_AutomationIdPropertyId,
    UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId, UIA_ClassNamePropertyId,
    UIA_ControlTypePropertyId, UIA_IsOffscreenPropertyId, UIA_NamePropertyId,
};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetAncestor, IsWindowVisible, WindowFromPhysicalPoint, GA_ROOT,
};

use crate::audio_mixer::{endpoint_name, ComApartment};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpeakerTarget {
    pub taskbar: HWND,
    /// Bounding rectangle of the individual volume button in physical screen pixels.
    pub rect: RECT,
}

/// Keep this on a dedicated MTA thread. UI Automation can send messages to Explorer.
pub(crate) struct SpeakerDiscovery {
    uia: IUIAutomation2,
    cache: IUIAutomationCacheRequest,
    devices: Option<IMMDeviceEnumerator>,
    _apartment: ComApartment,
    _dpi: PhysicalCoordinates,
}

impl SpeakerDiscovery {
    pub(crate) fn new() -> Result<Self> {
        let dpi = PhysicalCoordinates::enter()?;
        let apartment = ComApartment::enter()?;
        unsafe {
            let uia: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            uia.SetConnectionTimeout(500)?;
            uia.SetTransactionTimeout(500)?;
            let cache = uia.CreateCacheRequest()?;
            cache.SetAutomationElementMode(AutomationElementMode_None)?;
            for property in [
                UIA_AutomationIdPropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_ClassNamePropertyId,
                UIA_ControlTypePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_NamePropertyId,
            ] {
                cache.AddProperty(property)?;
            }
            Ok(Self {
                uia,
                cache,
                devices: CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok(),
                _apartment: apartment,
                _dpi: dpi,
            })
        }
    }

    pub(crate) fn scan(&self) -> Vec<SpeakerTarget> {
        let output = self.devices.as_ref().and_then(|devices| {
            let device = unsafe { devices.GetDefaultAudioEndpoint(eRender, eConsole) }.ok()?;
            endpoint_name(&device)
        });
        taskbars()
            .into_iter()
            .filter_map(|taskbar| self.scan_taskbar(taskbar, output.as_deref()))
            .collect()
    }

    fn scan_taskbar(&self, taskbar: HWND, output: Option<&str>) -> Option<SpeakerTarget> {
        unsafe {
            if !IsWindowVisible(taskbar).as_bool() {
                return None;
            }
            let root = self.uia.ElementFromHandle(taskbar).ok()?;
            let taskbar_rect = root.CurrentBoundingRectangle().ok()?;
            let condition = self.uia.ControlViewCondition().ok()?;
            let nodes = root
                .FindAllBuildCache(TreeScope_Descendants, &condition, &self.cache)
                .ok()?;
            let mut matching = (0..nodes.Length().ok()?)
                .filter_map(|index| nodes.GetElement(index).ok())
                .filter_map(|node| speaker_button_rect(&node, taskbar_rect, output));
            let rect = matching.next()?;
            if matching.next().is_some() {
                return None;
            }
            // A hidden auto-hide taskbar can still report geometry via accessibility.
            let center = POINT {
                x: rect.left + (rect.right - rect.left) / 2,
                y: rect.top + (rect.bottom - rect.top) / 2,
            };
            (GetAncestor(WindowFromPhysicalPoint(center), GA_ROOT) == taskbar)
                .then_some(SpeakerTarget { taskbar, rect })
        }
    }
}

struct PhysicalCoordinates(DPI_AWARENESS_CONTEXT);

impl PhysicalCoordinates {
    fn enter() -> Result<Self> {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.0 == 0 {
            return Err(Error::from_win32());
        }
        Ok(Self(previous))
    }
}

impl Drop for PhysicalCoordinates {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

fn taskbars() -> Vec<HWND> {
    let mut result = Vec::new();
    unsafe {
        let main = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null());
        if main.0 != 0 {
            result.push(main);
        }
        let mut previous = HWND(0);
        loop {
            let next = FindWindowExW(
                HWND(0),
                previous,
                w!("Shell_SecondaryTrayWnd"),
                PCWSTR::null(),
            );
            if next.0 == 0 {
                break;
            }
            result.push(next);
            previous = next;
        }
    }
    result
}

fn speaker_button_rect(
    node: &IUIAutomationElement,
    taskbar: RECT,
    output: Option<&str>,
) -> Option<RECT> {
    unsafe {
        if node.CachedControlType().ok()? != UIA_ButtonControlTypeId
            || node.CachedIsOffscreen().ok()?.as_bool()
            || "SystemTrayIcon" != node.CachedAutomationId().ok()?
        {
            return None;
        }
        // The grouped Quick Settings button has a different automation ID. The
        // two edge variants can be used for separately exposed system controls.
        let class = node.CachedClassName().ok()?.to_string();
        if !matches!(
            class.as_str(),
            "SystemTray.OmniButtonRight" | "SystemTray.OmniButtonLeft" | "SystemTray.OmniButton"
        ) || !is_volume_name(&node.CachedName().ok()?.to_string(), output)
        {
            return None;
        }
        let rect = node.CachedBoundingRectangle().ok()?;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let inside_taskbar = rect.left >= taskbar.left
            && rect.right <= taskbar.right
            && rect.top >= taskbar.top
            && rect.bottom <= taskbar.bottom;
        // The separately exposed button is one glyph wide, even at high DPI.
        (inside_taskbar && width > 0 && height > 0 && width <= height * 3 / 4).then_some(rect)
    }
}

fn is_volume_name(name: &str, output: Option<&str>) -> bool {
    // Explorer includes the selected endpoint before the volume or mute status.
    // Matching that endpoint lets us identify the button in other display languages.
    if let Some(output) = output {
        if let Some((prefix, suffix)) = name.split_once(output) {
            let separated = prefix.is_empty() || prefix.ends_with(char::is_whitespace);
            if separated && suffix.trim_start().starts_with([':', '：']) {
                return true;
            }
        }
    }
    // The title is shared by French and English. It remains usable with no
    // available audio endpoint, when Explorer can only report a status.
    name.strip_prefix("Volume").is_some_and(|suffix| {
        suffix.is_empty() || suffix.starts_with(':') || suffix.starts_with(char::is_whitespace)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an interactive Windows taskbar"]
    fn probes_taskbar_volume_geometry() {
        let discovery = SpeakerDiscovery::new().unwrap();
        eprintln!("Volume targets: {:?}", discovery.scan());
        for taskbar in taskbars() {
            unsafe {
                let root = discovery.uia.ElementFromHandle(taskbar).unwrap();
                let bounds = root.CurrentBoundingRectangle().unwrap();
                let condition = discovery.uia.RawViewCondition().unwrap();
                let nodes = root
                    .FindAllBuildCache(TreeScope_Descendants, &condition, &discovery.cache)
                    .unwrap();
                for index in 0..nodes.Length().unwrap() {
                    let node = nodes.GetElement(index).unwrap();
                    let class = node.CachedClassName().unwrap_or_default().to_string();
                    let id = node.CachedAutomationId().unwrap_or_default().to_string();
                    let name = node.CachedName().unwrap_or_default().to_string();
                    let rect = node.CachedBoundingRectangle().unwrap_or_default();
                    if class.contains("Omni") || id == "SystemTrayIcon" || name.contains("Volume") {
                        eprintln!("{bounds:?} {id} {class} {name:?} {rect:?}");
                    }
                }
            }
        }
    }
}
