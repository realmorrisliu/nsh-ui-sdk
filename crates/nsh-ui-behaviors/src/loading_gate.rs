//! Pure loading-visibility state machine enforcing the Kubai 017 anti-flicker
//! timing contract: `300ms` delay before showing a loading indicator, and a
//! `500ms` minimum hold duration once shown.

use std::fmt;

/// Default delay before revealing a loading indicator (Kubai 017: 300ms).
pub const DEFAULT_LOADING_DELAY_MS: u64 = 300;

/// Default minimum duration a loading indicator stays visible once shown (Kubai 017: 500ms).
pub const DEFAULT_LOADING_MIN_HOLD_MS: u64 = 500;

/// Configuration for [`LoadingGate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LoadingGateConfig {
    /// Time in milliseconds work must remain active before showing the indicator.
    pub delay_ms: u64,
    /// Minimum time in milliseconds the indicator stays visible once revealed.
    pub min_hold_ms: u64,
}

impl Default for LoadingGateConfig {
    fn default() -> Self {
        Self {
            delay_ms: DEFAULT_LOADING_DELAY_MS,
            min_hold_ms: DEFAULT_LOADING_MIN_HOLD_MS,
        }
    }
}

impl LoadingGateConfig {
    /// Creates a config with the canonical Kubai 017 defaults (`300ms` delay, `500ms` min hold).
    pub const fn new() -> Self {
        Self {
            delay_ms: DEFAULT_LOADING_DELAY_MS,
            min_hold_ms: DEFAULT_LOADING_MIN_HOLD_MS,
        }
    }

    /// Sets the delay before showing the loading indicator.
    pub const fn delay_ms(mut self, delay_ms: u64) -> Self {
        self.delay_ms = delay_ms;
        self
    }

    /// Sets the minimum hold duration once the loading indicator is shown.
    pub const fn min_hold_ms(mut self, min_hold_ms: u64) -> Self {
        self.min_hold_ms = min_hold_ms;
        self
    }
}

/// Lifecycle phase of a [`LoadingGate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum LoadingPhase {
    /// No active work; indicator hidden.
    #[default]
    Idle,
    /// Work is active, waiting for `delay_ms` before revealing the indicator.
    Pending,
    /// Work is active and the indicator is visible.
    Visible,
    /// Work finished while visible; indicator stays visible until `min_hold_ms` elapses.
    Holding,
}

impl LoadingPhase {
    /// Returns the canonical kebab-case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Pending => "pending",
            Self::Visible => "visible",
            Self::Holding => "holding",
        }
    }

    /// Returns `true` when the loading indicator should be rendered.
    pub const fn is_visible(self) -> bool {
        matches!(self, Self::Visible | Self::Holding)
    }
}

impl AsRef<str> for LoadingPhase {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for LoadingPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Deterministic loading-state gate that prevents sub-300ms spinner flicker and
/// holds visible indicators for at least `500ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LoadingGate {
    config: LoadingGateConfig,
    phase: LoadingPhase,
    started_at_ms: Option<u64>,
    shown_at_ms: Option<u64>,
}

impl Default for LoadingGate {
    fn default() -> Self {
        Self::new(LoadingGateConfig::default())
    }
}

impl LoadingGate {
    /// Creates an idle [`LoadingGate`] with `config`.
    pub const fn new(config: LoadingGateConfig) -> Self {
        Self {
            config,
            phase: LoadingPhase::Idle,
            started_at_ms: None,
            shown_at_ms: None,
        }
    }

    /// Returns the active timing configuration.
    pub const fn config(&self) -> LoadingGateConfig {
        self.config
    }

    /// Returns the current [`LoadingPhase`].
    pub const fn phase(&self) -> LoadingPhase {
        self.phase
    }

    /// Returns `true` when the loading indicator should be visible (`Visible` or `Holding`).
    pub const fn is_visible(&self) -> bool {
        self.phase.is_visible()
    }

    /// Returns `true` while underlying work is still in progress (`Pending` or `Visible`).
    pub const fn is_loading(&self) -> bool {
        matches!(self.phase, LoadingPhase::Pending | LoadingPhase::Visible)
    }

    /// Signals that async work started at `now_ms`. Returns `self.is_visible()`.
    ///
    /// - From `Idle`: enters `Pending` (or `Visible` immediately if `delay_ms == 0`).
    /// - From `Holding`: resumes `Visible` seamlessly without resetting `shown_at_ms`.
    /// - From `Pending` / `Visible`: idempotent no-op.
    pub fn begin(&mut self, now_ms: u64) -> bool {
        match self.phase {
            LoadingPhase::Idle => {
                self.started_at_ms = Some(now_ms);
                if self.config.delay_ms == 0 {
                    self.phase = LoadingPhase::Visible;
                    self.shown_at_ms = Some(now_ms);
                } else {
                    self.phase = LoadingPhase::Pending;
                    self.shown_at_ms = None;
                }
            }
            LoadingPhase::Holding => {
                self.phase = LoadingPhase::Visible;
            }
            LoadingPhase::Pending | LoadingPhase::Visible => {}
        }
        self.is_visible()
    }

    /// Signals that async work completed at `now_ms`. Returns `self.is_visible()`.
    ///
    /// - From `Pending`: returns straight to `Idle` (indicator never flashed).
    /// - From `Visible`: returns to `Idle` if `min_hold_ms` already elapsed,
    ///   otherwise enters `Holding` until `shown_at_ms + min_hold_ms`.
    pub fn end(&mut self, now_ms: u64) -> bool {
        match self.phase {
            LoadingPhase::Idle | LoadingPhase::Holding => {}
            LoadingPhase::Pending => {
                self.phase = LoadingPhase::Idle;
                self.started_at_ms = None;
                self.shown_at_ms = None;
            }
            LoadingPhase::Visible => {
                let elapsed = self
                    .shown_at_ms
                    .map_or(self.config.min_hold_ms, |t| now_ms.saturating_sub(t));
                if elapsed >= self.config.min_hold_ms {
                    self.phase = LoadingPhase::Idle;
                    self.started_at_ms = None;
                    self.shown_at_ms = None;
                } else {
                    self.phase = LoadingPhase::Holding;
                }
            }
        }
        self.is_visible()
    }

    /// Advances scheduled transitions at `now_ms`. Returns `self.is_visible()`.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        match self.phase {
            LoadingPhase::Pending => {
                if let Some(started) = self.started_at_ms
                    && now_ms.saturating_sub(started) >= self.config.delay_ms
                {
                    self.phase = LoadingPhase::Visible;
                    self.shown_at_ms = Some(now_ms);
                }
            }
            LoadingPhase::Holding => {
                if let Some(shown) = self.shown_at_ms
                    && now_ms.saturating_sub(shown) >= self.config.min_hold_ms
                {
                    self.phase = LoadingPhase::Idle;
                    self.started_at_ms = None;
                    self.shown_at_ms = None;
                }
            }
            LoadingPhase::Idle | LoadingPhase::Visible => {}
        }
        self.is_visible()
    }

    /// Returns the next deadline timestamp (ms) requiring a [`LoadingGate::tick`], if any.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        match self.phase {
            LoadingPhase::Pending => self
                .started_at_ms
                .map(|t| t.saturating_add(self.config.delay_ms)),
            LoadingPhase::Holding => self
                .shown_at_ms
                .map(|t| t.saturating_add(self.config.min_hold_ms)),
            LoadingPhase::Idle | LoadingPhase::Visible => None,
        }
    }

    /// Immediately resets the gate to `Idle`, hiding any active indicator.
    pub fn reset(&mut self) {
        self.phase = LoadingPhase::Idle;
        self.started_at_ms = None;
        self.shown_at_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_request_under_300ms_never_shows_indicator() {
        let mut gate = LoadingGate::default();
        assert_eq!(gate.phase(), LoadingPhase::Idle);
        assert!(!gate.is_visible());

        assert!(!gate.begin(1_000));
        assert_eq!(gate.phase(), LoadingPhase::Pending);
        assert_eq!(gate.next_deadline_ms(), Some(1_300));

        assert!(!gate.tick(1_250));
        assert!(!gate.end(1_250));
        assert_eq!(gate.phase(), LoadingPhase::Idle);
        assert!(!gate.is_visible());
        assert_eq!(gate.next_deadline_ms(), None);
    }

    #[test]
    fn slow_request_shows_at_300ms_and_holds_for_at_least_500ms() {
        let mut gate = LoadingGate::default();
        assert!(!gate.begin(1_000));
        assert!(!gate.tick(1_299));
        assert!(gate.tick(1_300));
        assert_eq!(gate.phase(), LoadingPhase::Visible);
        assert!(gate.is_visible());

        // Work finishes 100ms after indicator became visible -> must hold until 1300 + 500 = 1800ms.
        assert!(gate.end(1_400));
        assert_eq!(gate.phase(), LoadingPhase::Holding);
        assert!(gate.is_visible());
        assert!(!gate.is_loading());
        assert_eq!(gate.next_deadline_ms(), Some(1_800));

        assert!(gate.tick(1_799));
        assert!(!gate.tick(1_800));
        assert_eq!(gate.phase(), LoadingPhase::Idle);
        assert!(!gate.is_visible());
    }

    #[test]
    fn long_request_past_min_hold_hides_immediately_on_end() {
        let mut gate = LoadingGate::default();
        gate.begin(1_000);
        assert!(gate.tick(1_300));
        // Finishes at 2_000ms (700ms visible >= 500ms min hold) -> hides immediately.
        assert!(!gate.end(2_000));
        assert_eq!(gate.phase(), LoadingPhase::Idle);
    }

    #[test]
    fn restarting_during_holding_stays_visible_without_flicker() {
        let mut gate = LoadingGate::default();
        gate.begin(1_000);
        gate.tick(1_300);
        assert!(gate.end(1_400));
        assert_eq!(gate.phase(), LoadingPhase::Holding);

        // New work starts at 1_500ms while holding -> seamlessly returns to Visible.
        assert!(gate.begin(1_500));
        assert_eq!(gate.phase(), LoadingPhase::Visible);
        assert!(gate.is_loading());
        // Ends at 1_850ms (550ms since shown_at 1_300ms) -> hides immediately.
        assert!(!gate.end(1_850));
        assert_eq!(gate.phase(), LoadingPhase::Idle);
    }

    #[test]
    fn late_tick_starts_min_hold_from_actual_visibility_time() {
        let mut gate = LoadingGate::default();
        gate.begin(0);
        // Host delivers tick late at 900ms -> indicator becomes visible at 900ms.
        assert!(gate.tick(900));
        assert_eq!(gate.phase(), LoadingPhase::Visible);

        // Work ends 1ms later -> must hold full 500ms until 1400ms.
        assert!(gate.end(901));
        assert_eq!(gate.phase(), LoadingPhase::Holding);
        assert_eq!(gate.next_deadline_ms(), Some(1_400));
        assert!(gate.tick(1_399));
        assert!(!gate.tick(1_400));
        assert_eq!(gate.phase(), LoadingPhase::Idle);
    }
}
