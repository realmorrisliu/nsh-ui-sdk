//! Pure viewport safe-area avoidance and positioning math for popups,
//! menus, and cursor-following tooltips (Kubai 026).

use std::fmt;

/// Default viewport safe-area inset on all four edges in points (Kubai 026: `16px`).
pub const DEFAULT_VIEWPORT_INSET: f64 = 16.0;

/// Default gap between anchor trigger and popup in points (Kubai 026: `8px`).
pub const DEFAULT_ANCHOR_OFFSET: f64 = 8.0;

/// Default horizontal hysteresis in points before a cursor-following tooltip flips
/// back from left to right near the viewport edge (Kubai 026: `24px`).
pub const DEFAULT_CURSOR_HYSTERESIS: f64 = 24.0;

/// 2D rectangle in logical viewport coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PopupRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl PopupRect {
    /// Creates a new rectangle.
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Creates a zero-size point rectangle at `(x, y)`.
    pub const fn point(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            width: 0.0,
            height: 0.0,
        }
    }

    /// Right edge (`x + width`).
    pub fn right(self) -> f64 {
        self.x + self.width.max(0.0)
    }

    /// Bottom edge (`y + height`).
    pub fn bottom(self) -> f64 {
        self.y + self.height.max(0.0)
    }

    /// Horizontal center (`x + width / 2`).
    pub fn center_x(self) -> f64 {
        self.x + self.width.max(0.0) * 0.5
    }

    /// Vertical center (`y + height / 2`).
    pub fn center_y(self) -> f64 {
        self.y + self.height.max(0.0) * 0.5
    }
}

/// 2D dimensions in logical points.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PopupSize {
    pub width: f64,
    pub height: f64,
}

impl PopupSize {
    /// Creates a new size.
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

/// Viewport safe-area margins and optional sticky top/bottom fixed-bar insets
/// deducted before positioning non-modal overlays (Kubai 026).
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ViewportInsets {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
    /// Height of a fixed sticky top navigation/header bar to avoid.
    pub top_fixed_bar: f64,
    /// Height of a fixed bottom bar (tab bar, player bar, composer) to avoid.
    pub bottom_fixed_bar: f64,
}

impl Default for ViewportInsets {
    fn default() -> Self {
        Self::uniform(DEFAULT_VIEWPORT_INSET)
    }
}

impl ViewportInsets {
    /// Uniform viewport edge inset on all four sides (`16px` default), zero fixed bars.
    pub const fn uniform(inset: f64) -> Self {
        Self {
            top: inset,
            right: inset,
            bottom: inset,
            left: inset,
            top_fixed_bar: 0.0,
            bottom_fixed_bar: 0.0,
        }
    }

    /// Modal safe-area insets (ignores fixed bars because the modal backdrop owns the viewport).
    pub const fn modal(inset: f64) -> Self {
        Self::uniform(inset)
    }

    /// Deducts a sticky top fixed bar height from the usable safe area.
    pub const fn with_top_fixed_bar(mut self, height: f64) -> Self {
        self.top_fixed_bar = height;
        self
    }

    /// Deducts a sticky bottom fixed bar height from the usable safe area.
    pub const fn with_bottom_fixed_bar(mut self, height: f64) -> Self {
        self.bottom_fixed_bar = height;
        self
    }

    /// Computes the usable viewport safe-area rectangle after deducting edge
    /// insets and fixed top/bottom bars.
    pub fn safe_rect(self, viewport: PopupSize) -> PopupRect {
        let vw = sanitize_non_negative(viewport.width);
        let vh = sanitize_non_negative(viewport.height);
        let left = sanitize_non_negative(self.left);
        let right = sanitize_non_negative(self.right);
        let top = sanitize_non_negative(self.top) + sanitize_non_negative(self.top_fixed_bar);
        let bottom =
            sanitize_non_negative(self.bottom) + sanitize_non_negative(self.bottom_fixed_bar);

        let safe_x = left.min(vw);
        let safe_y = top.min(vh);
        let safe_right = (vw - right).max(safe_x);
        let safe_bottom = (vh - bottom).max(safe_y);

        PopupRect::new(safe_x, safe_y, safe_right - safe_x, safe_bottom - safe_y)
    }
}

/// Primary side on which a popup is placed relative to its anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum PopupSide {
    Top,
    #[default]
    Bottom,
    Left,
    Right,
}

impl PopupSide {
    /// Returns the opposite side (used for flip fallback and `transform-origin`).
    pub const fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    /// Returns the canonical kebab-case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

impl AsRef<str> for PopupSide {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for PopupSide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Cross-axis alignment of a popup relative to its anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum PopupAlign {
    #[default]
    Start,
    Center,
    End,
}

impl PopupAlign {
    /// Returns the canonical kebab-case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Center => "center",
            Self::End => "end",
        }
    }
}

impl AsRef<str> for PopupAlign {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for PopupAlign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Preferred popup placement (`side` + `align`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PopupPlacement {
    pub side: PopupSide,
    pub align: PopupAlign,
}

impl PopupPlacement {
    pub const fn new(side: PopupSide, align: PopupAlign) -> Self {
        Self { side, align }
    }

    pub const fn bottom_start() -> Self {
        Self::new(PopupSide::Bottom, PopupAlign::Start)
    }

    pub const fn bottom_center() -> Self {
        Self::new(PopupSide::Bottom, PopupAlign::Center)
    }

    pub const fn bottom_end() -> Self {
        Self::new(PopupSide::Bottom, PopupAlign::End)
    }

    pub const fn top_start() -> Self {
        Self::new(PopupSide::Top, PopupAlign::Start)
    }

    pub const fn top_center() -> Self {
        Self::new(PopupSide::Top, PopupAlign::Center)
    }

    pub const fn right_start() -> Self {
        Self::new(PopupSide::Right, PopupAlign::Start)
    }

    pub const fn left_start() -> Self {
        Self::new(PopupSide::Left, PopupAlign::Start)
    }
}

/// Input parameters for [`compute_popup_position`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PopupPositionInput {
    pub anchor: PopupRect,
    pub popup: PopupSize,
    pub viewport: PopupSize,
    pub placement: PopupPlacement,
    /// Gap between anchor and popup along the primary axis (default: `8.0`).
    pub offset: f64,
    /// Safe-area margins and optional sticky fixed bars (default: `16.0` all around).
    pub insets: ViewportInsets,
}

impl PopupPositionInput {
    /// Creates a positioning input with default `8px` anchor offset and `16px` viewport insets.
    pub fn new(anchor: PopupRect, popup: PopupSize, viewport: PopupSize) -> Self {
        Self {
            anchor,
            popup,
            viewport,
            placement: PopupPlacement::bottom_start(),
            offset: DEFAULT_ANCHOR_OFFSET,
            insets: ViewportInsets::default(),
        }
    }

    pub const fn placement(mut self, placement: PopupPlacement) -> Self {
        self.placement = placement;
        self
    }

    pub const fn offset(mut self, offset: f64) -> Self {
        self.offset = offset;
        self
    }

    pub const fn insets(mut self, insets: ViewportInsets) -> Self {
        self.insets = insets;
        self
    }
}

/// Computed safe-area-aware popup layout returned by [`compute_popup_position`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PopupPosition {
    /// Clamped top-left X coordinate in viewport points.
    pub x: f64,
    /// Clamped top-left Y coordinate in viewport points.
    pub y: f64,
    /// Final resolved side after flip evaluation.
    pub side: PopupSide,
    /// Edge of the popup closest to the anchor trigger for scale/reveal `transform-origin`.
    pub transform_origin_side: PopupSide,
    /// `true` if the popup flipped to the opposite side due to overflow.
    pub flipped: bool,
    /// `true` if the popup was shifted along the viewport edge to stay in the safe area.
    pub shifted: bool,
    /// Optional clamped height when the popup exceeds available vertical space (enable internal scroll).
    pub max_height: Option<f64>,
    /// Optional clamped width when the popup exceeds available horizontal safe width.
    pub max_width: Option<f64>,
    /// `true` when `max_height` was constrained and the popup body should scroll internally.
    pub scrollable: bool,
    /// Cross-axis offset (from popup origin) pointing toward the anchor's center for arrow alignment.
    pub arrow_offset: f64,
    /// `true` if the anchor has scrolled completely behind a top or bottom fixed bar.
    pub anchor_occluded: bool,
}

/// Returns `true` when `anchor` is completely hidden behind a sticky top or
/// bottom fixed bar (Kubai 026: non-modal floating overlays should hide rather
/// than float over fixed chrome).
pub fn is_anchor_occluded_by_fixed_bars(
    anchor: PopupRect,
    viewport: PopupSize,
    insets: ViewportInsets,
) -> bool {
    let top_bar = sanitize_non_negative(insets.top_fixed_bar);
    let bottom_bar = sanitize_non_negative(insets.bottom_fixed_bar);
    let vh = sanitize_non_negative(viewport.height);

    let under_top = top_bar > 0.0 && anchor.bottom() <= top_bar;
    let under_bottom = bottom_bar > 0.0 && anchor.y >= (vh - bottom_bar).max(0.0);
    under_top || under_bottom
}

/// Computes a safe-area-constrained popup position using the Kubai 026 pipeline:
/// **safe area -> flip -> shift -> max-height scroll fallback**, returning the
/// resolved `transform_origin_side`, arrow center offset, and fixed-bar occlusion.
pub fn compute_popup_position(input: PopupPositionInput) -> PopupPosition {
    let safe = input.insets.safe_rect(input.viewport);
    let offset = if input.offset.is_finite() {
        input.offset
    } else {
        DEFAULT_ANCHOR_OFFSET
    };
    let pw = sanitize_non_negative(input.popup.width);
    let ph = sanitize_non_negative(input.popup.height);
    let anchor = input.anchor;

    let space_below = (safe.bottom() - (anchor.bottom() + offset)).max(0.0);
    let space_above = ((anchor.y - offset) - safe.y).max(0.0);
    let space_right = (safe.right() - (anchor.right() + offset)).max(0.0);
    let space_left = ((anchor.x - offset) - safe.x).max(0.0);

    // 1. Flip if preferred side overflows and opposite side has strictly more space.
    let preferred = input.placement.side;
    let side = match preferred {
        PopupSide::Bottom if ph > space_below && space_above > space_below => PopupSide::Top,
        PopupSide::Top if ph > space_above && space_below > space_above => PopupSide::Bottom,
        PopupSide::Right if pw > space_right && space_left > space_right => PopupSide::Left,
        PopupSide::Left if pw > space_left && space_right > space_left => PopupSide::Right,
        _ => preferred,
    };
    let flipped = side != preferred;

    // 2. Max-height / max-width scroll fallback on the chosen side.
    let available_height = match side {
        PopupSide::Bottom => space_below.min(safe.height),
        PopupSide::Top => space_above.min(safe.height),
        PopupSide::Left | PopupSide::Right => safe.height,
    };
    let (eff_h, max_height, scrollable) = if ph > available_height {
        (available_height, Some(available_height), true)
    } else {
        (ph, None, false)
    };

    let (eff_w, max_width) = if pw > safe.width {
        (safe.width, Some(safe.width))
    } else {
        (pw, None)
    };

    // 3. Compute unshifted coordinates for resolved side & alignment.
    let raw_x = match side {
        PopupSide::Right => anchor.right() + offset,
        PopupSide::Left => anchor.x - eff_w - offset,
        PopupSide::Top | PopupSide::Bottom => match input.placement.align {
            PopupAlign::Start => anchor.x,
            PopupAlign::Center => anchor.center_x() - eff_w * 0.5,
            PopupAlign::End => anchor.right() - eff_w,
        },
    };
    let raw_y = match side {
        PopupSide::Bottom => anchor.bottom() + offset,
        PopupSide::Top => anchor.y - eff_h - offset,
        PopupSide::Left | PopupSide::Right => match input.placement.align {
            PopupAlign::Start => anchor.y,
            PopupAlign::Center => anchor.center_y() - eff_h * 0.5,
            PopupAlign::End => anchor.bottom() - eff_h,
        },
    };

    // 4. Shift into the safe area.
    let max_x = (safe.right() - eff_w).max(safe.x);
    let max_y = (safe.bottom() - eff_h).max(safe.y);
    let x = raw_x.clamp(safe.x, max_x);
    let y = raw_y.clamp(safe.y, max_y);
    let shifted = (x - raw_x).abs() > 1e-6 || (y - raw_y).abs() > 1e-6;

    // 5. Arrow offset pointing to anchor center relative to popup origin.
    let arrow_offset = match side {
        PopupSide::Top | PopupSide::Bottom => (anchor.center_x() - x).clamp(0.0, eff_w),
        PopupSide::Left | PopupSide::Right => (anchor.center_y() - y).clamp(0.0, eff_h),
    };

    PopupPosition {
        x,
        y,
        side,
        transform_origin_side: side.opposite(),
        flipped,
        shifted,
        max_height,
        max_width,
        scrollable,
        arrow_offset,
        anchor_occluded: is_anchor_occluded_by_fixed_bars(anchor, input.viewport, input.insets),
    }
}

/// Horizontal side of a cursor-following tooltip relative to the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum CursorSide {
    #[default]
    Right,
    Left,
}

/// Configuration for [`compute_cursor_tooltip_position`] (Kubai 026).
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CursorTooltipConfig {
    /// Horizontal offset clearing the cursor body (default: `12.0`).
    pub cursor_offset_x: f64,
    /// Vertical offset clearing the cursor body (default: `12.0`).
    pub cursor_offset_y: f64,
    /// Extra inward clearance required before flipping back from `Left` to `Right` (`24.0`).
    pub hysteresis: f64,
    /// Viewport safe-area margins and fixed bars.
    pub insets: ViewportInsets,
}

impl Default for CursorTooltipConfig {
    fn default() -> Self {
        Self {
            cursor_offset_x: 12.0,
            cursor_offset_y: 12.0,
            hysteresis: DEFAULT_CURSOR_HYSTERESIS,
            insets: ViewportInsets::default(),
        }
    }
}

/// Resolved position and side for a cursor-following tooltip.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CursorTooltipPosition {
    pub x: f64,
    pub y: f64,
    pub side: CursorSide,
    pub flipped_y: bool,
}

/// Positions a cursor-following tooltip (e.g. chart readout) with `24px`
/// horizontal hysteresis so hovering near the right edge never oscillates
/// between left and right sides (Kubai 026).
pub fn compute_cursor_tooltip_position(
    cursor_x: f64,
    cursor_y: f64,
    tooltip: PopupSize,
    viewport: PopupSize,
    previous_side: CursorSide,
    config: CursorTooltipConfig,
) -> CursorTooltipPosition {
    let safe = config.insets.safe_rect(viewport);
    let tw = sanitize_non_negative(tooltip.width);
    let th = sanitize_non_negative(tooltip.height);
    let ox = sanitize_non_negative(config.cursor_offset_x);
    let oy = sanitize_non_negative(config.cursor_offset_y);
    let hyst = sanitize_non_negative(config.hysteresis);
    let cx = if cursor_x.is_finite() {
        cursor_x
    } else {
        safe.x
    };
    let cy = if cursor_y.is_finite() {
        cursor_y
    } else {
        safe.y
    };

    let right_x = cx + ox;
    let left_x = cx - ox - tw;

    let side = match previous_side {
        CursorSide::Right => {
            if right_x + tw > safe.right() {
                CursorSide::Left
            } else {
                CursorSide::Right
            }
        }
        CursorSide::Left => {
            if right_x + tw + hyst <= safe.right() {
                CursorSide::Right
            } else {
                CursorSide::Left
            }
        }
    };

    let raw_x = match side {
        CursorSide::Right => right_x,
        CursorSide::Left => left_x,
    };

    let below_y = cy + oy;
    let above_y = cy - oy - th;
    let (raw_y, flipped_y) = if below_y + th > safe.bottom() && above_y >= safe.y {
        (above_y, true)
    } else {
        (below_y, false)
    };

    let max_x = (safe.right() - tw).max(safe.x);
    let max_y = (safe.bottom() - th).max(safe.y);

    CursorTooltipPosition {
        x: raw_x.clamp(safe.x, max_x),
        y: raw_y.clamp(safe.y, max_y),
        side,
        flipped_y,
    }
}

fn sanitize_non_negative(value: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popup_position_flips_shifts_respects_fixed_bars_and_caps_max_height() {
        // Viewport 800x600 with 16px inset, 48px top bar, 56px bottom bar.
        // Safe rect: x=16..784 (w=768), y=64..528 (h=464).
        let insets = ViewportInsets::default()
            .with_top_fixed_bar(48.0)
            .with_bottom_fixed_bar(56.0);
        let vp = PopupSize::new(800.0, 600.0);
        let safe = insets.safe_rect(vp);
        assert_eq!(safe, PopupRect::new(16.0, 64.0, 768.0, 464.0));

        // Anchor near bottom-right: bottom space is tiny, so it flips to Top
        // and shifts left into safe area, with transform_origin_side == Bottom.
        let anchor = PopupRect::new(720.0, 470.0, 60.0, 32.0);
        let pos = compute_popup_position(
            PopupPositionInput::new(anchor, PopupSize::new(200.0, 180.0), vp)
                .placement(PopupPlacement::bottom_start())
                .insets(insets),
        );
        assert_eq!(pos.side, PopupSide::Top);
        assert_eq!(pos.transform_origin_side, PopupSide::Bottom);
        assert!(pos.flipped);
        assert!(pos.shifted);
        assert!(!pos.scrollable);
        assert_eq!(pos.max_height, None);
        assert!((pos.x - 584.0).abs() < 1e-6); // 784 - 200
        assert!((pos.y - 282.0).abs() < 1e-6); // 470 - 8 - 180
        // Arrow offset points toward anchor center (750 - 584 = 166).
        assert!((pos.arrow_offset - 166.0).abs() < 1e-6);
        assert!(!pos.anchor_occluded);

        // Tall menu exceeding available height triggers max_height scroll fallback.
        let tall = compute_popup_position(
            PopupPositionInput::new(
                PopupRect::new(100.0, 100.0, 120.0, 32.0),
                PopupSize::new(220.0, 600.0),
                vp,
            )
            .placement(PopupPlacement::bottom_start())
            .insets(insets),
        );
        assert_eq!(tall.side, PopupSide::Bottom);
        assert_eq!(tall.transform_origin_side, PopupSide::Top);
        assert!(tall.scrollable);
        // Available below = 528 - (132 + 8) = 388.
        assert_eq!(tall.max_height, Some(388.0));

        // Anchor scrolled behind top fixed bar reports anchor_occluded = true.
        let occluded = compute_popup_position(
            PopupPositionInput::new(
                PopupRect::new(100.0, 10.0, 120.0, 32.0),
                PopupSize::new(160.0, 80.0),
                vp,
            )
            .insets(insets),
        );
        assert!(occluded.anchor_occluded);
    }

    #[test]
    fn cursor_tooltip_enforces_24px_hysteresis_near_right_edge() {
        let vp = PopupSize::new(500.0, 400.0);
        let tip = PopupSize::new(100.0, 40.0);
        let cfg = CursorTooltipConfig::default(); // inset=16 -> safe right=484, offset_x=12, hyst=24

        // Right edge threshold: cursor_x + 12 + 100 <= 484 => cursor_x <= 372 stays Right.
        let p1 = compute_cursor_tooltip_position(370.0, 200.0, tip, vp, CursorSide::Right, cfg);
        assert_eq!(p1.side, CursorSide::Right);

        // Crossing 372 flips to Left.
        let p2 = compute_cursor_tooltip_position(375.0, 200.0, tip, vp, p1.side, cfg);
        assert_eq!(p2.side, CursorSide::Left);

        // Moving back inward to 360 (< 372, only 12px clearance < 24px hysteresis) stays Left!
        let p3 = compute_cursor_tooltip_position(360.0, 200.0, tip, vp, p2.side, cfg);
        assert_eq!(p3.side, CursorSide::Left);

        // Moving inward past 372 - 24 = 348 flips cleanly back to Right.
        let p4 = compute_cursor_tooltip_position(348.0, 200.0, tip, vp, p3.side, cfg);
        assert_eq!(p4.side, CursorSide::Right);
    }
}
