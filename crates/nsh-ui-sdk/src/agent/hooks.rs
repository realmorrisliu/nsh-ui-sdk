//! Ergonomic high-level registration hooks and cold-start off-page declarations.

use nsh_core::prelude::{Signal, cleanup};
use nsh_ui_agent::{
    ActionOutcome, AgentChoice, AgentRegistry, ComponentDescriptor, OffPageDescriptor,
};

use super::{
    AgentControlHandle, MappedSignalControl, SignalControl, current_agent_scope, register_control,
    register_mapped_signal_control, register_signal_control, use_agent_registry,
};

/// Registers an [`AgentChoice`] selection signal (e.g. `tabs`, `select`, `combobox`)
/// on the ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_choice<T: AgentChoice>(
    component: impl Into<String>,
    label: impl Into<String>,
    signal: Signal<T>,
) -> Option<AgentControlHandle> {
    register_mapped_signal_control(
        MappedSignalControl::from_choice(component, "value", signal).label(label),
    )
}

/// Registers a boolean toggle signal (`component: "switch"`, `checked` / `setChecked`)
/// on the ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_switch(
    label: impl Into<String>,
    signal: Signal<bool>,
) -> Option<AgentControlHandle> {
    register_signal_control(SignalControl::new("switch", "checked", signal).label(label))
}

/// Registers a text input signal (`component: "input"`, `value` / `setValue`)
/// on the ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_input(
    label: impl Into<String>,
    signal: Signal<String>,
) -> Option<AgentControlHandle> {
    register_signal_control(SignalControl::new("input", "value", signal).label(label))
}

/// Registers a stateless trigger control (`component: "button"`, `press` action)
/// on the ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_action<F, O>(label: impl Into<String>, on_press: F) -> Option<AgentControlHandle>
where
    F: Fn() -> O + Send + Sync + 'static,
    O: Into<ActionOutcome>,
{
    register_control(
        ComponentDescriptor::new("button")
            .label(label)
            .action("press", move |_| on_press().into()),
    )
}

/// Registers a secret text input (`component: "input"`, `secret: true`) on the
/// ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_input_secret(
    label: impl Into<String>,
    signal: Signal<String>,
) -> Option<AgentControlHandle> {
    register_signal_control(
        SignalControl::new("input", "value", signal)
            .label(label)
            .secret(true),
    )
}

/// Declares a cold-start `offPage: true` stub in the ambient [`AgentRegistry`]
/// inheriting [`current_agent_scope`] and binding its guard to `Owner::cleanup`.
///
/// Use this inside parent views/containers before a conditional modal, sheet,
/// or inactive tab child has mounted for the first time.
pub fn declare_agent_off_page(descriptor: OffPageDescriptor) -> Option<AgentControlHandle> {
    let registry = use_agent_registry()?;
    Some(declare_agent_off_page_in(&registry, descriptor))
}

/// Declares a cold-start `offPage: true` stub in an explicit `registry`,
/// inheriting [`current_agent_scope`] and binding its guard to `Owner::cleanup`.
pub fn declare_agent_off_page_in(
    registry: &AgentRegistry,
    mut descriptor: OffPageDescriptor,
) -> AgentControlHandle {
    let ambient = current_agent_scope();
    descriptor.scope = ambient.merge(&descriptor.scope);
    let guard = registry.declare_off_page(descriptor);
    let handle = AgentControlHandle {
        registry: registry.clone(),
        ref_id: guard.ref_id().to_string(),
        id: guard.id().to_string(),
        token: guard.registration_token(),
    };
    cleanup(move || drop(guard));
    handle
}

/// One-line cold-start declaration for any closed-option [`AgentChoice`] enum
/// inside the active [`AgentScope`].
pub fn declare_agent_choice_off_page<T: AgentChoice>(
    component: impl Into<String>,
    id: impl Into<String>,
    label: impl Into<String>,
) -> Option<AgentControlHandle> {
    declare_agent_off_page(
        OffPageDescriptor::new(component)
            .id(id)
            .label(label)
            .closed(true)
            .items(T::agent_items()),
    )
}
