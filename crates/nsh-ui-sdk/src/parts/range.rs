use nsh_ui_behaviors::{ScrubCommit, ScrubConfig, ScrubController, ScrubState};

use super::*;

pub(super) type NumberGetter = Arc<dyn Fn() -> f64 + Send + Sync>;
pub(super) type NumberSetter = Arc<dyn Fn(f64) -> Result<(), String> + Send + Sync>;

/// Clamps `value` to `[min, max]` and snaps to `step` from `min`.
pub fn clamp_and_snap(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
    if !value.is_finite() {
        return lo;
    }
    let clamped = value.clamp(lo, hi);
    if !step.is_finite() || step <= 0.0 {
        return clamped;
    }
    let steps = ((clamped - lo) / step).round();
    let snapped = lo + steps * step;
    // Trim binary floating-point noise (e.g. 0.30000000000000004) without changing integers.
    let rounded = (snapped * 1e10).round() / 1e10;
    rounded.clamp(lo, hi)
}

/// Shared configuration for [`use_slider_parts`] and [`use_number_field_parts`].
#[derive(Clone)]
pub struct RangePartsConfig {
    pub id: String,
    pub label: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    scrub_config: Option<ScrubConfig>,
    scrub_sensitivity: Option<f64>,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get: NumberGetter,
    on_set: NumberSetter,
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
            scrub_config: None,
            scrub_sensitivity: None,
            section: None,
            reveal_by: None,
            get: Arc::new(get),
            on_set: Arc::new(on_set),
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
        Self::new(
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
        )
    }

    pub fn bounds(mut self, min: f64, max: f64, step: f64) -> Self {
        self.min = min;
        self.max = max;
        self.step = step;
        self
    }

    /// Configures drag-to-scrub behavior for [`NumberFieldParts::bind_scrub_area`].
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
struct RangePartsCore {
    id: String,
    label: String,
    min: f64,
    max: f64,
    step: f64,
    get: NumberGetter,
    on_set: NumberSetter,
    disabled_fn: Option<BoolPredicate>,
    handle: Option<AgentControlHandle>,
    test_id_slot: TestIdBindingSlot,
}

impl RangePartsCore {
    fn build(component: &str, config: RangePartsConfig) -> Self {
        let min = config.min;
        let max = config.max;
        let step = config.step;
        let get = Arc::clone(&config.get);
        let on_set = Arc::clone(&config.on_set);
        let disabled_fn = config.disabled_fn.clone();
        let pending_fn = config.pending_fn.clone();
        let error_fn = config.error_fn.clone();
        let test_id_slot = new_test_id_slot();

        let state_get = Arc::clone(&get);
        let state_disabled = disabled_fn.clone();
        let state_pending = pending_fn.clone();
        let state_error = error_fn.clone();

        let set_on_set = Arc::clone(&on_set);
        let set_disabled = disabled_fn.clone();

        let inc_get = Arc::clone(&get);
        let inc_set = Arc::clone(&on_set);
        let inc_disabled = disabled_fn.clone();

        let dec_get = Arc::clone(&get);
        let dec_set = Arc::clone(&on_set);
        let dec_disabled = disabled_fn.clone();

        let desc = ComponentDescriptor::new(component)
            .id(config.id.clone())
            .label(config.label.clone())
            .test_id_fn(test_id_provider(&test_id_slot))
            .state_fn(move || {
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
            .action("setValue", move |args| {
                if set_disabled.as_ref().is_some_and(|f| f()) {
                    return ActionOutcome::Error("disabled".to_string());
                }
                let Some(raw) = args.first().and_then(|v| v.as_f64()) else {
                    return ActionOutcome::Error("invalid-args: expected number".to_string());
                };
                let next = clamp_and_snap(raw, min, max, step);
                outcome_from_result((set_on_set)(next))
            })
            .action("increment", move |args| {
                if inc_disabled.as_ref().is_some_and(|f| f()) {
                    return ActionOutcome::Error("disabled".to_string());
                }
                let steps = args.first().and_then(|v| v.as_f64()).unwrap_or(1.0).abs();
                let next = clamp_and_snap((inc_get)() + steps * step, min, max, step);
                outcome_from_result((inc_set)(next))
            })
            .action("decrement", move |args| {
                if dec_disabled.as_ref().is_some_and(|f| f()) {
                    return ActionOutcome::Error("disabled".to_string());
                }
                let steps = args.first().and_then(|v| v.as_f64()).unwrap_or(1.0).abs();
                let next = clamp_and_snap((dec_get)() - steps * step, min, max, step);
                outcome_from_result((dec_set)(next))
            });

        let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
        let handle = with_agent_scope(scope, || register_control(desc));
        attach_status_observers(&handle, pending_fn, error_fn);

        Self {
            id: config.id,
            label: config.label,
            min,
            max,
            step,
            get,
            on_set,
            disabled_fn,
            handle,
            test_id_slot,
        }
    }

    fn value(&self) -> f64 {
        (self.get)()
    }

    fn set_value(&self, next: f64) -> Result<(), String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let prev = (self.get)();
        let clamped = clamp_and_snap(next, self.min, self.max, self.step);
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set)(clamped))?;
        emit_user_diff(
            &self.handle,
            "value",
            serde_json::json!(prev),
            serde_json::json!(clamped),
        );
        Ok(())
    }

    fn increment(&self, steps: f64) -> Result<(), String> {
        self.set_value(self.value() + steps.abs() * self.step)
    }

    fn decrement(&self, steps: f64) -> Result<(), String> {
        self.set_value(self.value() - steps.abs() * self.step)
    }
}

/// Composable headless parts controller for a numeric slider (`use_slider_parts`).
#[derive(Clone)]
pub struct SliderParts(RangePartsCore);

impl SliderParts {
    pub fn id(&self) -> &str {
        &self.0.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.0.handle.as_ref()
    }

    pub fn value(&self) -> f64 {
        self.0.value()
    }

    pub fn min(&self) -> f64 {
        self.0.min
    }

    pub fn max(&self) -> f64 {
        self.0.max
    }

    pub fn step(&self) -> f64 {
        self.0.step
    }

    pub fn set_value(&self, next: f64) -> Result<(), String> {
        self.0.set_value(next)
    }

    pub fn increment(&self, steps: f64) -> Result<(), String> {
        self.0.increment(steps)
    }

    pub fn decrement(&self, steps: f64) -> Result<(), String> {
        self.0.decrement(steps)
    }

    pub fn with_test_id(&self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.0.test_id_slot, &test_id.into());
        self.clone()
    }

    pub fn bind_thumb<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let label: SharedString = self.0.label.clone().into();
        let disabled_fn = self.0.disabled_fn.clone();
        let test_id = effective_test_id_for(&self.0.test_id_slot, &self.0.id);
        let guard = Arc::new(TestIdBindingGuard::acquire(&self.0.test_id_slot, &test_id));
        let disabled_for_focus = disabled_fn.clone();
        view.role(AccessibilityRole::Adjustable)
            .label(label)
            .focusable(move || !disabled_for_focus.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || {
                guard.mark_mounted();
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
    }
}

/// Registers a [`SliderParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_slider_parts(config: RangePartsConfig) -> SliderParts {
    let parts = SliderParts(RangePartsCore::build("slider", config));
    register_part_handle(parts.id(), parts.clone());
    parts
}

/// Composable headless parts controller for a numeric stepper/input (`use_number_field_parts`).
#[derive(Clone)]
pub struct NumberFieldParts {
    core: RangePartsCore,
    scrub: Arc<Mutex<ScrubController>>,
    scrub_revision: Signal<u64>,
}

impl NumberFieldParts {
    pub fn id(&self) -> &str {
        &self.core.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.core.handle.as_ref()
    }

    pub fn value(&self) -> f64 {
        self.core.value()
    }

    pub fn min(&self) -> f64 {
        self.core.min
    }

    pub fn max(&self) -> f64 {
        self.core.max
    }

    pub fn step(&self) -> f64 {
        self.core.step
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

    fn bump_scrub(&self) {
        let next = untracked(|| self.scrub_revision.try_get())
            .unwrap_or(0)
            .wrapping_add(1);
        let _ = self.scrub_revision.try_set(next);
    }

    /// Returns the current drag-to-scrub state (reactive read).
    pub fn scrub_state(&self) -> ScrubState {
        let _ = self.scrub_revision.try_get();
        self.scrub.lock().unwrap_or_else(|e| e.into_inner()).state()
    }

    /// Returns `true` while a pointer scrub gesture is active (reactive read).
    pub fn is_scrubbing(&self) -> bool {
        let _ = self.scrub_revision.try_get();
        self.scrub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_scrubbing()
    }

    /// Returns the live draft value during a scrub gesture, or `None` when idle (reactive read).
    pub fn scrub_draft(&self) -> Option<f64> {
        let _ = self.scrub_revision.try_get();
        self.scrub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .draft_value()
    }

    /// Starts a pointer scrub gesture from the current value at `pointer_pos`.
    pub fn begin_scrub(&self, pointer_pos: f64) {
        if self.core.disabled_fn.as_ref().is_some_and(|f| f()) {
            return;
        }
        let origin = self.value();
        self.scrub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin(origin, pointer_pos);
        self.bump_scrub();
    }

    /// Updates an active scrub gesture with the latest `pointer_pos` and Shift `precise` flag.
    pub fn update_scrub(&self, pointer_pos: f64, precise: bool) -> Option<f64> {
        let draft = self
            .scrub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .update(pointer_pos, precise);
        if draft.is_some() {
            self.bump_scrub();
        }
        draft
    }

    /// Commits the active scrub gesture, invoking `set_value` when the value changed.
    pub fn commit_scrub(&self) -> Result<Option<ScrubCommit>, String> {
        let commit = self
            .scrub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .commit();
        if commit.is_some() {
            self.bump_scrub();
        }
        if let Some(c) = commit
            && c.changed
        {
            self.set_value(c.value)?;
        }
        Ok(commit)
    }

    /// Cancels the active scrub gesture and returns the original value.
    pub fn cancel_scrub(&self) -> Option<f64> {
        let origin = self
            .scrub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel();
        if origin.is_some() {
            self.bump_scrub();
        }
        origin
    }

    /// Handles keyboard input during a scrub gesture (`Escape` cancels the active scrub).
    pub fn handle_scrub_key(&self, key: &str) -> bool {
        if matches!(key, "Escape" | "escape") && untracked(|| self.is_scrubbing()) {
            let _ = self.cancel_scrub();
            return true;
        }
        false
    }

    /// Binds a scrubbable label/drag surface with `Adjustable` role, label, disabled state,
    /// and Escape cancel support while scrubbing.
    pub fn bind_scrub_area<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let label: SharedString = self.core.label.clone().into();
        let disabled_fn = self.core.disabled_fn.clone();
        let focus_disabled = disabled_fn.clone();
        let this_esc = self.clone();
        nsh_core::element::effect(move || {
            if !this_esc.is_scrubbing() || nsh_core::element::try_os().is_none() {
                return;
            }
            let cancel_this = this_esc.clone();
            nsh_core::element::on_key_with(
                "escape",
                nsh_core::element::KeyOptions {
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    let _ = cancel_this.cancel_scrub();
                },
            );
        });
        view.accessible(true)
            .role(AccessibilityRole::Adjustable)
            .label(label)
            .focusable(move || !focus_disabled.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || AccessibilityState {
                disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                ..Default::default()
            })
    }

    pub fn bind_input<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let label: SharedString = self.core.label.clone().into();
        let disabled_fn = self.core.disabled_fn.clone();
        let disabled_for_focus = disabled_fn.clone();
        let test_id = effective_test_id_for(&self.core.test_id_slot, &self.core.id);
        let guard = Arc::new(TestIdBindingGuard::acquire(
            &self.core.test_id_slot,
            &test_id,
        ));
        view.role(AccessibilityRole::Spinbutton)
            .label(label)
            .focusable(move || !disabled_for_focus.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || {
                guard.mark_mounted();
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
    }

    pub fn bind_increment<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let this = self.clone();
        let disabled_fn = self.core.disabled_fn.clone();
        view.role(AccessibilityRole::Button)
            .label(SharedString::from("Increment"))
            .focusable(move || !disabled_fn.as_ref().is_some_and(|f| f()))
            .on_press(move || {
                let _ = this.increment(1.0);
            })
    }

    pub fn bind_decrement<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let this = self.clone();
        let disabled_fn = self.core.disabled_fn.clone();
        view.role(AccessibilityRole::Button)
            .label(SharedString::from("Decrement"))
            .focusable(move || !disabled_fn.as_ref().is_some_and(|f| f()))
            .on_press(move || {
                let _ = this.decrement(1.0);
            })
    }
}

/// Registers a [`NumberFieldParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_number_field_parts(config: RangePartsConfig) -> NumberFieldParts {
    let mut scrub_cfg = config.scrub_config.unwrap_or_else(|| {
        ScrubConfig::new()
            .range(config.min, config.max)
            .step(config.step)
    });
    if let Some(sensitivity) = config.scrub_sensitivity {
        scrub_cfg = scrub_cfg.sensitivity(sensitivity);
    }
    let core = RangePartsCore::build("number-field", config);
    let parts = NumberFieldParts {
        core,
        scrub: Arc::new(Mutex::new(ScrubController::new(scrub_cfg))),
        scrub_revision: nsh_core::element::signal(0),
    };
    register_part_handle(parts.id(), parts.clone());
    parts
}
