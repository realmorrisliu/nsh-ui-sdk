//! Non-blocking Unix Domain Socket IPC bridge marshaling incoming `nsh-agent/0.3`
//! requests onto the caller's `nsh-core` reactive runtime thread with timeout cancellation.

use std::collections::VecDeque;
use std::fs::DirBuilder;
use std::future::Future;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use nsh_core::prelude::{cleanup, spawn};
pub use nsh_ui_agent::ipc::{ActControlPredicate, ChannelPolicy, ReadControlPredicate};
use nsh_ui_agent::ipc::{
    AllowPolicy, AppDiscoveryManifest, DispatchOptions, IpcRequest, IpcResponse, IpcServer,
    IpcServerOptions, app_control_socket_path, app_manifest_path, default_socket_path,
    dispatch_request_with, write_app_manifest,
};
use nsh_ui_agent::{AgentActionRequest, AgentRegistry, AllowDecision};

/// Default timeout for waiting on the NSH engine thread to handle a single IPC request.
pub const DEFAULT_DISPATCH_TIMEOUT: Duration = Duration::from_secs(5);

/// Maximum queued pending requests buffered inside [`AgentIpcQueue`] before rejecting new
/// arrivals with `"overloaded"`.
pub const MAX_PENDING_IPC_REQUESTS: usize = 128;

/// Environment variable that opts into out-of-process Unix socket IPC exposure
/// (`"1"`, `"true"`, `"yes"`, or `"on"`, case-insensitive).
pub const ENV_IPC_ENABLE: &str = "NSH_AGENT_IPC";

/// Controls when out-of-process Unix socket IPC is allowed to bind.
///
/// The in-memory [`AgentRegistry`] is safe to run in both debug and release builds,
/// while out-of-process socket exposure defaults to [`Self::DebugOrEnv`] so packaged
/// release apps never unintentionally expose a control socket unless explicitly opted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IpcExposurePolicy {
    /// Enabled automatically in debug builds (`cfg!(debug_assertions)`), and
    /// opt-in via `NSH_AGENT_IPC=1` in release builds.
    #[default]
    DebugOrEnv,
    /// Disabled in both debug and release builds unless `NSH_AGENT_IPC` is truthy.
    EnvOptIn,
    /// Always enabled (use only when the host app already gates binding behind an
    /// explicit user preference or CLI flag).
    Always,
}

/// Evaluates whether out-of-process IPC binding is allowed under `policy`.
pub fn is_ipc_exposure_allowed(
    policy: IpcExposurePolicy,
    is_debug: bool,
    env_value: Option<&str>,
) -> bool {
    let env_enabled = env_value.map(str::trim).is_some_and(|v| {
        v == "1"
            || v.eq_ignore_ascii_case("true")
            || v.eq_ignore_ascii_case("yes")
            || v.eq_ignore_ascii_case("on")
    });
    match policy {
        IpcExposurePolicy::Always => true,
        IpcExposurePolicy::EnvOptIn => env_enabled,
        IpcExposurePolicy::DebugOrEnv => is_debug || env_enabled,
    }
}

fn ipc_exposure_enabled(policy: IpcExposurePolicy) -> bool {
    let env_val = std::env::var(ENV_IPC_ENABLE).ok();
    is_ipc_exposure_allowed(policy, cfg!(debug_assertions), env_val.as_deref())
}

/// Builds a standard two-phase [`AllowDecisionPolicy`] for IPC `act` dispatch:
/// any control carrying a `confirm` prompt requires a single-use HMAC-SHA256
/// `confirmToken` (`AllowDecision::RequireConfirmation`), while non-confirm
/// controls are permitted (`AllowDecision::Allow`).
///
/// Note: because `confirmToken` is returned to the caller, this provides
/// two-step intent confirmation (or MCP-client-mediated prompting). For true
/// out-of-band human approval that an untrusted caller cannot self-approve, use
/// [`host_approval_confirm_policy`].
pub fn fail_closed_confirm_policy() -> AllowDecisionPolicy {
    Arc::new(|req: &AgentActionRequest| {
        if req.confirm.is_some() {
            AllowDecision::RequireConfirmation
        } else {
            AllowDecision::Allow
        }
    })
}

/// Builds an out-of-band host human approval [`AllowDecisionPolicy`] for IPC `act` dispatch:
/// any control carrying a `confirm` prompt returns `pending-approval` with an opaque
/// `approvalId` (never an executable token) and can only execute once the host
/// explicitly approves it in-process via [`AgentRegistry::approve_request`].
pub fn host_approval_confirm_policy() -> AllowDecisionPolicy {
    Arc::new(|req: &AgentActionRequest| {
        if req.confirm.is_some() {
            AllowDecision::RequireHostApproval
        } else {
            AllowDecision::Allow
        }
    })
}

/// Dispatches an IPC request against `registry`, honoring `allow_decision` on
/// `"act"` requests (including two-phase `confirmToken` verification and minting)
/// and delegating other methods to `nsh_ui_agent::ipc::dispatch_request`.
pub fn dispatch_ipc_request(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow_decision: Option<&AllowDecisionPolicy>,
) -> IpcResponse {
    dispatch_ipc_request_with_cancel(
        registry,
        req,
        allow_decision,
        None,
        None,
        &ChannelPolicy::AllowAll,
    )
}

/// Dispatches an IPC request against `registry` while enforcing both `allow_decision` and
/// a per-channel [`ChannelPolicy`] across `ping`, `snapshot`, `query`, and `act`.
pub fn dispatch_ipc_request_with_policy(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow_decision: Option<&AllowDecisionPolicy>,
    policy: &ChannelPolicy,
) -> IpcResponse {
    dispatch_ipc_request_with_cancel(registry, req, allow_decision, None, None, policy)
}

fn dispatch_ipc_request_with_cancel(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow_decision: Option<&AllowDecisionPolicy>,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    cancel: Option<&AtomicBool>,
    policy: &ChannelPolicy,
) -> IpcResponse {
    let decider_ref =
        allow_decision.map(|d| d.as_ref() as &dyn Fn(&AgentActionRequest) -> AllowDecision);
    dispatch_request_with(
        registry,
        req,
        DispatchOptions {
            allow,
            allow_decision: decider_ref,
            cancel,
            policy: Some(policy),
            ..Default::default()
        },
    )
}

/// Optional granular decision policy for IPC `act` calls (`allow` / `deny` / `require-confirmation`).
pub type AllowDecisionPolicy = Arc<dyn Fn(&AgentActionRequest) -> AllowDecision + Send + Sync>;

/// Notification hook invoked when a two-phase `confirmToken` is minted over IPC.
pub type ConfirmRequestHook = Arc<dyn Fn(&AgentActionRequest, &str) + Send + Sync>;

/// Notification hook invoked when an out-of-band host approval request (`approvalId`) is created over IPC.
pub type HostApprovalHook = Arc<dyn Fn(&str, &AgentActionRequest) + Send + Sync>;

/// Options for binding an [`AgentIpcReceiver`] / [`spawn_agent_ipc`] server.
#[derive(Default)]
pub struct AgentIpcOptions {
    /// Custom Unix socket path (defaults to [`default_socket_path()`]).
    pub socket_path: Option<PathBuf>,
    /// Legacy boolean authorization callback (ignored when `allow_decision` is set).
    pub allow: Option<AllowPolicy>,
    /// Granular authorization callback supporting `RequireConfirmation` and `RequireHostApproval`.
    pub allow_decision: Option<AllowDecisionPolicy>,
    /// Request dispatch timeout waiting on the engine thread (defaults to 5s).
    pub timeout: Option<Duration>,
    /// Enables two-phase `confirmToken` minting on `confirm`-gated actions.
    pub two_phase_confirm: bool,
    /// Optional confirmation/approval TTL override.
    pub confirm_token_ttl: Option<Duration>,
    /// Optional hook invoked whenever a two-phase `confirmToken` is minted.
    pub confirm_request_hook: Option<ConfirmRequestHook>,
    /// Optional hook invoked whenever an out-of-band host approval request (`approvalId`) is created.
    pub host_approval_hook: Option<HostApprovalHook>,
    /// Controls whether Unix socket IPC is allowed to bind in debug/release builds
    /// (defaults to [`IpcExposurePolicy::DebugOrEnv`]).
    pub exposure: IpcExposurePolicy,
    /// Optional per-channel visibility and action filter (defaults to [`ChannelPolicy::AllowAll`]).
    pub channel_policy: ChannelPolicy,
}

/// Queued IPC request handed from a background socket thread to the NSH engine thread.
pub struct PendingIpcRequest {
    request: IpcRequest,
    reply: mpsc::SyncSender<IpcResponse>,
    cancelled: Arc<AtomicBool>,
}

impl PendingIpcRequest {
    /// Returns the underlying JSON-RPC style IPC request.
    pub fn request(&self) -> &IpcRequest {
        &self.request
    }

    /// Returns `true` if the caller timed out or the IPC bridge shut down.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Explicitly marks this pending request as cancelled without executing it.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

struct QueueState {
    pending: VecDeque<PendingIpcRequest>,
    waker: Option<Waker>,
    closed: bool,
}

/// Thread-safe bridge queue between [`IpcServer`] socket worker threads and the
/// `nsh-core` reactive runtime thread.
#[derive(Clone)]
pub struct AgentIpcQueue {
    inner: Arc<(Mutex<QueueState>, Condvar)>,
}

impl Default for AgentIpcQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentIpcQueue {
    /// Creates an empty, open request queue.
    pub fn new() -> Self {
        Self {
            inner: Arc::new((
                Mutex::new(QueueState {
                    pending: VecDeque::new(),
                    waker: None,
                    closed: false,
                }),
                Condvar::new(),
            )),
        }
    }

    /// Enqueues `request` and waits up to `timeout` for the engine thread to reply.
    ///
    /// If `timeout` elapses or the receiver disconnects before processing begins, the
    /// shared `cancelled` flag on the queued item is set to `true` so timed-out mutations
    /// are never executed late on the UI thread.
    pub fn dispatch_blocking(&self, request: IpcRequest, timeout: Duration) -> IpcResponse {
        let req_id = request.id.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        {
            let mut state = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return IpcResponse::err(req_id, "closed", "Agent IPC dispatcher closed");
            }
            while state
                .pending
                .front()
                .is_some_and(PendingIpcRequest::is_cancelled)
            {
                state.pending.pop_front();
            }
            if state.pending.len() >= MAX_PENDING_IPC_REQUESTS {
                return IpcResponse::err(
                    req_id,
                    "overloaded",
                    format!("Agent IPC queue is full (limit {MAX_PENDING_IPC_REQUESTS})"),
                );
            }
            state.pending.push_back(PendingIpcRequest {
                request,
                reply: tx,
                cancelled: Arc::clone(&cancelled),
            });
            if let Some(waker) = state.waker.take() {
                waker.wake();
            }
            self.inner.1.notify_one();
        }
        match rx.recv_timeout(timeout) {
            Ok(response) => response,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                cancelled.store(true, Ordering::Release);
                IpcResponse::err(req_id, "timeout", "Timed out waiting for engine thread")
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                cancelled.store(true, Ordering::Release);
                IpcResponse::err(req_id, "closed", "Agent IPC dispatcher stopped")
            }
        }
    }

    /// Closes the queue, cancels any queued requests that have not yet run, and wakes waiters.
    pub fn close(&self) {
        let mut state = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        while let Some(item) = state.pending.pop_front() {
            item.cancelled.store(true, Ordering::Release);
        }
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
        self.inner.1.notify_all();
    }
}

/// Engine-thread receiver paired with an [`IpcServer`] bound via [`start_agent_ipc`].
pub struct AgentIpcReceiver {
    queue: AgentIpcQueue,
    registry: AgentRegistry,
    allow: Option<AllowPolicy>,
    allow_decision: Option<AllowDecisionPolicy>,
    channel_policy: ChannelPolicy,
}

impl AgentIpcReceiver {
    /// Async future yielding the next non-cancelled queued request on the engine thread.
    pub fn next_request(&self) -> impl Future<Output = Option<PendingIpcRequest>> + use<> {
        NextIpcRequest {
            queue: self.queue.clone(),
        }
    }

    /// Synchronously waits up to `timeout` for one queued request and processes it on the
    /// current thread (skipping requests already marked `cancelled` due to caller timeout).
    ///
    /// Returns `true` if a non-cancelled request was processed.
    pub fn pump_one(&self, timeout: Duration) -> bool {
        let pending = {
            let guard = self.queue.inner.0.lock().unwrap_or_else(|e| e.into_inner());
            let result = self
                .queue
                .inner
                .1
                .wait_timeout_while(guard, timeout, |state| {
                    state.pending.is_empty() && !state.closed
                })
                .unwrap_or_else(|e| e.into_inner());
            let mut state = result.0;
            loop {
                let Some(item) = state.pending.pop_front() else {
                    break None;
                };
                if !item.is_cancelled() {
                    break Some(item);
                }
            }
        };
        let Some(item) = pending else {
            return false;
        };
        self.handle_pending(item)
    }

    /// Executes `item` against the [`AgentRegistry`] unless `item.is_cancelled()` is already `true`.
    ///
    /// Returns `true` if the request executed, or `false` if skipped because it was cancelled.
    pub fn handle_pending(&self, item: PendingIpcRequest) -> bool {
        if item.is_cancelled() {
            return false;
        }
        let allow_ref = self
            .allow
            .as_ref()
            .map(|cb| cb.as_ref() as &dyn Fn(&AgentActionRequest) -> bool);
        let response = if item.request.method == "act" {
            crate::live_bridge::with_agent_action_guard(|| {
                dispatch_ipc_request_with_cancel(
                    &self.registry,
                    &item.request,
                    self.allow_decision.as_ref(),
                    allow_ref,
                    Some(item.cancelled.as_ref()),
                    &self.channel_policy,
                )
            })
        } else {
            dispatch_ipc_request_with_cancel(
                &self.registry,
                &item.request,
                self.allow_decision.as_ref(),
                allow_ref,
                Some(item.cancelled.as_ref()),
                &self.channel_policy,
            )
        };
        let _ = item.reply.send(response);
        true
    }

    /// Closes the underlying queue so all waiters unblock and pending timed-out requests abort.
    pub fn close(&self) {
        self.queue.close();
    }

    /// Returns a clone of the shared [`AgentIpcQueue`].
    pub fn queue(&self) -> AgentIpcQueue {
        self.queue.clone()
    }
}

struct NextIpcRequest {
    queue: AgentIpcQueue,
}

impl Future for NextIpcRequest {
    type Output = Option<PendingIpcRequest>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.queue.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(item) = state.pending.pop_front() {
            if !item.is_cancelled() {
                return Poll::Ready(Some(item));
            }
        }
        if state.closed {
            return Poll::Ready(None);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

/// Binds a `0o600` Unix domain socket IPC server backed by `registry`,
/// returning both the [`IpcServer`] and an [`AgentIpcReceiver`] for manual or async pumping.
pub fn start_agent_ipc(
    registry: AgentRegistry,
    options: AgentIpcOptions,
) -> io::Result<(IpcServer, AgentIpcReceiver)> {
    let AgentIpcOptions {
        socket_path,
        allow,
        allow_decision,
        timeout,
        two_phase_confirm,
        confirm_token_ttl,
        confirm_request_hook,
        host_approval_hook,
        exposure,
        channel_policy,
    } = options;

    if !ipc_exposure_enabled(exposure) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Agent IPC socket exposure is disabled by policy ({exposure:?}); set {ENV_IPC_ENABLE}=1 or use IpcExposurePolicy::Always to opt in"
            ),
        ));
    }

    if two_phase_confirm || confirm_token_ttl.is_some() {
        registry.set_two_phase_confirm(two_phase_confirm, confirm_token_ttl.unwrap_or_default());
    }
    if let Some(hook) = confirm_request_hook {
        registry.set_confirm_request_hook(move |req, token| hook(req, token));
    }
    if let Some(hook) = host_approval_hook {
        registry.set_host_approval_hook(move |approval_id, req| hook(approval_id, req));
    }

    let path = socket_path.unwrap_or_else(default_socket_path);
    let wait_timeout = timeout.unwrap_or(DEFAULT_DISPATCH_TIMEOUT);
    let queue = AgentIpcQueue::new();
    let dispatch_queue = queue.clone();
    let server = IpcServer::bind_with(
        path,
        IpcServerOptions::dispatched(move |req| {
            dispatch_queue.dispatch_blocking(req, wait_timeout)
        })
        .with_registry(registry.clone())
        .with_policy(channel_policy.clone()),
    )?;
    let receiver = AgentIpcReceiver {
        queue,
        registry,
        allow,
        allow_decision,
        channel_policy,
    };
    Ok((server, receiver))
}

/// Starts a `0o600` Unix domain socket IPC server on the active NSH `Owner`.
///
/// Requests are drained asynchronously on the NSH engine thread via
/// `nsh_core::prelude::spawn`, and both the server and pending queue are cleanly
/// torn down when the `Owner` disposes.
pub fn spawn_agent_ipc(registry: AgentRegistry, options: AgentIpcOptions) -> io::Result<PathBuf> {
    let resolved_path = options
        .socket_path
        .clone()
        .unwrap_or_else(default_socket_path);
    let (server, receiver) = start_agent_ipc(
        registry,
        AgentIpcOptions {
            socket_path: Some(resolved_path.clone()),
            ..options
        },
    )?;
    let close_queue = receiver.queue();
    spawn(async move {
        while let Some(item) = receiver.next_request().await {
            receiver.handle_pending(item);
        }
    });
    cleanup(move || {
        close_queue.close();
        drop(server);
    });
    Ok(resolved_path)
}

/// Conditionally starts a `0o600` Unix domain socket IPC server on the active NSH `Owner`
/// according to `options.exposure` (defaults to [`IpcExposurePolicy::DebugOrEnv`]).
///
/// Returns `Ok(None)` without binding any socket when IPC exposure is disabled (for
/// example in release builds when `NSH_AGENT_IPC` is unset), keeping the in-memory
/// [`AgentRegistry`] active with zero exposed socket surface.
pub fn spawn_agent_ipc_if_enabled(
    registry: AgentRegistry,
    options: AgentIpcOptions,
) -> io::Result<Option<PathBuf>> {
    if !ipc_exposure_enabled(options.exposure) {
        return Ok(None);
    }
    spawn_agent_ipc(registry, options).map(Some)
}

/// Paths returned by [`spawn_co_use_ipc`] for a default-on Human-Agent Co-use socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoUseIpcHandle {
    /// Bound `0o600` same-UID Unix domain socket (`control.sock` or `SUN_LEN` fallback).
    pub socket_path: PathBuf,
    /// Atomic `0o600` `app.json` discovery manifest pointing at `socket_path`, if written.
    pub manifest_path: Option<PathBuf>,
}

fn is_explicitly_disabled_env(env_value: Option<&str>) -> bool {
    env_value.map(str::trim).is_some_and(|v| {
        v == "0"
            || v.eq_ignore_ascii_case("false")
            || v.eq_ignore_ascii_case("no")
            || v.eq_ignore_ascii_case("off")
    })
}

/// Evaluates whether default-on Human-Agent Co-use IPC is enabled (`true` unless
/// `NSH_AGENT_IPC` is explicitly set to `"0"`, `"false"`, `"no"`, or `"off"`).
pub fn is_co_use_ipc_enabled(env_value: Option<&str>) -> bool {
    !is_explicitly_disabled_env(env_value)
}

/// Starts a default-on `0o600` same-UID Human-Agent Co-use Unix socket (`control.sock`)
/// paired with an atomic `0o600` `app.json` discovery manifest on the active NSH `Owner`.
///
/// Unlike [`spawn_agent_ipc_if_enabled`] (which defaults to [`IpcExposurePolicy::DebugOrEnv`]),
/// this helper binds by default in both debug and release builds so human-launched desktop
/// apps are immediately attachable by same-UID Agents without requiring `NSH_AGENT_IPC=1`.
/// Setting `NSH_AGENT_IPC=0` (or `false` / `no` / `off`) opts out cleanly and returns `Ok(None)`.
///
/// Safety guarantees:
/// - Socket is `0o600` with kernel peer-UID verification (`verify_same_uid`).
/// - Defaults to [`fail_closed_confirm_policy`] if neither `allow_decision` nor `allow` is set.
/// - Both `control.sock` and `app.json` are cleaned up on `Owner` disposal and `atexit`.
pub fn spawn_co_use_ipc(
    app_name: impl Into<String>,
    registry: AgentRegistry,
    mut options: AgentIpcOptions,
) -> io::Result<Option<CoUseIpcHandle>> {
    let env_val = std::env::var(ENV_IPC_ENABLE).ok();
    if !is_co_use_ipc_enabled(env_val.as_deref()) {
        return Ok(None);
    }

    let app_name = app_name.into();
    if registry.app_name().is_none() && !app_name.trim().is_empty() {
        registry.set_app_name(app_name.clone());
    }

    let custom_socket = options.socket_path.is_some();
    let socket_path = options
        .socket_path
        .take()
        .unwrap_or_else(|| app_control_socket_path(&app_name));
    if let Some(parent) = socket_path.parent() {
        let mut builder = DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(parent)?;
    }

    if options.allow_decision.is_none() && options.allow.is_none() {
        options.allow_decision = Some(fail_closed_confirm_policy());
    }
    options.exposure = IpcExposurePolicy::Always;
    options.socket_path = Some(socket_path.clone());

    let (server, receiver) = start_agent_ipc(registry.clone(), options)?;

    let manifest_target = if custom_socket {
        socket_path.parent().map(|p| p.join("app.json"))
    } else {
        app_manifest_path(&app_name)
    };
    let manifest_guard = if let Some(mpath) = manifest_target {
        let manifest = AppDiscoveryManifest::for_current_process(
            app_name,
            &socket_path,
            Some(registry.wire_instance_id()),
        );
        Some(write_app_manifest(mpath, &manifest)?)
    } else {
        None
    };
    let manifest_path = manifest_guard.as_ref().map(|g| g.path().to_path_buf());

    let close_queue = receiver.queue();
    spawn(async move {
        while let Some(item) = receiver.next_request().await {
            receiver.handle_pending(item);
        }
    });
    cleanup(move || {
        close_queue.close();
        drop(manifest_guard);
        drop(server);
    });

    Ok(Some(CoUseIpcHandle {
        socket_path,
        manifest_path,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_exposure_policy_is_fail_closed_in_release_unless_opted_in() {
        // Default policy: DebugOrEnv
        assert!(is_ipc_exposure_allowed(
            IpcExposurePolicy::DebugOrEnv,
            true,
            None
        ));
        assert!(!is_ipc_exposure_allowed(
            IpcExposurePolicy::DebugOrEnv,
            false,
            None
        ));
        assert!(!is_ipc_exposure_allowed(
            IpcExposurePolicy::DebugOrEnv,
            false,
            Some("0")
        ));
        assert!(!is_ipc_exposure_allowed(
            IpcExposurePolicy::DebugOrEnv,
            false,
            Some("false")
        ));
        assert!(is_ipc_exposure_allowed(
            IpcExposurePolicy::DebugOrEnv,
            false,
            Some("1")
        ));
        assert!(is_ipc_exposure_allowed(
            IpcExposurePolicy::DebugOrEnv,
            false,
            Some("true")
        ));
        assert!(is_ipc_exposure_allowed(
            IpcExposurePolicy::DebugOrEnv,
            false,
            Some("YES")
        ));
        assert!(is_ipc_exposure_allowed(
            IpcExposurePolicy::DebugOrEnv,
            false,
            Some(" on ")
        ));

        // Strict EnvOptIn: requires env var even in debug builds
        assert!(!is_ipc_exposure_allowed(
            IpcExposurePolicy::EnvOptIn,
            true,
            None
        ));
        assert!(is_ipc_exposure_allowed(
            IpcExposurePolicy::EnvOptIn,
            true,
            Some("1")
        ));
        assert!(is_ipc_exposure_allowed(
            IpcExposurePolicy::EnvOptIn,
            false,
            Some("true")
        ));

        // Explicit Always: host app already gated via its own preference/flag
        assert!(is_ipc_exposure_allowed(
            IpcExposurePolicy::Always,
            false,
            None
        ));
    }

    #[test]
    fn start_agent_ipc_rejects_when_env_opt_in_is_unset() {
        // Note: only run the negative assertion if caller didn't export NSH_AGENT_IPC=1.
        if std::env::var(ENV_IPC_ENABLE).is_err() {
            let reg = AgentRegistry::new();
            let err = start_agent_ipc(
                reg,
                AgentIpcOptions {
                    exposure: IpcExposurePolicy::EnvOptIn,
                    ..Default::default()
                },
            )
            .err()
            .expect("expected PermissionDenied when EnvOptIn is unset");
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn dispatch_ipc_request_with_policy_enforces_allowlist_and_confirm_policy() {
        use nsh_ui_agent::{ActionOutcome, ComponentDescriptor};
        use serde_json::json;

        let reg = AgentRegistry::new();
        let _g_pub = reg.register(
            ComponentDescriptor::new("button")
                .id("viewport.zoom")
                .label("Zoom")
                .action("click", |_| ActionOutcome::Ok),
        );
        let _g_priv = reg.register(
            ComponentDescriptor::new("button")
                .id("admin.reset")
                .label("Reset")
                .confirm("Reset workspace?")
                .action("click", |_| ActionOutcome::Ok),
        );

        let policy = ChannelPolicy::allow_list(["viewport.zoom"]).with_channel_name("viewport");
        let confirm = fail_closed_confirm_policy();

        let snap = dispatch_ipc_request_with_policy(
            &reg,
            &IpcRequest::new("s1", "snapshot", json!({})),
            Some(&confirm),
            &policy,
        );
        let comps = snap.result.unwrap()["components"].as_array().unwrap().len();
        assert_eq!(comps, 1);

        let ok_act = dispatch_ipc_request_with_policy(
            &reg,
            &IpcRequest::new(
                "a1",
                "act",
                json!({ "steps": [{ "ref": "viewport.zoom", "action": "click" }] }),
            ),
            Some(&confirm),
            &policy,
        );
        assert_eq!(ok_act.result.unwrap()["ok"], json!(true));

        let denied_act = dispatch_ipc_request_with_policy(
            &reg,
            &IpcRequest::new(
                "a2",
                "act",
                json!({ "steps": [{ "ref": "admin.reset", "action": "click" }] }),
            ),
            Some(&confirm),
            &policy,
        );
        let denied_res = denied_act.result.unwrap();
        assert_eq!(denied_res["ok"], json!(false));
        // Channel policy denies before confirmToken minting.
        assert_eq!(
            denied_res["results"][0]["error"],
            json!("confirmation-denied")
        );
    }

    #[test]
    fn co_use_ipc_enabled_by_default_and_respects_explicit_opt_out() {
        assert!(is_co_use_ipc_enabled(None));
        assert!(is_co_use_ipc_enabled(Some("1")));
        assert!(is_co_use_ipc_enabled(Some("true")));
        assert!(!is_co_use_ipc_enabled(Some("0")));
        assert!(!is_co_use_ipc_enabled(Some("false")));
        assert!(!is_co_use_ipc_enabled(Some("OFF")));
        assert!(!is_co_use_ipc_enabled(Some(" no ")));
    }

    #[test]
    fn ipc_queue_enforces_capacity_and_prunes_cancelled_front_entries() {
        let queue = AgentIpcQueue::new();
        {
            let mut state = queue.inner.0.lock().unwrap_or_else(|e| e.into_inner());
            for i in 0..MAX_PENDING_IPC_REQUESTS {
                let (tx, _rx) = mpsc::sync_channel(1);
                state.pending.push_back(PendingIpcRequest {
                    request: IpcRequest::new(format!("r{i}"), "ping", serde_json::json!({})),
                    reply: tx,
                    cancelled: Arc::new(AtomicBool::new(false)),
                });
            }
        }
        let resp = queue.dispatch_blocking(
            IpcRequest::new("overflow", "ping", serde_json::json!({})),
            Duration::from_millis(50),
        );
        assert!(!resp.ok);
        assert_eq!(
            resp.error.as_ref().map(|e| e.code.as_str()),
            Some("overloaded")
        );

        // Mark front item cancelled; next dispatch prunes it and enqueues (then times out cleanly).
        {
            let state = queue.inner.0.lock().unwrap_or_else(|e| e.into_inner());
            state.pending.front().unwrap().cancel();
        }
        let resp2 = queue.dispatch_blocking(
            IpcRequest::new("after-prune", "ping", serde_json::json!({})),
            Duration::from_millis(5),
        );
        assert!(!resp2.ok);
        assert_eq!(
            resp2.error.as_ref().map(|e| e.code.as_str()),
            Some("timeout")
        );
    }
}
