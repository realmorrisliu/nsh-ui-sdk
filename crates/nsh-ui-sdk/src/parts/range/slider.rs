use std::sync::atomic::AtomicUsize;

use nsh_core::element::{ClaimRequest, ResponderEvent, TouchClaim};
use nsh_core::keymap::{OverFocused, When};
use nsh_core::{Bounds, KeyEvent, Points};

use super::{
    DEFAULT_FINE_STEP_MULTIPLIER, DEFAULT_PAGE_FRACTION, RangePartsConfig, RangePartsCore,
    SliderOrientation, clamp_and_snap, effective_step, normalized_bounds, slider_key_capture,
};
use crate::parts::*;
use crate::presence::use_agent_presence_store;

/// Result returned when an interactive slider drag commits via [`SliderParts::commit_drag`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderDragCommit {
    /// Value recorded when the drag gesture began.
    pub previous: f64,
    /// Final clamped and snapped value committed on release.
    pub value: f64,
    /// Whether `value` differs from `previous`.
    pub changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ActiveSliderDrag {
    token: u64,
    origin_value: f64,
    current_value: f64,
    start_along: f64,
    track_extent: f64,
    previewed: bool,
    precise_mode: bool,
    raw_value: f64,
    last_along: f64,
}

#[derive(Default)]
struct SliderDragState {
    active: Option<ActiveSliderDrag>,
    next_token: u64,
}

/// Composable headless parts controller for a numeric slider (`use_slider_parts`).
#[derive(Clone)]
pub struct SliderParts {
    core: RangePartsCore,
    orientation: SliderOrientation,
    large_step: Option<f64>,
    fine_step_multiplier: f64,
    drag: Arc<Mutex<SliderDragState>>,
    dragging: Signal<bool>,
    drag_revision: Signal<u64>,
    track_bounds: Signal<Option<Bounds<Points>>>,
    track_extent_override: Arc<Mutex<Option<f64>>>,
    extent_revision: Signal<u64>,
    track_ref: Arc<Mutex<Option<ElementRef>>>,
    thumb_ref: Arc<Mutex<Option<ElementRef>>>,
    track_bound: Arc<AtomicBool>,
    thumb_mount_count: Arc<AtomicUsize>,
    thumb_mounted: Signal<bool>,
    thumb_focused: Arc<AtomicBool>,
}

impl SliderParts {
    pub fn id(&self) -> &str {
        &self.core.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.core.handle.as_ref()
    }

    pub fn value(&self) -> f64 {
        self.core.value()
    }

    /// Returns the current minimum bound (reactive when backed by `bounds_fn` or `set_bounds`).
    pub fn min(&self) -> f64 {
        self.core.bounds().0
    }

    /// Returns the current maximum bound (reactive when backed by `bounds_fn` or `set_bounds`).
    pub fn max(&self) -> f64 {
        self.core.bounds().1
    }

    /// Returns the current step increment (reactive when backed by `bounds_fn` or `set_bounds`).
    pub fn step(&self) -> f64 {
        self.core.bounds().2
    }

    /// Updates `(min, max, step)` dynamically without remounting the slider or dropping focus.
    /// Ignored when `RangePartsConfig::bounds_fn` is configured.
    pub fn set_bounds(&self, min: f64, max: f64, step: f64) {
        self.core.set_bounds(min, max, step);
    }

    /// Returns the configured slider track orientation (`Horizontal` by default).
    pub fn orientation(&self) -> SliderOrientation {
        self.orientation
    }

    pub fn set_value(&self, next: f64) -> Result<(), String> {
        self.core.set_value(next)
    }

    pub fn increment(&self, steps: f64) -> Result<(), String> {
        self.core.increment(steps)
    }

    pub fn decrement(&self, steps: f64) -> Result<(), String> {
        self.core.decrement(steps)
    }

    pub fn with_test_id(&self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.core.test_id_slot, &test_id.into());
        self.clone()
    }

    fn set_dragging_flag(&self, active: bool) {
        if untracked(|| self.dragging.try_get()) != Some(active) {
            let _ = self.dragging.try_set(active);
        }
    }

    fn bump_drag(&self) {
        let next = untracked(|| self.drag_revision.try_get())
            .unwrap_or(0)
            .wrapping_add(1);
        let _ = self.drag_revision.try_set(next);
    }

    fn fine_snap_step(&self, step: f64) -> f64 {
        if step.is_finite() && step > 0.0 {
            step * self.fine_step_multiplier
        } else {
            0.0
        }
    }

    fn effective_large_step(&self, min: f64, max: f64, step: f64) -> f64 {
        if let Some(delta) = self.large_step
            && delta.is_finite()
            && delta > 0.0
        {
            return delta;
        }
        let (lo, hi) = normalized_bounds(min, max);
        let span = hi - lo;
        (span * DEFAULT_PAGE_FRACTION).max(effective_step(min, max, step))
    }

    /// Returns `true` while a pointer track/thumb drag is active (reactive read, only
    /// notifies subscribers on drag start and drag end — never per 60fps move frame).
    pub fn is_dragging(&self) -> bool {
        self.dragging.try_get().unwrap_or(false)
    }

    /// Returns the live draft value during an interactive track/thumb drag, or `None` when
    /// idle (reactive read).
    pub fn draft_value(&self) -> Option<f64> {
        let _ = self.drag_revision.try_get();
        self.drag
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .map(|d| d.current_value)
    }

    /// Returns the pre-drag value recorded when the active drag began, or `None` when idle
    /// (reactive read).
    pub fn drag_origin(&self) -> Option<f64> {
        let _ = self.drag_revision.try_get();
        self.drag
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .map(|d| d.origin_value)
    }

    /// Returns the value to render visually: live draft while dragging, else committed
    /// [`Self::value`] (reactive read).
    pub fn display_value(&self) -> f64 {
        self.draft_value().unwrap_or_else(|| self.value())
    }

    /// Returns the normalized `0.0..=1.0` position of [`Self::display_value`] within
    /// `[min, max]` (reactive read).
    pub fn fraction(&self) -> f64 {
        let (min, max, _) = self.core.bounds();
        let (lo, hi) = normalized_bounds(min, max);
        let span = hi - lo;
        if span <= 0.0 {
            return 0.0;
        }
        let val = self.display_value();
        if !val.is_finite() {
            return 0.0;
        }
        ((val - lo) / span).clamp(0.0, 1.0)
    }

    /// Maps a normalized `0.0..=1.0` fraction along `[min, max]` to a clamped & snapped value.
    pub fn value_for_fraction(&self, fraction: f64) -> f64 {
        let (min, max, step) = self.core.bounds();
        let (lo, hi) = normalized_bounds(min, max);
        let f = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        clamp_and_snap(lo + f * (hi - lo), lo, hi, step)
    }

    /// Returns the last measured track layout bounds from [`Self::bind_track`]'s `on_layout`
    /// or [`Self::set_track_bounds`] (reactive read).
    pub fn track_bounds(&self) -> Option<Bounds<Points>> {
        self.track_bounds.try_get().flatten()
    }

    /// Updates the measured track bounds (called automatically by [`Self::bind_track`]).
    pub fn set_track_bounds(&self, bounds: Bounds<Points>) {
        let _ = self.track_bounds.try_set(Some(bounds));
    }

    /// Explicitly sets the track extent (in points along [`Self::orientation`]) used to map
    /// pointer coordinates to `[min, max]` fractions.
    pub fn set_track_extent(&self, extent: f64) {
        let normalized = (extent.is_finite() && extent > 0.0).then_some(extent);
        *self
            .track_extent_override
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = normalized;
        let next = untracked(|| self.extent_revision.try_get())
            .unwrap_or(0)
            .wrapping_add(1);
        let _ = self.extent_revision.try_set(next);
    }

    /// Returns the active track extent in points along [`Self::orientation`], or `0.0` before
    /// layout/configuration (reactive read: subscribes to `on_layout` / `set_track_extent`).
    pub fn track_extent(&self) -> f64 {
        let _ = self.extent_revision.try_get();
        if let Some(ext) = *self
            .track_extent_override
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            return ext;
        }
        let Some(bounds) = self.track_bounds.try_get().flatten() else {
            return 0.0;
        };
        let ext = match self.orientation {
            SliderOrientation::Horizontal => f64::from(bounds.size.width.0),
            SliderOrientation::Vertical => f64::from(bounds.size.height.0),
        };
        if ext.is_finite() && ext > 0.0 {
            ext
        } else {
            0.0
        }
    }

    fn track_extent_untracked(&self) -> f64 {
        untracked(|| self.track_extent())
    }

    /// Returns the [`ElementRef`] attached to the track by [`Self::bind_track`].
    pub fn track_ref(&self) -> ElementRef {
        lazy_element_ref(&self.track_ref)
    }

    /// Returns the [`ElementRef`] attached to the thumb by [`Self::bind_thumb`].
    pub fn thumb_ref(&self) -> ElementRef {
        lazy_element_ref(&self.thumb_ref)
    }

    /// Begins an interactive drag anchored at the slider's current value (used by
    /// [`Self::bind_thumb`] so grabbing the thumb never jumps under the pointer).
    /// Subsequent movement is driven relative to the grant point via [`Self::update_drag_by`].
    pub fn begin_drag_from_current(&self, precise: bool) -> Option<f64> {
        if self.core.is_disabled() {
            return None;
        }
        let extent = self.track_extent_untracked();
        if extent <= 0.0 {
            return None;
        }
        let (min, max, _) = self.core.bounds_untracked();
        let (lo, hi) = normalized_bounds(min, max);
        let raw_origin = self.value();
        let origin = if raw_origin.is_finite() {
            raw_origin
        } else {
            lo
        };
        let clamped_origin = origin.clamp(lo, hi);
        let span = hi - lo;
        let frac = if span > 0.0 {
            ((clamped_origin - lo) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let start_along = frac * extent;

        {
            let mut state = self.drag.lock().unwrap_or_else(|e| e.into_inner());
            state.next_token = state.next_token.wrapping_add(1);
            let token = state.next_token;
            state.active = Some(ActiveSliderDrag {
                token,
                origin_value: origin,
                current_value: origin,
                start_along,
                track_extent: extent,
                previewed: false,
                precise_mode: precise,
                raw_value: clamped_origin,
                last_along: start_along,
            });
        }
        self.set_dragging_flag(true);
        self.bump_drag();
        Some(origin)
    }

    /// Begins an interactive track drag at `along` points from the `min` end of the track
    /// (left for horizontal, bottom for vertical). Emits `on_preview` if the mapped value
    /// differs from the pre-drag value without committing.
    pub fn begin_drag_at(&self, along: f64, precise: bool) -> Option<f64> {
        if self.core.is_disabled() || !along.is_finite() {
            return None;
        }
        let extent = self.track_extent_untracked();
        if extent <= 0.0 {
            return None;
        }
        let (min, max, step) = self.core.bounds_untracked();
        let (lo, hi) = normalized_bounds(min, max);
        let raw_origin = self.value();
        let origin = if raw_origin.is_finite() {
            raw_origin
        } else {
            lo
        };
        let frac = (along / extent).clamp(0.0, 1.0);
        let raw = (lo + frac * (hi - lo)).clamp(lo, hi);
        let snap_step = if precise {
            self.fine_snap_step(step)
        } else {
            step
        };
        let candidate = clamp_and_snap(raw, lo, hi, snap_step);

        let token = {
            let mut state = self.drag.lock().unwrap_or_else(|e| e.into_inner());
            state.next_token = state.next_token.wrapping_add(1);
            let token = state.next_token;
            state.active = Some(ActiveSliderDrag {
                token,
                origin_value: origin,
                current_value: origin,
                start_along: along,
                track_extent: extent,
                previewed: false,
                precise_mode: precise,
                raw_value: raw,
                last_along: along,
            });
            token
        };
        self.set_dragging_flag(true);

        let mut accepted = origin;
        if (candidate - origin).abs() > f64::EPSILON && self.core.invoke_preview(candidate).is_ok()
        {
            let mut state = self.drag.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(active) = state.active.as_mut()
                && active.token == token
            {
                active.current_value = candidate;
                if self.core.has_preview() {
                    active.previewed = true;
                }
                accepted = candidate;
            }
        }
        self.bump_drag();
        Some(accepted)
    }

    /// Updates an active track/thumb drag by cumulative `delta_along` points toward `max`
    /// since grant (matching `ResponderEvent::gesture.delta`).
    pub fn update_drag_by(&self, delta_along: f64, precise: bool) -> Option<f64> {
        if self.core.is_disabled() {
            let _ = self.cancel_drag();
            return None;
        }
        if !delta_along.is_finite() {
            return untracked(|| self.draft_value());
        }
        let (min, max, step) = self.core.bounds_untracked();
        let (lo, hi) = normalized_bounds(min, max);
        let span = hi - lo;

        let step_info = {
            let mut state = self.drag.lock().unwrap_or_else(|e| e.into_inner());
            let active = state.active.as_mut()?;
            let along = active.start_along + delta_along;
            let (raw, snap_step) = if !precise && !active.precise_mode {
                let frac = (along / active.track_extent).clamp(0.0, 1.0);
                (lo + frac * span, step)
            } else {
                active.precise_mode = true;
                let step_delta = along - active.last_along;
                let scale = if precise {
                    self.fine_step_multiplier
                } else {
                    1.0
                };
                let next_raw = (active.raw_value
                    + (step_delta / active.track_extent) * span * scale)
                    .clamp(lo, hi);
                let snap = if precise {
                    self.fine_snap_step(step)
                } else {
                    step
                };
                (next_raw, snap)
            };
            active.last_along = along;
            active.raw_value = raw.clamp(lo, hi);
            let candidate = clamp_and_snap(active.raw_value, lo, hi, snap_step);
            let changed = (candidate - active.current_value).abs() > f64::EPSILON;
            (active.token, active.current_value, candidate, changed)
        };

        let (token, prev_current, candidate, changed) = step_info;
        if !changed {
            return Some(prev_current);
        }

        if self.core.invoke_preview(candidate).is_ok() {
            let mut updated = false;
            {
                let mut state = self.drag.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(active) = state.active.as_mut()
                    && active.token == token
                {
                    active.current_value = candidate;
                    if self.core.has_preview() {
                        active.previewed = true;
                    }
                    updated = true;
                }
            }
            if updated {
                self.bump_drag();
                return Some(candidate);
            }
        }
        Some(prev_current)
    }

    /// Updates an active track/thumb drag to absolute position `along` points from the
    /// `min` end.
    pub fn update_drag_to(&self, along: f64, precise: bool) -> Option<f64> {
        let start_along = {
            let state = self.drag.lock().unwrap_or_else(|e| e.into_inner());
            state.active.map(|a| a.start_along)?
        };
        self.update_drag_by(along - start_along, precise)
    }

    /// Commits the active drag, firing the atomic commit callbacks once if the value
    /// changed since drag start. Rolls back `on_preview(origin)` if committing fails.
    pub fn commit_drag(&self) -> Result<Option<SliderDragCommit>, String> {
        let active = self
            .drag
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .take();
        let Some(drag) = active else {
            return Ok(None);
        };
        self.set_dragging_flag(false);
        self.bump_drag();

        let needs_preview_rollback =
            drag.previewed && (drag.current_value - drag.origin_value).abs() > f64::EPSILON;
        if self.core.is_disabled() {
            if needs_preview_rollback {
                let _ = self.core.invoke_preview(drag.origin_value);
            }
            return Err("disabled".to_string());
        }

        let changed = (drag.current_value - drag.origin_value).abs() > f64::EPSILON;
        if changed
            && let Err(err) = self
                .core
                .commit_value(drag.origin_value, drag.current_value)
        {
            if needs_preview_rollback {
                let _ = self.core.invoke_preview(drag.origin_value);
            }
            return Err(err);
        }
        Ok(Some(SliderDragCommit {
            previous: drag.origin_value,
            value: drag.current_value,
            changed,
        }))
    }

    /// Cancels the active drag (e.g. on `Escape` or responder terminate), restoring the
    /// pre-drag value, rolling back `on_preview(origin)` when a preview diverged, and
    /// invoking `on_cancel(origin)` without committing the canceled edit.
    pub fn cancel_drag(&self) -> Option<f64> {
        let active = self
            .drag
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .take();
        let drag = active?;
        self.set_dragging_flag(false);
        self.bump_drag();
        if drag.previewed && (drag.current_value - drag.origin_value).abs() > f64::EPSILON {
            let _ = self.core.invoke_preview(drag.origin_value);
        }
        self.core.invoke_cancel(drag.origin_value);
        Some(drag.origin_value)
    }

    fn commit_discrete_target(&self, next: f64) -> Result<f64, String> {
        if self.core.is_disabled() {
            return Err("disabled".to_string());
        }
        let prev = self.value();
        if (next - prev).abs() > f64::EPSILON {
            self.core.commit_value(prev, next)?;
        }
        Ok(next)
    }

    /// Steps the slider by signed finite `steps` (positive increases, negative decreases),
    /// using fine precision when `fine` (`Shift`) is `true`, and commits atomically.
    pub fn step_by(&self, steps: f64, fine: bool) -> Result<f64, String> {
        if self.core.is_disabled() {
            return Err("disabled".to_string());
        }
        if !steps.is_finite() {
            return Err("invalid-args: steps must be finite".to_string());
        }
        let (min, max, step) = self.core.bounds_untracked();
        let (lo, hi) = normalized_bounds(min, max);
        let base_step = effective_step(min, max, step);
        let (delta_step, snap_step) = if fine {
            (
                base_step * self.fine_step_multiplier,
                self.fine_snap_step(step),
            )
        } else {
            (base_step, step)
        };
        let next = clamp_and_snap(self.value() + steps * delta_step, lo, hi, snap_step);
        self.commit_discrete_target(next)
    }

    /// Increases the slider by one page (`large_step` or 10% of the range) and commits.
    pub fn page_up(&self) -> Result<f64, String> {
        if self.core.is_disabled() {
            return Err("disabled".to_string());
        }
        let (min, max, step) = self.core.bounds_untracked();
        let (lo, hi) = normalized_bounds(min, max);
        let next = clamp_and_snap(
            self.value() + self.effective_large_step(min, max, step),
            lo,
            hi,
            step,
        );
        self.commit_discrete_target(next)
    }

    /// Decreases the slider by one page (`large_step` or 10% of the range) and commits.
    pub fn page_down(&self) -> Result<f64, String> {
        if self.core.is_disabled() {
            return Err("disabled".to_string());
        }
        let (min, max, step) = self.core.bounds_untracked();
        let (lo, hi) = normalized_bounds(min, max);
        let next = clamp_and_snap(
            self.value() - self.effective_large_step(min, max, step),
            lo,
            hi,
            step,
        );
        self.commit_discrete_target(next)
    }

    /// Jumps the slider to its minimum bound (`Home`) and commits atomically.
    pub fn set_min(&self) -> Result<f64, String> {
        let (min, max, _) = self.core.bounds_untracked();
        let (lo, _) = normalized_bounds(min, max);
        self.commit_discrete_target(lo)
    }

    /// Jumps the slider to its maximum bound (`End`) and commits atomically.
    pub fn set_max(&self) -> Result<f64, String> {
        let (min, max, _) = self.core.bounds_untracked();
        let (_, hi) = normalized_bounds(min, max);
        self.commit_discrete_target(hi)
    }

    /// Handles WAI-ARIA slider keyboard commands (`ArrowLeft`/`ArrowRight`/`ArrowUp`/
    /// `ArrowDown` with optional `shift` fine precision, `Home`, `End`, `PageUp`, `PageDown`,
    /// and `Escape` to cancel an active drag).
    ///
    /// Returns `Ok(true)` when the key was handled, `Ok(false)` when ignored (including
    /// `Escape` while idle so enclosing overlays can dismiss).
    pub fn handle_key(&self, key: &str, shift: bool) -> Result<bool, String> {
        let dragging = untracked(|| self.is_dragging());
        match key {
            "Escape" | "escape" if dragging => {
                let _ = self.cancel_drag();
                Ok(true)
            }
            "ArrowRight" | "right" | "ArrowUp" | "up" => {
                if dragging {
                    return Ok(true);
                }
                self.step_by(1.0, shift)?;
                Ok(true)
            }
            "ArrowLeft" | "left" | "ArrowDown" | "down" => {
                if dragging {
                    return Ok(true);
                }
                self.step_by(-1.0, shift)?;
                Ok(true)
            }
            "PageUp" | "pageup" => {
                if dragging {
                    return Ok(true);
                }
                self.page_up()?;
                Ok(true)
            }
            "PageDown" | "pagedown" => {
                if dragging {
                    return Ok(true);
                }
                self.page_down()?;
                Ok(true)
            }
            "Home" | "home" => {
                if dragging {
                    return Ok(true);
                }
                self.set_min()?;
                Ok(true)
            }
            "End" | "end" => {
                if dragging {
                    return Ok(true);
                }
                self.set_max()?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Handles a native [`nsh_core::KeyEvent`] (ignoring IME composition and Cmd/Ctrl/Alt
    /// shortcuts so application keybindings remain unaffected).
    pub fn handle_key_event(&self, event: &KeyEvent) -> Result<bool, String> {
        if event.is_composing || event.modifiers.holds_shortcut() {
            return Ok(false);
        }
        self.handle_key(event.key.as_str(), event.modifiers.shift)
    }

    fn install_drag_escape_effect(&self) {
        let this_esc = self.clone();
        nsh_core::element::effect(move || {
            if !this_esc.is_dragging() || nsh_core::element::try_os().is_none() {
                return;
            }
            let cancel_this = this_esc.clone();
            nsh_core::element::on_key_with(
                "escape",
                nsh_core::element::KeyOptions {
                    when: When::Always,
                    repeat: false,
                    over_focused: OverFocused::Always,
                    ..Default::default()
                },
                move |_| {
                    let _ = cancel_this.cancel_drag();
                },
            );
        });
    }

    fn bind_track_inner<V>(&self, view: V, with_test_id: bool) -> V
    where
        V: Accessible + Interactive,
    {
        let label: SharedString = self.core.label.clone().into();
        let disabled_fn = self.core.disabled_fn.clone();
        let disabled_for_focus = disabled_fn.clone();
        let disabled_for_claim = disabled_fn.clone();
        let test_id = effective_test_id_for(&self.core.test_id_slot, &self.core.id);
        let guard = Arc::new(TestIdBindingGuard::acquire(
            &self.core.test_id_slot,
            &test_id,
        ));
        let track_ref = self.track_ref();
        self.track_bound.store(true, Ordering::Release);
        if let Some(store) = use_agent_presence_store()
            && !self.core.id.is_empty()
        {
            store.bind_element(self.core.id.clone(), track_ref);
        }
        {
            let track_bound = Arc::clone(&self.track_bound);
            let thumb_count = Arc::clone(&self.thumb_mount_count);
            let thumb_ref_slot = Arc::clone(&self.thumb_ref);
            let id = self.core.id.clone();
            let store = use_agent_presence_store();
            nsh_core::prelude::cleanup(move || {
                track_bound.store(false, Ordering::Release);
                if let Some(store) = store
                    && !id.is_empty()
                {
                    if thumb_count.load(Ordering::Acquire) > 0
                        && let Some(tref) =
                            *thumb_ref_slot.lock().unwrap_or_else(|e| e.into_inner())
                    {
                        store.bind_element(id, tref);
                    } else {
                        store.unbind_element(&id);
                    }
                }
            });
        }

        let orientation = self.orientation;
        let this_layout = self.clone();
        let this_claim = self.clone();
        let this_grant = self.clone();
        let this_move = self.clone();
        let this_release = self.clone();
        let this_terminate = self.clone();
        let this_key = self.clone();
        let this_capture = self.clone();
        let thumb_mounted_for_focus = self.thumb_mounted;
        let thumb_focused_for_track = Arc::clone(&self.thumb_focused);
        let thumb_focused_on_focus = Arc::clone(&self.thumb_focused);

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Adjustable)
            .label(label)
            .accessibility_orientation(Some(orientation.as_axis()))
            .element_ref(&track_ref)
            .focusable(move || {
                !disabled_for_focus.as_ref().is_some_and(|f| f())
                    && !thumb_mounted_for_focus.try_get().unwrap_or(false)
            })
            .accessibility_state(move || {
                guard.mark_mounted();
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
            .on_layout(move |bounds: &Bounds<Points>| {
                if bounds.size.width.0 > 0.0 || bounds.size.height.0 > 0.0 {
                    this_layout.set_track_bounds(*bounds);
                }
            })
            .on_focus(move || {
                thumb_focused_on_focus.store(false, Ordering::Release);
            })
            .capture_keys(move || slider_key_capture(this_capture.is_dragging()))
            .on_key_down(move |event: &KeyEvent| {
                if thumb_focused_for_track.load(Ordering::Acquire) {
                    return;
                }
                let _ = this_key.handle_key_event(event);
            })
            .claim_touches(TouchClaim::on_start().ask(move |request: &ClaimRequest| {
                if !disabled_for_claim.as_ref().is_some_and(|f| f())
                    && this_claim.track_extent_untracked() > 0.0
                {
                    request.claim();
                }
            }))
            .keep_touches(true)
            .on_responder_grant(move |e: &ResponderEvent| {
                let extent = this_grant.track_extent_untracked();
                if extent <= 0.0 {
                    return;
                }
                let along = match orientation {
                    SliderOrientation::Horizontal => f64::from(e.location.x.0),
                    SliderOrientation::Vertical => extent - f64::from(e.location.y.0),
                };
                let _ = this_grant.begin_drag_at(along, e.modifiers.shift);
            })
            .on_responder_move(move |e: &ResponderEvent| {
                let delta_along = match orientation {
                    SliderOrientation::Horizontal => f64::from(e.gesture.delta.x.0),
                    SliderOrientation::Vertical => -f64::from(e.gesture.delta.y.0),
                };
                let _ = this_move.update_drag_by(delta_along, e.modifiers.shift);
            })
            .on_responder_release(move |_: &ResponderEvent| {
                let _ = this_release.commit_drag();
            })
            .on_responder_terminate(move |_: &ResponderEvent| {
                let _ = this_terminate.cancel_drag();
            });

        if with_test_id {
            bound.test_id(&test_id)
        } else {
            bound
        }
    }

    /// Binds an interactive slider track surface with automatic layout measurement
    /// (`on_layout` -> [`Self::track_bounds`]), pointer click + drag responder (`claim_touches`,
    /// `keep_touches`, `on_responder_{grant,move,release,terminate}` with `on_preview` /
    /// `on_commit` split and `Shift` fine precision), WAI-ARIA keyboard stepping
    /// (`Arrow*`, `Shift+Arrow*`, `Home`, `End`, `PageUp`, `PageDown`), and `Escape` cancel
    /// rollback.
    ///
    /// Decorative children rendered inside the track (rails, fills, tick marks) should use
    /// `.pointer_events(PointerEvents::None)` so `ResponderEvent::location` remains in the
    /// track's coordinate space. Interactive thumbs should be bound via [`Self::bind_thumb`],
    /// which claims touches directly and drags smoothly from the current value without jumping.
    pub fn bind_track<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        self.bind_track_inner(view, false)
    }

    /// Like [`Self::bind_track`], also attaching the control's effective `test_id`.
    pub fn bind_track_with_test_id<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        self.bind_track_inner(view, true)
    }

    fn bind_thumb_inner<V>(&self, view: V, with_test_id: bool) -> V
    where
        V: Accessible + Interactive,
    {
        let label: SharedString = self.core.label.clone().into();
        let disabled_fn = self.core.disabled_fn.clone();
        let disabled_for_focus = disabled_fn.clone();
        let disabled_for_claim = disabled_fn.clone();
        let test_id = effective_test_id_for(&self.core.test_id_slot, &self.core.id);
        let guard = Arc::new(TestIdBindingGuard::acquire(
            &self.core.test_id_slot,
            &test_id,
        ));
        let thumb_ref = self.thumb_ref();
        self.thumb_mount_count.fetch_add(1, Ordering::AcqRel);
        let _ = self.thumb_mounted.try_set(true);
        if !self.track_bound.load(Ordering::Acquire)
            && let Some(store) = use_agent_presence_store()
            && !self.core.id.is_empty()
        {
            store.bind_element(self.core.id.clone(), thumb_ref);
        }
        {
            let thumb_count = Arc::clone(&self.thumb_mount_count);
            let thumb_mounted = self.thumb_mounted;
            let thumb_focused = Arc::clone(&self.thumb_focused);
            let track_bound = Arc::clone(&self.track_bound);
            let track_ref_slot = Arc::clone(&self.track_ref);
            let id = self.core.id.clone();
            let store = use_agent_presence_store();
            nsh_core::prelude::cleanup(move || {
                thumb_focused.store(false, Ordering::Release);
                if thumb_count.fetch_sub(1, Ordering::AcqRel) == 1 {
                    let _ = thumb_mounted.try_set(false);
                    if let Some(store) = store
                        && !id.is_empty()
                    {
                        if track_bound.load(Ordering::Acquire)
                            && let Some(tr) =
                                *track_ref_slot.lock().unwrap_or_else(|e| e.into_inner())
                        {
                            store.bind_element(id, tr);
                        } else {
                            store.unbind_element(&id);
                        }
                    }
                }
            });
        }

        let orientation = self.orientation;
        let this_claim = self.clone();
        let this_grant = self.clone();
        let this_move = self.clone();
        let this_release = self.clone();
        let this_terminate = self.clone();
        let this_key = self.clone();
        let this_capture = self.clone();
        let focus_flag = Arc::clone(&self.thumb_focused);
        let blur_flag = Arc::clone(&self.thumb_focused);

        let bound = view
            .role(AccessibilityRole::Adjustable)
            .label(label)
            .accessibility_orientation(Some(orientation.as_axis()))
            .element_ref(&thumb_ref)
            .focusable(move || !disabled_for_focus.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || {
                guard.mark_mounted();
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
            .on_focus(move || {
                focus_flag.store(true, Ordering::Release);
            })
            .on_blur(move || {
                blur_flag.store(false, Ordering::Release);
            })
            .capture_keys(move || slider_key_capture(this_capture.is_dragging()))
            .on_key_down(move |event: &KeyEvent| {
                let _ = this_key.handle_key_event(event);
            })
            .claim_touches(TouchClaim::on_start().ask(move |request: &ClaimRequest| {
                if !disabled_for_claim.as_ref().is_some_and(|f| f())
                    && this_claim.track_extent_untracked() > 0.0
                {
                    request.claim();
                }
            }))
            .keep_touches(true)
            .on_responder_grant(move |e: &ResponderEvent| {
                let _ = this_grant.begin_drag_from_current(e.modifiers.shift);
            })
            .on_responder_move(move |e: &ResponderEvent| {
                let delta_along = match orientation {
                    SliderOrientation::Horizontal => f64::from(e.gesture.delta.x.0),
                    SliderOrientation::Vertical => -f64::from(e.gesture.delta.y.0),
                };
                let _ = this_move.update_drag_by(delta_along, e.modifiers.shift);
            })
            .on_responder_release(move |_: &ResponderEvent| {
                let _ = this_release.commit_drag();
            })
            .on_responder_terminate(move |_: &ResponderEvent| {
                let _ = this_terminate.cancel_drag();
            });

        if with_test_id {
            bound.test_id(&test_id)
        } else {
            bound
        }
    }

    /// Binds an interactive slider thumb with `Adjustable` role, keyboard stepping, and
    /// touch-responder drag anchored at the current value (so clicking/dragging the thumb
    /// never jumps under the pointer). When nested inside [`Self::bind_track`], the thumb
    /// serves as the single keyboard Tab stop.
    pub fn bind_thumb<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        self.bind_thumb_inner(view, false)
    }

    /// Like [`Self::bind_thumb`], also attaching the control's effective `test_id`.
    pub fn bind_thumb_with_test_id<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        self.bind_thumb_inner(view, true)
    }
}

/// Registers a [`SliderParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_slider_parts(config: RangePartsConfig) -> SliderParts {
    let orientation = config.orientation;
    let large_step = config.large_step;
    let fine_step_multiplier = config
        .fine_step_multiplier
        .filter(|m| m.is_finite() && *m > 0.0)
        .unwrap_or(DEFAULT_FINE_STEP_MULTIPLIER);
    let core = RangePartsCore::build("slider", config);
    let parts = SliderParts {
        core,
        orientation,
        large_step,
        fine_step_multiplier,
        drag: Arc::new(Mutex::new(SliderDragState::default())),
        dragging: nsh_core::element::signal(false),
        drag_revision: nsh_core::element::signal(0),
        track_bounds: nsh_core::element::signal(None),
        track_extent_override: Arc::new(Mutex::new(None)),
        extent_revision: nsh_core::element::signal(0),
        track_ref: Arc::new(Mutex::new(None)),
        thumb_ref: Arc::new(Mutex::new(None)),
        track_bound: Arc::new(AtomicBool::new(false)),
        thumb_mount_count: Arc::new(AtomicUsize::new(0)),
        thumb_mounted: nsh_core::element::signal(false),
        thumb_focused: Arc::new(AtomicBool::new(false)),
    };
    parts.install_drag_escape_effect();
    register_part_handle(parts.id(), parts.clone());
    parts
}
