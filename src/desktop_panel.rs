//! Connects the notification area to the main window and to the quick mixer.

use std::mem::size_of;
use std::path::PathBuf;
use std::time::Duration;

use egui::{Context, IconData, Ui, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};

use crate::audio_mixer::AudioMixer;
use crate::reticle_editor::save_settings;
use crate::speaker_click::SpeakerClick;
use crate::tray::{self, Tray, TrayAction};

const MIXER_TITLE: &str = "Centre PC · Mélangeur audio";
const MIXER_SIZE: egui::Vec2 = egui::vec2(460.0, 430.0);

#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Preferences {
    windows_speaker: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            windows_speaker: true,
        }
    }
}

pub struct DesktopPanel {
    tray: Result<Tray, String>,
    speaker: Option<Result<SpeakerClick, String>>,
    preferences: Preferences,
    storage: Option<PathBuf>,
    storage_error: Option<String>,
    mixer: Option<Popup>,
    quitting: bool,
}

struct Popup {
    builder: ViewportBuilder,
    focus: bool,
}

pub fn app_icon() -> IconData {
    tray::app_icon()
}

impl DesktopPanel {
    pub fn new(ctx: &Context) -> Self {
        let storage = std::env::var_os("LOCALAPPDATA").map(|base| {
            PathBuf::from(base)
                .join("Centre PC")
                .join("notification.json")
        });
        let preferences: Preferences = storage
            .as_ref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let speaker = preferences
            .windows_speaker
            .then(|| SpeakerClick::new(ctx.clone()));
        Self {
            tray: Tray::new(ctx.clone()),
            speaker,
            preferences,
            storage,
            storage_error: None,
            mixer: None,
            quitting: false,
        }
    }

    pub fn update(&mut self, ctx: &Context) {
        while let Some(action) = self.tray.as_ref().ok().and_then(Tray::try_action) {
            match action {
                TrayAction::OpenMain => {
                    self.mixer = None;
                    for command in [
                        ViewportCommand::Visible(true),
                        ViewportCommand::Minimized(false),
                        ViewportCommand::Maximized(true),
                        ViewportCommand::Focus,
                    ] {
                        ctx.send_viewport_cmd_to(ViewportId::ROOT, command);
                    }
                }
                TrayAction::OpenMixer { anchor } => self.open_mixer(ctx, anchor),
                TrayAction::Quit => {
                    self.quitting = true;
                    self.mixer = None;
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
                    return;
                }
            }
        }
        let anchor = self
            .speaker
            .as_ref()
            .and_then(|service| service.as_ref().ok())
            .and_then(SpeakerClick::try_anchor);
        if let Some(anchor) = anchor {
            self.open_mixer(ctx, anchor);
        }

        if !self.quitting
            && self.tray.as_ref().is_ok_and(Tray::active)
            && ctx.input(|input| input.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn open_mixer(&mut self, ctx: &Context, anchor: [i32; 2]) {
        let mut builder = ViewportBuilder::default()
            .with_title(MIXER_TITLE)
            .with_icon(app_icon())
            .with_inner_size(MIXER_SIZE)
            .with_min_inner_size([340.0, 200.0])
            .with_minimize_button(false)
            .with_maximize_button(false)
            .with_always_on_top();
        if let Some(area) = work_area(anchor) {
            builder = builder.with_position(mixer_position(area, anchor, ctx.pixels_per_point()));
        }
        self.mixer = Some(Popup {
            builder,
            focus: true,
        });
    }

    pub fn show_mixer(&mut self, ctx: &Context, audio: &mut AudioMixer) {
        let Some(popup) = &mut self.mixer else { return };
        let focus = std::mem::take(&mut popup.focus);
        let id = ViewportId::from_hash_of("centre-pc-notification-mixer");
        let closed = ctx.show_viewport_immediate(id, popup.builder.clone(), |ctx, class| {
            if class == ViewportClass::Embedded {
                let mut open = true;
                egui::Window::new("Mélangeur audio")
                    .open(&mut open)
                    .show(ctx, |ui| audio.show(ui));
                return !open;
            }
            if focus {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            if ctx.input(|input| {
                input.viewport().close_requested() || input.key_pressed(egui::Key::Escape)
            }) {
                return true;
            }
            egui::CentralPanel::default().show(ctx, |ui| audio.show(ui));
            ctx.request_repaint_after(Duration::from_millis(450));
            false
        });
        if closed {
            self.mixer = None;
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    pub fn show_settings(&mut self, ui: &mut Ui) {
        ui.strong("Zone de notification");
        if let Err(error) = &self.tray {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if ui
            .checkbox(
                &mut self.preferences.windows_speaker,
                "Ouvrir le mélangeur avec l’icône de volume Windows",
            )
            .changed()
        {
            self.speaker = self
                .preferences
                .windows_speaker
                .then(|| SpeakerClick::new(ui.ctx().clone()));
            self.storage_error = self
                .storage
                .as_ref()
                .and_then(|path| save_settings(path, &self.preferences).err())
                .map(|error| error.to_string());
        }
        match &self.speaker {
            Some(Ok(service)) if service.detected() => {
                ui.small("Icône de volume détectée");
            }
            Some(Ok(_)) => {
                ui.small("Icône de volume introuvable pour le moment");
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
            Some(Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            None => {}
        }
        if let Some(error) = &self.storage_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.small("Win + A ouvre les paramètres rapides Windows.");
    }
}

fn work_area([x, y]: [i32; 2]) -> Option<RECT> {
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info.rcWork)
}

fn mixer_position(area: RECT, [x, y]: [i32; 2], scale: f32) -> egui::Pos2 {
    let width = MIXER_SIZE.x * scale;
    let height = (MIXER_SIZE.y + 42.0) * scale;
    let left = area.left as f32;
    let top = area.top as f32;
    let right = (area.right as f32 - width).max(left);
    let bottom = (area.bottom as f32 - height).max(top);
    egui::pos2(
        (x as f32 - width + 15.0 * scale).clamp(left, right) / scale,
        (y as f32 - height).clamp(top, bottom) / scale,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_stays_in_the_work_area_of_a_secondary_monitor() {
        let area = RECT {
            left: -1600,
            top: -40,
            right: 0,
            bottom: 900,
        };
        assert_eq!(
            mixer_position(area, [-10, 930], 1.0),
            egui::pos2(-460.0, 428.0)
        );
    }
}
