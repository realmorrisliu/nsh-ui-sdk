use std::time::Duration;

use nsh_core::time::Instant;

use nsh_ui_behaviors::{SplitterBehavior, SplitterConfig, SplitterOrientation};

use super::*;

type ResizeCallback = Arc<dyn Fn(f64) -> Result<(), String> + Send + Sync>;

/// Configuration for [`use_split_pane_parts`].
#[derive(Clone)]
pub struct SplitPanePartsConfig {
    pub id: String,
    pub label: String,
    pub splitter: SplitterConfig,
    pub initial_size: Option<f64>,
    size_signal: Option<Signal<f64>>,
    on_resize: Option<ResizeCallback>,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    disabled_fn: Option<BoolPredicate>,
}

impl SplitPanePartsConfig {
    /// Creates a split pane config with an internal reactive size signal initialized
    /// to `splitter.default_size`.
    pub fn new(id: impl Into<String>, label: impl Into<String>, splitter: SplitterConfig) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            splitter,
            initial_size: None,
            size_signal: None,
            on_resize: None,
            section: None,
            reveal_by: None,
            disabled_fn: None,
        }
    }

    /// Creates a split pane config synchronized with an external `Signal<f64>`.
    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        size: Signal<f64>,
        splitter: SplitterConfig,
    ) -> Self {
        let initial = untracked(|| size.try_get()).unwrap_or(splitter.default_size);
        Self {
            id: id.into(),
            label: label.into(),
            splitter,
            initial_size: Some(initial),
            size_signal: Some(size),
            on_resize: None,
            section: None,
            reveal_by: None,
            disabled_fn: None,
        }
    }

    pub fn initial_size(mut self, size: f64) -> Self {
        self.initial_size = Some(size);
        self
    }

    pub fn on_resize<F, R>(mut self, f: F) -> Self
    where
        F: Fn(f64) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        self.on_resize = Some(Arc::new(move |size| f(size).into_set_result()));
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
}

/// Composable headless split-pane controller wrapping [`nsh_ui_behaviors::SplitterBehavior`].
#[derive(Clone)]
pub struct SplitPaneParts {
    id: String,
    label: String,
    handle: Option<AgentControlHandle>,
    size_signal: Signal<f64>,
    behavior: Arc<Mutex<SplitterBehavior>>,
    on_resize: Option<ResizeCallback>,
    disabled_fn: Option<BoolPredicate>,
    last_divider_press: Arc<Mutex<Option<Instant>>>,
    test_id_bindings: TestIdBindingSlot,
}

impl SplitPaneParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn with_test_id(self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.test_id_bindings, &test_id.into());
        self
    }

    fn effective_test_id(&self) -> String {
        effective_test_id_for(&self.test_id_bindings, &self.id)
    }

    fn sync_from_signal(&self) {
        if let Some(sig_val) = untracked(|| self.size_signal.try_get()) {
            let mut b = self.behavior.lock().unwrap_or_else(|e| e.into_inner());
            if !b.is_dragging() && (b.size() - sig_val).abs() > f64::EPSILON {
                let _ = b.set_size(sig_val);
            }
        }
    }

    /// Returns the current primary pane size (reactive read).
    pub fn size(&self) -> f64 {
        let val = self.size_signal.try_get().unwrap_or_else(|| {
            self.behavior
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .size()
        });
        let mut b = self.behavior.lock().unwrap_or_else(|e| e.into_inner());
        if !b.is_dragging() && (b.size() - val).abs() > f64::EPSILON {
            return b.set_size(val);
        }
        val
    }

    pub fn orientation(&self) -> SplitterOrientation {
        self.behavior
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .orientation()
    }

    pub fn is_dragging(&self) -> bool {
        self.behavior
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_dragging()
    }

    pub fn ratio(&self) -> Option<f64> {
        self.sync_from_signal();
        self.behavior
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ratio()
    }

    fn commit_size(&self, prev: f64, next: f64) -> Result<f64, String> {
        let _ = self.size_signal.try_set(next);
        if let Some(ref cb) = self.on_resize {
            with_agent_source(AgentChangeSource::Pointer, || cb(next))?;
        }
        emit_user_diff(
            &self.handle,
            "size",
            serde_json::json!(prev),
            serde_json::json!(next),
        );
        Ok(next)
    }

    pub fn set_size(&self, size: f64) -> Result<f64, String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        self.sync_from_signal();
        let (prev, next) = {
            let mut b = self.behavior.lock().unwrap_or_else(|e| e.into_inner());
            let prev = b.size();
            let next = b.set_size(size);
            (prev, next)
        };
        self.commit_size(prev, next)
    }

    pub fn set_container_extent(&self, extent: Option<f64>) -> f64 {
        self.sync_from_signal();
        let next = self
            .behavior
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_container_extent(extent);
        let _ = self.size_signal.try_set(next);
        next
    }

    pub fn begin_drag(&self, pointer_pos: f64) {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return;
        }
        self.sync_from_signal();
        self.behavior
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin_drag(pointer_pos);
    }

    pub fn update_drag(&self, pointer_pos: f64) -> f64 {
        let next = self
            .behavior
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .update_drag(pointer_pos);
        let _ = self.size_signal.try_set(next);
        next
    }

    pub fn end_drag(&self) -> Result<f64, String> {
        let next = self
            .behavior
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .end_drag();
        let _ = self.size_signal.try_set(next);
        if let Some(ref cb) = self.on_resize {
            with_agent_source(AgentChangeSource::Pointer, || cb(next))?;
        }
        if let Some(ref h) = self.handle {
            h.emit_commit();
        }
        Ok(next)
    }

    pub fn cancel_drag(&self) -> f64 {
        let restored = self
            .behavior
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel_drag();
        let _ = self.size_signal.try_set(restored);
        restored
    }

    /// Resets the primary pane to `default_size` (e.g. on divider double-click).
    pub fn reset(&self) -> Result<f64, String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let (prev, next) = {
            let mut b = self.behavior.lock().unwrap_or_else(|e| e.into_inner());
            let prev = b.size();
            let next = b.reset();
            (prev, next)
        };
        self.commit_size(prev, next)
    }

    pub fn step_increase(&self, large: bool) -> Result<f64, String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        self.sync_from_signal();
        let (prev, next) = {
            let mut b = self.behavior.lock().unwrap_or_else(|e| e.into_inner());
            let prev = b.size();
            let next = b.step_increase(large);
            (prev, next)
        };
        self.commit_size(prev, next)
    }

    pub fn step_decrease(&self, large: bool) -> Result<f64, String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        self.sync_from_signal();
        let (prev, next) = {
            let mut b = self.behavior.lock().unwrap_or_else(|e| e.into_inner());
            let prev = b.size();
            let next = b.step_decrease(large);
            (prev, next)
        };
        self.commit_size(prev, next)
    }

    /// Handles keyboard resize keys (`ArrowLeft`/`ArrowRight` for horizontal,
    /// `ArrowUp`/`ArrowDown` for vertical, `Home` to reset, `Escape` to cancel drag).
    pub fn handle_key(&self, key: &str, shift: bool) -> Result<bool, String> {
        match (self.orientation(), key) {
            (_, "Escape" | "escape") if self.is_dragging() => {
                self.cancel_drag();
                Ok(true)
            }
            (_, "Home" | "home") => {
                self.reset()?;
                Ok(true)
            }
            (SplitterOrientation::Horizontal, "ArrowRight" | "right")
            | (SplitterOrientation::Vertical, "ArrowDown" | "down") => {
                self.step_increase(shift)?;
                Ok(true)
            }
            (SplitterOrientation::Horizontal, "ArrowLeft" | "left")
            | (SplitterOrientation::Vertical, "ArrowUp" | "up") => {
                self.step_decrease(shift)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn bind_divider_inner<V: Accessible + Interactive>(
        &self,
        view: V,
        test_id_guard: Option<TestIdBindingGuard>,
    ) -> V {
        let axis = match self.orientation() {
            SplitterOrientation::Horizontal => Axis::Horizontal,
            SplitterOrientation::Vertical => Axis::Vertical,
        };
        let disabled_fn = self.disabled_fn.clone();
        let focus_disabled = disabled_fn.clone();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Adjustable)
            .label(SharedString::from(self.label.clone()))
            .accessibility_orientation(Some(axis))
            .focusable(move || !focus_disabled.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || {
                if let Some(ref g) = test_id_guard {
                    g.mark_mounted();
                }
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
            .on_press(move || {
                let now = Instant::now();
                let is_double = {
                    let mut slot = this
                        .last_divider_press
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    match *slot {
                        Some(prev)
                            if now.saturating_duration_since(prev)
                                <= Duration::from_millis(400) =>
                        {
                            *slot = None;
                            true
                        }
                        _ => {
                            *slot = Some(now);
                            false
                        }
                    }
                };
                if is_double {
                    let _ = this.reset();
                }
            })
    }

    /// Binds a split divider view with `Adjustable` role, orientation, focusability,
    /// and double-click reset to `default_size`.
    pub fn bind_divider<V: Accessible + Interactive>(&self, view: V) -> V {
        self.bind_divider_inner(view, None)
    }

    pub fn bind_divider_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, &tid);
        self.bind_divider_inner(view, Some(guard)).test_id(&tid)
    }
}

/// Mounts a [`SplitPaneParts`] controller on the ambient `AgentRegistry` and `PartsStore`.
pub fn use_split_pane_parts(config: SplitPanePartsConfig) -> SplitPaneParts {
    let initial = config.initial_size.unwrap_or(config.splitter.default_size);
    let machine = SplitterBehavior::with_initial_size(config.splitter, initial);
    let clamped_initial = machine.size();
    let size_signal = config
        .size_signal
        .unwrap_or_else(|| nsh_core::prelude::signal(clamped_initial));
    let _ = size_signal.try_set(clamped_initial);

    let behavior = Arc::new(Mutex::new(machine));
    let disabled_fn = config.disabled_fn.clone();
    let on_resize = config.on_resize.clone();
    let test_id_bindings = new_test_id_slot();

    let state_b = Arc::clone(&behavior);
    let state_dis = disabled_fn.clone();

    let set_b = Arc::clone(&behavior);
    let set_cb = on_resize.clone();
    let set_dis = disabled_fn.clone();

    let reset_b = Arc::clone(&behavior);
    let reset_cb = on_resize.clone();
    let reset_dis = disabled_fn.clone();

    let inc_b = Arc::clone(&behavior);
    let inc_cb = on_resize.clone();
    let inc_dis = disabled_fn.clone();

    let dec_b = Arc::clone(&behavior);
    let dec_cb = on_resize.clone();
    let dec_dis = disabled_fn.clone();

    let desc = ComponentDescriptor::new("split-pane")
        .id(config.id.clone())
        .label(config.label.clone())
        .auto_observe(true)
        .controlled_keys(["size"])
        .test_id_fn(test_id_provider(&test_id_bindings))
        .state_fn(move || {
            let mut b = state_b.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(sig_val) = untracked(|| size_signal.try_get())
                && !b.is_dragging()
                && (b.size() - sig_val).abs() > f64::EPSILON
            {
                let _ = b.set_size(sig_val);
            }
            let cfg = b.config();
            let mut map = BTreeMap::new();
            map.insert("size".to_string(), serde_json::json!(b.size()));
            map.insert(
                "orientation".to_string(),
                Value::String(b.orientation().as_str().to_string()),
            );
            map.insert("dragging".to_string(), Value::Bool(b.is_dragging()));
            map.insert("minSize".to_string(), serde_json::json!(cfg.min_size));
            map.insert("maxSize".to_string(), serde_json::json!(cfg.max_size));
            map.insert(
                "defaultSize".to_string(),
                serde_json::json!(cfg.default_size),
            );
            if let Some(ref df) = state_dis {
                map.insert("disabled".to_string(), Value::Bool(df()));
            }
            map
        })
        .action("setSize", move |args| {
            if set_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(val) = args.first().and_then(Value::as_f64) else {
                return ActionOutcome::Error("expected numeric pane size".to_string());
            };
            let next = set_b
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_size(val);
            let _ = size_signal.try_set(next);
            if let Some(ref cb) = set_cb {
                return outcome_from_result(cb(next));
            }
            ActionOutcome::Ok
        })
        .action("reset", move |_| {
            if reset_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let next = reset_b.lock().unwrap_or_else(|e| e.into_inner()).reset();
            let _ = size_signal.try_set(next);
            if let Some(ref cb) = reset_cb {
                return outcome_from_result(cb(next));
            }
            ActionOutcome::Ok
        })
        .action("stepIncrease", move |args| {
            if inc_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let large = args.first().and_then(Value::as_bool).unwrap_or(false);
            let next = {
                let mut b = inc_b.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(sig_val) = untracked(|| size_signal.try_get())
                    && !b.is_dragging()
                    && (b.size() - sig_val).abs() > f64::EPSILON
                {
                    let _ = b.set_size(sig_val);
                }
                b.step_increase(large)
            };
            let _ = size_signal.try_set(next);
            if let Some(ref cb) = inc_cb {
                return outcome_from_result(cb(next));
            }
            ActionOutcome::Ok
        })
        .action("stepDecrease", move |args| {
            if dec_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let large = args.first().and_then(Value::as_bool).unwrap_or(false);
            let next = {
                let mut b = dec_b.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(sig_val) = untracked(|| size_signal.try_get())
                    && !b.is_dragging()
                    && (b.size() - sig_val).abs() > f64::EPSILON
                {
                    let _ = b.set_size(sig_val);
                }
                b.step_decrease(large)
            };
            let _ = size_signal.try_set(next);
            if let Some(ref cb) = dec_cb {
                return outcome_from_result(cb(next));
            }
            ActionOutcome::Ok
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));

    let parts = SplitPaneParts {
        id: config.id.clone(),
        label: config.label,
        handle,
        size_signal,
        behavior,
        on_resize,
        disabled_fn,
        last_divider_press: Arc::new(Mutex::new(None)),
        test_id_bindings,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}
