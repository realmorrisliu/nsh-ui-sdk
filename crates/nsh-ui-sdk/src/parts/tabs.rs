use super::*;

// ============================================================================
// 1. TabsParts (`use_tabs_parts`)
// ============================================================================

/// Configuration for [`use_tabs_parts`].
#[derive(Clone)]
pub struct TabsPartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    pub closed: bool,
    pub reveals: bool,
    items: ItemsProvider,
    get: StringGetter,
    on_select: StringSetter,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    off_page: Vec<(Value, OffPageDescriptor)>,
    actions: Vec<(String, ActionRunner)>,
    pub roving_options: RovingFocusOptions,
}

impl TabsPartsConfig {
    /// Creates a tabs parts config backed by static items and getter/setter closures.
    pub fn new<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<AgentItem>,
        get: G,
        on_select: S,
    ) -> Self
    where
        G: Fn() -> String + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        let items = Arc::new(items);
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            closed: true,
            reveals: true,
            items: Arc::new(move || (*items).clone()),
            get: Arc::new(get),
            on_select: Arc::new(on_select),
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            off_page: Vec::new(),
            actions: Vec::new(),
            roving_options: RovingFocusOptions::new()
                .orientation(RovingOrientation::Horizontal)
                .looping(true)
                .activation(RovingActivation::Manual),
        }
    }

    /// Creates a tabs parts config bound to an [`AgentChoice`] enum signal and change handler.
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
            move || {
                untracked(|| signal.try_get())
                    .map(|val| val.to_wire().to_string())
                    .unwrap_or_default()
            },
            move |raw| {
                let parsed =
                    T::from_wire(raw).ok_or_else(|| format!("unknown tab option `{raw}`"))?;
                on_select(parsed)
            },
        )
    }

    /// Creates a tabs parts config directly updating an [`AgentChoice`] signal.
    pub fn from_signal_choice<T: AgentChoice>(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<T>,
    ) -> Self {
        Self::from_choice(id, label, signal, move |next| {
            if signal.try_set(next) {
                Ok(())
            } else {
                Err("tab signal disposed".to_string())
            }
        })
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

    pub fn roving_options(mut self, opts: RovingFocusOptions) -> Self {
        self.roving_options = opts;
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

    pub fn action<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.actions
            .push((name.into(), Arc::new(move |args| handler(args).into())));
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

    pub fn off_page_for(mut self, value: impl Into<Value>, desc: OffPageDescriptor) -> Self {
        self.off_page.push((value.into(), desc));
        self
    }
}

/// Composed headless tabs controller binding rendered tab triggers to `RovingFocus`,
/// accessibility props, and `AgentRegistry`.
#[derive(Clone)]
pub struct TabsParts {
    id: String,
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    orientation: RovingOrientation,
    get: StringGetter,
    on_select: StringSetter,
    test_id_bindings: TestIdBindingSlot,
}

impl TabsParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Overrides the shared `test_id` used by [`Self::bind_list_with_test_id`]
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

    pub fn value(&self) -> String {
        (self.get)()
    }

    pub fn is_selected(&self, key: &str) -> bool {
        untracked(|| (self.get)()) == key
    }

    /// Selects a tab from UI interaction under `ChangeSource::User` and notifies observers.
    pub fn select(&self, key: &str) -> Result<(), String> {
        let prev = untracked(|| (self.get)());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_select)(key))?;
        let next = untracked(|| (self.get)());
        emit_user_diff(
            &self.handle,
            "value",
            Value::String(prev),
            Value::String(next),
        );
        Ok(())
    }

    /// Attaches tablist ARIA role and orientation to the tab group container
    /// without overwriting any `ElementRef` already set on `view`.
    pub fn bind_list<V: Accessible>(&self, view: V) -> V {
        view.role(AccessibilityRole::Tablist)
            .accessibility_orientation(axis_for_orientation(self.orientation))
    }

    /// Attaches tablist ARIA role, orientation, and a presence-bound `ElementRef`
    /// under [`Self::id`]. Use [`crate::bind_presence_element`] instead if `view`
    /// already owns an `ElementRef`.
    pub fn bind_list_with_presence<V: Accessible>(&self, view: V) -> V {
        let node = element_ref();
        crate::presence::bind_presence_element(&self.id, node);
        self.bind_list(view).element_ref(&node)
    }

    /// Attaches tablist ARIA role, shared `test_id` (defaulting to [`Self::id`]), and orientation to an interactive tab group container.
    pub fn bind_list_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let test_id_guard = TestIdBindingGuard::acquire(&self.test_id_bindings, &tid);
        let axis = axis_for_orientation(self.orientation);
        view.role(AccessibilityRole::Tablist)
            .test_id(&tid)
            .accessibility_orientation(move || {
                test_id_guard.mark_mounted();
                axis
            })
    }

    /// Binds a custom tab trigger view with `Tab` role, label, reactive `selected` state,
    /// `on_press`, and `RovingFocus` registration.
    pub fn bind_trigger<V: Accessible + Interactive>(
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
            RovingItemOptions::new().current(move || get_current() == key_current),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Tab)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                selected: get_state() == key_state,
                ..Default::default()
            })
            .on_press(move || {
                let _ = this_press.select(&key_press);
            });

        member.bind(bound)
    }

    /// Binds a custom tab trigger view and attaches the derived `<testId>.<key>` selector
    /// for dual-track `nsh test --attach` workflows (`id:<testId>.<key>`).
    pub fn bind_trigger_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let item_tid = format!("{}.{key}", self.effective_test_id());
        self.bind_trigger(view, key, label).test_id(&item_tid)
    }
}

/// Mounts a [`TabsParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_tabs_parts(config: TabsPartsConfig) -> TabsParts {
    let part_id = config.id.clone();
    let revealer_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let items_state = Arc::clone(&config.items);
    let items_act = Arc::clone(&config.items);
    let get_state = Arc::clone(&config.get);
    let get_val = Arc::clone(&config.get);
    let set_act = Arc::clone(&config.on_select);
    let set_ui = Arc::clone(&config.on_select);
    let extra_state = config.extra_state_fn.clone();
    let closed = config.closed;

    let test_id_bindings = new_test_id_slot();

    let handle = with_agent_scope(scope.clone(), || {
        let mut desc = ComponentDescriptor::new("tabs")
            .id(config.id)
            .test_id_fn(test_id_provider(&test_id_bindings))
            .label(config.label)
            .closed(closed)
            .reveals(config.reveals)
            .auto_observe(true)
            .controlled_keys(["value"])
            .items_fn(move || items_state())
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                map.insert("value".to_string(), Value::String(get_state()));
                map
            })
            .action("setValue", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string tab value".to_string());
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
                outcome_from_result(set_act(&resolved))
            });

        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }
        for (name, runner) in config.actions {
            desc = desc.action(name, move |args| runner(args));
        }

        let h = register_control(desc);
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

    let parts = TabsParts {
        id: part_id.clone(),
        handle,
        roving,
        orientation: config.roving_options.orientation,
        get: get_val,
        on_select: set_ui,
        test_id_bindings,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
