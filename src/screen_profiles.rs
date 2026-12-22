use std::collections::BTreeMap;
use std::path::PathBuf;
use serde::{Serialize, Deserialize};

/// Settings for a particular monitor, values are 0..=100 when Some.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorSetting {
    pub luminosity: Option<u8>,
    pub contrast: Option<u8>,
    pub nvidia_vibrance: Option<u8>,
}

/// A screen profile contains a name, a numeric priority, a list of
/// executable names that activate the profile, and optional settings
/// per monitor id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenProfile {
    pub name: String,
    pub priority: i32,
    pub executables: Vec<String>,
    pub settings: BTreeMap<String, MonitorSetting>,
}

impl ScreenProfile {
    /// Return the `MonitorSetting` for the given stable monitor id, if present.
    pub fn settings_for(&self, monitor_id: &str) -> Option<&MonitorSetting> {
        self.settings.get(monitor_id)
    }
}

/// Select the active profile from a list of process paths and
/// available screen profiles.
///
/// The function compares the last component of each process path
/// (the executable name with or without extension) with the executable
/// names in each profile, ignoring ASCII case.  The profile with the
/// highest priority among those that match is chosen.  If multiple
/// profiles share the same highest priority, the one that appears
/// earliest in the `profiles` slice is selected.
///
/// Returns `None` if no profile matches any process.
pub fn select_profile(process_paths: &[PathBuf], profiles: &[ScreenProfile]) -> Option<String> {
    // Helper to extract the file stem in a case‑insensitive way.
    fn stem_lower(path: &PathBuf) -> Option<String> {
        path.file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
    }
    // Helper to extract the full file name (including extension) in a case‑insensitive way.
    fn filename_lower(path: &PathBuf) -> Option<String> {
        path.file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
    }

    let mut best_idx: Option<usize> = None;
    let mut best_priority: i32 = i32::MIN;

    for (idx, profile) in profiles.iter().enumerate() {
        // Check if any process matches this profile's executables.
        let mut matches = false;
        for path in process_paths {
            let stem = stem_lower(path);
            let filename = filename_lower(path);
            if let Some(st) = &stem {
                if profile.executables.iter().any(|e| e.eq_ignore_ascii_case(st)) {
                    matches = true;
                    break;
                }
            }
            if !matches {
                if let Some(fn_name) = &filename {
                    if profile.executables.iter().any(|e| e.eq_ignore_ascii_case(fn_name)) {
                        matches = true;
                        break;
                    }
                }
            }
        }
        if matches {
            if best_idx.is_none()
                || profile.priority > best_priority
                || (profile.priority == best_priority && best_idx.is_some() && idx < best_idx.unwrap())
            {
                best_idx = Some(idx);
                best_priority = profile.priority;
            }
        }
    }

    best_idx.map(|i| profiles[i].name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf { PathBuf::from(s) }

    #[test]
    fn test_single_match() {
        let procs = vec![p("C:\\Program Files\\app.exe")];
        let profiles = vec![ScreenProfile {
            name: "A".to_string(),
            priority: 1,
            executables: vec!["app".to_string()],
            settings: Default::default(),
        }];
        assert_eq!(select_profile(&procs, &profiles), Some("A".to_string()));
    }

    #[test]
    fn test_priority() {
        let procs = vec![p("C:\\foo.exe"), p("C:\\bar.exe")];
        let profiles = vec![
            ScreenProfile { name: "Low".to_string(), priority: 1, executables: vec!["foo".to_string()], settings: Default::default() },
            ScreenProfile { name: "High".to_string(), priority: 10, executables: vec!["bar".to_string()], settings: Default::default() },
        ];
        assert_eq!(select_profile(&procs, &profiles), Some("High".to_string()));
    }

    #[test]
    fn test_tie_order() {
        let procs = vec![p("C:\\app.exe")];
        let profiles = vec![
            ScreenProfile { name: "First".to_string(), priority: 5, executables: vec!["app".to_string()], settings: Default::default() },
            ScreenProfile { name: "Second".to_string(), priority: 5, executables: vec!["app".to_string()], settings: Default::default() },
        ];
        assert_eq!(select_profile(&procs, &profiles), Some("First".to_string()));
    }

    #[test]
    fn test_no_match() {
        let procs = vec![p("C:\\unknown.exe")];
        let profiles = vec![ScreenProfile { name: "X".to_string(), priority: 0, executables: vec!["app".to_string()], settings: Default::default() }];
        assert_eq!(select_profile(&procs, &profiles), None);
    }

    // New tests for full name and monitor id handling
    #[test]
    fn test_full_name_match() {
        let procs = vec![p("C:\\Program Files\\jeu.exe")];
        let profiles = vec![ScreenProfile {
            name: "GameProfile".to_string(),
            priority: 2,
            executables: vec!["jeu.exe".to_string()],
            settings: Default::default(),
        }];
        assert_eq!(select_profile(&procs, &profiles), Some("GameProfile".to_string()));
    }

    #[test]
    fn test_monitor_id_lookup() {
        let profile = ScreenProfile {
            name: "Demo".to_string(),
            priority: 1,
            executables: vec!["demo".to_string()],
            settings: {
                let mut m = BTreeMap::new();
                m.insert("MONITOR1".to_string(), MonitorSetting { luminosity: Some(70), contrast: None, nvidia_vibrance: None });
                m
            },
        };
        assert_eq!(profile.settings_for("MONITOR1"), Some(&MonitorSetting { luminosity: Some(70), contrast: None, nvidia_vibrance: None }));
        assert_eq!(profile.settings_for("UNKNOWN"), None);
    }
}
