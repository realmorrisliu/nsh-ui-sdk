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
    pub open: Signal<bool>,
    on_set_open: Arc<dyn Fn(bool) + Send + Sync>,
    pub off_page: Vec<OffPageDescriptor>,
    pub trap_focus: bool,
    pub restore_focus: bool,
    pub close_on_escape: bool,
    pub close_on_backdrop: bool,
}

impl DialogPartsConfig {
    pub fn new<F>(
        id: impl Into<String>,
        label: impl Into<String>,
        open: Signal<bool>,
        on_set_open: F,
    ) -> Self
    where
        F: Fn(bool) + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "dialog".to_string(),
            section: None,
            reveal_by: None,
            open,
            on_set_open: Arc::new(on_set_open),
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
    custom_test_id: Option<String>,
    handle: Option<AgentControlHandle>,
    open: Signal<bool>,
    on_set_open: Arc<dyn Fn(bool) + Send + Sync>,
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
        untracked(|| self.open.try_get()).unwrap_or(false)
    }

    pub fn set_open(&self, next: bool) {
        let prev = self.is_open();
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(next));
        let after = self.is_open();
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(after));
    }

    pub fn open(&self) {
        self.set_open(true);
    }

    pub fn close(&self) {
        self.set_open(false);
    }

    pub fn toggle(&self) {
        self.set_open(!self.is_open());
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
        let open_sig = self.open;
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
                    expanded: Some(open_sig.try_get().unwrap_or(false)),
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
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, tid);
        self.bind_trigger_inner(view, label, Some(guard))
            .test_id(tid)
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
            self.open,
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
    let id = config.id.clone();
    let label = config.label;
    let open = config.open;
    let off_page = config.off_page;
    let component = config.component;
    let section = config.section.clone();
    let close_on_escape = config.close_on_escape;
    let close_on_backdrop = config.close_on_backdrop;

    let test_id_bindings = new_test_id_slot();
    let test_id_fn_provider = test_id_provider(&test_id_bindings);

    let mount_layer = move || {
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

            let desc = ComponentDescriptor::new(component)
                .id(id.clone())
                .test_id_fn(test_id_fn_provider)
                .label(label)
                .reveals(true)
                .auto_observe(true)
                .controlled_keys(["open"])
                .state_fn(move || {
                    let mut map = BTreeMap::new();
                    if let Some(is_open) = untracked(|| open.try_get()) {
                        map.insert("open".to_string(), Value::Bool(is_open));
                    }
                    map
                })
                .action("setOpen", move |args| {
                    let Some(next) = args.first().and_then(Value::as_bool) else {
                        return ActionOutcome::Error("expected boolean open state".to_string());
                    };
                    setter_set_open(next);
                    ActionOutcome::Ok
                })
                .action("open", move |_| {
                    setter_open(true);
                    ActionOutcome::Ok
                })
                .action("close", move |_| {
                    setter_close(false);
                    ActionOutcome::Ok
                })
                .action("toggle", move |_| {
                    let next = !untracked(|| open.try_get()).unwrap_or(false);
                    setter_toggle(next);
                    ActionOutcome::Ok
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
            layers.register_layer_with_dismissible(
                id.clone(),
                open,
                dismissible,
                move |reason: nsh_ui_behaviors::LayerDismissReason| {
                    let allow = match reason {
                        nsh_ui_behaviors::LayerDismissReason::EscapeKey => close_on_escape,
                        nsh_ui_behaviors::LayerDismissReason::PressOutside => close_on_backdrop,
                    };
                    if allow {
                        setter_dismiss(false);
                    }
                },
            );
        }

        handle
    };

    let handle = if let Some((revealer, val)) = config.reveal_by {
        let scope = scope_for(config.section.as_deref(), Some(&(revealer, val)));
        with_agent_scope(scope, mount_layer)
    } else {
        mount_layer()
    };

    let parts = DialogParts {
        id: config.id.clone(),
        custom_test_id: None,
        handle,
        open: config.open,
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
