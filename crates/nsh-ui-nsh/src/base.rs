//! Optional thin `nsh-base 0.7.2` wrappers with built-in Semantic Agent Bridge
//! registration (`feature = "base"`).

use std::sync::Arc;

use nsh_base::{ButtonElement, SwitchElement, button, switch};
use nsh_core::prelude::*;
use nsh_ui_agent::{ActionOutcome, AgentChoice};

use crate::{AgentScope, use_agent_action, use_agent_switch, with_agent_scope};

/// Renders an [`nsh_base::Switch`] paired with ambient [`use_agent_switch`] registration.
pub fn agent_switch(label: impl Into<SharedString>, checked: Signal<bool>) -> SwitchElement {
    let label = label.into();
    use_agent_switch(label.to_string(), checked);
    switch()
        .accessibility_label(Some(label))
        .checked(move || checked.get())
        .on_change(move |next: &bool| {
            checked.set(*next);
        })
}

/// Renders an [`nsh_base::Button`] paired with ambient [`use_agent_action`] registration.
pub fn agent_button<F>(label: impl Into<SharedString>, on_press: F) -> ButtonElement
where
    F: Fn() + Send + Sync + 'static,
{
    let label = label.into();
    let on_press_agent = Arc::new(on_press);
    let on_press_ui = Arc::clone(&on_press_agent);
    use_agent_action(label.to_string(), move || {
        on_press_agent();
        ActionOutcome::Ok
    });
    button()
        .accessibility_label(Some(label))
        .on_press(move || on_press_ui())
}

/// Conditionally renders a tab panel under an [`AgentScope::reveal_by`] boundary so
/// unmounted tab controls automatically retain `offPage: true` snapshots and expand
/// on demand when an agent acts on them.
pub fn agent_tabs_panel<T, F, V>(
    revealer_id: impl Into<String>,
    active: Signal<T>,
    tab: T,
    render: F,
) -> impl IntoElement
where
    T: AgentChoice,
    F: Fn() -> V + 'static,
    V: IntoElement,
{
    let revealer_id = revealer_id.into();
    let wire = tab.to_wire();
    when(
        move || active.get() == tab,
        move || {
            with_agent_scope(
                AgentScope::new().reveal_by(revealer_id.clone(), wire),
                &render,
            )
        },
    )
}
