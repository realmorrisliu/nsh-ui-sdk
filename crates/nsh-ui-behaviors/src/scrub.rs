//! Pure pointer drag-to-scrub numeric value state machine.
//!
//! Supports configurable sensitivity, precision modifier (e.g. Shift) without
//! mid-drag value jumps, min/max/step clamping, draft preview vs final commit,
//! and Escape cancel/revert.

/// Configuration for [`ScrubController`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ScrubConfig {
    /// Optional inclusive lower bound.
    pub min: Option<f64>,
    /// Optional inclusive upper bound.
    pub max: Option<f64>,
    /// Optional snapping increment (e.g. `0.5` or `1.0`). Non-positive or
    /// non-finite values are treated as unsnapped.
    pub step: Option<f64>,
    /// Value units changed per pointer point during normal scrubbing (default: `1.0`).
    pub sensitivity: f64,
    /// Multiplier applied to `sensitivity` while the precision modifier (Shift)
    /// is active (default: `0.1`).
    pub precision_multiplier: f64,
    /// Minimum pointer travel in points from the initial press before scrubbing
    /// engages (default: `0.0`).
    pub drag_threshold: f64,
}

impl Default for ScrubConfig {
    fn default() -> Self {
        Self {
            min: None,
            max: None,
            step: None,
            sensitivity: 1.0,
            precision_multiplier: 0.1,
            drag_threshold: 0.0,
        }
    }
}

impl ScrubConfig {
    /// Creates a new [`ScrubConfig`] with default values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the inclusive minimum value.
    pub fn min(mut self, min: f64) -> Self {
        self.min = Some(min);
        self
    }

    /// Sets the inclusive maximum value.
    pub fn max(mut self, max: f64) -> Self {
        self.max = Some(max);
        self
    }

    /// Sets both inclusive minimum and maximum bounds.
    pub fn range(mut self, min: f64, max: f64) -> Self {
        self.min = Some(min);
        self.max = Some(max);
        self
    }

    /// Sets the snapping step increment.
    pub fn step(mut self, step: f64) -> Self {
        self.step = Some(step);
        self
    }

    /// Sets the normal scrub sensitivity (value units per pointer point).
    pub fn sensitivity(mut self, sensitivity: f64) -> Self {
        self.sensitivity = sensitivity;
        self
    }

    /// Sets the precision modifier multiplier (applied when Shift is held).
    pub fn precision_multiplier(mut self, multiplier: f64) -> Self {
        self.precision_multiplier = multiplier;
        self
    }

    /// Sets the pointer travel threshold in points before scrubbing engages.
    pub fn drag_threshold(mut self, threshold: f64) -> Self {
        self.drag_threshold = threshold.max(0.0);
        self
    }

    /// Clamps `value` to `[min, max]` and snaps it to `step` if configured.
    pub fn clamp_and_snap(&self, value: f64) -> f64 {
        let (lo, hi) = self.normalized_bounds();
        if value.is_nan() {
            return self.fallback_value();
        }
        if value.is_infinite() {
            return if value.is_sign_positive() {
                hi.unwrap_or_else(|| self.fallback_value())
            } else {
                lo.unwrap_or_else(|| self.fallback_value())
            };
        }

        let mut v = value;
        if let Some(min) = lo
            && v < min
        {
            v = min;
        }
        if let Some(max) = hi
            && v > max
        {
            v = max;
        }

        if let Some(step) = self.step
            && step.is_finite()
            && step > 0.0
        {
            let base = lo.unwrap_or(0.0);
            let steps = ((v - base) / step).round();
            let snapped = base + steps * step;
            if snapped.is_finite() {
                let scaled = snapped * 1e10;
                v = if scaled.is_finite() {
                    scaled.round() / 1e10
                } else {
                    snapped
                };
            }
        }

        if let Some(min) = lo
            && v < min
        {
            v = min;
        }
        if let Some(max) = hi
            && v > max
        {
            v = max;
        }
        // Normalize -0.0 to 0.0 for deterministic display & comparisons.
        if v == 0.0 { 0.0 } else { v }
    }

    fn normalized_bounds(&self) -> (Option<f64>, Option<f64>) {
        let lo = self.min.filter(|v| v.is_finite());
        let hi = self.max.filter(|v| v.is_finite());
        match (lo, hi) {
            (Some(a), Some(b)) if a > b => (Some(b), Some(a)),
            other => other,
        }
    }

    fn fallback_value(&self) -> f64 {
        let (lo, hi) = self.normalized_bounds();
        lo.or(hi).unwrap_or(0.0)
    }

    fn effective_sensitivity(&self, precise: bool) -> f64 {
        let base = if self.sensitivity.is_finite() {
            self.sensitivity
        } else {
            1.0
        };
        if precise {
            let mult = if self.precision_multiplier.is_finite() {
                self.precision_multiplier
            } else {
                0.1
            };
            base * mult
        } else {
            base
        }
    }
}

/// Observable state of a [`ScrubController`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ScrubState {
    /// No active pointer scrub gesture.
    #[default]
    Idle,
    /// Active pointer scrub gesture with draft preview.
    Scrubbing {
        /// Original value when the gesture began (restored on cancel).
        origin_value: f64,
        /// Current clamped & snapped preview value.
        draft_value: f64,
        /// Whether the precision modifier (Shift) was active on the last update.
        precise: bool,
        /// Whether pointer travel has crossed `drag_threshold`.
        engaged: bool,
    },
}

/// Result returned when a scrub gesture is committed via [`ScrubController::commit`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ScrubCommit {
    /// Value before the scrub gesture started.
    pub previous: f64,
    /// Final committed value after clamping and snapping.
    pub value: f64,
    /// Whether `value` differs from `previous`.
    pub changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ActiveScrub {
    origin_value: f64,
    start_pos: f64,
    last_pos: f64,
    raw_value: f64,
    draft_value: f64,
    precise: bool,
    engaged: bool,
}

/// Pure-Rust pointer drag-to-scrub numeric state machine.
///
/// Tracks incremental pointer motion so toggling the precision modifier (Shift)
/// mid-drag smoothly scales subsequent motion without causing value jumps.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrubController {
    config: ScrubConfig,
    active: Option<ActiveScrub>,
}

impl Default for ScrubController {
    fn default() -> Self {
        Self::new(ScrubConfig::default())
    }
}

impl ScrubController {
    /// Creates a new [`ScrubController`] in [`ScrubState::Idle`].
    pub fn new(config: ScrubConfig) -> Self {
        Self {
            config,
            active: None,
        }
    }

    /// Returns the current [`ScrubConfig`].
    pub const fn config(&self) -> &ScrubConfig {
        &self.config
    }

    /// Replaces the [`ScrubConfig`] and re-clamps any active draft value.
    pub fn set_config(&mut self, config: ScrubConfig) {
        self.config = config;
        if let Some(active) = &mut self.active {
            active.draft_value = self.config.clamp_and_snap(active.raw_value);
        }
    }

    /// Returns a snapshot of the current [`ScrubState`].
    pub fn state(&self) -> ScrubState {
        match self.active {
            None => ScrubState::Idle,
            Some(a) => ScrubState::Scrubbing {
                origin_value: a.origin_value,
                draft_value: a.draft_value,
                precise: a.precise,
                engaged: a.engaged,
            },
        }
    }

    /// Returns `true` while a scrub gesture is active.
    pub const fn is_scrubbing(&self) -> bool {
        self.active.is_some()
    }

    /// Returns the current draft preview value if scrubbing, or `None` when idle.
    pub fn draft_value(&self) -> Option<f64> {
        self.active.map(|a| a.draft_value)
    }

    /// Returns the original value recorded at [`ScrubController::begin`], if scrubbing.
    pub fn origin_value(&self) -> Option<f64> {
        self.active.map(|a| a.origin_value)
    }

    /// Clamps and snaps `value` using the current [`ScrubConfig`].
    pub fn clamp_value(&self, value: f64) -> f64 {
        self.config.clamp_and_snap(value)
    }

    /// Starts a new scrub gesture from `initial_value` and `pointer_pos`.
    pub fn begin(&mut self, initial_value: f64, pointer_pos: f64) {
        let origin = if initial_value.is_finite() {
            initial_value
        } else {
            self.config.fallback_value()
        };
        let pos = if pointer_pos.is_finite() {
            pointer_pos
        } else {
            0.0
        };
        let engaged = self.config.drag_threshold <= 0.0;
        self.active = Some(ActiveScrub {
            origin_value: origin,
            start_pos: pos,
            last_pos: pos,
            raw_value: origin,
            draft_value: origin,
            precise: false,
            engaged,
        });
    }

    /// Updates the active scrub gesture with the latest absolute `pointer_pos`
    /// and whether the precision modifier (Shift) is currently held.
    ///
    /// Returns the updated draft preview value, or `None` if idle.
    pub fn update(&mut self, pointer_pos: f64, precise: bool) -> Option<f64> {
        let active = self.active.as_mut()?;
        if !pointer_pos.is_finite() {
            return Some(active.draft_value);
        }

        if !active.engaged {
            let travel = (pointer_pos - active.start_pos).abs();
            if travel < self.config.drag_threshold {
                active.last_pos = pointer_pos;
                active.precise = precise;
                return Some(active.draft_value);
            }
            active.engaged = true;
            active.last_pos = active.start_pos;
        }

        let delta = pointer_pos - active.last_pos;
        active.last_pos = pointer_pos;
        active.precise = precise;

        self.apply_delta(delta, precise)
    }

    /// Updates the active scrub gesture by a relative pointer `delta` (in points).
    ///
    /// Returns the updated draft preview value, or `None` if idle.
    pub fn update_delta(&mut self, delta: f64, precise: bool) -> Option<f64> {
        let active = self.active.as_mut()?;
        if !delta.is_finite() {
            return Some(active.draft_value);
        }
        let next_pos = active.last_pos + delta;
        self.update(next_pos, precise)
    }

    fn apply_delta(&mut self, delta: f64, precise: bool) -> Option<f64> {
        let active = self.active.as_mut()?;
        let sens = self.config.effective_sensitivity(precise);
        let next_raw = active.raw_value + delta * sens;
        let (lo, hi) = self.config.normalized_bounds();
        // Clamp raw_value to bounds so dragging past min/max doesn't build up
        // dead overhang when reversing direction.
        active.raw_value = match (lo, hi) {
            (Some(min), Some(max)) => next_raw.clamp(min, max),
            (Some(min), None) => next_raw.max(min),
            (None, Some(max)) => next_raw.min(max),
            (None, None) => next_raw,
        };
        active.draft_value = self.config.clamp_and_snap(active.raw_value);
        Some(active.draft_value)
    }

    /// Commits the active scrub gesture, returning to [`ScrubState::Idle`].
    ///
    /// Returns `None` if no gesture was active.
    pub fn commit(&mut self) -> Option<ScrubCommit> {
        let active = self.active.take()?;
        let value = if active.engaged {
            active.draft_value
        } else {
            active.origin_value
        };
        let changed = (value - active.origin_value).abs() > f64::EPSILON;
        Some(ScrubCommit {
            previous: active.origin_value,
            value,
            changed,
        })
    }

    /// Cancels the active scrub gesture (e.g. on Escape), returning to
    /// [`ScrubState::Idle`] and yielding the original value to revert to.
    ///
    /// Returns `None` if no gesture was active.
    pub fn cancel(&mut self) -> Option<f64> {
        self.active.take().map(|a| a.origin_value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_scrub_clamps_snaps_and_commits() {
        let cfg = ScrubConfig::new()
            .range(0.0, 100.0)
            .step(5.0)
            .sensitivity(0.5);
        let mut ctrl = ScrubController::new(cfg);

        assert_eq!(ctrl.state(), ScrubState::Idle);
        assert_eq!(ctrl.update(10.0, false), None);

        ctrl.begin(20.0, 100.0);
        assert!(ctrl.is_scrubbing());
        assert_eq!(ctrl.draft_value(), Some(20.0));

        // +30px * 0.5 = +15 -> 35.0
        assert_eq!(ctrl.update(130.0, false), Some(35.0));
        // +5px * 0.5 = +2.5 -> raw 37.5 -> snaps to 40.0
        assert_eq!(ctrl.update(135.0, false), Some(40.0));
        // Over-drag clamps to 100.0 without building overhang
        assert_eq!(ctrl.update(500.0, false), Some(100.0));
        // Reversing by -20px * 0.5 = -10 immediately drops to 90.0
        assert_eq!(ctrl.update(480.0, false), Some(90.0));

        let commit = ctrl.commit().expect("should commit");
        assert_eq!(commit.previous, 20.0);
        assert_eq!(commit.value, 90.0);
        assert!(commit.changed);
        assert_eq!(ctrl.state(), ScrubState::Idle);
    }

    #[test]
    fn precision_modifier_scales_without_jumping() {
        let cfg = ScrubConfig::new()
            .sensitivity(1.0)
            .precision_multiplier(0.1);
        let mut ctrl = ScrubController::new(cfg);

        ctrl.begin(10.0, 0.0);
        assert_eq!(ctrl.update(50.0, false), Some(60.0));

        // Engage Shift mid-drag: +10px * 0.1 = +1.0 -> 61.0 (no jump back!)
        let v = ctrl.update(60.0, true).expect("draft");
        assert!((v - 61.0).abs() < 1e-9);

        // Release Shift: +10px * 1.0 = +10.0 -> 71.0
        let v2 = ctrl.update(70.0, false).expect("draft");
        assert!((v2 - 71.0).abs() < 1e-9);
    }

    #[test]
    fn cancel_reverts_to_origin_value() {
        let mut ctrl = ScrubController::new(ScrubConfig::new().range(0.0, 50.0));
        ctrl.begin(12.5, 0.0);
        assert_eq!(ctrl.update(20.0, false), Some(32.5));
        assert_eq!(ctrl.cancel(), Some(12.5));
        assert!(!ctrl.is_scrubbing());
        assert_eq!(ctrl.draft_value(), None);
        assert_eq!(ctrl.commit(), None);
    }

    #[test]
    fn drag_threshold_prevents_accidental_scrub_on_click() {
        let cfg = ScrubConfig::new().drag_threshold(4.0).sensitivity(1.0);
        let mut ctrl = ScrubController::new(cfg);

        ctrl.begin(10.0, 100.0);
        assert_eq!(ctrl.update(102.0, false), Some(10.0));
        assert!(matches!(
            ctrl.state(),
            ScrubState::Scrubbing { engaged: false, .. }
        ));

        // Crossing threshold engages and applies displacement from start_pos
        assert_eq!(ctrl.update(105.0, false), Some(15.0));
        assert!(matches!(
            ctrl.state(),
            ScrubState::Scrubbing { engaged: true, .. }
        ));
    }

    #[test]
    fn handles_non_finite_and_inverted_bounds_safely() {
        let cfg = ScrubConfig::new().range(100.0, 10.0).step(-2.0);
        let mut ctrl = ScrubController::new(cfg);

        ctrl.begin(f64::NAN, f64::INFINITY);
        assert_eq!(ctrl.draft_value(), Some(10.0));
        assert_eq!(ctrl.update(f64::NAN, false), Some(10.0));
        assert_eq!(ctrl.update_delta(50.0, false), Some(60.0));
        assert_eq!(ctrl.update_delta(100.0, false), Some(100.0));
    }

    #[test]
    fn relative_deltas_accumulate_across_drag_threshold() {
        let mut scrub = ScrubController::new(ScrubConfig::new().drag_threshold(4.0));
        scrub.begin(10.0, 0.0);
        for _ in 0..3 {
            assert_eq!(scrub.update_delta(1.0, false), Some(10.0));
            assert!(matches!(
                scrub.state(),
                ScrubState::Scrubbing { engaged: false, .. }
            ));
        }
        assert_eq!(scrub.update_delta(1.0, false), Some(14.0));
        assert!(matches!(
            scrub.state(),
            ScrubState::Scrubbing { engaged: true, .. }
        ));
    }

    #[test]
    fn trims_binary_fp_noise_and_clamps_infinities() {
        let cfg = ScrubConfig::new()
            .range(0.0, 10.0)
            .step(0.1)
            .sensitivity(0.1);
        let mut ctrl = ScrubController::new(cfg);
        ctrl.begin(0.0, 0.0);
        // 3 steps of 0.1 must yield exact 0.3, not 0.30000000000000004.
        assert_eq!(ctrl.update(3.0, false), Some(0.3));
        assert_eq!(cfg.clamp_and_snap(f64::INFINITY), 10.0);
        assert_eq!(cfg.clamp_and_snap(f64::NEG_INFINITY), 0.0);
        assert_eq!(cfg.clamp_and_snap(f64::NAN), 0.0);
    }
}
