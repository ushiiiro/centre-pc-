use std::path::PathBuf;

/// Returns the executable name (file stem) of the process with the
/// highest numeric priority among the supplied paths.  Comparison of
/// the executable name is case‑insensitive (ASCII only).  If multiple
/// executables share the same priority, the first one in the list
/// wins.  If none of the paths contain a numeric suffix, they all
/// have priority `0` and the first one is returned.  If the slice
/// is empty, `None` is returned.
pub fn match_profile(process_paths: &[PathBuf]) -> Option<String> {
    // Helper to extract priority from file stem.
    fn priority_from_stem(stem: &str) -> u32 {
        // Walk from the end, collect digits.
        let mut digits = String::new();
        for ch in stem.chars().rev() {
            if ch.is_ascii_digit() {
                digits.push(ch);
            } else {
                break;
            }
        }
        if digits.is_empty() {
            0
        } else {
            digits.chars().rev().collect::<String>().parse::<u32>().unwrap_or(0)
        }
    }

    let mut best_index: Option<usize> = None;
    let mut best_priority: u32 = 0;

    for (idx, path) in process_paths.iter().enumerate() {
        let stem_opt = path.file_stem().and_then(|s| s.to_str());
        if let Some(stem) = stem_opt {
            let priority = priority_from_stem(stem);
            if best_index.is_none() || priority > best_priority {
                best_index = Some(idx);
                best_priority = priority;
            }
        }
    }

    best_index.map(|i| process_paths[i].file_stem().unwrap().to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn p(s: &str) -> PathBuf { PathBuf::from(s) }

    #[test]
    fn test_single_process() {
        let paths = vec![p("C:\\Program Files\\app.exe")];
        assert_eq!(match_profile(&paths), Some("app".to_string()));
    }

    #[test]
    fn test_numeric_priority() {
        let paths = vec![p("C:\\app_1.exe"), p("C:\\app_42.exe"), p("C:\\app_3.exe")];
        assert_eq!(match_profile(&paths), Some("app_42".to_string()));
    }

    #[test]
    fn test_case_insensitivity() {
        let paths = vec![p("C:\\App_5.EXE"), p("C:\\app_3.exe")];
        assert_eq!(match_profile(&paths), Some("App_5".to_string()));
    }

    #[test]
    fn test_tie_order() {
        let paths = vec![p("C:\\foo_10.exe"), p("C:\\bar_10.exe")];
        assert_eq!(match_profile(&paths), Some("foo_10".to_string()));
    }

    #[test]
    fn test_no_processes() {
        let paths: Vec<PathBuf> = vec![];
        assert_eq!(match_profile(&paths), None);
    }
}

