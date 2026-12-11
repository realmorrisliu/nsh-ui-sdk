use super::*;

// ============================================================================
// 6. InputParts (`use_input_parts`)
// ============================================================================

/// Configuration for [`use_input_parts`].
#[derive(Clone)]
pub struct InputPartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub state_key: String,
    pub secret: bool,
    pub include_set_value: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get: StringGetter,
    on_change: StringSetter,
    on_clear: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    on_before_set: Option<StringBeforeHook>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    pending_fn: Option<BoolPredicate>,
    error_fn: Option<StringOptGetter>,
    actions: Vec<(String, ActionRunner)>,
}

impl InputPartsConfig {
    /// Creates an input parts config (`component: "input"`, key `"value"`, `setValue` + `clear`).
    pub fn new<G, S>(id: impl Into<String>, label: impl Into<String>, get: G, on_change: S) -> Self
    where
        G: Fn() -> String + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "input".to_string(),
            state_key: "value".to_string(),
            secret: false,
            include_set_value: true,
            section: None,
            reveal_by: None,
            get: Arc::new(get),
            on_change: Arc::new(on_change),
            on_clear: None,
            on_before_set: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            pending_fn: None,
            error_fn: None,
            actions: Vec::new(),
        }
    }

    /// Creates a search input parts config (`component: "search-field"`, key `"query"`,
    /// `setQuery` + `setValue` + `clear`).
    pub fn search<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        get: G,
        on_change: S,
    ) -> Self
    where
        G: Fn() -> String + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self::new(id, label, get, on_change)
            .component("search-field")
            .state_key("query")
    }

    /// Creates an input parts config backed directly by a reactive `Signal<String>`.
    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<String>,
    ) -> Self {
        Self::new(
            id,
            label,
            move || untracked(|| signal.try_get()).unwrap_or_default(),
            move |next| {
                if signal.try_set(next.to_string()) {
                    Ok(())
                } else {
                    Err("input signal disposed".to_string())
                }
            },
        )
    }

    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    pub fn state_key(mut self, key: impl Into<String>) -> Self {
        self.state_key = key.into();
        self
    }

    pub fn include_set_value(mut self, include: bool) -> Self {
        self.include_set_value = include;
        self
    }

    pub fn secret(mut self, secret: bool) -> Self {
        self.secret = secret;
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

    pub fn on_clear<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_clear = Some(Arc::new(f));
        self
    }

    pub fn on_before_set<F>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> bool + Send + Sync + 'static,
    {
        self.on_before_set = Some(Arc::new(f));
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

    pub fn action<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.actions
            .push((name.into(), Arc::new(move |args| handler(args).into())));
        self
    }
}

/// Composed headless input / search-field controller connecting rendered text
/// inputs to accessibility props, focus management, and `AgentRegistry`.
#[derive(Clone)]
pub struct InputParts {
    id: String,
    custom_test_id: Option<String>,
    handle: Option<AgentControlHandle>,
    state_key: String,
    secret: bool,
    label: String,
    get: StringGetter,
    on_change: StringSetter,
    on_clear: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    on_before_set: Option<StringBeforeHook>,
    disabled_fn: Option<BoolPredicate>,
    input_ref: Arc<Mutex<Option<ElementRef>>>,
    test_id_bindings: TestIdBindingSlot,
}

impl InputParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Overrides the shared `test_id` used by [`Self::bind_input_with_test_id`]
    /// and [`Self::bind_text_input_with_test_id`] (defaults to [`Self::id`]).
    pub fn with_test_id(mut self, test_id: impl Into<String>) -> Self {
        let tid = test_id.into();
        let trimmed = tid.trim();
        self.custom_test_id = (!trimmed.is_empty()).then(|| trimmed.to_string());
        self
    }

    fn effective_test_id(&self) -> &str {
        self.custom_test_id.as_deref().unwrap_or(self.id.trim())
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn value(&self) -> String {
        (self.get)()
    }

    /// Updates the input value from UI interaction under `ChangeSource::Pointer`.
    pub fn set_value(&self, next: &str) -> Result<(), String> {
        if let Some(ref hook) = self.on_before_set
            && !hook(next)
        {
            return Ok(());
        }
        let prev = untracked(|| (self.get)());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_change)(next))?;
        let after = untracked(|| (self.get)());
        let (prev_val, next_val) = if self.secret {
            (
                Value::String(if prev.is_empty() {
                    String::new()
                } else {
                    REDACTED.to_string()
                }),
                Value::String(if after.is_empty() {
                    String::new()
                } else {
                    REDACTED.to_string()
                }),
            )
        } else {
            (Value::String(prev), Value::String(after))
        };
        emit_user_diff(&self.handle, &self.state_key, prev_val, next_val);
        Ok(())
    }

    /// Clears the input value from UI interaction under `ChangeSource::Pointer`.
    pub fn clear(&self) -> Result<(), String> {
        if let Some(ref clear_fn) = self.on_clear {
            let prev = untracked(|| (self.get)());
            with_agent_source(AgentChangeSource::Pointer, || clear_fn())?;
            let after = untracked(|| (self.get)());
            let (prev_val, next_val) = if self.secret {
                (
                    Value::String(if prev.is_empty() {
                        String::new()
                    } else {
                        REDACTED.to_string()
                    }),
                    Value::String(if after.is_empty() {
                        String::new()
                    } else {
                        REDACTED.to_string()
                    }),
                )
            } else {
                (Value::String(prev), Value::String(after))
            };
            emit_user_diff(&self.handle, &self.state_key, prev_val, next_val);
            Ok(())
        } else {
            self.set_value("")
        }
    }

    /// Returns the attached [`ElementRef`] for focusing the rendered input.
    pub fn input_ref(&self) -> ElementRef {
        lazy_element_ref(&self.input_ref)
    }

    /// Focuses the bound input element if mounted.
    pub fn focus(&self) {
        self.input_ref().focus();
    }

    fn bind_input_inner<V: Accessible>(
        &self,
        view: V,
        test_id_guard: Option<TestIdBindingGuard>,
    ) -> V {
        let disabled_fn = self.disabled_fn.clone();
        let role = if self.state_key == "query" {
            AccessibilityRole::Search
        } else {
            AccessibilityRole::Textbox
        };
        let input_ref = self.input_ref();
        view.accessible(true)
            .role(role)
            .label(SharedString::from(self.label.clone()))
            .element_ref(&input_ref)
            .accessibility_state(move || {
                if let Some(ref g) = test_id_guard {
                    g.mark_mounted();
                }
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
    }

    /// Attaches accessibility role, label, disabled state, and `element_ref` to an input view.
    pub fn bind_input<V: Accessible>(&self, view: V) -> V {
        self.bind_input_inner(view, None)
    }

    /// Attaches accessibility role, label, shared `test_id` (defaulting to [`Self::id`]), disabled state, and `element_ref` to an interactive input view.
    pub fn bind_input_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, tid);
        self.bind_input_inner(view, Some(guard)).test_id(tid)
    }

    /// Attaches accessibility metadata plus `on_change` -> `set_value` (`ChangeSource::Pointer`)
    /// directly onto an [`nsh_core::element::Input`] without overwriting any `test_id` on `input`.
    pub fn bind_text_input(&self, input: nsh_core::element::Input) -> nsh_core::element::Input {
        let this = self.clone();
        self.bind_input(input).on_change(move |val: &str| {
            let _ = this.set_value(val);
        })
    }

    /// Attaches accessibility metadata, shared `test_id` (defaulting to [`Self::id`]), plus
    /// `on_change` -> `set_value` (`ChangeSource::Pointer`) onto an [`nsh_core::element::Input`].
    pub fn bind_text_input_with_test_id(
        &self,
        input: nsh_core::element::Input,
    ) -> nsh_core::element::Input {
        let this = self.clone();
        self.bind_input_with_test_id(input)
            .on_change(move |val: &str| {
                let _ = this.set_value(val);
            })
    }

    /// Attaches a clear trigger button (`Button` role + `on_press` -> `clear()`).
    pub fn bind_clear_button<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .on_press(move || {
                let _ = this.clear();
            })
    }
}

/// Mounts an [`InputParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_input_parts(config: InputPartsConfig) -> InputParts {
    let part_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let key = config.state_key.clone();
    let is_query = key == "query";
    let key_state = key.clone();
    let get_state = Arc::clone(&config.get);
    let get_ui = Arc::clone(&config.get);
    let set_primary = Arc::clone(&config.on_change);
    let set_secondary = Arc::clone(&config.on_change);
    let set_ui = Arc::clone(&config.on_change);
    let clear_cb = config.on_clear.clone();
    let clear_set = Arc::clone(&config.on_change);
    let clear_ui = config.on_clear.clone();
    let before_primary = config.on_before_set.clone();
    let before_secondary = config.on_before_set.clone();
    let before_ui = config.on_before_set.clone();
    let extra_state = config.extra_state_fn.clone();
    let disabled_ui = config.disabled_fn.clone();
    let label = config.label.clone();
    let secret = config.secret;

    let test_id_bindings = new_test_id_slot();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new(config.component)
            .id(config.id)
            .test_id_fn(test_id_provider(&test_id_bindings))
            .label(config.label)
            .secret(secret)
            .auto_observe(true)
            .controlled_keys([key.as_str()])
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                let raw = get_state();
                let val = if secret && !raw.is_empty() {
                    Value::String(REDACTED.to_string())
                } else {
                    Value::String(raw)
                };
                map.insert(key_state.clone(), val);
                map
            });

        let apply_text = move |args: &[Value],
                               before: &Option<StringBeforeHook>,
                               setter: &StringSetter|
              -> ActionOutcome {
            let Some(next) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected string value".to_string());
            };
            if let Some(hook) = before
                && !hook(next)
            {
                return ActionOutcome::Canceled;
            }
            outcome_from_result(setter(next))
        };

        if is_query {
            desc = desc
                .action("setQuery", move |args| {
                    apply_text(args, &before_primary, &set_primary)
                })
                .action("clear", move |_| {
                    if let Some(ref clear_fn) = clear_cb {
                        outcome_from_result(clear_fn())
                    } else {
                        outcome_from_result(clear_set(""))
                    }
                });
            if config.include_set_value {
                desc = desc.action("setValue", move |args| {
                    apply_text(args, &before_secondary, &set_secondary)
                });
            }
        } else {
            desc = desc
                .action("setValue", move |args| {
                    apply_text(args, &before_primary, &set_primary)
                })
                .action("clear", move |_| {
                    if let Some(ref clear_fn) = clear_cb {
                        outcome_from_result(clear_fn())
                    } else {
                        outcome_from_result(clear_set(""))
                    }
                });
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
        for (name, runner) in config.actions {
            desc = desc.action(name, move |args| runner(args));
        }

        let h = register_control(desc);
        attach_status_observers(&h, config.pending_fn, config.error_fn);
        h
    });

    let parts = InputParts {
        id: part_id.clone(),
        custom_test_id: None,
        handle,
        state_key: key,
        secret,
        label,
        get: get_ui,
        on_change: set_ui,
        on_clear: clear_ui,
        on_before_set: before_ui,
        disabled_fn: disabled_ui,
        input_ref: Arc::new(Mutex::new(None)),
        test_id_bindings,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
