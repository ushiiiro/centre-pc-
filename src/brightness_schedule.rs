//! Calcul des horaires de luminosité et des transitions, indépendant de Windows.
//!
//! Créer un contrôleur par moniteur. L'appelant fournit l'heure locale à
//! chaque lecture et applique le pourcentage au moniteur s'il est accessible.

use std::fmt;
use std::time::{Duration, Instant};

const SECONDS_PER_DAY: u32 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TimeOfDay(u32);

impl TimeOfDay {
    pub fn new(hour: u8, minute: u8, second: u8) -> Result<Self, ScheduleError> {
        if hour >= 24 || minute >= 60 || second >= 60 {
            return Err(ScheduleError::InvalidTime);
        }

        Ok(Self(
            u32::from(hour) * 3600 + u32::from(minute) * 60 + u32::from(second),
        ))
    }

    fn seconds_to(self, end: Self) -> u32 {
        (end.0 + SECONDS_PER_DAY - self.0) % SECONDS_PER_DAY
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleError {
    InvalidTime,
    InvalidLevel,
    EmptySchedule,
    DuplicateTime,
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidTime => "Heure locale invalide",
            Self::InvalidLevel => "La luminosité doit être comprise entre 0 et 100 %",
            Self::EmptySchedule => "Le planning doit contenir au moins un horaire",
            Self::DuplicateTime => "Deux niveaux de luminosité sont définis à la même heure",
        })
    }
}

impl std::error::Error for ScheduleError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulePoint {
    at: TimeOfDay,
    level: u8,
    transition_seconds: u32,
}

impl SchedulePoint {
    /// La transition commence à l’heure indiquée et vise le niveau de ce point.
    pub fn new(at: TimeOfDay, level: u8, transition_seconds: u32) -> Result<Self, ScheduleError> {
        validate_level(level)?;
        Ok(Self {
            at,
            level,
            transition_seconds,
        })
    }
}

#[derive(Debug)]
pub struct BrightnessSchedule {
    points: Vec<SchedulePoint>,
}

impl BrightnessSchedule {
    pub fn new(mut points: Vec<SchedulePoint>) -> Result<Self, ScheduleError> {
        if points.is_empty() {
            return Err(ScheduleError::EmptySchedule);
        }

        points.sort_unstable_by_key(|point| point.at);
        if points.windows(2).any(|pair| pair[0].at == pair[1].at) {
            return Err(ScheduleError::DuplicateTime);
        }

        Ok(Self { points })
    }

    pub fn level_at(&self, local_time: TimeOfDay) -> u8 {
        let count = self.points.len();
        let next = self.points.partition_point(|point| point.at <= local_time);
        let current_index = (next + count - 1) % count;
        let current = self.points[current_index];
        let previous = self.points[(current_index + count - 1) % count];
        let next = self.points[next % count];

        let duration = current
            .transition_seconds
            .min(current.at.seconds_to(next.at));
        let elapsed = current.at.seconds_to(local_time);
        if elapsed >= duration {
            return current.level;
        }

        interpolate(
            previous.level,
            current.level,
            f64::from(elapsed) / f64::from(duration),
        )
    }
}

#[derive(Debug)]
struct ResumeTransition {
    from: u8,
    started: Instant,
    duration: Duration,
}

#[derive(Debug)]
pub struct BrightnessControl {
    schedule: BrightnessSchedule,
    profile_level: Option<u8>,
    resume: Option<ResumeTransition>,
}

impl BrightnessControl {
    pub fn new(schedule: BrightnessSchedule) -> Self {
        Self {
            schedule,
            profile_level: None,
            resume: None,
        }
    }

    /// Applique le niveau du profil sélectionné. \`None\` reprend le planning.
    /// Le niveau effectivement lu peut être fourni au départ de la reprise.
    pub fn set_profile(
        &mut self,
        level: Option<u8>,
        observed_level: Option<u8>,
        now: Instant,
        resume_duration: Duration,
    ) -> Result<(), ScheduleError> {
        for value in [level, observed_level].into_iter().flatten() {
            validate_level(value)?;
        }

        if level == self.profile_level {
            return Ok(());
        }

        self.resume = if level.is_none() && !resume_duration.is_zero() {
            observed_level
                .or(self.profile_level)
                .map(|from| ResumeTransition {
                    from,
                    started: now,
                    duration: resume_duration,
                })
        } else {
            None
        };
        self.profile_level = level;
        Ok(())
    }

    pub fn level_at(&self, local_time: TimeOfDay, now: Instant) -> u8 {
        if let Some(level) = self.profile_level {
            return level;
        }

        let target = self.schedule.level_at(local_time);
        if let Some(transition) = &self.resume {
            let elapsed = now.saturating_duration_since(transition.started);
            if elapsed < transition.duration {
                return interpolate(
                    transition.from,
                    target,
                    elapsed.as_secs_f64() / transition.duration.as_secs_f64(),
                );
            }
        }
        target
    }
}

fn validate_level(level: u8) -> Result<(), ScheduleError> {
    if level <= 100 {
        Ok(())
    } else {
        Err(ScheduleError::InvalidLevel)
    }
}

fn interpolate(from: u8, to: u8, progress: f64) -> u8 {
    (f64::from(from) + (f64::from(to) - f64::from(from)) * progress).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(hour: u8, minute: u8, second: u8) -> TimeOfDay {
        TimeOfDay::new(hour, minute, second).unwrap()
    }

    fn point(hour: u8, minute: u8, level: u8, transition_seconds: u32) -> SchedulePoint {
        SchedulePoint::new(time(hour, minute, 0), level, transition_seconds).unwrap()
    }

    fn schedule() -> BrightnessSchedule {
        BrightnessSchedule::new(vec![point(20, 30, 35, 900), point(8, 0, 65, 600)]).unwrap()
    }

    #[test]
    fn selects_and_interpolates_the_current_slot() {
        let schedule = schedule();
        assert_eq!(schedule.level_at(time(7, 59, 59)), 35);
        assert_eq!(schedule.level_at(time(8, 0, 0)), 35);
        assert_eq!(schedule.level_at(time(8, 5, 0)), 50);
        assert_eq!(schedule.level_at(time(8, 10, 0)), 65);
        assert_eq!(schedule.level_at(time(20, 37, 30)), 50);
        assert_eq!(schedule.level_at(time(20, 45, 0)), 35);
    }

    #[test]
    fn continues_a_transition_across_midnight() {
        let schedule =
            BrightnessSchedule::new(vec![point(8, 0, 70, 0), point(23, 55, 30, 600)]).unwrap();
        assert_eq!(schedule.level_at(time(23, 57, 30)), 60);
        assert_eq!(schedule.level_at(time(0, 0, 0)), 50);
        assert_eq!(schedule.level_at(time(0, 5, 0)), 30);
    }

    #[test]
    fn limits_long_transitions_to_the_time_until_the_next_slot() {
        let schedule =
            BrightnessSchedule::new(vec![point(8, 0, 60, 86_400), point(9, 0, 40, 0)]).unwrap();
        assert_eq!(schedule.level_at(time(8, 30, 0)), 50);
        assert_eq!(schedule.level_at(time(9, 0, 0)), 40);
    }

    #[test]
    fn rejects_invalid_levels_times_empty_and_duplicate_slots() {
        assert_eq!(TimeOfDay::new(24, 0, 0), Err(ScheduleError::InvalidTime));
        assert_eq!(TimeOfDay::new(23, 59, 60), Err(ScheduleError::InvalidTime));
        assert_eq!(
            SchedulePoint::new(time(8, 0, 0), 101, 0),
            Err(ScheduleError::InvalidLevel)
        );
        assert_eq!(
            BrightnessSchedule::new(vec![]).unwrap_err(),
            ScheduleError::EmptySchedule
        );
        assert_eq!(
            BrightnessSchedule::new(vec![point(8, 0, 10, 0), point(8, 0, 20, 0)]).unwrap_err(),
            ScheduleError::DuplicateTime
        );
    }

    #[test]
    fn a_single_slot_holds_its_level_all_day() {
        let schedule = BrightnessSchedule::new(vec![point(15, 0, 55, 60)]).unwrap();
        assert_eq!(schedule.level_at(time(0, 0, 0)), 55);
        assert_eq!(schedule.level_at(time(15, 0, 5)), 55);
    }

    #[test]
    fn restores_the_current_schedule_after_a_profile_exits() {
        let start = Instant::now();
        let mut control = BrightnessControl::new(schedule());
        control
            .set_profile(Some(75), None, start, Duration::ZERO)
            .unwrap();
        assert_eq!(control.level_at(time(21, 0, 0), start), 75);

        control
            .set_profile(None, Some(75), start, Duration::from_secs(60))
            .unwrap();
        assert_eq!(control.level_at(time(21, 0, 0), start), 75);
        assert_eq!(
            control.level_at(time(21, 0, 30), start + Duration::from_secs(30)),
            55
        );
        assert_eq!(
            control.level_at(time(21, 1, 0), start + Duration::from_secs(60)),
            35
        );
    }

    #[test]
    fn resuming_tracks_the_live_schedule_and_can_be_interrupted_by_another_profile() {
        let start = Instant::now();
        let mut control = BrightnessControl::new(schedule());
        control
            .set_profile(Some(75), None, start, Duration::ZERO)
            .unwrap();
        control
            .set_profile(None, Some(70), start, Duration::from_secs(60))
            .unwrap();
        let halfway = start + Duration::from_secs(30);
        assert_eq!(control.level_at(time(8, 5, 0), halfway), 60);

        control
            .set_profile(Some(90), None, halfway, Duration::ZERO)
            .unwrap();
        assert_eq!(control.level_at(time(8, 8, 0), halfway), 90);
        control
            .set_profile(None, None, halfway, Duration::ZERO)
            .unwrap();
        assert_eq!(control.level_at(time(8, 8, 0), halfway), 59);
    }
}
