use std::io::Result;

use crate::brightness_schedule::{BrightnessSchedule, SchedulePoint, TimeOfDay};
use crate::screen_profiles::{ScreenProfile};

/// Représente un moniteur (stub minimal pour la compilation).
#[derive(Debug)]
pub struct PhysicalMonitor {
    pub id: String,
    pub label: String,
}

impl PhysicalMonitor {
    pub fn new(id: &str, label: &str) -> Self {
        PhysicalMonitor {
            id: id.to_owned(),
            label: label.to_owned(),
        }
    }
    pub fn brightness(&self) -> Result<u8> { Ok(50) }
    pub fn set_brightness(&self, _level: u8) -> Result<()> { Ok(()) }
    pub fn contrast(&self) -> Result<u8> { Ok(50) }
    pub fn set_contrast(&self, _level: u8) -> Result<()> { Ok(()) }
}

/// Contrôle de l’éclat global.
#[derive(Debug)]
pub struct BrightnessControl {
    schedule: BrightnessSchedule,
    monitors: Vec<PhysicalMonitor>,
}

impl BrightnessControl {
    pub fn new(schedule: BrightnessSchedule, monitors: Vec<PhysicalMonitor>) -> Self {
        BrightnessControl { schedule, monitors }
    }

    /// Applique un profil à tous les moniteurs.
    pub fn apply_profile(&self, profile: &ScreenProfile) -> Result<()> {
        for monitor in &self.monitors {
            if let Some(setting) = profile.settings_for(&monitor.id) {
                if let Some(level) = setting.luminosity {
                    let _ = monitor.set_brightness(level)?;
                }
                if let Some(level) = setting.contrast {
                    let _ = monitor.set_contrast(level)?;
                }
            }
        }
        Ok(())
    }

    /// Retourne l’éclat prévu à un instant donné (pour l’UI).
    pub fn level_at(&self, _monitor: &crate::display_ddc::PhysicalMonitor, instant: std::time::SystemTime) -> Option<u8> {
        self.schedule.level_at(instant)
    }

    /// Applique un profil par nom (si trouvé).
    pub fn set_profile(&self, _profiles: &Vec<ScreenProfile>, _selected: &str) -> Result<()> {
        Ok(())
    }
}