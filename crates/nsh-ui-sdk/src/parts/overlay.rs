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
    open_signal: Option<Signal<bool>>,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    disabled_fn: Option<BoolPredicate>,
    off_page: Vec<OffPageDescriptor>,
    pub close_on_escape: bool,
    pub close_on_outside_click: bool,
}

impl PopoverPartsConfig {
    /// Creates a popover config from a getter (`Signal<bool>` or `Fn() -> bool`)
    /// and a setter returning `()` or `Result<(), String>`.
    pub fn new<G, S, R>(
        id: impl Into<String>,
        label: impl Into<String>,
        get_open: G,
        on_set_open: S,
    ) -> Self
    where
        G: IntoBoolGetter,
        S: Fn(bool) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        let (open_signal, get_open) = get_open.into_bool_getter();
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            open_signal,
            get_open,
            on_set_open: Arc::new(move |next| on_set_open(next).into_set_result()),
            disabled_fn: None,
            off_page: Vec::new(),
            close_on_escape: true,
            close_on_outside_click: true,
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        open: Signal<bool>,
    ) -> Self {
        Self::new(id, label, open, move |next| {
            if open.try_set(next) {
                Ok(())
            } else {
                Err("popover signal disposed".to_string())
            }
        })
    }

    pub fn close_on_escape(mut self, close: bool) -> Self {
        self.close_on_escape = close;
        self
    }

    pub fn close_on_outside_click(mut self, close: bool) -> Self {
        self.close_on_outside_click = close;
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
    open_signal: Signal<bool>,
    derived_signal: bool,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    disabled_fn: Option<BoolPredicate>,
    close_on_outside_click: bool,
    handle: Option<AgentControlHandle>,
    test_id_slot: TestIdBindingSlot,
}

impl PopoverParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn is_open(&self) -> bool {
        (self.get_open)()
    }

    pub fn set_open(&self, next: bool) -> Result<(), String> {
        if next && self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let prev = untracked(|| self.is_open());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(next))?;
        let after = untracked(|| self.is_open());
        if self.derived_signal {
            let _ = self.open_signal.try_set(after);
        }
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
        self.set_open(!untracked(|| self.is_open()))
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

    /// Binds a backdrop/scrim view to dismiss the popover when clicked (if `close_on_outside_click`).
    pub fn bind_backdrop<V: Interactive>(&self, view: V) -> V {
        let allow = self.close_on_outside_click;
        let this = self.clone();
        view.on_press(move || {
            if allow {
                let _ = this.close();
            }
        })
    }
}

/// Registers a [`PopoverParts`] controller in the ambient `AgentRegistry`,
/// active [`crate::AgentLayerStack`], and `PartsStore`.
pub fn use_popover_parts(config: PopoverPartsConfig) -> PopoverParts {
    let get = Arc::clone(&config.get_open);
    let set = Arc::clone(&config.on_set_open);
    let (open_signal, derived_signal) = resolve_open_signal(config.open_signal, &get);
    let disabled_fn = config.disabled_fn.clone();
    let close_on_escape = config.close_on_escape;
    let close_on_outside_click = config.close_on_outside_click;
    let test_id_slot = new_test_id_slot();

    let state_get = Arc::clone(&get);
    let state_dis = disabled_fn.clone();
    let open_set = Arc::clone(&set);
    let open_get = Arc::clone(&get);
    let open_dis = disabled_fn.clone();
    let close_set = Arc::clone(&set);
    let close_get = Arc::clone(&get);
    let tog_get = Arc::clone(&get);
    let tog_set = Arc::clone(&set);
    let tog_after = Arc::clone(&get);
    let tog_dis = disabled_fn.clone();

    let desc = ComponentDescriptor::new("popover")
        .id(config.id.clone())
        .label(config.label.clone())
        .reveals(true)
        .test_id_fn(test_id_provider(&test_id_slot))
        .state_fn(move || {
            let mut map = BTreeMap::new();
            map.insert("open".to_string(), Value::Bool(untracked(|| (state_get)())));
            if let Some(df) = &state_dis {
                map.insert("disabled".to_string(), Value::Bool(df()));
            }
            map
        })
        .action("open", move |_| {
            if open_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let res = outcome_from_result((open_set)(true));
            if derived_signal {
                let _ = open_signal.try_set(untracked(|| (open_get)()));
            }
            res
        })
        .action("close", move |_| {
            let res = outcome_from_result((close_set)(false));
            if derived_signal {
                let _ = open_signal.try_set(untracked(|| (close_get)()));
            }
            res
        })
        .action("toggle", move |_| {
            let next = !untracked(|| (tog_get)());
            if next && tog_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let res = outcome_from_result((tog_set)(next));
            if derived_signal {
                let _ = open_signal.try_set(untracked(|| (tog_after)()));
            }
            res
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));
    for mut stub in config.off_page {
        if stub.scope.reveal.is_none() {
            stub = stub.reveal_by(config.id.clone(), true);
        }
        let _ = crate::agent::declare_agent_off_page(stub);
    }

    if let Some(layers) = crate::behaviors::use_layer_stack() {
        let dismissible = close_on_escape || close_on_outside_click;
        let dismiss_set = Arc::clone(&set);
        let layer_get = Arc::clone(&get);
        let dismiss_get = Arc::clone(&get);
        layers.register_layer_with_getter(
            config.id.clone(),
            move || layer_get(),
            dismissible,
            move |reason: nsh_ui_behaviors::LayerDismissReason| {
                let allow = match reason {
                    nsh_ui_behaviors::LayerDismissReason::EscapeKey => close_on_escape,
                    nsh_ui_behaviors::LayerDismissReason::PressOutside => close_on_outside_click,
                };
                if allow {
                    let _ = dismiss_set(false);
                    if derived_signal {
                        let _ = open_signal.try_set(untracked(|| (dismiss_get)()));
                    }
                }
            },
        );
    }

    let parts = PopoverParts {
        id: config.id.clone(),
        label: config.label,
        open_signal,
        derived_signal,
        get_open: get,
        on_set_open: set,
        disabled_fn,
        close_on_outside_click,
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

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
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

    /// Binds a trigger view that opens the tooltip on focus and closes it on blur.
    pub fn bind_trigger<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let on_focus_this = self.clone();
        let on_blur_this = self.clone();
        let disabled_fn = self.disabled_fn.clone();
        let focus_disabled = self.disabled_fn.clone();
        view.accessible(true)
            .focusable(move || !focus_disabled.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || AccessibilityState {
                disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                ..Default::default()
            })
            .on_focus(move || {
                let _ = on_focus_this.open();
            })
            .on_blur(move || {
                let _ = on_blur_this.close();
            })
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
