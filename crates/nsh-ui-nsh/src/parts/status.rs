use super::*;

// ============================================================================
// 10. StatusParts (`use_status_parts`)
// ============================================================================

/// Configuration for [`use_status_parts`].
#[derive(Clone)]
pub struct StatusPartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    state_fn: ExtraStateProvider,
    text_fn: Option<TextProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    pending_fn: Option<BoolPredicate>,
    error_fn: Option<StringOptGetter>,
    controlled_keys: Vec<String>,
    actions: Vec<(String, ContextActionRunner)>,
}

impl StatusPartsConfig {
    /// Creates a status/summary parts config (`component = "status"` by default).
    pub fn new<SF>(id: impl Into<String>, label: impl Into<String>, state_fn: SF) -> Self
    where
        SF: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "status".to_string(),
            section: None,
            reveal_by: None,
            state_fn: Arc::new(state_fn),
            text_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            pending_fn: None,
            error_fn: None,
            controlled_keys: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// Overrides component kind (e.g. `"status"`, `"reader"`, `"panel"`).
    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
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

    /// Attaches readable summary text lines for snapshots & queries.
    pub fn text_fn<TF>(mut self, f: TF) -> Self
    where
        TF: Fn() -> Vec<String> + Send + Sync + 'static,
    {
        self.text_fn = Some(Arc::new(f));
        self
    }

    /// Declares controlled state keys so `act()` verification requires matching changes.
    pub fn controlled_keys<I, S>(mut self, keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.controlled_keys = keys.into_iter().map(Into::into).collect();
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

    /// Registers a named action on this semantic status/panel component.
    pub fn action<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.actions
            .push((name.into(), Arc::new(move |_, args| handler(args).into())));
        self
    }

    /// Registers a named context-aware action on this semantic status/panel component.
    pub fn action_with_context<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.actions.push((
            name.into(),
            Arc::new(move |ctx, args| handler(ctx, args).into()),
        ));
        self
    }
}

/// Composed headless status/summary controller binding read-only domain summaries
/// and optional status actions to accessibility metadata and `AgentRegistry`.
#[derive(Clone)]
pub struct StatusParts {
    id: String,
    custom_test_id: Option<String>,
    label: String,
    handle: Option<AgentControlHandle>,
    disabled_fn: Option<BoolPredicate>,
    test_id_bindings: TestIdBindingSlot,
}

impl StatusParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Overrides the shared `test_id` used by [`Self::bind_status_with_test_id`]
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

    fn bind_status_inner<V: Accessible>(
        &self,
        view: V,
        test_id_guard: Option<TestIdBindingGuard>,
    ) -> V {
        let disabled_fn = self.disabled_fn.clone();
        view.accessible(true)
            .role(AccessibilityRole::Summary)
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
    }

    /// Attaches `Summary` ARIA role, label, and disabled state onto a summary container view.
    pub fn bind_status<V: Accessible>(&self, view: V) -> V {
        self.bind_status_inner(view, None)
    }

    /// Attaches `Summary` ARIA role, label, shared `test_id` (defaulting to [`Self::id`]), and disabled state onto an interactive summary container view.
    pub fn bind_status_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, tid);
        self.bind_status_inner(view, Some(guard)).test_id(tid)
    }
}

/// Mounts a [`StatusParts`] controller on the ambient [`AgentRegistry`] and active `Owner`,
/// automatically publishing it into the ambient parts store (`use_part::<StatusParts>`).
pub fn use_status_parts(config: StatusPartsConfig) -> StatusParts {
    let part_id = config.id.clone();
    let label = config.label.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let disabled_ui = config.disabled_fn.clone();

    let test_id_bindings = new_test_id_slot();
    let test_id_fn_provider = test_id_provider(&test_id_bindings);

    let pending_obs = config.pending_fn.clone();
    let error_obs = config.error_fn.clone();
    let handle = with_agent_scope(scope, move || {
        let state_fn = Arc::clone(&config.state_fn);
        let mut desc = ComponentDescriptor::new(config.component)
            .id(config.id)
            .test_id_fn(test_id_fn_provider)
            .label(config.label)
            .auto_observe(true)
            .state_fn(move || state_fn());

        if !config.controlled_keys.is_empty() {
            desc = desc.controlled_keys(config.controlled_keys);
        }
        if let Some(tf) = config.text_fn {
            desc = desc.text_fn(move || tf());
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }
        if let Some(pf) = config.pending_fn {
            desc = desc.pending_fn(move || pf());
        }
        if let Some(ef) = config.error_fn {
            desc = desc.error_fn(move || ef());
        }
        for (name, runner) in config.actions {
            desc = desc.action_with_context(name, move |ctx, args| runner(ctx, args));
        }

        register_control(desc)
    });
    attach_status_observers(&handle, pending_obs, error_obs);

    let parts = StatusParts {
        id: part_id.clone(),
        custom_test_id: None,
        label,
        handle,
        disabled_fn: disabled_ui,
        test_id_bindings,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
