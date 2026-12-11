use super::*;

// ============================================================================
// 2. SelectParts (`use_select_parts`)
// ============================================================================

/// Configuration for [`use_select_parts`].
#[derive(Clone)]
pub struct SelectPartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    pub closed: bool,
    pub confirm: Option<String>,
    items: ItemsProvider,
    get: StringOptGetter,
    on_select: StringSetter,
    on_select_args: Option<ContextActionRunner>,
    on_clear: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    on_before_set: Option<StringBeforeHook>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    pending_fn: Option<BoolPredicate>,
    error_fn: Option<StringOptGetter>,
    off_page: Vec<(Value, OffPageDescriptor)>,
    pub roving_options: RovingFocusOptions,
}

impl SelectPartsConfig {
    pub fn new<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<AgentItem>,
        get: G,
        on_select: S,
    ) -> Self
    where
        G: Fn() -> Option<String> + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        let items = Arc::new(items);
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            closed: true,
            confirm: None,
            items: Arc::new(move || (*items).clone()),
            get: Arc::new(get),
            on_select: Arc::new(on_select),
            on_select_args: None,
            on_clear: None,
            on_before_set: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            pending_fn: None,
            error_fn: None,
            off_page: Vec::new(),
            roving_options: RovingFocusOptions::new()
                .orientation(RovingOrientation::Horizontal)
                .looping(true)
                .activation(RovingActivation::Manual),
        }
    }

    pub fn from_choice<T, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<T>,
        on_select: S,
    ) -> Self
    where
        T: AgentChoice,
        S: Fn(T) -> Result<(), String> + Send + Sync + 'static,
    {
        Self::new(
            id,
            label,
            T::agent_items(),
            move || untracked(|| signal.try_get()).map(|v| v.to_wire().to_string()),
            move |raw| {
                let parsed = T::from_wire(raw).ok_or_else(|| format!("unknown option `{raw}`"))?;
                on_select(parsed)
            },
        )
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<AgentItem>,
        signal: Signal<String>,
    ) -> Self {
        Self::new(
            id,
            label,
            items,
            move || untracked(|| signal.try_get()),
            move |next| {
                if signal.try_set(next.to_string()) {
                    Ok(())
                } else {
                    Err("select signal disposed".to_string())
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

    pub fn orientation(mut self, orientation: RovingOrientation) -> Self {
        self.roving_options = self.roving_options.orientation(orientation);
        self
    }

    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    {
        self.items = Arc::new(f);
        self
    }

    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    /// Opt-in callback allowing this select to return to an unselected (`None`) state.
    /// Registers the canonical `"clearSelection"` agent action so initial selections can
    /// be cleared directly or undone by [`nsh_ui_agent::AgentHistory`].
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

    /// Overrides the Agent `setValue` action handler with access to full
    /// [`ActionContext`] and positional arguments (e.g. extra row/target args
    /// or `ctx.emit_commit()`), while UI option clicks continue using `on_select`.
    pub fn on_select_args<F, O>(mut self, f: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.on_select_args = Some(Arc::new(move |ctx, args| f(ctx, args).into()));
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

    pub fn off_page_for(mut self, value: impl Into<Value>, desc: OffPageDescriptor) -> Self {
        self.off_page.push((value.into(), desc));
        self
    }
}

/// Composed headless selection controller binding custom option triggers to
/// `RovingFocus`, accessibility props, and `AgentRegistry`.
#[derive(Clone)]
pub struct SelectParts {
    id: String,
    custom_test_id: Option<String>,
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    orientation: RovingOrientation,
    get: StringOptGetter,
    on_select: StringSetter,
    on_before_set: Option<StringBeforeHook>,
    test_id_bindings: TestIdBindingSlot,
}

impl SelectParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Overrides the shared `test_id` used by [`Self::bind_group_with_test_id`]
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

    pub fn roving(&self) -> &RovingFocus {
        &self.roving
    }

    pub fn value(&self) -> Option<String> {
        (self.get)()
    }

    pub fn is_selected(&self, key: &str) -> bool {
        untracked(|| (self.get)()).as_deref() == Some(key)
    }

    /// Selects an option from UI interaction under `ChangeSource::User`.
    pub fn select(&self, key: &str) -> Result<(), String> {
        if let Some(ref hook) = self.on_before_set
            && !hook(key)
        {
            return Ok(());
        }
        let prev = untracked(|| (self.get)()).map_or(Value::Null, Value::String);
        with_agent_source(AgentChangeSource::Pointer, || (self.on_select)(key))?;
        let next = untracked(|| (self.get)()).map_or(Value::Null, Value::String);
        emit_user_diff(&self.handle, "value", prev, next);
        Ok(())
    }

    /// Attaches radiogroup ARIA role and orientation to the option container.
    pub fn bind_group<V: Accessible>(&self, view: V) -> V {
        view.role(AccessibilityRole::Radiogroup)
            .accessibility_orientation(axis_for_orientation(self.orientation))
    }

    /// Attaches radiogroup ARIA role, shared `test_id` (defaulting to [`Self::id`]), and orientation to an interactive option container.
    pub fn bind_group_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let test_id_guard = TestIdBindingGuard::acquire(&self.test_id_bindings, tid);
        let axis = axis_for_orientation(self.orientation);
        view.role(AccessibilityRole::Radiogroup)
            .test_id(tid)
            .accessibility_orientation(move || {
                test_id_guard.mark_mounted();
                axis
            })
    }

    /// Binds a custom option button view with `Option` role, label, reactive
    /// `selected` state, `on_press`, and `RovingFocus` registration.
    pub fn bind_option<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let label = label.into();
        let node = element_ref();
        let get_state = Arc::clone(&self.get);
        let key_state = key.clone();
        let get_current = Arc::clone(&self.get);
        let key_current = key.clone();
        let this_press = self.clone();
        let key_press = key.clone();

        let member = self.roving.register(
            key,
            node,
            RovingItemOptions::new()
                .current(move || get_current().as_deref() == Some(&key_current)),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Option)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                selected: get_state().as_deref() == Some(&key_state),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this_press.select(&key_press);
            });

        member.bind(bound)
    }

    /// Binds a custom option item view and attaches the derived `<testId>.<key>` selector
    /// for dual-track `nsh test --attach` workflows (`id:<testId>.<key>`).
    pub fn bind_option_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let item_tid = format!("{}.{key}", self.effective_test_id());
        self.bind_option(view, key, label).test_id(&item_tid)
    }
}

/// Mounts a [`SelectParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_select_parts(config: SelectPartsConfig) -> SelectParts {
    let part_id = config.id.clone();
    let revealer_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let items_state = Arc::clone(&config.items);
    let items_act = Arc::clone(&config.items);
    let get_state = Arc::clone(&config.get);
    let get_val = Arc::clone(&config.get);
    let set_act = Arc::clone(&config.on_select);
    let set_args_act = config.on_select_args.clone();
    let set_ui = Arc::clone(&config.on_select);
    let before_act = config.on_before_set.clone();
    let before_ui = config.on_before_set.clone();
    let extra_state = config.extra_state_fn.clone();
    let closed = config.closed;

    let test_id_bindings = new_test_id_slot();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new("select")
            .id(config.id)
            .test_id_fn(test_id_provider(&test_id_bindings))
            .label(config.label)
            .closed(closed)
            .auto_observe(true)
            .controlled_keys(["value"])
            .items_fn(move || items_state())
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                let val = get_state().map_or(Value::Null, Value::String);
                map.insert("value".to_string(), val);
                map
            });

        desc = if let Some(args_handler) = set_args_act {
            desc.action_with_context("setValue", move |ctx, args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string option value".to_string());
                };
                let resolved = if closed {
                    let live = items_act();
                    match validate_closed_item(&live, raw) {
                        Ok(canonical) => canonical,
                        Err(err) => return err,
                    }
                } else {
                    raw.to_string()
                };
                if let Some(ref hook) = before_act
                    && !hook(&resolved)
                {
                    return ActionOutcome::Canceled;
                }
                let mut normalized = Vec::with_capacity(args.len());
                normalized.push(Value::String(resolved));
                normalized.extend(args.iter().skip(1).cloned());
                args_handler(ctx, &normalized)
            })
        } else {
            desc.action("setValue", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string option value".to_string());
                };
                let resolved = if closed {
                    let live = items_act();
                    match validate_closed_item(&live, raw) {
                        Ok(canonical) => canonical,
                        Err(err) => return err,
                    }
                } else {
                    raw.to_string()
                };
                if let Some(ref hook) = before_act
                    && !hook(&resolved)
                {
                    return ActionOutcome::Canceled;
                }
                outcome_from_result(set_act(&resolved))
            })
        };

        if let Some(clear_cb) = config.on_clear {
            desc = desc.action("clearSelection", move |_| outcome_from_result(clear_cb()));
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
        for (value, stub) in config.off_page {
            with_agent_scope(
                AgentScope::new().reveal_by(revealer_id.clone(), value),
                || {
                    let _ = crate::agent::declare_agent_off_page(stub);
                },
            );
        }
        h
    });

    let roving = RovingFocus::new(config.roving_options);
    provide_roving_focus(roving.clone());

    let parts = SelectParts {
        id: part_id.clone(),
        custom_test_id: None,
        handle,
        roving,
        orientation: config.roving_options.orientation,
        get: get_val,
        on_select: set_ui,
        on_before_set: before_ui,
        test_id_bindings,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
