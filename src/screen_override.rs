//! Baseline restoration when an application stops controlling a setting.

#[derive(Default)]
pub(crate) struct Override {
    baseline: Option<u8>,
}

impl Override {
    pub(crate) fn target(
        &mut self,
        profile: Option<u8>,
        scheduled: Option<u8>,
        observed: Option<u8>,
    ) -> Option<u8> {
        let current = observed?;
        if let Some(level) = profile {
            self.baseline.get_or_insert(current);
            return Some(level);
        }
        scheduled.or(self.baseline)
    }

    pub(crate) fn confirm(&mut self, profile_ended: bool) {
        if profile_ended {
            self.baseline = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_switch_keeps_the_level_from_before_the_first_profile() {
        let mut level = Override::default();
        assert_eq!(level.target(Some(80), None, Some(40)), Some(80));
        assert_eq!(level.target(Some(60), None, Some(80)), Some(60));
        assert_eq!(level.target(None, None, Some(60)), Some(40));
        level.confirm(true);
        assert_eq!(level.target(None, None, Some(40)), None);
    }

    #[test]
    fn live_schedule_takes_precedence_over_the_saved_level_on_exit() {
        let mut level = Override::default();
        assert_eq!(level.target(Some(80), Some(45), Some(40)), Some(80));
        assert_eq!(level.target(None, Some(55), Some(80)), Some(55));
        level.confirm(true);
        assert_eq!(level.target(None, None, Some(55)), None);
    }

    #[test]
    fn profile_waits_for_a_readable_current_level_before_writing() {
        let mut level = Override::default();
        assert_eq!(level.target(Some(80), None, None), None);
        assert_eq!(level.target(None, None, None), None);
        assert_eq!(level.target(Some(80), None, Some(40)), Some(80));
    }
}
