use super::*;

// ============================================================================
// 7. ButtonParts (`use_button_parts`)
// ============================================================================

/// Configuration for [`use_button_parts`].
#[derive(Clone)]
pub struct ButtonPartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub confirm: Option<String>,
    pub auto_observe: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    on_press: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    on_press_args: Option<ContextActionRunner>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    pending_fn: Option<BoolPredicate>,
    error_fn: Option<StringOptGetter>,
}

impl ButtonPartsConfig {
    /// Creates a button parts config from an infallible/fallible press closure.
    pub fn new<F>(id: impl Into<String>, label: impl Into<String>, on_press: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "button".to_string(),
            confirm: None,
            auto_observe: true,
            section: None,
            reveal_by: None,
            on_press: Some(Arc::new(on_press)),
            on_press_args: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            pending_fn: None,
            error_fn: None,
        }
    }

    /// Creates a button parts config whose Agent `"press"` action accepts optional
    /// arguments and full [`ActionContext`] (e.g. confirm-gated governance actions).
    pub fn with_args<F, O>(id: impl Into<String>, label: impl Into<String>, on_press: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "button".to_string(),
            confirm: None,
            auto_observe: true,
            section: None,
            reveal_by: None,
            on_press: None,
            on_press_args: Some(Arc::new(move |ctx, args| on_press(ctx, args).into())),
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            pending_fn: None,
            error_fn: None,
        }
    }

    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn auto_observe(mut self, auto_observe: bool) -> Self {
        self.auto_observe = auto_observe;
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

    pub fn on_ui_press<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_press = Some(Arc::new(f));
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
}

/// Composed headless button controller uniting `AccessibilityRole::Button`,
/// `on_press`, confirmation guardrails, and `AgentRegistry` execution.
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone)]
pub struct ButtonParts {
    id: String,
    handle: Option<AgentControlHandle>,
    label: String,
    on_press: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    disabled_fn: Option<BoolPredicate>,
    test_id_attached: Arc<AtomicBool>,
}

impl ButtonParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    /// Invokes the button from UI interaction under `ChangeSource::Pointer`.
    pub fn press(&self) -> Result<(), String> {
        with_agent_source(AgentChangeSource::Pointer, || {
            if let Some(ref cb) = self.on_press {
                cb()?;
            }
            if let Some(ref h) = self.handle {
                h.emit_commit();
            }
            Ok(())
        })
    }

    /// Attaches `Button` role, label, disabled state, and `on_press` onto `view`.
    pub fn bind_trigger<V: Accessible + Interactive>(&self, view: V) -> V {
        self.test_id_attached.store(true, Ordering::Relaxed);
        let disabled_fn = self.disabled_fn.clone();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(SharedString::from(self.label.clone()))
            .test_id(&self.id)
            .accessibility_state(move || AccessibilityState {
                disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this.press();
            })
    }
}

/// Mounts a [`ButtonParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_button_parts(config: ButtonPartsConfig) -> ButtonParts {
    let part_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let extra_state = config.extra_state_fn.clone();
    let on_press_agent = config.on_press.clone();
    let on_press_args = config.on_press_args.clone();
    let on_press_ui = config.on_press;
    let disabled_ui = config.disabled_fn.clone();
    let label = config.label.clone();

    let test_id_attached = Arc::new(AtomicBool::new(false));
    let test_id_flag = Arc::clone(&test_id_attached);
    let test_id_val = part_id.clone();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new(config.component)
            .id(config.id)
            .test_id_fn(move || {
                test_id_flag
                    .load(Ordering::Relaxed)
                    .then(|| test_id_val.clone())
            })
            .label(config.label)
            .auto_observe(config.auto_observe);

        if let Some(es) = extra_state {
            desc = desc.state_fn(move || es());
        }
        desc = if let Some(args_cb) = on_press_args {
            desc.action_with_context("press", move |ctx, args| args_cb(ctx, args))
        } else if let Some(press_cb) = on_press_agent {
            desc.action_with_context("press", move |ctx, _| {
                let outcome = outcome_from_result(press_cb());
                if matches!(outcome, ActionOutcome::Ok) {
                    ctx.emit_commit();
                }
                outcome
            })
        } else {
            desc.action_with_context("press", |ctx, _| {
                ctx.emit_commit();
                ActionOutcome::Ok
            })
        };

        if let Some(prompt) = config.confirm {
            desc = desc.confirm(prompt);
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
        register_control(desc)
    });

    let parts = ButtonParts {
        id: part_id.clone(),
        handle,
        label,
        on_press: on_press_ui,
        disabled_fn: disabled_ui,
        test_id_attached,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
