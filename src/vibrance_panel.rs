//! Manual controls shared by the DDC/CI and NVIDIA levels in the Écrans tab.

use std::collections::BTreeMap;

use super::{ScreenDisplay, Setting};

struct Slider {
    observed: u8,
    desired: u8,
}

#[derive(Default)]
pub(super) struct Panel {
    sliders: BTreeMap<(String, Setting), Slider>,
}

impl Panel {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        display: &ScreenDisplay,
    ) -> Option<(Setting, u8)> {
        ui.add(egui::Label::new(egui::RichText::new(&display.label).strong()).wrap(true));
        if display.label != display.device {
            ui.weak(&display.device);
        }
        ui.add_space(6.0);
        self.show_controls(ui, display)
    }

    pub(super) fn show_controls(
        &mut self,
        ui: &mut egui::Ui,
        display: &ScreenDisplay,
    ) -> Option<(Setting, u8)> {
        let mut action = None;
        for setting in Setting::ALL {
            let reading = &display.levels[setting as usize];
            let current = match &reading.level {
                Ok(value) => *value,
                Err(error) => {
                    ui.small(format!("{} indisponible · {error}", setting.label()));
                    continue;
                }
            };
            let slider = self
                .sliders
                .entry((display.key.clone(), setting))
                .or_insert(Slider {
                    observed: current,
                    desired: current,
                });
            if slider.observed == slider.desired || reading.managed {
                slider.desired = current;
            }
            slider.observed = current;

            ui.push_id(setting as usize, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled(
                        !reading.managed,
                        egui::Slider::new(&mut slider.desired, 0..=100)
                            .suffix(" %")
                            .text(setting.label()),
                    );
                    if ui
                        .add_enabled(
                            !reading.managed && slider.desired != current,
                            egui::Button::new("Appliquer"),
                        )
                        .clicked()
                    {
                        action = Some((setting, slider.desired));
                    }
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("Actuel {current} %")).small(),
                        )
                        .wrap(false),
                    );
                });
                if reading.managed {
                    ui.small("Piloté automatiquement");
                } else if setting == Setting::Vibrance {
                    if let Some(default) = display.nvidia_default {
                        if ui
                            .small_button(format!(
                                "Préparer la valeur NVIDIA par défaut · {default} %"
                            ))
                            .clicked()
                        {
                            slider.desired = default;
                        }
                    }
                }
                if let Some(error) = &reading.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            });
        }
        action
    }
}
