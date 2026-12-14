use super::*;

// ============================================================================
// 4. DialogParts (`use_dialog_parts`)
// ============================================================================

/// Configuration for [`use_dialog_parts`].
#[derive(Clone)]
pub struct DialogPartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub section: Option<String>,
    reveal_by: Option<(String, Value)>,
    open_signal: Option<Signal<bool>>,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    pub off_page: Vec<OffPageDescriptor>,
    pub trap_focus: bool,
    pub restore_focus: bool,
    pub close_on_escape: bool,
    pub close_on_backdrop: bool,
}

impl DialogPartsConfig {
    /// Creates a dialog config from either a `Signal<bool>` or a closure getter `Fn() -> bool`,
    /// paired with a setter returning `()` or `Result<(), String>`.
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
            component: "dialog".to_string(),
            section: None,
            reveal_by: None,
            open_signal,
            get_open,
            on_set_open: Arc::new(move |next| on_set_open(next).into_set_result()),
            off_page: Vec::new(),
            trap_focus: true,
            restore_focus: true,
            close_on_escape: true,
            close_on_backdrop: true,
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        open: Signal<bool>,
    ) -> Self {
        Self::new(id, label, open, move |next| {
            open.try_set(next);
        })
    }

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

    pub fn off_page(mut self, stubs: Vec<OffPageDescriptor>) -> Self {
        self.off_page = stubs;
        self
    }

    pub fn off_page_stub(mut self, stub: OffPageDescriptor) -> Self {
        self.off_page.push(stub);
        self
    }

    pub fn trap_focus(mut self, trap: bool) -> Self {
        self.trap_focus = trap;
        self
    }

    pub fn restore_focus(mut self, restore: bool) -> Self {
        self.restore_focus = restore;
        self
    }

    pub fn close_on_escape(mut self, close: bool) -> Self {
        self.close_on_escape = close;
        self
    }

    pub fn close_on_backdrop(mut self, close: bool) -> Self {
        self.close_on_backdrop = close;
        self
    }
}

/// Composed headless dialog/drawer controller uniting disclosure layer registration,
/// `AgentLayerStack`, `FocusScopeHandle`, trigger/backdrop/content/close bindings,
/// and cold-start `offPage` declarations.
#[derive(Clone)]
pub struct DialogParts {
    id: String,
    handle: Option<AgentControlHandle>,
    open_signal: Signal<bool>,
    derived_signal: bool,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    trigger_ref: Arc<Mutex<Option<ElementRef>>>,
    container_ref: Arc<Mutex<Option<ElementRef>>>,
    trap_focus: bool,
    restore_focus: bool,
    close_on_backdrop: bool,
    test_id_bindings: TestIdBindingSlot,
}

impl DialogParts {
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

    pub fn is_open(&self) -> bool {
        (self.get_open)()
    }

    pub fn set_open(&self, next: bool) {
        let prev = untracked(|| self.is_open());
        let _ = with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(next));
        let after = untracked(|| self.is_open());
        if self.derived_signal {
            let _ = self.open_signal.try_set(after);
        }
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(after));
    }

    pub fn open(&self) {
        self.set_open(true);
    }

    pub fn close(&self) {
        self.set_open(false);
    }

    pub fn toggle(&self) {
        self.set_open(!untracked(|| self.is_open()));
    }

    /// Returns the attached `ElementRef` for the dialog trigger (for focus restore).
    pub fn trigger_ref(&self) -> ElementRef {
        lazy_element_ref(&self.trigger_ref)
    }

    /// Returns the attached `ElementRef` for the dialog content container.
    pub fn container_ref(&self) -> ElementRef {
        lazy_element_ref(&self.container_ref)
    }

    fn bind_trigger_inner<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
        test_id_guard: Option<TestIdBindingGuard>,
    ) -> V {
        let get_open = Arc::clone(&self.get_open);
        let trigger_ref = self.trigger_ref();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .element_ref(&trigger_ref)
            .accessibility_state(move || {
                if let Some(ref g) = test_id_guard {
                    g.mark_mounted();
                }
                AccessibilityState {
                    expanded: Some(get_open()),
                    has_popup: true,
                    ..Default::default()
                }
            })
            .on_press(move || this.toggle())
    }

    /// Binds the trigger element that opens/toggles the dialog (`has_popup: true`, `expanded`)
    /// without overwriting any `test_id` already set on `view`.
    pub fn bind_trigger<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        self.bind_trigger_inner(view, label, None)
    }

    /// Binds the dialog trigger element and attaches the shared `test_id` (defaulting to [`Self::id`])
    /// to both the native element and the semantic snapshot for the element's mounted lifetime.
    pub fn bind_trigger_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let tid = self.effective_test_id();
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, &tid);
        self.bind_trigger_inner(view, label, Some(guard))
            .test_id(&tid)
    }

    /// Binds a backdrop scrim view to dismiss the dialog when clicked (if `close_on_backdrop`).
    pub fn bind_backdrop<V: Interactive>(&self, view: V) -> V {
        let allow = self.close_on_backdrop;
        let this = self.clone();
        view.on_press(move || {
            if allow {
                this.close();
            }
        })
    }

    /// Binds the dialog content surface, attaching `Region` role, `container_ref`,
    /// and a [`FocusScopeHandle`] provided into context for child focusable controls.
    pub fn bind_content<V: Accessible>(&self, view: V) -> (V, FocusScopeHandle) {
        let container_ref = self.container_ref();
        let restore_target = self.restore_focus.then(|| self.trigger_ref());
        let scope = use_focus_scope(
            self.open_signal,
            container_ref,
            restore_target,
            FocusScopeOptions::new()
                .layer_id(self.id.clone())
                .trap(self.trap_focus)
                .restore_on_close(self.restore_focus),
        );
        provide_focus_scope(scope.clone());
        (
            view.accessible(true)
                .role(AccessibilityRole::Region)
                .element_ref(&container_ref),
            scope,
        )
    }

    /// Binds a dialog close button (`Button` role + label + `on_press` close).
    pub fn bind_close<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .on_press(move || this.close())
    }
}

/// Mounts a [`DialogParts`] controller on the ambient [`AgentRegistry`],
/// active [`crate::AgentLayerStack`], and active `Owner`.
pub fn use_dialog_parts(config: DialogPartsConfig) -> DialogParts {
    let on_set = Arc::clone(&config.on_set_open);
    let get_open = Arc::clone(&config.get_open);
    let (open_signal, derived_signal) = resolve_open_signal(config.open_signal, &get_open);
    let id = config.id.clone();
    let label = config.label;
    let off_page = config.off_page;
    let component = config.component;
    let section = config.section.clone();
    let close_on_escape = config.close_on_escape;
    let close_on_backdrop = config.close_on_backdrop;

    let test_id_bindings = new_test_id_slot();
    let test_id_fn_provider = test_id_provider(&test_id_bindings);

    let mount_layer = {
        let get_open = Arc::clone(&get_open);
        move || {
            let setter = Arc::clone(&on_set);
            let scope_base = match section {
                Some(ref sec) => AgentScope::new().with_section(sec.clone()),
                None => AgentScope::new(),
            };

            let handle = with_agent_scope(scope_base.clone(), || {
                let setter_set_open = Arc::clone(&setter);
                let setter_open = Arc::clone(&setter);
                let setter_close = Arc::clone(&setter);
                let setter_toggle = Arc::clone(&setter);
                let get_state = Arc::clone(&get_open);
                let get_toggle = Arc::clone(&get_open);
                let get_after_set = Arc::clone(&get_open);
                let get_after_open = Arc::clone(&get_open);
                let get_after_close = Arc::clone(&get_open);
                let get_after_toggle = Arc::clone(&get_open);

                let desc = ComponentDescriptor::new(component)
                    .id(id.clone())
                    .test_id_fn(test_id_fn_provider)
                    .label(label)
                    .reveals(true)
                    .auto_observe(true)
                    .controlled_keys(["open"])
                    .state_fn(move || {
                        let mut map = BTreeMap::new();
                        let is_open = untracked(|| get_state());
                        map.insert("open".to_string(), Value::Bool(is_open));
                        map
                    })
                    .action("setOpen", move |args| {
                        let Some(next) = args.first().and_then(Value::as_bool) else {
                            return ActionOutcome::Error("expected boolean open state".to_string());
                        };
                        let res = outcome_from_result(setter_set_open(next));
                        if derived_signal {
                            let _ = open_signal.try_set(untracked(|| get_after_set()));
                        }
                        res
                    })
                    .action("open", move |_| {
                        let res = outcome_from_result(setter_open(true));
                        if derived_signal {
                            let _ = open_signal.try_set(untracked(|| get_after_open()));
                        }
                        res
                    })
                    .action("close", move |_| {
                        let res = outcome_from_result(setter_close(false));
                        if derived_signal {
                            let _ = open_signal.try_set(untracked(|| get_after_close()));
                        }
                        res
                    })
                    .action("toggle", move |_| {
                        let next = !untracked(|| get_toggle());
                        let res = outcome_from_result(setter_toggle(next));
                        if derived_signal {
                            let _ = open_signal.try_set(untracked(|| get_after_toggle()));
                        }
                        res
                    });

                register_control(desc)
            });

            if !off_page.is_empty() {
                with_agent_scope(scope_base.reveal_by(id.clone(), true), || {
                    for stub in off_page {
                        crate::agent::declare_agent_off_page(stub);
                    }
                });
            }

            if let Some(layers) = crate::behaviors::use_layer_stack() {
                let dismissible = close_on_escape || close_on_backdrop;
                let setter_dismiss = Arc::clone(&setter);
                let get_layer = Arc::clone(&get_open);
                let get_after_dismiss = Arc::clone(&get_open);
                layers.register_layer_with_getter(
                    id.clone(),
                    move || get_layer(),
                    dismissible,
                    move |reason: nsh_ui_behaviors::LayerDismissReason| {
                        let allow = match reason {
                            nsh_ui_behaviors::LayerDismissReason::EscapeKey => close_on_escape,
                            nsh_ui_behaviors::LayerDismissReason::PressOutside => close_on_backdrop,
                        };
                        if allow {
                            let _ = setter_dismiss(false);
                            if derived_signal {
                                let _ = open_signal.try_set(untracked(|| get_after_dismiss()));
                            }
                        }
                    },
                );
            }

            handle
        }
    };

    let handle = if let Some((revealer, val)) = config.reveal_by {
        let scope = scope_for(config.section.as_deref(), Some(&(revealer, val)));
        with_agent_scope(scope, mount_layer)
    } else {
        mount_layer()
    };

    let parts = DialogParts {
        id: config.id.clone(),
        handle,
        open_signal,
        derived_signal,
        get_open: config.get_open,
        on_set_open: config.on_set_open,
        trigger_ref: Arc::new(Mutex::new(None)),
        container_ref: Arc::new(Mutex::new(None)),
        trap_focus: config.trap_focus,
        restore_focus: config.restore_focus,
        close_on_backdrop: config.close_on_backdrop,
        test_id_bindings,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}
