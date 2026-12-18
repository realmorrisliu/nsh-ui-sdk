#![forbid(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::{ChannelPolicy, MAX_LINE_BYTES};
use crate::catalog::{CatalogQuery, CommandCatalog, CommandExecutor, ExecRequest};
use crate::guard::{AgentActionRequest, AllowDecision};
use crate::registry::{ActOptions, AgentRegistry};
use crate::types::{
    AgentComponent, AgentErrorCode, AgentQueryOptions, AgentQueryResult, AgentSnapshotOptions,
    AgentStepResult, MAX_SNAPSHOT_COMPONENTS,
};
use crate::wire::{
    ActParams, ActResult, IpcId, IpcRequest, IpcResponse, PingResult, SnapshotResult,
};

/// Maximum number of steps permitted in a single IPC `act` batch so that one-to-one step
/// outcomes (`results.len() == executed_steps`) are mathematically guaranteed to fit within
/// the 1 MiB [`MAX_LINE_BYTES`] response frame even under `continueOnError: true`.
pub const MAX_IPC_ACT_STEPS: usize = 512;

/// Validates an inbound IPC `act` request BEFORE executing any step by budgeting the exact
/// JSON-serialized response envelope (including `req_id`) plus worst-case mandatory step
/// outcome bytes (JSON-escaped `ref`, `action`, `error`, `confirmToken`, `approvalId`) so
/// every accepted batch is mathematically guaranteed to fit 1-to-1 within `MAX_LINE_BYTES`.
pub fn validate_ipc_act_params(req_id: &IpcId, params: &ActParams) -> Result<(), String> {
    if params.steps.len() > MAX_IPC_ACT_STEPS {
        return Err(format!(
            "act batch has {} steps, exceeding maximum IPC batch size of {MAX_IPC_ACT_STEPS}",
            params.steps.len()
        ));
    }
    let id_json_len = serde_json::to_vec(req_id)
        .map(|b| b.len())
        .unwrap_or(MAX_LINE_BYTES);
    // Reserve envelope wrapper (`{"id":...,"ok":true,"result":{...}}\n` + `ActResult` fields).
    let mut worst_bytes = id_json_len.saturating_add(256);
    // Worst-case mandatory per-step JSON bytes beyond `ref` & `action` once optional `state`
    // and `detail` are stripped and custom `Other(msg)` errors are bounded to <= 256 JSON bytes:
    // keys (~120 B) + bounded `error` (<= 256 B) + `confirmToken` (<= 140 B) + `approvalId` (<= 64 B) <= 640 B.
    const STEP_MANDATORY_OVERHEAD_BYTES: usize = 640;
    for (idx, step) in params.steps.iter().enumerate() {
        let ref_json_len = serde_json::to_vec(&step.r#ref)
            .map(|b| b.len())
            .unwrap_or(MAX_LINE_BYTES);
        let action_json_len = serde_json::to_vec(&step.action)
            .map(|b| b.len())
            .unwrap_or(MAX_LINE_BYTES);
        if ref_json_len.saturating_add(action_json_len) > 1024 {
            return Err(format!(
                "act step {idx} JSON-serialized ref + action exceeds maximum of 1024 bytes"
            ));
        }
        worst_bytes = worst_bytes
            .saturating_add(ref_json_len)
            .saturating_add(action_json_len)
            .saturating_add(STEP_MANDATORY_OVERHEAD_BYTES);
        if worst_bytes > MAX_LINE_BYTES {
            return Err(format!(
                "act batch worst-case serialized reply exceeds {MAX_LINE_BYTES}-byte IPC frame limit"
            ));
        }
    }
    Ok(())
}

/// Truncates a string so its JSON-serialized representation fits within `max_json_bytes`.
fn truncate_str_to_json_bytes(s: &mut String, max_json_bytes: usize) {
    if serde_json::to_vec(s).is_ok_and(|b| b.len() <= max_json_bytes) {
        return;
    }
    // Binary search on UTF-8 char boundaries for the longest prefix whose JSON encoding fits.
    let mut lo = 0usize;
    let mut hi = s.len();
    while lo < hi {
        let mut mid = lo + (hi - lo).div_ceil(2);
        while mid < hi && !s.is_char_boundary(mid) {
            mid += 1;
        }
        if mid == hi {
            // Step down to previous char boundary so `lo < hi` strictly shrinks.
            mid = lo + (hi - lo) / 2;
            while mid > lo && !s.is_char_boundary(mid) {
                mid -= 1;
            }
            if mid == lo {
                break;
            }
        }
        if serde_json::to_vec(&s[..mid]).is_ok_and(|b| b.len() <= max_json_bytes) {
            lo = mid;
        } else {
            hi = mid.saturating_sub(1);
            while hi > lo && !s.is_char_boundary(hi) {
                hi -= 1;
            }
        }
    }
    s.truncate(lo);
}

/// Ensures an [`ActResult`] (together with its [`IpcResponse`] envelope for `req_id`) fits
/// within the `nsh-agent/0.3` default [`MAX_LINE_BYTES`] (1 MiB) frame limit in linear O(N)
/// time while preserving 1-to-1 step outcomes for every executed step.
pub fn fit_act_result_to_ipc_frame_for_id(req_id: &IpcId, mut act_result: ActResult) -> ActResult {
    let id_json_len = serde_json::to_vec(req_id).map(|b| b.len()).unwrap_or(64);
    // `{"id":...,"ok":true,"result":}\n` is 32 bytes; reserve 128 bytes of envelope headroom.
    let max_act_payload_bytes = MAX_LINE_BYTES.saturating_sub(id_json_len.saturating_add(128));
    if serde_json::to_vec(&act_result)
        .map(|b| b.len() <= max_act_payload_bytes)
        .unwrap_or(true)
    {
        return act_result;
    }
    let all_changes = std::mem::take(&mut act_result.changes);
    let total_changes = all_changes.len();
    let mut base_len = serde_json::to_vec(&act_result)
        .map(|b| b.len())
        .unwrap_or(max_act_payload_bytes);
    // If `results[].state` alone exceeds the frame cap, omit per-step state payloads so
    // the client still receives every step's exact `ok` / `error` / `confirmToken` outcome.
    if base_len > max_act_payload_bytes {
        for step in &mut act_result.results {
            step.state = None;
        }
        base_len = serde_json::to_vec(&act_result)
            .map(|b| b.len())
            .unwrap_or(max_act_payload_bytes);
    }
    // If STILL oversized (e.g. bulky `detail` strings, huge/heavily-escaped `Other(...)`
    // or `InvalidOption(...)` error messages, or large `appeared` lists), strip optional
    // diagnostics and cap JSON-serialized error strings while keeping 1-to-1 step outcomes.
    if base_len > max_act_payload_bytes {
        for step in &mut act_result.results {
            step.detail = None;
            match step.error {
                Some(crate::types::AgentErrorCode::Other(ref mut msg)) => {
                    truncate_str_to_json_bytes(msg, 256);
                }
                Some(crate::types::AgentErrorCode::InvalidOption(ref mut msg)) => {
                    // `"invalid-option:"` adds 15 bytes inside the serialized JSON string.
                    truncate_str_to_json_bytes(msg, 240);
                }
                _ => {}
            }
        }
        act_result.appeared.clear();
        base_len = serde_json::to_vec(&act_result)
            .map(|b| b.len())
            .unwrap_or(max_act_payload_bytes);
    }
    if all_changes.is_empty() {
        return act_result;
    }
    if base_len >= max_act_payload_bytes {
        act_result.changes_truncated = Some(true);
        return act_result;
    }
    // Reserve overhead for `"changes":[...],"changesTruncated":true,` (40 bytes).
    let mut budget = max_act_payload_bytes.saturating_sub(base_len.saturating_add(40));
    let mut kept = Vec::new();
    for ch in all_changes {
        let item_len = serde_json::to_vec(&ch)
            .map(|b| b.len() + 1)
            .unwrap_or(usize::MAX);
        if item_len > budget {
            break;
        }
        budget -= item_len;
        kept.push(ch);
    }
    // Only set `changes_truncated = Some(true)` if at least one change was actually dropped
    // (preserving any existing `Some(true)` flag).
    if kept.len() < total_changes {
        act_result.changes_truncated = Some(true);
    }
    act_result.changes = kept;
    act_result
}

/// Ensures an [`ActResult`] fits within the `nsh-agent/0.3` default [`MAX_LINE_BYTES`] (1 MiB)
/// frame limit (using a default envelope reservation).
pub fn fit_act_result_to_ipc_frame(act_result: ActResult) -> ActResult {
    fit_act_result_to_ipc_frame_for_id(&IpcId::Number(0), act_result)
}

/// Optional domain command catalog + executor attached to an [`IpcServer`] / [`IpcSession`].
#[derive(Clone)]
pub struct CommandCatalogBackend {
    pub catalog: Arc<dyn CommandCatalog>,
    pub executor: Arc<dyn CommandExecutor>,
}

impl CommandCatalogBackend {
    pub fn new(catalog: Arc<dyn CommandCatalog>, executor: Arc<dyn CommandExecutor>) -> Self {
        Self { catalog, executor }
    }
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] (`ping`, `snapshot`, `query`, `act`)
/// against `registry`.
///
/// `confirm`-gated actions remain fail-closed when `allow` is `None`.
pub fn dispatch_request(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
) -> IpcResponse {
    dispatch_request_with_catalog_and_options(
        registry,
        None,
        req,
        allow,
        None,
        None,
        &ChannelPolicy::AllowAll,
    )
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] (`ping`, `snapshot`, `query`, `act`,
/// plus optional `command.catalog` and `command.exec`) against `registry` and an optional
/// [`CommandCatalogBackend`].
pub fn dispatch_request_with_catalog(
    registry: &AgentRegistry,
    command_catalog: Option<&CommandCatalogBackend>,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
) -> IpcResponse {
    dispatch_request_with_catalog_and_options(
        registry,
        command_catalog,
        req,
        allow,
        None,
        None,
        &ChannelPolicy::AllowAll,
    )
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] against `registry` while
/// enforcing a [`ChannelPolicy`] across `ping`, `snapshot`, `query`, and `act`.
pub fn dispatch_request_with_policy(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    policy: &ChannelPolicy,
) -> IpcResponse {
    dispatch_request_with_catalog_and_options(registry, None, req, allow, None, None, policy)
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] against `registry` with full
/// authorization (`allow` / `allow_decision`), cooperative cancellation (`cancel`), and
/// per-channel visibility/action filtering (`policy`).
pub fn dispatch_request_with_options(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    allow_decision: Option<&dyn Fn(&AgentActionRequest) -> AllowDecision>,
    cancel: Option<&AtomicBool>,
    policy: &ChannelPolicy,
) -> IpcResponse {
    dispatch_request_with_catalog_and_options(
        registry,
        None,
        req,
        allow,
        allow_decision,
        cancel,
        policy,
    )
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] against `registry` and an optional
/// [`CommandCatalogBackend`] with full authorization, cancellation, and [`ChannelPolicy`] filtering.
pub fn dispatch_request_with_catalog_and_options(
    registry: &AgentRegistry,
    command_catalog: Option<&CommandCatalogBackend>,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    allow_decision: Option<&dyn Fn(&AgentActionRequest) -> AllowDecision>,
    cancel: Option<&AtomicBool>,
    policy: &ChannelPolicy,
) -> IpcResponse {
    #[cfg(feature = "tracing")]
    let started = std::time::Instant::now();

    let resp = dispatch_request_inner(
        registry,
        command_catalog,
        req,
        allow,
        allow_decision,
        cancel,
        policy,
    );

    #[cfg(feature = "tracing")]
    tracing::debug!(
        target: "nsh_ui_agent::ipc",
        method = %req.method,
        ok = resp.ok,
        elapsed_us = started.elapsed().as_micros() as u64,
        "dispatched ipc request"
    );

    resp
}

fn dispatch_request_inner(
    registry: &AgentRegistry,
    command_catalog: Option<&CommandCatalogBackend>,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    allow_decision: Option<&dyn Fn(&AgentActionRequest) -> AllowDecision>,
    cancel: Option<&AtomicBool>,
    policy: &ChannelPolicy,
) -> IpcResponse {
    match req.method.as_str() {
        "ping" => {
            let mut ping = PingResult::current_rust()
                .with_instance_id(registry.wire_instance_id())
                .with_app(registry.app_name())
                .with_windows(registry.windows());
            if command_catalog.is_some() {
                ping = ping.with_command_catalog(true);
            }
            match serde_json::to_value(ping) {
                Ok(mut val) => {
                    if let Some(channel) = policy.channel_name()
                        && let Some(obj) = val.as_object_mut()
                    {
                        obj.insert("channel".to_string(), json!(channel));
                    }
                    IpcResponse::ok(req.id.clone(), val)
                }
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        "command.catalog" => {
            let Some(backend) = command_catalog else {
                return IpcResponse::err(
                    req.id.clone(),
                    "unknown-method",
                    "Unknown method: command.catalog (commandCatalog capability not enabled)",
                );
            };
            let query: CatalogQuery = match serde_json::from_value(req.params.clone()) {
                Ok(q) => q,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid command.catalog params: {err}"),
                    );
                }
            };
            let result = backend.catalog.query_catalog(&query);
            match serde_json::to_value(result) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        "command.exec" => {
            let Some(backend) = command_catalog else {
                return IpcResponse::err(
                    req.id.clone(),
                    "unknown-method",
                    "Unknown method: command.exec (commandCatalog capability not enabled)",
                );
            };
            let exec_req: ExecRequest = match serde_json::from_value(req.params.clone()) {
                Ok(r) => r,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid command.exec params: {err}"),
                    );
                }
            };
            let result = backend.executor.execute(&exec_req);
            match serde_json::to_value(result) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        "snapshot" => {
            let params: AgentSnapshotOptions = match serde_json::from_value(req.params.clone()) {
                Ok(p) => p,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid snapshot params: {err}"),
                    );
                }
            };
            let result = if policy.is_allow_all() {
                registry.snapshot_page(&params)
            } else {
                let full = registry.snapshot_page(&AgentSnapshotOptions {
                    section: params.section.clone(),
                    include_off_page: params.include_off_page,
                    limit: Some(0),
                });
                let mut filtered: Vec<AgentComponent> = full
                    .components
                    .into_iter()
                    .filter(|c| {
                        registry
                            .control_id_by_ref(&c.r#ref)
                            .is_some_and(|id| policy.allows_read(&id))
                    })
                    .collect();
                let limit = params.limit.unwrap_or(MAX_SNAPSHOT_COMPONENTS);
                let more = (limit > 0 && filtered.len() > limit).then(|| {
                    let omitted = filtered.len() - limit;
                    filtered.truncate(limit);
                    omitted
                });
                SnapshotResult {
                    components: filtered,
                    more,
                }
            };
            match serde_json::to_value(result) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        "query" => {
            let params: AgentQueryOptions = match serde_json::from_value(req.params.clone()) {
                Ok(p) => p,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid query params: {err}"),
                    );
                }
            };
            let result = if policy.is_allow_all() {
                registry.query(&params)
            } else {
                let raw = registry.query(&params);
                let components: Vec<AgentComponent> = raw
                    .components
                    .into_iter()
                    .filter(|c| {
                        registry
                            .control_id_by_ref(&c.r#ref)
                            .is_some_and(|id| policy.allows_read(&id))
                    })
                    .collect();
                let items = if components.is_empty() {
                    raw.items.map(|_| Vec::new())
                } else {
                    raw.items
                };
                AgentQueryResult { components, items }
            };
            match serde_json::to_value(result) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        "act" => {
            let params: ActParams = match serde_json::from_value(req.params.clone()) {
                Ok(p) => p,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid act params: {err}"),
                    );
                }
            };
            if let Err(msg) = validate_ipc_act_params(&req.id, &params) {
                return IpcResponse::err(req.id.clone(), "invalid-request", msg);
            }
            let act_result = if policy.is_allow_all() {
                fit_act_result_to_ipc_frame_for_id(
                    &req.id,
                    registry.act_batch(
                        &params.steps,
                        ActOptions {
                            allow: if allow_decision.is_some() {
                                None
                            } else {
                                allow
                            },
                            allow_decision,
                            cancel,
                            continue_on_error: params.continue_on_error,
                            ..Default::default()
                        },
                    ),
                )
            } else {
                execute_act_with_policy(
                    registry,
                    &req.id,
                    &params,
                    allow,
                    allow_decision,
                    cancel,
                    policy,
                )
            };
            match serde_json::to_value(act_result) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        other => IpcResponse::err(
            req.id.clone(),
            "unknown-method",
            format!("Unknown method: {other}"),
        ),
    }
}

fn execute_act_with_policy(
    registry: &AgentRegistry,
    req_id: &IpcId,
    params: &ActParams,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    allow_decision: Option<&dyn Fn(&AgentActionRequest) -> AllowDecision>,
    cancel: Option<&AtomicBool>,
    policy: &ChannelPolicy,
) -> ActResult {
    let policy_decider = |auth_req: &AgentActionRequest| -> AllowDecision {
        let Some(control_id) = registry.control_id_by_ref(&auth_req.r#ref) else {
            return AllowDecision::Deny;
        };
        if !policy.allows_act(&control_id, auth_req) {
            return AllowDecision::Deny;
        }
        if let Some(decider) = allow_decision {
            decider(auth_req)
        } else if let Some(allow_fn) = allow {
            if allow_fn(auth_req) {
                AllowDecision::Allow
            } else {
                AllowDecision::Deny
            }
        } else if auth_req.confirm.is_some() {
            if registry.two_phase_confirm_enabled() {
                AllowDecision::RequireConfirmation
            } else {
                AllowDecision::Deny
            }
        } else {
            AllowDecision::Allow
        }
    };

    let has_expect = params.steps.iter().any(|step| step.action == "expect");
    let mut act_result = if !has_expect {
        registry.act_batch(
            &params.steps,
            ActOptions {
                allow: None,
                allow_decision: Some(&policy_decider),
                cancel,
                continue_on_error: params.continue_on_error,
                ..Default::default()
            },
        )
    } else {
        let mut results = Vec::with_capacity(params.steps.len());
        let mut appeared = Vec::new();
        let mut changes = Vec::new();
        let mut stopped_at = None;
        for (idx, step) in params.steps.iter().enumerate() {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                results.push(
                    AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Canceled)
                        .with_detail("Canceled"),
                );
                stopped_at = Some(idx);
                break;
            }
            let step_res = if step.action == "expect" {
                let readable =
                    match registry.resolve_target_control_id(&step.r#ref, step.row.as_deref()) {
                        Some(id) => policy.allows_read(&id),
                        None => policy.allows_read(&step.r#ref),
                    };
                if !readable {
                    AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Denied)
                } else {
                    let batch = registry.act_batch(
                        std::slice::from_ref(step),
                        ActOptions {
                            allow: None,
                            allow_decision: Some(&policy_decider),
                            cancel,
                            continue_on_error: false,
                            ..Default::default()
                        },
                    );
                    batch.results.into_iter().next().unwrap_or_else(|| {
                        AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Denied)
                    })
                }
            } else {
                let batch = registry.act_batch(
                    std::slice::from_ref(step),
                    ActOptions {
                        allow: None,
                        allow_decision: Some(&policy_decider),
                        cancel,
                        continue_on_error: false,
                        ..Default::default()
                    },
                );
                for r in batch.appeared {
                    if !appeared.contains(&r) {
                        appeared.push(r);
                    }
                }
                changes.extend(batch.changes);
                batch.results.into_iter().next().unwrap_or_else(|| {
                    AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Denied)
                })
            };
            let failed = !step_res.ok;
            results.push(step_res);
            if failed && !params.continue_on_error {
                stopped_at = Some(idx);
                break;
            }
        }
        ActResult {
            ok: results.iter().all(|r| r.ok),
            stopped_at,
            appeared,
            changes,
            changes_truncated: None,
            results,
        }
    };

    // Never leak non-readable controls in `results[i].state`, `appeared`, or `changes`.
    for (idx, res) in act_result.results.iter_mut().enumerate() {
        if res.state.is_some() {
            let row = params.steps.get(idx).and_then(|s| s.row.as_deref());
            let readable = registry
                .resolve_target_control_id(&res.r#ref, row)
                .or_else(|| {
                    params
                        .steps
                        .get(idx)
                        .and_then(|s| registry.resolve_target_control_id(&s.r#ref, row))
                })
                .is_some_and(|id| policy.allows_read(&id));
            if !readable {
                res.state = None;
            }
        }
    }
    act_result.appeared.retain(|r| {
        registry
            .control_id_by_ref(r)
            .is_some_and(|id| policy.allows_read(&id))
    });
    act_result.changes.retain(|ch| policy.allows_read(&ch.id));

    fit_act_result_to_ipc_frame_for_id(req_id, act_result)
}
