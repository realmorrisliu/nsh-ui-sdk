mod number_field;
mod slider;

pub use number_field::{NumberFieldParts, use_number_field_parts};
pub use slider::{SliderDragCommit, SliderParts, use_slider_parts};

use nsh_core::KeyCapture;
use nsh_core::element::ResponderEvent;
use nsh_core::keymap::{Key, Keystroke, Modifiers};
use nsh_ui_behaviors::ScrubConfig;

use super::*;

pub(super) type NumberGetter = Arc<dyn Fn() -> f64 + Send + Sync>;
pub(super) type NumberSetter = Arc<dyn Fn(f64) -> Result<(), String> + Send + Sync>;
pub(super) type NumberCommitChange = Arc<dyn Fn(f64, f64) -> Result<(), String> + Send + Sync>;
pub(super) type NumberCancelHook = Arc<dyn Fn(f64) + Send + Sync>;
pub(super) type BoundsProvider = Arc<dyn Fn() -> (f64, f64, f64) + Send + Sync>;

pub(super) const DEFAULT_FINE_STEP_MULTIPLIER: f64 = 0.1;
pub(super) const DEFAULT_PAGE_FRACTION: f64 = 0.1;
pub(super) const FREE_STEP_FRACTION: f64 = 0.01;

/// Track and drag orientation for [`SliderParts`] and [`NumberFieldParts`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SliderOrientation {
    /// Horizontal track (`min` on the left, `max` on the right; rightwards scrub increases).
    #[default]
    Horizontal,
    /// Vertical track (`min` at the bottom, `max` at the top; upwards scrub increases).
    Vertical,
}

impl SliderOrientation {
    /// Converts this orientation into [`nsh_core::geometry::Axis`].
    pub const fn as_axis(self) -> Axis {
        match self {
            Self::Horizontal => Axis::Horizontal,
            Self::Vertical => Axis::Vertical,
        }
    }
}

impl From<Axis> for SliderOrientation {
    fn from(axis: Axis) -> Self {
        match axis {
            Axis::Horizontal => Self::Horizontal,
            Axis::Vertical => Self::Vertical,
        }
    }
}

impl From<SliderOrientation> for Axis {
    fn from(orientation: SliderOrientation) -> Self {
        orientation.as_axis()
    }
}

/// Clamps `value` to `[min, max]` and snaps to `step` from `min`.
///
/// `NaN` falls back to `min`; `+INFINITY` clamps to `max` and `-INFINITY` clamps to `min`.
/// Trims binary floating-point noise (e.g. `0.30000000000000004` -> `0.3`) without
/// overflowing large finite magnitudes.
pub fn clamp_and_snap(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let (lo, hi) = normalized_bounds(min, max);
    if value.is_nan() {
        return lo;
    }
    let clamped = value.clamp(lo, hi);
    if !step.is_finite() || step <= 0.0 {
        return normalize_zero(clamped);
    }
    let steps = ((clamped - lo) / step).round();
    let snapped = lo + steps * step;
    if !snapped.is_finite() {
        return normalize_zero(clamped);
    }
    let scaled = snapped * 1e10;
    let trimmed = if scaled.is_finite() {
        scaled.round() / 1e10
    } else {
        snapped
    };
    normalize_zero(trimmed.clamp(lo, hi))
}

pub(super) fn normalized_bounds(min: f64, max: f64) -> (f64, f64) {
    let min = if min.is_finite() { min } else { 0.0 };
    let max = if max.is_finite() { max } else { min };
    if min <= max { (min, max) } else { (max, min) }
}

pub(super) fn effective_step(min: f64, max: f64, step: f64) -> f64 {
    if step.is_finite() && step > 0.0 {
        return step;
    }
    let (lo, hi) = normalized_bounds(min, max);
    let span = hi - lo;
    if span.is_finite() && span > 0.0 {
        span * FREE_STEP_FRACTION
    } else {
        1.0
    }
}

fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

pub(super) fn slider_key_capture(include_escape: bool) -> KeyCapture {
    let plain = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let mut keys = Vec::with_capacity(if include_escape { 13 } else { 12 });
    for key in [Key::Left, Key::Right, Key::Up, Key::Down] {
        keys.push(Keystroke {
            modifiers: plain,
            key,
        });
        keys.push(Keystroke {
            modifiers: shift,
            key,
        });
    }
    for key in [Key::Home, Key::End, Key::PageUp, Key::PageDown] {
        keys.push(Keystroke {
            modifiers: plain,
            key,
        });
    }
    if include_escape {
        keys.push(Keystroke {
            modifiers: plain,
            key: Key::Escape,
        });
    }
    KeyCapture::keys(keys)
}

pub(super) fn escape_key_capture(active: bool) -> KeyCapture {
    if active {
        KeyCapture::keys([Keystroke {
            modifiers: Modifiers::default(),
            key: Key::Escape,
        }])
    } else {
        KeyCapture::None
    }
}

pub(super) fn scrub_axis_coord(orientation: SliderOrientation, event: &ResponderEvent) -> f64 {
    match orientation {
        SliderOrientation::Horizontal => f64::from(event.page.x.0),
        SliderOrientation::Vertical => -f64::from(event.page.y.0),
    }
}

/// Shared configuration for [`use_slider_parts`] and [`use_number_field_parts`].
#[derive(Clone)]
pub struct RangePartsConfig {
    pub id: String,
    pub label: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    bounds_fn: Option<BoundsProvider>,
    pub(super) orientation: SliderOrientation,
    pub(super) large_step: Option<f64>,
    pub(super) fine_step_multiplier: Option<f64>,
    pub(super) scrub_config: Option<ScrubConfig>,
    pub(super) scrub_sensitivity: Option<f64>,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    backing_signal: Option<Signal<f64>>,
    get: NumberGetter,
    on_set: NumberSetter,
    on_preview: Option<NumberSetter>,
    on_commit: Option<NumberSetter>,
    on_commit_change: Option<NumberCommitChange>,
    on_cancel: Option<NumberCancelHook>,
    disabled_fn: Option<BoolPredicate>,
    pending_fn: Option<BoolPredicate>,
    error_fn: Option<StringOptGetter>,
}

impl RangePartsConfig {
    pub fn new<G, S>(id: impl Into<String>, label: impl Into<String>, get: G, on_set: S) -> Self
    where
        G: Fn() -> f64 + Send + Sync + 'static,
        S: Fn(f64) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            min: 0.0,
            max: 100.0,
            step: 1.0,
            bounds_fn: None,
            orientation: SliderOrientation::Horizontal,
            large_step: None,
            fine_step_multiplier: None,
            scrub_config: None,
            scrub_sensitivity: None,
            section: None,
            reveal_by: None,
            backing_signal: None,
            get: Arc::new(get),
            on_set: Arc::new(on_set),
            on_preview: None,
            on_commit: None,
            on_commit_change: None,
            on_cancel: None,
            disabled_fn: None,
            pending_fn: None,
            error_fn: None,
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<f64>,
    ) -> Self {
        let mut cfg = Self::new(
            id,
            label,
            move || untracked(|| signal.try_get()).unwrap_or(0.0),
            move |next| {
                if signal.try_set(next) {
                    Ok(())
                } else {
                    Err("range signal disposed".to_string())
                }
            },
        );
        cfg.backing_signal = Some(signal);
        cfg
    }

    pub fn bounds(mut self, min: f64, max: f64, step: f64) -> Self {
        self.min = min;
        self.max = max;
        self.step = step;
        self
    }

    /// Registers a reactive/dynamic `(min, max, step)` bounds provider so host apps can
    /// update parameter ranges live without remounting the control or losing keyboard focus.
    pub fn bounds_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> (f64, f64, f64) + Send + Sync + 'static,
    {
        self.bounds_fn = Some(Arc::new(f));
        self
    }

    /// Sets the track/scrub orientation (`Horizontal` by default).
    pub fn orientation(mut self, orientation: SliderOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// Sets an explicit value delta for `PageUp` / `PageDown` stepping
    /// (defaults to 10% of the `[min, max]` span, at least one step).
    pub fn large_step(mut self, delta: f64) -> Self {
        self.large_step = Some(delta);
        self
    }

    /// Sets the precision multiplier applied while `Shift` is held during
    /// slider keyboard stepping or track dragging (defaults to `0.1`).
    pub fn fine_step_multiplier(mut self, multiplier: f64) -> Self {
        self.fine_step_multiplier = Some(multiplier);
        self
    }

    /// Registers a live-preview callback invoked during interactive pointer track drags
    /// and scrub gestures (60fps feedback) and on rollback (`Escape`, responder terminate,
    /// or failed commit, receiving the restored pre-gesture value), without invoking commit
    /// callbacks.
    ///
    /// Accepts closures returning `()` or `Result<(), String>`. Returning `Err(_)` keeps
    /// the last accepted preview value so release will not commit a refused draft.
    pub fn on_preview<F, R>(mut self, f: F) -> Self
    where
        F: Fn(f64) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        self.on_preview = Some(Arc::new(move |next| f(next).into_set_result()));
        self
    }

    /// Registers an optional atomic commit callback invoked once on pointer drag release
    /// (when the value changed), scrub commit, keyboard stepping, imperative `set_value` /
    /// `increment` / `decrement`, or `nsh-agent/0.3` actions (`setValue` / `increment` /
    /// `decrement`), right after the primary setter succeeds.
    ///
    /// For [`Self::from_signal`], returning `Err(_)` automatically restores the backing
    /// signal to its pre-commit value. Never invoked during intermediate drag frames or
    /// when a gesture is canceled.
    pub fn on_commit<F, R>(mut self, f: F) -> Self
    where
        F: Fn(f64) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        self.on_commit = Some(Arc::new(move |next| f(next).into_set_result()));
        self
    }

    /// Registers an optional atomic commit callback receiving `(previous, next)` where
    /// `previous` is the pre-gesture origin value (for drags/scrubs) or pre-edit value
    /// (for keyboard/imperative/agent commits), eliminating shadow origin tracking for
    /// single-step undo history commits.
    ///
    /// Runs right after `on_set` and `on_commit` succeed; for [`Self::from_signal`],
    /// returning `Err(_)` automatically restores the backing signal to `previous`.
    pub fn on_commit_change<F, R>(mut self, f: F) -> Self
    where
        F: Fn(f64, f64) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        self.on_commit_change = Some(Arc::new(move |prev, next| f(prev, next).into_set_result()));
        self
    }

    /// Registers an optional cancel callback invoked with the restored pre-gesture value
    /// when an active pointer drag or scrub is canceled via `Escape` or responder terminate
    /// (after any `on_preview(origin)` rollback).
    pub fn on_cancel<F>(mut self, f: F) -> Self
    where
        F: Fn(f64) + Send + Sync + 'static,
    {
        self.on_cancel = Some(Arc::new(f));
        self
    }

    /// Configures drag-to-scrub behavior for [`NumberFieldParts::bind_scrub_area`]
    /// and [`NumberFieldParts::bind_scrub_responder`]. Any unset (`None`) `min`/`max`/`step`
    /// fields inherit from this config's bounds.
    pub fn scrub_config(mut self, scrub_config: ScrubConfig) -> Self {
        self.scrub_config = Some(scrub_config);
        self
    }

    /// Sets pointer drag-to-scrub sensitivity (value units per pointer point).
    pub fn scrub_sensitivity(mut self, sensitivity: f64) -> Self {
        self.scrub_sensitivity = Some(sensitivity);
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn pending_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.pending_fn = Some(Arc::new(f));
        self
    }

    pub fn error_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.error_fn = Some(Arc::new(f));
        self
    }
}

#[derive(Clone)]
pub(super) struct RangePartsCore {
    pub(super) id: String,
    pub(super) label: String,
    bounds_override: Arc<Mutex<(f64, f64, f64)>>,
    bounds_fn: Option<BoundsProvider>,
    bounds_revision: Signal<u64>,
    backing_signal: Option<Signal<f64>>,
    get: NumberGetter,
    on_set: NumberSetter,
    on_preview: Option<NumberSetter>,
    on_commit: Option<NumberSetter>,
    on_commit_change: Option<NumberCommitChange>,
    on_cancel: Option<NumberCancelHook>,
    pub(super) disabled_fn: Option<BoolPredicate>,
    pub(super) handle: Option<AgentControlHandle>,
    pub(super) test_id_slot: TestIdBindingSlot,
}

impl RangePartsCore {
    pub(super) fn build(component: &str, config: RangePartsConfig) -> Self {
        let bounds_override = Arc::new(Mutex::new((config.min, config.max, config.step)));
        let bounds_fn = config.bounds_fn.clone();
        let bounds_revision = nsh_core::element::signal(0u64);
        let backing_signal = config.backing_signal;
        let get = Arc::clone(&config.get);
        let on_set = Arc::clone(&config.on_set);
        let on_preview = config.on_preview.clone();
        let on_commit = config.on_commit.clone();
        let on_commit_change = config.on_commit_change.clone();
        let on_cancel = config.on_cancel.clone();
        let disabled_fn = config.disabled_fn.clone();
        let pending_fn = config.pending_fn.clone();
        let error_fn = config.error_fn.clone();
        let test_id_slot = new_test_id_slot();

        let read_bounds = {
            let bounds_override = Arc::clone(&bounds_override);
            let bounds_fn = bounds_fn.clone();
            Arc::new(move || -> (f64, f64, f64) {
                if let Some(ref f) = bounds_fn {
                    f()
                } else {
                    *bounds_override.lock().unwrap_or_else(|e| e.into_inner())
                }
            })
        };

        let state_get = Arc::clone(&get);
        let state_bounds = Arc::clone(&read_bounds);
        let state_disabled = disabled_fn.clone();
        let state_pending = pending_fn.clone();
        let state_error = error_fn.clone();

        let set_get = Arc::clone(&get);
        let set_bounds = Arc::clone(&read_bounds);
        let set_on_set = Arc::clone(&on_set);
        let set_on_commit = on_commit.clone();
        let set_on_commit_change = on_commit_change.clone();
        let set_disabled = disabled_fn.clone();

        let inc_get = Arc::clone(&get);
        let inc_bounds = Arc::clone(&read_bounds);
        let inc_set = Arc::clone(&on_set);
        let inc_commit = on_commit.clone();
        let inc_commit_change = on_commit_change.clone();
        let inc_disabled = disabled_fn.clone();

        let dec_get = Arc::clone(&get);
        let dec_bounds = Arc::clone(&read_bounds);
        let dec_set = Arc::clone(&on_set);
        let dec_commit = on_commit.clone();
        let dec_commit_change = on_commit_change.clone();
        let dec_disabled = disabled_fn.clone();

        let desc = ComponentDescriptor::new(component)
            .id(config.id.clone())
            .label(config.label.clone())
            .auto_observe(true)
            .test_id_fn(test_id_provider(&test_id_slot))
            .state_fn(move || {
                let (min, max, step) = (state_bounds)();
                let mut map = BTreeMap::new();
                map.insert("value".to_string(), serde_json::json!((state_get)()));
                map.insert("min".to_string(), serde_json::json!(min));
                map.insert("max".to_string(), serde_json::json!(max));
                map.insert("step".to_string(), serde_json::json!(step));
                if let Some(df) = &state_disabled {
                    map.insert("disabled".to_string(), Value::Bool(df()));
                }
                if let Some(pf) = &state_pending {
                    map.insert("pending".to_string(), Value::Bool(pf()));
                }
                if let Some(ef) = &state_error
                    && let Some(err) = ef().filter(|s| !s.is_empty())
                {
                    map.insert("error".to_string(), Value::String(err));
                }
                map
            })
            .action_with_context("setValue", move |ctx, args| {
                if set_disabled.as_ref().is_some_and(|f| f()) {
                    return ActionOutcome::Error("disabled".to_string());
                }
                let Some(raw) = args.first().and_then(|v| v.as_f64()) else {
                    return ActionOutcome::Error("invalid-args: expected number".to_string());
                };
                let (min, max, step) = (set_bounds)();
                let prev = (set_get)();
                let next = clamp_and_snap(raw, min, max, step);
                let res = run_commit(
                    backing_signal,
                    &set_on_set,
                    &set_on_commit,
                    &set_on_commit_change,
                    prev,
                    next,
                );
                if res.is_ok() && (next - prev).abs() <= f64::EPSILON {
                    ctx.emit_commit();
                }
                outcome_from_result(res)
            })
            .action_with_context("increment", move |ctx, args| {
                if inc_disabled.as_ref().is_some_and(|f| f()) {
                    return ActionOutcome::Error("disabled".to_string());
                }
                let steps = match parse_step_count(args) {
                    Ok(s) => s,
                    Err(msg) => return ActionOutcome::Error(msg),
                };
                let (min, max, step) = (inc_bounds)();
                let prev = (inc_get)();
                let delta = steps * effective_step(min, max, step);
                let next = clamp_and_snap(prev + delta, min, max, step);
                let res = run_commit(
                    backing_signal,
                    &inc_set,
                    &inc_commit,
                    &inc_commit_change,
                    prev,
                    next,
                );
                if res.is_ok() && (next - prev).abs() <= f64::EPSILON {
                    ctx.emit_commit();
                }
                outcome_from_result(res)
            })
            .action_with_context("decrement", move |ctx, args| {
                if dec_disabled.as_ref().is_some_and(|f| f()) {
                    return ActionOutcome::Error("disabled".to_string());
                }
                let steps = match parse_step_count(args) {
                    Ok(s) => s,
                    Err(msg) => return ActionOutcome::Error(msg),
                };
                let (min, max, step) = (dec_bounds)();
                let prev = (dec_get)();
                let delta = steps * effective_step(min, max, step);
                let next = clamp_and_snap(prev - delta, min, max, step);
                let res = run_commit(
                    backing_signal,
                    &dec_set,
                    &dec_commit,
                    &dec_commit_change,
                    prev,
                    next,
                );
                if res.is_ok() && (next - prev).abs() <= f64::EPSILON {
                    ctx.emit_commit();
                }
                outcome_from_result(res)
            });

        let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
        let handle = with_agent_scope(scope, || register_control(desc));
        attach_status_observers(&handle, pending_fn, error_fn);

        Self {
            id: config.id,
            label: config.label,
            bounds_override,
            bounds_fn,
            bounds_revision,
            backing_signal,
            get,
            on_set,
            on_preview,
            on_commit,
            on_commit_change,
            on_cancel,
            disabled_fn,
            handle,
            test_id_slot,
        }
    }

    pub(super) fn bounds(&self) -> (f64, f64, f64) {
        let _ = self.bounds_revision.try_get();
        if let Some(ref f) = self.bounds_fn {
            f()
        } else {
            *self
                .bounds_override
                .lock()
                .unwrap_or_else(|e| e.into_inner())
        }
    }

    pub(super) fn bounds_untracked(&self) -> (f64, f64, f64) {
        untracked(|| self.bounds())
    }

    pub(super) fn set_bounds(&self, min: f64, max: f64, step: f64) {
        *self
            .bounds_override
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = (min, max, step);
        let next = untracked(|| self.bounds_revision.try_get())
            .unwrap_or(0)
            .wrapping_add(1);
        let _ = self.bounds_revision.try_set(next);
    }

    pub(super) fn is_disabled(&self) -> bool {
        self.disabled_fn.as_ref().is_some_and(|f| f())
    }

    pub(super) fn has_preview(&self) -> bool {
        self.on_preview.is_some()
    }

    pub(super) fn value(&self) -> f64 {
        (self.get)()
    }

    pub(super) fn invoke_preview(&self, value: f64) -> Result<(), String> {
        if let Some(ref preview) = self.on_preview {
            with_agent_source(AgentChangeSource::Pointer, || preview(value))
        } else {
            Ok(())
        }
    }

    pub(super) fn invoke_cancel(&self, origin: f64) {
        if let Some(ref on_cancel) = self.on_cancel {
            with_agent_source(AgentChangeSource::Pointer, || on_cancel(origin));
        }
    }

    pub(super) fn commit_value(&self, prev: f64, next: f64) -> Result<(), String> {
        if self.is_disabled() {
            return Err("disabled".to_string());
        }
        with_agent_source(AgentChangeSource::Pointer, || {
            run_commit(
                self.backing_signal,
                &self.on_set,
                &self.on_commit,
                &self.on_commit_change,
                prev,
                next,
            )
        })?;
        emit_user_diff(
            &self.handle,
            "value",
            serde_json::json!(prev),
            serde_json::json!(next),
        );
        Ok(())
    }

    pub(super) fn set_value(&self, next: f64) -> Result<(), String> {
        if self.is_disabled() {
            return Err("disabled".to_string());
        }
        let (min, max, step) = self.bounds_untracked();
        let prev = (self.get)();
        let clamped = clamp_and_snap(next, min, max, step);
        self.commit_value(prev, clamped)
    }

    pub(super) fn increment(&self, steps: f64) -> Result<(), String> {
        if !steps.is_finite() {
            return Err("invalid-args: steps must be finite".to_string());
        }
        let (min, max, step) = self.bounds_untracked();
        let delta = steps.abs() * effective_step(min, max, step);
        self.set_value(self.value() + delta)
    }

    pub(super) fn decrement(&self, steps: f64) -> Result<(), String> {
        if !steps.is_finite() {
            return Err("invalid-args: steps must be finite".to_string());
        }
        let (min, max, step) = self.bounds_untracked();
        let delta = steps.abs() * effective_step(min, max, step);
        self.set_value(self.value() - delta)
    }
}

fn parse_step_count(args: &[Value]) -> Result<f64, String> {
    let Some(arg) = args.first() else {
        return Ok(1.0);
    };
    let Some(n) = arg.as_f64() else {
        return Err("invalid-args: expected finite number".to_string());
    };
    if !n.is_finite() {
        return Err("invalid-args: expected finite number".to_string());
    }
    Ok(n.abs())
}

fn run_commit(
    backing_signal: Option<Signal<f64>>,
    on_set: &NumberSetter,
    on_commit: &Option<NumberSetter>,
    on_commit_change: &Option<NumberCommitChange>,
    prev: f64,
    next: f64,
) -> Result<(), String> {
    on_set(next)?;
    if let Some(cb) = on_commit
        && let Err(err) = cb(next)
    {
        if let Some(sig) = backing_signal {
            let _ = sig.try_set(prev);
        }
        return Err(err);
    }
    if let Some(cb) = on_commit_change
        && let Err(err) = cb(prev, next)
    {
        if let Some(sig) = backing_signal {
            let _ = sig.try_set(prev);
        }
        return Err(err);
    }
    Ok(())
}
