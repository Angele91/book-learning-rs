//! The sitting: how long you have been at it, and the rest you earn
//! (v1's `reader/sitting.ts`). No shame: a rest is offered, never forced, and a
//! sitting has no length to fail.
//!
//! `running` → (after `hyperfocus_ms` of present time) the notice is due →
//! `rest` (a countdown of `rest_ms`) → `rest_done` → `running` again.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SittingConfig {
    pub enabled: bool,
    pub rest_ms: i64,
    pub hyperfocus_ms: i64,
}

impl Default for SittingConfig {
    /// v1's defaults.
    fn default() -> Self {
        SittingConfig {
            enabled: true,
            rest_ms: 3 * 60_000,
            hyperfocus_ms: 45 * 60_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Off,
    Running,
    Rest,
    RestDone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sitting {
    pub phase: Phase,
    pub active_ms: i64,
    pub rests: i64,
    pub since_rest_ms: i64,
    pub rest_ends_at: Option<i64>,
    pub rest_left_ms: i64,
    pub hyperfocus_shown: bool,
    /// The rest paused the voice, so ending it should resume it.
    pub paused_voice: bool,
}

impl Sitting {
    pub fn new(config: &SittingConfig) -> Self {
        Sitting {
            phase: if config.enabled { Phase::Running } else { Phase::Off },
            active_ms: 0,
            rests: 0,
            since_rest_ms: 0,
            rest_ends_at: None,
            rest_left_ms: 0,
            hyperfocus_shown: false,
            paused_voice: false,
        }
    }

    /// Resumes a stored sitting (the app restarted mid-sitting).
    pub fn seeded(config: &SittingConfig, active_ms: i64, rests: i64) -> Self {
        Sitting {
            active_ms,
            rests,
            since_rest_ms: if config.enabled { active_ms } else { 0 },
            ..Sitting::new(config)
        }
    }

    /// Adds present time; nothing accrues during a rest.
    pub fn credit(&mut self, present_ms: i64) {
        if present_ms <= 0 || matches!(self.phase, Phase::Rest | Phase::RestDone) {
            return;
        }
        self.active_ms += present_ms;
        self.since_rest_ms += present_ms;
    }

    pub fn hyperfocus_due(&self, config: &SittingConfig) -> bool {
        self.phase == Phase::Running
            && !self.hyperfocus_shown
            && self.since_rest_ms >= config.hyperfocus_ms
    }

    pub fn mark_hyperfocus_shown(&mut self) {
        self.hyperfocus_shown = true;
    }

    pub fn rest_earned(&self, config: &SittingConfig) -> bool {
        self.since_rest_ms >= config.hyperfocus_ms
    }

    pub fn start_rest(&mut self, config: &SittingConfig, now: i64, paused_voice: bool) {
        if self.phase != Phase::Running {
            return;
        }
        self.phase = Phase::Rest;
        self.rests += 1;
        self.since_rest_ms = 0;
        self.rest_ends_at = Some(now + config.rest_ms);
        self.rest_left_ms = config.rest_ms;
        self.hyperfocus_shown = false;
        self.paused_voice = paused_voice;
    }

    pub fn tick_rest(&mut self, now: i64) {
        if self.phase != Phase::Rest {
            return;
        }
        let Some(ends) = self.rest_ends_at else { return };
        self.rest_left_ms = (ends - now).max(0);
        if self.rest_left_ms == 0 {
            self.phase = Phase::RestDone;
        }
    }

    pub fn skip_rest(&mut self) {
        if self.phase == Phase::Rest {
            self.phase = Phase::RestDone;
            self.rest_left_ms = 0;
        }
    }

    pub fn resume(&mut self) {
        if self.phase == Phase::RestDone {
            self.phase = Phase::Running;
            self.rest_ends_at = None;
            self.rest_left_ms = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> SittingConfig {
        SittingConfig {
            enabled: true,
            rest_ms: 3_000,
            hyperfocus_ms: 10_000,
        }
    }

    #[test]
    fn hyperfocus_after_enough_present_time_once() {
        let c = cfg();
        let mut s = Sitting::new(&c);
        s.credit(9_999);
        assert!(!s.hyperfocus_due(&c));
        s.credit(1);
        assert!(s.hyperfocus_due(&c));
        s.mark_hyperfocus_shown();
        assert!(!s.hyperfocus_due(&c), "told once");
        assert!(s.rest_earned(&c), "but the rest is still earned");
    }

    #[test]
    fn a_rest_counts_down_accrues_nothing_and_resets() {
        let c = cfg();
        let mut s = Sitting::new(&c);
        s.credit(10_000);
        s.start_rest(&c, 100, true);
        assert_eq!((s.phase, s.rests, s.since_rest_ms), (Phase::Rest, 1, 0));
        s.credit(5_000);
        assert_eq!(s.active_ms, 10_000, "nothing during a rest");
        s.tick_rest(1_100);
        assert_eq!(s.rest_left_ms, 2_000);
        s.tick_rest(3_100);
        assert_eq!(s.phase, Phase::RestDone);
        s.resume();
        assert_eq!(s.phase, Phase::Running);
        assert!(s.paused_voice);
    }

    #[test]
    fn off_means_no_notices_but_time_still_counts() {
        let c = SittingConfig { enabled: false, ..cfg() };
        let mut s = Sitting::new(&c);
        s.credit(20_000);
        assert_eq!(s.phase, Phase::Off);
        assert!(!s.hyperfocus_due(&c));
        assert_eq!(s.active_ms, 20_000);
    }
}
