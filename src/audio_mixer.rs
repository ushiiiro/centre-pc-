//! Windows audio sessions and per-application endpoint preferences.

use std::collections::BTreeMap;
use std::path::Path;
use std::ptr;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{ComInterface, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Media::Audio::{
    eCapture, eRender, AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2,
    IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

#[path = "audio_routing.rs"]
mod audio_routing;
use audio_routing::AudioRouting;

use crate::theme;

const REFRESH: Duration = Duration::from_secs(2);
const VOLUME_QUIET_PERIOD: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Endpoint {
    id: String,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum AppKey {
    Executable(String),
    Process(u32, Option<u64>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Volume {
    percent: u8,
    muted: bool,
    mixed: bool,
}

fn summarize_volume(levels: impl IntoIterator<Item = (u8, bool)>) -> Option<Volume> {
    let mut levels = levels.into_iter();
    let first = levels.next()?;
    let (mut percent, mut muted) = first;
    let mut mixed = false;
    for level in levels {
        percent = percent.max(level.0);
        muted &= level.1;
        mixed |= level != first;
    }
    Some(Volume {
        percent,
        muted,
        mixed,
    })
}

struct AppStreams {
    name: String,
    volume: Vec<ISimpleAudioVolume>,
    processes: BTreeMap<u32, Option<u64>>,
}

#[derive(Clone, PartialEq, Eq)]
enum Route {
    Default,
    Endpoint(String),
    Mixed,
}

type Preference = Result<Route, String>;

#[derive(Clone, PartialEq, Eq)]
struct AppRow {
    key: AppKey,
    name: String,
    volume: Option<Volume>,
    can_route: bool,
    output: Preference,
    input: Preference,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Snapshot {
    rows: Vec<AppRow>,
    outputs: Vec<Endpoint>,
    inputs: Vec<Endpoint>,
    status: Option<Result<String, String>>,
    ready: bool,
    fatal: Option<String>,
    volume_revision: u64,
}

enum Action {
    Volume(u8),
    Mute(bool),
    Route {
        capture: bool,
        endpoint: Option<String>,
    },
}

enum Command {
    Refresh,
    VolumeUpdates,
    Modify(AppKey, Action),
}

#[derive(Clone, Copy)]
struct VolumeEdit {
    percent: u8,
    revision: u64,
}

#[derive(Default)]
struct VolumeQueue(BTreeMap<AppKey, VolumeEdit>);

impl VolumeQueue {
    fn push(&mut self, key: AppKey, edit: VolumeEdit) -> bool {
        let needs_wakeup = self.0.is_empty();
        self.0.insert(key, edit);
        needs_wakeup
    }

    fn take(&mut self) -> BTreeMap<AppKey, VolumeEdit> {
        std::mem::take(&mut self.0)
    }
}

struct Service {
    tx: mpsc::Sender<Command>,
    latest: Arc<Mutex<Snapshot>>,
    volume_queue: Arc<Mutex<VolumeQueue>>,
}

#[derive(Default)]
pub struct AudioMixer {
    service: Option<Service>,
    view: Snapshot,
    filter: String,
    volume_edits: BTreeMap<AppKey, VolumeEdit>,
    volume_revision: u64,
}

impl AudioMixer {
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let service = self
            .service
            .get_or_insert_with(|| Service::start(ui.ctx().clone()));
        if let Ok(latest) = service.latest.try_lock() {
            self.view.clone_from(&latest);
        }
        self.volume_edits
            .retain(|_, edit| edit.revision > self.view.volume_revision);
        if let Some(error) = &self.view.fatal {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return;
        }
        let show_filter = ui.ctx().viewport_id() == egui::ViewportId::ROOT
            && (self.view.rows.len() >= 5 || !self.filter.is_empty());
        ui.horizontal_wrapped(|ui| {
            if show_filter {
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Rechercher une application")
                        .desired_width(230.0),
                );
            }
            if theme::primary_button(ui, "Actualiser l’audio").clicked()
                && service.tx.send(Command::Refresh).is_err()
            {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "Le service audio s’est arrêté.",
                );
            }
        });
        match &self.view.status {
            Some(Ok(message)) => {
                ui.small(message);
            }
            Some(Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            None => {}
        }
        if !self.view.ready {
            ui.label("Détection des sessions audio Windows…");
        } else if self.view.rows.is_empty() {
            ui.label("Aucune session audio détectée. Lance un son ou ouvre le micro dans l’application à régler.");
        }
        if self.view.rows.is_empty() {
            return;
        }
        let query = if show_filter {
            self.filter.trim().to_lowercase()
        } else {
            String::new()
        };
        egui::ScrollArea::vertical().show(ui, |ui| {
            theme::compact_card(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut visible = 0;
                for row in &self.view.rows {
                    if !query.is_empty() && !row.name.to_lowercase().contains(&query) {
                        continue;
                    }
                    if visible > 0 {
                        ui.separator();
                    }
                    visible += 1;
                    ui.push_id(&row.key, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(&row.name).strong())
                                .truncate(true),
                        )
                        .on_hover_text(&row.name);
                        let mut changes = Vec::new();
                        if let Some(mut volume) = row.volume {
                            if let Some(edit) = self.volume_edits.get(&row.key) {
                                volume.percent = edit.percent;
                            }
                            volume_controls(ui, volume, &mut changes);
                        }
                        if row.can_route {
                            ui.collapsing("Périphériques audio", |ui| {
                                route_control(
                                    ui,
                                    false,
                                    &row.output,
                                    &self.view.outputs,
                                    &mut changes,
                                );
                                route_control(
                                    ui,
                                    true,
                                    &row.input,
                                    &self.view.inputs,
                                    &mut changes,
                                );
                            });
                        }
                        for action in changes {
                            let sent = if let Action::Volume(percent) = action {
                                self.volume_revision += 1;
                                let edit = VolumeEdit {
                                    percent,
                                    revision: self.volume_revision,
                                };
                                let sent = service.set_volume(row.key.clone(), edit);
                                if sent {
                                    self.volume_edits.insert(row.key.clone(), edit);
                                }
                                sent
                            } else {
                                service
                                    .tx
                                    .send(Command::Modify(row.key.clone(), action))
                                    .is_ok()
                            };
                            if !sent {
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    "Le service audio s’est arrêté.",
                                );
                                break;
                            }
                        }
                    });
                }
                if visible == 0 {
                    ui.weak("Aucune application ne correspond à la recherche.");
                }
            });
        });
    }
}

fn volume_controls(ui: &mut egui::Ui, volume: Volume, changes: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        let mut percent = volume.percent;
        let changed = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = 160.0;
                ui.add(
                    egui::Slider::new(&mut percent, 0..=100)
                        .smart_aim(false)
                        .text("Volume")
                        .suffix(" %"),
                )
                .changed()
            })
            .inner;
        if changed {
            changes.push(Action::Volume(percent));
        }
        let mut muted = volume.muted;
        let mute_changed = ui
            .allocate_ui(egui::vec2(95.0, 24.0), |ui| {
                theme::toggle(ui, &mut muted, "Muet").changed()
            })
            .inner;
        if mute_changed {
            changes.push(Action::Mute(muted));
        }
        if volume.mixed {
            ui.small("Niveaux différents selon le flux");
        }
    });
}

fn route_control(
    ui: &mut egui::Ui,
    capture: bool,
    preference: &Preference,
    devices: &[Endpoint],
    changes: &mut Vec<Action>,
) {
    let label = if capture { "Entrée" } else { "Sortie" };
    let current = match preference {
        Ok(Route::Endpoint(id)) => Some(id),
        _ => None,
    };
    let selected = match preference {
        Ok(Route::Endpoint(endpoint)) => devices
            .iter()
            .find(|item| item.id.eq_ignore_ascii_case(endpoint))
            .map_or("Périphérique déconnecté", |item| item.name.as_str()),
        Ok(Route::Default) => "Par défaut dans Windows",
        Ok(Route::Mixed) => "Plusieurs préférences",
        Err(_) => "Préférence indisponible",
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_source(label)
            .selected_text(selected)
            .wrap(true)
            .width(240.0_f32.min(ui.available_width()).max(0.0))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(preference == &Ok(Route::Default), "Par défaut dans Windows")
                    .clicked()
                    && preference != &Ok(Route::Default)
                {
                    changes.push(Action::Route {
                        capture,
                        endpoint: None,
                    });
                }
                for device in devices {
                    let active = current.is_some_and(|id| id.eq_ignore_ascii_case(&device.id));
                    if ui.selectable_label(active, &device.name).clicked() && !active {
                        changes.push(Action::Route {
                            capture,
                            endpoint: Some(device.id.clone()),
                        });
                    }
                }
            });
        if let Err(error) = preference {
            ui.small("Détails").on_hover_text(error);
        }
    });
}

impl Service {
    fn start(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let latest = Arc::new(Mutex::new(Snapshot::default()));
        let worker_view = Arc::clone(&latest);
        let volume_queue = Arc::new(Mutex::new(VolumeQueue::default()));
        let worker_volumes = Arc::clone(&volume_queue);
        let worker = std::thread::Builder::new()
            .name("centre-pc-audio".into())
            .spawn(move || {
                let result = ComApartment::enter().and_then(|_com| {
                    let mut audio = WindowsAudio::new()?;
                    audio.run(rx, &worker_view, &worker_volumes, &ctx);
                    Ok(())
                });
                if let Err(error) = result {
                    publish(
                        &worker_view,
                        &ctx,
                        Snapshot {
                            fatal: Some(error.to_string()),
                            ..Default::default()
                        },
                    );
                }
            });
        if let Err(error) = worker {
            if let Ok(mut view) = latest.lock() {
                view.fatal = Some(error.to_string());
            }
        }
        Self {
            tx,
            latest,
            volume_queue,
        }
    }

    fn set_volume(&self, key: AppKey, edit: VolumeEdit) -> bool {
        self.volume_queue.lock().is_ok_and(|mut queue| {
            if queue.push(key, edit) && self.tx.send(Command::VolumeUpdates).is_err() {
                queue.take();
                return false;
            }
            true
        })
    }
}

pub(crate) struct ComApartment;

impl ComApartment {
    pub(crate) fn enter() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }?;
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct WindowsAudio {
    devices: IMMDeviceEnumerator,
    routing: Result<AudioRouting, String>,
    streams: BTreeMap<AppKey, AppStreams>,
    status: Option<Result<String, String>>,
}

impl WindowsAudio {
    fn new() -> windows::core::Result<Self> {
        Ok(Self {
            devices: unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?,
            routing: AudioRouting::new(),
            streams: BTreeMap::new(),
            status: None,
        })
    }

    fn run(
        &mut self,
        rx: mpsc::Receiver<Command>,
        latest: &Mutex<Snapshot>,
        volumes: &Mutex<VolumeQueue>,
        ctx: &egui::Context,
    ) {
        let mut snapshot = self.scan();
        publish(latest, ctx, snapshot.clone());
        let mut next_scan = Instant::now() + REFRESH;
        loop {
            match rx.recv_timeout(next_scan.saturating_duration_since(Instant::now())) {
                Ok(Command::VolumeUpdates) => {
                    let edits = volumes
                        .lock()
                        .map(|mut queue| queue.take())
                        .unwrap_or_default();
                    let mut failure = None;
                    for (key, edit) in edits {
                        if let Err(error) =
                            self.modify(&key, Action::Volume(edit.percent), &snapshot)
                        {
                            failure.get_or_insert(error);
                        }
                        if let Some(row) = snapshot.rows.iter_mut().find(|row| row.key == key) {
                            row.volume = self.streams.get(&key).and_then(read_volume);
                        }
                        snapshot.volume_revision = snapshot.volume_revision.max(edit.revision);
                    }
                    self.status = failure.map(Err);
                    snapshot.status.clone_from(&self.status);
                    publish(latest, ctx, snapshot.clone());
                    next_scan = next_scan.max(Instant::now() + VOLUME_QUIET_PERIOD);
                    continue;
                }
                Ok(Command::Modify(key, action)) => {
                    self.status = self.modify(&key, action, &snapshot).transpose()
                }
                Ok(Command::Refresh) => self.status = None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let volume_revision = snapshot.volume_revision;
            snapshot = self.scan();
            snapshot.volume_revision = volume_revision;
            publish(latest, ctx, snapshot.clone());
            next_scan = Instant::now() + REFRESH;
        }
    }

    fn scan(&mut self) -> Snapshot {
        let mut view = Snapshot {
            status: self.status.clone(),
            ready: true,
            ..Default::default()
        };
        let mut groups = BTreeMap::new();
        let mut process_cache = BTreeMap::new();
        for capture in [false, true] {
            let list = if capture {
                &mut view.inputs
            } else {
                &mut view.outputs
            };
            match self.scan_flow(capture, list, &mut groups, &mut process_cache) {
                Ok(()) => list.sort_by(|left, right| left.name.cmp(&right.name)),
                Err(error) => {
                    let flow = if capture { "entrées" } else { "sorties" };
                    view.status
                        .get_or_insert_with(|| Err(format!("Lecture des {flow} audio · {error}")));
                }
            }
        }
        self.streams = groups;
        view.rows = self
            .streams
            .iter()
            .map(|(key, group)| AppRow {
                key: key.clone(),
                name: group.name.clone(),
                volume: read_volume(group),
                can_route: group.processes.keys().any(|pid| *pid != 0),
                output: self.preferred(group, false),
                input: self.preferred(group, true),
            })
            .collect();
        view.rows.sort_by(|left, right| {
            left.name
                .to_lowercase()
                .cmp(&right.name.to_lowercase())
                .then(left.key.cmp(&right.key))
        });
        view
    }

    fn scan_flow(
        &self,
        capture: bool,
        endpoints: &mut Vec<Endpoint>,
        groups: &mut BTreeMap<AppKey, AppStreams>,
        process_cache: &mut BTreeMap<u32, ProcessDetails>,
    ) -> windows::core::Result<()> {
        let collection = unsafe {
            self.devices.EnumAudioEndpoints(
                if capture { eCapture } else { eRender },
                DEVICE_STATE_ACTIVE,
            )
        }?;
        for index in 0..unsafe { collection.GetCount() }? {
            let Ok(device) = (unsafe { collection.Item(index) }) else {
                continue;
            };
            let Some(id) = (unsafe { device.GetId().ok().and_then(take_string) }) else {
                continue;
            };
            let name =
                endpoint_name(&device).unwrap_or_else(|| format!("Périphérique {}", index + 1));
            endpoints.push(Endpoint { id, name });
            let Ok(manager) =
                (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) })
            else {
                continue;
            };
            let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else {
                continue;
            };
            for position in 0..unsafe { sessions.GetCount() }.unwrap_or_default() {
                let Ok(session) = (unsafe { sessions.GetSession(position) }) else {
                    continue;
                };
                if unsafe { session.GetState() }.ok() == Some(AudioSessionStateExpired) {
                    continue;
                }
                let Ok(session_info) = session.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let Ok(pid) = (unsafe { session_info.GetProcessId() }) else {
                    continue;
                };
                let process = process_cache
                    .entry(pid)
                    .or_insert_with(|| process_details(pid));
                let key = process.app_key(pid);
                let group = groups.entry(key).or_insert_with(|| AppStreams {
                    name: app_name(process, pid, &session_info),
                    volume: Vec::new(),
                    processes: BTreeMap::new(),
                });
                group.processes.insert(pid, process.started);
                if !capture {
                    if let Ok(volume) = session.cast::<ISimpleAudioVolume>() {
                        group.volume.push(volume);
                    }
                }
            }
        }
        Ok(())
    }

    fn preferred(&self, group: &AppStreams, capture: bool) -> Preference {
        let mut pids = group.processes.keys().copied().filter(|pid| *pid != 0);
        let Some(first) = pids.next() else {
            return Ok(Route::Default);
        };
        let routing = self.routing.as_ref().map_err(Clone::clone)?;
        let selected = routing.preferred_endpoint(first, capture)?;
        for pid in pids {
            let other = routing.preferred_endpoint(pid, capture)?;
            if !same_preference(selected.as_deref(), other.as_deref()) {
                return Ok(Route::Mixed);
            }
        }
        Ok(selected.map_or(Route::Default, Route::Endpoint))
    }

    fn modify(
        &self,
        key: &AppKey,
        action: Action,
        snapshot: &Snapshot,
    ) -> Result<Option<String>, String> {
        let group = self
            .streams
            .get(key)
            .ok_or("Cette session audio est terminée")?;
        match action {
            Action::Route { capture, endpoint } => {
                let devices = if capture {
                    &snapshot.inputs
                } else {
                    &snapshot.outputs
                };
                if endpoint.as_ref().is_some_and(|id| {
                    !devices
                        .iter()
                        .any(|device| device.id.eq_ignore_ascii_case(id))
                }) {
                    return Err("Le périphérique audio est déconnecté".into());
                }
                let routing = self.routing.as_ref().map_err(Clone::clone)?;
                let mut applied = false;
                let mut error = None;
                for (&pid, &started) in &group.processes {
                    if pid == 0 || started.is_none() || process_details(pid).started != started {
                        continue;
                    }
                    match routing.set_endpoint(pid, capture, endpoint.as_deref()) {
                        Ok(()) => applied = true,
                        Err(failure) => {
                            error.get_or_insert(failure);
                        }
                    }
                }
                if let Some(error) = error {
                    return Err(if applied {
                        format!(
                            "{} · préférence appliquée à une partie des processus ({error})",
                            group.name
                        )
                    } else {
                        error
                    });
                }
                if !applied {
                    return Err("Les processus audio ne sont plus identifiables".into());
                }
                Ok(Some(format!(
                    "{} · {} enregistrée. Certains flux actifs doivent être rouverts.",
                    group.name,
                    if capture { "entrée" } else { "sortie" }
                )))
            }
            command => {
                if group.volume.is_empty() {
                    return Err("Cette application n’a pas de session de lecture".into());
                }
                let mut error = None;
                for stream in &group.volume {
                    let result = match command {
                        Action::Volume(percent) => unsafe {
                            stream.SetMasterVolume(f32::from(percent) / 100.0, ptr::null())
                        },
                        Action::Mute(muted) => unsafe { stream.SetMute(muted, ptr::null()) },
                        Action::Route { .. } => unreachable!(),
                    };
                    if let Err(failure) = result {
                        error.get_or_insert(failure);
                    }
                }
                error.map_or(Ok(None), |failure| {
                    Err(format!(
                        "{} · réglage de volume incomplet ({failure})",
                        group.name
                    ))
                })
            }
        }
    }
}

fn read_volume(group: &AppStreams) -> Option<Volume> {
    summarize_volume(group.volume.iter().filter_map(|control| unsafe {
        let percent = control.GetMasterVolume().ok()?;
        let muted = control.GetMute().ok()?.as_bool();
        Some(((percent.clamp(0.0, 1.0) * 100.0).round() as u8, muted))
    }))
}

fn publish(latest: &Mutex<Snapshot>, ctx: &egui::Context, snapshot: Snapshot) {
    if let Ok(mut view) = latest.lock() {
        if *view != snapshot {
            *view = snapshot;
            drop(view);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

#[derive(Default)]
struct ProcessDetails {
    started: Option<u64>,
    executable: Option<String>,
}

impl ProcessDetails {
    fn app_key(&self, pid: u32) -> AppKey {
        self.executable.as_ref().map_or_else(
            || AppKey::Process(pid, self.started),
            |path| AppKey::Executable(path.to_ascii_lowercase()),
        )
    }
}

fn same_preference(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
        (None, None) => true,
        _ => false,
    }
}

struct ProcessHandle(HANDLE);

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn process_details(pid: u32) -> ProcessDetails {
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return ProcessDetails::default();
    };
    let handle = ProcessHandle(handle);
    let (mut start, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let started =
        unsafe { GetProcessTimes(handle.0, &mut start, &mut exit, &mut kernel, &mut user) }
            .ok()
            .map(|()| u64::from(start.dwHighDateTime) << 32 | u64::from(start.dwLowDateTime));
    let mut path = vec![0_u16; 32_768];
    let mut len = path.len() as u32;
    let executable = unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()
    .map(|()| String::from_utf16_lossy(&path[..len as usize]));
    ProcessDetails {
        started,
        executable,
    }
}

fn app_name(process: &ProcessDetails, pid: u32, session: &IAudioSessionControl2) -> String {
    if pid == 0 {
        return "Sons système".into();
    }
    let display = unsafe { session.GetDisplayName().ok().and_then(take_string) };
    display
        .filter(|name| !name.starts_with('@'))
        .or_else(|| {
            Path::new(process.executable.as_deref()?)
                .file_name()?
                .to_str()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| format!("Application (PID {pid})"))
}

fn take_string(ptr: PWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // Both Win32 APIs hand ownership of a null-terminated CoTaskMem string to the caller.
    let value = unsafe { ptr.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
    value.filter(|text| !text.trim().is_empty())
}

pub(crate) fn endpoint_name(device: &IMMDevice) -> Option<String> {
    let properties = unsafe { device.OpenPropertyStore(STGM_READ) }.ok()?;
    let mut value = unsafe { properties.GetValue(&PKEY_Device_FriendlyName) }.ok()?;
    let name = unsafe { PropVariantToStringAlloc(&value) }
        .ok()
        .and_then(take_string);
    let _ = unsafe { PropVariantClear(&mut value) };
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the active Windows audio endpoint and a silent PCM fixture"]
    fn applies_consecutive_volume_changes_to_the_live_session() {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Media::Audio::{
            PlaySoundW, SND_ASYNC, SND_FILENAME, SND_FLAGS, SND_LOOP, SND_NODEFAULT,
        };

        struct SilentSession;
        impl Drop for SilentSession {
            fn drop(&mut self) {
                unsafe { PlaySoundW(PCWSTR::null(), HMODULE(0), SND_FLAGS(0)) };
            }
        }

        let wave = std::env::var_os("CENTRE_PC_SILENT_WAVE").expect("path to the silent WAV");
        let wave: Vec<_> = wave.encode_wide().chain([0]).collect();
        assert!(unsafe {
            PlaySoundW(
                PCWSTR(wave.as_ptr()),
                HMODULE(0),
                SND_ASYNC | SND_FILENAME | SND_LOOP | SND_NODEFAULT,
            )
        }
        .as_bool());
        let _session = SilentSession;
        let pid = std::process::id();
        let key = process_details(pid).app_key(pid);
        let service = Service::start(egui::Context::default());
        let read = |revision, timeout| {
            let deadline = Instant::now() + timeout;
            loop {
                if let Ok(snapshot) = service.latest.lock() {
                    if snapshot.volume_revision >= revision {
                        if let Some(level) = snapshot
                            .rows
                            .iter()
                            .find(|row| row.key == key)
                            .and_then(|row| row.volume)
                        {
                            return Some(level.percent);
                        }
                    }
                }
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let original =
            read(0, Duration::from_secs(8)).expect("the test process has a playback session");
        let mut applied = Vec::new();
        for (revision, percent) in [(1, 25), (2, 60), (3, 80), (4, original)] {
            let started = Instant::now();
            assert!(service.set_volume(key.clone(), VolumeEdit { percent, revision }));
            applied.push((
                percent,
                read(revision, Duration::from_secs(1)),
                started.elapsed(),
            ));
        }
        for (requested, observed, elapsed) in applied {
            eprintln!("Volume demandé : {requested} %, relu : {observed:?}, délai : {elapsed:?}");
            assert_eq!(observed, Some(requested));
        }
    }

    #[test]
    fn queued_volume_keeps_only_the_latest_value_for_each_application() {
        let mut queued = VolumeQueue::default();
        let a = AppKey::Process(1, None);
        let b = AppKey::Process(2, None);
        assert!(queued.push(
            a.clone(),
            VolumeEdit {
                percent: 22,
                revision: 1
            }
        ));
        assert!(!queued.push(
            b.clone(),
            VolumeEdit {
                percent: 83,
                revision: 2
            }
        ));
        assert!(!queued.push(
            a.clone(),
            VolumeEdit {
                percent: 67,
                revision: 3
            }
        ));
        let edits = queued.take();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[&a].percent, 67);
        assert_eq!(edits[&a].revision, 3);
        assert_eq!(edits[&b].percent, 83);
        assert!(queued.push(
            a,
            VolumeEdit {
                percent: 78,
                revision: 4
            }
        ));
    }

    #[test]
    fn groups_processes_from_one_executable_without_merging_different_installations() {
        let process = |path: &str, started| ProcessDetails {
            executable: Some(path.into()),
            started: Some(started),
        };
        let first = process(r"C:\Apps\Chat\Chat.exe", 10).app_key(100);
        let brother = process(r"c:\apps\chat\chat.exe", 20).app_key(200);
        let separate = process(r"D:\Apps\Chat\Chat.exe", 20).app_key(300);
        assert_eq!(first, brother);
        assert_ne!(first, separate);
    }

    #[test]
    fn app_with_several_streams_is_muted_only_if_every_stream_is_muted() {
        assert_eq!(
            summarize_volume([(40, true), (70, false)]),
            Some(Volume {
                percent: 70,
                muted: false,
                mixed: true
            })
        );
        assert_eq!(
            summarize_volume([(30, true), (30, true)]),
            Some(Volume {
                percent: 30,
                muted: true,
                mixed: false
            })
        );
    }
}
