use std::time::Duration;

use nsh_core::time::Instant;

use super::*;

/// Default double-press detection window (`400ms`).
pub const DEFAULT_DOUBLE_PRESS_WINDOW: Duration = Duration::from_millis(400);

// ============================================================================
// 7. ButtonParts (`use_button_parts`)
// ============================================================================

/// Configuration for [`use_button_parts`].
#[derive(Clone)]
pub struct ButtonPartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub confirm: Option<String>,
    pub auto_observe: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    on_press: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    on_press_args: Option<ContextActionRunner>,
    on_double_press: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    double_press_window: Duration,
    extra_actions: Vec<(String, ContextActionRunner)>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    pending_fn: Option<BoolPredicate>,
    error_fn: Option<StringOptGetter>,
}

impl ButtonPartsConfig {
    /// Creates a button parts config from an infallible/fallible press closure.
    pub fn new<F>(id: impl Into<String>, label: impl Into<String>, on_press: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "button".to_string(),
            confirm: None,
            auto_observe: true,
            section: None,
            reveal_by: None,
            on_press: Some(Arc::new(on_press)),
            on_press_args: None,
            on_double_press: None,
            double_press_window: DEFAULT_DOUBLE_PRESS_WINDOW,
            extra_actions: Vec::new(),
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            pending_fn: None,
            error_fn: None,
        }
    }

    /// Creates a button parts config whose Agent `"press"` action accepts optional
    /// arguments and full [`ActionContext`] (e.g. confirm-gated governance actions).
    pub fn with_args<F, O>(id: impl Into<String>, label: impl Into<String>, on_press: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "button".to_string(),
            confirm: None,
            auto_observe: true,
            section: None,
            reveal_by: None,
            on_press: None,
            on_press_args: Some(Arc::new(move |ctx, args| on_press(ctx, args).into())),
            on_double_press: None,
            double_press_window: DEFAULT_DOUBLE_PRESS_WINDOW,
            extra_actions: Vec::new(),
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            pending_fn: None,
            error_fn: None,
        }
    }

    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn auto_observe(mut self, auto_observe: bool) -> Self {
        self.auto_observe = auto_observe;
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

    pub fn on_ui_press<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_press = Some(Arc::new(f));
        self
    }

    /// Registers an optional double-press callback triggered when two presses occur within
    /// `double_press_window` (default `400ms`), and exposes a `"doublePress"` agent action.
    pub fn on_double_press<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_double_press = Some(Arc::new(f));
        self
    }

    /// Overrides the double-press detection window (default `400ms`).
    pub fn double_press_window(mut self, window: Duration) -> Self {
        self.double_press_window = window;
        self
    }

    /// Registers an additional named semantic action on the button's `ComponentDescriptor`.
    pub fn action<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.extra_actions.push((
            name.into(),
            Arc::new(move |_ctx, args| handler(args).into()),
        ));
        self
    }

    /// Registers an additional named semantic action with full [`ActionContext`].
    pub fn action_with_context<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.extra_actions.push((
            name.into(),
            Arc::new(move |ctx, args| handler(ctx, args).into()),
        ));
        self
    }

    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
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

/// Composed headless button controller uniting `AccessibilityRole::Button`,
/// `on_press`, confirmation guardrails, and `AgentRegistry` execution.
#[derive(Clone)]
pub struct ButtonParts {
    id: String,
    handle: Option<AgentControlHandle>,
    label: String,
    on_press: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    on_double_press: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    double_press_window: Duration,
    last_press_at: Arc<Mutex<Option<Instant>>>,
    disabled_fn: Option<BoolPredicate>,
    test_id_bindings: TestIdBindingSlot,
}

impl ButtonParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Overrides the shared `test_id` used by [`Self::bind_trigger_with_test_id`]
    /// (defaults to [`Self::id`]).
    pub fn with_test_id(self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.test_id_bindings, &test_id.into());
        self
    }

    fn effective_test_id(&self) -> String {
        effective_test_id_for(&self.test_id_bindings, &self.id)
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    /// Invokes the button from UI interaction under `ChangeSource::Pointer`.
    /// When `on_double_press` is configured, two presses within `double_press_window`
    /// (`400ms` by default) also fire the double-press handler.
    pub fn press(&self) -> Result<(), String> {
        self.press_at(Instant::now())
    }

    /// Deterministic variant of [`Self::press`] using an explicit timestamp for testing.
    pub fn press_at(&self, now: Instant) -> Result<(), String> {
        with_agent_source(AgentChangeSource::Pointer, || {
            if let Some(ref cb) = self.on_press {
                cb()?;
            }
            if let Some(ref dbl) = self.on_double_press {
                let is_double = {
                    let mut slot = self.last_press_at.lock().unwrap_or_else(|e| e.into_inner());
                    match *slot {
                        Some(prev)
                            if now.saturating_duration_since(prev) <= self.double_press_window =>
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
                    dbl()?;
                }
            }
            if let Some(ref h) = self.handle {
                h.emit_commit();
            }
            Ok(())
        })
    }

    /// Directly invokes the configured double-press callback under `ChangeSource::Pointer`.
    pub fn double_press(&self) -> Result<(), String> {
        with_agent_source(AgentChangeSource::Pointer, || {
            if let Some(ref dbl) = self.on_double_press {
                dbl()?;
            }
            if let Some(ref h) = self.handle {
                h.emit_commit();
            }
            Ok(())
        })
    }

    /// Attaches `Button` role, label, disabled state, and `on_press` onto `view`
    /// without replacing any `ElementRef` already attached to `view`.
    fn bind_trigger_inner<V: Accessible + Interactive>(
        &self,
        view: V,
        test_id_guard: Option<TestIdBindingGuard>,
    ) -> V {
        let disabled_fn = self.disabled_fn.clone();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(SharedString::from(self.label.clone()))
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
                let _ = this.press();
            })
    }

    /// Binds a button trigger view with `Button` role, label, disabled state, and `on_press`
    /// without overwriting any `test_id` or `ElementRef` already set on `view`.
    pub fn bind_trigger<V: Accessible + Interactive>(&self, view: V) -> V {
        self.bind_trigger_inner(view, None)
    }

    /// Binds a button trigger view and attaches a fresh `ElementRef` registered with
    /// the ambient [`crate::AgentPresenceStore`] under [`Self::id`].
    ///
    /// Use [`crate::bind_presence_element`] instead if `view` already owns an `ElementRef`.
    pub fn bind_trigger_with_presence<V: Accessible + Interactive>(&self, view: V) -> V {
        let node = element_ref();
        crate::presence::bind_presence_element(&self.id, node);
        self.bind_trigger_inner(view, None).element_ref(&node)
    }

    /// Binds a button trigger view and attaches the shared `test_id` (defaulting to [`Self::id`])
    /// to both the native element and the semantic snapshot for the element's mounted lifetime.
    pub fn bind_trigger_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, &tid);
        self.bind_trigger_inner(view, Some(guard)).test_id(&tid)
    }
}

/// Mounts a [`ButtonParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_button_parts(config: ButtonPartsConfig) -> ButtonParts {
    let part_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let extra_state = config.extra_state_fn.clone();
    let on_press_agent = config.on_press.clone();
    let on_press_args = config.on_press_args.clone();
    let on_press_ui = config.on_press;
    let on_double_press_agent = config.on_double_press.clone();
    let on_double_press_ui = config.on_double_press;
    let double_press_window = config.double_press_window;
    let extra_actions = config.extra_actions;
    let disabled_ui = config.disabled_fn.clone();
    let label = config.label.clone();

    let test_id_bindings = new_test_id_slot();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new(config.component)
            .id(config.id)
            .test_id_fn(test_id_provider(&test_id_bindings))
            .label(config.label)
            .auto_observe(config.auto_observe);

        if let Some(es) = extra_state {
            desc = desc.state_fn(move || es());
        }
        desc = if let Some(args_cb) = on_press_args {
            desc.action_with_context("press", move |ctx, args| args_cb(ctx, args))
        } else if let Some(press_cb) = on_press_agent {
            desc.action_with_context("press", move |ctx, _| {
                let outcome = outcome_from_result(press_cb());
                if matches!(outcome, ActionOutcome::Ok) {
                    ctx.emit_commit();
                }
                outcome
            })
        } else {
            desc.action_with_context("press", |ctx, _| {
                ctx.emit_commit();
                ActionOutcome::Ok
            })
        };

        if let Some(dbl_cb) = on_double_press_agent {
            desc = desc.action_with_context("doublePress", move |ctx, _| {
                let outcome = outcome_from_result(dbl_cb());
                if matches!(outcome, ActionOutcome::Ok) {
                    ctx.emit_commit();
                }
                outcome
            });
        }
        for (name, runner) in extra_actions {
            desc = desc.action_with_context(name, move |ctx, args| runner(ctx, args));
        }

        if let Some(prompt) = config.confirm {
            desc = desc.confirm(prompt);
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }
        if let Some(pf) = config.pending_fn.clone() {
            desc = desc.pending_fn(move || pf());
        }
        if let Some(ef) = config.error_fn.clone() {
            desc = desc.error_fn(move || ef());
        }
        let h = register_control(desc);
        attach_status_observers(&h, config.pending_fn, config.error_fn);
        h
    });

    let parts = ButtonParts {
        id: part_id.clone(),
        handle,
        label,
        on_press: on_press_ui,
        on_double_press: on_double_press_ui,
        double_press_window,
        last_press_at: Arc::new(Mutex::new(None)),
        disabled_fn: disabled_ui,
        test_id_bindings,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
