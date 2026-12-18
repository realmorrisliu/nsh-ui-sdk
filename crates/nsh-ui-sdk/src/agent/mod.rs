//! Ambient [`AgentRegistry`], nested [`AgentScope`], and `Owner`-bound control
//! registration helpers for `nsh-core 0.7.2` applications.

use nsh_core::element::create_root;
use nsh_core::prelude::{cleanup, provide_context, use_context};
use nsh_ui_agent::{
    AgentRegistry, AgentRevealBinding, AgentScopeMeta, ChangeSource, ComponentDescriptor,
    current_change_source,
};
use serde_json::Value;

/// Ergonomic builder for [`AgentScopeMeta`].
///
/// Pass either `AgentScope` or `AgentScopeMeta` directly to
/// [`with_agent_scope`] or [`provide_agent_scope`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentScope {
    meta: AgentScopeMeta,
}

impl AgentScope {
    /// Creates an empty scope metadata builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a scope with a hierarchical `section` label.
    pub fn section(section: impl Into<String>) -> Self {
        Self::new().with_section(section)
    }

    /// Sets the `section` label (nested scopes join with `" > "`).
    pub fn with_section(mut self, section: impl Into<String>) -> Self {
        self.meta.section = Some(section.into());
        self
    }

    /// Sets optional `row` metadata for disambiguating repeated controls across rows.
    pub fn row(mut self, row: impl Into<String>) -> Self {
        self.meta.row = Some(row.into());
        self
    }

    /// Marks descendants as `secret` (redacted as `"[redacted]"`).
    pub fn secret(mut self, secret: bool) -> Self {
        self.meta.secret = Some(secret);
        self
    }

    /// Marks descendants as `hidden` (omitted from snapshot/query/act/observe).
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.meta.hidden = Some(hidden);
        self
    }

    /// Marks descendants as requiring explicit confirmation in `act()`.
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.meta.confirm = Some(prompt.into());
        self
    }

    /// Appends a revealer link so unmounted descendants are retained as `offPage: true`.
    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        let binding = AgentRevealBinding::new(revealer, value);
        self.meta = self.meta.merge(&AgentScopeMeta {
            reveal: Some(binding),
            ..Default::default()
        });
        self
    }

    /// Appends a revealer link with an explicit action override (e.g. `"setOpen"`).
    pub fn reveal_by_with_action(
        mut self,
        revealer: impl Into<String>,
        value: impl Into<Value>,
        action: impl Into<String>,
    ) -> Self {
        let binding = AgentRevealBinding::new(revealer, value).with_action(action);
        self.meta = self.meta.merge(&AgentScopeMeta {
            reveal: Some(binding),
            ..Default::default()
        });
        self
    }

    /// Converts this builder into [`AgentScopeMeta`].
    pub fn into_meta(self) -> AgentScopeMeta {
        self.meta
    }
}

impl From<AgentScope> for AgentScopeMeta {
    fn from(scope: AgentScope) -> Self {
        scope.meta
    }
}

/// Provides an [`AgentRegistry`] in `nsh-core`'s ambient context for the current
/// owner and its descendants.
pub fn provide_agent_registry(registry: AgentRegistry) {
    provide_context(registry);
}

/// Looks up the nearest [`AgentRegistry`] provided above the current owner.
pub fn use_agent_registry() -> Option<AgentRegistry> {
    use_context::<AgentRegistry>()
}

/// Ensures an ambient [`AgentRegistry`] and [`crate::AgentLayerStack`] exist on
/// the current root owner, reusing an already-provided registry (e.g. inside
/// [`AgentCoreHarness`](crate::AgentCoreHarness)) or creating and providing a
/// fresh [`AgentRegistry::new()`].
pub fn use_agent_root() -> AgentRegistry {
    let registry = use_agent_registry().unwrap_or_else(|| {
        let fresh = AgentRegistry::new();
        provide_agent_registry(fresh.clone());
        fresh
    });
    let _ = crate::behaviors::provide_layer_stack();
    registry
}

/// Returns the effective [`AgentScopeMeta`] inherited at the current owner.
pub fn current_agent_scope() -> AgentScopeMeta {
    use_context::<AgentScopeMeta>().unwrap_or_default()
}

/// Merges `meta` with the enclosing [`current_agent_scope`] and provides the
/// resulting [`AgentScopeMeta`] on the current owner for its descendants.
///
/// Use this at the top of a `#[component]` when the entire component forms a
/// semantic section or reveal boundary. For inline lexical boundaries inside a
/// single component, prefer [`with_agent_scope`].
pub fn provide_agent_scope(meta: impl Into<AgentScopeMeta>) -> AgentScopeMeta {
    let merged = current_agent_scope().merge(&meta.into());
    provide_context(merged.clone());
    merged
}

/// Executes `f` inside a nested child reactive owner carrying `meta` merged onto
/// the enclosing [`current_agent_scope`].
///
/// - `section` strings are joined with `" > "`.
/// - `secret`, `hidden`, and `confirm` inherit from parent scopes unless
///   overridden.
/// - `reveal` / `reveals` chains append from outermost to innermost.
/// - Sibling code outside `f` keeps the parent scope untouched.
/// - The child owner is automatically disposed when the enclosing owner
///   disposes, so any controls registered inside `f` tear down cleanly.
pub fn with_agent_scope<R>(meta: impl Into<AgentScopeMeta>, f: impl FnOnce() -> R) -> R {
    let merged = current_agent_scope().merge(&meta.into());
    let (child_owner, result) = create_root(move || {
        provide_context(merged);
        f()
    });
    cleanup(move || child_owner.dispose());
    result
}

/// Lightweight, clonable handle to a control registered on the current reactive
/// owner.
///
/// Unlike [`nsh_ui_agent::RegistrationGuard`], cloning this handle into event
/// listeners never extends the registration's lifetime: teardown is owned
/// strictly by `nsh_core::element::cleanup` on the registering owner.
#[derive(Clone, Debug)]
pub struct AgentControlHandle {
    pub(crate) registry: AgentRegistry,
    pub(crate) ref_id: String,
    pub(crate) id: String,
    pub(crate) token: u64,
}

impl AgentControlHandle {
    /// Returns the component's stable runtime `ref` (e.g. `"c1"`).
    pub fn ref_id(&self) -> &str {
        &self.ref_id
    }

    /// Returns the component's internal instance `id`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the underlying [`AgentRegistry`].
    pub fn registry(&self) -> &AgentRegistry {
        &self.registry
    }

    /// Returns `true` if this handle's original registration is still live (not unmounted or replaced).
    pub(crate) fn is_live(&self) -> bool {
        self.registry.is_registration_live(&self.id, self.token)
    }

    /// Emits a state transition event ONLY if this handle's original registration is still live.
    pub(crate) fn emit_change_if_live(
        &self,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
    ) {
        self.registry.emit_change_for_registration(
            &self.id, self.token, key, value, previous, reason, source,
        );
    }

    /// Emits a state transition event for this control to `observe()` listeners.
    pub fn emit_change(
        &self,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
    ) {
        self.registry
            .emit_change(&self.id, key, value, previous, reason, source);
    }

    /// Emits a state transition event using [`current_change_source`] if inside
    /// `act()`, falling back to `default_source` otherwise.
    pub fn emit_change_auto(
        &self,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        default_source: ChangeSource,
    ) {
        let source = current_change_source().unwrap_or(default_source);
        self.registry
            .emit_change(&self.id, key, value, previous, reason, source);
    }

    /// Records a commit event on this control for post-action settle verification.
    pub fn emit_commit(&self) {
        self.registry.emit_commit(&self.id);
    }
}

/// Registers a [`ComponentDescriptor`] with the ambient [`AgentRegistry`],
/// automatically inheriting [`current_agent_scope`] and binding its
/// [`nsh_ui_agent::RegistrationGuard`] to the current owner's `cleanup`.
///
/// Returns `None` if no [`AgentRegistry`] has been provided in context.
pub fn register_control(descriptor: ComponentDescriptor) -> Option<AgentControlHandle> {
    let registry = use_agent_registry()?;
    Some(register_control_in(&registry, descriptor))
}

#[cfg(feature = "ely")]
pub(crate) fn register_control_raw(descriptor: ComponentDescriptor) -> Option<AgentControlHandle> {
    let registry = use_agent_registry()?;
    let guard = registry.register(descriptor);
    let handle = AgentControlHandle {
        registry,
        ref_id: guard.ref_id().to_string(),
        id: guard.id().to_string(),
        token: guard.registration_token(),
    };
    cleanup(move || drop(guard));
    Some(handle)
}

/// Registers a [`ComponentDescriptor`] with an explicit `registry`, inheriting
/// [`current_agent_scope`] and binding its [`nsh_ui_agent::RegistrationGuard`]
/// to the current owner's `cleanup`.
pub fn register_control_in(
    registry: &AgentRegistry,
    mut descriptor: ComponentDescriptor,
) -> AgentControlHandle {
    let ambient = current_agent_scope();
    descriptor.scope = ambient.merge(&descriptor.scope);
    let guard = registry.register(descriptor);
    let handle = AgentControlHandle {
        registry: registry.clone(),
        ref_id: guard.ref_id().to_string(),
        id: guard.id().to_string(),
        token: guard.registration_token(),
    };
    cleanup(move || drop(guard));
    handle
}

/// Computes the canonical `nsh-agent/0.2` setter action name for a state key
/// (e.g. `"value"` -> `"setValue"`, `"checked"` -> `"setChecked"`,
/// `"open"` -> `"setOpen"`).
pub fn setter_name_for_key(key: &str) -> String {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(3 + key.len());
            out.push_str("set");
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
            out
        }
        None => "setValue".to_string(),
    }
}

mod hooks;
mod signal;

pub use hooks::*;
pub use signal::*;
