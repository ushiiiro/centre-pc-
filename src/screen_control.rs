//! Owns the screen settings and a single worker for DDC/CI and NVAPI calls.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::brightness_schedule::{BrightnessControl, BrightnessSchedule, SchedulePoint, TimeOfDay};
use crate::display_ddc::{self, InputSource, InputSources, PhysicalMonitor};
use crate::nvidia_vibrance::{DigitalVibrance, NvidiaDisplay};
use crate::reticle_editor::save_settings;
use crate::screen_profiles::{select_profile, ScreenProfile};

#[path = "screen_forms.rs"]
mod forms;
#[path = "vibrance_panel.rs"]
mod panel;
#[path = "screen_override.rs"]
mod screen_override;

use screen_override::Override;

const TICK: Duration = Duration::from_secs(2);
const RESCAN: Duration = Duration::from_secs(10);
const RESUME: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ScreenConfig {
    pub schedules: BTreeMap<String, Vec<ScheduleSlot>>,
    pub profiles: Vec<ScreenProfile>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
struct ScheduleSlot {
    pub time: String,
    pub brightness: u8,
    pub transition_seconds: u32,
}

impl Default for ScheduleSlot {
    fn default() -> Self {
        Self {
            time: "08:00".into(),
            brightness: 50,
            transition_seconds: 0,
        }
    }
}

impl ScheduleSlot {
    fn point(&self) -> Result<SchedulePoint, String> {
        let invalid = || format!("Heure invalide « {} » · format HH:MM attendu", self.time);
        let (hours, minutes) = self.time.trim().split_once(':').ok_or_else(invalid)?;
        if hours.len() != 2
            || minutes.len() != 2
            || !hours
                .bytes()
                .chain(minutes.bytes())
                .all(|byte| byte.is_ascii_digit())
        {
            return Err(invalid());
        }
        let time = TimeOfDay::new(
            hours.parse().map_err(|_| invalid())?,
            minutes.parse().map_err(|_| invalid())?,
            0,
        )
        .map_err(|err| err.to_string())?;
        if self.transition_seconds > 86_400 {
            return Err("La transition doit durer au maximum 24 heures".into());
        }
        SchedulePoint::new(time, self.brightness, self.transition_seconds)
            .map_err(|err| err.to_string())
    }
}

impl ScreenConfig {
    fn validated_schedules(&self) -> Result<BTreeMap<String, BrightnessSchedule>, String> {
        let mut names = BTreeSet::new();
        for profile in &self.profiles {
            if profile.name.trim().is_empty()
                || !names.insert(profile.name.trim().to_ascii_lowercase())
            {
                return Err("Les profils doivent avoir un nom unique".into());
            }
            if !profile
                .executables
                .iter()
                .any(|name| !name.trim().is_empty())
            {
                return Err(format!(
                    "Ajoute un exécutable au profil « {} »",
                    profile.name
                ));
            }
            if profile.settings.values().any(|setting| {
                [
                    setting.luminosity,
                    setting.contrast,
                    setting.nvidia_vibrance,
                ]
                .into_iter()
                .flatten()
                .any(|level| level > 100)
            }) {
                return Err(format!(
                    "Les réglages du profil « {} » doivent être entre 0 et 100 %",
                    profile.name
                ));
            }
        }

        self.schedules
            .iter()
            .filter(|(_, slots)| !slots.is_empty())
            .map(|(id, slots)| {
                let points = slots
                    .iter()
                    .map(ScheduleSlot::point)
                    .collect::<Result<Vec<_>, _>>()?;
                let schedule = BrightnessSchedule::new(points).map_err(|err| err.to_string())?;
                Ok((id.clone(), schedule))
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Setting {
    Brightness,
    Contrast,
    Vibrance,
}

impl Setting {
    const ALL: [Self; 3] = [Self::Brightness, Self::Contrast, Self::Vibrance];

    fn label(self) -> &'static str {
        match self {
            Self::Brightness => "Luminosité matérielle",
            Self::Contrast => "Contraste matériel",
            Self::Vibrance => "Éclat numérique NVIDIA",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Reading {
    level: Result<u8, String>,
    error: Option<String>,
    managed: bool,
}

impl Reading {
    fn new(level: Result<u8, String>) -> Self {
        Self {
            level,
            error: None,
            managed: false,
        }
    }

    fn value(&self) -> Option<u8> {
        self.level.as_ref().ok().copied()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScreenDisplay {
    pub stable_id: Option<String>,
    pub label: String,
    key: String,
    device: String,
    levels: [Reading; 3],
    nvidia_default: Option<u8>,
    inputs: Result<InputSources, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ScreenSnapshot {
    pub displays: Vec<ScreenDisplay>,
    pub active_profile: Option<String>,
    scan_error: Option<String>,
    action_result: Option<Result<String, String>>,
    loading: bool,
}

enum Command {
    Scan,
    Save(ScreenConfig),
    Apply {
        key: String,
        setting: Setting,
        percent: u8,
    },
    SwitchInput {
        key: String,
        source: InputSource,
        reported_only: bool,
    },
}

#[derive(Default)]
pub(crate) struct QuickScreens {
    open: BTreeSet<String>,
}

impl QuickScreens {
    fn is_open(&self, id: &str) -> bool {
        self.open.contains(id)
    }

    fn set_open(&mut self, id: &str, open: bool) {
        if open {
            self.open.insert(id.to_owned());
        } else {
            self.open.remove(id);
        }
    }
}

pub struct ScreenControl {
    draft: ScreenConfig,
    profile_filter: String,
    state: Arc<Mutex<ScreenSnapshot>>,
    last_view: ScreenSnapshot,
    sender: mpsc::Sender<Command>,
    panel: panel::Panel,
    worker_error: Option<String>,
}

impl ScreenControl {
    pub fn new(ctx: egui::Context) -> Self {
        let path = std::env::var_os("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join("Centre PC").join("ecrans.json"));
        let (draft, action_result) = match path.as_deref().map(load).transpose() {
            Ok(config) => (config.unwrap_or_default(), None),
            Err(error) => (ScreenConfig::default(), Some(Err(error))),
        };
        let initial = ScreenSnapshot {
            action_result,
            loading: true,
            ..Default::default()
        };
        let state = Arc::new(Mutex::new(initial.clone()));
        let (sender, receiver) = mpsc::channel();
        let worker_state = Arc::clone(&state);
        let config = draft.clone();
        let worker_error = std::thread::Builder::new()
            .name("centre-pc-ecrans".into())
            .spawn(move || {
                Worker::new(config, initial.action_result).run(receiver, worker_state, ctx, path)
            })
            .err()
            .map(|error| error.to_string());
        Self {
            draft,
            profile_filter: String::new(),
            state,
            last_view: ScreenSnapshot::default(),
            sender,
            panel: panel::Panel::default(),
            worker_error,
        }
    }

    pub fn show_screens(&mut self, ui: &mut egui::Ui) {
        self.refresh_view();
        ui.horizontal_wrapped(|ui| {
            if ui.button("Actualiser les écrans").clicked() {
                self.send(Command::Scan);
            }
            self.save_button(ui);
        });
        if let Some(error) = &self.last_view.scan_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if self.last_view.loading || self.last_view.displays.is_empty() {
            crate::theme::card(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(if self.last_view.loading {
                    "Détection des écrans…"
                } else {
                    "Les écrans connectés apparaîtront ici."
                });
            });
        }
        let sender = &self.sender;
        let mut service_stopped = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for display in &self.last_view.displays {
                ui.add_space(12.0);
                ui.push_id(&display.key, |ui| {
                    crate::theme::card(ui.style()).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if let Some((setting, percent)) = self.panel.show(ui, display) {
                            service_stopped |= sender
                                .send(Command::Apply {
                                    key: display.key.clone(),
                                    setting,
                                    percent,
                                })
                                .is_err();
                        }
                        ui.separator();
                        if let Some(source) = show_input(ui, display, false) {
                            service_stopped |= sender
                                .send(Command::SwitchInput {
                                    key: display.key.clone(),
                                    source,
                                    reported_only: false,
                                })
                                .is_err();
                        }
                        if let Some(id) = &display.stable_id {
                            ui.collapsing("Planning de luminosité", |ui| {
                                forms::schedule(ui, &mut self.draft, id)
                            });
                        } else {
                            ui.small(
                                "Planning indisponible · cet écran n’a pas d’identifiant unique",
                            );
                        }
                    });
                });
            }
        });
        if service_stopped {
            self.worker_error = Some("Le service des écrans s’est arrêté".into());
        }
    }

    pub(crate) fn show_quick(&mut self, ui: &mut egui::Ui, sections: &mut QuickScreens) {
        self.refresh_view();
        if let Some(profile) = &self.last_view.active_profile {
            ui.small(format!("Profil actif · {profile}"));
        }
        if let Some(error) = self
            .worker_error
            .as_ref()
            .or(self.last_view.scan_error.as_ref())
        {
            ui.colored_label(ui.visuals().error_fg_color, error);
        } else if let Some(result) = &self.last_view.action_result {
            match result {
                Ok(status) => {
                    ui.small(status);
                }
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            }
        }
        if self.last_view.loading {
            ui.label("Détection des écrans…");
        } else if self.last_view.displays.is_empty() {
            ui.label("Aucun écran actif détecté.");
        }

        let mut commands = Vec::new();
        for (index, display) in self.last_view.displays.iter().enumerate() {
            let number = display
                .device
                .rsplit_once("DISPLAY")
                .and_then(|(_, number)| number.parse::<u32>().ok())
                .unwrap_or(index as u32 + 1);
            let heading = format!("Écran {number} · {}", display.label);
            let Some(id) = &display.stable_id else {
                ui.label(heading);
                ui.small("Réglages indisponibles · identifiant de moniteur non unique");
                continue;
            };
            let mut open = sections.is_open(id);
            ui.push_id(id, |ui| {
                if ui
                    .selectable_label(open, format!("{} {heading}", if open { "-" } else { "+" }))
                    .clicked()
                {
                    open = !open;
                    sections.set_open(id, open);
                }
                if open {
                    ui.indent("quick-screen-settings", |ui| {
                        if let Some((setting, percent)) = self.panel.show_controls(ui, display) {
                            commands.push(Command::Apply {
                                key: id.clone(),
                                setting,
                                percent,
                            });
                        }
                        if let Some(source) = show_input(ui, display, true) {
                            commands.push(Command::SwitchInput {
                                key: id.clone(),
                                source,
                                reported_only: true,
                            });
                        }
                    });
                }
            });
        }
        for command in commands {
            self.send(command);
        }
    }

    pub fn show_profiles(&mut self, ui: &mut egui::Ui) {
        self.refresh_view();
        self.save_button(ui);
        ui.add(
            egui::TextEdit::singleline(&mut self.profile_filter)
                .hint_text("Rechercher un profil")
                .desired_width(220.0),
        );
        ui.add_space(8.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            crate::theme::card(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if forms::profiles(ui, &mut self.draft, &self.last_view, &self.profile_filter) {
                    self.profile_filter.clear();
                }
            });
        });
    }

    fn refresh_view(&mut self) {
        if let Ok(state) = self.state.try_lock() {
            self.last_view.clone_from(&state);
        }
    }

    fn save_button(&mut self, ui: &mut egui::Ui) {
        if crate::theme::primary_button(ui, "Enregistrer les plannings et profils").clicked() {
            self.send(Command::Save(self.draft.clone()));
        }
        if let Some(error) = &self.worker_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        } else if let Some(result) = &self.last_view.action_result {
            match result {
                Ok(message) => {
                    ui.small(message);
                }
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            }
        }
    }

    fn send(&mut self, command: Command) {
        if self.sender.send(command).is_err() {
            self.worker_error = Some("Le service des écrans s’est arrêté".into());
        }
    }
}

fn show_input(
    ui: &mut egui::Ui,
    display: &ScreenDisplay,
    reported_only: bool,
) -> Option<InputSource> {
    let inputs = match &display.inputs {
        Ok(inputs) if !inputs.choices.is_empty() => inputs,
        Ok(_) => {
            ui.small("Entrée vidéo · aucun port annoncé par cet écran");
            return None;
        }
        Err(error) => {
            ui.small(format!("Entrée vidéo indisponible · {error}"));
            return None;
        }
    };
    let choices: Vec<_> = inputs
        .choices
        .iter()
        .copied()
        .filter(|source| !reported_only || (inputs.reported && source.is_hdmi_or_displayport()))
        .collect();
    if choices.is_empty() {
        ui.small("Entrée vidéo · aucun port HDMI ou DisplayPort annoncé par cet écran");
        if let Some(current) = inputs.current {
            ui.small(format!("Entrée active · {}", current.label()));
        }
        return None;
    }
    let draft_id = ui.id().with("video-input-choice");
    let mut chosen = ui
        .data_mut(|data| data.get_temp::<InputSource>(draft_id))
        .filter(|source| choices.contains(source))
        .or(inputs.current.filter(|source| choices.contains(source)));
    let confirm_id = draft_id.with("confirm");
    let pending = ui
        .data_mut(|data| data.get_temp::<InputSource>(confirm_id))
        .filter(|source| choices.contains(source) && inputs.current != Some(*source));
    let apply = ui
        .add_enabled_ui(pending.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Entrée vidéo");
                egui::ComboBox::from_id_source(draft_id)
                    .selected_text(
                        chosen.map_or_else(|| "Choisir une entrée".into(), InputSource::label),
                    )
                    .show_ui(ui, |ui| {
                        for &source in &choices {
                            ui.selectable_value(&mut chosen, Some(source), source.label());
                        }
                    });
                ui.add_enabled(
                    chosen.is_some_and(|source| inputs.current != Some(source)),
                    egui::Button::new("Changer d’entrée"),
                )
                .clicked()
            })
            .inner
        })
        .inner;
    if let Some(current) = inputs.current {
        ui.small(format!("Entrée active · {}", current.label()));
    } else {
        ui.small("Entrée active inconnue");
    }
    if !inputs.reported {
        ui.small("Ports standards proposés · vérifie le port sur le moniteur");
    }
    let mut confirmed = None;
    let mut confirmation = pending.or_else(|| apply.then_some(chosen).flatten());
    if let Some(source) = confirmation {
        ui.add_space(8.0);
        crate::theme::compact_card(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.strong(format!("Passer sur {} ?", source.label()));
            ui.label("L’écran peut devenir noir si aucun appareil ne transmet d’image sur cette entrée. Tu pourras revenir en arrière avec les boutons de l’écran.");
            ui.horizontal_wrapped(|ui| {
                if crate::theme::primary_button(ui, "Changer d’entrée").clicked() {
                    confirmed = Some(source);
                    confirmation = None;
                }
                if ui.button("Annuler").clicked() {
                    confirmation = None;
                }
            });
        });
    }
    ui.data_mut(|data| {
        if let Some(source) = confirmation {
            data.insert_temp(confirm_id, source);
        } else {
            data.remove::<InputSource>(confirm_id);
        }
        if let Some(source) =
            chosen.filter(|source| confirmed.is_none() && inputs.current != Some(*source))
        {
            data.insert_temp(draft_id, source);
        } else {
            data.remove::<InputSource>(draft_id);
        }
    });
    confirmed
}

fn load(path: &Path) -> Result<ScreenConfig, String> {
    match std::fs::read(path) {
        Ok(data) => {
            let config: ScreenConfig =
                serde_json::from_slice(&data).map_err(|error| error.to_string())?;
            config.validated_schedules()?;
            Ok(config)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(ScreenConfig::default()),
        Err(error) => Err(format!("Lecture des réglages d’écran impossible · {error}")),
    }
}

struct Output {
    display: ScreenDisplay,
    monitor: Option<PhysicalMonitor>,
    nvidia: Option<NvidiaDisplay>,
}

impl Output {
    fn write(
        &mut self,
        setting: Setting,
        percent: u8,
        api: Result<&DigitalVibrance, &String>,
    ) -> Result<u8, String> {
        let display = &self.display;
        if let Some(id) = &display.stable_id {
            if display_ddc::stable_display_id(&display.device).as_ref() != Some(id) {
                return Err("La connexion de cet écran a changé. Actualise les écrans.".into());
            }
        }
        if setting == Setting::Vibrance {
            let driver = api.map_err(Clone::clone)?;
            let nvidia = self.nvidia.as_ref().ok_or("Sortie NVIDIA indisponible")?;
            return driver
                .set_percent(nvidia, percent)
                .map(|level| level.percent())
                .map_err(|error| error.to_string());
        }
        let monitor = self.monitor.as_ref().ok_or("Écran DDC/CI inaccessible")?;
        let level = match setting {
            Setting::Brightness => monitor
                .set_brightness(percent)
                .and_then(|()| monitor.brightness()),
            Setting::Contrast => monitor
                .set_contrast(percent)
                .and_then(|()| monitor.contrast()),
            Setting::Vibrance => unreachable!(),
        };
        level
            .map(|level| level.percent())
            .map_err(|error| error.to_string())
    }
}

#[derive(Default)]
struct AutomaticLevel {
    saved: Override,
    applied: Option<(u8, u8)>,
    retry: Option<Instant>,
}

struct Worker {
    config: ScreenConfig,
    outputs: Vec<Output>,
    driver: Result<DigitalVibrance, String>,
    controls: BTreeMap<String, BrightnessControl>,
    automation: BTreeMap<String, [AutomaticLevel; 3]>,
    system: Option<System>,
    scan_error: Option<String>,
    action_result: Option<Result<String, String>>,
    active_profile: Option<String>,
}

impl Worker {
    fn new(config: ScreenConfig, action_result: Option<Result<String, String>>) -> Self {
        let controls = config
            .validated_schedules()
            .unwrap_or_default()
            .into_iter()
            .map(|(id, schedule)| (id, BrightnessControl::new(schedule)))
            .collect();
        Self {
            config,
            outputs: Vec::new(),
            driver: DigitalVibrance::load().map_err(|error| error.to_string()),
            controls,
            automation: BTreeMap::new(),
            system: System::new().ok(),
            scan_error: None,
            action_result,
            active_profile: None,
        }
    }

    fn run(
        mut self,
        inbox: mpsc::Receiver<Command>,
        state: Arc<Mutex<ScreenSnapshot>>,
        ctx: egui::Context,
        path: Option<PathBuf>,
    ) {
        self.scan(true);
        let mut next_scan = Instant::now() + RESCAN;
        let mut next_tick = Instant::now();
        loop {
            if Instant::now() >= next_tick {
                if Instant::now() >= next_scan {
                    self.scan(false);
                    next_scan = Instant::now() + RESCAN;
                }
                self.tick();
                self.publish(&state, &ctx);
                next_tick = Instant::now() + TICK;
            }
            let cmd = match inbox.recv_timeout(next_tick.saturating_duration_since(Instant::now()))
            {
                Ok(cmd) => cmd,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            match cmd {
                Command::Scan => {
                    self.scan(true);
                    next_scan = Instant::now() + RESCAN;
                    next_tick = Instant::now();
                }
                Command::Save(config) => {
                    self.action_result = Some(self.save(config, path.as_deref()));
                    next_tick = Instant::now();
                }
                Command::Apply {
                    key,
                    setting,
                    percent,
                } => {
                    if self.outputs.iter().any(|output| {
                        output.display.key == key && output.display.stable_id.is_none()
                    }) {
                        self.scan(false);
                        next_scan = Instant::now() + RESCAN;
                    }
                    self.tick();
                    self.action_result = Some(self.apply(&key, setting, percent));
                    self.publish(&state, &ctx);
                }
                Command::SwitchInput {
                    key,
                    source,
                    reported_only,
                } => {
                    self.action_result = Some(self.switch_input(&key, source, reported_only));
                    next_scan = Instant::now() + TICK;
                    self.publish(&state, &ctx);
                }
            }
        }
    }

    fn scan(&mut self, refresh_capabilities: bool) {
        let previous = if refresh_capabilities {
            &[][..]
        } else {
            &self.outputs
        };
        match scan_outputs(self.driver.as_ref(), previous) {
            Ok(outputs) => {
                self.outputs = outputs;
                self.scan_error = None;
            }
            Err(error) => {
                self.outputs.clear();
                self.scan_error = Some(error);
            }
        }
    }

    fn save(&mut self, config: ScreenConfig, path: Option<&Path>) -> Result<String, String> {
        let schedules = config.validated_schedules()?;
        save_settings(
            path.ok_or("Dossier de réglages Windows indisponible")?,
            &config,
        )
        .map_err(|error| error.to_string())?;
        self.controls = schedules
            .into_iter()
            .map(|(id, schedule)| {
                let unchanged = self.config.schedules.get(&id) == config.schedules.get(&id);
                let control = self
                    .controls
                    .remove(&id)
                    .filter(|_| unchanged)
                    .unwrap_or_else(|| BrightnessControl::new(schedule));
                (id, control)
            })
            .collect();
        self.config = config;
        Ok("Plannings et profils enregistrés".into())
    }

    fn tick(&mut self) {
        let active = if self.config.profiles.is_empty() {
            None
        } else if let Some(system) = &mut self.system {
            system.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::nothing(),
            );
            let paths: Vec<_> = system
                .processes()
                .values()
                .map(|process| PathBuf::from(process.name()))
                .collect();
            select_profile(&paths, &self.config.profiles)
        } else {
            None
        };
        let profile = active.as_ref().and_then(|name| {
            self.config
                .profiles
                .iter()
                .find(|profile| &profile.name == name)
        });
        self.active_profile = active.clone();

        let time = unsafe { GetLocalTime() };
        let Ok(local_time) =
            TimeOfDay::new(time.wHour as u8, time.wMinute as u8, time.wSecond as u8)
        else {
            return;
        };
        let now = Instant::now();
        for output in &mut self.outputs {
            let Some(id) = output.display.stable_id.as_ref() else {
                continue;
            };
            let settings = profile.and_then(|profile| profile.settings_for(id));
            let override_levels = settings
                .map(|setting| {
                    [
                        setting.luminosity,
                        setting.contrast,
                        setting.nvidia_vibrance,
                    ]
                })
                .unwrap_or_default();
            let schedule = self.controls.get_mut(id).map(|control| {
                let _ = control.set_profile(
                    override_levels[0],
                    output.display.levels[0].value(),
                    now,
                    RESUME,
                );
                control.level_at(local_time, now)
            });
            let automation = self.automation.entry(id.clone()).or_default();
            for setting in Setting::ALL {
                let i = setting as usize;
                let auto = &mut automation[i];
                let planned = if setting == Setting::Brightness {
                    schedule
                } else {
                    None
                };
                let level = &mut output.display.levels[i];
                let current = level.value();
                let desired = auto.saved.target(override_levels[i], planned, current);
                level.managed =
                    override_levels[i].is_some() || planned.is_some() || desired.is_some();
                let Some(desired) = desired else {
                    auto.applied = None;
                    continue;
                };
                let applied = auto.applied.is_some_and(|(requested, observed)| {
                    requested == desired && Some(observed) == current
                });
                if applied || current == Some(desired) {
                    auto.saved.confirm(override_levels[i].is_none());
                    continue;
                }
                if auto.retry.is_some_and(|deadline| deadline > now) {
                    continue;
                }
                let result = output.write(setting, desired, self.driver.as_ref());
                let level = &mut output.display.levels[i];
                match result {
                    Ok(actual) => {
                        level.level = Ok(actual);
                        level.error = None;
                        auto.applied = Some((desired, actual));
                        auto.retry = None;
                        auto.saved.confirm(override_levels[i].is_none());
                    }
                    Err(error) => {
                        level.error = Some(error);
                        auto.retry = Some(now + RESCAN);
                    }
                }
            }
        }
    }

    fn apply(&mut self, key: &str, setting: Setting, percent: u8) -> Result<String, String> {
        let output = self
            .outputs
            .iter_mut()
            .find(|output| output.display.key == key)
            .ok_or("Cet écran n’est plus connecté")?;
        if output.display.levels[setting as usize].managed {
            return Err("Ce réglage est piloté par un planning ou un profil actif".into());
        }
        let actual = output.write(setting, percent, self.driver.as_ref())?;
        output.display.levels[setting as usize] = Reading::new(Ok(actual));
        Ok(format!(
            "{} · {} % sur {}",
            setting.label(),
            actual,
            output.display.label
        ))
    }

    fn switch_input(
        &mut self,
        key: &str,
        source: InputSource,
        reported_only: bool,
    ) -> Result<String, String> {
        let output = self
            .outputs
            .iter_mut()
            .find(|output| output.display.stable_id.as_deref() == Some(key))
            .ok_or("Cet écran n’est plus identifié. Actualise les écrans.")?;
        let display = &mut output.display;
        let inputs = display.inputs.as_mut().map_err(|error| error.clone())?;
        let monitor = output.monitor.as_ref().ok_or("Écran DDC/CI inaccessible")?;
        if !inputs.choices.contains(&source)
            || (reported_only && (!inputs.reported || !source.is_hdmi_or_displayport()))
        {
            return Err("Cette entrée n’est plus proposée pour cet écran".into());
        }
        if display_ddc::stable_display_id(&display.device).as_deref() != Some(key) {
            return Err("La connexion de cet écran a changé. Actualise les écrans.".into());
        }
        let name = &display.label;
        let label = source.label();
        if inputs.current == Some(source) {
            return Ok(format!("{name} · {label} est déjà active"));
        }
        monitor.set_input_source(source).map_err(|error| {
            format!("{name} · commande {label} non confirmée par Windows ({error})")
        })?;
        inputs.current = None;
        Ok(format!("{name} · commande envoyée pour {label}"))
    }

    fn publish(&self, state: &Mutex<ScreenSnapshot>, ctx: &egui::Context) {
        let latest = ScreenSnapshot {
            displays: self
                .outputs
                .iter()
                .map(|output| output.display.clone())
                .collect(),
            scan_error: self.scan_error.clone(),
            action_result: self.action_result.clone(),
            active_profile: self.active_profile.clone(),
            loading: false,
        };
        if let Ok(mut previous) = state.lock() {
            if *previous != latest {
                *previous = latest;
                drop(previous);
                ctx.request_repaint();
            }
        }
    }
}

fn scan_outputs(
    api: Result<&DigitalVibrance, &String>,
    previous: &[Output],
) -> Result<Vec<Output>, String> {
    let scan = display_ddc::connected_monitors().map_err(|error| error.to_string())?;
    let mut groups = BTreeMap::<String, Vec<PhysicalMonitor>>::new();
    for monitor in scan.monitors {
        groups
            .entry(monitor.display_device().into())
            .or_default()
            .push(monitor);
    }
    let unavailable: BTreeMap<_, _> = scan
        .unavailable
        .into_iter()
        .map(|display| (display.display_device.clone(), display))
        .collect();
    for device in unavailable.keys() {
        groups.entry(device.clone()).or_default();
    }

    let mut outputs = Vec::new();
    let mut nvidia_ids = BTreeMap::new();
    for (device, mut monitors) in groups {
        let ambiguous = monitors.len() > 1;
        let missing = unavailable.get(&device);
        let monitor = (!ambiguous).then(|| monitors.pop()).flatten();
        let stable_id = monitor
            .as_ref()
            .and_then(PhysicalMonitor::stable_id)
            .or_else(|| missing.and_then(|display| display.stable_id()))
            .map(str::to_owned);
        let label = monitor
            .as_ref()
            .map(|monitor| monitor.description())
            .or_else(|| missing.map(|display| display.description()))
            .filter(|label| !label.is_empty())
            .unwrap_or(&device)
            .to_owned();
        let key = stable_id
            .clone()
            .unwrap_or_else(|| format!("session:{device}:{label}"));
        let no_ddc = || {
            if ambiguous {
                "Plusieurs moniteurs partagent cette sortie Windows".into()
            } else {
                missing.map_or_else(
                    || "Moniteur DDC/CI inaccessible".into(),
                    |entry| entry.error.to_string(),
                )
            }
        };
        let read = |read: fn(&PhysicalMonitor) -> std::io::Result<_>| {
            monitor
                .as_ref()
                .ok_or_else(no_ddc)
                .and_then(|monitor| read(monitor).map_err(|error| error.to_string()))
                .map(display_ddc::MonitorLevel::percent)
        };
        let brightness = read(PhysicalMonitor::brightness);
        let contrast = read(PhysicalMonitor::contrast);
        let inputs = monitor.as_ref().ok_or_else(no_ddc).and_then(|monitor| {
            if stable_id.is_none() {
                return Err("identifiant de moniteur non unique".into());
            }
            let cached = previous
                .iter()
                .find(|output| output.display.key == key)
                .and_then(|output| output.display.inputs.as_ref().ok());
            if let Some(cached) = cached {
                let mut inputs = cached.clone();
                inputs.current = monitor.input_source().ok();
                Ok(inputs)
            } else {
                monitor.input_sources().map_err(|error| error.to_string())
            }
        });
        let mut nvidia = None;
        let mut nvidia_default = None;
        let vibrance = if ambiguous {
            Err(no_ddc())
        } else {
            api.map_err(Clone::clone).and_then(|api| {
                let found = api.display(&device).map_err(|error| error.to_string())?;
                *nvidia_ids.entry(found.session_id()).or_insert(0_u32) += 1;
                let level = api.read(&found).map_err(|error| error.to_string())?;
                nvidia_default = Some(level.default_percent());
                nvidia = Some(found);
                Ok(level.percent())
            })
        };
        let levels = [brightness, contrast, vibrance].map(Reading::new);
        outputs.push(Output {
            display: ScreenDisplay {
                key,
                stable_id,
                label,
                device,
                levels,
                nvidia_default,
                inputs,
            },
            monitor,
            nvidia,
        });
    }
    for output in &mut outputs {
        if output
            .nvidia
            .as_ref()
            .is_some_and(|display| nvidia_ids[&display.session_id()] > 1)
        {
            output.nvidia = None;
            output.display.nvidia_default = None;
            output.display.levels[Setting::Vibrance as usize] = Reading::new(Err(
                "Cette sortie NVIDIA est partagée par plusieurs écrans".into(),
            ));
        }
    }
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen_profiles::MonitorSetting;

    #[test]
    fn quick_screen_sections_follow_monitor_ids_across_reordering() {
        let mut sections = QuickScreens::default();
        sections.set_open("mon-1", true);
        sections.set_open("mon-2", true);
        sections.set_open("mon-3", true);
        sections.set_open("mon-2", false);
        assert_eq!(
            ["mon-3", "mon-2", "mon-1"].map(|id| sections.is_open(id)),
            [true, false, true]
        );
    }

    #[test]
    fn configured_hours_apply_only_to_their_monitor() {
        let config = ScreenConfig {
            schedules: BTreeMap::from([
                (
                    "monitor-a".into(),
                    vec![ScheduleSlot {
                        brightness: 35,
                        ..Default::default()
                    }],
                ),
                (
                    "monitor-b".into(),
                    vec![ScheduleSlot {
                        brightness: 70,
                        ..Default::default()
                    }],
                ),
            ]),
            ..Default::default()
        };
        let schedules = config.validated_schedules().unwrap();
        let noon = TimeOfDay::new(12, 0, 0).unwrap();
        assert_eq!(schedules["monitor-a"].level_at(noon), 35);
        assert_eq!(schedules["monitor-b"].level_at(noon), 70);
        assert!(!schedules.contains_key("monitor-c"));
    }

    #[test]
    fn invalid_imported_levels_cannot_reach_the_worker() {
        let config = ScreenConfig {
            profiles: vec![ScreenProfile {
                name: "Jeu".into(),
                executables: vec!["jeu.exe".into()],
                settings: BTreeMap::from([(
                    "monitor-a".into(),
                    MonitorSetting {
                        luminosity: Some(101),
                        ..Default::default()
                    },
                )]),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(config.validated_schedules().is_err());
    }
}
