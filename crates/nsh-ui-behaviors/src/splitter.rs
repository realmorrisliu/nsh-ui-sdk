//! Pure resizable split-pane state machine.
//!
//! Supports horizontal and vertical orientations, min/max & container-aware
//! clamping, pointer drag resizing with cancel/revert, double-click reset to
//! default size, and keyboard step resizing.

use std::fmt;

/// Split axis orientation for [`SplitterBehavior`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum SplitterOrientation {
    /// Panes are arranged side-by-side; divider moves along the X axis.
    #[default]
    Horizontal,
    /// Panes are stacked top-to-bottom; divider moves along the Y axis.
    Vertical,
}

impl SplitterOrientation {
    /// Returns the canonical kebab-case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}

impl AsRef<str> for SplitterOrientation {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for SplitterOrientation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Configuration for [`SplitterBehavior`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SplitterConfig {
    /// Split axis orientation (default: [`SplitterOrientation::Horizontal`]).
    pub orientation: SplitterOrientation,
    /// Minimum primary pane size in points (default: `120.0`).
    pub min_size: f64,
    /// Optional maximum primary pane size in points (default: `None`).
    pub max_size: Option<f64>,
    /// Minimum size reserved for the secondary pane when container extent is
    /// known (default: `0.0`).
    pub min_secondary_size: f64,
    /// Default primary pane size restored by [`SplitterBehavior::reset`]
    /// (default: `240.0`).
    pub default_size: f64,
    /// Standard keyboard arrow step in points (default: `16.0`).
    pub keyboard_step: f64,
    /// Large keyboard step (e.g. Shift+Arrow or PageUp/PageDown) in points
    /// (default: `64.0`).
    pub large_step: f64,
    /// When `true`, positive pointer delta shrinks the primary pane (useful for
    /// trailing/right or bottom-anchored inspector panes; default: `false`).
    pub inverted: bool,
}

impl Default for SplitterConfig {
    fn default() -> Self {
        Self {
            orientation: SplitterOrientation::Horizontal,
            min_size: 120.0,
            max_size: None,
            min_secondary_size: 0.0,
            default_size: 240.0,
            keyboard_step: 16.0,
            large_step: 64.0,
            inverted: false,
        }
    }
}

impl SplitterConfig {
    /// Creates a new [`SplitterConfig`] with default values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the split orientation.
    pub fn orientation(mut self, orientation: SplitterOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// Sets the minimum primary pane size in points.
    pub fn min_size(mut self, min_size: f64) -> Self {
        self.min_size = min_size;
        self
    }

    /// Sets the maximum primary pane size in points.
    pub fn max_size(mut self, max_size: f64) -> Self {
        self.max_size = Some(max_size);
        self
    }

    /// Sets both minimum and maximum primary pane sizes in points.
    pub fn bounds(mut self, min_size: f64, max_size: f64) -> Self {
        self.min_size = min_size;
        self.max_size = Some(max_size);
        self
    }

    /// Sets the minimum size reserved for the secondary pane.
    pub fn min_secondary_size(mut self, min_secondary_size: f64) -> Self {
        self.min_secondary_size = min_secondary_size;
        self
    }

    /// Sets the default pane size used on initialization and double-click reset.
    pub fn default_size(mut self, default_size: f64) -> Self {
        self.default_size = default_size;
        self
    }

    /// Sets the standard keyboard step in points.
    pub fn keyboard_step(mut self, step: f64) -> Self {
        self.keyboard_step = step;
        self
    }

    /// Sets the large keyboard step in points.
    pub fn large_step(mut self, step: f64) -> Self {
        self.large_step = step;
        self
    }

    /// Marks the pane as trailing/inverted so positive pointer deltas shrink it.
    pub fn inverted(mut self, inverted: bool) -> Self {
        self.inverted = inverted;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SplitterDrag {
    anchor_pos: f64,
    origin_size: f64,
}

/// Pure-Rust resizable split-pane state machine.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitterBehavior {
    config: SplitterConfig,
    size: f64,
    container_extent: Option<f64>,
    drag: Option<SplitterDrag>,
}

impl Default for SplitterBehavior {
    fn default() -> Self {
        Self::new(SplitterConfig::default())
    }
}

impl SplitterBehavior {
    /// Creates a new [`SplitterBehavior`] initialized to the clamped `default_size`.
    pub fn new(config: SplitterConfig) -> Self {
        Self::with_initial_size(config, config.default_size)
    }

    /// Creates a new [`SplitterBehavior`] with an explicit initial size.
    pub fn with_initial_size(config: SplitterConfig, initial_size: f64) -> Self {
        let mut behavior = Self {
            config,
            size: 0.0,
            container_extent: None,
            drag: None,
        };
        behavior.size = behavior.clamp_size(initial_size);
        behavior
    }

    /// Returns the current [`SplitterConfig`].
    pub const fn config(&self) -> &SplitterConfig {
        &self.config
    }

    /// Replaces the [`SplitterConfig`] and re-clamps the current size.
    pub fn set_config(&mut self, config: SplitterConfig) -> f64 {
        self.config = config;
        self.size = self.clamp_size(self.size);
        self.size
    }

    /// Returns the configured [`SplitterOrientation`].
    pub const fn orientation(&self) -> SplitterOrientation {
        self.config.orientation
    }

    /// Returns the current primary pane size in points.
    pub const fn size(&self) -> f64 {
        self.size
    }

    /// Returns `true` while a divider drag is in progress.
    pub const fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Returns the known container extent along the split axis, if set.
    pub const fn container_extent(&self) -> Option<f64> {
        self.container_extent
    }

    /// Updates the container extent along the split axis and re-clamps `size`.
    pub fn set_container_extent(&mut self, extent: Option<f64>) -> f64 {
        self.container_extent = extent.filter(|v| v.is_finite() && *v >= 0.0);
        self.size = self.clamp_size(self.size);
        self.size
    }

    /// Returns the normalized split ratio in `[0.0, 1.0]` when a positive
    /// container extent is known.
    pub fn ratio(&self) -> Option<f64> {
        let extent = self.container_extent?;
        if extent <= 0.0 {
            return None;
        }
        Some((self.size / extent).clamp(0.0, 1.0))
    }

    /// Clamps `size` against `min_size`, `max_size`, and `container_extent - min_secondary_size`.
    pub fn clamp_size(&self, size: f64) -> f64 {
        let min = if self.config.min_size.is_finite() {
            self.config.min_size.max(0.0)
        } else {
            0.0
        };
        let mut max = self
            .config
            .max_size
            .filter(|v| v.is_finite())
            .map(|v| v.max(0.0));

        if let Some(extent) = self.container_extent {
            let min_secondary = if self.config.min_secondary_size.is_finite() {
                self.config.min_secondary_size.max(0.0)
            } else {
                0.0
            };
            let container_max = (extent - min_secondary).max(0.0);
            max = Some(match max {
                Some(m) => m.min(container_max),
                None => container_max,
            });
        }

        let candidate = if size.is_finite() { size } else { min };
        match max {
            Some(hi) if hi < min => hi,
            Some(hi) => candidate.clamp(min, hi),
            None => candidate.max(min),
        }
    }

    /// Sets the primary pane size directly (clamped) and returns the resulting size.
    pub fn set_size(&mut self, size: f64) -> f64 {
        self.size = self.clamp_size(size);
        self.size
    }

    /// Begins a pointer drag gesture at `pointer_pos` (X for horizontal, Y for vertical).
    pub fn begin_drag(&mut self, pointer_pos: f64) {
        let pos = if pointer_pos.is_finite() {
            pointer_pos
        } else {
            0.0
        };
        self.drag = Some(SplitterDrag {
            anchor_pos: pos,
            origin_size: self.size,
        });
    }

    /// Updates an active pointer drag gesture with the latest `pointer_pos`.
    ///
    /// Returns the resulting clamped pane size. If not dragging, returns the
    /// unchanged current size.
    pub fn update_drag(&mut self, pointer_pos: f64) -> f64 {
        let Some(drag) = self.drag else {
            return self.size;
        };
        if !pointer_pos.is_finite() {
            return self.size;
        }
        let delta = pointer_pos - drag.anchor_pos;
        let signed_delta = if self.config.inverted { -delta } else { delta };
        self.size = self.clamp_size(drag.origin_size + signed_delta);
        self.size
    }

    /// Ends the active pointer drag gesture, keeping the current size.
    pub fn end_drag(&mut self) -> f64 {
        self.drag = None;
        self.size
    }

    /// Cancels the active pointer drag gesture and reverts to the size at drag start.
    pub fn cancel_drag(&mut self) -> f64 {
        if let Some(drag) = self.drag.take() {
            self.size = self.clamp_size(drag.origin_size);
        }
        self.size
    }

    /// Resets the primary pane to `config.default_size` (e.g. on divider double-click),
    /// cancelling any in-flight drag.
    pub fn reset(&mut self) -> f64 {
        self.drag = None;
        self.size = self.clamp_size(self.config.default_size);
        self.size
    }

    /// Steps the pane size larger by `keyboard_step` (or `large_step` when `large == true`).
    pub fn step_increase(&mut self, large: bool) -> f64 {
        let step = self.resolve_step(large);
        self.step_by(step)
    }

    /// Steps the pane size smaller by `keyboard_step` (or `large_step` when `large == true`).
    pub fn step_decrease(&mut self, large: bool) -> f64 {
        let step = self.resolve_step(large);
        self.step_by(-step)
    }

    /// Adjusts the pane size by `delta` points (clamped) and returns the new size.
    pub fn step_by(&mut self, delta: f64) -> f64 {
        if !delta.is_finite() {
            return self.size;
        }
        self.size = self.clamp_size(self.size + delta);
        self.size
    }

    fn resolve_step(&self, large: bool) -> f64 {
        let raw = if large {
            self.config.large_step
        } else {
            self.config.keyboard_step
        };
        if raw.is_finite() && raw > 0.0 {
            raw
        } else {
            16.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_clamps_resets_and_cancels() {
        let cfg = SplitterConfig::new()
            .orientation(SplitterOrientation::Horizontal)
            .bounds(150.0, 500.0)
            .default_size(260.0);
        let mut splitter = SplitterBehavior::new(cfg);

        assert_eq!(splitter.size(), 260.0);
        assert!(!splitter.is_dragging());

        splitter.begin_drag(260.0);
        assert!(splitter.is_dragging());
        assert_eq!(splitter.update_drag(340.0), 340.0);
        assert_eq!(splitter.update_drag(900.0), 500.0);
        assert_eq!(splitter.update_drag(10.0), 150.0);
        assert_eq!(splitter.end_drag(), 150.0);
        assert!(!splitter.is_dragging());

        // Double-click reset restores default_size
        assert_eq!(splitter.reset(), 260.0);

        // Cancel drag reverts to origin_size
        splitter.begin_drag(260.0);
        assert_eq!(splitter.update_drag(400.0), 400.0);
        assert_eq!(splitter.cancel_drag(), 260.0);
        assert!(!splitter.is_dragging());
    }

    #[test]
    fn keyboard_step_and_inverted_pane() {
        let cfg = SplitterConfig::new()
            .orientation(SplitterOrientation::Vertical)
            .bounds(100.0, 400.0)
            .default_size(200.0)
            .keyboard_step(20.0)
            .large_step(80.0)
            .inverted(true);
        let mut splitter = SplitterBehavior::new(cfg);

        assert_eq!(splitter.step_increase(false), 220.0);
        assert_eq!(splitter.step_increase(true), 300.0);
        assert_eq!(splitter.step_decrease(false), 280.0);
        assert_eq!(splitter.step_decrease(true), 200.0);

        // Inverted: moving pointer downward (+50) shrinks bottom pane by 50
        splitter.begin_drag(500.0);
        assert_eq!(splitter.update_drag(550.0), 150.0);
        splitter.end_drag();
    }

    #[test]
    fn container_extent_reserves_secondary_pane() {
        let cfg = SplitterConfig::new()
            .min_size(100.0)
            .max_size(600.0)
            .min_secondary_size(200.0)
            .default_size(450.0);
        let mut splitter = SplitterBehavior::new(cfg);
        assert_eq!(splitter.size(), 450.0);

        // Container of 500px with 200px secondary minimum caps primary at 300px
        assert_eq!(splitter.set_container_extent(Some(500.0)), 300.0);
        assert_eq!(splitter.ratio(), Some(0.6));
    }
}
