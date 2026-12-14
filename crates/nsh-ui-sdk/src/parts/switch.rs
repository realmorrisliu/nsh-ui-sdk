use super::*;

// ============================================================================
// 3. SwitchParts (`use_switch_parts`)
// ============================================================================

/// Configuration for [`use_switch_parts`].
#[derive(Clone)]
pub struct SwitchPartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get: BoolGetter,
    on_set: BoolSetter,
    on_before_set: Option<BoolBeforeHook>,
    pub confirm: Option<String>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    pending_fn: Option<BoolPredicate>,
    error_fn: Option<StringOptGetter>,
}

impl SwitchPartsConfig {
    pub fn new<G, S>(id: impl Into<String>, label: impl Into<String>, get: G, on_set: S) -> Self
    where
        G: Fn() -> bool + Send + Sync + 'static,
        S: Fn(bool) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            get: Arc::new(get),
            on_set: Arc::new(on_set),
            on_before_set: None,
            confirm: None,
            disabled_fn: None,
            hidden_fn: None,
            pending_fn: None,
            error_fn: None,
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<bool>,
    ) -> Self {
        Self::new(
            id,
            label,
            move || untracked(|| signal.try_get()).unwrap_or(false),
            move |next| {
                if signal.try_set(next) {
                    Ok(())
                } else {
                    Err("switch signal disposed".to_string())
                }
            },
        )
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn on_before_set<F>(mut self, f: F) -> Self
    where
        F: Fn(bool) -> bool + Send + Sync + 'static,
    {
        self.on_before_set = Some(Arc::new(f));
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

/// Composed headless switch controller binding custom toggle views to
/// `Switch` ARIA semantics, reactive `Checked` state, and `AgentRegistry`.
#[derive(Clone)]
pub struct SwitchParts {
    id: String,
    handle: Option<AgentControlHandle>,
    label: String,
    get: BoolGetter,
    on_set: BoolSetter,
    on_before_set: Option<BoolBeforeHook>,
    disabled_fn: Option<BoolPredicate>,
    test_id_bindings: TestIdBindingSlot,
}

impl SwitchParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Overrides the shared `test_id` used by [`Self::bind_with_test_id`]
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

    pub fn checked(&self) -> bool {
        (self.get)()
    }

    pub fn set_checked(&self, next: bool) -> Result<(), String> {
        if let Some(ref hook) = self.on_before_set
            && !hook(next)
        {
            return Ok(());
        }
        let prev = untracked(|| (self.get)());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set)(next))?;
        let after = untracked(|| (self.get)());
        emit_user_diff(
            &self.handle,
            "checked",
            Value::Bool(prev),
            Value::Bool(after),
        );
        Ok(())
    }

    pub fn toggle(&self) -> Result<(), String> {
        let next = !untracked(|| (self.get)());
        self.set_checked(next)
    }

    fn bind_inner<V: Accessible + Interactive>(
        &self,
        view: V,
        test_id_guard: Option<TestIdBindingGuard>,
    ) -> V {
        let get_state = Arc::clone(&self.get);
        let disabled_fn = self.disabled_fn.clone();
        let this_press = self.clone();

        view.accessible(true)
            .role(AccessibilityRole::Switch)
            .label(SharedString::from(self.label.clone()))
            .accessibility_state(move || {
                if let Some(ref g) = test_id_guard {
                    g.mark_mounted();
                }
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    checked: Some(if get_state() {
                        Checked::True
                    } else {
                        Checked::False
                    }),
                    ..Default::default()
                }
            })
            .on_press(move || {
                let _ = this_press.toggle();
            })
    }

    /// Binds a custom toggle view with `Switch` role, label, reactive `checked`/`disabled`
    /// accessibility state, and `on_press` toggle without overwriting any `test_id` on `view`.
    pub fn bind<V: Accessible + Interactive>(&self, view: V) -> V {
        self.bind_inner(view, None)
    }

    /// Binds a custom toggle view and attaches the shared `test_id` (defaulting to [`Self::id`])
    /// to both the native element and the semantic snapshot for the element's mounted lifetime.
    pub fn bind_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, &tid);
        self.bind_inner(view, Some(guard)).test_id(&tid)
    }

    fn bind_segment_trigger<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
        target_state: bool,
    ) -> V {
        let get_state = Arc::clone(&self.get);
        let disabled_fn = self.disabled_fn.clone();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Radio)
            .label(label.into())
            .accessibility_state(move || {
                let active = get_state() == target_state;
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    selected: active,
                    checked: Some(if active {
                        Checked::True
                    } else {
                        Checked::False
                    }),
                    ..Default::default()
                }
            })
            .on_press(move || {
                let _ = this.set_checked(target_state);
            })
    }

    /// Binds the "off" (`false`) segment of a 2-state segmented control.
    pub fn bind_off_trigger<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        self.bind_segment_trigger(view, label, false)
    }

    /// Binds the "on" (`true`) segment of a 2-state segmented control.
    pub fn bind_on_trigger<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        self.bind_segment_trigger(view, label, true)
    }

    /// Binds the "off" (`false`) segment and attaches `<testId>.off`.
    pub fn bind_off_trigger_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let tid = format!("{}.off", self.effective_test_id());
        self.bind_off_trigger(view, label).test_id(&tid)
    }

    /// Binds the "on" (`true`) segment and attaches `<testId>.on`.
    pub fn bind_on_trigger_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let tid = format!("{}.on", self.effective_test_id());
        self.bind_on_trigger(view, label).test_id(&tid)
    }
}

/// Mounts a [`SwitchParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_switch_parts(config: SwitchPartsConfig) -> SwitchParts {
    let part_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let get_state = Arc::clone(&config.get);
    let get_toggle = Arc::clone(&config.get);
    let get_ui = Arc::clone(&config.get);
    let set_val = Arc::clone(&config.on_set);
    let set_toggle = Arc::clone(&config.on_set);
    let set_ui = Arc::clone(&config.on_set);
    let before_set = config.on_before_set.clone();
    let before_toggle = config.on_before_set.clone();
    let before_ui = config.on_before_set.clone();
    let disabled_ui = config.disabled_fn.clone();
    let label = config.label.clone();

    let test_id_bindings = new_test_id_slot();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new("switch")
            .id(config.id)
            .test_id_fn(test_id_provider(&test_id_bindings))
            .label(config.label)
            .auto_observe(true)
            .controlled_keys(["checked"])
            .state_fn(move || BTreeMap::from([("checked".to_string(), Value::Bool(get_state()))]))
            .action("setChecked", move |args| {
                let Some(next) = args.first().and_then(Value::as_bool) else {
                    return ActionOutcome::Error("expected boolean checked state".to_string());
                };
                if let Some(ref hook) = before_set
                    && !hook(next)
                {
                    return ActionOutcome::Canceled;
                }
                outcome_from_result(set_val(next))
            })
            .action("toggle", move |_| {
                let next = !get_toggle();
                if let Some(ref hook) = before_toggle
                    && !hook(next)
                {
                    return ActionOutcome::Canceled;
                }
                outcome_from_result(set_toggle(next))
            });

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

    let parts = SwitchParts {
        id: part_id.clone(),
        handle,
        label,
        get: get_ui,
        on_set: set_ui,
        on_before_set: before_ui,
        disabled_fn: disabled_ui,
        test_id_bindings,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
