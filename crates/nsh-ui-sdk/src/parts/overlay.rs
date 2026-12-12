use super::*;

// ============================================================================
// PopoverParts (`use_popover_parts`)
// ============================================================================

/// Configuration for [`use_popover_parts`].
#[derive(Clone)]
pub struct PopoverPartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    disabled_fn: Option<BoolPredicate>,
    off_page: Vec<OffPageDescriptor>,
}

impl PopoverPartsConfig {
    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        open: Signal<bool>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            get_open: Arc::new(move || untracked(|| open.try_get()).unwrap_or(false)),
            on_set_open: Arc::new(move |next| {
                if open.try_set(next) {
                    Ok(())
                } else {
                    Err("popover signal disposed".to_string())
                }
            }),
            disabled_fn: None,
            off_page: Vec::new(),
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

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn off_page(mut self, descriptors: Vec<OffPageDescriptor>) -> Self {
        self.off_page = descriptors;
        self
    }
}

/// Composable headless parts controller for anchored floating popovers.
#[derive(Clone)]
pub struct PopoverParts {
    id: String,
    label: String,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    disabled_fn: Option<BoolPredicate>,
    handle: Option<AgentControlHandle>,
    test_id_slot: TestIdBindingSlot,
}

impl PopoverParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_open(&self) -> bool {
        (self.get_open)()
    }

    pub fn set_open(&self, next: bool) -> Result<(), String> {
        if next && self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let prev = self.is_open();
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(next))?;
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(next));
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

    pub fn with_test_id(&self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.test_id_slot, &test_id.into());
        self.clone()
    }

    pub fn bind_trigger<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let label: SharedString = self.label.clone().into();
        let this = self.clone();
        let state_this = self.clone();
        let disabled_fn = self.disabled_fn.clone();
        let focus_disabled = self.disabled_fn.clone();
        let test_id = effective_test_id_for(&self.test_id_slot, &self.id);
        let guard = Arc::new(TestIdBindingGuard::acquire(&self.test_id_slot, &test_id));
        view.role(AccessibilityRole::Button)
            .label(label)
            .focusable(move || !focus_disabled.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || {
                guard.mark_mounted();
                AccessibilityState {
                    expanded: Some(state_this.is_open()),
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
            .on_press(move || {
                let _ = this.toggle();
            })
    }

    pub fn bind_content<V>(&self, view: V) -> V
    where
        V: Accessible,
    {
        let label: SharedString = self.label.clone().into();
        view.role(AccessibilityRole::Dialog).label(label)
    }
}

/// Registers a [`PopoverParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_popover_parts(config: PopoverPartsConfig) -> PopoverParts {
    let get = Arc::clone(&config.get_open);
    let set = Arc::clone(&config.on_set_open);
    let disabled_fn = config.disabled_fn.clone();
    let test_id_slot = new_test_id_slot();

    let state_get = Arc::clone(&get);
    let state_dis = disabled_fn.clone();
    let open_set = Arc::clone(&set);
    let open_dis = disabled_fn.clone();
    let close_set = Arc::clone(&set);
    let tog_get = Arc::clone(&get);
    let tog_set = Arc::clone(&set);
    let tog_dis = disabled_fn.clone();

    let desc = ComponentDescriptor::new("popover")
        .id(config.id.clone())
        .label(config.label.clone())
        .reveals(true)
        .test_id_fn(test_id_provider(&test_id_slot))
        .state_fn(move || {
            let mut map = BTreeMap::new();
            map.insert("open".to_string(), Value::Bool((state_get)()));
            if let Some(df) = &state_dis {
                map.insert("disabled".to_string(), Value::Bool(df()));
            }
            map
        })
        .action("open", move |_| {
            if open_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            outcome_from_result((open_set)(true))
        })
        .action("close", move |_| outcome_from_result((close_set)(false)))
        .action("toggle", move |_| {
            let next = !(tog_get)();
            if next && tog_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            outcome_from_result((tog_set)(next))
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));
    for mut stub in config.off_page {
        if stub.scope.reveal.is_none() {
            stub = stub.reveal_by(config.id.clone(), true);
        }
        let _ = crate::agent::declare_agent_off_page(stub);
    }

    let parts = PopoverParts {
        id: config.id.clone(),
        label: config.label,
        get_open: get,
        on_set_open: set,
        disabled_fn,
        handle,
        test_id_slot,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}

// ============================================================================
// TooltipParts (`use_tooltip_parts`)
// ============================================================================

/// Configuration for [`use_tooltip_parts`].
#[derive(Clone)]
pub struct TooltipPartsConfig {
    pub id: String,
    pub label: String,
    pub text: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    disabled_fn: Option<BoolPredicate>,
}

impl TooltipPartsConfig {
    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        text: impl Into<String>,
        open: Signal<bool>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            text: text.into(),
            section: None,
            reveal_by: None,
            get_open: Arc::new(move || untracked(|| open.try_get()).unwrap_or(false)),
            on_set_open: Arc::new(move |next| {
                if open.try_set(next) {
                    Ok(())
                } else {
                    Err("tooltip signal disposed".to_string())
                }
            }),
            disabled_fn: None,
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

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }
}

/// Composable headless parts controller for lightweight non-modal tooltip hints.
#[derive(Clone)]
pub struct TooltipParts {
    id: String,
    text: String,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    disabled_fn: Option<BoolPredicate>,
    handle: Option<AgentControlHandle>,
}

impl TooltipParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_open(&self) -> bool {
        (self.get_open)()
    }

    pub fn open(&self) -> Result<(), String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let prev = self.is_open();
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(true))?;
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(true));
        Ok(())
    }

    pub fn close(&self) -> Result<(), String> {
        let prev = self.is_open();
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(false))?;
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(false));
        Ok(())
    }

    pub fn bind_content<V>(&self, view: V) -> V
    where
        V: Accessible,
    {
        // shortcut: nsh-core 0.9.0 AccessibilityRole lacks Tooltip; upgrade to Tooltip when upstream adds it.
        let label: SharedString = self.text.clone().into();
        view.role(AccessibilityRole::Summary).label(label)
    }
}

/// Registers a [`TooltipParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_tooltip_parts(config: TooltipPartsConfig) -> TooltipParts {
    let get = Arc::clone(&config.get_open);
    let set = Arc::clone(&config.on_set_open);
    let disabled_fn = config.disabled_fn.clone();
    let text_for_desc = config.text.clone();

    let state_get = Arc::clone(&get);
    let state_dis = disabled_fn.clone();
    let open_set = Arc::clone(&set);
    let open_dis = disabled_fn.clone();
    let close_set = Arc::clone(&set);

    let desc = ComponentDescriptor::new("tooltip")
        .id(config.id.clone())
        .label(config.label.clone())
        .text(vec![text_for_desc])
        .state_fn(move || {
            let mut map = BTreeMap::new();
            map.insert("open".to_string(), Value::Bool((state_get)()));
            if let Some(df) = &state_dis {
                map.insert("disabled".to_string(), Value::Bool(df()));
            }
            map
        })
        .action("open", move |_| {
            if open_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            outcome_from_result((open_set)(true))
        })
        .action("close", move |_| outcome_from_result((close_set)(false)));

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));

    let parts = TooltipParts {
        id: config.id.clone(),
        text: config.text,
        get_open: get,
        on_set_open: set,
        disabled_fn,
        handle,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}
