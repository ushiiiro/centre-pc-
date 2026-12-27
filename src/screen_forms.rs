use std::collections::BTreeMap;

use crate::screen_profiles::{MonitorSetting, ScreenProfile};

use super::{ScheduleSlot, ScreenConfig, ScreenSnapshot};

pub(super) fn schedule(ui: &mut egui::Ui, draft: &mut ScreenConfig, monitor_id: &str) {
    ui.push_id(("schedule", monitor_id), |ui| {
        ui.strong("Horaires de luminosité");
        if let Some(slots) = draft.schedules.get_mut(monitor_id) {
            let mut remove = None;
            for (index, slot) in slots.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Heure (HH:MM)");
                        ui.add(egui::TextEdit::singleline(&mut slot.time).desired_width(50.0));
                        ui.label("Luminosité");
                        ui.add(
                            egui::DragValue::new(&mut slot.brightness)
                                .clamp_range(0..=100)
                                .suffix(" %"),
                        );
                        ui.label("Transition");
                        ui.add(
                            egui::DragValue::new(&mut slot.transition_seconds)
                                .clamp_range(0..=86_400)
                                .suffix(" s"),
                        );
                        if ui.small_button("Retirer").clicked() {
                            remove = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = remove {
                slots.remove(index);
                if slots.is_empty() {
                    draft.schedules.remove(monitor_id);
                }
            }
        }
        if ui.button("Ajouter un horaire").clicked() {
            draft
                .schedules
                .entry(monitor_id.to_owned())
                .or_default()
                .push(ScheduleSlot::default());
        }
    });
}

pub(super) fn profiles(
    ui: &mut egui::Ui,
    draft: &mut ScreenConfig,
    status: &ScreenSnapshot,
    filter: &str,
) -> bool {
    match status.active_profile.as_deref() {
        Some(profile) => ui.label(format!("Profil actif · {profile}")),
        None => ui.weak("Aucun profil actif"),
    };

    let displays: BTreeMap<_, _> = status
        .displays
        .iter()
        .filter_map(|display| {
            let id = display.stable_id.as_deref()?;
            let label = if display.label == display.device {
                display.label.clone()
            } else {
                format!("{} · {}", display.label, display.device)
            };
            Some((id, label))
        })
        .collect();
    let filter = filter.trim().to_lowercase();
    let mut remove = None;
    let mut shown = false;
    for (index, profile) in draft.profiles.iter_mut().enumerate() {
        if !profile.name.to_lowercase().contains(&filter) {
            continue;
        }
        if shown {
            ui.separator();
        }
        shown = true;
        ui.push_id(("profile", index), |ui| {
            let title = if profile.name.trim().is_empty() {
                "Nouveau profil"
            } else {
                profile.name.trim()
            };
            let mut letters = title.chars();
            let mut short_title: String = letters.by_ref().take(34).collect();
            if letters.next().is_some() {
                short_title.push('…');
            }
            let remove_profile = egui::CollapsingHeader::new(format!(
                "{short_title} · Priorité {}",
                profile.priority
            ))
            .id_source("fields")
            .default_open(true)
            .show(ui, |ui| profile_fields(ui, profile, &displays));
            if remove_profile.body_returned == Some(true) {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        draft.profiles.remove(index);
    }
    if !shown {
        ui.weak(if filter.is_empty() {
            "Les profils apparaîtront ici dès que tu en ajouteras un."
        } else {
            "Aucun profil ne correspond à la recherche."
        });
    }
    if ui.button("Ajouter un profil").clicked() {
        draft.profiles.push(ScreenProfile {
            executables: vec![String::new()],
            ..ScreenProfile::default()
        });
        return true;
    }
    false
}

fn profile_fields(
    ui: &mut egui::Ui,
    profile: &mut ScreenProfile,
    displays: &BTreeMap<&str, String>,
) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label("Nom");
        ui.add(egui::TextEdit::singleline(&mut profile.name).desired_width(160.0));
        ui.label("Priorité").on_hover_text(
            "La valeur la plus élevée l’emporte quand plusieurs profils correspondent.",
        );
        ui.add(egui::DragValue::new(&mut profile.priority));
    });
    ui.strong("Exécutables");
    let mut remove = None;
    for (index, executable) in profile.executables.iter_mut().enumerate() {
        ui.push_id(("executable", index), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(executable)
                        .hint_text("ex. jeu.exe")
                        .desired_width(180.0),
                );
                if ui.small_button("Retirer").clicked() {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some(index) = remove {
        profile.executables.remove(index);
    }
    if ui.button("Ajouter un exécutable").clicked() {
        profile.executables.push(String::new());
    }

    ui.add_space(6.0);
    ui.strong("Réglages par écran");
    if displays.is_empty() {
        ui.weak("Aucun écran identifiable connecté.");
    }
    for (&id, label) in displays {
        ui.push_id(("display", id), |ui| {
            if let Some(setting) = profile.settings.get_mut(id) {
                let remove = crate::theme::compact_card(ui.style())
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let remove = ui
                            .horizontal_wrapped(|ui| {
                                ui.strong(label.as_str()).on_hover_text(id);
                                ui.small_button("Retirer les réglages").clicked()
                            })
                            .inner;
                        optional_percent(ui, "Luminosité", &mut setting.luminosity);
                        optional_percent(ui, "Contraste", &mut setting.contrast);
                        optional_percent(
                            ui,
                            "Éclat numérique NVIDIA",
                            &mut setting.nvidia_vibrance,
                        );
                        remove
                    })
                    .inner;
                if remove {
                    profile.settings.remove(id);
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(label.as_str()).on_hover_text(id);
                    if ui.small_button("Ajouter des réglages").clicked() {
                        profile
                            .settings
                            .insert(id.to_owned(), MonitorSetting::default());
                    }
                });
            }
        });
    }
    profile.settings.retain(|id, _| {
        if displays.contains_key(id.as_str()) {
            return true;
        }
        ui.push_id(("disconnected", id.as_str()), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.weak(format!("Écran déconnecté · {id}"));
                !ui.small_button("Retirer les réglages").clicked()
            })
            .inner
        })
        .inner
    });

    ui.add_space(6.0);
    ui.small_button("Supprimer le profil").clicked()
}

fn optional_percent(ui: &mut egui::Ui, label: &str, value: &mut Option<u8>) {
    ui.push_id(label, |ui| {
        ui.horizontal_wrapped(|ui| {
            let mut enabled = value.is_some();
            ui.checkbox(&mut enabled, label);
            if enabled {
                ui.add(egui::Slider::new(value.get_or_insert(50), 0..=100).suffix(" %"));
            } else {
                *value = None;
            }
        });
    });
}
