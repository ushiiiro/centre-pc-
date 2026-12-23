//! Réglages matériels DDC/CI de Windows, par moniteur physique.
//!
//! Les appels DXVA2 peuvent bloquer. Effectuer l’énumération et les réglages
//! dans le même thread de travail, hors de la boucle de rendu.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::ptr;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;

type Handle = *mut c_void;

#[derive(Default)]
#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct MonitorInfoEx {
    size: u32,
    monitor: Rect,
    work_area: Rect,
    flags: u32,
    device: [u16; 32],
}

#[repr(C)]
struct RawDisplayDevice {
    size: u32,
    device_name: [u16; 32],
    description: [u16; 128],
    state_flags: u32,
    device_id: [u16; 128],
    device_key: [u16; 128],
}

const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
const DISPLAY_DEVICE_ACTIVE: u32 = 1;

#[repr(C, packed(1))]
struct RawPhysicalMonitor {
    handle: Handle,
    description: [u16; 128],
}

impl RawPhysicalMonitor {
    fn empty() -> Self {
        Self {
            handle: ptr::null_mut(),
            description: [0; 128],
        }
    }

    fn has_handle(&self) -> bool {
        let handle = self.handle;
        !handle.is_null() && handle as isize != -1
    }
}

impl Drop for RawPhysicalMonitor {
    fn drop(&mut self) {
        if self.has_handle() {
            // Each handle returned by DXVA2 is owned by exactly one record.
            unsafe { DestroyPhysicalMonitor(self.handle) };
        }
    }
}

type MonitorEnumerator = unsafe extern "system" fn(Handle, Handle, *mut Rect, isize) -> i32;
type ReadLevel = unsafe extern "system" fn(Handle, *mut u32, *mut u32, *mut u32) -> i32;
type WriteLevel = unsafe extern "system" fn(Handle, u32) -> i32;

#[link(name = "User32")]
extern "system" {
    fn EnumDisplayMonitors(
        hdc: Handle,
        clip: *const Rect,
        callback: Option<MonitorEnumerator>,
        data: isize,
    ) -> i32;
    fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfoEx) -> i32;
    fn EnumDisplayDevicesW(
        device: *const u16,
        index: u32,
        result: *mut RawDisplayDevice,
        flags: u32,
    ) -> i32;
}

#[link(name = "Dxva2")]
extern "system" {
    fn GetNumberOfPhysicalMonitorsFromHMONITOR(monitor: Handle, count: *mut u32) -> i32;
    fn GetPhysicalMonitorsFromHMONITOR(
        monitor: Handle,
        count: u32,
        monitors: *mut RawPhysicalMonitor,
    ) -> i32;
    fn DestroyPhysicalMonitor(monitor: Handle) -> i32;
    fn GetMonitorBrightness(monitor: Handle, min: *mut u32, cur: *mut u32, max: *mut u32) -> i32;
    fn SetMonitorBrightness(monitor: Handle, value: u32) -> i32;
    fn GetMonitorContrast(monitor: Handle, min: *mut u32, cur: *mut u32, max: *mut u32) -> i32;
    fn SetMonitorContrast(monitor: Handle, value: u32) -> i32;
    fn GetVCPFeatureAndVCPFeatureReply(
        monitor: Handle,
        code: u8,
        code_type: *mut i32,
        current: *mut u32,
        max: *mut u32,
    ) -> i32;
    fn SetVCPFeature(monitor: Handle, code: u8, value: u32) -> i32;
    fn GetCapabilitiesStringLength(monitor: Handle, length: *mut u32) -> i32;
    fn CapabilitiesRequestAndCapabilitiesReply(monitor: Handle, data: *mut u8, length: u32) -> i32;
}

const INPUT_SOURCE_VCP: u8 = 0x60;
const STANDARD_DIGITAL_INPUTS: [InputSource; 4] = [
    InputSource(0x0f),
    InputSource(0x10),
    InputSource(0x11),
    InputSource(0x12),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputSource(u8);

impl InputSource {
    pub(crate) fn is_hdmi_or_displayport(self) -> bool {
        STANDARD_DIGITAL_INPUTS.contains(&self)
    }

    pub fn label(self) -> String {
        match self.0 {
            0x01 => "VGA 1",
            0x02 => "VGA 2",
            0x03 => "DVI 1",
            0x04 => "DVI 2",
            0x0f => "DisplayPort 1",
            0x10 => "DisplayPort 2",
            0x11 => "HDMI 1",
            0x12 => "HDMI 2",
            code => return format!("Entrée 0x{code:02X}"),
        }
        .into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputSources {
    pub current: Option<InputSource>,
    pub choices: Vec<InputSource>,
    pub reported: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorLevel {
    min: u32,
    current: u32,
    max: u32,
}

impl MonitorLevel {
    fn new(min: u32, current: u32, max: u32) -> io::Result<Self> {
        if min >= max || !(min..=max).contains(&current) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Plage de réglage incohérente renvoyée par le moniteur",
            ));
        }
        Ok(Self { min, current, max })
    }

    pub fn percent(self) -> u8 {
        let span = u64::from(self.max - self.min);
        let offset = u64::from(self.current - self.min);
        ((offset * 100 + span / 2) / span) as u8
    }

    fn raw_for_percent(self, percent: u8) -> io::Result<u32> {
        if percent > 100 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Le réglage doit être compris entre 0 et 100 %",
            ));
        }
        let span = u64::from(self.max - self.min);
        Ok(self.min + ((span * u64::from(percent) + 50) / 100) as u32)
    }
}

pub struct PhysicalMonitor {
    raw: RawPhysicalMonitor,
    display_device: String,
    description: String,
    stable_id: Option<String>,
}

impl PhysicalMonitor {
    /// Nom GDI de la session, à associer à l’identité persistante de l’écran.
    pub fn display_device(&self) -> &str {
        &self.display_device
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    /// Chemin de l’interface moniteur Windows, indépendant du nom GDI courant.
    /// Windows peut créer une nouvelle instance après un changement de connexion.
    pub fn stable_id(&self) -> Option<&str> {
        self.stable_id.as_deref()
    }

    pub fn brightness(&self) -> io::Result<MonitorLevel> {
        self.read_level(GetMonitorBrightness)
    }

    pub fn contrast(&self) -> io::Result<MonitorLevel> {
        self.read_level(GetMonitorContrast)
    }

    pub fn set_brightness(&self, percent: u8) -> io::Result<()> {
        self.write_level(percent, GetMonitorBrightness, SetMonitorBrightness)
    }

    pub fn set_contrast(&self, percent: u8) -> io::Result<()> {
        self.write_level(percent, GetMonitorContrast, SetMonitorContrast)
    }

    pub fn input_source(&self) -> io::Result<InputSource> {
        let mut current = 0;
        // The current value is the only requested output of the non-continuous VCP feature.
        check(unsafe {
            GetVCPFeatureAndVCPFeatureReply(
                self.raw.handle,
                INPUT_SOURCE_VCP,
                ptr::null_mut(),
                &mut current,
                ptr::null_mut(),
            )
        })?;
        u8::try_from(current).map(InputSource).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Code d’entrée DDC/CI non standard",
            )
        })
    }

    pub fn input_sources(&self) -> io::Result<InputSources> {
        let capabilities = self.capabilities();
        let active = self.input_source();
        let mut choices = capabilities
            .as_deref()
            .map(parse_input_sources)
            .unwrap_or_default();
        let reported = !choices.is_empty();
        if !reported {
            let current = active?;
            if STANDARD_DIGITAL_INPUTS.contains(&current) {
                choices.extend(STANDARD_DIGITAL_INPUTS);
            }
            return Ok(InputSources {
                current: Some(current),
                choices,
                reported,
            });
        }
        Ok(InputSources {
            current: active.ok(),
            choices,
            reported,
        })
    }

    pub fn set_input_source(&self, source: InputSource) -> io::Result<()> {
        // A successful switch can disconnect DDC/CI on the outgoing input immediately.
        check(unsafe { SetVCPFeature(self.raw.handle, INPUT_SOURCE_VCP, u32::from(source.0)) })
    }

    fn capabilities(&self) -> io::Result<String> {
        let mut length = 0;
        check(unsafe { GetCapabilitiesStringLength(self.raw.handle, &mut length) })?;
        if !(1..=16_384).contains(&length) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Liste des capacités DDC/CI invalide",
            ));
        }
        let mut data = vec![0_u8; length as usize];
        check(unsafe {
            CapabilitiesRequestAndCapabilitiesReply(self.raw.handle, data.as_mut_ptr(), length)
        })?;
        let end = data
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(data.len());
        Ok(String::from_utf8_lossy(&data[..end]).into_owned())
    }

    fn read_level(&self, read: ReadLevel) -> io::Result<MonitorLevel> {
        let mut min = 0;
        let mut current = 0;
        let mut max = 0;
        // The physical handle stays alive for the call and DXVA2 writes three DWORDs.
        check(unsafe { read(self.raw.handle, &mut min, &mut current, &mut max) })?;
        MonitorLevel::new(min, current, max)
    }

    fn write_level(&self, percent: u8, read: ReadLevel, write: WriteLevel) -> io::Result<()> {
        let range = self.read_level(read)?;
        let value = range.raw_for_percent(percent)?;
        if value == range.current {
            return Ok(());
        }
        // The computed value is within the range reported for this handle.
        check(unsafe { write(self.raw.handle, value) })
    }
}

fn capability_token<'a>(text: &mut &'a str) -> Option<&'a str> {
    *text = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let first = *text.as_bytes().first()?;
    let end = if matches!(first, b'(' | b')') {
        1
    } else {
        text.find(|c: char| c == '(' || c == ')' || c.is_ascii_whitespace())
            .unwrap_or(text.len())
    };
    let (token, rest) = text.split_at(end);
    *text = rest;
    Some(token)
}

fn parse_input_sources(mut text: &str) -> Vec<InputSource> {
    let mut depth = 0_usize;
    while let Some(token) = capability_token(&mut text) {
        match token {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            token if depth <= 1 && token.eq_ignore_ascii_case("vcp") => {
                if capability_token(&mut text) == Some("(") {
                    return parse_vcp_inputs(text);
                }
                break;
            }
            _ => {}
        }
    }
    Vec::new()
}

fn parse_vcp_inputs(mut text: &str) -> Vec<InputSource> {
    while let Some(feature) = capability_token(&mut text) {
        if feature == ")" {
            break;
        }
        if !text.trim_start().starts_with('(') {
            continue;
        }
        capability_token(&mut text);
        let is_input = feature == "60";
        let mut choices = Vec::new();
        let mut depth = 1_usize;
        while let Some(token) = capability_token(&mut text) {
            match token {
                "(" => depth += 1,
                ")" => {
                    depth -= 1;
                    if depth == 0 {
                        if is_input {
                            return choices;
                        }
                        break;
                    }
                }
                token if is_input && depth == 1 => {
                    if let Ok(code) = u8::from_str_radix(token, 16) {
                        let source = InputSource(code);
                        if code != 0 && !choices.contains(&source) {
                            choices.push(source);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Vec::new()
}

#[derive(Debug)]
pub struct UnavailableDisplay {
    pub display_device: String,
    pub error: io::Error,
    description: String,
    stable_id: Option<String>,
}

impl UnavailableDisplay {
    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn stable_id(&self) -> Option<&str> {
        self.stable_id.as_deref()
    }
}

pub struct MonitorScan {
    pub monitors: Vec<PhysicalMonitor>,
    pub unavailable: Vec<UnavailableDisplay>,
}

pub fn connected_monitors() -> io::Result<MonitorScan> {
    let displays = windows_displays()?;
    let models = friendly_monitor_names();
    let stable_ids = displays
        .iter()
        .map(|display| display.stable_id(&displays).map(str::to_owned))
        .collect::<Vec<_>>();
    let mut scan = MonitorScan {
        monitors: Vec::new(),
        unavailable: Vec::new(),
    };
    for (index, (display, stable_id)) in displays.into_iter().zip(stable_ids).enumerate() {
        let display_device = match display.name {
            Ok(device) => device,
            Err(error) => {
                let name = format!("Écran {}", index + 1);
                scan.unavailable.push(UnavailableDisplay {
                    display_device: name.clone(),
                    error,
                    description: name,
                    stable_id: None,
                });
                continue;
            }
        };
        let description = match display.targets.as_slice() {
            [target] if !target.description.is_empty() => target.description.clone(),
            _ => display_device.clone(),
        };
        let handles = physical_handles(display.handle);
        // A monitor can be disconnected while the physical handles are being opened.
        let stable_id = stable_id.filter(|id| {
            display_name(display.handle)
                .is_ok_and(|name| name.eq_ignore_ascii_case(&display_device))
                && sole_active_target_id(&display_targets(&display_device)) == Some(id.as_str())
        });
        match handles {
            Ok(handles) => {
                let exclusive_id = stable_id.filter(|_| handles.len() == 1);
                let model = exclusive_id
                    .as_ref()
                    .and_then(|id| models.get(id))
                    .map(String::as_str);
                for raw in handles {
                    let raw_description = raw.description;
                    let label = wide_label(&raw_description);
                    scan.monitors.push(PhysicalMonitor {
                        raw,
                        display_device: display_device.clone(),
                        description: monitor_description(&label, &description, model).to_owned(),
                        stable_id: exclusive_id.clone(),
                    });
                }
            }
            Err(error) => {
                let model = stable_id
                    .as_ref()
                    .and_then(|id| models.get(id))
                    .map(String::as_str);
                scan.unavailable.push(UnavailableDisplay {
                    display_device,
                    error,
                    description: monitor_description(&description, &description, model).to_owned(),
                    stable_id,
                });
            }
        }
    }
    Ok(scan)
}

fn monitor_description<'a>(
    physical: &'a str,
    windows_name: &'a str,
    model: Option<&'a str>,
) -> &'a str {
    fn is_model(name: &str) -> bool {
        !name.is_empty()
            && ![
                "Generic PnP Monitor",
                "Generic Non-PnP Monitor",
                "Generic Monitor",
                "Moniteur Plug-and-Play générique",
                "Moniteur générique",
            ]
            .iter()
            .any(|label| name.eq_ignore_ascii_case(label))
    }
    let physical = physical.trim();
    if is_model(physical) {
        physical
    } else {
        model
            .map(str::trim)
            .filter(|name| is_model(name))
            .unwrap_or(windows_name)
    }
}

fn friendly_monitor_names() -> BTreeMap<String, String> {
    // The topology may change between sizing and filling the buffers.
    for _ in 0..3 {
        let flags = QDC_ONLY_ACTIVE_PATHS;
        let (mut path_count, mut mode_count) = (0, 0);
        if unsafe { GetDisplayConfigBufferSizes(flags, &mut path_count, &mut mode_count) }.is_err()
            || path_count == 0
        {
            break;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let result = unsafe {
            QueryDisplayConfig(
                flags,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        match result {
            Ok(()) => {
                paths.truncate(path_count as usize);
                return paths
                    .into_iter()
                    .filter_map(|path| {
                        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                                size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                                adapterId: path.targetInfo.adapterId,
                                id: path.targetInfo.id,
                            },
                            ..Default::default()
                        };
                        // The header is the first field of the full Win32 request packet.
                        if unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } != 0 {
                            return None;
                        }
                        let id = monitor_interface_id(&target.monitorDevicePath)?;
                        let name = wide_label(&target.monitorFriendlyDeviceName);
                        (!name.trim().is_empty()).then_some((id, name))
                    })
                    .collect();
            }
            Err(error) if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => continue,
            Err(_) => break,
        }
    }
    BTreeMap::new()
}

/// Identifie une cible GDI non ambiguë, sans ouvrir de poignée DXVA2.
pub fn stable_display_id(display_device: &str) -> Option<String> {
    let displays = windows_displays().ok()?;
    displays
        .iter()
        .find(|display| display.has_name(display_device))?
        .stable_id(&displays)
        .map(str::to_owned)
}

struct WindowsDisplay {
    handle: Handle,
    name: io::Result<String>,
    targets: Vec<DisplayTarget>,
}

impl WindowsDisplay {
    fn has_name(&self, name: &str) -> bool {
        self.name
            .as_ref()
            .is_ok_and(|device| device.eq_ignore_ascii_case(name))
    }

    fn stable_id<'a>(&'a self, displays: &[Self]) -> Option<&'a str> {
        let id = sole_active_target_id(&self.targets)?;
        let name = self.name.as_deref().ok()?;
        let matches = displays
            .iter()
            .filter(|display| {
                display.has_name(name)
                    || display
                        .targets
                        .iter()
                        .any(|target| target.stable_id.as_deref() == Some(id))
            })
            .take(2)
            .count();
        (matches == 1).then_some(id)
    }
}

struct DisplayTarget {
    description: String,
    stable_id: Option<String>,
    active: bool,
}

fn sole_active_target_id(targets: &[DisplayTarget]) -> Option<&str> {
    match targets {
        [target] if target.active => target.stable_id.as_deref(),
        _ => None,
    }
}

fn windows_displays() -> io::Result<Vec<WindowsDisplay>> {
    let mut handles: Vec<Handle> = Vec::new();
    // EnumDisplayMonitors calls back synchronously, with sole access to this vector.
    check(unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect_display),
            &mut handles as *mut Vec<Handle> as isize,
        )
    })?;

    Ok(handles
        .into_iter()
        .map(|handle| {
            let name = display_name(handle);
            let targets = name.as_deref().map(display_targets).unwrap_or_default();
            WindowsDisplay {
                handle,
                name,
                targets,
            }
        })
        .collect())
}

fn display_targets(name: &str) -> Vec<DisplayTarget> {
    let device: Vec<_> = name.encode_utf16().chain([0]).collect();
    (0..)
        .map_while(|index| {
            let mut raw = RawDisplayDevice {
                size: size_of::<RawDisplayDevice>() as u32,
                device_name: [0; 32],
                description: [0; 128],
                state_flags: 0,
                device_id: [0; 128],
                device_key: [0; 128],
            };
            // The input is NUL-terminated and the output starts with its Win32 size.
            let found = unsafe {
                EnumDisplayDevicesW(
                    device.as_ptr(),
                    index,
                    &mut raw,
                    EDD_GET_DEVICE_INTERFACE_NAME,
                )
            };
            (found != 0).then(|| DisplayTarget {
                description: wide_label(&raw.description),
                stable_id: monitor_interface_id(&raw.device_id),
                active: raw.state_flags & DISPLAY_DEVICE_ACTIVE != 0,
            })
        })
        .collect()
}

fn monitor_interface_id(value: &[u16]) -> Option<String> {
    let end = value.iter().position(|character| *character == 0)?;
    let id = String::from_utf16(&value[..end]).ok()?;
    // With EDD_GET_DEVICE_INTERFACE_NAME, DeviceID must be a device interface path.
    (id.starts_with(r"\\?\") && id.len() > 4).then(|| id.to_ascii_lowercase())
}

unsafe extern "system" fn collect_display(
    monitor: Handle,
    _hdc: Handle,
    _rect: *mut Rect,
    data: isize,
) -> i32 {
    // The pointer is provided by windows_displays and is valid for this callback.
    unsafe { &mut *(data as *mut Vec<Handle>) }.push(monitor);
    1
}

fn display_name(display: Handle) -> io::Result<String> {
    let mut info = MonitorInfoEx {
        size: size_of::<MonitorInfoEx>() as u32,
        monitor: Rect::default(),
        work_area: Rect::default(),
        flags: 0,
        device: [0; 32],
    };
    // The size field selects the MONITORINFOEXW form of GetMonitorInfoW.
    check(unsafe { GetMonitorInfoW(display, &mut info) })?;
    Ok(wide_label(&info.device))
}

fn physical_handles(display: Handle) -> io::Result<Vec<RawPhysicalMonitor>> {
    let mut count = 0;
    check(unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(display, &mut count) })?;
    if count == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Aucun moniteur physique accessible sur cet écran Windows",
        ));
    }

    let mut monitors = Vec::new();
    monitors.resize_with(count as usize, RawPhysicalMonitor::empty);
    // The initialized buffer owns populated handles even if enumeration fails.
    check(unsafe { GetPhysicalMonitorsFromHMONITOR(display, count, monitors.as_mut_ptr()) })?;
    if monitors.iter().any(|monitor| !monitor.has_handle()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Windows a renvoyé un descripteur de moniteur invalide",
        ));
    }
    Ok(monitors)
}

fn wide_label(value: &[u16]) -> String {
    let end = value
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(value.len());
    String::from_utf16_lossy(&value[..end])
}

fn check(result: i32) -> io::Result<()> {
    if result != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(0) {
        Err(io::Error::other("Échec du réglage d’écran dans Windows"))
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_generic_descriptions_using_the_model_from_windows() {
        assert_eq!(
            monitor_description(
                "Generic PnP Monitor",
                "Generic PnP Monitor",
                Some("XG27UCDMG")
            ),
            "XG27UCDMG"
        );
        assert_eq!(
            monitor_description(
                "Alienware AW2725QF (DP UHD)",
                "Alienware AW2725QF",
                Some("AW2725QF")
            ),
            "Alienware AW2725QF (DP UHD)"
        );
        assert_eq!(
            monitor_description("", "Generic PnP Monitor", Some("  ")),
            "Generic PnP Monitor"
        );
    }

    #[test]
    fn reads_source_options_only_from_the_input_feature() {
        assert_eq!(
            parse_input_sources("(model(Test) vcp(10 14(60(11)) 60 (0F 11 12 11) 62(10)))"),
            vec![InputSource(0x0f), InputSource(0x11), InputSource(0x12)]
        );
        assert!(parse_input_sources("(vcp(60 62(11 12)))").is_empty());
        assert!(parse_input_sources("(vcp(60(0f 11").is_empty());
    }

    #[test]
    fn labels_digital_input_codes() {
        assert_eq!(InputSource(0x0f).label(), "DisplayPort 1");
        assert_eq!(InputSource(0x11).label(), "HDMI 1");
        assert_eq!(InputSource(0x12).label(), "HDMI 2");
        assert_eq!(InputSource(0x95).label(), "Entrée 0x95");
    }

    #[test]
    #[ignore = "Lit les entrées DDC/CI des moniteurs physiques sans les modifier"]
    fn probes_input_sources() {
        let scan = connected_monitors().unwrap();
        for monitor in &scan.monitors {
            println!(
                "{} ({}) · identifié {} · {:?}",
                monitor.description(),
                monitor.display_device(),
                monitor.stable_id().is_some(),
                monitor.input_sources().map(|inputs| (
                    inputs.current.map(InputSource::label),
                    inputs
                        .choices
                        .into_iter()
                        .map(InputSource::label)
                        .collect::<Vec<_>>(),
                    inputs.reported,
                ))
            );
        }
        assert!(!scan.monitors.is_empty());
    }

    fn windows_display(name: &str, targets: &[(Option<&str>, bool)]) -> WindowsDisplay {
        WindowsDisplay {
            handle: ptr::null_mut(),
            name: Ok(name.to_owned()),
            targets: targets
                .iter()
                .map(|(id, active)| DisplayTarget {
                    description: String::new(),
                    stable_id: id.map(str::to_owned),
                    active: *active,
                })
                .collect(),
        }
    }

    #[test]
    fn converts_between_percentages_and_monitor_units() {
        let level = MonitorLevel::new(20, 120, 220).unwrap();
        assert_eq!(level.percent(), 50);
        assert_eq!(level.raw_for_percent(0).unwrap(), 20);
        assert_eq!(level.raw_for_percent(37).unwrap(), 94);
        assert_eq!(level.raw_for_percent(100).unwrap(), 220);
    }

    #[test]
    fn rounds_to_the_nearest_unit_without_overflowing() {
        let level = MonitorLevel::new(0, u32::MAX - 1, u32::MAX).unwrap();
        assert_eq!(level.percent(), 100);
        assert_eq!(level.raw_for_percent(50).unwrap(), 2_147_483_648);
        assert_eq!(MonitorLevel::new(10, 11, 13).unwrap().percent(), 33);
    }

    #[test]
    fn rejects_invalid_driver_ranges_and_user_input() {
        assert!(MonitorLevel::new(5, 5, 5).is_err());
        assert!(MonitorLevel::new(9, 6, 8).is_err());
        assert!(MonitorLevel::new(0, 110, 100).is_err());
        assert!(MonitorLevel::new(0, 100, 100)
            .unwrap()
            .raw_for_percent(101)
            .is_err());
    }

    #[test]
    fn uses_the_win32_physical_monitor_layout() {
        assert_eq!(std::mem::align_of::<RawPhysicalMonitor>(), 1);
        assert_eq!(
            std::mem::size_of::<RawPhysicalMonitor>(),
            std::mem::size_of::<Handle>() + 128 * std::mem::size_of::<u16>()
        );
    }

    #[test]
    fn normalizes_monitor_interface_paths_without_using_the_hardware_model() {
        let path: Vec<u16> =
            r"\\?\DISPLAY#DEL1234#5&A&0&UID7#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
                .encode_utf16()
                .chain([0])
                .collect();
        assert_eq!(
            monitor_interface_id(&path).as_deref(),
            Some(r"\\?\display#del1234#5&a&0&uid7#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}")
        );
        let model: Vec<u16> = r"MONITOR\DEL1234".encode_utf16().chain([0]).collect();
        assert_eq!(monitor_interface_id(&model), None);
        assert_eq!(monitor_interface_id(&path[..path.len() - 1]), None);
    }

    #[test]
    fn keeps_only_the_identity_of_a_single_known_active_target() {
        let displays = [
            windows_display(r"\\.\DISPLAY1", &[(Some("monitor-a"), true)]),
            windows_display(r"\\.\DISPLAY2", &[(Some("monitor-b"), false)]),
            windows_display(r"\\.\DISPLAY3", &[(Some("monitor-c"), true), (None, false)]),
            windows_display(r"\\.\DISPLAY4", &[(None, true)]),
        ];
        assert_eq!(displays[0].stable_id(&displays), Some("monitor-a"));
        assert_eq!(displays[1].stable_id(&displays), None);
        assert_eq!(displays[2].stable_id(&displays), None);
        assert_eq!(displays[3].stable_id(&displays), None);
    }

    #[test]
    fn rejects_the_same_interface_on_multiple_gdi_sources() {
        let displays = [
            windows_display(r"\\.\DISPLAY1", &[(Some("monitor-a"), true)]),
            windows_display(
                r"\\.\DISPLAY2",
                &[(Some("monitor-b"), true), (Some("monitor-a"), true)],
            ),
            windows_display(r"\\.\DISPLAY3", &[(Some("monitor-c"), true)]),
        ];
        assert_eq!(displays[0].stable_id(&displays), None);
        assert_eq!(displays[1].stable_id(&displays), None);
        assert_eq!(displays[2].stable_id(&displays), Some("monitor-c"));
    }

    #[test]
    #[ignore = "Interroge les moniteurs de la session Windows active"]
    fn probes_connected_monitors_without_writing() {
        let scan = connected_monitors().unwrap();
        for monitor in &scan.monitors {
            println!(
                "{} ({}) — luminosité {:?}, contraste {:?}",
                monitor.description(),
                monitor.display_device(),
                monitor.brightness().map(|value| value.percent()),
                monitor.contrast().map(|value| value.percent())
            );
        }
        for failure in scan.unavailable {
            println!("{} — {}", failure.display_device, failure.error);
        }
        assert!(!scan.monitors.is_empty());
    }
}
