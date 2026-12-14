use super::*;

// ============================================================================
// 9. ComboboxParts (`use_combobox_parts`)
// ============================================================================

/// Configuration for [`use_combobox_parts`].
#[derive(Clone)]
pub struct ComboboxPartsConfig {
    pub id: String,
    pub label: String,
    pub closed: bool,
    pub reveals: bool,
    pub confirm: Option<String>,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    items: ItemsProvider,
    get: StringOptGetter,
    on_select: StringSetter,
    on_clear_selection: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    open_fn: Option<BoolGetter>,
    on_open_change: Option<BoolSetter>,
    query_fn: Option<StringGetter>,
    on_query_change: Option<StringSetter>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    pending_fn: Option<BoolPredicate>,
    error_fn: Option<StringOptGetter>,
    off_page: Vec<(Value, OffPageDescriptor)>,
    pub roving_options: RovingFocusOptions,
}

impl ComboboxPartsConfig {
    /// Creates a combobox parts config (default `closed: false`).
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
            closed: false,
            reveals: false,
            confirm: None,
            section: None,
            reveal_by: None,
            items: Arc::new(move || (*items).clone()),
            get: Arc::new(get),
            on_select: Arc::new(on_select),
            on_clear_selection: None,
            open_fn: None,
            on_open_change: None,
            query_fn: None,
            on_query_change: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            pending_fn: None,
            error_fn: None,
            off_page: Vec::new(),
            roving_options: RovingFocusOptions::new()
                .orientation(RovingOrientation::Vertical)
                .looping(true)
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

    pub fn reveals(mut self, reveals: bool) -> Self {
        self.reveals = reveals;
        self
    }

    /// Registers an optional selection-clearing callback (`"clearSelection"` agent action)
    /// so closed combobox controls starting unselected (`None` / `""`) can be cleared and
    /// undone cleanly by `AgentHistory` without requiring an empty-string option.
    pub fn on_clear_selection<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_clear_selection = Some(Arc::new(f));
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

    pub fn open_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.open_fn = Some(Arc::new(f));
        self
    }

    pub fn on_open_change<F>(mut self, f: F) -> Self
    where
        F: Fn(bool) -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_open_change = Some(Arc::new(f));
        self
    }

    pub fn query_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> String + Send + Sync + 'static,
    {
        self.query_fn = Some(Arc::new(f));
        self
    }

    pub fn on_query_change<F>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_query_change = Some(Arc::new(f));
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

    pub fn off_page_for(mut self, value: impl Into<Value>, desc: OffPageDescriptor) -> Self {
        self.off_page.push((value.into(), desc));
        self
    }

    pub fn orientation(mut self, orientation: RovingOrientation) -> Self {
        self.roving_options = self.roving_options.orientation(orientation);
        self
    }
}

/// Composed headless combobox controller binding trigger, listbox, and options to
/// `RovingFocus`, accessibility props, optional `open`/`query` states, and `AgentRegistry`.
#[derive(Clone)]
pub struct ComboboxParts {
    id: String,
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    orientation: RovingOrientation,
    label: String,
    items: ItemsProvider,
    get: StringOptGetter,
    on_select: StringSetter,
    open_fn: Option<BoolGetter>,
    on_open_change: Option<BoolSetter>,
    query_fn: Option<StringGetter>,
    on_query_change: Option<StringSetter>,
    highlighted_key: Signal<Option<String>>,
    trigger_ref: Arc<Mutex<Option<ElementRef>>>,
    list_ref: Arc<Mutex<Option<ElementRef>>>,
    test_id_bindings: TestIdBindingSlot,
}

impl ComboboxParts {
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

    pub fn roving(&self) -> &RovingFocus {
        &self.roving
    }

    pub fn value(&self) -> Option<String> {
        (self.get)()
    }

    pub fn is_open(&self) -> bool {
        self.open_fn.as_ref().is_some_and(|f| f())
    }

    /// Selects a combobox item from UI interaction under `ChangeSource::Pointer`.
    pub fn select(&self, key: &str) -> Result<(), String> {
        if untracked(|| (self.items)())
            .iter()
            .any(|i| i.value == key && i.is_disabled())
        {
            return Err(format!("disabled-option:{key}"));
        }
        let prev = untracked(|| (self.get)()).map_or(Value::Null, Value::String);
        with_agent_source(AgentChangeSource::Pointer, || (self.on_select)(key))?;
        let next = untracked(|| (self.get)()).map_or(Value::Null, Value::String);
        emit_user_diff(&self.handle, "value", prev, next);
        Ok(())
    }

    /// Opens or closes the combobox popup from UI interaction under `ChangeSource::Pointer`.
    pub fn set_open(&self, open: bool) -> Result<(), String> {
        let Some(ref on_open) = self.on_open_change else {
            return Ok(());
        };
        let prev = self.open_fn.as_ref().is_some_and(|f| f());
        with_agent_source(AgentChangeSource::Pointer, || on_open(open))?;
        let next = self.open_fn.as_ref().is_some_and(|f| f());
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(next));
        Ok(())
    }

    pub fn toggle_open(&self) -> Result<(), String> {
        self.set_open(!self.is_open())
    }

    pub fn query(&self) -> String {
        self.query_fn.as_ref().map_or_else(String::new, |f| f())
    }

    /// Updates the combobox search query from UI interaction under `ChangeSource::Pointer`.
    pub fn set_query(&self, query: &str) -> Result<(), String> {
        let Some(ref on_query) = self.on_query_change else {
            return Ok(());
        };
        let prev = untracked(|| self.query());
        with_agent_source(AgentChangeSource::Pointer, || on_query(query))?;
        let next = untracked(|| self.query());
        // Reconcile virtual highlight against the new candidate set.
        let keys = self.candidate_keys();
        if let Some(cur) = untracked(|| self.highlighted_key.try_get()).flatten()
            && !keys.iter().any(|k| k == &cur)
        {
            let _ = self.highlighted_key.try_set(keys.into_iter().next());
        }
        emit_user_diff(
            &self.handle,
            "query",
            Value::String(prev),
            Value::String(next),
        );
        Ok(())
    }

    /// Returns the currently highlighted enabled option key in the combobox listbox (reactive read).
    pub fn highlighted(&self) -> Option<String> {
        let keys = self.candidate_keys_tracked();
        let candidate = self
            .highlighted_key
            .try_get()
            .flatten()
            .or_else(|| self.roving.focused_key())
            .or_else(|| self.roving.active_stop());
        candidate
            .filter(|k| keys.iter().any(|c| c == k))
            .or_else(|| keys.into_iter().next())
    }

    fn candidate_keys_tracked(&self) -> Vec<String> {
        let live_items = (self.items)();
        let is_enabled = |key: &str| {
            live_items
                .iter()
                .any(|i| i.value == key && !i.is_disabled())
        };
        let roving_keys = self.roving.ordered_keys();
        if !roving_keys.is_empty() {
            return roving_keys.into_iter().filter(|k| is_enabled(k)).collect();
        }
        live_items
            .into_iter()
            .filter(|i| !i.is_disabled())
            .map(|i| i.value)
            .collect()
    }

    fn candidate_keys(&self) -> Vec<String> {
        untracked(|| self.candidate_keys_tracked())
    }

    fn move_virtual_highlight(&self, step: crate::roving::RovingStep) -> Option<String> {
        let keys = self.candidate_keys();
        if keys.is_empty() {
            let _ = self.highlighted_key.try_set(None);
            return None;
        }
        let current = untracked(|| self.highlighted());
        let pos = current
            .as_deref()
            .and_then(|cur| keys.iter().position(|k| k == cur));
        let next_idx = match (step, pos) {
            (crate::roving::RovingStep::First, _) | (crate::roving::RovingStep::Next, None) => 0,
            (crate::roving::RovingStep::Last, _) | (crate::roving::RovingStep::Previous, None) => {
                keys.len() - 1
            }
            (crate::roving::RovingStep::Next, Some(i)) => (i + 1) % keys.len(),
            (crate::roving::RovingStep::Previous, Some(i)) => (i + keys.len() - 1) % keys.len(),
        };
        let next = keys[next_idx].clone();
        let _ = self.highlighted_key.try_set(Some(next.clone()));
        Some(next)
    }

    fn is_popup_open_for_input(&self) -> bool {
        self.open_fn.as_ref().is_none_or(|f| untracked(|| f()))
    }

    /// Handles keyboard input on the combobox search input without stealing native focus:
    /// `ArrowDown`/`ArrowUp` open the popup if closed and move virtual highlight,
    /// `Home`/`End` move virtual highlight while open, `Enter` selects the highlighted
    /// enabled option while open, and `Escape` closes the popup.
    pub fn handle_input_key(&self, key: &str) -> bool {
        match key {
            "ArrowDown" | "down" => {
                if !untracked(|| self.is_open()) {
                    let _ = self.set_open(true);
                }
                self.move_virtual_highlight(crate::roving::RovingStep::Next);
                true
            }
            "ArrowUp" | "up" => {
                if !untracked(|| self.is_open()) {
                    let _ = self.set_open(true);
                }
                self.move_virtual_highlight(crate::roving::RovingStep::Previous);
                true
            }
            "Home" | "home" => {
                if !self.is_popup_open_for_input() {
                    return false;
                }
                self.move_virtual_highlight(crate::roving::RovingStep::First);
                true
            }
            "End" | "end" => {
                if !self.is_popup_open_for_input() {
                    return false;
                }
                self.move_virtual_highlight(crate::roving::RovingStep::Last);
                true
            }
            "Enter" | "Return" | "enter" => {
                if !self.is_popup_open_for_input() {
                    return false;
                }
                let keys = self.candidate_keys();
                if let Some(key) =
                    untracked(|| self.highlighted()).filter(|k| keys.iter().any(|c| c == k))
                {
                    let _ = self.select(&key);
                }
                true
            }
            "Escape" | "escape" => {
                let _ = self.set_open(false);
                true
            }
            _ => false,
        }
    }

    /// Binds an [`nsh_core::element::Input`] to combobox query updates and keyboard navigation
    /// (`ArrowDown`/`ArrowUp` highlight movement, `Enter` select highlighted, `Escape` close).
    pub fn bind_input(&self, input: nsh_core::element::Input) -> nsh_core::element::Input {
        let open_fn = self.open_fn.clone();
        let trigger_ref = self.trigger_ref();
        let list_ref = self.list_ref();
        let on_change_this = self.clone();
        let on_key_this = self.clone();
        input
            .accessible(true)
            .role(AccessibilityRole::Combobox)
            .label(SharedString::from(self.label.clone()))
            .element_ref(&trigger_ref)
            .accessibility_controls(Some(list_ref))
            .accessibility_state(move || AccessibilityState {
                has_popup: true,
                expanded: open_fn.as_ref().map(|f| f()),
                ..Default::default()
            })
            .on_change(move |val: &str| {
                let _ = on_change_this.set_query(val);
            })
            .on_key_press(move |key: &str| {
                let _ = on_key_this.handle_input_key(key);
            })
    }

    pub fn trigger_ref(&self) -> ElementRef {
        lazy_element_ref(&self.trigger_ref)
    }

    pub fn list_ref(&self) -> ElementRef {
        lazy_element_ref(&self.list_ref)
    }

    /// Binds the combobox trigger (`Combobox` role, `has_popup`, `expanded`, `controls`).
    fn bind_trigger_inner<V: Accessible + Interactive>(
        &self,
        view: V,
        test_id_guard: Option<TestIdBindingGuard>,
    ) -> V {
        let open_fn = self.open_fn.clone();
        let trigger_ref = self.trigger_ref();
        let list_ref = self.list_ref();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Combobox)
            .label(SharedString::from(self.label.clone()))
            .element_ref(&trigger_ref)
            .accessibility_controls(Some(list_ref))
            .accessibility_state(move || {
                if let Some(ref g) = test_id_guard {
                    g.mark_mounted();
                }
                AccessibilityState {
                    has_popup: true,
                    expanded: open_fn.as_ref().map(|f| f()),
                    ..Default::default()
                }
            })
            .on_press(move || {
                let _ = this.toggle_open();
            })
    }

    /// Binds a combobox trigger view without overwriting any `test_id` already set on `view`.
    pub fn bind_trigger<V: Accessible + Interactive>(&self, view: V) -> V {
        self.bind_trigger_inner(view, None)
    }

    /// Binds a combobox trigger view and attaches the shared `test_id` (defaulting to [`Self::id`])
    /// to both the native element and the semantic snapshot for the element's mounted lifetime.
    pub fn bind_trigger_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, &tid);
        self.bind_trigger_inner(view, Some(guard)).test_id(&tid)
    }

    /// Binds the listbox container (`Listbox` role, orientation, `list_ref`).
    pub fn bind_list<V: Accessible>(&self, view: V) -> V {
        let list_ref = self.list_ref();
        view.accessible(true)
            .role(AccessibilityRole::Listbox)
            .element_ref(&list_ref)
            .accessibility_orientation(axis_for_orientation(self.orientation))
    }

    /// Binds an option item inside the combobox listbox.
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
        let items_state = Arc::clone(&self.items);
        let key_items_state = key.clone();
        let items_disabled = Arc::clone(&self.items);
        let key_disabled = key.clone();
        let get_current = Arc::clone(&self.get);
        let key_current = key.clone();
        let this_press = self.clone();
        let key_press = key.clone();
        let this_act = self.clone();
        let key_act = key.clone();

        let member = self.roving.register(
            key,
            node,
            RovingItemOptions::new()
                .disabled(move || {
                    items_disabled()
                        .iter()
                        .any(|i| i.value == key_disabled && i.is_disabled())
                })
                .current(move || get_current().as_deref() == Some(&key_current))
                .on_activate(move || {
                    let _ = this_act.select(&key_act);
                }),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Option)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                selected: get_state().as_deref() == Some(&key_state),
                disabled: items_state()
                    .iter()
                    .any(|i| i.value == key_items_state && i.is_disabled()),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this_press.select(&key_press);
            });

        member.bind(bound)
    }

    /// Binds a combobox option item view and attaches the derived `<testId>.<key>` selector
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

/// Mounts a [`ComboboxParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_combobox_parts(config: ComboboxPartsConfig) -> ComboboxParts {
    let part_id = config.id.clone();
    let revealer_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let items_state = Arc::clone(&config.items);
    let items_act = Arc::clone(&config.items);
    let items_ui = Arc::clone(&config.items);
    let get_state = Arc::clone(&config.get);
    let get_ui = Arc::clone(&config.get);
    let select_act = Arc::clone(&config.on_select);
    let select_ui = Arc::clone(&config.on_select);
    let open_state = config.open_fn.clone();
    let open_ui = config.open_fn.clone();
    let open_cb_act = config.on_open_change.clone();
    let open_cb_ui = config.on_open_change.clone();
    let query_state = config.query_fn.clone();
    let query_ui = config.query_fn.clone();
    let query_act = config.on_query_change.clone();
    let query_cb_ui = config.on_query_change.clone();
    let extra_state = config.extra_state_fn.clone();
    let closed = config.closed;
    let label = config.label.clone();

    let test_id_bindings = new_test_id_slot();

    let handle = with_agent_scope(scope, || {
        let mut controlled = vec!["value"];
        if open_state.is_some() {
            controlled.push("open");
        }
        if query_state.is_some() {
            controlled.push("query");
        }

        let mut desc = ComponentDescriptor::new("combobox")
            .id(config.id)
            .test_id_fn(test_id_provider(&test_id_bindings))
            .label(config.label)
            .closed(closed)
            .reveals(config.reveals)
            .auto_observe(true)
            .controlled_keys(controlled)
            .items_fn(move || items_state())
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                // Always distinguish unselected (`None` -> `null`) from an explicit
                // empty-string value (`Some("")` -> `""`) so `clearSelection` verification
                // and `AgentHistory` first-selection undo never turn `None` into `Some("")`.
                let val = get_state().map(Value::String).unwrap_or(Value::Null);
                map.insert("value".to_string(), val);
                if let Some(ref of) = open_state {
                    map.insert("open".to_string(), Value::Bool(of()));
                }
                if let Some(ref qf) = query_state {
                    map.insert("query".to_string(), Value::String(qf()));
                }
                map
            })
            .action("setValue", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string combobox value".to_string());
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

        if let Some(open_cb) = open_cb_act {
            desc = desc.action("setOpen", move |args| {
                let Some(open) = args.first().and_then(Value::as_bool) else {
                    return ActionOutcome::Error("expected boolean open state".to_string());
                };
                outcome_from_result(open_cb(open))
            });
        }
        if let Some(q_cb) = query_act {
            let q_clear = Arc::clone(&q_cb);
            desc = desc
                .action("setQuery", move |args| {
                    let Some(q) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected string query".to_string());
                    };
                    outcome_from_result(q_cb(q))
                })
                .action("clear", move |_| outcome_from_result(q_clear("")));
        }

        if let Some(clear_sel_cb) = config.on_clear_selection {
            desc = desc.action("clearSelection", move |_| {
                outcome_from_result(clear_sel_cb())
            });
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

    let parts = ComboboxParts {
        id: part_id.clone(),
        handle,
        roving,
        orientation: config.roving_options.orientation,
        label,
        items: items_ui,
        get: get_ui,
        on_select: select_ui,
        open_fn: open_ui,
        on_open_change: open_cb_ui,
        query_fn: query_ui,
        on_query_change: query_cb_ui,
        highlighted_key: nsh_core::prelude::signal(None),
        trigger_ref: Arc::new(Mutex::new(None)),
        list_ref: Arc::new(Mutex::new(None)),
        test_id_bindings,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
