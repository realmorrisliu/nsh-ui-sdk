//! Native Shell (`nsh-core 0.7.2`) integration for `nsh-ui-sdk`.
//!
//! This crate connects the UI-agnostic [`nsh_ui_agent`] semantic Agent Bridge
//! and [`nsh_ui_behaviors`] state machines to `nsh-core`'s reactive runtime:
//!
//! - **Ambient [`AgentRegistry`] & [`AgentScope`]** via `nsh-core` context
//!   ([`provide_agent_registry`], [`use_agent_registry`], [`provide_agent_scope`],
//!   [`with_agent_scope`]).
//! - **Owner-bound control registration** ([`register_control`],
//!   [`register_control_in`], [`register_signal_control`],
//!   [`register_signal_control_in`]) that binds [`RegistrationGuard`] to
//!   `nsh_core::element::cleanup` so controls unregister (or transition to
//!   `offPage: true`) automatically when their owner unmounts.
//! - **Native [`RovingFocus`]** built on `nsh_core::element::watch_order` and
//!   `ElementRef::focus()`, keeping items sorted in real shadow-tree order even
//!   across nested groups and dynamic keyed reorders.

pub mod agent;
pub mod roving;

pub use agent::{
    AgentControlHandle, AgentScope, MappedSignalControl, SignalControl, current_agent_scope,
    provide_agent_registry, provide_agent_scope, register_control, register_control_in,
    register_mapped_signal_control, register_mapped_signal_control_in, register_signal_control,
    register_signal_control_in, setter_name_for_key, use_agent_registry, with_agent_scope,
};
pub use roving::{
    RovingActivation, RovingFocus, RovingFocusOptions, RovingItemOptions, RovingMember,
    RovingOrientation, RovingStep, provide_roving_focus, use_roving_focus,
};

// Re-export sibling crates and key types for downstream app ergonomics.
pub use nsh_ui_agent;
pub use nsh_ui_behaviors;

#[cfg(all(feature = "ipc-unix", unix))]
pub use nsh_ui_agent::ipc::{IpcClient, IpcServer, IpcSession, default_socket_path};
#[cfg(feature = "mcp")]
pub use nsh_ui_agent::mcp_tool_definitions;
pub use nsh_ui_agent::{
    ActOptions, ActionContext, ActionOutcome, AgentActionRequest, AgentComponent, AgentErrorCode,
    AgentItem, AgentQueryOptions, AgentQueryResult, AgentRegistry, AgentRevealBinding,
    AgentScopeMeta, AgentSnapshotOptions, AgentStep, AgentStepResult,
    ChangeSource as AgentChangeSource, ComponentDescriptor, ContextActionHandler, ObserveGuard,
    ObserveOptions, ObservedChange, PROTOCOL_VERSION, REDACTED, RegistrationGuard, SPEC_VERSION,
    current_change_source, resolve_action_synonym, with_source as with_agent_source,
};
pub use nsh_ui_behaviors::{
    ChangeDetails, ChangeOptions, ChangeSource, DismissedLayer, DragDeltaOptions, ExtendOptions,
    LayerDismissReason, LayerStack, OpenChangeReason, PopupState, PopupTransition, Reorder,
    ReorderAxis, ReorderCommit, ReorderDraft, ReorderReason, SelectionMode, SelectionModel,
    Typeahead, TypeaheadItem, UndoStack, array_move, compute_drag_delta, is_dismissal,
};
