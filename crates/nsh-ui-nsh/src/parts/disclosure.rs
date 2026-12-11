use super::*;

// ============================================================================
// 8. DisclosureParts (`use_disclosure_parts`)
// ============================================================================

/// Configuration for [`use_disclosure_parts`].
#[derive(Clone)]
pub struct DisclosurePartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub reveals: bool,
    pub controlled: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get: BoolGetter,
    on_set_open: BoolSetter,
    on_before_set: Option<BoolBeforeHook>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    off_page: Vec<OffPageDescriptor>,
}

impl DisclosurePartsConfig {
    /// Creates a disclosure parts config from open getter/setter closures.
    pub fn new<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        get: G,
        on_open_change: S,
    ) -> Self
    where
        G: Fn() -> bool + Send + Sync + 'static,
        S: Fn(bool) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "disclosure".to_string(),
            reveals: false,
            controlled: true,
            section: None,
            reveal_by: None,
            get: Arc::new(get),
            on_set_open: Arc::new(on_open_change),
            on_before_set: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            off_page: Vec::new(),
        }
    }

    /// Creates a disclosure parts config bound directly to a `Signal<bool>`.
    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<bool>,
    ) -> Self {
        Self::new(
            id,
            label,
            move || untracked(|| signal.try_get()).unwrap_or(false),
            move |open| {
                if signal.try_set(open) {
                    Ok(())
                } else {
                    Err("disclosure signal disposed".to_string())
                }
            },
        )
    }

    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    pub fn reveals(mut self, reveals: bool) -> Self {
        self.reveals = reveals;
        self
    }

    pub fn controlled(mut self, controlled: bool) -> Self {
        self.controlled = controlled;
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

    pub fn on_before_set<F>(mut self, f: F) -> Self
    where
        F: Fn(bool) -> bool + Send + Sync + 'static,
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

    pub fn off_page(mut self, off_page: Vec<OffPageDescriptor>) -> Self {
        self.off_page = off_page;
        self
    }
}

/// Composed headless collapsible/disclosure controller unifying trigger ARIA
/// (`expanded`), content region linking, `offPage` child declarations, and Agent `setOpen`.
#[derive(Clone)]
pub struct DisclosureParts {
    id: String,
    custom_test_id: Option<String>,
    handle: Option<AgentControlHandle>,
    get: BoolGetter,
    on_set_open: BoolSetter,
    on_before_set: Option<BoolBeforeHook>,
    disabled_fn: Option<BoolPredicate>,
    trigger_ref: Arc<Mutex<Option<ElementRef>>>,
    content_ref: Arc<Mutex<Option<ElementRef>>>,
    test_id_bindings: TestIdBindingSlot,
}

impl DisclosureParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Overrides the shared `test_id` used by [`Self::bind_trigger_with_test_id`]
    /// (defaults to [`Self::id`]).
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

    pub fn is_open(&self) -> bool {
        (self.get)()
    }

    /// Sets open state from UI interaction under `ChangeSource::Pointer`.
    pub fn set_open(&self, next: bool) -> Result<(), String> {
        if let Some(ref hook) = self.on_before_set
            && !hook(next)
        {
            return Ok(());
        }
        let prev = untracked(|| (self.get)());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(next))?;
        let after = untracked(|| (self.get)());
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(after));
        Ok(())
    }

    pub fn open(&self) -> Result<(), String> {
        self.set_open(true)
    }

    pub fn close(&self) -> Result<(), String> {
        self.set_open(false)
    }

    pub fn toggle(&self) -> Result<(), String> {
        self.set_open(!self.is_open())
    }

    pub fn trigger_ref(&self) -> ElementRef {
        lazy_element_ref(&self.trigger_ref)
    }

    pub fn content_ref(&self) -> ElementRef {
        lazy_element_ref(&self.content_ref)
    }

    /// Binds a toggle trigger button with `expanded` ARIA state and `accessibility_controls`.
    fn bind_trigger_inner<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
        test_id_guard: Option<TestIdBindingGuard>,
    ) -> V {
        let get_state = Arc::clone(&self.get);
        let disabled_fn = self.disabled_fn.clone();
        let trigger_ref = self.trigger_ref();
        let content_ref = self.content_ref();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .element_ref(&trigger_ref)
            .accessibility_controls(Some(content_ref))
            .accessibility_state(move || {
                if let Some(ref g) = test_id_guard {
                    g.mark_mounted();
                }
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    expanded: Some(get_state()),
                    ..Default::default()
                }
            })
            .on_press(move || {
                let _ = this.toggle();
            })
    }

    /// Binds a disclosure trigger button without overwriting any `test_id` already set on `view`.
    pub fn bind_trigger<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        self.bind_trigger_inner(view, label, None)
    }

    /// Binds a disclosure trigger button and attaches the shared `test_id` (defaulting to [`Self::id`])
    /// to both the native element and the semantic snapshot for the element's mounted lifetime.
    pub fn bind_trigger_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let tid = self.effective_test_id();
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, tid);
        self.bind_trigger_inner(view, label, Some(guard))
            .test_id(tid)
    }

    /// Binds the collapsible content region and attaches `content_ref`.
    pub fn bind_content<V: Accessible>(&self, view: V) -> V {
        let content_ref = self.content_ref();
        view.accessible(true)
            .role(AccessibilityRole::Region)
            .element_ref(&content_ref)
    }
}

/// Mounts a [`DisclosureParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_disclosure_parts(config: DisclosurePartsConfig) -> DisclosureParts {
    let part_id = config.id.clone();
    let revealer_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let get_state = Arc::clone(&config.get);
    let get_ui = Arc::clone(&config.get);
    let set_act = Arc::clone(&config.on_set_open);
    let set_ui = Arc::clone(&config.on_set_open);
    let before_act = config.on_before_set.clone();
    let before_ui = config.on_before_set.clone();
    let extra_state = config.extra_state_fn.clone();
    let disabled_ui = config.disabled_fn.clone();
    let reveals = config.reveals || !config.off_page.is_empty();

    let test_id_bindings = new_test_id_slot();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new(config.component)
            .id(config.id)
            .test_id_fn(test_id_provider(&test_id_bindings))
            .label(config.label)
            .reveals(reveals)
            .auto_observe(true)
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                map.insert("open".to_string(), Value::Bool(get_state()));
                map
            })
            .action("setOpen", move |args| {
                let Some(open) = args.first().and_then(Value::as_bool) else {
                    return ActionOutcome::Error("expected boolean open state".to_string());
                };
                if let Some(ref hook) = before_act
                    && !hook(open)
                {
                    return ActionOutcome::Canceled;
                }
                outcome_from_result(set_act(open))
            });

        if config.controlled {
            desc = desc.controlled_keys(["open"]);
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }

        let h = register_control(desc);
        for mut stub in config.off_page {
            if stub.scope.reveal.is_none() {
                stub = stub.reveal_by(revealer_id.clone(), true);
            }
            let _ = crate::agent::declare_agent_off_page(stub);
        }
        h
    });

    let parts = DisclosureParts {
        id: part_id.clone(),
        custom_test_id: None,
        handle,
        get: get_ui,
        on_set_open: set_ui,
        on_before_set: before_ui,
        disabled_fn: disabled_ui,
        trigger_ref: Arc::new(Mutex::new(None)),
        content_ref: Arc::new(Mutex::new(None)),
        test_id_bindings,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
