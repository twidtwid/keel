use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const DEFAULT_FOCUS_MINUTES: u16 = 25;
const MIN_FOCUS_MINUTES: u16 = 5;
const MAX_FOCUS_MINUTES: u16 = 120;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusTimerStatus {
    pub running: bool,
    pub remaining_secs: u32,
    pub total_secs: u32,
    pub duration_minutes: u16,
}

/// Built-in Pomodoro / Focus timer controlled from Stream Deck keys, dials, or `keel timer`.
#[derive(Debug, Clone)]
pub struct FocusTimer {
    duration_minutes: u16,
    remaining_secs: u32,
    running: bool,
    last_tick: Option<Instant>,
}

impl Default for FocusTimer {
    fn default() -> Self {
        Self::new(DEFAULT_FOCUS_MINUTES)
    }
}

impl FocusTimer {
    #[must_use]
    pub fn new(minutes: u16) -> Self {
        let m = minutes.clamp(MIN_FOCUS_MINUTES, MAX_FOCUS_MINUTES);
        Self {
            duration_minutes: m,
            remaining_secs: u32::from(m) * 60,
            running: false,
            last_tick: None,
        }
    }

    #[must_use]
    pub const fn is_running(&self) -> bool {
        self.running
    }

    #[must_use]
    pub fn status(&self) -> FocusTimerStatus {
        FocusTimerStatus {
            running: self.running,
            remaining_secs: self.remaining_secs,
            total_secs: u32::from(self.duration_minutes) * 60,
            duration_minutes: self.duration_minutes,
        }
    }

    #[must_use]
    pub fn formatted_remaining(&self) -> String {
        let m = self.remaining_secs / 60;
        let s = self.remaining_secs % 60;
        format!("{m:02}:{s:02}")
    }

    #[must_use]
    pub fn progress(&self) -> f32 {
        let total = u32::from(self.duration_minutes) * 60;
        if total == 0 {
            return 0.0;
        }
        1.0 - (self.remaining_secs as f32 / total as f32).clamp(0.0, 1.0)
    }

    pub fn start(&mut self, minutes: Option<u16>, now: Instant) {
        if let Some(m) = minutes {
            let clamped = m.clamp(MIN_FOCUS_MINUTES, MAX_FOCUS_MINUTES);
            self.duration_minutes = clamped;
            self.remaining_secs = u32::from(clamped) * 60;
        } else if self.remaining_secs == 0 {
            self.remaining_secs = u32::from(self.duration_minutes) * 60;
        }
        self.running = true;
        self.last_tick = Some(now);
    }

    pub fn pause(&mut self) {
        self.running = false;
        self.last_tick = None;
    }

    pub fn toggle(&mut self, minutes: Option<u16>, now: Instant) -> bool {
        if self.running && minutes.is_none() {
            self.pause();
        } else {
            self.start(minutes, now);
        }
        self.running
    }

    pub fn reset(&mut self, minutes: Option<u16>) {
        if let Some(m) = minutes {
            self.duration_minutes = m.clamp(MIN_FOCUS_MINUTES, MAX_FOCUS_MINUTES);
        }
        self.running = false;
        self.last_tick = None;
        self.remaining_secs = u32::from(self.duration_minutes) * 60;
    }

    /// Adjust focus duration by `delta_minutes` (typically from a Stream Deck+ dial).
    pub fn step_minutes(&mut self, delta_minutes: i32) {
        let next = (i32::from(self.duration_minutes) + delta_minutes)
            .clamp(i32::from(MIN_FOCUS_MINUTES), i32::from(MAX_FOCUS_MINUTES))
            as u16;
        self.duration_minutes = next;
        if !self.running {
            self.remaining_secs = u32::from(next) * 60;
        } else {
            let delta_secs = delta_minutes * 60;
            let cur = self.remaining_secs as i64 + i64::from(delta_secs);
            self.remaining_secs = cur.clamp(60, i64::from(MAX_FOCUS_MINUTES) * 60) as u32;
        }
    }

    /// Advance the timer if running. Returns `(second_changed, just_completed)`.
    pub fn tick(&mut self, now: Instant) -> (bool, bool) {
        if !self.running {
            return (false, false);
        }
        let prev = self.last_tick.unwrap_or(now);
        let elapsed = now.saturating_duration_since(prev).as_secs() as u32;
        if elapsed == 0 {
            return (false, false);
        }
        self.last_tick = Some(prev + Duration::from_secs(u64::from(elapsed)));
        if elapsed >= self.remaining_secs {
            self.remaining_secs = u32::from(self.duration_minutes) * 60;
            self.running = false;
            self.last_tick = None;
            (true, true)
        } else {
            self.remaining_secs -= elapsed;
            (true, false)
        }
    }

    /// Time until next 1-second boundary (for `poll()` timeout).
    #[must_use]
    pub fn next_tick_in(&self, now: Instant) -> Option<Duration> {
        if !self.running {
            return None;
        }
        let prev = self.last_tick.unwrap_or(now);
        let next = prev + Duration::from_secs(1);
        Some(next.saturating_duration_since(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_timer_counts_down_completes_and_resets() {
        let t0 = Instant::now();
        let mut timer = FocusTimer::new(5);
        assert!(!timer.is_running());
        assert_eq!(timer.formatted_remaining(), "05:00");

        timer.start(None, t0);
        assert!(timer.is_running());
        assert_eq!(timer.tick(t0 + Duration::from_secs(1)), (true, false));
        assert_eq!(timer.formatted_remaining(), "04:59");

        // Completing auto-stops and reloads duration cleanly
        assert_eq!(timer.tick(t0 + Duration::from_secs(300)), (true, true));
        assert!(!timer.is_running());
        assert_eq!(timer.formatted_remaining(), "05:00");
    }

    #[test]
    fn focus_timer_steps_minutes_within_bounds() {
        let mut timer = FocusTimer::new(25);
        timer.step_minutes(5);
        assert_eq!(timer.formatted_remaining(), "30:00");
        timer.step_minutes(-100);
        assert_eq!(timer.formatted_remaining(), "05:00");
    }
}
