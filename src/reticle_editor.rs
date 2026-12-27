//! Réglages et aperçu du réticule dans l’onglet Overlay.

use egui::{Color32, Painter, Pos2, Rect, Stroke, Ui};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReticleShape {
    Cross,
    Dot,
    Circle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReticleSettings {
    pub shape: ReticleShape,
    pub color: [u8; 3],
    pub size: f32,
    pub thickness: f32,
    pub gap: f32,
    pub opacity: u8,
    /// Coordonnées normalisées relatives à l’écran, de 0 à 1.
    pub position: [f32; 2],
}

impl Default for ReticleSettings {
    fn default() -> Self {
        Self {
            shape: ReticleShape::Cross,
            color: [140, 245, 194],
            size: 28.0,
            thickness: 2.0,
            gap: 4.0,
            opacity: 90,
            position: [0.5, 0.5],
        }
    }
}

impl ReticleSettings {
    fn normalize(&mut self) {
        let defaults = Self::default();
        self.size = bounded(self.size, 4.0, 72.0, defaults.size);
        self.thickness = bounded(self.thickness, 1.0, 10.0, defaults.thickness);
        self.gap = bounded(self.gap, 0.0, 24.0, defaults.gap);
        self.opacity = self.opacity.min(100);
        for coordinate in &mut self.position {
            *coordinate = bounded(*coordinate, 0.0, 1.0, 0.5);
        }
    }

    fn place_in(&mut self, frame: Rect, pointer: Pos2) {
        if frame.is_positive() {
            self.position = [
                bounded((pointer.x - frame.left()) / frame.width(), 0.0, 1.0, 0.5),
                bounded((pointer.y - frame.top()) / frame.height(), 0.0, 1.0, 0.5),
            ];
        }
    }

    fn recenter(&mut self) {
        self.position = [0.5, 0.5];
    }

    fn paint(&self, painter: &Painter, frame: Rect) {
        let center = egui::pos2(
            egui::lerp(frame.x_range(), self.position[0]),
            egui::lerp(frame.y_range(), self.position[1]),
        );
        let [red, green, blue] = self.color;
        let alpha = ((u16::from(self.opacity) * 255 + 50) / 100) as u8;
        let color = Color32::from_rgba_unmultiplied(red, green, blue, alpha);
        let radius = self.size / 2.0;
        let thickness = self.thickness.min(radius);
        let stroke = Stroke::new(thickness, color);

        match self.shape {
            ReticleShape::Dot => {
                painter.circle_filled(center, radius, color);
            }
            ReticleShape::Circle => {
                painter.circle_stroke(center, radius - thickness / 2.0, stroke);
            }
            ReticleShape::Cross => {
                let gap = self.gap.min(radius - thickness / 2.0);
                for direction in [
                    egui::vec2(-1.0, 0.0),
                    egui::vec2(1.0, 0.0),
                    egui::vec2(0.0, -1.0),
                    egui::vec2(0.0, 1.0),
                ] {
                    painter.line_segment(
                        [center + direction * gap, center + direction * radius],
                        stroke,
                    );
                }
            }
        }
    }
}

pub struct ReticleEditor {
    settings: ReticleSettings,
    path: Option<PathBuf>,
    notice: Option<Result<(), String>>,
}

impl Default for ReticleEditor {
    fn default() -> Self {
        let path = std::env::var_os("LOCALAPPDATA").map(|directory| {
            PathBuf::from(directory)
                .join("Centre PC")
                .join("reticule.json")
        });
        let mut editor = Self {
            settings: ReticleSettings::default(),
            path,
            notice: None,
        };
        if let Some(path) = &editor.path {
            match load_settings(path) {
                Ok(settings) => editor.settings = settings,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    editor.notice = Some(Err(format!("Lecture des réglages impossible · {error}")));
                }
            }
        }
        editor
    }
}

impl ReticleEditor {
    pub fn settings(&self) -> &ReticleSettings {
        &self.settings
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let previous_settings = self.settings.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            crate::theme::card(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.strong("Aperçu");
                    egui::ComboBox::from_id_source("reticle-shape")
                        .selected_text(match self.settings.shape {
                            ReticleShape::Cross => "Croix",
                            ReticleShape::Dot => "Point",
                            ReticleShape::Circle => "Cercle",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.settings.shape,
                                ReticleShape::Cross,
                                "Croix",
                            );
                            ui.selectable_value(
                                &mut self.settings.shape,
                                ReticleShape::Dot,
                                "Point",
                            );
                            ui.selectable_value(
                                &mut self.settings.shape,
                                ReticleShape::Circle,
                                "Cercle",
                            );
                        });
                });
                self.show_preview(ui);
                ui.weak("Glisse le réticule dans l’aperçu pour le déplacer.");
                ui.add_space(8.0);
                self.show_controls(ui);
                if self.settings != previous_settings && matches!(self.notice, Some(Ok(()))) {
                    self.notice = None;
                }
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::primary_button(ui, "Enregistrer le réticule").clicked() {
                        self.notice = Some(self.save().map_err(|error| error.to_string()));
                    }
                    if ui.button("Recentrer").clicked() {
                        self.settings.recenter();
                    }
                });
                if let Some(notice) = &self.notice {
                    match notice {
                        Ok(()) => {
                            ui.small("Réglages enregistrés");
                        }
                        Err(error) => {
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        }
                    }
                }
            });
        });
    }

    fn show_preview(&mut self, ui: &mut Ui) {
        let width = ui.available_width().clamp(0.0, 720.0);
        let (response, painter) = ui.allocate_painter(
            egui::vec2(width, (width * 9.0 / 16.0).min(220.0)),
            egui::Sense::click_and_drag(),
        );
        let response = response.on_hover_cursor(egui::CursorIcon::Crosshair);
        let frame = response.rect;
        if response.clicked() || response.drag_started() || response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.settings.place_in(frame, pointer);
            }
        }

        let visuals = ui.visuals();
        painter.rect(frame, 8.0, visuals.extreme_bg_color, visuals.window_stroke);
        let grid = visuals.window_stroke;
        for line in 1..8 {
            let t = line as f32 / 8.0;
            painter.vline(egui::lerp(frame.x_range(), t), frame.y_range(), grid);
        }
        for line in 1..4 {
            let t = line as f32 / 4.0;
            painter.hline(frame.x_range(), egui::lerp(frame.y_range(), t), grid);
        }
        self.settings.paint(&painter.with_clip_rect(frame), frame);
    }

    fn show_controls(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Couleur");
            ui.color_edit_button_srgb(&mut self.settings.color);
        });
        ui.add(
            egui::Slider::new(&mut self.settings.size, 4.0..=72.0)
                .step_by(1.0)
                .suffix(" px")
                .text("Taille"),
        );
        if self.settings.shape != ReticleShape::Dot {
            ui.add(
                egui::Slider::new(&mut self.settings.thickness, 1.0..=10.0)
                    .step_by(1.0)
                    .suffix(" px")
                    .text("Épaisseur"),
            );
        }
        if self.settings.shape == ReticleShape::Cross {
            ui.add(
                egui::Slider::new(&mut self.settings.gap, 0.0..=24.0)
                    .step_by(1.0)
                    .suffix(" px")
                    .text("Espacement"),
            );
        }
        ui.add(
            egui::Slider::new(&mut self.settings.opacity, 0..=100)
                .suffix(" %")
                .text("Opacité"),
        );
        ui.horizontal_wrapped(|ui| {
            for (coordinate, axis) in self.settings.position.iter_mut().zip(["X", "Y"]) {
                let mut percent = *coordinate * 100.0;
                let response = ui.add(
                    egui::DragValue::new(&mut percent)
                        .prefix(format!("{axis} "))
                        .suffix(" %")
                        .fixed_decimals(1)
                        .clamp_range(0.0..=100.0)
                        .speed(0.2),
                );
                if response.changed() {
                    *coordinate = percent / 100.0;
                }
            }
        });
        self.settings.normalize();
    }

    fn save(&self) -> io::Result<()> {
        let path = self.path.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Dossier de réglages Windows indisponible",
            )
        })?;
        save_settings(path, &self.settings)
    }
}

fn bounded(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

fn load_settings(path: &Path) -> io::Result<ReticleSettings> {
    let data = fs::read(path)?;
    let mut settings: ReticleSettings = serde_json::from_slice(&data)?;
    settings.normalize();
    Ok(settings)
}

pub(crate) fn save_settings(path: &Path, settings: &impl Serialize) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let temporary_path = path.with_extension(format!("{}.tmp", std::process::id()));
    let data = serde_json::to_vec_pretty(settings)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary_path)?;
    let written = file.write_all(&data).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temporary_path, path));
    if result.is_err() {
        let _ = fs::remove_file(temporary_path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_the_pointer_position_and_keeps_it_inside_the_preview() {
        let frame = Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(400.0, 200.0));
        let mut settings = ReticleSettings::default();
        settings.place_in(frame, egui::pos2(110.0, 100.0));
        assert_eq!(settings.position, [0.25, 0.4]);
        settings.place_in(frame, egui::pos2(-10.0, 300.0));
        assert_eq!(settings.position, [0.0, 1.0]);
        settings.recenter();
        assert_eq!(settings.position, [0.5, 0.5]);
    }

    #[test]
    fn normalizes_imported_settings_before_rendering() {
        let mut settings = ReticleSettings {
            size: 2.0,
            thickness: f32::NAN,
            gap: 100.0,
            opacity: 200,
            position: [-0.5, f32::INFINITY],
            ..ReticleSettings::default()
        };
        settings.normalize();
        assert_eq!(settings.size, 4.0);
        assert_eq!(settings.thickness, 2.0);
        assert_eq!(settings.gap, 24.0);
        assert_eq!(settings.opacity, 100);
        assert_eq!(settings.position, [0.0, 0.5]);
    }

    #[test]
    fn retains_user_settings_after_saving_twice() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("centre-pc-reticle-{unique}"));
        let path = dir.join("reticule.json");
        let mut settings = ReticleSettings {
            shape: ReticleShape::Circle,
            color: [210, 78, 40],
            position: [0.25, 0.4],
            ..ReticleSettings::default()
        };
        save_settings(&path, &settings).unwrap();
        assert_eq!(load_settings(&path).unwrap(), settings);
        settings.shape = ReticleShape::Dot;
        settings.thickness = 4.0;
        save_settings(&path, &settings).unwrap();
        assert_eq!(load_settings(&path).unwrap(), settings);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
