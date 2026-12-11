use super::*;

// ============================================================================
// 5. ListParts (`use_list_parts`)
// ============================================================================

/// Configuration for [`use_list_parts`].
#[derive(Clone)]
pub struct ListPartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    pub closed: bool,
    items: ItemsProvider,
    selected_fn: Option<StringOptGetter>,
    on_select: StringSetter,
    on_open: Option<StringSetter>,
    text_fn: Option<TextProvider>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    pub roving_options: RovingFocusOptions,
}

impl ListPartsConfig {
    pub fn new<IF, OS>(
        id: impl Into<String>,
        label: impl Into<String>,
        items_fn: IF,
        on_select: OS,
    ) -> Self
    where
        IF: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
        OS: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            closed: true,
            items: Arc::new(items_fn),
            selected_fn: None,
            on_select: Arc::new(on_select),
            on_open: None,
            text_fn: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            roving_options: RovingFocusOptions::new()
                .orientation(RovingOrientation::Vertical)
                .looping(false)
                .activation(RovingActivation::Manual),
        }
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    pub fn orientation(mut self, orientation: RovingOrientation) -> Self {
        self.roving_options = self.roving_options.orientation(orientation);
        self
    }

    pub fn roving_options(mut self, opts: RovingFocusOptions) -> Self {
        self.roving_options = opts;
        self
    }

    pub fn selected_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.selected_fn = Some(Arc::new(f));
        self
    }

    pub fn on_open<F>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_open = Some(Arc::new(f));
        self
    }

    pub fn text_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<String> + Send + Sync + 'static,
    {
        self.text_fn = Some(Arc::new(f));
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
}

/// Composed headless list controller binding custom list item views to
/// `RovingFocus`, accessibility props, and `AgentRegistry`.
#[derive(Clone)]
pub struct ListParts {
    id: String,
    custom_test_id: Option<String>,
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    orientation: RovingOrientation,
    selected_fn: Option<StringOptGetter>,
    on_select: StringSetter,
    on_open: Option<StringSetter>,
    test_id_bindings: TestIdBindingSlot,
}

impl ListParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Overrides the shared `test_id` used by [`Self::bind_list_with_test_id`]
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

    pub fn selected(&self) -> Option<String> {
        self.selected_fn.as_ref().and_then(|f| f())
    }

    pub fn select(&self, key: &str) -> Result<(), String> {
        let prev = self
            .selected_fn
            .as_ref()
            .and_then(|f| untracked(|| f()))
            .map_or(Value::Null, Value::String);
        with_agent_source(AgentChangeSource::Pointer, || (self.on_select)(key))?;
        let next = self
            .selected_fn
            .as_ref()
            .and_then(|f| untracked(|| f()))
            .map_or(Value::Null, Value::String);
        emit_user_diff(&self.handle, "value", prev, next);
        Ok(())
    }

    pub fn open(&self, key: &str) -> Result<(), String> {
        if let Some(ref open_cb) = self.on_open {
            with_agent_source(AgentChangeSource::Pointer, || open_cb(key))
        } else {
            self.select(key)
        }
    }

    /// Attaches list ARIA role and orientation to a list container (including `ListElement`).
    pub fn bind_list<V: Accessible>(&self, view: V) -> V {
        view.role(AccessibilityRole::List)
            .accessibility_orientation(axis_for_orientation(self.orientation))
    }

    /// Attaches list ARIA role, shared `test_id` (defaulting to [`Self::id`]), and orientation to an interactive list container.
    pub fn bind_list_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let test_id_guard = TestIdBindingGuard::acquire(&self.test_id_bindings, tid);
        let axis = axis_for_orientation(self.orientation);
        view.role(AccessibilityRole::List)
            .test_id(tid)
            .accessibility_orientation(move || {
                test_id_guard.mark_mounted();
                axis
            })
    }

    /// Binds a list row item view with `Option` role, label, reactive `selected`
    /// state, `on_press` (`open` if configured, otherwise `select`), and `RovingFocus`.
    pub fn bind_item<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let label = label.into();
        let node = element_ref();
        let sel_state = self.selected_fn.clone();
        let key_state = key.clone();
        let sel_current = self.selected_fn.clone();
        let key_current = key.clone();
        let this_press = self.clone();
        let key_press = key.clone();

        let member = self.roving.register(
            key,
            node,
            RovingItemOptions::new().current(move || {
                sel_current.as_ref().and_then(|f| f()).as_deref() == Some(&key_current)
            }),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Option)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                selected: sel_state.as_ref().and_then(|f| f()).as_deref() == Some(&key_state),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this_press.open(&key_press);
            });

        member.bind(bound)
    }

    /// Binds a list row item view and attaches the derived `<testId>.<key>` selector
    /// for dual-track `nsh test --attach` workflows (`id:<testId>.<key>`).
    pub fn bind_item_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let item_tid = format!("{}.{key}", self.effective_test_id());
        self.bind_item(view, key, label).test_id(&item_tid)
    }
}

/// Mounts a [`ListParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_list_parts(config: ListPartsConfig) -> ListParts {
    let part_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let items_state = Arc::clone(&config.items);
    let items_act = Arc::clone(&config.items);
    let items_open = Arc::clone(&config.items);
    let sel_state = config.selected_fn.clone();
    let sel_ui = config.selected_fn.clone();
    let extra_state = config.extra_state_fn.clone();
    let select_act = Arc::clone(&config.on_select);
    let select_ui = Arc::clone(&config.on_select);
    let on_open_act = config.on_open.clone();
    let on_open_ui = config.on_open.clone();
    let closed = config.closed;

    let test_id_bindings = new_test_id_slot();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new("list")
            .id(config.id)
            .test_id_fn(test_id_provider(&test_id_bindings))
            .label(config.label)
            .closed(closed)
            .auto_observe(true)
            .items_fn(move || items_state())
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                if let Some(ref sf) = sel_state {
                    let val = sf().map_or(Value::Null, Value::String);
                    map.insert("value".to_string(), val);
                }
                map
            })
            .action("select", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected item value string".to_string());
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
                outcome_from_result(select_act(&resolved))
            });

        if config.selected_fn.is_some() {
            desc = desc.controlled_keys(["value"]);
        }
        if let Some(tf) = config.text_fn {
            desc = desc.text_fn(move || tf());
        }
        if let Some(open_cb) = on_open_act {
            desc = desc.action("open", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected item value string".to_string());
                };
                let resolved = if closed {
                    let live = items_open();
                    match validate_closed_item(&live, raw) {
                        Ok(canonical) => canonical,
                        Err(err) => return err,
                    }
                } else {
                    raw.to_string()
                };
                outcome_from_result(open_cb(&resolved))
            });
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }

        register_control(desc)
    });

    let roving = RovingFocus::new(config.roving_options);
    provide_roving_focus(roving.clone());

    let parts = ListParts {
        id: part_id.clone(),
        custom_test_id: None,
        handle,
        roving,
        orientation: config.roving_options.orientation,
        selected_fn: sel_ui,
        on_select: select_ui,
        on_open: on_open_ui,
        test_id_bindings,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
