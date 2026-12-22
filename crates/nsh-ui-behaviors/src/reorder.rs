//! Pure reorder state machine for drag, keyboard, imperative, and agent list
//! reordering.
//!
//! Mirrors `src/behaviors/reorder.ts` from the TSX implementation of `nsh-ui-sdk`.

use std::fmt;

use crate::details::ChangeSource;

/// Default item extent along the reorder axis in points.
pub const DEFAULT_ITEM_EXTENT: f64 = 44.0;

/// Default base neighbor ripple displacement in points for small items/icons (Kubai 005: `10px`).
pub const DEFAULT_RIPPLE_BASE_DISPLACEMENT: f64 = 10.0;

/// Recommended base neighbor ripple displacement in points for larger cards (Kubai 005: `8px`).
pub const CARD_RIPPLE_BASE_DISPLACEMENT: f64 = 8.0;

/// Default exponential decay factor per neighbor layer (Kubai 005: `0.7^n`).
pub const DEFAULT_RIPPLE_DECAY: f64 = 0.7;

/// Default stagger delay increment per neighbor layer in milliseconds (Kubai 005: `24ms * n`).
pub const DEFAULT_RIPPLE_STAGGER_MS: u64 = 24;

/// Configuration for neighbor ripple displacement and stagger timing during drag
/// reordering (Kubai 005).
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RippleConfig {
    /// Base displacement in points for the immediate neighbor (`layer = 0`).
    pub base_displacement: f64,
    /// Per-layer exponential decay ratio (`0.0..=1.0`, default `0.7`).
    pub decay: f64,
    /// Per-layer stagger delay in milliseconds (default `24ms`).
    pub stagger_ms: u64,
    /// Optional maximum neighbor layer distance affected (`None` = all items).
    pub max_distance: Option<usize>,
}

impl Default for RippleConfig {
    fn default() -> Self {
        Self::for_icons()
    }
}

impl RippleConfig {
    /// Preset for compact items / icons (`10px * 0.7^n`, `24ms * n`).
    pub const fn for_icons() -> Self {
        Self {
            base_displacement: DEFAULT_RIPPLE_BASE_DISPLACEMENT,
            decay: DEFAULT_RIPPLE_DECAY,
            stagger_ms: DEFAULT_RIPPLE_STAGGER_MS,
            max_distance: None,
        }
    }

    /// Preset for larger list rows / cards (`8px * 0.7^n`, `24ms * n`).
    pub const fn for_cards() -> Self {
        Self {
            base_displacement: CARD_RIPPLE_BASE_DISPLACEMENT,
            decay: DEFAULT_RIPPLE_DECAY,
            stagger_ms: DEFAULT_RIPPLE_STAGGER_MS,
            max_distance: None,
        }
    }

    /// Overrides the base displacement in points.
    pub const fn base_displacement(mut self, base_displacement: f64) -> Self {
        self.base_displacement = base_displacement;
        self
    }

    /// Overrides the decay factor per layer.
    pub const fn decay(mut self, decay: f64) -> Self {
        self.decay = decay;
        self
    }

    /// Overrides the stagger delay increment in milliseconds.
    pub const fn stagger_ms(mut self, stagger_ms: u64) -> Self {
        self.stagger_ms = stagger_ms;
        self
    }

    /// Sets an optional maximum neighbor layer cutoff.
    pub const fn max_distance(mut self, max_distance: Option<usize>) -> Self {
        self.max_distance = max_distance;
        self
    }
}

/// Computed ripple displacement and stagger delay for a single list neighbor.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RippleOffset {
    /// Signed displacement along the reorder axis in points (negative before the
    /// insertion gap, positive after it, `0.0` if unaffected).
    pub displacement: f64,
    /// Animation start delay in milliseconds (`stagger_ms * layer`).
    pub delay_ms: u64,
    /// Zero-based distance layer from the insertion gap (`0` = immediate neighbor).
    pub layer: usize,
}

impl RippleOffset {
    /// Zero displacement and delay (unaffected or dragged item).
    pub const ZERO: Self = Self {
        displacement: 0.0,
        delay_ms: 0,
        layer: 0,
    };
}

/// Computes unsigned neighbor ripple magnitude `base * decay^layer` (Kubai 005).
///
/// Non-finite or negative `base_displacement` yields `0.0`; `decay` is clamped
/// to `0.0..=1.0`.
pub fn ripple_displacement(layer: usize, base_displacement: f64, decay: f64) -> f64 {
    if !base_displacement.is_finite() || base_displacement <= 0.0 {
        return 0.0;
    }
    let decay = if decay.is_finite() {
        decay.clamp(0.0, 1.0)
    } else {
        DEFAULT_RIPPLE_DECAY
    };
    let exp = i32::try_from(layer).unwrap_or(i32::MAX);
    base_displacement * decay.powi(exp)
}

/// Computes neighbor ripple stagger delay `stagger_ms * layer` in milliseconds (Kubai 005).
pub const fn ripple_delay_ms(layer: usize, stagger_ms: u64) -> u64 {
    stagger_ms.saturating_mul(layer as u64)
}

/// Computes the signed [`RippleOffset`] for `item_index` relative to an
/// insertion gap at `insertion_index` (the gap between `insertion_index - 1`
/// and `insertion_index`).
///
/// Items before the gap displace negatively; items at or after the gap displace
/// positively. Returns `None` if `config.max_distance` excludes `layer`.
pub fn compute_neighbor_ripple(
    item_index: usize,
    insertion_index: usize,
    config: RippleConfig,
) -> Option<RippleOffset> {
    let (sign, layer) = if item_index < insertion_index {
        (-1.0, insertion_index - 1 - item_index)
    } else {
        (1.0, item_index - insertion_index)
    };
    if let Some(max) = config.max_distance
        && layer > max
    {
        return None;
    }
    let magnitude = ripple_displacement(layer, config.base_displacement, config.decay);
    Some(RippleOffset {
        displacement: sign * magnitude,
        delay_ms: ripple_delay_ms(layer, config.stagger_ms),
        layer,
    })
}

/// Computes [`RippleOffset`] values for every item in a list of `item_count`
/// items when inserting at `insertion_index`.
///
/// - The item at `dragged_index` always receives [`RippleOffset::ZERO`].
/// - If `insertion_index` is adjacent to `dragged_index`'s own original slot
///   (`insertion_index == dragged || insertion_index == dragged + 1`), all items
///   receive [`RippleOffset::ZERO`] (Kubai 005: no insertion line / ripple at
///   the dragged item's own original position).
pub fn compute_list_ripples(
    item_count: usize,
    insertion_index: usize,
    dragged_index: Option<usize>,
    config: RippleConfig,
) -> Vec<RippleOffset> {
    if item_count == 0 {
        return Vec::new();
    }
    let gap = insertion_index.min(item_count);
    if let Some(dragged) = dragged_index
        && (gap == dragged || gap == dragged.saturating_add(1))
    {
        return vec![RippleOffset::ZERO; item_count];
    }

    (0..item_count)
        .map(|idx| {
            if dragged_index == Some(idx) {
                RippleOffset::ZERO
            } else {
                compute_neighbor_ripple(idx, gap, config).unwrap_or(RippleOffset::ZERO)
            }
        })
        .collect()
}

/// Pure helper returning a new [`Vec`] with the item at `from` moved to `to`.
///
/// If either index is out of bounds or `from == to`, returns a clone of `list`.
pub fn array_move<T: Clone>(list: &[T], from: usize, to: usize) -> Vec<T> {
    if from >= list.len() || to >= list.len() || from == to {
        return list.to_vec();
    }
    let mut next = list.to_vec();
    let item = next.remove(from);
    next.insert(to, item);
    next
}

/// Reason why a reorder operation was committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum ReorderReason {
    Keyboard,
    Drag,
    Imperative,
    Agent,
}

impl ReorderReason {
    /// Returns the canonical kebab-case wire name matching TSX `ReorderReason`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Keyboard => "keyboard",
            Self::Drag => "drag",
            Self::Imperative => "imperative",
            Self::Agent => "agent",
        }
    }

    /// Maps this reorder reason to its canonical [`ChangeSource`].
    pub const fn source(self) -> ChangeSource {
        match self {
            Self::Keyboard => ChangeSource::Keyboard,
            Self::Drag => ChangeSource::Pointer,
            Self::Imperative => ChangeSource::Programmatic,
            Self::Agent => ChangeSource::Agent,
        }
    }
}

impl AsRef<str> for ReorderReason {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ReorderReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Axis along which items are laid out for drag reordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum ReorderAxis {
    #[default]
    Vertical,
    Horizontal,
}

impl ReorderAxis {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
        }
    }
}

impl AsRef<str> for ReorderAxis {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ReorderAxis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Configuration for [`compute_drag_delta`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragDeltaOptions {
    /// Axis along which items are laid out (default: [`ReorderAxis::Vertical`]).
    pub axis: ReorderAxis,
    /// Size of one item slot along the axis in points (default: `44.0`).
    pub item_extent: f64,
    /// Minimum drag distance in points before crossing into an adjacent slot
    /// (default: `item_extent * 0.5`).
    pub threshold: Option<f64>,
}

impl Default for DragDeltaOptions {
    fn default() -> Self {
        Self {
            axis: ReorderAxis::Vertical,
            item_extent: DEFAULT_ITEM_EXTENT,
            threshold: None,
        }
    }
}

impl DragDeltaOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn axis(mut self, axis: ReorderAxis) -> Self {
        self.axis = axis;
        self
    }

    pub fn item_extent(mut self, item_extent: f64) -> Self {
        self.item_extent = item_extent;
        self
    }

    pub fn threshold(mut self, threshold: f64) -> Self {
        self.threshold = Some(threshold);
        self
    }
}

/// Converts a pan gesture translation `(dx, dy)` into a signed slot index delta,
/// returning `0` when the gesture stayed below the activation threshold.
pub fn compute_drag_delta(dx: f64, dy: f64, options: DragDeltaOptions) -> isize {
    let item_extent = if options.item_extent.is_finite() && options.item_extent > 0.0 {
        options.item_extent.max(1.0)
    } else if options.item_extent.is_finite() {
        1.0
    } else {
        DEFAULT_ITEM_EXTENT
    };
    let threshold = options
        .threshold
        .filter(|t| t.is_finite() && *t >= 0.0)
        .unwrap_or(item_extent * 0.5);

    let offset = match options.axis {
        ReorderAxis::Horizontal => dx,
        ReorderAxis::Vertical => dy,
    };
    if !offset.is_finite() {
        return 0;
    }

    let abs_offset = offset.abs();
    if abs_offset < threshold {
        return 0;
    }

    let raw_steps = (abs_offset / item_extent).round().max(1.0);
    let steps = if raw_steps >= isize::MAX as f64 {
        isize::MAX
    } else {
        raw_steps as isize
    };
    if offset > 0.0 { steps } else { -steps }
}

/// Computes the destination slot index for variable-size items along the drag axis
/// using `pointer_offset` compared against each item's center midpoint.
pub fn drop_index(pointer_offset: f64, item_midpoints: &[f64], from_index: usize) -> usize {
    let n = item_midpoints.len();
    if n == 0 || !pointer_offset.is_finite() {
        return from_index;
    }
    let from = from_index.min(n - 1);
    if pointer_offset >= item_midpoints[from] {
        let mut target = from;
        for (i, &mid) in item_midpoints.iter().enumerate().skip(from + 1) {
            if pointer_offset >= mid {
                target = i;
            } else {
                break;
            }
        }
        return target;
    }
    let mut target = from;
    for i in (0..from).rev() {
        if pointer_offset <= item_midpoints[i] {
            target = i;
        } else {
            break;
        }
    }
    target
}

/// Live preview state during an active grab or drag reorder gesture.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReorderDraft<K = String> {
    pub active_key: K,
    pub from_index: usize,
    pub to_index: usize,
    pub order: Vec<K>,
}

/// Committed reorder payload emitted by [`Reorder::commit`], [`Reorder::step`],
/// [`Reorder::move_key_to`], and [`Reorder::pan_end`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReorderCommit<K = String> {
    pub order: Vec<K>,
    pub from: usize,
    pub to: usize,
    pub reason: ReorderReason,
    pub source: ChangeSource,
}

fn clamp_signed_index(base: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let max_idx = len - 1;
    if delta >= 0 {
        base.saturating_add(delta as usize).min(max_idx)
    } else {
        base.saturating_sub(delta.unsigned_abs())
    }
}

/// Pure reorder state machine supporting draft-based drag/keyboard grabs,
/// pan translation deltas, and direct one-shot moves.
#[derive(Debug, Clone, PartialEq)]
pub struct Reorder<K = String> {
    axis: ReorderAxis,
    item_extent: f64,
    threshold: Option<f64>,
    draft: Option<ReorderDraft<K>>,
}

impl<K> Default for Reorder<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> Reorder<K> {
    /// Creates a new vertical [`Reorder`] state machine with default extent (44 pt).
    pub fn new() -> Self {
        Self {
            axis: ReorderAxis::Vertical,
            item_extent: DEFAULT_ITEM_EXTENT,
            threshold: None,
            draft: None,
        }
    }

    pub fn with_axis(mut self, axis: ReorderAxis) -> Self {
        self.axis = axis;
        self
    }

    pub fn with_item_extent(mut self, item_extent: f64) -> Self {
        if item_extent.is_finite() && item_extent > 0.0 {
            self.item_extent = item_extent;
        }
        self
    }

    pub fn with_threshold(mut self, threshold: f64) -> Self {
        if threshold.is_finite() && threshold >= 0.0 {
            self.threshold = Some(threshold);
        }
        self
    }

    pub const fn axis(&self) -> ReorderAxis {
        self.axis
    }

    pub fn set_axis(&mut self, axis: ReorderAxis) {
        self.axis = axis;
    }

    pub const fn item_extent(&self) -> f64 {
        self.item_extent
    }

    pub fn set_item_extent(&mut self, item_extent: f64) {
        if item_extent.is_finite() && item_extent > 0.0 {
            self.item_extent = item_extent;
        }
    }

    pub const fn threshold(&self) -> Option<f64> {
        self.threshold
    }

    pub fn set_threshold(&mut self, threshold: Option<f64>) {
        self.threshold = threshold.filter(|t| t.is_finite() && *t >= 0.0);
    }

    /// Returns the active reorder draft, if any.
    pub fn draft(&self) -> Option<&ReorderDraft<K>> {
        self.draft.as_ref()
    }

    /// Cancels the active draft without committing.
    pub fn cancel(&mut self) {
        self.draft = None;
    }

    fn drag_options(&self) -> DragDeltaOptions {
        DragDeltaOptions {
            axis: self.axis,
            item_extent: self.item_extent,
            threshold: self.threshold,
        }
    }
}

impl<K: Clone + PartialEq> Reorder<K> {
    /// Begins a reorder draft for `key` within `keys`. Returns `None` if `key`
    /// is not present in `keys`.
    pub fn start(&mut self, keys: &[K], key: &K) -> Option<&ReorderDraft<K>> {
        let from_index = keys.iter().position(|k| k == key)?;
        self.draft = Some(ReorderDraft {
            active_key: key.clone(),
            from_index,
            to_index: from_index,
            order: keys.to_vec(),
        });
        self.draft.as_ref()
    }

    /// Moves the active draft item to `index` (clamped to `0..order.len()`).
    pub fn move_to(&mut self, index: usize) -> Option<&ReorderDraft<K>> {
        let draft = self.draft.as_mut()?;
        if draft.order.is_empty() {
            return Some(draft);
        }
        let clamped = index.min(draft.order.len() - 1);
        let current_idx = draft.order.iter().position(|k| k == &draft.active_key)?;
        if clamped != current_idx {
            draft.order = array_move(&draft.order, current_idx, clamped);
            draft.to_index = clamped;
        }
        Some(draft)
    }

    /// Moves the active draft item by a signed `delta` relative to its current
    /// position in the draft, clamping at the ends of the list.
    pub fn move_by(&mut self, delta: isize) -> Option<&ReorderDraft<K>> {
        let target = {
            let draft = self.draft.as_ref()?;
            let current_idx = draft.order.iter().position(|k| k == &draft.active_key)?;
            clamp_signed_index(current_idx, delta, draft.order.len())
        };
        self.move_to(target)
    }

    /// Commits the active draft and clears it.
    ///
    /// Returns `None` if no draft was active or the item did not change index
    /// (`from_index == to_index`).
    pub fn commit(&mut self, reason: ReorderReason) -> Option<ReorderCommit<K>> {
        let draft = self.draft.take()?;
        if draft.from_index == draft.to_index {
            return None;
        }
        Some(ReorderCommit {
            order: draft.order,
            from: draft.from_index,
            to: draft.to_index,
            reason,
            source: reason.source(),
        })
    }

    /// Immediately moves `key` by a signed `delta` (clamped to list bounds) and
    /// returns the committed result if the index changed.
    pub fn step(
        &self,
        keys: &[K],
        key: &K,
        delta: isize,
        reason: ReorderReason,
    ) -> Option<ReorderCommit<K>> {
        let from = keys.iter().position(|k| k == key)?;
        let to = clamp_signed_index(from, delta, keys.len());
        if to == from {
            return None;
        }
        Some(ReorderCommit {
            order: array_move(keys, from, to),
            from,
            to,
            reason,
            source: reason.source(),
        })
    }

    /// Immediately moves `key` to `to_index` (clamped to list bounds) and
    /// returns the committed result if the index changed.
    pub fn move_key_to(
        &self,
        keys: &[K],
        key: &K,
        to_index: usize,
        reason: ReorderReason,
    ) -> Option<ReorderCommit<K>> {
        let from = keys.iter().position(|k| k == key)?;
        if keys.is_empty() {
            return None;
        }
        let to = to_index.min(keys.len() - 1);
        if to == from {
            return None;
        }
        Some(ReorderCommit {
            order: array_move(keys, from, to),
            from,
            to,
            reason,
            source: reason.source(),
        })
    }

    /// Begins a pan drag draft (alias for [`Reorder::start`]).
    pub fn pan_start(&mut self, keys: &[K], key: &K) -> Option<&ReorderDraft<K>> {
        self.start(keys, key)
    }

    /// Updates the active pan draft from a cumulative translation `(dx, dy)`
    /// relative to the drag's starting index (`from_index`).
    pub fn pan_move(&mut self, dx: f64, dy: f64) -> Option<&ReorderDraft<K>> {
        let delta = compute_drag_delta(dx, dy, self.drag_options());
        let target = {
            let draft = self.draft.as_ref()?;
            clamp_signed_index(draft.from_index, delta, draft.order.len())
        };
        self.move_to(target)
    }

    /// Completes or cancels the active pan draft from final translation `(dx, dy)`.
    pub fn pan_end(&mut self, dx: f64, dy: f64, cancelled: bool) -> Option<ReorderCommit<K>> {
        self.draft.as_ref()?;
        if cancelled {
            self.cancel();
            return None;
        }
        let delta = compute_drag_delta(dx, dy, self.drag_options());
        if delta == 0 {
            self.cancel();
            return None;
        }
        let target = {
            let draft = self.draft.as_ref()?;
            clamp_signed_index(draft.from_index, delta, draft.order.len())
        };
        self.move_to(target);
        self.commit(ReorderReason::Drag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_move_handles_valid_and_out_of_bounds_indices() {
        assert_eq!(array_move(&["a", "b", "c"], 2, 0), vec!["c", "a", "b"]);
        assert_eq!(array_move(&["a", "b", "c"], 0, 2), vec!["b", "c", "a"]);
        assert_eq!(array_move(&["a", "b", "c"], 1, 1), vec!["a", "b", "c"]);
        assert_eq!(array_move(&["a", "b", "c"], 5, 0), vec!["a", "b", "c"]);
        assert_eq!(array_move(&["a", "b", "c"], 0, 5), vec!["a", "b", "c"]);
    }

    #[test]
    fn compute_drag_delta_matches_tsx_thresholds_and_clamping() {
        let v44 = DragDeltaOptions::new().item_extent(44.0);
        assert_eq!(compute_drag_delta(0.0, 10.0, v44), 0);
        assert_eq!(compute_drag_delta(0.0, 24.0, v44), 1);
        assert_eq!(compute_drag_delta(0.0, 92.0, v44), 2);
        assert_eq!(compute_drag_delta(0.0, -50.0, v44), -1);

        let h50 = DragDeltaOptions::new()
            .axis(ReorderAxis::Horizontal)
            .item_extent(50.0);
        assert_eq!(compute_drag_delta(60.0, 0.0, h50), 1);
        assert_eq!(compute_drag_delta(-100.0, 0.0, h50), -2);

        // Zero/sub-1 extent clamps safely to 1.0; non-finite offsets yield 0.
        let tiny = DragDeltaOptions::new().item_extent(0.0).threshold(0.5);
        assert_eq!(compute_drag_delta(0.0, 3.0, tiny), 3);
        assert_eq!(compute_drag_delta(0.0, f64::NAN, v44), 0);
        assert_eq!(compute_drag_delta(0.0, f64::INFINITY, v44), 0);
    }

    #[test]
    fn draft_move_by_clamps_and_commits_with_source_attribution() {
        let mut order = vec!["one", "two", "three"];
        let mut r = Reorder::new();

        assert!(r.start(&order, &"missing").is_none());
        let d = r.start(&order, &"three").unwrap();
        assert_eq!(d.from_index, 2);
        assert_eq!(d.to_index, 2);

        // Overshooting negative delta clamps to 0.
        let d = r.move_by(-10).unwrap();
        assert_eq!(d.to_index, 0);
        assert_eq!(d.order, vec!["three", "one", "two"]);

        // Overshooting positive index in move_to clamps to len - 1.
        let d = r.move_to(99).unwrap();
        assert_eq!(d.to_index, 2);
        assert_eq!(d.order, vec!["one", "two", "three"]);

        // Committing when back at original position yields None and clears draft.
        assert!(r.commit(ReorderReason::Keyboard).is_none());
        assert!(r.draft().is_none());

        // Move back to 0 and commit.
        r.start(&order, &"three");
        r.move_by(-2);
        let commit = r.commit(ReorderReason::Keyboard).unwrap();
        assert_eq!(commit.from, 2);
        assert_eq!(commit.to, 0);
        assert_eq!(commit.reason, ReorderReason::Keyboard);
        assert_eq!(commit.source, ChangeSource::Keyboard);
        order = commit.order;
        assert_eq!(order, vec!["three", "one", "two"]);
    }

    #[test]
    fn pan_drag_clamping_commit_and_cancel() {
        let order = vec!["Alpha", "Beta", "Gamma", "Delta"];
        let mut r = Reorder::new().with_item_extent(40.0);

        r.pan_start(&order, &"Alpha");
        // Huge drag down clamps to last index (3).
        let d = r.pan_move(0.0, 500.0).unwrap();
        assert_eq!(d.to_index, 3);
        assert_eq!(d.order, vec!["Beta", "Gamma", "Delta", "Alpha"]);

        // Move back to 2 slots down and commit.
        r.pan_move(0.0, 80.0);
        assert_eq!(
            r.draft().unwrap().order,
            vec!["Beta", "Gamma", "Alpha", "Delta"]
        );
        let commit = r.pan_end(0.0, 80.0, false).unwrap();
        assert_eq!(commit.order, vec!["Beta", "Gamma", "Alpha", "Delta"]);
        assert_eq!(commit.reason, ReorderReason::Drag);
        assert_eq!(commit.source, ChangeSource::Pointer);
        assert!(r.draft().is_none());

        // Cancelled pan discards draft without committing.
        r.pan_start(&commit.order, &"Delta");
        assert!(r.pan_end(0.0, -120.0, true).is_none());
        assert!(r.draft().is_none());

        // Below-threshold pan end discards draft without committing.
        r.pan_start(&commit.order, &"Delta");
        assert!(r.pan_end(0.0, -5.0, false).is_none());
        assert!(r.draft().is_none());
    }

    #[test]
    fn step_and_move_key_to_one_shot_operations() {
        let order = vec!["a", "b", "c"];
        let r = Reorder::new();

        // Stepping past boundary is a no-op.
        assert!(r.step(&order, &"a", -1, ReorderReason::Keyboard).is_none());

        let moved = r.step(&order, &"a", 5, ReorderReason::Agent).unwrap();
        assert_eq!(moved.order, vec!["b", "c", "a"]);
        assert_eq!(moved.from, 0);
        assert_eq!(moved.to, 2);
        assert_eq!(moved.source, ChangeSource::Agent);

        let moved2 = r
            .move_key_to(&order, &"c", 0, ReorderReason::Imperative)
            .unwrap();
        assert_eq!(moved2.order, vec!["c", "a", "b"]);
        assert_eq!(moved2.source, ChangeSource::Programmatic);

        // Moving to same index is a no-op.
        assert!(
            r.move_key_to(&order, &"b", 1, ReorderReason::Imperative)
                .is_none()
        );
    }

    #[test]
    fn variable_height_drop_index_uses_midpoints() {
        // Items with heights [40, 80, 40] -> origins [0, 40, 120] -> midpoints [20, 80, 160].
        let mids = [20.0, 80.0, 160.0];
        assert_eq!(drop_index(50.0, &mids, 0), 0);
        assert_eq!(drop_index(85.0, &mids, 0), 1);
        assert_eq!(drop_index(165.0, &mids, 0), 2);
        assert_eq!(drop_index(15.0, &mids, 2), 0);
        assert_eq!(drop_index(75.0, &mids, 2), 1);
        assert_eq!(drop_index(85.0, &mids, 2), 2);
    }

    #[test]
    fn neighbor_ripple_displacement_and_stagger_follow_kubai_005_formula() {
        // Icons preset: 10 * 0.7^n, 24ms * n
        assert!((ripple_displacement(0, 10.0, 0.7) - 10.0).abs() < 1e-9);
        assert!((ripple_displacement(1, 10.0, 0.7) - 7.0).abs() < 1e-9);
        assert!((ripple_displacement(2, 10.0, 0.7) - 4.9).abs() < 1e-9);
        assert_eq!(ripple_delay_ms(0, 24), 0);
        assert_eq!(ripple_delay_ms(1, 24), 24);
        assert_eq!(ripple_delay_ms(3, 24), 72);

        // Gap at index 2 pushes items 0..2 negatively and items 2..5 positively.
        let cfg = RippleConfig::for_icons();
        let left_near = compute_neighbor_ripple(1, 2, cfg).expect("left_near");
        assert!((left_near.displacement - (-10.0)).abs() < 1e-9);
        assert_eq!(left_near.delay_ms, 0);
        assert_eq!(left_near.layer, 0);

        let left_far = compute_neighbor_ripple(0, 2, cfg).expect("left_far");
        assert!((left_far.displacement - (-7.0)).abs() < 1e-9);
        assert_eq!(left_far.delay_ms, 24);
        assert_eq!(left_far.layer, 1);

        let right_near = compute_neighbor_ripple(2, 2, cfg).expect("right_near");
        assert!((right_near.displacement - 10.0).abs() < 1e-9);
        assert_eq!(right_near.delay_ms, 0);

        let right_far = compute_neighbor_ripple(3, 2, cfg).expect("right_far");
        assert!((right_far.displacement - 7.0).abs() < 1e-9);
        assert_eq!(right_far.delay_ms, 24);

        // Cards preset uses 8px base.
        let card_near = compute_neighbor_ripple(2, 2, RippleConfig::for_cards()).expect("card");
        assert!((card_near.displacement - 8.0).abs() < 1e-9);

        // List helper suppresses ripple when inserting at dragged item's own slot.
        let noop = compute_list_ripples(4, 1, Some(1), cfg);
        assert!(noop.iter().all(|r| *r == RippleOffset::ZERO));

        let active = compute_list_ripples(4, 3, Some(0), cfg);
        assert_eq!(active[0], RippleOffset::ZERO);
        assert!((active[2].displacement - (-10.0)).abs() < 1e-9);
        assert!((active[3].displacement - 10.0).abs() < 1e-9);
    }
}
