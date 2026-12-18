//! Pure-Rust semantic Agent Bridge implementing the `nsh-agent/0.3` protocol.
//!
//! This crate has zero UI or `nsh-core` dependencies and provides:
//! - Exact `nsh-agent/0.3` wire types (`AgentComponent`, `AgentItem`, `AgentStep`,
//!   `AgentStepResult`, `AgentErrorCode`, `ObservedChange`, `AgentScopeMeta`, etc.)
//! - Zero-dependency [`AgentChoice`] trait & [`agent_choice!`] macro for enum bindings
//! - Thread-safe `Arc`-backed [`AgentRegistry`] with RAII [`RegistrationGuard`],
//!   `offPage` retention / ref reclamation, automatic revealer expansion, guardrails,
//!   stateless two-phase `confirmToken` approvals, `expect` assertions, and `observe()` streaming
//! - Optional `ipc-unix` NDJSON transport over `0o600` Unix domain sockets
//! - Optional `mcp` tool schema helper (`mcp_tool_definitions`)

pub mod catalog;
pub mod choice;
pub mod guard;
#[cfg(all(feature = "ipc-unix", unix))]
pub mod ipc;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod presence;
pub mod registry;
pub mod types;
pub mod wire;

pub use catalog::{
    CatalogCommandSummary, CatalogDomainSummary, CatalogQuery, CatalogResponse, CommandCatalog,
    CommandDescriptor, CommandExecutor, DEFAULT_CATALOG_SEARCH_LIMIT, DEFAULT_DOMAIN_SAMPLE_IDS,
    ExecRefusal, ExecRequest, ExecResponse, ExecStep, ExecStepOutcome, ObserveMode,
    UiBridgeExecutor, execute_catalog_query,
};
pub use choice::AgentChoice;
pub use guard::{
    AgentActionRequest, AllowDecision, ConfirmTokenError, DEFAULT_CONFIRM_TOKEN_TTL,
    ResolvedAction, VerifiedConfirmToken, authorize_action, hmac_sha256, is_redacted_field,
    mint_confirm_token, mint_confirm_token_at, mint_confirm_token_with_nonce, redact_value,
    resolve_action_synonym, resolve_closed_item_value, sha256, validate_closed_item,
    verify_confirm_token, verify_confirm_token_at, verify_confirm_token_at_claims,
    verify_confirm_token_claims,
};
#[cfg(feature = "mcp")]
pub use mcp::{command_catalog_mcp_tools, mcp_tool_definitions};
pub use presence::{
    AgentActor, AgentPresenceEvent, AgentPresencePhase, PresenceSink, current_agent_actor,
    with_agent_actor,
};
pub use registry::{
    ActOptions, ActionContext, ActionHandler, ActionOutcome, AgentRegistry, ApprovalStatus,
    ClosedProbeHook, ComponentDescriptor, ConfirmRequestHook, ContextActionHandler,
    HostApprovalHook, ObserveGuard, OffPageDescriptor, PendingApprovalInfo, PresenceGuard,
    RegistrationGuard, SettleGuard, current_change_source, with_source,
};
pub use types::{
    ActionName, AgentComponent, AgentErrorCode, AgentItem, AgentQueryOptions, AgentQueryResult,
    AgentRevealBinding, AgentScopeMeta, AgentSnapshotOptions, AgentStep, AgentStepResult,
    ChangeSource, DomainIdError, MAX_SNAPSHOT_COMPONENTS, MAX_SNAPSHOT_ITEMS, ObserveOptions,
    ObservedChange, PROTOCOL_VERSION, REDACTED, RefId, SPEC_VERSION, SubscriptionId,
};
pub use wire::{
    ActParams, ActResult, IpcError, IpcEvent, IpcId, IpcRequest, IpcResponse, ObserveResult,
    PingResult, SnapshotResult, UnobserveParams, UnobserveResult,
};
