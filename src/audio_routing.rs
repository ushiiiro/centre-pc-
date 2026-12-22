use std::ffi::c_void;
use std::mem::MaybeUninit;

use windows::core::{ComInterface, IInspectable_Vtbl, IUnknown, Interface, GUID, HRESULT, HSTRING};
use windows::Win32::Foundation::{ERROR_NOT_FOUND, E_INVALIDARG, RPC_E_CHANGED_MODE};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, ERole,
};
use windows::Win32::System::WinRT::{
    RoGetActivationFactory, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
    RO_INIT_SINGLETHREADED,
};

const DEVICE_PREFIX: &str = r"\\?\SWD#MMDEVAPI#";
const RENDER_INTERFACE: &str = "#{e6327cad-dcec-4949-ae8a-991e976a79d2}";
const CAPTURE_INTERFACE: &str = "#{2eef81be-33fa-4800-9670-1cd474972c3f}";
const ENDPOINT_NOT_FOUND: HRESULT = HRESULT::from_win32(ERROR_NOT_FOUND.0);
const ROLES: [(ERole, &str); 3] = [
    (eMultimedia, "multimédia"),
    (eConsole, "console"),
    (eCommunications, "communications"),
];

// Windows 11 / 21H2 ABI, as used by EarTrumpet's IAudioPolicyConfigFactoryVariantFor21H2.
#[repr(transparent)]
#[derive(Clone)]
struct AudioPolicyFactory(IUnknown);

#[repr(C)]
struct AudioPolicyFactoryVtable {
    base: IInspectable_Vtbl,
    reserved: [usize; 19],
    set_endpoint: unsafe extern "system" fn(
        *mut c_void,
        u32,
        EDataFlow,
        ERole,
        MaybeUninit<HSTRING>,
    ) -> HRESULT,
    get_endpoint:
        unsafe extern "system" fn(*mut c_void, u32, EDataFlow, ERole, *mut HSTRING) -> HRESULT,
}

unsafe impl Interface for AudioPolicyFactory {
    type Vtable = AudioPolicyFactoryVtable;
}

unsafe impl ComInterface for AudioPolicyFactory {
    const IID: GUID = GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324);
}

struct WinRtApartment;

impl WinRtApartment {
    fn new() -> windows::core::Result<Self> {
        let initialized = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        match initialized {
            Err(error) if error.code() == RPC_E_CHANGED_MODE => {
                unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }?;
            }
            result => result?,
        }
        Ok(Self)
    }
}

impl Drop for WinRtApartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub(crate) struct AudioRouting {
    factory: AudioPolicyFactory,
    // Drop the COM object before uninitializing WinRT on the owning thread.
    _apartment: WinRtApartment,
}

impl AudioRouting {
    pub(crate) fn new() -> Result<Self, String> {
        let apartment = WinRtApartment::new().map_err(|error| {
            format!("Initialisation du routage audio Windows impossible ({error}).")
        })?;
        let class = HSTRING::from("Windows.Media.Internal.AudioPolicyConfig");
        let factory = unsafe { RoGetActivationFactory(&class) }
            .map_err(|error| format!("Routage audio par application indisponible ({error})."))?;
        Ok(Self {
            factory,
            _apartment: apartment,
        })
    }

    pub(crate) fn preferred_endpoint(
        &self,
        pid: u32,
        capture: bool,
    ) -> Result<Option<String>, String> {
        if pid == 0 {
            return Err("Le processus système ne peut pas être routé.".to_owned());
        }
        let flow = if capture { eCapture } else { eRender };
        for (role, label) in ROLES {
            let endpoint = self.read_role(pid, flow, role, label)?;
            if !endpoint.is_empty() {
                return Ok(Some(
                    unpack_device_id(&endpoint.to_string_lossy()).to_owned(),
                ));
            }
        }
        Ok(None)
    }

    pub(crate) fn set_endpoint(
        &self,
        pid: u32,
        capture: bool,
        device_id: Option<&str>,
    ) -> Result<(), String> {
        if pid == 0 {
            return Err("Le processus système ne peut pas être routé.".to_owned());
        }
        let flow = if capture { eCapture } else { eRender };
        let interface = if capture {
            CAPTURE_INTERFACE
        } else {
            RENDER_INTERFACE
        };
        let endpoint = match device_id {
            Some(id) if !id.is_empty() && !id.contains('\0') => {
                HSTRING::from(format!("{DEVICE_PREFIX}{id}{interface}"))
            }
            Some(_) => return Err("Identifiant du périphérique audio invalide.".to_owned()),
            None => HSTRING::new(),
        };

        let mut previous: [HSTRING; ROLES.len()] = Default::default();
        for (saved, (role, label)) in previous.iter_mut().zip(ROLES) {
            *saved = self.read_role(pid, flow, role, label)?;
        }
        for (index, (role, label)) in ROLES.into_iter().enumerate() {
            if let Err(error) = self.write_role(pid, flow, role, &endpoint) {
                let mut message =
                    format!("Routage audio impossible pour le rôle {label} ({error}).");
                for ((role, label), saved) in ROLES[..index].iter().zip(&previous[..index]).rev() {
                    if let Err(error) = self.write_role(pid, flow, *role, saved) {
                        message.push_str(&format!(
                            " Restauration du rôle {label} impossible ({error})."
                        ));
                    }
                }
                return Err(message);
            }
        }
        Ok(())
    }

    fn read_role(
        &self,
        pid: u32,
        flow: EDataFlow,
        role: ERole,
        label: &str,
    ) -> Result<HSTRING, String> {
        let mut endpoint = HSTRING::new();
        let status = unsafe {
            (self.factory.vtable().get_endpoint)(
                self.factory.as_raw(),
                pid,
                flow,
                role,
                &mut endpoint,
            )
        };
        // A live process without an audio policy identity can return E_INVALIDARG.
        if status == E_INVALIDARG || status == ENDPOINT_NOT_FOUND {
            return Ok(HSTRING::new());
        }
        status.ok().map_err(|error| {
            format!("Lecture du routage audio impossible pour le rôle {label} ({error}).")
        })?;
        Ok(endpoint)
    }

    fn write_role(
        &self,
        pid: u32,
        flow: EDataFlow,
        role: ERole,
        endpoint: &HSTRING,
    ) -> windows::core::Result<()> {
        // Like the projected WinRT APIs, borrow the HSTRING handle for the duration of the call.
        let handle = unsafe { std::mem::transmute_copy(endpoint) };
        let status = unsafe {
            (self.factory.vtable().set_endpoint)(self.factory.as_raw(), pid, flow, role, handle)
        };
        if endpoint.is_empty() && status == ENDPOINT_NOT_FOUND {
            return Ok(());
        }
        status.ok()
    }
}

fn unpack_device_id(packed: &str) -> &str {
    let prefix_len = DEVICE_PREFIX.len();
    let Some(prefix) = packed.get(..prefix_len) else {
        return packed;
    };
    if !prefix.eq_ignore_ascii_case(DEVICE_PREFIX) {
        return packed;
    }

    let id = &packed[prefix_len..];
    for interface in [RENDER_INTERFACE, CAPTURE_INTERFACE] {
        let Some(suffix_start) = id.len().checked_sub(interface.len()) else {
            continue;
        };
        if id
            .get(suffix_start..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(interface))
        {
            return &id[..suffix_start];
        }
    }
    id
}
