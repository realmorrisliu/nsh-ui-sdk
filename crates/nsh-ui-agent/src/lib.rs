//! Pure-Rust semantic Agent Bridge implementing the `nsh-agent/0.2` protocol.
//!
//! This crate has zero UI or `nsh-core` dependencies and provides:
//! - Exact `nsh-agent/0.2` wire types (`AgentComponent`, `AgentItem`, `AgentStep`,
//!   `AgentStepResult`, `AgentErrorCode`, `ObservedChange`, `AgentScopeMeta`, etc.)
//! - Thread-safe `Arc`-backed [`AgentRegistry`] with RAII [`RegistrationGuard`],
//!   `offPage` retention / ref reclamation, automatic revealer expansion, guardrails,
//!   and `observe()` streaming
//! - Optional `ipc-unix` NDJSON transport over `0o600` Unix domain sockets
//! - Optional `mcp` tool schema helper (`mcp_tool_definitions`)

pub mod guard;
#[cfg(all(feature = "ipc-unix", unix))]
pub mod ipc;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod registry;
pub mod types;
pub mod wire;

pub use guard::{
    AgentActionRequest, ResolvedAction, authorize_action, is_redacted_field, redact_value,
    resolve_action_synonym, resolve_closed_item_value, validate_closed_item,
};
#[cfg(feature = "mcp")]
pub use mcp::mcp_tool_definitions;
pub use registry::{
    ActOptions, ActionContext, ActionHandler, ActionOutcome, AgentRegistry, ComponentDescriptor,
    ContextActionHandler, ObserveGuard, RegistrationGuard, current_change_source, with_source,
};
pub use types::{
    AgentComponent, AgentErrorCode, AgentItem, AgentQueryOptions, AgentQueryResult,
    AgentRevealBinding, AgentScopeMeta, AgentSnapshotOptions, AgentStep, AgentStepResult,
    ChangeSource, MAX_SNAPSHOT_ITEMS, ObserveOptions, ObservedChange, PROTOCOL_VERSION, REDACTED,
    SPEC_VERSION,
};
pub use wire::{
    ActParams, ActResult, IpcError, IpcEvent, IpcId, IpcRequest, IpcResponse, ObserveResult,
    PingResult, SnapshotResult, UnobserveParams, UnobserveResult,
};
