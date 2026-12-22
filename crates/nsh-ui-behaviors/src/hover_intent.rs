//! Pure hover-intent state machines and cascade-menu safe-triangle geometry
//! (Kubai 002 & 025).
//!
//! Provides two composable, deterministic state machines with zero framework
//! or timer dependencies:
//!
//! - [`HoverGroupIntent`]: group hover warmup (`300–500ms` initial -> `0ms`
//!   sibling switch -> `400ms` cooldown after leaving the group) plus
//!   trigger-to-content bridge grace period (`150–300ms` default, `400ms` for
//!   large previews).
//! - [`CascadeMenuIntent`] & [`point_in_safe_triangle`]: diagonal safe-triangle
//!   protection for nested menus opening either right or left, paired with the
//!   three canonical delays (`220ms` open, `360ms` close, `1200ms` dwell ceiling).

use std::fmt;

/// Default initial hover warmup delay for lightweight tooltips (Kubai 025: 300–500ms).
pub const DEFAULT_WARMUP_DELAY_MS: u64 = 400;
/// Recommended initial hover warmup delay for medium hover cards (Kubai 025: 500–700ms).
pub const DEFAULT_CARD_WARMUP_DELAY_MS: u64 = 600;
/// Recommended initial hover warmup delay for large rich previews (Kubai 025: 700–900ms).
pub const DEFAULT_PREVIEW_WARMUP_DELAY_MS: u64 = 800;
/// Default cooldown after leaving a hover group before resetting to cold state (Kubai 025: 400ms).
pub const DEFAULT_COOLDOWN_MS: u64 = 400;
/// Default grace period when moving pointer between trigger and overlay (Kubai 025: 150–300ms).
pub const DEFAULT_GRACE_PERIOD_MS: u64 = 200;
/// Recommended grace period for large preview overlays (Kubai 025: 400ms).
pub const LARGE_PREVIEW_GRACE_PERIOD_MS: u64 = 400;

/// Default delay before opening a cascade submenu on parent hover (Kubai 002: 220ms).
pub const DEFAULT_CASCADE_OPEN_DELAY_MS: u64 = 220;
/// Default grace delay before closing a cascade submenu when pointer leaves (Kubai 002: 360ms).
pub const DEFAULT_CASCADE_CLOSE_DELAY_MS: u64 = 360;
/// Maximum dwell duration inside a safe triangle before forcing a switch (Kubai 002: 1200ms).
pub const DEFAULT_CASCADE_DWELL_CEILING_MS: u64 = 1_200;

/// Visual intrusiveness tier determining recommended hover warmup and grace delays
/// (Kubai 025: heavier overlays require longer confirmation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum HoverSizeTier {
    /// Single-line tooltip or shortcut hint (`400ms` warmup, `200ms` grace).
    #[default]
    Lightweight,
    /// Medium hover card or profile summary (`600ms` warmup, `250ms` grace).
    Card,
    /// Large document or rich-media preview (`800ms` warmup, `400ms` grace).
    LargePreview,
}

impl HoverSizeTier {
    /// Canonical kebab-case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lightweight => "lightweight",
            Self::Card => "card",
            Self::LargePreview => "large-preview",
        }
    }

    /// Recommended initial warmup delay in milliseconds for this tier.
    pub const fn warmup_delay_ms(self) -> u64 {
        match self {
            Self::Lightweight => DEFAULT_WARMUP_DELAY_MS,
            Self::Card => DEFAULT_CARD_WARMUP_DELAY_MS,
            Self::LargePreview => DEFAULT_PREVIEW_WARMUP_DELAY_MS,
        }
    }

    /// Recommended pointer leave grace period in milliseconds for this tier.
    pub const fn grace_period_ms(self) -> u64 {
        match self {
            Self::Lightweight => DEFAULT_GRACE_PERIOD_MS,
            Self::Card => 250,
            Self::LargePreview => LARGE_PREVIEW_GRACE_PERIOD_MS,
        }
    }
}

impl AsRef<str> for HoverSizeTier {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for HoverSizeTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Timing configuration for [`HoverGroupIntent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct HoverGroupConfig {
    /// Initial delay before opening when the group is cold (`300–500ms` for lightweight).
    pub warmup_delay_ms: u64,
    /// Cooldown duration after closing before the group resets to cold (`400ms`).
    pub cooldown_ms: u64,
    /// Bridge/leave tolerance before closing an open overlay (`150–300ms`, `400ms` large preview).
    pub grace_period_ms: u64,
}

impl Default for HoverGroupConfig {
    fn default() -> Self {
        Self::for_tier(HoverSizeTier::Lightweight)
    }
}

impl HoverGroupConfig {
    /// Creates a config with recommended Kubai 025 timings for `tier`.
    pub const fn for_tier(tier: HoverSizeTier) -> Self {
        Self {
            warmup_delay_ms: tier.warmup_delay_ms(),
            cooldown_ms: DEFAULT_COOLDOWN_MS,
            grace_period_ms: tier.grace_period_ms(),
        }
    }

    /// Overrides the initial cold warmup delay in milliseconds.
    pub const fn warmup_delay_ms(mut self, ms: u64) -> Self {
        self.warmup_delay_ms = ms;
        self
    }

    /// Overrides the cooldown duration in milliseconds after leaving the group.
    pub const fn cooldown_ms(mut self, ms: u64) -> Self {
        self.cooldown_ms = ms;
        self
    }

    /// Overrides the pointer leave grace period in milliseconds.
    pub const fn grace_period_ms(mut self, ms: u64) -> Self {
        self.grace_period_ms = ms;
        self
    }
}

/// Observable transition emitted by [`HoverGroupIntent`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum HoverGroupAction<K = String> {
    /// No visibility change occurred.
    None,
    /// Open (or switch immediately to) the overlay for `key`.
    Open(K),
    /// Close the currently visible overlay for `key`.
    Close(K),
}

/// Pure state machine for group hover warmup (`300–500ms` -> `0ms` sibling switch
/// -> `400ms` cooldown) and trigger/content bridge grace period (`150–400ms`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverGroupIntent<K = String> {
    config: HoverGroupConfig,
    active_key: Option<K>,
    pending_key: Option<K>,
    warm: bool,
    pointer_in_trigger: bool,
    pointer_in_content: bool,
    open_deadline_ms: Option<u64>,
    close_deadline_ms: Option<u64>,
    cooldown_deadline_ms: Option<u64>,
}

impl<K> Default for HoverGroupIntent<K> {
    fn default() -> Self {
        Self::new(HoverGroupConfig::default())
    }
}

impl<K> HoverGroupIntent<K> {
    /// Creates a cold [`HoverGroupIntent`] with `config`.
    pub const fn new(config: HoverGroupConfig) -> Self {
        Self {
            config,
            active_key: None,
            pending_key: None,
            warm: false,
            pointer_in_trigger: false,
            pointer_in_content: false,
            open_deadline_ms: None,
            close_deadline_ms: None,
            cooldown_deadline_ms: None,
        }
    }

    /// Returns the active configuration.
    pub const fn config(&self) -> HoverGroupConfig {
        self.config
    }

    /// Returns the key whose overlay is currently open, if any.
    pub fn active_key(&self) -> Option<&K> {
        self.active_key.as_ref()
    }

    /// Returns the key waiting for warmup confirmation, if any.
    pub fn pending_key(&self) -> Option<&K> {
        self.pending_key.as_ref()
    }

    /// Returns `true` when the group is warmed up so sibling switches happen in `0ms`.
    pub const fn is_warm(&self) -> bool {
        self.warm
    }

    /// Returns the earliest pending deadline timestamp (ms) so a host timer can
    /// schedule the next [`HoverGroupIntent::tick`].
    pub fn next_deadline_ms(&self) -> Option<u64> {
        [
            self.open_deadline_ms,
            self.close_deadline_ms,
            self.cooldown_deadline_ms,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Resets all timers and state immediately to cold/closed.
    pub fn reset(&mut self) {
        self.active_key = None;
        self.pending_key = None;
        self.warm = false;
        self.pointer_in_trigger = false;
        self.pointer_in_content = false;
        self.open_deadline_ms = None;
        self.close_deadline_ms = None;
        self.cooldown_deadline_ms = None;
    }
}

impl<K: Clone + PartialEq> HoverGroupIntent<K> {
    /// Handles pointer entering a group trigger for `key` at `now_ms`.
    ///
    /// - If the group is already warm (another sibling is open or within the
    ///   cooldown window), opens `key` immediately (`0ms`).
    /// - Otherwise schedules warmup after `config.warmup_delay_ms`.
    pub fn on_trigger_enter(&mut self, key: K, now_ms: u64) -> HoverGroupAction<K> {
        // Expire stale cooldown if `now_ms` already passed it.
        if let Some(cd) = self.cooldown_deadline_ms
            && now_ms >= cd
        {
            self.warm = false;
            self.cooldown_deadline_ms = None;
        }

        self.pointer_in_trigger = true;
        self.close_deadline_ms = None;
        self.cooldown_deadline_ms = None;

        if self.active_key.as_ref() == Some(&key) {
            self.pending_key = None;
            self.open_deadline_ms = None;
            return HoverGroupAction::None;
        }

        if self.warm || self.config.warmup_delay_ms == 0 {
            self.pending_key = None;
            self.open_deadline_ms = None;
            self.warm = true;
            self.active_key = Some(key.clone());
            return HoverGroupAction::Open(key);
        }

        self.pending_key = Some(key);
        self.open_deadline_ms = Some(now_ms.saturating_add(self.config.warmup_delay_ms));
        HoverGroupAction::None
    }

    /// Handles pointer leaving the active trigger at `now_ms`.
    ///
    /// Cancels any unconfirmed warmup, or schedules a grace-period close if the
    /// pointer is not inside the overlay content.
    pub fn on_trigger_leave(&mut self, now_ms: u64) -> HoverGroupAction<K> {
        self.pointer_in_trigger = false;
        self.pending_key = None;
        self.open_deadline_ms = None;
        self.maybe_schedule_close(now_ms)
    }

    /// Handles pointer entering the open overlay content (bridge/hover-card body).
    ///
    /// Cancels any pending grace-period close so the user can interact with the overlay.
    pub fn on_content_enter(&mut self, _now_ms: u64) -> HoverGroupAction<K> {
        self.pointer_in_content = true;
        self.close_deadline_ms = None;
        self.cooldown_deadline_ms = None;
        HoverGroupAction::None
    }

    /// Handles pointer leaving the overlay content at `now_ms`.
    pub fn on_content_leave(&mut self, now_ms: u64) -> HoverGroupAction<K> {
        self.pointer_in_content = false;
        self.maybe_schedule_close(now_ms)
    }

    /// Immediately dismisses any open overlay (e.g. Escape or click outside),
    /// starting the group cooldown timer.
    pub fn dismiss_immediate(&mut self, now_ms: u64) -> HoverGroupAction<K> {
        self.pointer_in_trigger = false;
        self.pointer_in_content = false;
        self.pending_key = None;
        self.open_deadline_ms = None;
        self.close_deadline_ms = None;

        if let Some(closed) = self.active_key.take() {
            self.start_cooldown(now_ms);
            HoverGroupAction::Close(closed)
        } else {
            HoverGroupAction::None
        }
    }

    /// Advances scheduled warmup, grace-period close, and cooldown timers at `now_ms`.
    pub fn tick(&mut self, now_ms: u64) -> HoverGroupAction<K> {
        if let Some(open_at) = self.open_deadline_ms
            && now_ms >= open_at
        {
            self.open_deadline_ms = None;
            if let Some(key) = self.pending_key.take() {
                self.warm = true;
                self.active_key = Some(key.clone());
                return HoverGroupAction::Open(key);
            }
        }

        if let Some(close_at) = self.close_deadline_ms
            && now_ms >= close_at
        {
            self.close_deadline_ms = None;
            if !self.pointer_in_trigger
                && !self.pointer_in_content
                && let Some(closed) = self.active_key.take()
            {
                self.start_cooldown(now_ms);
                return HoverGroupAction::Close(closed);
            }
        }

        if let Some(cd_at) = self.cooldown_deadline_ms
            && now_ms >= cd_at
        {
            self.cooldown_deadline_ms = None;
            if self.active_key.is_none() {
                self.warm = false;
            }
        }

        HoverGroupAction::None
    }

    fn maybe_schedule_close(&mut self, now_ms: u64) -> HoverGroupAction<K> {
        if self.pointer_in_trigger || self.pointer_in_content || self.active_key.is_none() {
            return HoverGroupAction::None;
        }
        if self.config.grace_period_ms == 0 {
            if let Some(closed) = self.active_key.take() {
                self.start_cooldown(now_ms);
                return HoverGroupAction::Close(closed);
            }
            return HoverGroupAction::None;
        }
        self.close_deadline_ms = Some(now_ms.saturating_add(self.config.grace_period_ms));
        HoverGroupAction::None
    }

    fn start_cooldown(&mut self, now_ms: u64) {
        if self.config.cooldown_ms == 0 {
            self.warm = false;
            self.cooldown_deadline_ms = None;
        } else {
            self.cooldown_deadline_ms = Some(now_ms.saturating_add(self.config.cooldown_ms));
        }
    }
}

/// 2D point in logical viewport coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Point2D {
    pub x: f64,
    pub y: f64,
}

impl Point2D {
    /// Creates a new 2D point.
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// Returns `true` when both coordinates are finite numbers.
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

/// Side on which a cascade submenu opens relative to its parent menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum SubmenuSide {
    #[default]
    Right,
    Left,
}

impl SubmenuSide {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Right => "right",
            Self::Left => "left",
        }
    }
}

impl AsRef<str> for SubmenuSide {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for SubmenuSide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Bounding rectangle and opening side of an active cascade submenu.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SubmenuBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub side: SubmenuSide,
}

impl SubmenuBounds {
    /// Creates submenu bounds opening to the specified side.
    pub const fn new(x: f64, y: f64, width: f64, height: f64, side: SubmenuSide) -> Self {
        Self {
            x,
            y,
            width,
            height,
            side,
        }
    }

    /// Returns the `(top, bottom)` vertices of the submenu edge facing the parent menu.
    ///
    /// - When opening [`SubmenuSide::Right`], this is the submenu's left edge.
    /// - When opening [`SubmenuSide::Left`], this is the submenu's right edge.
    pub fn parent_facing_edge(self) -> (Point2D, Point2D) {
        let edge_x = match self.side {
            SubmenuSide::Right => self.x,
            SubmenuSide::Left => self.x + self.width.max(0.0),
        };
        let top = Point2D::new(edge_x, self.y);
        let bottom = Point2D::new(edge_x, self.y + self.height.max(0.0));
        (top, bottom)
    }

    /// Returns `true` if `point` lies inside or on the boundary of this submenu rectangle.
    pub fn contains(self, point: Point2D) -> bool {
        if !point.is_finite()
            || !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
        {
            return false;
        }
        point.x >= self.x
            && point.x <= self.x + self.width.max(0.0)
            && point.y >= self.y
            && point.y <= self.y + self.height.max(0.0)
    }
}

/// Returns `true` when `point` lies inside (or on the boundary of) the triangle
/// formed by `(a, b, c)`.
///
/// Degenerate triangles (zero area) or non-finite coordinates return `false`.
pub fn point_in_triangle(point: Point2D, a: Point2D, b: Point2D, c: Point2D) -> bool {
    if !point.is_finite() || !a.is_finite() || !b.is_finite() || !c.is_finite() {
        return false;
    }
    let cross = |p1: Point2D, p2: Point2D, p3: Point2D| -> f64 {
        (p1.x - p3.x) * (p2.y - p3.y) - (p2.x - p3.x) * (p1.y - p3.y)
    };
    let area2 = cross(a, b, c);
    if area2.abs() <= 1e-9 {
        return false;
    }

    let d1 = cross(point, a, b);
    let d2 = cross(point, b, c);
    let d3 = cross(point, c, a);

    let has_neg = (d1 < -1e-9) || (d2 < -1e-9) || (d3 < -1e-9);
    let has_pos = (d1 > 1e-9) || (d2 > 1e-9) || (d3 > 1e-9);
    !(has_neg && has_pos)
}

/// Returns `true` when `cursor` is moving diagonally toward `submenu` inside the
/// safe triangle formed by `prev_cursor` and the submenu's parent-facing edge
/// (Kubai 002).
///
/// Works symmetrically for both right-opening and left-opening submenus.
pub fn point_in_safe_triangle(
    cursor: Point2D,
    prev_cursor: Point2D,
    submenu: SubmenuBounds,
) -> bool {
    if !cursor.is_finite() || !prev_cursor.is_finite() {
        return false;
    }
    // Require cursor movement toward the submenu edge (not strictly stationary or moving away).
    match submenu.side {
        SubmenuSide::Right => {
            if cursor.x <= prev_cursor.x {
                return false;
            }
        }
        SubmenuSide::Left => {
            if cursor.x >= prev_cursor.x {
                return false;
            }
        }
    }
    let (edge_top, edge_bottom) = submenu.parent_facing_edge();
    point_in_triangle(cursor, prev_cursor, edge_top, edge_bottom)
}

/// Timing configuration for [`CascadeMenuIntent`] (Kubai 002).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CascadeMenuConfig {
    /// Delay before opening a newly hovered submenu (`220ms`).
    pub open_delay_ms: u64,
    /// Grace delay before closing when pointer leaves the menu (`360ms`).
    pub close_delay_ms: u64,
    /// Dwell ceiling inside the safe triangle before forcing a switch (`1200ms`).
    pub dwell_ceiling_ms: u64,
}

impl Default for CascadeMenuConfig {
    fn default() -> Self {
        Self {
            open_delay_ms: DEFAULT_CASCADE_OPEN_DELAY_MS,
            close_delay_ms: DEFAULT_CASCADE_CLOSE_DELAY_MS,
            dwell_ceiling_ms: DEFAULT_CASCADE_DWELL_CEILING_MS,
        }
    }
}

impl CascadeMenuConfig {
    pub const fn new() -> Self {
        Self {
            open_delay_ms: DEFAULT_CASCADE_OPEN_DELAY_MS,
            close_delay_ms: DEFAULT_CASCADE_CLOSE_DELAY_MS,
            dwell_ceiling_ms: DEFAULT_CASCADE_DWELL_CEILING_MS,
        }
    }

    pub const fn open_delay_ms(mut self, ms: u64) -> Self {
        self.open_delay_ms = ms;
        self
    }

    pub const fn close_delay_ms(mut self, ms: u64) -> Self {
        self.close_delay_ms = ms;
        self
    }

    pub const fn dwell_ceiling_ms(mut self, ms: u64) -> Self {
        self.dwell_ceiling_ms = ms;
        self
    }
}

/// Observable transition emitted by [`CascadeMenuIntent`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CascadeHoverAction<K = String> {
    /// No active submenu or highlighted parent row change.
    None,
    /// Activate/open the submenu (and highlight row) for `key`.
    OpenSubmenu(K),
    /// Close the currently open submenu (no submenu open).
    CloseSubmenu,
}

/// Pure cascade-menu hover intent state machine combining diagonal safe-triangle
/// protection with the three Kubai 002 delays (`220ms` open, `360ms` close,
/// `1200ms` dwell ceiling).
#[derive(Debug, Clone, PartialEq)]
pub struct CascadeMenuIntent<K = String> {
    config: CascadeMenuConfig,
    active_key: Option<K>,
    pending_key: Option<K>,
    last_cursor: Option<Point2D>,
    in_safe_zone: bool,
    open_deadline_ms: Option<u64>,
    close_deadline_ms: Option<u64>,
    dwell_deadline_ms: Option<u64>,
}

impl<K> Default for CascadeMenuIntent<K> {
    fn default() -> Self {
        Self::new(CascadeMenuConfig::default())
    }
}

impl<K> CascadeMenuIntent<K> {
    /// Creates a fresh [`CascadeMenuIntent`] with `config`.
    pub const fn new(config: CascadeMenuConfig) -> Self {
        Self {
            config,
            active_key: None,
            pending_key: None,
            last_cursor: None,
            in_safe_zone: false,
            open_deadline_ms: None,
            close_deadline_ms: None,
            dwell_deadline_ms: None,
        }
    }

    /// Returns the active configuration.
    pub const fn config(&self) -> CascadeMenuConfig {
        self.config
    }

    /// Returns the currently active/highlighted parent row key (drive row highlight
    /// from this state rather than CSS `:hover` so safe-zone pass-throughs do not flicker).
    pub fn active_key(&self) -> Option<&K> {
        self.active_key.as_ref()
    }

    /// Returns the candidate parent row key waiting on open delay or dwell ceiling.
    pub fn pending_key(&self) -> Option<&K> {
        self.pending_key.as_ref()
    }

    /// Returns `true` if the last pointer move was shielded by the safe triangle.
    pub const fn is_in_safe_zone(&self) -> bool {
        self.in_safe_zone
    }

    /// Returns the earliest scheduled deadline (ms) for [`CascadeMenuIntent::tick`].
    pub fn next_deadline_ms(&self) -> Option<u64> {
        [
            self.open_deadline_ms,
            self.close_deadline_ms,
            self.dwell_deadline_ms,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Clears all state immediately (e.g. click outside or Escape).
    pub fn close_immediate(&mut self) -> CascadeHoverAction<K> {
        let had_active = self.active_key.take().is_some();
        self.pending_key = None;
        self.last_cursor = None;
        self.in_safe_zone = false;
        self.open_deadline_ms = None;
        self.close_deadline_ms = None;
        self.dwell_deadline_ms = None;
        if had_active {
            CascadeHoverAction::CloseSubmenu
        } else {
            CascadeHoverAction::None
        }
    }
}

impl<K: Clone + PartialEq> CascadeMenuIntent<K> {
    /// Immediately opens `key` without delay (e.g. touch tap or keyboard ArrowRight).
    pub fn open_immediate(&mut self, key: K) -> CascadeHoverAction<K> {
        self.pending_key = None;
        self.in_safe_zone = false;
        self.open_deadline_ms = None;
        self.close_deadline_ms = None;
        self.dwell_deadline_ms = None;
        if self.active_key.as_ref() == Some(&key) {
            return CascadeHoverAction::None;
        }
        self.active_key = Some(key.clone());
        CascadeHoverAction::OpenSubmenu(key)
    }

    /// Handles pointer movement over the parent menu at `cursor` and `now_ms`.
    ///
    /// - `hovered_key`: parent row currently under the cursor (`None` if over a
    ///   separator or non-submenu row).
    /// - `open_submenu`: bounding rect and opening side of the currently open
    ///   submenu, if any.
    pub fn on_parent_pointer_move(
        &mut self,
        hovered_key: Option<K>,
        cursor: Point2D,
        open_submenu: Option<SubmenuBounds>,
        now_ms: u64,
    ) -> CascadeHoverAction<K> {
        self.close_deadline_ms = None;
        let prev = self.last_cursor;
        self.last_cursor = Some(cursor);

        // Staying on the currently open parent row clears pending transitions.
        if hovered_key.is_some() && hovered_key == self.active_key {
            self.pending_key = None;
            self.in_safe_zone = false;
            self.open_deadline_ms = None;
            self.dwell_deadline_ms = None;
            return CascadeHoverAction::None;
        }

        // Check safe triangle if a submenu is open and cursor moved toward it.
        if self.active_key.is_some()
            && let (Some(prev_pt), Some(bounds)) = (prev, open_submenu)
            && point_in_safe_triangle(cursor, prev_pt, bounds)
        {
            self.in_safe_zone = true;
            self.open_deadline_ms = None;
            // Start (or preserve) dwell ceiling for the hovered row (including
            // non-submenu rows / separators where `hovered_key` is `None`) so
            // stopping inside the triangle switches or closes after `dwell_ceiling_ms`.
            if self.pending_key != hovered_key || self.dwell_deadline_ms.is_none() {
                self.pending_key = hovered_key;
                self.dwell_deadline_ms = Some(now_ms.saturating_add(self.config.dwell_ceiling_ms));
            }
            return CascadeHoverAction::None;
        }

        // Outside the safe triangle: normal open/close delay handling.
        self.in_safe_zone = false;
        self.dwell_deadline_ms = None;

        match hovered_key {
            Some(key) => {
                if self.config.open_delay_ms == 0 {
                    self.pending_key = None;
                    self.open_deadline_ms = None;
                    self.active_key = Some(key.clone());
                    CascadeHoverAction::OpenSubmenu(key)
                } else {
                    if self.pending_key.as_ref() != Some(&key) || self.open_deadline_ms.is_none() {
                        self.pending_key = Some(key);
                        self.open_deadline_ms =
                            Some(now_ms.saturating_add(self.config.open_delay_ms));
                    }
                    CascadeHoverAction::None
                }
            }
            None => {
                self.pending_key = None;
                self.open_deadline_ms = None;
                if self.active_key.is_some() {
                    if self.config.close_delay_ms == 0 {
                        self.active_key = None;
                        CascadeHoverAction::CloseSubmenu
                    } else {
                        self.close_deadline_ms =
                            Some(now_ms.saturating_add(self.config.close_delay_ms));
                        CascadeHoverAction::None
                    }
                } else {
                    CascadeHoverAction::None
                }
            }
        }
    }

    /// Handles pointer entering the open submenu: immediately disarms safe-zone
    /// protection and cancels any pending switch/close timers (Kubai 002).
    pub fn on_submenu_enter(&mut self) -> CascadeHoverAction<K> {
        self.in_safe_zone = false;
        self.pending_key = None;
        self.open_deadline_ms = None;
        self.close_deadline_ms = None;
        self.dwell_deadline_ms = None;
        CascadeHoverAction::None
    }

    /// Handles pointer leaving both parent menu and submenu at `now_ms`.
    ///
    /// Schedules close after `config.close_delay_ms` (`360ms`).
    pub fn on_pointer_leave(&mut self, now_ms: u64) -> CascadeHoverAction<K> {
        self.in_safe_zone = false;
        self.pending_key = None;
        self.open_deadline_ms = None;
        self.dwell_deadline_ms = None;
        if self.active_key.is_none() {
            return CascadeHoverAction::None;
        }
        if self.config.close_delay_ms == 0 {
            self.active_key = None;
            CascadeHoverAction::CloseSubmenu
        } else {
            self.close_deadline_ms = Some(now_ms.saturating_add(self.config.close_delay_ms));
            CascadeHoverAction::None
        }
    }

    /// Advances open, close, and dwell-ceiling timers at `now_ms`.
    pub fn tick(&mut self, now_ms: u64) -> CascadeHoverAction<K> {
        if let Some(dwell_at) = self.dwell_deadline_ms
            && now_ms >= dwell_at
        {
            self.dwell_deadline_ms = None;
            self.in_safe_zone = false;
            if let Some(next_key) = self.pending_key.take() {
                self.active_key = Some(next_key.clone());
                return CascadeHoverAction::OpenSubmenu(next_key);
            }
            if self.active_key.take().is_some() {
                return CascadeHoverAction::CloseSubmenu;
            }
        }

        if let Some(open_at) = self.open_deadline_ms
            && now_ms >= open_at
        {
            self.open_deadline_ms = None;
            if let Some(next_key) = self.pending_key.take() {
                self.active_key = Some(next_key.clone());
                return CascadeHoverAction::OpenSubmenu(next_key);
            }
        }

        if let Some(close_at) = self.close_deadline_ms
            && now_ms >= close_at
        {
            self.close_deadline_ms = None;
            if self.active_key.take().is_some() {
                return CascadeHoverAction::CloseSubmenu;
            }
        }

        CascadeHoverAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_group_warmup_sibling_instant_switch_and_cooldown() {
        let mut group = HoverGroupIntent::new(
            HoverGroupConfig::default()
                .warmup_delay_ms(400)
                .cooldown_ms(400)
                .grace_period_ms(200),
        );

        // Cold enter waits 400ms before opening.
        assert_eq!(
            group.on_trigger_enter("bold", 1_000),
            HoverGroupAction::None
        );
        assert!(!group.is_warm());
        assert_eq!(group.active_key(), None);
        assert_eq!(group.pending_key(), Some(&"bold"));
        assert_eq!(group.next_deadline_ms(), Some(1_400));

        assert_eq!(group.tick(1_399), HoverGroupAction::None);
        assert_eq!(group.tick(1_400), HoverGroupAction::Open("bold"));
        assert!(group.is_warm());
        assert_eq!(group.active_key(), Some(&"bold"));

        // Sibling switch while warm is 0ms immediate.
        assert_eq!(
            group.on_trigger_enter("italic", 1_500),
            HoverGroupAction::Open("italic")
        );
        assert_eq!(group.active_key(), Some(&"italic"));

        // Leave trigger starts 200ms grace period; content enter cancels close.
        assert_eq!(group.on_trigger_leave(1_600), HoverGroupAction::None);
        assert_eq!(group.next_deadline_ms(), Some(1_800));
        assert_eq!(group.on_content_enter(1_700), HoverGroupAction::None);
        assert_eq!(group.tick(1_900), HoverGroupAction::None);
        assert_eq!(group.active_key(), Some(&"italic"));

        // Leave content -> closes after 200ms grace, then stays warm for 400ms cooldown.
        assert_eq!(group.on_content_leave(2_000), HoverGroupAction::None);
        assert_eq!(group.tick(2_199), HoverGroupAction::None);
        assert_eq!(group.tick(2_200), HoverGroupAction::Close("italic"));
        assert!(group.is_warm());
        assert_eq!(group.next_deadline_ms(), Some(2_600));

        // Re-entering within cooldown opens in 0ms.
        assert_eq!(
            group.on_trigger_enter("underline", 2_500),
            HoverGroupAction::Open("underline")
        );

        // Leave and let both grace (200ms) and cooldown (400ms) expire.
        group.on_trigger_leave(2_600);
        assert_eq!(group.tick(2_800), HoverGroupAction::Close("underline"));
        assert!(group.is_warm());
        assert_eq!(group.tick(3_200), HoverGroupAction::None);
        assert!(!group.is_warm());

        // Cold again -> requires 400ms warmup.
        assert_eq!(
            group.on_trigger_enter("code", 3_300),
            HoverGroupAction::None
        );
        assert_eq!(group.next_deadline_ms(), Some(3_700));
    }

    #[test]
    fn hover_size_tiers_match_kubai_025_bands() {
        let light = HoverGroupConfig::for_tier(HoverSizeTier::Lightweight);
        assert!((300..=500).contains(&light.warmup_delay_ms));
        assert!((150..=300).contains(&light.grace_period_ms));
        assert_eq!(light.cooldown_ms, 400);

        let card = HoverGroupConfig::for_tier(HoverSizeTier::Card);
        assert!((500..=700).contains(&card.warmup_delay_ms));

        let preview = HoverGroupConfig::for_tier(HoverSizeTier::LargePreview);
        assert!((700..=900).contains(&preview.warmup_delay_ms));
        assert_eq!(preview.grace_period_ms, 400);
    }

    #[test]
    fn safe_triangle_protects_diagonal_moves_both_right_and_left() {
        // Submenu opens to the right at x=200, y=100..300.
        let right_sub = SubmenuBounds::new(200.0, 100.0, 180.0, 200.0, SubmenuSide::Right);
        let prev = Point2D::new(100.0, 120.0);
        // Moving diagonally down-right toward submenu bottom-left (200, 300).
        assert!(point_in_safe_triangle(
            Point2D::new(140.0, 180.0),
            prev,
            right_sub
        ));
        // Moving strictly vertically down (not toward submenu) is NOT protected.
        assert!(!point_in_safe_triangle(
            Point2D::new(100.0, 180.0),
            prev,
            right_sub
        ));
        // Moving left away from right-opening submenu is NOT protected.
        assert!(!point_in_safe_triangle(
            Point2D::new(80.0, 180.0),
            prev,
            right_sub
        ));

        // Submenu flipped to the left at x=20..200, y=100..300 (parent-facing edge is x=200).
        let left_sub = SubmenuBounds::new(20.0, 100.0, 180.0, 200.0, SubmenuSide::Left);
        let prev_l = Point2D::new(300.0, 120.0);
        // Moving diagonally down-left toward (200, 300) IS protected.
        assert!(point_in_safe_triangle(
            Point2D::new(250.0, 180.0),
            prev_l,
            left_sub
        ));
        // Moving right away from left-opening submenu is NOT protected.
        assert!(!point_in_safe_triangle(
            Point2D::new(320.0, 180.0),
            prev_l,
            left_sub
        ));
    }

    #[test]
    fn cascade_menu_intent_open_safe_zone_dwell_and_close_delays() {
        let mut menu = CascadeMenuIntent::default();
        let sub = SubmenuBounds::new(200.0, 100.0, 160.0, 200.0, SubmenuSide::Right);

        // Hover parent item "dev" -> waits 220ms.
        assert_eq!(
            menu.on_parent_pointer_move(Some("dev"), Point2D::new(100.0, 120.0), None, 1_000),
            CascadeHoverAction::None
        );
        assert_eq!(menu.next_deadline_ms(), Some(1_220));
        assert_eq!(menu.tick(1_219), CascadeHoverAction::None);
        assert_eq!(menu.tick(1_220), CascadeHoverAction::OpenSubmenu("dev"));
        assert_eq!(menu.active_key(), Some(&"dev"));

        // Move diagonally down-right across "design" toward submenu: shielded by safe triangle!
        assert_eq!(
            menu.on_parent_pointer_move(
                Some("design"),
                Point2D::new(140.0, 180.0),
                Some(sub),
                1_300
            ),
            CascadeHoverAction::None
        );
        assert!(menu.is_in_safe_zone());
        assert_eq!(menu.active_key(), Some(&"dev"));
        // Dwell ceiling scheduled at 1300 + 1200 = 2500ms.
        assert_eq!(menu.next_deadline_ms(), Some(2_500));

        // If user actually stops on "design" inside the triangle, dwell ceiling switches at 2500ms.
        assert_eq!(menu.tick(2_499), CascadeHoverAction::None);
        assert_eq!(menu.tick(2_500), CascadeHoverAction::OpenSubmenu("design"));
        assert_eq!(menu.active_key(), Some(&"design"));
        assert!(!menu.is_in_safe_zone());

        // Entering submenu disarms protection and cancels pending close.
        assert_eq!(menu.on_pointer_leave(2_600), CascadeHoverAction::None);
        assert_eq!(menu.next_deadline_ms(), Some(2_960));
        assert_eq!(menu.on_submenu_enter(), CascadeHoverAction::None);
        assert_eq!(menu.tick(3_000), CascadeHoverAction::None);
        assert_eq!(menu.active_key(), Some(&"design"));

        // Leaving everything closes after 360ms.
        assert_eq!(menu.on_pointer_leave(3_100), CascadeHoverAction::None);
        assert_eq!(menu.tick(3_459), CascadeHoverAction::None);
        assert_eq!(menu.tick(3_460), CascadeHoverAction::CloseSubmenu);
        assert_eq!(menu.active_key(), None);
    }

    #[test]
    fn leaving_safe_triangle_on_same_row_rearms_open_timer() {
        let mut menu = CascadeMenuIntent::default();
        let sub = SubmenuBounds::new(200.0, 100.0, 160.0, 200.0, SubmenuSide::Right);

        // Open "dev" at (100, 120).
        menu.open_immediate("dev");
        menu.on_parent_pointer_move(Some("dev"), Point2D::new(100.0, 120.0), Some(sub), 1_000);

        // Move diagonally into "design" inside safe triangle -> dwell armed, open not armed.
        assert_eq!(
            menu.on_parent_pointer_move(
                Some("design"),
                Point2D::new(140.0, 180.0),
                Some(sub),
                1_100
            ),
            CascadeHoverAction::None
        );
        assert!(menu.is_in_safe_zone());
        assert_eq!(menu.next_deadline_ms(), Some(2_300));

        // Move vertically down within the same row "design" -> leaves safe triangle,
        // must re-arm the 220ms open timer even though pending_key is still "design".
        assert_eq!(
            menu.on_parent_pointer_move(
                Some("design"),
                Point2D::new(140.0, 195.0),
                Some(sub),
                1_200
            ),
            CascadeHoverAction::None
        );
        assert!(!menu.is_in_safe_zone());
        assert_eq!(menu.next_deadline_ms(), Some(1_420));
        assert_eq!(menu.tick(1_420), CascadeHoverAction::OpenSubmenu("design"));
        assert_eq!(menu.active_key(), Some(&"design"));
    }

    #[test]
    fn dwelling_on_non_submenu_row_inside_safe_triangle_closes_after_ceiling() {
        let mut menu = CascadeMenuIntent::default();
        let sub = SubmenuBounds::new(200.0, 100.0, 160.0, 200.0, SubmenuSide::Right);

        menu.open_immediate("dev");
        menu.on_parent_pointer_move(Some("dev"), Point2D::new(100.0, 120.0), Some(sub), 1_000);

        // Move diagonally onto a separator / non-submenu row (`None`) inside the safe triangle.
        assert_eq!(
            menu.on_parent_pointer_move(None, Point2D::new(140.0, 180.0), Some(sub), 1_100),
            CascadeHoverAction::None
        );
        assert!(menu.is_in_safe_zone());
        assert_eq!(menu.next_deadline_ms(), Some(2_300));
        assert_eq!(menu.tick(2_299), CascadeHoverAction::None);
        assert_eq!(menu.tick(2_300), CascadeHoverAction::CloseSubmenu);
        assert_eq!(menu.active_key(), None);
    }
}
