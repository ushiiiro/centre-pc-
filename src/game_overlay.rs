//! Réglages, aperçu et orchestration de l’affichage en jeu.

use egui::{text::LayoutJob, Color32, FontId, Rect, TextFormat, Ui};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::native_overlay::{self, HudLine, Layers, Target, HUD_SEPARATOR};
use crate::presentmon::Capture;
use crate::reticle_editor::{save_settings, ReticleSettings};

const LABELS: [&str; 7] = [
    "FPS",
    "Température CPU",
    "Température GPU",
    "Charge CPU",
    "Charge GPU",
    "RAM",
    "VRAM",
];

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
struct HudColors {
    label: [u8; 3],
    value: [u8; 3],
}

impl Default for HudColors {
    fn default() -> Self {
        Self {
            label: [255; 3],
            value: [255; 3],
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
struct HudSettings {
    metrics: [bool; LABELS.len()],
    colors: [HudColors; LABELS.len()],
    position: [f32; 2],
    size: u16,
    opacity: u8,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            metrics: [true; LABELS.len()],
            colors: [HudColors::default(); LABELS.len()],
            position: [0.03, 0.05],
            size: 100,
            opacity: 95,
        }
    }
}

#[derive(Default)]
pub struct Telemetry {
    pub cpu: Option<f32>,
    pub gpu: Option<u32>,
    pub cpu_temperature: Option<f32>,
    pub gpu_temperature: Option<u32>,
    pub ram: Option<(u64, u64)>,
    pub vram: Option<(u64, u64)>,
}

pub struct OverlaySwitches {
    pub overlay: bool,
    pub performance: bool,
    pub reticle: bool,
}

impl Default for OverlaySwitches {
    fn default() -> Self {
        Self {
            overlay: true,
            performance: true,
            reticle: true,
        }
    }
}

impl OverlaySwitches {
    pub fn active_layers(&self) -> (bool, bool) {
        (
            self.overlay && self.performance,
            self.overlay && self.reticle,
        )
    }
}

fn rows(settings: &HudSettings, telemetry: &Telemetry, fps: Option<f64>) -> Vec<HudLine> {
    let value = |value: Option<String>| value.unwrap_or_else(|| "Indisponible".to_string());
    let memory = |value: (u64, u64)| {
        format!(
            "{:.1} / {:.1} Gio",
            value.0 as f64 / 1_073_741_824.0,
            value.1 as f64 / 1_073_741_824.0
        )
    };
    let values = [
        fps.map(|v| format!("{v:.0}")),
        telemetry.cpu_temperature.map(|v| format!("{v:.0} °C")),
        telemetry.gpu_temperature.map(|v| format!("{v} °C")),
        telemetry.cpu.map(|v| format!("{v:.0} %")),
        telemetry.gpu.map(|v| format!("{v} %")),
        telemetry.ram.map(memory),
        telemetry.vram.map(memory),
    ];
    LABELS
        .into_iter()
        .zip(values)
        .enumerate()
        .filter_map(|(index, (label, sample))| {
            settings.metrics[index].then(|| HudLine {
                label,
                value: value(sample),
                label_color: settings.colors[index].label,
                value_color: settings.colors[index].value,
            })
        })
        .collect()
}

pub struct GameOverlay {
    settings: HudSettings,
    storage: Option<PathBuf>,
    windows: Vec<Target>,
    selected: Option<usize>,
    loaded_windows: bool,
    layers: Option<Layers>,
    capture: Option<Capture>,
    stopping_captures: Vec<JoinHandle<()>>,
    capture_error: Option<String>,
    overlay_error: Option<String>,
    notice: Option<String>,
    focused: bool,
}

impl Default for GameOverlay {
    fn default() -> Self {
        let storage = std::env::var_os("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join("Centre PC").join("overlay.json"));
        let mut settings: HudSettings = storage
            .as_ref()
            .and_then(|path| fs::read(path).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        settings.opacity = settings.opacity.min(100);
        settings.size = settings.size.clamp(50, 200);
        for value in &mut settings.position {
            *value = bounded_position(*value);
        }
        Self {
            settings,
            storage,
            windows: Vec::new(),
            selected: None,
            loaded_windows: false,
            layers: None,
            capture: None,
            stopping_captures: Vec::new(),
            capture_error: None,
            overlay_error: None,
            notice: None,
            focused: false,
        }
    }
}

impl GameOverlay {
    fn stop_capture(&mut self) {
        self.stopping_captures
            .retain(|worker| !worker.is_finished());
        if let Some(capture) = self.capture.take() {
            self.stopping_captures.push(capture.stop());
        }
        self.capture_error = None;
    }

    pub fn fps(&self) -> Option<f64> {
        self.capture.as_ref().and_then(Capture::fps)
    }

    pub fn update(
        &mut self,
        ctx: &egui::Context,
        hud_enabled: bool,
        reticle_enabled: bool,
        reticle: &ReticleSettings,
        telemetry: &Telemetry,
        schedule_repaint: bool,
    ) {
        let target = self
            .selected
            .and_then(|selected| self.windows.get(selected));
        let stop_capture = !hud_enabled
            || !self.settings.metrics[0]
            || target.is_none_or(|target| !target.is_open());
        let frame = target.and_then(Target::focused_frame);
        let target_pid = target.map(|target| target.pid);
        if stop_capture {
            self.stop_capture();
        }
        self.focused = frame.is_some();
        if schedule_repaint && target_pid.is_some() && (hud_enabled || reticle_enabled) {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        let Some(frame) = frame.filter(|_| hud_enabled || reticle_enabled) else {
            if let Some(layers) = &mut self.layers {
                layers.hide();
            }
            return;
        };
        if hud_enabled
            && self.settings.metrics[0]
            && self.capture.is_none()
            && self.capture_error.is_none()
        {
            if let Some(pid) = target_pid {
                match Capture::start(pid) {
                    Ok(capture) => self.capture = Some(capture),
                    Err(error) => self.capture_error = Some(error),
                }
            }
        }
        if let Some(problem) = self.capture.as_ref().and_then(Capture::problem) {
            self.capture_error = Some(problem);
        }

        if self.layers.is_none() {
            match Layers::new() {
                Ok(layers) => self.layers = Some(layers),
                Err(error) => {
                    self.overlay_error = Some(error.to_string());
                    return;
                }
            }
        }
        let fps = self.fps();
        let Some(layers) = &mut self.layers else {
            return;
        };
        let hud = if hud_enabled {
            layers.hud(
                frame,
                rows(&self.settings, telemetry, fps),
                self.settings.position,
                self.settings.size,
                self.settings.opacity,
            )
        } else {
            layers.hide_hud();
            Ok(())
        };
        let cross = if reticle_enabled {
            layers.reticle(frame, reticle)
        } else {
            layers.hide_reticle();
            Ok(())
        };
        self.overlay_error = hud.and(cross).err().map(|error| error.to_string());
    }

    pub fn show(&mut self, ui: &mut Ui, telemetry: &Telemetry) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            crate::theme::card(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.strong("Fenêtre du jeu");
                ui.weak("Choisis un jeu ouvert en mode fenêtré ou sans bordure.");
                self.show_target(ui);
            });
            ui.add_space(12.0);
            crate::theme::card(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.strong("Mesures à afficher");
                ui.horizontal_wrapped(|ui| {
                    for (enabled, label) in self.settings.metrics.iter_mut().zip(LABELS) {
                        ui.checkbox(enabled, label);
                    }
                });
                if self.settings.metrics.contains(&true) {
                    self.show_colors(ui);
                }
            });
            ui.add_space(12.0);
            crate::theme::card(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.strong("Position et aspect");
                ui.weak("Glisse l’affichage pour changer sa position.");
                self.preview(ui, telemetry);
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::Slider::new(&mut self.settings.size, 50..=200)
                            .suffix(" %")
                            .text("Taille de l’affichage"),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.settings.opacity, 0..=100)
                            .suffix(" %")
                            .text("Opacité"),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    for (coordinate, axis) in self.settings.position.iter_mut().zip(["X", "Y"]) {
                        let mut percent = *coordinate * 100.0;
                        if ui
                            .add(
                                egui::DragValue::new(&mut percent)
                                    .prefix(format!("{axis} "))
                                    .suffix(" %")
                                    .fixed_decimals(1)
                                    .clamp_range(0.0..=100.0)
                                    .speed(0.2),
                            )
                            .changed()
                        {
                            *coordinate = bounded_position(percent / 100.0);
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::primary_button(ui, "Enregistrer la superposition").clicked() {
                        self.notice = Some(match self.storage.as_deref() {
                            Some(path) => save_settings(path, &self.settings)
                                .map(|()| "Réglages enregistrés".to_string())
                                .unwrap_or_else(|error| {
                                    format!("Enregistrement impossible · {error}")
                                }),
                            None => "Dossier de réglages Windows indisponible".into(),
                        });
                    }
                    if ui.button("Rétablir la position").clicked() {
                        self.settings.position = HudSettings::default().position;
                    }
                });
                if let Some(notice) = &self.notice {
                    ui.small(notice);
                }
            });
        });
    }

    fn show_colors(&mut self, ui: &mut Ui) {
        ui.collapsing("Couleurs des indicateurs", |ui| {
            egui::Grid::new("hud_colors").striped(true).show(ui, |ui| {
                ui.label("Indicateur");
                ui.label("Libellé");
                ui.label("Valeur");
                ui.end_row();
                for (index, label) in LABELS.into_iter().enumerate() {
                    if self.settings.metrics[index] {
                        let colors = &mut self.settings.colors[index];
                        ui.label(label);
                        ui.push_id(label, |ui| {
                            ui.color_edit_button_srgb(&mut colors.label)
                                .on_hover_text(format!("Couleur du libellé · {label}"));
                        });
                        ui.push_id((label, "value"), |ui| {
                            ui.color_edit_button_srgb(&mut colors.value)
                                .on_hover_text(format!("Couleur de la valeur · {label}"));
                        });
                        ui.end_row();
                    }
                }
            });
        });
    }

    fn show_target(&mut self, ui: &mut Ui) {
        if ui.button("Actualiser les fenêtres").clicked() || !self.loaded_windows {
            self.loaded_windows = true;
            let previous = self
                .selected
                .and_then(|index| self.windows.get(index))
                .cloned();
            match native_overlay::windows() {
                Ok(windows) => {
                    self.selected = previous.and_then(|target| {
                        windows
                            .iter()
                            .position(|window| window.same_window(&target))
                    });
                    self.windows = windows;
                }
                Err(error) => self.overlay_error = Some(error.to_string()),
            }
        }
        let old = self.selected;
        let label = self
            .selected
            .and_then(|index| self.windows.get(index))
            .map_or("Choisir une fenêtre", |window| window.title.as_str());
        egui::ComboBox::from_id_source("overlay-target")
            .selected_text(short_window_title(label))
            .width(220.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.selected, None, "Aucune");
                for (index, window) in self.windows.iter().enumerate() {
                    ui.selectable_value(
                        &mut self.selected,
                        Some(index),
                        format!("{} · PID {}", short_window_title(&window.title), window.pid),
                    )
                    .on_hover_text(&window.title);
                }
            })
            .response
            .on_hover_text(label);
        if self.selected != old {
            self.stop_capture();
        }
        if let Some(window) = self.selected.and_then(|index| self.windows.get(index)) {
            ui.small(if self.focused {
                "Affichage en cours"
            } else if window.is_open() {
                "Affichage quand le jeu passe au premier plan"
            } else {
                "Fenêtre fermée · actualise les fenêtres"
            });
        }
        if let Some(error) = &self.overlay_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(error) = &self.capture_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            if ui.button("Relancer la mesure des FPS").clicked() {
                self.stop_capture();
            }
        }
    }

    fn preview(&mut self, ui: &mut Ui, telemetry: &Telemetry) {
        let width = ui.available_width().clamp(0.0, 620.0);
        let (response, painter) = ui.allocate_painter(
            egui::vec2(width, width * 9.0 / 16.0),
            egui::Sense::click_and_drag(),
        );
        let frame = response.rect;
        let visuals = ui.visuals();
        painter.rect(frame, 8.0, visuals.extreme_bg_color, visuals.window_stroke);
        let grid = visuals.window_stroke;
        for line in 1..8 {
            painter.vline(
                egui::lerp(frame.x_range(), line as f32 / 8.0),
                frame.y_range(),
                grid,
            );
        }
        for line in 1..4 {
            painter.hline(
                frame.x_range(),
                egui::lerp(frame.y_range(), line as f32 / 4.0),
                grid,
            );
        }
        let rows = rows(&self.settings, telemetry, self.fps());
        if rows.is_empty() || self.settings.opacity == 0 {
            return;
        }
        let font = (12.0 * f32::from(self.settings.size) / 100.0).max(8.0);
        let line_height = font + 4.0;
        let extent = egui::vec2(
            (font * 17.0).min(frame.width()),
            (12.0 + line_height * rows.len() as f32).min(frame.height()),
        );
        let travel = frame.size() - extent;
        if let Some(pointer) = response
            .interact_pointer_pos()
            .filter(|_| response.clicked() || response.dragged())
        {
            let position = pointer - frame.min - extent * 0.5;
            if travel.x > 0.0 {
                self.settings.position[0] = bounded_position(position.x / travel.x);
            }
            if travel.y > 0.0 {
                self.settings.position[1] = bounded_position(position.y / travel.y);
            }
        }
        let start = frame.min
            + egui::vec2(
                travel.x * self.settings.position[0],
                travel.y * self.settings.position[1],
            );
        let background = ((f32::from(self.settings.opacity) / 100.0) * 225.0).round() as u8;
        let foreground = ((f32::from(self.settings.opacity) / 100.0) * 255.0).round() as u8;
        let panel = Rect::from_min_size(start, extent);
        let painter = painter.with_clip_rect(panel);
        painter.rect_filled(
            panel,
            5.0,
            Color32::from_rgba_unmultiplied(18, 23, 33, background),
        );
        let text_format = |[r, g, b]: [u8; 3]| {
            TextFormat::simple(
                FontId::proportional(font),
                Color32::from_rgba_unmultiplied(r, g, b, foreground),
            )
        };
        for (index, row) in rows.iter().enumerate() {
            let mut job = LayoutJob::default();
            job.append(row.label, 0.0, text_format(row.label_color));
            job.append(HUD_SEPARATOR, 0.0, text_format(row.label_color));
            job.append(&row.value, 0.0, text_format(row.value_color));
            let galley = painter.fonts(|fonts| fonts.layout_job(job));
            painter.galley(
                start + egui::vec2(8.0, 6.0 + index as f32 * line_height),
                galley,
            );
        }
    }
}

impl Drop for GameOverlay {
    fn drop(&mut self) {
        // Let workers launch ETW session cleanup before the app exits.
        self.stop_capture();
        for worker in self.stopping_captures.drain(..) {
            let _ = worker.join();
        }
    }
}

fn short_window_title(title: &str) -> String {
    let mut characters = title.chars();
    let mut visible: String = characters.by_ref().take(32).collect();
    if characters.next().is_some() {
        visible.push('…');
    }
    visible
}

fn bounded_position(position: f32) -> f32 {
    if position.is_finite() {
        position.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabling_the_overlay_preserves_both_layer_preferences() {
        let mut switches = OverlaySwitches {
            overlay: true,
            performance: false,
            reticle: true,
        };
        assert_eq!(switches.active_layers(), (false, true));
        switches.overlay = false;
        assert_eq!(switches.active_layers(), (false, false));
        switches.overlay = true;
        assert_eq!(switches.active_layers(), (false, true));
        switches.performance = true;
        switches.reticle = false;
        assert_eq!(switches.active_layers(), (true, false));
    }

    #[test]
    fn only_selected_indicators_are_rendered_and_missing_samples_stay_unavailable() {
        let mut settings = HudSettings {
            metrics: [true, true, false, false, false, true, false],
            ..HudSettings::default()
        };
        settings.colors[5] = HudColors {
            label: [17, 47, 105],
            value: [132, 250, 230],
        };
        let telemetry = Telemetry {
            ram: Some((2 * 1_073_741_824, 4 * 1_073_741_824)),
            ..Telemetry::default()
        };
        let lines = rows(&settings, &telemetry, Some(93.7));
        let text: Vec<_> = lines
            .iter()
            .map(|line| (line.label, line.value.as_str()))
            .collect();
        assert_eq!(
            text,
            [
                ("FPS", "94"),
                ("Température CPU", "Indisponible"),
                ("RAM", "2.0 / 4.0 Gio"),
            ]
        );
        assert_eq!(lines[2].label_color, settings.colors[5].label);
        assert_eq!(lines[2].value_color, settings.colors[5].value);
    }

    #[test]
    fn saved_hud_settings_keep_indicator_colors_and_accept_previous_files() {
        let mut settings: HudSettings = serde_json::from_str(
            r#"{"metrics":[true,false,false,false,false,false,true],"position":[0.8,0.2],"size":120,"opacity":70}"#,
        )
        .unwrap();
        assert_eq!(
            settings.metrics,
            [true, false, false, false, false, false, true]
        );
        assert_eq!(settings.position, [0.8, 0.2]);
        assert_eq!(settings.size, 120);
        assert_eq!(settings.opacity, 70);
        assert_eq!(settings.colors, [HudColors::default(); LABELS.len()]);
        settings.colors[6] = HudColors {
            label: [44, 177, 253],
            value: [221, 110, 0],
        };
        let data = serde_json::to_vec(&settings).unwrap();
        let restored: HudSettings = serde_json::from_slice(&data).unwrap();
        assert_eq!(restored.colors, settings.colors);
    }
}
