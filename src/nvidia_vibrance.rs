//! Éclat numérique fourni par le pilote NVIDIA, par sortie active.

use std::ffi::{c_void, CString};
use std::fmt;
use std::io;
use std::mem::{size_of, transmute};
use std::num::NonZeroU32;
use std::ptr::{self, NonNull};

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0800;
const INITIALIZE: u32 = 0x0150_e828;
const UNLOAD: u32 = 0xd22b_dd7e;
const DISPLAY_ID_BY_NAME: u32 = 0xae45_7190;
// The DVC Ex entry points are private and may be absent from a driver.
const GET_DVC_INFO_EX: u32 = 0x0e45_002d;
const SET_DVC_LEVEL_EX: u32 = 0x4a82_c2b1;

type Handle = *mut c_void;
type QueryInterface = unsafe extern "C" fn(u32) -> *mut c_void;
type InitFunction = unsafe extern "C" fn() -> i32;
type DisplayIdByName = unsafe extern "C" fn(*const std::ffi::c_char, *mut u32) -> i32;
type VibranceFunction = unsafe extern "C" fn(Handle, u32, *mut RawLevels) -> i32;

#[link(name = "Kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
    fn GetProcAddress(module: Handle, name: *const u8) -> *mut c_void;
    fn FreeLibrary(module: Handle) -> i32;
}

#[derive(Debug)]
pub enum VibranceError {
    DriverLoad(io::Error),
    MissingFunction(&'static str),
    DriverStatus {
        operation: &'static str,
        status: i32,
    },
    InvalidDisplay,
    DisplayChanged,
    InvalidRange,
    InvalidPercent,
    ValueNotConfirmed(u8),
}

impl fmt::Display for VibranceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DriverLoad(error) => write!(f, "Pilote NVIDIA inaccessible ({error})"),
            Self::MissingFunction(name) => write!(f, "Fonction NVIDIA indisponible ({name})"),
            Self::DriverStatus { operation, status } => write!(f, "{operation} (NVAPI {status})"),
            Self::InvalidDisplay => f.write_str("Écran NVIDIA introuvable"),
            Self::DisplayChanged => {
                f.write_str("La configuration des écrans a changé. Actualise la liste.")
            }
            Self::InvalidRange => f.write_str("Plage d’éclat numérique indisponible"),
            Self::InvalidPercent => f.write_str("Le niveau doit être compris entre 0 et 100 %"),
            Self::ValueNotConfirmed(percent) => {
                write!(f, "Le pilote NVIDIA renvoie {percent} % après l’écriture")
            }
        }
    }
}

impl std::error::Error for VibranceError {}

#[repr(C)]
struct RawLevels {
    version: u32,
    current: i32,
    minimum: i32,
    maximum: i32,
    default: i32,
}

impl RawLevels {
    fn new() -> Self {
        Self {
            version: size_of::<Self>() as u32 | (1 << 16),
            current: 0,
            minimum: 0,
            maximum: 0,
            default: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VibranceLevel {
    current: i32,
    minimum: i32,
    maximum: i32,
    default: i32,
}

impl TryFrom<RawLevels> for VibranceLevel {
    type Error = VibranceError;

    fn try_from(raw: RawLevels) -> Result<Self, Self::Error> {
        let range = raw.minimum..=raw.maximum;
        if raw.minimum >= raw.maximum
            || !range.contains(&raw.current)
            || !range.contains(&raw.default)
        {
            return Err(VibranceError::InvalidRange);
        }
        Ok(Self {
            current: raw.current,
            minimum: raw.minimum,
            maximum: raw.maximum,
            default: raw.default,
        })
    }
}

impl VibranceLevel {
    pub fn percent(self) -> u8 {
        self.percent_for(self.current)
    }

    pub fn default_percent(self) -> u8 {
        self.percent_for(self.default)
    }

    fn percent_for(self, value: i32) -> u8 {
        let span = i64::from(self.maximum) - i64::from(self.minimum);
        let offset = i64::from(value) - i64::from(self.minimum);
        ((offset * 100 + span / 2) / span) as u8
    }

    fn for_percent(self, percent: u8) -> Result<i32, VibranceError> {
        if percent > 100 {
            return Err(VibranceError::InvalidPercent);
        }
        let minimum = i64::from(self.minimum);
        let span = i64::from(self.maximum) - minimum;
        Ok((minimum + (span * i64::from(percent) + 50) / 100) as i32)
    }
}

struct DriverLibrary(NonNull<c_void>);

impl Drop for DriverLibrary {
    fn drop(&mut self) {
        // This releases the reference acquired by LoadLibraryExW.
        unsafe { FreeLibrary(self.0.as_ptr()) };
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NvidiaDisplay {
    device: String,
    id: NonZeroU32,
}

impl NvidiaDisplay {
    pub(crate) fn session_id(&self) -> NonZeroU32 {
        self.id
    }
}

pub struct DigitalVibrance {
    unload: InitFunction,
    display_id: DisplayIdByName,
    get: VibranceFunction,
    set: VibranceFunction,
    _library: DriverLibrary,
}

impl DigitalVibrance {
    pub fn load() -> Result<Self, VibranceError> {
        // The driver is loaded from System32, independently of the app directory.
        let dll_name = if cfg!(target_pointer_width = "64") {
            "nvapi64.dll"
        } else {
            "nvapi.dll"
        };
        let name: Vec<_> = dll_name.encode_utf16().chain([0]).collect();
        let library = NonNull::new(unsafe {
            LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32)
        })
        .map(DriverLibrary)
        .ok_or_else(|| VibranceError::DriverLoad(io::Error::last_os_error()))?;
        let query =
            unsafe { GetProcAddress(library.0.as_ptr(), c"nvapi_QueryInterface".as_ptr().cast()) };
        if query.is_null() {
            return Err(VibranceError::MissingFunction("nvapi_QueryInterface"));
        }

        // Public function IDs match the NVIDIA SDK; private DVC signatures are
        // versioned and checked at load time (see docs/integration-luminosite.md).
        let query: QueryInterface = unsafe { transmute(query) };
        let find = |id, name| {
            let function = unsafe { query(id) };
            NonNull::new(function)
                .map(NonNull::as_ptr)
                .ok_or(VibranceError::MissingFunction(name))
        };
        let init: InitFunction = unsafe { transmute(find(INITIALIZE, "NvAPI_Initialize")?) };
        let unload =
            unsafe { transmute::<*mut c_void, InitFunction>(find(UNLOAD, "NvAPI_Unload")?) };
        let display_id = unsafe {
            transmute::<*mut c_void, DisplayIdByName>(find(
                DISPLAY_ID_BY_NAME,
                "NvAPI_DISP_GetDisplayIdByDisplayName",
            )?)
        };
        let get = unsafe {
            transmute::<*mut c_void, VibranceFunction>(find(GET_DVC_INFO_EX, "NvAPI_GetDVCInfoEx")?)
        };
        let set = unsafe {
            transmute::<*mut c_void, VibranceFunction>(find(
                SET_DVC_LEVEL_EX,
                "NvAPI_SetDVCLevelEx",
            )?)
        };
        status(unsafe { init() }, "Initialisation du pilote NVIDIA")?;
        Ok(Self {
            unload,
            display_id,
            get,
            set,
            _library: library,
        })
    }

    /// Résout un nom GDI, par exemple `\\.\DISPLAY1`, vers une sortie NVIDIA.
    pub fn display(&self, display_device: &str) -> Result<NvidiaDisplay, VibranceError> {
        let name = CString::new(display_device).map_err(|_| VibranceError::InvalidDisplay)?;
        let mut id = 0;
        status(
            unsafe { (self.display_id)(name.as_ptr(), &mut id) },
            "Identification de l’écran NVIDIA",
        )?;
        Ok(NvidiaDisplay {
            device: display_device.to_owned(),
            id: NonZeroU32::new(id).ok_or(VibranceError::InvalidDisplay)?,
        })
    }

    pub fn read(&self, display: &NvidiaDisplay) -> Result<VibranceLevel, VibranceError> {
        let id = self.current_id(display)?;
        self.read_level(id)
    }

    pub fn set_percent(
        &self,
        display: &NvidiaDisplay,
        percent: u8,
    ) -> Result<VibranceLevel, VibranceError> {
        let id = self.current_id(display)?;
        let level = self.read_level(id)?;
        self.write_level(id, level, level.for_percent(percent)?)
    }

    pub fn reset(&self, display: &NvidiaDisplay) -> Result<VibranceLevel, VibranceError> {
        let id = self.current_id(display)?;
        let level = self.read_level(id)?;
        self.write_level(id, level, level.default)
    }

    fn current_id(&self, display: &NvidiaDisplay) -> Result<NonZeroU32, VibranceError> {
        let current = self.display(&display.device)?;
        if current.id != display.id {
            return Err(VibranceError::DisplayChanged);
        }
        Ok(current.id)
    }

    fn read_level(&self, id: NonZeroU32) -> Result<VibranceLevel, VibranceError> {
        let mut level = RawLevels::new();
        // A nonzero display ID selects an explicit output without a legacy handle.
        status(
            unsafe { (self.get)(ptr::null_mut(), id.get(), &mut level) },
            "Lecture de l’éclat numérique",
        )?;
        level.try_into()
    }

    fn write_level(
        &self,
        id: NonZeroU32,
        before: VibranceLevel,
        desired: i32,
    ) -> Result<VibranceLevel, VibranceError> {
        if desired == before.current {
            return Ok(before);
        }
        let mut request = RawLevels {
            current: desired,
            ..RawLevels::new()
        };
        status(
            unsafe { (self.set)(ptr::null_mut(), id.get(), &mut request) },
            "Écriture de l’éclat numérique",
        )?;
        let actual = self.read_level(id)?;
        if actual.current != desired {
            return Err(VibranceError::ValueNotConfirmed(actual.percent()));
        }
        Ok(actual)
    }
}

impl Drop for DigitalVibrance {
    fn drop(&mut self) {
        // The library stays loaded until after this call.
        unsafe { (self.unload)() };
    }
}

fn status(code: i32, operation: &'static str) -> Result<(), VibranceError> {
    if code == 0 {
        Ok(())
    } else {
        Err(VibranceError::DriverStatus {
            operation,
            status: code,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(minimum: i32, current: i32, maximum: i32, default: i32) -> RawLevels {
        RawLevels {
            current,
            minimum,
            maximum,
            default,
            ..RawLevels::new()
        }
    }

    #[test]
    fn translates_signed_driver_levels_to_the_nvidia_slider() {
        let level = VibranceLevel::try_from(levels(-100, 20, 100, 0)).unwrap();
        assert_eq!(level.percent(), 60);
        assert_eq!(level.default_percent(), 50);
        for (percent, expected) in [(0, -100), (25, -50), (50, 0), (100, 100)] {
            assert_eq!(level.for_percent(percent).unwrap(), expected);
        }
    }

    #[test]
    fn rejects_fixed_or_inconsistent_driver_ranges() {
        assert!(VibranceLevel::try_from(levels(0, 0, 0, 0)).is_err());
        assert!(VibranceLevel::try_from(levels(-100, 101, 100, 0)).is_err());
        assert!(VibranceLevel::try_from(levels(-100, 0, 100, 101)).is_err());
        let level = VibranceLevel::try_from(levels(-100, 0, 100, 0)).unwrap();
        assert!(level.for_percent(101).is_err());
    }

    #[test]
    fn preserves_nonzero_native_defaults_and_avoids_overflow() {
        let level = VibranceLevel::try_from(levels(i32::MIN, 0, i32::MAX, 1_000_000)).unwrap();
        assert_eq!(level.percent(), 50);
        assert_eq!(level.for_percent(0).unwrap(), i32::MIN);
        assert_eq!(level.for_percent(100).unwrap(), i32::MAX);
        assert_eq!(level.default, 1_000_000);
    }

    #[test]
    fn uses_the_versioned_driver_layout() {
        assert_eq!(std::mem::size_of::<RawLevels>(), 20);
        assert_eq!(RawLevels::new().version, 0x1_0014);
    }

    #[test]
    #[ignore = "Interroge le pilote NVIDIA et les écrans de la session Windows"]
    fn probes_active_nvidia_displays() {
        let api = DigitalVibrance::load().unwrap();
        let mut supported = 0;
        for name in display_names() {
            match api.display(&name).and_then(|display| api.read(&display)) {
                Ok(level) => {
                    supported += 1;
                    println!(
                        "{name} : {} %, valeur par défaut {} %",
                        level.percent(),
                        level.default_percent()
                    );
                }
                Err(error) => println!("{name} : {error}"),
            }
        }
        assert!(supported > 0, "Aucun écran NVIDIA compatible détecté");
    }

    #[test]
    #[ignore = "Variation matérielle temporaire d’un point, puis restauration"]
    fn changes_only_the_chosen_monitor_and_restores_it() {
        let api = DigitalVibrance::load().unwrap();
        let monitors: Vec<_> = display_names()
            .into_iter()
            .filter_map(|name| {
                let display = api.display(&name).ok()?;
                let level = api.read(&display).ok()?;
                Some((display, level))
            })
            .collect();
        assert!(
            monitors.len() >= 2,
            "Il faut deux sorties NVIDIA accessibles"
        );
        let (target, initial) = &monitors[0];
        assert!(monitors[1..]
            .iter()
            .all(|(display, _)| display.id != target.id));
        let percent = if initial.percent() < 100 {
            initial.percent() + 1
        } else {
            99
        };
        let expected = initial.for_percent(percent).unwrap();
        assert_ne!(expected, initial.current);

        let changed = api.set_percent(target, percent);
        let remaining: Vec<_> = monitors[1..]
            .iter()
            .map(|(display, _)| api.read(display))
            .collect();

        let restored = api.current_id(target).and_then(|id| {
            let assumed = VibranceLevel {
                current: expected,
                ..*initial
            };
            api.write_level(id, assumed, initial.current)
        });

        // Check the restoration before propagating a failure from the probe.
        assert_eq!(restored.expect("Restauration du niveau NVIDIA"), *initial);
        assert_eq!(changed.unwrap().percent(), percent);
        for ((display, before), observed) in monitors[1..].iter().zip(remaining) {
            assert_eq!(observed.unwrap(), *before, "{} a changé", display.device);
        }
        println!(
            "{} : {} % → {} % → {} %. Autres écrans stables : {}",
            target.device,
            initial.percent(),
            percent,
            initial.percent(),
            monitors.len() - 1
        );
    }

    fn display_names() -> std::collections::BTreeSet<String> {
        let devices = crate::display_ddc::connected_monitors().unwrap();
        devices
            .monitors
            .iter()
            .map(|monitor| monitor.display_device().to_owned())
            .chain(
                devices
                    .unavailable
                    .into_iter()
                    .map(|item| item.display_device),
            )
            .collect()
    }
}
