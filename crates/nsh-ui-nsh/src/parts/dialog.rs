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

/// Composed headless dialog/drawer controller uniting `use_agent_disclosure_layer`,
/// `AgentLayerStack`, `FocusScopeHandle`, trigger/backdrop/content/close bindings,
/// and cold-start `offPage` declarations.
#[derive(Clone)]
pub struct DialogParts {
    id: String,
    handle: Option<AgentControlHandle>,
    open: Signal<bool>,
    on_set_open: Arc<dyn Fn(bool) + Send + Sync>,
    trigger_ref: Arc<Mutex<Option<ElementRef>>>,
    container_ref: Arc<Mutex<Option<ElementRef>>>,
    trap_focus: bool,
    restore_focus: bool,
    close_on_backdrop: bool,
}

impl DialogParts {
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

    /// Binds the trigger element that opens/toggles the dialog (`has_popup: true`, `expanded`).
    pub fn bind_trigger<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let open_sig = self.open;
        let trigger_ref = self.trigger_ref();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .element_ref(&trigger_ref)
            .accessibility_state(move || AccessibilityState {
                expanded: Some(open_sig.try_get().unwrap_or(false)),
                has_popup: true,
                ..Default::default()
            })
            .on_press(move || this.toggle())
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

/// Mounts a [`DialogParts`] controller (calling `use_agent_disclosure_layer`)
/// on the ambient [`AgentRegistry`], active `AgentLayerStack`, and active `Owner`.
pub fn use_dialog_parts(config: DialogPartsConfig) -> DialogParts {
    let mut layer_opts = AgentDisclosureLayerOptions::new()
        .component(config.component)
        .trap_focus(config.trap_focus)
        .restore_focus(config.restore_focus)
        .close_on_escape(config.close_on_escape)
        .close_on_backdrop(config.close_on_backdrop);
    if let Some(ref section) = config.section {
        layer_opts = layer_opts.section(section.clone());
    }

    let on_set = Arc::clone(&config.on_set_open);
    let id = config.id.clone();
    let label = config.label;
    let open = config.open;
    let off_page = config.off_page;

    let handle = if let Some((revealer, val)) = config.reveal_by {
        let scope = scope_for(config.section.as_deref(), Some(&(revealer, val)));
        with_agent_scope(scope, move || {
            mount_disclosure_layer(
                id,
                label,
                open,
                move |next| on_set(next),
                off_page,
                layer_opts,
            )
        })
    } else {
        mount_disclosure_layer(
            id,
            label,
            open,
            move |next| on_set(next),
            off_page,
            layer_opts,
        )
    };

    let parts = DialogParts {
        id: config.id.clone(),
        handle,
        open: config.open,
        on_set_open: config.on_set_open,
        trigger_ref: Arc::new(Mutex::new(None)),
        container_ref: Arc::new(Mutex::new(None)),
        trap_focus: config.trap_focus,
        restore_focus: config.restore_focus,
        close_on_backdrop: config.close_on_backdrop,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}
