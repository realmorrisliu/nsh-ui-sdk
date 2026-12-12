use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static NEXT_REGISTRY_ID: AtomicU64 = AtomicU64::new(1);

use serde_json::Value;

use crate::guard::{
    AgentActionRequest, AllowDecision, ConfirmTokenError, DEFAULT_CONFIRM_TOKEN_TTL,
    authorize_action, is_redacted_field, redact_value, resolve_action_synonym,
    resolve_closed_item_value, try_generate_approval_id, try_generate_confirm_key,
    try_mint_confirm_token_with_key, validate_closed_item, verify_confirm_token_claims_with_key,
};
use crate::types::{
    AgentComponent, AgentErrorCode, AgentItem, AgentQueryOptions, AgentQueryResult,
    AgentRevealBinding, AgentScopeMeta, AgentSnapshotOptions, AgentStep, AgentStepResult,
    ChangeSource, MAX_SNAPSHOT_COMPONENTS, MAX_SNAPSHOT_ITEMS, ObserveOptions, ObservedChange,
    REDACTED,
};
use crate::wire::{ActResult, SnapshotResult};

fn confirm_token_error_detail(err: ConfirmTokenError) -> &'static str {
    match err {
        ConfirmTokenError::Expired => "Confirmation token expired",
        ConfirmTokenError::Malformed => "Malformed confirmation token",
        ConfirmTokenError::Mismatch => {
            "Confirmation token does not match requested action or arguments"
        }
        ConfirmTokenError::Replayed => "Confirmation token has already been used",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureMode {
    Off,
    Invoke,
    Settle(ChangeSource),
}

struct ActiveBatchCollector {
    registry_id: u64,
    capture_mode: CaptureMode,
    changes: Vec<ObservedChange>,
    unmounted_secret_refs: HashSet<String>,
    unmounted_hidden_refs: HashSet<String>,
    track_sync_cascades: bool,
    undo_expected_token: Option<u64>,
    sync_touched: HashMap<(String, String), Value>,
}

/// Shared thread-local FIFO observer delivery queue per `registry_id` so nested
/// `act_batch()` invocations preserve strict global chronological observer order
/// while keeping each batch's `ActResult.changes` collector completely separate.
#[derive(Default)]
struct DeferredObserverState {
    nesting_depth: usize,
    draining: bool,
    queue: std::collections::VecDeque<(Arc<LiveEntry>, ObservedChange, bool, Vec<u64>)>,
    secret_refs_before: HashSet<String>,
    deferred_group_closers: HashMap<u64, Vec<Box<dyn FnOnce()>>>,
}

thread_local! {
    static ACTIVE_SOURCE: Cell<Option<ChangeSource>> = const { Cell::new(None) };
    // Set strictly while delivering a single deferred pre-settle/settled invoke notification
    // to observers (and cleared immediately on entry to `emit_change_with_redaction`) so
    // `AgentHistory` recognizes our own undo writes without pulling observer-emitted writes
    // into `ActResult.changes` or undo attribution.
    static DELIVERING_OWN_INVOKE_EVENT: Cell<Option<u64>> = const { Cell::new(None) };
    // Carries `(registry_id, entry.token)` of the originating `LiveEntry` during both
    // immediate and deferred observer delivery so `AgentHistory` binds recorded changes
    // to the exact emitting registration even if a replacement reclaims the same `ref`.
    static CURRENT_OBSERVER_EVENT_TOKEN: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
    // Thread-local stack of active `AgentHistory::record_batch` group IDs (one per active
    // history instance) carried through deferred observer delivery so multiple independent
    // `AgentHistory` instances preserve their own batch boundaries without merging.
    static CURRENT_HISTORY_GROUPS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    // Thread-local nesting depth while delivering events to `observe()` subscribers
    // so synchronous writes triggered inside an observer callback are ALWAYS treated
    // as external writes (advancing `last_external_change_by_id_key` regardless of ambient
    // `ChangeSource`) and never re-attributed to the action via post-invoke diffing.
    static DELIVERING_TO_OBSERVERS: Cell<usize> = const { Cell::new(0) };
    // Thread-local nesting depth while `run_settle` hooks execute so nested programmatic
    // `act()` calls triggered from settle hooks are treated as external edits rather than
    // part of an enclosing undo step's own synchronous invocation.
    static IN_RUN_SETTLE: Cell<usize> = const { Cell::new(0) };
    // Per-thread active batch change collector keyed by registry instance_id, with
    // `capture_mode` distinguishing synchronous handler invocation (`Invoke`) from
    // source-filtered reactive settle flushes (`Settle(ChangeSource)`).
    static ACTIVE_BATCH_CHANGES: RefCell<Option<ActiveBatchCollector>> = const { RefCell::new(None) };
    // Shared per-registry deferred observer delivery state on the current thread.
    static DEFERRED_OBSERVERS: RefCell<HashMap<u64, DeferredObserverState>> = RefCell::new(HashMap::new());
}

pub(crate) fn current_history_groups() -> Vec<u64> {
    CURRENT_HISTORY_GROUPS.with(|g| g.borrow().clone())
}

pub(crate) fn push_history_group(group_id: u64) {
    CURRENT_HISTORY_GROUPS.with(|g| g.borrow_mut().push(group_id));
}

pub(crate) fn remove_history_group(group_id: u64) {
    CURRENT_HISTORY_GROUPS.with(|g| {
        let mut list = g.borrow_mut();
        if let Some(pos) = list.iter().rposition(|&id| id == group_id) {
            list.remove(pos);
        }
    });
}

fn replace_history_groups(groups: Vec<u64>) -> Vec<u64> {
    CURRENT_HISTORY_GROUPS.with(|g| std::mem::replace(&mut *g.borrow_mut(), groups))
}

/// Defers committing an `AgentHistory::record_batch` group when the current thread still
/// has queued deferred observer events for that group (e.g. a nested `act_batch()` inside
/// an outer action handler). Returns `Err(close_fn)` when no deferred events are pending
/// so the caller can commit immediately.
pub(crate) fn defer_history_group_close(
    registry_id: u64,
    group_id: u64,
    close_fn: Box<dyn FnOnce()>,
) -> Result<(), Box<dyn FnOnce()>> {
    DEFERRED_OBSERVERS.with(|map| {
        let mut guard = map.borrow_mut();
        if let Some(st) = guard.get_mut(&registry_id)
            && st.queue.iter().any(|(_, _, _, gs)| gs.contains(&group_id))
        {
            st.deferred_group_closers
                .entry(group_id)
                .or_default()
                .push(close_fn);
            return Ok(());
        }
        Err(close_fn)
    })
}

struct OwnInvokeDeliveryGuard(Option<u64>);

impl OwnInvokeDeliveryGuard {
    fn set(val: Option<u64>) -> Self {
        let prev = DELIVERING_OWN_INVOKE_EVENT.with(|c| c.replace(val));
        Self(prev)
    }
}

impl Drop for OwnInvokeDeliveryGuard {
    fn drop(&mut self) {
        DELIVERING_OWN_INVOKE_EVENT.with(|c| c.set(self.0));
    }
}

struct CaptureScopeGuard {
    prev_mode: CaptureMode,
}

impl CaptureScopeGuard {
    fn enter_mode(registry_id: u64, mode: CaptureMode) -> Self {
        let prev_mode = ACTIVE_BATCH_CHANGES.with(|slot| {
            let mut guard = slot.borrow_mut();
            if let Some(col) = guard.as_mut()
                && col.registry_id == registry_id
            {
                let prev = col.capture_mode;
                col.capture_mode = mode;
                return prev;
            }
            CaptureMode::Off
        });
        Self { prev_mode }
    }

    fn enter(registry_id: u64) -> Self {
        Self::enter_mode(registry_id, CaptureMode::Invoke)
    }

    fn enter_settle(registry_id: u64, source: ChangeSource) -> Self {
        Self::enter_mode(registry_id, CaptureMode::Settle(source))
    }
}

impl Drop for CaptureScopeGuard {
    fn drop(&mut self) {
        ACTIVE_BATCH_CHANGES.with(|slot| {
            if let Some(col) = slot.borrow_mut().as_mut() {
                col.capture_mode = self.prev_mode;
            }
        });
    }
}

struct SourceResetGuard(Option<ChangeSource>);

impl Drop for SourceResetGuard {
    fn drop(&mut self) {
        ACTIVE_SOURCE.with(|slot| slot.set(self.0));
    }
}

/// Executes `f` with the thread-local causal [`ChangeSource`] set to `source`.
pub fn with_source<R>(source: ChangeSource, f: impl FnOnce() -> R) -> R {
    let previous = ACTIVE_SOURCE.with(|slot| slot.replace(Some(source)));
    let _guard = SourceResetGuard(previous);
    f()
}

/// Returns the ambient [`ChangeSource`] if currently executing inside [`with_source`].
pub fn current_change_source() -> Option<ChangeSource> {
    ACTIVE_SOURCE.with(Cell::get)
}

/// Result returned by a component's action handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionOutcome {
    /// Action ran synchronously without cancellation or error.
    Ok,
    /// Action was accepted and dispatched asynchronously; skip synchronous `did-not-take` failure.
    Pending,
    /// Action was canceled by a change handler (maps to `"canceled"`).
    Canceled,
    /// Action failed with an error message string.
    Error(String),
}

impl From<()> for ActionOutcome {
    fn from(_: ()) -> Self {
        Self::Ok
    }
}

impl From<bool> for ActionOutcome {
    fn from(ok: bool) -> Self {
        if ok { Self::Ok } else { Self::Canceled }
    }
}

impl From<Result<(), String>> for ActionOutcome {
    fn from(res: Result<(), String>) -> Self {
        match res {
            Ok(()) => Self::Ok,
            Err(msg) => Self::Error(msg),
        }
    }
}

pub type ActionHandler = Arc<dyn Fn(&[Value]) -> ActionOutcome + Send + Sync>;
pub type ContextActionHandler =
    Arc<dyn Fn(&ActionContext, &[Value]) -> ActionOutcome + Send + Sync>;
pub type LabelFn = Arc<dyn Fn() -> Option<String> + Send + Sync>;
pub type StateFn = Arc<dyn Fn() -> BTreeMap<String, Value> + Send + Sync>;
pub type ItemsFn = Arc<dyn Fn() -> Vec<AgentItem> + Send + Sync>;
pub type TextFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
pub type BoolFn = Arc<dyn Fn() -> bool + Send + Sync>;
pub type VersionFn = Arc<dyn Fn() -> u64 + Send + Sync>;
pub type ObserveListener = Arc<dyn Fn(&ObservedChange) + Send + Sync>;
pub type SettleHook = Arc<dyn Fn() + Send + Sync>;
pub type ConfirmRequestHook = Arc<dyn Fn(&AgentActionRequest, &str) + Send + Sync>;
pub type HostApprovalHook = Arc<dyn Fn(&str, &AgentActionRequest) + Send + Sync>;
pub type ClosedProbeHook = Arc<dyn Fn(&AgentRegistry) + Send + Sync>;

/// Lifecycle status of an out-of-band host approval request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
}

/// Snapshot of a pending/resolved out-of-band host approval request for host UI rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingApprovalInfo {
    pub id: String,
    pub request: AgentActionRequest,
    pub expires_at_secs: u64,
    pub status: ApprovalStatus,
}

/// Execution context passed to [`ComponentDescriptor::action_with_context`] handlers.
///
/// Gives action closures direct access to the control's assigned runtime `ref` and
/// instance `id` plus [`Self::emit_change`] / [`Self::emit_commit`] helpers without
/// manually pinning `.id(...)` or cloning [`AgentRegistry`].
#[derive(Clone, Debug)]
pub struct ActionContext {
    registry: AgentRegistry,
    r#ref: String,
    id: String,
}

impl ActionContext {
    /// Returns the component's internal instance `id` (explicit or auto-generated).
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the component's stable runtime `ref` (e.g. `"c1"`).
    pub fn ref_id(&self) -> &str {
        &self.r#ref
    }

    /// Returns the owning [`AgentRegistry`].
    pub fn registry(&self) -> &AgentRegistry {
        &self.registry
    }

    /// Emits a state transition event for this component using the current ambient
    /// [`ChangeSource`] (which is [`ChangeSource::Agent`] inside `act()`), falling
    /// back to [`ChangeSource::Agent`] if called outside [`with_source`].
    pub fn emit_change(
        &self,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
    ) {
        let source = current_change_source().unwrap_or(ChangeSource::Agent);
        self.registry
            .emit_change(&self.id, key, value, previous, reason, source);
    }

    /// Emits a state transition event for this component with an explicit [`ChangeSource`].
    pub fn emit_change_with_source(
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

    /// Records a commit event on this component for post-action settle verification.
    pub fn emit_commit(&self) {
        self.registry.emit_commit(&self.id);
    }
}

/// Descriptor used to register a semantic UI control with [`AgentRegistry`].
#[derive(Clone)]
pub struct ComponentDescriptor {
    pub id: Option<String>,
    pub test_id: Option<String>,
    pub test_id_fn: Option<LabelFn>,
    pub component: String,
    pub label: Option<LabelFn>,
    pub state: StateFn,
    pub actions: Vec<(String, ActionHandler)>,
    context_actions: Vec<(String, ContextActionHandler)>,
    action_order: Vec<String>,
    pub items: Option<ItemsFn>,
    pub text: Option<TextFn>,
    pub disabled: Option<BoolFn>,
    pub hidden: Option<BoolFn>,
    pub pending: Option<BoolFn>,
    pub error: Option<LabelFn>,
    pub secret: bool,
    pub closed: bool,
    pub reveals: bool,
    pub auto_observe: bool,
    pub confirm: Option<String>,
    pub scope: AgentScopeMeta,
    pub version: Option<VersionFn>,
    pub controlled_keys: Vec<String>,
}

impl ComponentDescriptor {
    pub fn new(component: impl Into<String>) -> Self {
        Self {
            id: None,
            test_id: None,
            test_id_fn: None,
            component: component.into(),
            label: None,
            state: Arc::new(BTreeMap::new),
            actions: Vec::new(),
            context_actions: Vec::new(),
            action_order: Vec::new(),
            items: None,
            text: None,
            disabled: None,
            hidden: None,
            pending: None,
            error: None,
            secret: false,
            closed: false,
            reveals: false,
            auto_observe: false,
            confirm: None,
            scope: AgentScopeMeta::default(),
            version: None,
            controlled_keys: Vec::new(),
        }
    }

    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Associates a stable `nsh test` `testID` with this control so dev-time
    /// workflows can bridge from semantic refs to `nsh test --attach` (`id:<testId>`).
    pub fn test_id(mut self, test_id: impl Into<String>) -> Self {
        let tid = test_id.into();
        self.test_id = if tid.trim().is_empty() {
            None
        } else {
            Some(tid)
        };
        self
    }

    /// Dynamically resolves the `testID` advertised in snapshots (e.g. only once
    /// a native view binder has actually attached `.test_id(...)` to a rendered element).
    pub fn test_id_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.test_id_fn = Some(Arc::new(f));
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        let label = label.into();
        self.label = Some(Arc::new(move || Some(label.clone())));
        self
    }

    pub fn label_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.label = Some(Arc::new(f));
        self
    }

    pub fn state(mut self, state: BTreeMap<String, Value>) -> Self {
        self.state = Arc::new(move || state.clone());
        self
    }

    pub fn state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.state = Arc::new(f);
        self
    }

    pub fn action<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        let name = name.into();
        let wrapped: ActionHandler = Arc::new(move |args| handler(args).into());
        self.context_actions.retain(|(k, _)| k != &name);
        if let Some(existing) = self.actions.iter_mut().find(|(k, _)| k == &name) {
            existing.1 = wrapped;
        } else {
            self.actions.push((name.clone(), wrapped));
        }
        if !self.action_order.iter().any(|k| k == &name) {
            self.action_order.push(name);
        }
        self
    }

    /// Registers an action handler that receives an [`ActionContext`] providing the
    /// component's assigned `id`, `ref_id`, and `emit_change` / `emit_commit` helpers.
    pub fn action_with_context<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        let name = name.into();
        let wrapped: ContextActionHandler = Arc::new(move |ctx, args| handler(ctx, args).into());
        self.actions.retain(|(k, _)| k != &name);
        if let Some(existing) = self.context_actions.iter_mut().find(|(k, _)| k == &name) {
            existing.1 = wrapped;
        } else {
            self.context_actions.push((name.clone(), wrapped));
        }
        if !self.action_order.iter().any(|k| k == &name) {
            self.action_order.push(name);
        }
        self
    }

    pub fn items(mut self, items: Vec<AgentItem>) -> Self {
        self.items = Some(Arc::new(move || items.clone()));
        self
    }

    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    {
        self.items = Some(Arc::new(f));
        self
    }

    pub fn text(mut self, lines: Vec<String>) -> Self {
        self.text = Some(Arc::new(move || lines.clone()));
        self
    }

    pub fn text_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<String> + Send + Sync + 'static,
    {
        self.text = Some(Arc::new(f));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = Some(Arc::new(move || disabled));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled = Some(Arc::new(f));
        self
    }

    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = Some(Arc::new(move || hidden));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden = Some(Arc::new(f));
        self
    }

    /// Marks the control's async `pending` state (exposed as `"pending": true` when active).
    pub fn pending(mut self, pending: bool) -> Self {
        self.pending = Some(Arc::new(move || pending));
        self
    }

    /// Dynamic async `pending` predicate (exposed as `"pending": true` when returning `true`).
    pub fn pending_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.pending = Some(Arc::new(f));
        self
    }

    /// Sets a static validation/operation error message exposed under `"error"`.
    pub fn error(mut self, msg: impl Into<String>) -> Self {
        let msg = msg.into();
        self.error = Some(Arc::new(move || {
            if msg.is_empty() {
                None
            } else {
                Some(msg.clone())
            }
        }));
        self
    }

    /// Dynamic validation/operation error provider exposed under `"error"` when non-empty.
    pub fn error_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.error = Some(Arc::new(f));
        self
    }

    pub fn secret(mut self, secret: bool) -> Self {
        self.secret = secret;
        self
    }

    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    pub fn reveals(mut self, reveals: bool) -> Self {
        self.reveals = reveals;
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn scope(mut self, scope: AgentScopeMeta) -> Self {
        self.scope = scope;
        self
    }

    pub fn row(mut self, row: impl Into<String>) -> Self {
        let r = row.into();
        self.scope.row = if r.is_empty() { None } else { Some(r) };
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        let binding = AgentRevealBinding::new(revealer, value);
        self.scope = self.scope.merge(&AgentScopeMeta {
            reveal: Some(binding),
            ..Default::default()
        });
        self
    }

    pub fn reveal_by_with_action(
        mut self,
        revealer: impl Into<String>,
        value: impl Into<Value>,
        action: impl Into<String>,
    ) -> Self {
        let binding = AgentRevealBinding::new(revealer, value).with_action(action);
        self.scope = self.scope.merge(&AgentScopeMeta {
            reveal: Some(binding),
            ..Default::default()
        });
        self
    }

    pub fn version_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        self.version = Some(Arc::new(f));
        self
    }

    pub fn controlled_keys<I, S>(mut self, keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.controlled_keys = keys.into_iter().map(Into::into).collect();
        self
    }

    /// Automatically diffs pre/post action state during `act()` and emits
    /// `ObservedChange` events whenever the handler didn't already call
    /// `emit_change` manually.
    pub fn auto_observe(mut self, enabled: bool) -> Self {
        self.auto_observe = enabled;
        self
    }
}

/// Descriptor for declaring a cold-start `offPage: true` semantic control stub
/// before its conditional child subtree has mounted for the first time.
///
/// When the live child component mounts later inside a matching reveal chain, it
/// automatically reclaims the declared `ref` and replaces the stub.
#[derive(Clone, Debug)]
pub struct OffPageDescriptor {
    pub id: Option<String>,
    pub component: String,
    pub label: Option<String>,
    pub secret: bool,
    pub closed: bool,
    pub reveals: bool,
    pub confirm: Option<String>,
    pub items: Vec<AgentItem>,
    pub actions: Vec<String>,
    pub scope: AgentScopeMeta,
}

impl OffPageDescriptor {
    pub fn new(component: impl Into<String>) -> Self {
        Self {
            id: None,
            component: component.into(),
            label: None,
            secret: false,
            closed: false,
            reveals: false,
            confirm: None,
            items: Vec::new(),
            actions: Vec::new(),
            scope: AgentScopeMeta::default(),
        }
    }

    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.scope.section = Some(section.into());
        self
    }

    pub fn row(mut self, row: impl Into<String>) -> Self {
        let r = row.into();
        self.scope.row = if r.is_empty() { None } else { Some(r) };
        self
    }

    pub fn secret(mut self, secret: bool) -> Self {
        self.secret = secret;
        self
    }

    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    pub fn reveals(mut self, reveals: bool) -> Self {
        self.reveals = reveals;
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn items(mut self, items: Vec<AgentItem>) -> Self {
        self.items = items;
        self
    }

    pub fn actions<I, S>(mut self, actions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.actions = actions.into_iter().map(Into::into).collect();
        self
    }

    pub fn scope(mut self, scope: AgentScopeMeta) -> Self {
        self.scope = scope;
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        let binding = AgentRevealBinding::new(revealer, value);
        self.scope = self.scope.merge(&AgentScopeMeta {
            reveal: Some(binding),
            ..Default::default()
        });
        self
    }

    pub fn reveal_by_with_action(
        mut self,
        revealer: impl Into<String>,
        value: impl Into<Value>,
        action: impl Into<String>,
    ) -> Self {
        let binding = AgentRevealBinding::new(revealer, value).with_action(action);
        self.scope = self.scope.merge(&AgentScopeMeta {
            reveal: Some(binding),
            ..Default::default()
        });
        self
    }
}

fn default_actions_for_component(component: &str) -> Vec<String> {
    match component.trim().to_ascii_lowercase().as_str() {
        "button" | "action" | "link" => vec!["click".to_string()],
        "switch" | "checkbox" | "toggle" => {
            vec!["setChecked".to_string(), "toggle".to_string()]
        }
        "tabs" | "select" | "radio" | "segmented" => vec!["setValue".to_string()],
        "input" | "textarea" | "search" => vec!["setValue".to_string(), "clear".to_string()],
        "combobox" => vec![
            "setQuery".to_string(),
            "select".to_string(),
            "clear".to_string(),
        ],
        "disclosure" | "dialog" | "sheet" | "popover" => vec![
            "setOpen".to_string(),
            "open".to_string(),
            "close".to_string(),
            "toggle".to_string(),
        ],
        _ => vec!["setValue".to_string(), "click".to_string()],
    }
}

/// Options for [`AgentRegistry::act_with_options`] and [`AgentRegistry::act_batch`].
#[derive(Default)]
pub struct ActOptions<'a> {
    pub allow: Option<&'a dyn Fn(&AgentActionRequest) -> bool>,
    pub allow_decision: Option<&'a dyn Fn(&AgentActionRequest) -> AllowDecision>,
    pub settle: Option<&'a dyn Fn()>,
    pub continue_on_error: bool,
    /// Optional causal source override (defaults to [`ChangeSource::Agent`]; used e.g. by
    /// [`AgentHistory::undo_last_batch`] to attribute undo actions to [`ChangeSource::Programmatic`]).
    pub source: Option<ChangeSource>,
}

#[derive(Clone)]
enum EntryAction {
    Plain(ActionHandler),
    WithContext(ContextActionHandler),
}

impl EntryAction {
    fn invoke(&self, ctx: &ActionContext, args: &[Value]) -> ActionOutcome {
        match self {
            Self::Plain(handler) => handler(args),
            Self::WithContext(handler) => handler(ctx, args),
        }
    }
}

struct LiveEntry {
    token: u64,
    r#ref: String,
    id: String,
    test_id: Option<String>,
    test_id_fn: Option<LabelFn>,
    explicit_id: bool,
    component: String,
    scope: AgentScopeMeta,
    label: Option<LabelFn>,
    state: StateFn,
    actions: Vec<(String, EntryAction)>,
    items: Option<ItemsFn>,
    text: Option<TextFn>,
    disabled: Option<BoolFn>,
    hidden: Option<BoolFn>,
    pending: Option<BoolFn>,
    error: Option<LabelFn>,
    secret: bool,
    closed: bool,
    reveals: bool,
    auto_observe: bool,
    confirm: Option<String>,
    version: Option<VersionFn>,
    controlled_keys: Vec<String>,
}

#[derive(Debug, Clone)]
struct ResolvedRevealLink {
    revealer_ref: Option<String>,
    revealer_id: Option<String>,
    revealer_target: Option<String>,
    value: Value,
    action: Option<String>,
}

#[derive(Debug, Clone)]
struct OffPageEntry {
    declared_token: Option<u64>,
    r#ref: String,
    id: String,
    explicit_id: bool,
    component: String,
    label: Option<String>,
    section: Option<String>,
    row: Option<String>,
    closed: bool,
    confirm: Option<String>,
    disabled: bool,
    items: Option<Vec<AgentItem>>,
    reveal_chain: Vec<ResolvedRevealLink>,
    snapshot: AgentComponent,
}

#[derive(Clone)]
struct ObserveSubscription {
    id: u64,
    options: ObserveOptions,
    listener: ObserveListener,
}

type SecretUnmountHook = Arc<dyn Fn(&str) + Send + Sync>;

struct RegistryInner {
    instance_id: u64,
    wire_instance_id: String,
    next_ref_num: u64,
    next_auto_id: u64,
    next_token: u64,
    next_sub_id: u64,
    next_settle_id: u64,
    commit_seq: u64,
    change_seq: u64,
    next_invoke_gen: u64,
    live_order: Vec<String>,
    entries_by_ref: HashMap<String, Arc<LiveEntry>>,
    entries_by_id: HashMap<String, Arc<LiveEntry>>,
    off_page_order: Vec<String>,
    off_page_by_ref: HashMap<String, OffPageEntry>,
    subscriptions: Vec<ObserveSubscription>,
    last_commit_by_id: HashMap<String, u64>,
    last_change_by_id: HashMap<String, u64>,
    last_external_change_by_id_key: HashMap<(String, String), u64>,
    invocation_gen_by_id: HashMap<String, u64>,
    settle_hook: Option<SettleHook>,
    settle_listeners: Vec<(u64, SettleHook)>,
    two_phase_confirm: bool,
    confirm_token_ttl: Duration,
    confirm_request_hook: Option<ConfirmRequestHook>,
    host_approval_hook: Option<HostApprovalHook>,
    closed_probe_hook: Option<ClosedProbeHook>,
    app_name: Option<String>,
    windows: Vec<String>,
    confirm_key: Option<[u8; 32]>,
    consumed_confirm_nonces: HashMap<String, u64>,
    host_approvals: HashMap<String, (PendingApprovalInfo, Option<String>)>,
    next_secret_unmount_id: u64,
    secret_unmount_listeners: Vec<(u64, SecretUnmountHook)>,
    /// Count of active `act_batch` executions across all threads; while > 0, secret
    /// unmounts from ANY thread are recorded in `active_batch_unmounted_secret_refs`
    /// and cleared automatically once the last active batch completes.
    active_batch_count: usize,
    active_batch_unmounted_secret_refs: HashSet<String>,
    active_batch_unmounted_hidden_refs: HashSet<String>,
}

impl RegistryInner {
    fn new() -> Self {
        let instance_id = NEXT_REGISTRY_ID.fetch_add(1, Ordering::Relaxed);
        let wire_nonce = crate::guard::try_next_confirm_nonce_hex()
            .unwrap_or_else(|_| format!("pid{}", std::process::id()));
        Self {
            instance_id,
            wire_instance_id: format!("{wire_nonce}-{instance_id}"),
            next_ref_num: 1,
            next_auto_id: 1,
            next_token: 1,
            next_sub_id: 1,
            next_settle_id: 1,
            commit_seq: 0,
            change_seq: 0,
            next_invoke_gen: 0,
            live_order: Vec::new(),
            entries_by_ref: HashMap::new(),
            entries_by_id: HashMap::new(),
            off_page_order: Vec::new(),
            off_page_by_ref: HashMap::new(),
            subscriptions: Vec::new(),
            last_commit_by_id: HashMap::new(),
            last_change_by_id: HashMap::new(),
            last_external_change_by_id_key: HashMap::new(),
            invocation_gen_by_id: HashMap::new(),
            settle_hook: None,
            settle_listeners: Vec::new(),
            two_phase_confirm: false,
            confirm_token_ttl: DEFAULT_CONFIRM_TOKEN_TTL,
            confirm_request_hook: None,
            host_approval_hook: None,
            closed_probe_hook: None,
            app_name: None,
            windows: Vec::new(),
            confirm_key: None,
            consumed_confirm_nonces: HashMap::new(),
            host_approvals: HashMap::new(),
            next_secret_unmount_id: 1,
            secret_unmount_listeners: Vec::new(),
            active_batch_count: 0,
            active_batch_unmounted_secret_refs: HashSet::new(),
            active_batch_unmounted_hidden_refs: HashSet::new(),
        }
    }

    fn snapshot_live_entries(&self) -> Vec<Arc<LiveEntry>> {
        self.live_order
            .iter()
            .filter_map(|r| self.entries_by_ref.get(r).cloned())
            .collect()
    }

    fn snapshot_off_page_entries(&self) -> Vec<OffPageEntry> {
        self.off_page_order
            .iter()
            .filter_map(|r| self.off_page_by_ref.get(r).cloned())
            .collect()
    }

    fn remove_off_page(&mut self, ref_id: &str) -> Option<OffPageEntry> {
        let removed = self.off_page_by_ref.remove(ref_id);
        if removed.is_some() {
            self.off_page_order.retain(|r| r != ref_id);
        }
        removed
    }

    fn insert_off_page(&mut self, entry: OffPageEntry) {
        let ref_id = entry.r#ref.clone();
        if !self.off_page_by_ref.contains_key(&ref_id) {
            self.off_page_order.push(ref_id.clone());
        }
        self.off_page_by_ref.insert(ref_id, entry);
    }

    fn purge_off_page_depending_on(
        &mut self,
        revealer_id: &str,
        revealer_ref: &str,
        revealer_label: Option<&str>,
    ) {
        let label_needle = revealer_label
            .map(|l| l.trim().to_lowercase())
            .filter(|l| !l.is_empty());
        let to_purge: Vec<(String, String, Option<String>)> = self
            .off_page_by_ref
            .values()
            .filter(|off| {
                off.reveal_chain.iter().any(|link| {
                    link.revealer_id.as_deref() == Some(revealer_id)
                        || link.revealer_ref.as_deref() == Some(revealer_ref)
                        || link.revealer_target.as_deref().is_some_and(|t| {
                            t == revealer_id
                                || t == revealer_ref
                                || label_needle
                                    .as_deref()
                                    .is_some_and(|l| l == t.trim().to_lowercase())
                        })
                })
            })
            .map(|off| (off.id.clone(), off.r#ref.clone(), off.label.clone()))
            .collect();

        for (child_id, child_ref, child_label) in to_purge {
            self.remove_off_page(&child_ref);
            self.purge_off_page_depending_on(&child_id, &child_ref, child_label.as_deref());
        }
    }
}

/// Thread-safe, clonable `Arc`-backed registry implementing the `nsh-agent/0.2` protocol.
#[derive(Clone)]
pub struct AgentRegistry {
    inner: Arc<Mutex<RegistryInner>>,
}

impl Default for AgentRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for AgentRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("AgentRegistry")
            .field("live_count", &guard.entries_by_ref.len())
            .field("off_page_count", &guard.off_page_by_ref.len())
            .field("subscriptions", &guard.subscriptions.len())
            .finish()
    }
}

/// RAII guard returned by [`AgentRegistry::register`].
///
/// Dropping the guard unmounts the component, either retaining an `offPage: true`
/// entry if its immediate revealer is still alive or cascade-purging dependent
/// `offPage` entries when a revealer tears down.
pub struct RegistrationGuard {
    registry: AgentRegistry,
    token: u64,
    r#ref: String,
    id: String,
    is_declaration: bool,
    active: bool,
}

impl RegistrationGuard {
    /// Returns the component's stable runtime `ref` (e.g. `"c1"`).
    pub fn ref_id(&self) -> &str {
        &self.r#ref
    }

    /// Returns the component's internal instance `id`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the monotonic registration token uniquely identifying this mount instance.
    pub fn registration_token(&self) -> u64 {
        self.token
    }

    /// Emits a state transition event for this component.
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

    /// Emits a state transition event using [`current_change_source`] if inside `act()`,
    /// falling back to `default_source` otherwise.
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

    /// Records a commit event on this component for post-action settle verification.
    pub fn emit_commit(&self) {
        self.registry.emit_commit(&self.id);
    }

    /// Explicitly unregisters this component immediately.
    pub fn unregister(mut self) {
        if self.active {
            self.active = false;
            if self.is_declaration {
                self.registry
                    .remove_declared_off_page(self.token, &self.r#ref);
            } else {
                self.registry
                    .unregister_entry(self.token, &self.id, &self.r#ref);
            }
        }
    }
}

impl Drop for RegistrationGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            if self.is_declaration {
                self.registry
                    .remove_declared_off_page(self.token, &self.r#ref);
            } else {
                self.registry
                    .unregister_entry(self.token, &self.id, &self.r#ref);
            }
        }
    }
}

/// RAII guard returned by [`AgentRegistry::observe`].
pub struct ObserveGuard {
    registry: AgentRegistry,
    sub_id: u64,
    active: bool,
}

impl ObserveGuard {
    /// Explicitly removes the subscription immediately.
    pub fn unsubscribe(mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_subscription(self.sub_id);
        }
    }
}

impl Drop for ObserveGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_subscription(self.sub_id);
        }
    }
}

/// RAII guard returned by [`AgentRegistry::on_secret_unmount`].
pub(crate) struct SecretUnmountGuard {
    registry: AgentRegistry,
    id: u64,
}

impl Drop for SecretUnmountGuard {
    fn drop(&mut self) {
        let mut inner = self
            .registry
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        inner
            .secret_unmount_listeners
            .retain(|(entry_id, _)| *entry_id != self.id);
    }
}

/// RAII guard returned by [`AgentRegistry::on_settle`].
pub struct SettleGuard {
    registry: AgentRegistry,
    id: u64,
    active: bool,
}

impl SettleGuard {
    /// Explicitly removes this settle listener immediately.
    pub fn unsubscribe(mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_settle_listener(self.id);
        }
    }
}

impl Drop for SettleGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_settle_listener(self.id);
        }
    }
}

impl AgentRegistry {
    /// Creates an empty `AgentRegistry`.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RegistryInner::new())),
        }
    }

    /// Returns the process-unique identifier for this registry instance.
    pub fn instance_id(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .instance_id
    }

    /// Returns a globally unique opaque wire identifier for this registry instance,
    /// advertised on IPC `ping` so clients can verify they reconnected to the exact
    /// same live registry instance without pathname/inode TOCTOU races.
    pub fn wire_instance_id(&self) -> String {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .wire_instance_id
            .clone()
    }

    /// Registers an RAII settle listener invoked after revealer expansion and after
    /// each action step inside `act()` / `act_batch()`.
    pub fn on_settle<F>(&self, hook: F) -> SettleGuard
    where
        F: Fn() + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_settle_id;
        inner.next_settle_id += 1;
        inner.settle_listeners.push((id, Arc::new(hook)));
        SettleGuard {
            registry: self.clone(),
            id,
            active: true,
        }
    }

    fn remove_settle_listener(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .settle_listeners
            .retain(|(entry_id, _)| *entry_id != id);
    }

    /// Configures a registry-wide settle hook invoked after revealer expansion and after
    /// each action in `act()` (e.g. to flush reactive effects or host layout updates).
    pub fn set_settle_hook<F>(&self, hook: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.settle_hook = Some(Arc::new(hook));
    }

    /// Clears any previously installed registry-wide settle hook.
    pub fn clear_settle_hook(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.settle_hook = None;
    }

    /// Registers a semantic control and returns an RAII [`RegistrationGuard`].
    ///
    /// If the component mounts inside a reveal chain matching a retained `offPage` entry,
    /// it automatically reclaims that entry's prior `ref`.
    pub fn register(&self, descriptor: ComponentDescriptor) -> RegistrationGuard {
        let initial_label = descriptor
            .label
            .as_ref()
            .and_then(|f| f())
            .filter(|s| !s.is_empty());

        let (live_snapshot, off_page_snapshot) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
            )
        };

        let reveal_chain =
            snapshot_reveal_chain(&descriptor.scope, &live_snapshot, &off_page_snapshot);

        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let token = inner.next_token;
        inner.next_token += 1;

        let explicit_id = descriptor.id.is_some();
        let id = descriptor.id.unwrap_or_else(|| {
            let n = inner.next_auto_id;
            inner.next_auto_id += 1;
            format!("{}-{n}", descriptor.component)
        });

        let matched_ref = find_matching_off_page(
            &inner.off_page_order,
            &inner.off_page_by_ref,
            &descriptor.component,
            &id,
            explicit_id,
            initial_label.as_deref(),
            descriptor.scope.section.as_deref(),
            &reveal_chain,
        );

        let r#ref = if let Some(reclaimed) = matched_ref {
            inner.remove_off_page(&reclaimed);
            if !inner.entries_by_ref.contains_key(&reclaimed) {
                reclaimed
            } else {
                let n = inner.next_ref_num;
                inner.next_ref_num += 1;
                format!("c{n}")
            }
        } else {
            let n = inner.next_ref_num;
            inner.next_ref_num += 1;
            format!("c{n}")
        };

        let merged_actions = merge_descriptor_actions(
            descriptor.actions,
            descriptor.context_actions,
            descriptor.action_order,
        );

        let entry = Arc::new(LiveEntry {
            token,
            r#ref: r#ref.clone(),
            id: id.clone(),
            test_id: descriptor.test_id,
            test_id_fn: descriptor.test_id_fn,
            explicit_id,
            component: descriptor.component,
            scope: descriptor.scope,
            label: descriptor.label,
            state: descriptor.state,
            actions: merged_actions,
            items: descriptor.items,
            text: descriptor.text,
            disabled: descriptor.disabled,
            hidden: descriptor.hidden,
            pending: descriptor.pending,
            error: descriptor.error,
            secret: descriptor.secret,
            closed: descriptor.closed,
            reveals: descriptor.reveals,
            auto_observe: descriptor.auto_observe,
            confirm: descriptor.confirm,
            version: descriptor.version,
            controlled_keys: descriptor.controlled_keys,
        });

        let replaced_for_cleanup =
            if explicit_id && let Some(prev) = inner.entries_by_id.get(&id).cloned() {
                if prev.r#ref != r#ref {
                    inner.entries_by_ref.remove(&prev.r#ref);
                    inner.live_order.retain(|r| r != &prev.r#ref);
                }
                let listeners: Vec<SecretUnmountHook> = inner
                    .secret_unmount_listeners
                    .iter()
                    .map(|(_, cb)| Arc::clone(cb))
                    .collect();
                let any_active_batch = inner.active_batch_count > 0;
                Some((prev, listeners, any_active_batch))
            } else {
                None
            };

        if !inner.entries_by_ref.contains_key(&r#ref) {
            inner.live_order.push(r#ref.clone());
        }
        inner
            .entries_by_ref
            .insert(r#ref.clone(), Arc::clone(&entry));
        inner.entries_by_id.insert(id.clone(), entry);
        drop(inner);

        // Apply the same masked/secret unmount cleanup on replacement as on normal unmount
        // so `AgentHistory` and active batch redaction never retain unredacted masked state.
        if let Some((prev, secret_unmount_listeners, any_active_batch)) = replaced_for_cleanup {
            let registry_id = self.instance_id();
            let in_active_batch = ACTIVE_BATCH_CHANGES.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|c| c.registry_id == registry_id)
            });
            let has_secret_listeners = !secret_unmount_listeners.is_empty();
            let was_secret = prev.secret
                || prev.scope.secret.unwrap_or(false)
                || ((in_active_batch || any_active_batch || has_secret_listeners)
                    && (std::thread::panicking()
                        || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let raw = read_raw_state(&prev);
                            is_secret(&prev, &raw)
                        }))
                        .unwrap_or(true)));
            if was_secret {
                for cb in &secret_unmount_listeners {
                    cb(&prev.r#ref);
                }
                if any_active_batch {
                    let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if inner.active_batch_count > 0 {
                        inner
                            .active_batch_unmounted_secret_refs
                            .insert(prev.r#ref.clone());
                    }
                }
                if in_active_batch {
                    ACTIVE_BATCH_CHANGES.with(|slot| {
                        if let Some(col) = slot.borrow_mut().as_mut()
                            && col.registry_id == registry_id
                        {
                            col.unmounted_secret_refs.insert(prev.r#ref.clone());
                        }
                    });
                }
            }
            let was_hidden = if std::thread::panicking() {
                prev.scope.hidden.unwrap_or(false)
            } else {
                Self::is_hidden_fail_closed(&prev)
            };
            if was_hidden {
                if any_active_batch {
                    let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if inner.active_batch_count > 0 {
                        inner
                            .active_batch_unmounted_hidden_refs
                            .insert(prev.r#ref.clone());
                    }
                }
                if in_active_batch {
                    ACTIVE_BATCH_CHANGES.with(|slot| {
                        if let Some(col) = slot.borrow_mut().as_mut()
                            && col.registry_id == registry_id
                        {
                            col.unmounted_hidden_refs.insert(prev.r#ref.clone());
                        }
                    });
                }
            }
        }

        RegistrationGuard {
            registry: self.clone(),
            token,
            r#ref,
            id,
            is_declaration: false,
            active: true,
        }
    }

    /// Declares a cold-start `offPage: true` stub for a conditional subtree that has
    /// not mounted yet.
    ///
    /// If a matching live control or matching `offPage` entry is already present,
    /// returns a passive guard preserving the existing `ref`. When the real control
    /// later mounts under a matching reveal chain, it reclaims the declared `ref`.
    pub fn declare_off_page(&self, descriptor: OffPageDescriptor) -> RegistrationGuard {
        let initial_label = descriptor.label.clone().filter(|s| !s.is_empty());

        let (live_snapshot, off_page_snapshot) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
            )
        };

        let reveal_chain =
            snapshot_reveal_chain(&descriptor.scope, &live_snapshot, &off_page_snapshot);

        // If a live entry already matches, do not shadow or overwrite it.
        if let Some(explicit) = descriptor.id.as_deref()
            && let Some(live) = live_snapshot
                .iter()
                .find(|e| e.explicit_id && e.id == explicit)
        {
            return RegistrationGuard {
                registry: self.clone(),
                token: 0,
                r#ref: live.r#ref.clone(),
                id: live.id.clone(),
                is_declaration: true,
                active: false,
            };
        }
        if !reveal_chain.is_empty()
            && descriptor.id.is_none()
            && let Some(live) = live_snapshot.iter().find(|e| {
                !e.explicit_id
                    && e.component == descriptor.component
                    && read_label(e) == initial_label
                    && non_empty_opt(e.scope.section.as_deref())
                        == non_empty_opt(descriptor.scope.section.as_deref())
                    && same_reveal_chain(
                        &snapshot_reveal_chain(&e.scope, &live_snapshot, &off_page_snapshot),
                        &reveal_chain,
                    )
            })
        {
            return RegistrationGuard {
                registry: self.clone(),
                token: 0,
                r#ref: live.r#ref.clone(),
                id: live.id.clone(),
                is_declaration: true,
                active: false,
            };
        }

        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let explicit_id = descriptor.id.is_some();
        let probe_id = descriptor.id.clone().unwrap_or_default();
        if let Some(existing_ref) = find_matching_off_page(
            &inner.off_page_order,
            &inner.off_page_by_ref,
            &descriptor.component,
            &probe_id,
            explicit_id,
            initial_label.as_deref(),
            descriptor.scope.section.as_deref(),
            &reveal_chain,
        ) {
            let existing_id = inner
                .off_page_by_ref
                .get(&existing_ref)
                .map(|o| o.id.clone())
                .unwrap_or(probe_id);
            return RegistrationGuard {
                registry: self.clone(),
                token: 0,
                r#ref: existing_ref,
                id: existing_id,
                is_declaration: true,
                active: false,
            };
        }

        let token = inner.next_token;
        inner.next_token += 1;

        let id = descriptor.id.unwrap_or_else(|| {
            let n = inner.next_auto_id;
            inner.next_auto_id += 1;
            format!("{}-{n}", descriptor.component)
        });
        let n = inner.next_ref_num;
        inner.next_ref_num += 1;
        let r#ref = format!("c{n}");

        let section = non_empty_opt(descriptor.scope.section.as_deref());
        let row = non_empty_opt(descriptor.scope.row.as_deref());
        let secret = descriptor.secret || descriptor.scope.secret == Some(true);
        let confirm = descriptor
            .confirm
            .filter(|s| !s.is_empty())
            .or_else(|| descriptor.scope.confirm.clone());
        let raw_items = if descriptor.items.is_empty() {
            None
        } else {
            Some(descriptor.items)
        };
        let (items_snap, more) = match &raw_items {
            Some(list) if !list.is_empty() => {
                if list.len() > MAX_SNAPSHOT_ITEMS {
                    (
                        Some(list[..MAX_SNAPSHOT_ITEMS].to_vec()),
                        Some(list.len() - MAX_SNAPSHOT_ITEMS),
                    )
                } else {
                    (Some(list.clone()), None)
                }
            }
            _ => (None, None),
        };
        let actions = if descriptor.actions.is_empty() {
            default_actions_for_component(&descriptor.component)
        } else {
            descriptor.actions
        };
        let mut state = BTreeMap::new();
        if secret {
            state.insert("value".to_string(), Value::String(REDACTED.to_string()));
        }

        let snapshot = AgentComponent {
            r#ref: r#ref.clone(),
            component: descriptor.component.clone(),
            label: initial_label.clone(),
            test_id: None,
            section: section.clone(),
            row: row.clone(),
            confirm: confirm.clone(),
            off_page: Some(true),
            reveals: descriptor.reveals.then_some(true),
            items: items_snap,
            more,
            text: None,
            actions,
            state,
        };

        let off_entry = OffPageEntry {
            declared_token: Some(token),
            r#ref: r#ref.clone(),
            id: id.clone(),
            explicit_id,
            component: descriptor.component,
            label: initial_label,
            section,
            row,
            closed: descriptor.closed,
            confirm,
            disabled: false,
            items: raw_items,
            reveal_chain,
            snapshot,
        };
        inner.insert_off_page(off_entry);

        RegistrationGuard {
            registry: self.clone(),
            token,
            r#ref,
            id,
            is_declaration: true,
            active: true,
        }
    }

    fn remove_declared_off_page(&self, token: u64, ref_id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let matches = inner
            .off_page_by_ref
            .get(ref_id)
            .is_some_and(|off| off.declared_token == Some(token));
        if matches {
            inner.remove_off_page(ref_id);
        }
    }

    fn unregister_entry(&self, token: u64, id: &str, ref_id: &str) {
        let (entry, live_snapshot, off_page_snapshot, secret_unmount_listeners, any_active_batch) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(existing) = inner.entries_by_ref.get(ref_id) else {
                return;
            };
            if existing.token != token {
                return;
            }
            let entry = inner.entries_by_ref.remove(ref_id).unwrap();
            inner.live_order.retain(|r| r != ref_id);
            if inner
                .entries_by_id
                .get(id)
                .is_some_and(|e| e.token == token)
            {
                inner.entries_by_id.remove(id);
            }
            inner.last_commit_by_id.remove(id);
            inner.last_change_by_id.remove(id);
            inner
                .last_external_change_by_id_key
                .retain(|(entry_id, _), _| entry_id != id);
            inner.invocation_gen_by_id.remove(id);

            let live_snapshot = inner.snapshot_live_entries();
            let off_page_snapshot = inner.snapshot_off_page_entries();
            let secret_unmount_listeners: Vec<SecretUnmountHook> = inner
                .secret_unmount_listeners
                .iter()
                .map(|(_, cb)| Arc::clone(cb))
                .collect();
            let any_active_batch = inner.active_batch_count > 0;
            (
                entry,
                live_snapshot,
                off_page_snapshot,
                secret_unmount_listeners,
                any_active_batch,
            )
        };

        // Evaluate callbacks strictly outside the lock.
        // Detect controls that were secret/masked at unmount (guarding reactive signal reads
        // with `catch_unwind` + `!panicking()` so Owner teardown never aborts on disposed signals).
        let registry_id = self.instance_id();
        let in_active_batch = ACTIVE_BATCH_CHANGES.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|c| c.registry_id == registry_id)
        });
        let has_secret_listeners = !secret_unmount_listeners.is_empty();
        // Fail closed when reading masking/hidden state during unmount: if a state or
        // hidden provider panics (e.g. disposed signal during teardown), treat the
        // control as secret/hidden rather than exposing potentially redacted values.
        let was_secret = entry.secret
            || entry.scope.secret.unwrap_or(false)
            || ((in_active_batch || any_active_batch || has_secret_listeners)
                && (std::thread::panicking()
                    || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let raw = read_raw_state(&entry);
                        is_secret(&entry, &raw)
                    }))
                    .unwrap_or(true)));
        if was_secret {
            for cb in &secret_unmount_listeners {
                cb(&entry.r#ref);
            }
            if any_active_batch {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if inner.active_batch_count > 0 {
                    inner
                        .active_batch_unmounted_secret_refs
                        .insert(entry.r#ref.clone());
                }
            }
            if in_active_batch {
                ACTIVE_BATCH_CHANGES.with(|slot| {
                    if let Some(col) = slot.borrow_mut().as_mut()
                        && col.registry_id == registry_id
                    {
                        col.unmounted_secret_refs.insert(entry.r#ref.clone());
                    }
                });
            }
        }
        let hidden = if std::thread::panicking() {
            entry.scope.hidden.unwrap_or(false)
        } else {
            Self::is_hidden_fail_closed(&entry)
        };
        if hidden {
            if any_active_batch {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if inner.active_batch_count > 0 {
                    inner
                        .active_batch_unmounted_hidden_refs
                        .insert(entry.r#ref.clone());
                }
            }
            if in_active_batch {
                ACTIVE_BATCH_CHANGES.with(|slot| {
                    if let Some(col) = slot.borrow_mut().as_mut()
                        && col.registry_id == registry_id
                    {
                        col.unmounted_hidden_refs.insert(entry.r#ref.clone());
                    }
                });
            }
        }
        let entry_label = read_label(&entry);
        let reveal_chain = snapshot_reveal_chain(&entry.scope, &live_snapshot, &off_page_snapshot);
        let immediate_revealer = reveal_chain.last();
        let should_retain = !hidden
            && immediate_revealer
                .is_some_and(|link| revealer_exists(link, &live_snapshot, &off_page_snapshot));

        if should_retain {
            let mut snap = serialize_entry(&entry);
            snap.off_page = Some(true);
            // Omit physical `testId` while retained off-page so `nsh test --attach` is never
            // pointed at an unmounted element; reclaimed automatically on remount.
            snap.test_id = None;
            let raw_state = read_raw_state(&entry);
            let off_entry = OffPageEntry {
                declared_token: None,
                r#ref: entry.r#ref.clone(),
                id: entry.id.clone(),
                explicit_id: entry.explicit_id,
                component: entry.component.clone(),
                label: entry_label.clone(),
                section: non_empty_opt(entry.scope.section.as_deref()),
                row: non_empty_opt(entry.scope.row.as_deref()),
                closed: entry.closed,
                confirm: effective_confirm(&entry),
                disabled: is_disabled(&entry, &raw_state),
                items: read_items(&entry),
                reveal_chain,
                snapshot: snap,
            };

            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let revealer_still_alive = off_entry.reveal_chain.last().is_some_and(|link| {
                let id_or_ref_present = link.revealer_id.as_deref().is_some_and(|rid| {
                    inner.entries_by_id.contains_key(rid)
                        || inner.off_page_by_ref.values().any(|o| o.id == rid)
                }) || link.revealer_ref.as_deref().is_some_and(|rref| {
                    inner.entries_by_ref.contains_key(rref)
                        || inner.off_page_by_ref.contains_key(rref)
                });
                if link.revealer_id.is_some() || link.revealer_ref.is_some() {
                    id_or_ref_present
                } else {
                    !inner.entries_by_ref.is_empty() || !inner.off_page_by_ref.is_empty()
                }
            });
            if revealer_still_alive && !inner.entries_by_ref.contains_key(&off_entry.r#ref) {
                inner.insert_off_page(off_entry);
            } else {
                inner.purge_off_page_depending_on(&entry.id, &entry.r#ref, entry_label.as_deref());
            }
        } else {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.purge_off_page_depending_on(&entry.id, &entry.r#ref, entry_label.as_deref());
        }
    }

    /// Emits a state transition event for the registered component with `id`.
    ///
    /// Hidden components never emit events; secret components have both `value`
    /// and `previous` replaced with `"[redacted]"`.
    pub fn emit_change(
        &self,
        id: &str,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
    ) {
        self.emit_change_with_redaction(
            id, None, key, value, previous, reason, source, false, true,
        );
    }

    /// Returns `true` if `id` is still live with the exact `token` from its registration.
    pub fn is_registration_live(&self, id: &str, token: u64) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .entries_by_id
            .get(id)
            .is_some_and(|entry| entry.token == token)
    }

    /// Emits a state transition event ONLY if `id` is still live with the exact registration `token`.
    #[allow(clippy::too_many_arguments)]
    pub fn emit_change_for_registration(
        &self,
        id: &str,
        token: u64,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
    ) {
        self.emit_change_with_redaction(
            id,
            Some(token),
            key,
            value,
            previous,
            reason,
            source,
            false,
            true,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_change_with_redaction(
        &self,
        id: &str,
        expected_token: Option<u64>,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
        force_secret: bool,
        count_as_domain_change: bool,
    ) {
        let (entry, subs) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = inner.entries_by_id.get(id).cloned() else {
                return;
            };
            if let Some(tok) = expected_token
                && entry.token != tok
            {
                return;
            }
            if count_as_domain_change {
                inner.change_seq += 1;
                let seq = inner.change_seq;
                inner.last_change_by_id.insert(id.to_string(), seq);
            }
            (entry, inner.subscriptions.clone())
        };

        if is_hidden(&entry) {
            return;
        }

        let raw_state = read_raw_state(&entry);
        let secret = force_secret || is_secret(&entry, &raw_state);
        let change = ObservedChange {
            r#ref: entry.r#ref.clone(),
            component: entry.component.clone(),
            id: entry.id.clone(),
            label: read_label(&entry),
            section: non_empty_opt(entry.scope.section.as_deref()),
            key: key.into(),
            value: redact_value(value, secret),
            previous: redact_value(previous, secret),
            reason: reason.into(),
            source,
        };

        // Any nested `emit_change` triggered inside an observer callback is NOT the
        // deferred invoke event being delivered; clear `DELIVERING_OWN_INVOKE_EVENT`
        // for the duration of this nested emission.
        let _clear_own_delivery = OwnInvokeDeliveryGuard::set(None);

        let from_observer = DELIVERING_TO_OBSERVERS.with(|c| c.get() > 0);
        let registry_id = self.instance_id();
        let captured_in_batch = if from_observer {
            false
        } else {
            ACTIVE_BATCH_CHANGES.with(|slot| {
                let mut guard = slot.borrow_mut();
                if let Some(col) = guard.as_mut()
                    && col.registry_id == registry_id
                {
                    let should_capture = match col.capture_mode {
                        CaptureMode::Off => false,
                        CaptureMode::Invoke => true,
                        CaptureMode::Settle(expected_src) => source == expected_src,
                    };
                    if should_capture {
                        col.changes.push(change.clone());
                        return true;
                    }
                }
                false
            })
        };
        if from_observer || (!captured_in_batch && source != ChangeSource::Agent) {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.change_seq += 1;
            let seq = inner.change_seq;
            inner
                .last_external_change_by_id_key
                .insert((id.to_string(), change.key.clone()), seq);
        }

        // Defer observer delivery whenever an `act` invocation or `run_settle` capture
        // window is active, when earlier deferred events are already queued for this
        // registry, OR while the shared deferred queue is draining (so nested batches and
        // observer-triggered changes preserve strict global FIFO chronological order
        // without ever polluting another batch's `ActResult.changes`).
        let capture_mode_for_reg = ACTIVE_BATCH_CHANGES.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|col| col.registry_id == registry_id)
                .map(|col| col.capture_mode)
                .unwrap_or(CaptureMode::Off)
        });
        let queued_behind_deferred = DEFERRED_OBSERVERS.with(|map| {
            let mut guard = map.borrow_mut();
            if let Some(st) = guard.get_mut(&registry_id)
                && (st.draining
                    || (!from_observer
                        && (capture_mode_for_reg != CaptureMode::Off || !st.queue.is_empty())))
            {
                let from_invoke = !from_observer && capture_mode_for_reg == CaptureMode::Invoke;
                let hist_groups = if from_observer {
                    Vec::new()
                } else {
                    current_history_groups()
                };
                st.queue
                    .push_back((Arc::clone(&entry), change.clone(), from_invoke, hist_groups));
                return true;
            }
            false
        });
        if queued_behind_deferred {
            return;
        }

        // Suspend batch capture during immediate observer delivery so writes triggered
        // synchronously by an `observe()` listener are NEVER captured into `ActResult.changes`,
        // while preserving `OwnInvokeDeliveryGuard` when this event itself came from `Invoke`
        // so `AgentHistory` still recognizes our own undo writes.
        let prev_capture_mode = ACTIVE_BATCH_CHANGES.with(|slot| {
            let mut guard = slot.borrow_mut();
            if let Some(col) = guard.as_mut()
                && col.registry_id == registry_id
            {
                let prev = col.capture_mode;
                col.capture_mode = CaptureMode::Off;
                Some(prev)
            } else {
                None
            }
        });
        struct RestoreCaptureMode {
            registry_id: u64,
            prev: Option<CaptureMode>,
        }
        impl Drop for RestoreCaptureMode {
            fn drop(&mut self) {
                if let Some(prev) = self.prev {
                    ACTIVE_BATCH_CHANGES.with(|slot| {
                        if let Some(col) = slot.borrow_mut().as_mut()
                            && col.registry_id == self.registry_id
                        {
                            col.capture_mode = prev;
                        }
                    });
                }
            }
        }
        let _restore_cap = RestoreCaptureMode {
            registry_id,
            prev: prev_capture_mode,
        };
        struct ObserverDeliveryGuard {
            prev_token: Option<(u64, u64)>,
        }
        impl ObserverDeliveryGuard {
            fn enter(registry_id: u64, token: u64) -> Self {
                DELIVERING_TO_OBSERVERS.with(|c| c.set(c.get() + 1));
                let prev_token =
                    CURRENT_OBSERVER_EVENT_TOKEN.with(|c| c.replace(Some((registry_id, token))));
                Self { prev_token }
            }
        }
        impl Drop for ObserverDeliveryGuard {
            fn drop(&mut self) {
                CURRENT_OBSERVER_EVENT_TOKEN.with(|c| c.set(self.prev_token));
                DELIVERING_TO_OBSERVERS.with(|c| c.set(c.get().saturating_sub(1)));
            }
        }
        let _obs_guard = ObserverDeliveryGuard::enter(registry_id, entry.token);
        let _own_delivery = if prev_capture_mode == Some(CaptureMode::Invoke) {
            Some(OwnInvokeDeliveryGuard::set(Some(registry_id)))
        } else {
            None
        };
        // Reset ambient `ChangeSource` to `Programmatic` while invoking subscribers so
        // observer-triggered writes (e.g. via `emit_change_auto`) never inherit `Agent`
        // and pollute `AgentHistory`, while preserving `change.source` on the delivered event.
        with_source(ChangeSource::Programmatic, || {
            for sub in subs {
                if matches_observe_options(&change, &sub.options) {
                    (sub.listener)(&change);
                }
            }
        });
    }

    /// Records a commit event on component `id` for settle verification.
    pub fn emit_commit(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.entries_by_id.contains_key(id) {
            inner.commit_seq += 1;
            let seq = inner.commit_seq;
            inner.last_commit_by_id.insert(id.to_string(), seq);
        }
    }

    /// Subscribes to [`ObservedChange`] transitions matching `options`.
    ///
    /// Dropping the returned [`ObserveGuard`] automatically unsubscribes.
    pub fn observe<F>(&self, listener: F, options: ObserveOptions) -> ObserveGuard
    where
        F: Fn(&ObservedChange) + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let sub_id = inner.next_sub_id;
        inner.next_sub_id += 1;
        inner.subscriptions.push(ObserveSubscription {
            id: sub_id,
            options,
            listener: Arc::new(listener),
        });
        ObserveGuard {
            registry: self.clone(),
            sub_id,
            active: true,
        }
    }

    fn remove_subscription(&self, sub_id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.subscriptions.retain(|sub| sub.id != sub_id);
    }

    /// Enables or disables stateless two-phase `confirmToken` issuance when no
    /// host `allow` callback approves `confirm`-gated actions.
    pub fn set_two_phase_confirm(&self, enabled: bool, ttl: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.two_phase_confirm = enabled;
        inner.confirm_token_ttl = if ttl.is_zero() {
            DEFAULT_CONFIRM_TOKEN_TTL
        } else {
            ttl
        };
    }

    /// Configures an optional non-blocking notification hook invoked whenever a step
    /// requires two-phase confirmation (`AgentErrorCode::ConfirmationRequired`).
    pub fn set_confirm_request_hook<F>(&self, hook: F)
    where
        F: Fn(&AgentActionRequest, &str) + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.confirm_request_hook = Some(Arc::new(hook));
    }

    /// Clears any previously installed confirmation request hook.
    pub fn clear_confirm_request_hook(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.confirm_request_hook = None;
    }

    /// Configures a host-side hook invoked when an action requires out-of-band human approval
    /// (`AllowDecision::RequireHostApproval`). Unlike `confirmToken`, no executable token is
    /// returned to the untrusted caller; the host UI must call [`Self::approve_request`] or
    /// [`Self::deny_request`] in-process.
    pub fn set_host_approval_hook<F>(&self, hook: F)
    where
        F: Fn(&str, &AgentActionRequest) + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.host_approval_hook = Some(Arc::new(hook));
    }

    /// Clears any previously installed out-of-band host approval hook.
    pub fn clear_host_approval_hook(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.host_approval_hook = None;
    }

    /// Configures an optional host hook invoked on demand when `query({ closed: true })`
    /// probes for cold-start unmounted or closed subtrees (e.g., to call `declare_off_page`).
    pub fn set_closed_probe_hook<F>(&self, hook: F)
    where
        F: Fn(&AgentRegistry) + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.closed_probe_hook = Some(Arc::new(hook));
    }

    /// Registers a scoped listener invoked whenever a secret/masked control unmounts,
    /// allowing attached [`AgentHistory`] instances to purge retained history immediately
    /// without unbounded registry-wide bookkeeping.
    pub(crate) fn on_secret_unmount<F>(&self, cb: F) -> SecretUnmountGuard
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_secret_unmount_id;
        inner.next_secret_unmount_id += 1;
        inner.secret_unmount_listeners.push((id, Arc::new(cb)));
        SecretUnmountGuard {
            registry: self.clone(),
            id,
        }
    }

    /// Returns `true` while an `act_batch` action invocation is actively capturing writes
    /// for this registry on the current thread (or delivering its own deferred invoke event
    /// to observers, excluding nested observer writes and independent settle callbacks).
    pub(crate) fn is_capturing_invoke_on_current_thread(&self) -> bool {
        if IN_RUN_SETTLE.with(|c| c.get() > 0) {
            return false;
        }
        let registry_id = self.instance_id();
        if DELIVERING_OWN_INVOKE_EVENT.with(|c| c.get() == Some(registry_id)) {
            return true;
        }
        ACTIVE_BATCH_CHANGES.with(|slot| {
            slot.borrow().as_ref().is_some_and(|col| {
                col.registry_id == registry_id && col.capture_mode == CaptureMode::Invoke
            })
        })
    }

    /// Returns whether the live control identified by `ref_id` is currently secret/masked.
    pub(crate) fn is_control_secret(&self, ref_id: &str) -> bool {
        let entry = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.entries_by_ref.get(ref_id).cloned()
        };
        let Some(entry) = entry else {
            return false;
        };
        let raw = read_raw_state(&entry);
        is_secret(&entry, &raw)
    }

    /// Returns whether the live component identified by `ref_id` enforces `closed: true` options.
    /// Returns `(closed, items)` for a live control by runtime `ref`, distinguishing
    /// an absent item provider (`None`) from a provider returning an empty list (`Some(vec![])`)
    /// and returning the full uncapped option list for exact-value closed-control undo validation.
    pub(crate) fn closed_control_items(
        &self,
        ref_id: &str,
    ) -> Option<(bool, Option<Vec<crate::types::AgentItem>>)> {
        let entry = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.entries_by_ref.get(ref_id).cloned()
        }?;
        Some((entry.closed, read_items(&entry)))
    }

    /// Clears any previously installed closed-subtree probe hook.
    pub fn clear_closed_probe_hook(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.closed_probe_hook = None;
    }

    /// Sets the logical application identifier reported by `ping` and socket discovery.
    pub fn set_app_name(&self, app: impl Into<String>) {
        let name = app.into();
        let trimmed = name.trim().to_string();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.app_name = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
    }

    /// Returns the configured logical application identifier, if any.
    pub fn app_name(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .app_name
            .clone()
    }

    /// Sets the active window identifiers/titles reported in `ping.windows`.
    pub fn set_windows(&self, windows: Vec<String>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.windows = windows;
    }

    /// Returns the configured window identifiers/titles reported in `ping.windows`.
    pub fn windows(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .windows
            .clone()
    }

    /// Marks a pending out-of-band host approval request as approved for a single execution.
    /// Returns `false` if the request does not exist, has expired, or was already resolved.
    pub fn approve_request(&self, approval_id: &str) -> bool {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .host_approvals
            .retain(|_, (info, _)| info.expires_at_secs >= now_secs);
        let Some((entry, _)) = inner.host_approvals.get_mut(approval_id) else {
            return false;
        };
        if entry.status != ApprovalStatus::Pending {
            return false;
        }
        entry.status = ApprovalStatus::Approved;
        true
    }

    /// Marks a pending out-of-band host approval request as denied.
    /// Returns `false` if the request does not exist, has expired, or was already resolved.
    pub fn deny_request(&self, approval_id: &str) -> bool {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .host_approvals
            .retain(|_, (info, _)| info.expires_at_secs >= now_secs);
        let Some((entry, _)) = inner.host_approvals.get_mut(approval_id) else {
            return false;
        };
        if entry.status != ApprovalStatus::Pending {
            return false;
        }
        entry.status = ApprovalStatus::Denied;
        true
    }

    /// Lists all non-expired pending out-of-band host approval requests for host UI rendering.
    pub fn pending_approvals(&self) -> Vec<PendingApprovalInfo> {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .host_approvals
            .retain(|_, (info, _)| info.expires_at_secs >= now_secs);
        inner
            .host_approvals
            .values()
            .filter(|(info, _)| info.status == ApprovalStatus::Pending)
            .map(|(info, _)| info.clone())
            .collect()
    }

    fn registry_confirm_key(&self) -> Result<[u8; 32], &'static str> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = inner.confirm_key {
            return Ok(key);
        }
        let key = try_generate_confirm_key()?;
        inner.confirm_key = Some(key);
        Ok(key)
    }

    fn mint_registry_confirm_token(
        &self,
        auth_req: &AgentActionRequest,
        ttl: Duration,
    ) -> Result<String, &'static str> {
        let key = self.registry_confirm_key()?;
        try_mint_confirm_token_with_key(auth_req, ttl, &key)
    }

    /// Mints a short-lived single-use `ct2` HMAC-SHA256 confirmation token scoped to this
    /// [`AgentRegistry`] instance (signed with this registry's per-instance CSPRNG key).
    ///
    /// Use this method when a host mints confirmation tokens for submission to this
    /// registry's `act()` / `act_batch()`. Standalone [`crate::mint_confirm_token`] signs
    /// with the process-wide key and is verified only by standalone [`crate::verify_confirm_token`].
    pub fn mint_confirm_token(
        &self,
        request: &AgentActionRequest,
        ttl: Duration,
    ) -> Result<String, &'static str> {
        self.mint_registry_confirm_token(request, ttl)
    }

    /// Verifies a confirmation token issued by this registry (without consuming its nonce).
    ///
    /// Unlike the standalone [`crate::verify_confirm_token`] helper (which uses the process-wide
    /// key), registry-issued tokens are signed with a per-registry CSPRNG key for isolation.
    pub fn verify_confirm_token(
        &self,
        token: &str,
        auth_req: &AgentActionRequest,
    ) -> Result<(), ConfirmTokenError> {
        let key = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.confirm_key.ok_or(ConfirmTokenError::Mismatch)?
        };
        let claims = verify_confirm_token_claims_with_key(token, auth_req, &key)?;
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner
            .consumed_confirm_nonces
            .get(&claims.nonce)
            .is_some_and(|&exp| exp >= now_secs)
        {
            return Err(ConfirmTokenError::Replayed);
        }
        Ok(())
    }

    fn verify_and_consume_confirm_token(
        &self,
        token: &str,
        auth_req: &AgentActionRequest,
    ) -> Result<(), ConfirmTokenError> {
        let key = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.confirm_key.ok_or(ConfirmTokenError::Mismatch)?
        };
        let claims = verify_confirm_token_claims_with_key(token, auth_req, &key)?;
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .consumed_confirm_nonces
            .retain(|_, &mut expiry| expiry >= now_secs);
        if inner.consumed_confirm_nonces.contains_key(&claims.nonce) {
            return Err(ConfirmTokenError::Replayed);
        }
        inner
            .consumed_confirm_nonces
            .insert(claims.nonce, claims.expiry_secs);
        Ok(())
    }

    /// Returns a semantic snapshot of visible live (and optionally `offPage`) controls,
    /// capped at `options.limit` (default `MAX_SNAPSHOT_COMPONENTS = 100`; `0` = unlimited)
    /// along with an optional `more` remainder count.
    pub fn snapshot_page(&self, options: &AgentSnapshotOptions) -> SnapshotResult {
        let include_off_page = options.include_off_page_or_default();
        let (live_entries, off_page_entries) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                if include_off_page {
                    inner.snapshot_off_page_entries()
                } else {
                    Vec::new()
                },
            )
        };

        let sec_needle = options
            .section
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);

        let mut list = Vec::new();
        for entry in live_entries {
            if is_hidden(&entry) {
                continue;
            }
            if let Some(needle) = &sec_needle {
                let matches = entry
                    .scope
                    .section
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(needle));
                if !matches {
                    continue;
                }
            }
            list.push(serialize_entry(&entry));
        }

        for off in off_page_entries {
            if let Some(needle) = &sec_needle {
                let matches = off
                    .section
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(needle));
                if !matches {
                    continue;
                }
            }
            list.push(off.snapshot);
        }

        let limit = options.limit.unwrap_or(MAX_SNAPSHOT_COMPONENTS);
        let more = if limit > 0 && list.len() > limit {
            let omitted = list.len() - limit;
            list.truncate(limit);
            Some(omitted)
        } else {
            None
        };

        SnapshotResult {
            components: list,
            more,
        }
    }

    /// Returns a semantic snapshot of all visible live (and optionally `offPage`) controls,
    /// capped by `options.limit` (default `MAX_SNAPSHOT_COMPONENTS = 100`).
    pub fn snapshot(&self, options: &AgentSnapshotOptions) -> Vec<AgentComponent> {
        self.snapshot_page(options).components
    }

    /// Queries registered components or performs uncapped item search when `options.within` is set.
    ///
    /// When `options.closed == Some(true)`, invokes any registered read-only host closed-probe hook
    /// (`set_closed_probe_hook`) so the host can lazily call `declare_off_page` for cold-start
    /// unmounted subtrees without mutating live UI state.
    pub fn query(&self, options: &AgentQueryOptions) -> AgentQueryResult {
        if options.closed == Some(true) {
            self.run_closed_probe_hook();
        }
        if let Some(within) = options.within.as_deref().filter(|s| !s.is_empty()) {
            let include_off_page = options.include_off_page_or_default();
            let (live_entries, off_page_entries) = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                (
                    inner.snapshot_live_entries(),
                    if include_off_page {
                        inner.snapshot_off_page_entries()
                    } else {
                        Vec::new()
                    },
                )
            };

            let needle = options
                .text
                .as_deref()
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty());

            if let TargetMatch::Found(live) = resolve_live_target(&live_entries, within, None) {
                let items = read_items(&live).unwrap_or_default();
                let filtered = filter_items(items, needle.as_deref());
                return AgentQueryResult {
                    components: vec![serialize_entry(&live)],
                    items: Some(filtered),
                };
            }

            if include_off_page
                && let TargetMatch::Found(off) =
                    resolve_off_page_target(&off_page_entries, within, None)
            {
                let items = off.items.clone().unwrap_or_default();
                let filtered = filter_items(items, needle.as_deref());
                return AgentQueryResult {
                    components: vec![off.snapshot.clone()],
                    items: Some(filtered),
                };
            }

            return AgentQueryResult {
                components: Vec::new(),
                items: Some(Vec::new()),
            };
        }

        let text = options
            .text
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let comp = options
            .component
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let sec = options
            .section
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());

        let components = self
            .snapshot(&AgentSnapshotOptions {
                section: None,
                include_off_page: options.include_off_page,
                limit: Some(0),
            })
            .into_iter()
            .filter(|c| {
                if let Some(comp_needle) = &comp
                    && c.component.to_lowercase() != *comp_needle
                {
                    return false;
                }
                if let Some(sec_needle) = &sec {
                    let matches = c
                        .section
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(sec_needle));
                    if !matches {
                        return false;
                    }
                }
                if let Some(text_needle) = &text {
                    let mut parts: Vec<&str> = vec![
                        &c.r#ref,
                        &c.component,
                        c.label.as_deref().unwrap_or(""),
                        c.section.as_deref().unwrap_or(""),
                        c.row.as_deref().unwrap_or(""),
                    ];
                    if let Some(lines) = &c.text {
                        for line in lines {
                            parts.push(line.as_str());
                        }
                    }
                    let hay = parts.join(" ").to_lowercase();
                    if !hay.contains(text_needle) {
                        return false;
                    }
                }
                true
            })
            .collect();

        AgentQueryResult {
            components,
            items: None,
        }
    }

    /// Executes semantic action steps sequentially with guardrails, synonyms,
    /// `expect` assertions, automatic `offPage`/`reveals` expansion, and fail-fast semantics.
    pub fn act(
        &self,
        steps: &[AgentStep],
        allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    ) -> Vec<AgentStepResult> {
        self.act_with_options(
            steps,
            ActOptions {
                allow,
                allow_decision: None,
                settle: None,
                continue_on_error: false,
                source: None,
            },
        )
    }

    /// Executes semantic action steps sequentially with custom [`ActOptions`] (including
    /// optional `allow_decision`, `settle` hook, and `continue_on_error`).
    pub fn act_with_options(
        &self,
        steps: &[AgentStep],
        options: ActOptions<'_>,
    ) -> Vec<AgentStepResult> {
        self.act_batch(steps, options).results
    }

    /// Executes semantic action steps sequentially and returns the full [`ActResult`]
    /// summary (`ok`, `stopped_at`, `appeared`, `changes`, and `results`).
    pub fn act_batch(&self, steps: &[AgentStep], options: ActOptions<'_>) -> ActResult {
        self.act_batch_inner(steps, options, false, None).0
    }

    /// Returns the originating registration token of the event currently being delivered
    /// to observers on this thread for this registry.
    pub(crate) fn current_observer_event_token(&self) -> Option<u64> {
        let registry_id = self.instance_id();
        CURRENT_OBSERVER_EVENT_TOKEN
            .with(|c| c.get())
            .filter(|(rid, _)| *rid == registry_id)
            .map(|(_, tok)| tok)
    }

    /// Returns the live registration token for `ref_id` without invoking any user predicates.
    pub(crate) fn live_registration_token_for_ref(&self, ref_id: &str) -> Option<u64> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.entries_by_ref.get(ref_id).map(|e| e.token)
    }

    /// Returns the serialized live [`AgentComponent`] and its exact registration token
    /// for `ref_id` if currently mounted and visible.
    ///
    /// Releases `self.inner` BEFORE evaluating `is_hidden` / `serialize_entry` so
    /// visibility or state predicates that inspect registry state can never deadlock,
    /// and binds both the serialized state and the token to the exact same `LiveEntry`.
    pub(crate) fn live_component_with_token(&self, ref_id: &str) -> Option<(AgentComponent, u64)> {
        let entry = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.entries_by_ref.get(ref_id).cloned()
        }?;
        if is_hidden(&entry) {
            return None;
        }
        Some((serialize_entry(&entry), entry.token))
    }

    /// Executes an `act_batch` while also recording any synchronous silent state mutations
    /// occurring strictly within each action handler's invocation window (before `run_settle`),
    /// allowing `AgentHistory` undo to catch silent sibling cascades without attributing
    /// independent settle updates to undo, and restricting target resolution strictly to the
    /// exact live registration (never reopening `offPage` controls or falling back to labels/IDs).
    pub(crate) fn act_batch_for_undo(
        &self,
        steps: &[AgentStep],
        options: ActOptions<'_>,
        expected_token: Option<u64>,
    ) -> (ActResult, HashMap<(String, String), Value>) {
        self.act_batch_inner(steps, options, true, expected_token)
    }

    fn act_batch_inner(
        &self,
        steps: &[AgentStep],
        options: ActOptions<'_>,
        track_sync_cascades: bool,
        undo_expected_token: Option<u64>,
    ) -> (ActResult, HashMap<(String, String), Value>) {
        let initial_refs: HashSet<String> = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.live_order.iter().cloned().collect()
        };

        struct BatchCollectorGuard {
            registry: AgentRegistry,
            prev: Option<ActiveBatchCollector>,
            prev_delivering_to_observers: usize,
            finished: bool,
        }
        impl BatchCollectorGuard {
            fn enter(
                registry: AgentRegistry,
                track_sync_cascades: bool,
                undo_expected_token: Option<u64>,
            ) -> Self {
                let registry_id = registry.instance_id();
                {
                    let mut inner = registry.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner.active_batch_count += 1;
                }
                // Scope observer-delivery exclusion to the outer batch that invoked the
                // callback: a new `act_batch()` started inside an `observe()` subscriber
                // gets a clean observer-delivery depth of 0 for its own collector.
                let prev_delivering_to_observers = DELIVERING_TO_OBSERVERS.with(|c| c.replace(0));
                // Track per-registry batch nesting depth in `DEFERRED_OBSERVERS` so nested
                // `act_batch()` invocations keep observer deliveries in strict global FIFO
                // chronological order and drain only when the outermost batch flushes.
                DEFERRED_OBSERVERS.with(|map| {
                    let mut guard = map.borrow_mut();
                    let st = guard.entry(registry_id).or_default();
                    st.nesting_depth += 1;
                });
                let prev = ACTIVE_BATCH_CHANGES.with(|slot| {
                    slot.borrow_mut().replace(ActiveBatchCollector {
                        registry_id,
                        capture_mode: CaptureMode::Off,
                        changes: Vec::new(),
                        unmounted_secret_refs: HashSet::new(),
                        unmounted_hidden_refs: HashSet::new(),
                        track_sync_cascades,
                        undo_expected_token,
                        sync_touched: HashMap::new(),
                    })
                });
                Self {
                    registry,
                    prev,
                    prev_delivering_to_observers,
                    finished: false,
                }
            }
            fn release_registry_batch(&self) {
                let registry_id = self.registry.instance_id();
                DELIVERING_TO_OBSERVERS.with(|c| c.set(self.prev_delivering_to_observers));
                DEFERRED_OBSERVERS.with(|map| {
                    let mut guard = map.borrow_mut();
                    if let Some(st) = guard.get_mut(&registry_id) {
                        st.nesting_depth = st.nesting_depth.saturating_sub(1);
                        if st.nesting_depth == 0 && !st.draining && st.queue.is_empty() {
                            guard.remove(&registry_id);
                        }
                    }
                });
                let mut inner = self
                    .registry
                    .inner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                inner.active_batch_count = inner.active_batch_count.saturating_sub(1);
                if inner.active_batch_count == 0 {
                    inner.active_batch_unmounted_secret_refs.clear();
                    inner.active_batch_unmounted_hidden_refs.clear();
                }
            }
            fn finish(mut self) -> (Vec<ObservedChange>, HashMap<(String, String), Value>) {
                self.finished = true;
                let mut prev = self.prev.take();
                let taken = ACTIVE_BATCH_CHANGES.with(|slot| {
                    let mut guard = slot.borrow_mut();
                    let cur = guard.take();
                    if let (Some(outer), Some(inner)) = (prev.as_mut(), cur.as_ref())
                        && outer.registry_id == inner.registry_id
                    {
                        outer
                            .unmounted_secret_refs
                            .extend(inner.unmounted_secret_refs.iter().cloned());
                        outer
                            .unmounted_hidden_refs
                            .extend(inner.unmounted_hidden_refs.iter().cloned());
                    }
                    *guard = prev;
                    cur
                });
                self.release_registry_batch();
                taken
                    .map(|col| (col.changes, col.sync_touched))
                    .unwrap_or_default()
            }
        }
        impl Drop for BatchCollectorGuard {
            fn drop(&mut self) {
                if self.finished {
                    return;
                }
                let mut prev = self.prev.take();
                ACTIVE_BATCH_CHANGES.with(|slot| {
                    let mut guard = slot.borrow_mut();
                    if let (Some(outer), Some(inner)) = (prev.as_mut(), guard.as_ref())
                        && outer.registry_id == inner.registry_id
                    {
                        outer
                            .unmounted_secret_refs
                            .extend(inner.unmounted_secret_refs.iter().cloned());
                        outer
                            .unmounted_hidden_refs
                            .extend(inner.unmounted_hidden_refs.iter().cloned());
                    }
                    *guard = prev;
                });
                self.release_registry_batch();
            }
        }

        let collector =
            BatchCollectorGuard::enter(self.clone(), track_sync_cascades, undo_expected_token);
        let mut results = Vec::with_capacity(steps.len());
        let mut stopped_at = None;

        for (idx, step) in steps.iter().enumerate() {
            let result = self.execute_step(step, &options);
            let failed = !result.ok;
            results.push(result);
            if failed && !options.continue_on_error {
                stopped_at = Some(idx);
                break;
            }
        }

        // Defense-in-depth: re-scrub any captured batch event whose control is secret at batch end
        // (early-exits with zero registry scans when no changes were captured, e.g. `expect` batches),
        // and drain any deferred observer events queued by nested batches even if an outer step
        // returned early (e.g. denied/not-found/disabled) before invoking a handler.
        self.scrub_captured_secret_events(&HashSet::new(), 0);
        self.flush_pending_observer_deliveries(&HashSet::new());
        let (changes, sync_touched) = collector.finish();

        let appeared: Vec<String> = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .live_order
                .iter()
                .filter(|r| !initial_refs.contains(*r))
                .cloned()
                .collect()
        };

        let ok = results.iter().all(|r| r.ok);
        (
            ActResult {
                ok,
                stopped_at,
                appeared,
                changes,
                changes_truncated: None,
                results,
            },
            sync_touched,
        )
    }

    fn run_closed_probe_hook(&self) {
        let probe_hook = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.closed_probe_hook.clone()
        };
        if let Some(hook) = probe_hook {
            hook(self);
        }
    }

    fn run_settle(&self, options: &ActOptions<'_>) {
        struct RunSettleGuard;
        impl Drop for RunSettleGuard {
            fn drop(&mut self) {
                IN_RUN_SETTLE.with(|c| c.set(c.get().saturating_sub(1)));
            }
        }
        IN_RUN_SETTLE.with(|c| c.set(c.get() + 1));
        let _settle_depth_guard = RunSettleGuard;
        if let Some(settle) = options.settle {
            settle();
        }
        let (registry_hook, listeners): (Option<SettleHook>, Vec<SettleHook>) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.settle_hook.clone(),
                inner
                    .settle_listeners
                    .iter()
                    .map(|(_, hook)| Arc::clone(hook))
                    .collect(),
            )
        };
        if let Some(hook) = registry_hook {
            hook();
        }
        for listener in listeners {
            listener();
        }
    }

    fn execute_step(&self, step: &AgentStep, options: &ActOptions<'_>) -> AgentStepResult {
        let row_filter = non_empty_opt(step.row.as_deref());
        let (
            live_entries,
            off_page_entries,
            two_phase_enabled,
            confirm_ttl,
            confirm_hook,
            host_approval_hook,
        ) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
                inner.two_phase_confirm,
                inner.confirm_token_ttl,
                inner.confirm_request_hook.clone(),
                inner.host_approval_hook.clone(),
            )
        };

        let undo_exact_live = ACTIVE_BATCH_CHANGES.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|col| col.registry_id == self.instance_id() && col.track_sync_cascades)
                .map(|col| col.undo_expected_token)
        });

        let mut live_entry = if let Some(expected_tok) = undo_exact_live {
            live_entries
                .iter()
                .find(|e| {
                    e.r#ref == step.r#ref
                        && !is_hidden(e)
                        && expected_tok.is_none_or(|t| e.token == t)
                })
                .cloned()
        } else {
            match resolve_live_target(&live_entries, &step.r#ref, row_filter.as_deref()) {
                TargetMatch::Found(e) => Some(e),
                TargetMatch::Ambiguous(detail) => {
                    return AgentStepResult::failure(
                        &step.r#ref,
                        &step.action,
                        AgentErrorCode::Ambiguous,
                    )
                    .with_detail(detail);
                }
                TargetMatch::NotFound => None,
            }
        };

        let off_page_entry = if live_entry.is_none() && undo_exact_live.is_none() {
            match resolve_off_page_target(&off_page_entries, &step.r#ref, row_filter.as_deref()) {
                TargetMatch::Found(e) => Some(e.clone()),
                TargetMatch::Ambiguous(detail) => {
                    return AgentStepResult::failure(
                        &step.r#ref,
                        &step.action,
                        AgentErrorCode::Ambiguous,
                    )
                    .with_detail(detail);
                }
                TargetMatch::NotFound => None,
            }
        } else {
            None
        };

        if step.action == "expect" {
            let target_comp = if let Some(entry) = &live_entry {
                Some(serialize_entry(entry))
            } else {
                off_page_entry.as_ref().map(|off| off.snapshot.clone())
            };
            return evaluate_expect_step(step, target_comp.as_ref());
        }

        if live_entry.is_none() && off_page_entry.is_none() {
            return AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::NotFound);
        }

        // Stage 2: Extract target metadata and check disabled.
        let (
            target_ref,
            target_component,
            target_label,
            target_section,
            target_row,
            target_confirm,
            target_disabled,
            available_actions,
            current_state,
            target_items,
            target_closed,
        ) = if let Some(entry) = &live_entry {
            let raw_state = read_raw_state(entry);
            let disabled = is_disabled(entry, &raw_state);
            let actions = if disabled {
                Vec::new()
            } else {
                list_actions(entry)
            };
            (
                entry.r#ref.clone(),
                entry.component.clone(),
                read_label(entry),
                non_empty_opt(entry.scope.section.as_deref()),
                non_empty_opt(entry.scope.row.as_deref()),
                effective_confirm(entry),
                disabled,
                actions,
                raw_state,
                read_items(entry),
                entry.closed,
            )
        } else {
            let off = off_page_entry.as_ref().unwrap();
            (
                off.r#ref.clone(),
                off.component.clone(),
                off.label.clone(),
                off.section.clone(),
                off.row.clone(),
                off.confirm.clone(),
                off.disabled,
                off.snapshot.actions.clone(),
                off.snapshot.state.clone(),
                off.items.clone(),
                off.closed,
            )
        };

        if target_disabled {
            return AgentStepResult::failure(&target_ref, &step.action, AgentErrorCode::Disabled);
        }

        // Stage 3: Action & synonym resolution.
        let mut resolved = match resolve_action_synonym(
            &step.action,
            &step.args,
            &available_actions,
            &current_state,
        ) {
            Some(r) => r,
            None => {
                return AgentStepResult::failure(
                    &target_ref,
                    &step.action,
                    AgentErrorCode::UnsupportedAction,
                );
            }
        };

        // Stage 4: Closed-option validation.
        if let Some(err) = validate_closed_item(
            target_closed,
            target_items.as_deref(),
            &resolved.action,
            &resolved.args,
        ) {
            return AgentStepResult::failure(&target_ref, &step.action, err);
        }

        let mut auth_args = resolved.args.clone();
        if target_closed
            && (resolved.action == "setValue" || resolved.action == "select")
            && let Some(canonical) =
                resolve_closed_item_value(target_items.as_deref(), auth_args.first())
            && !auth_args.is_empty()
        {
            auth_args[0] = Value::String(canonical);
        }

        // Stage 5: Authorization & two-phase confirmToken (BEFORE expanding revealers!).
        let auth_req = AgentActionRequest {
            r#ref: target_ref.clone(),
            component: target_component,
            label: target_label,
            section: target_section,
            action: resolved.action.clone(),
            args: auth_args,
            confirm: target_confirm,
        };

        let approval_bound = match self.authorize_step_request(
            &target_ref,
            target_row.as_deref(),
            step,
            &auth_req,
            options,
            two_phase_enabled,
            confirm_ttl,
            &confirm_hook,
            &host_approval_hook,
        ) {
            Ok(bound) => bound,
            Err(res) => return res,
        };

        // Stage 6: Auto-expand offPage revealer chain outermost -> innermost.
        if live_entry.is_none()
            && let Some(off) = &off_page_entry
        {
            if !self.expand_reveal_chain(&off.reveal_chain, options) {
                return AgentStepResult::failure(
                    &off.r#ref,
                    &step.action,
                    AgentErrorCode::NotFound,
                );
            }

            // Re-resolve live entry (reclaimed ref first, then identity + reveal chain fallback).
            let (fresh_live, fresh_off) = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                (
                    inner.snapshot_live_entries(),
                    inner.snapshot_off_page_entries(),
                )
            };

            let mut re_resolved = fresh_live
                .iter()
                .find(|e| e.r#ref == off.r#ref && !is_hidden(e))
                .cloned();

            if re_resolved.is_none() {
                for candidate in &fresh_live {
                    if is_hidden(candidate) || candidate.component != off.component {
                        continue;
                    }
                    let cand_label = read_label(candidate);
                    let cand_section = non_empty_opt(candidate.scope.section.as_deref());
                    if cand_label == off.label && cand_section == off.section {
                        let cand_chain =
                            snapshot_reveal_chain(&candidate.scope, &fresh_live, &fresh_off);
                        if same_reveal_chain(&cand_chain, &off.reveal_chain) {
                            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                            inner.remove_off_page(&off.r#ref);
                            re_resolved = Some(Arc::clone(candidate));
                            break;
                        }
                    }
                }
            }

            let Some(mounted) = re_resolved else {
                return AgentStepResult::failure(
                    &off.r#ref,
                    &step.action,
                    AgentErrorCode::NotFound,
                );
            };

            let live_state = read_raw_state(&mounted);
            if is_disabled(&mounted, &live_state) {
                return AgentStepResult::failure(
                    &mounted.r#ref,
                    &step.action,
                    AgentErrorCode::Disabled,
                );
            }

            // Re-resolve against live state (e.g. `toggle` flips actual live boolean state).
            let live_actions = list_actions(&mounted);
            resolved = match resolve_action_synonym(
                &step.action,
                &step.args,
                &live_actions,
                &live_state,
            ) {
                Some(r) => r,
                None => {
                    return AgentStepResult::failure(
                        &mounted.r#ref,
                        &step.action,
                        AgentErrorCode::UnsupportedAction,
                    );
                }
            };

            live_entry = Some(mounted);
        }

        let entry = live_entry.unwrap();
        let live_items = read_items(&entry);
        let mut final_args = resolved.args.clone();
        if let Some(err) = validate_closed_item(
            entry.closed,
            live_items.as_deref(),
            &resolved.action,
            &final_args,
        ) {
            return AgentStepResult::failure(&entry.r#ref, &step.action, err);
        }
        if entry.closed
            && (resolved.action == "setValue" || resolved.action == "select")
            && let Some(canonical) =
                resolve_closed_item_value(live_items.as_deref(), final_args.first())
            && !final_args.is_empty()
        {
            final_args[0] = Value::String(canonical);
        }

        // Verify post-reveal live resolution still matches the exact authorized request.
        // - If a single-use token/approval was already consumed (`approval_bound`), ANY
        //   drift in ref, action, args, or confirm prompt fails closed (`confirmation-denied`).
        // - Otherwise (e.g. an off-page stub had no `confirm` prompt and the newly mounted
        //   live control DOES, or `toggle` resolved differently on live state), re-evaluate
        //   authorization against the live control before invoking it.
        let live_confirm = effective_confirm(&entry);
        let live_label = read_label(&entry);
        let live_section = non_empty_opt(entry.scope.section.as_deref());
        let live_row = non_empty_opt(entry.scope.row.as_deref());
        let drifted_from_auth = entry.r#ref != auth_req.r#ref
            || entry.component != auth_req.component
            || live_label != auth_req.label
            || live_section != auth_req.section
            || live_row != target_row
            || resolved.action != auth_req.action
            || final_args != auth_req.args
            || live_confirm != auth_req.confirm;
        if drifted_from_auth {
            if approval_bound {
                return AgentStepResult::failure(
                    &entry.r#ref,
                    &step.action,
                    AgentErrorCode::ConfirmationDenied,
                )
                .with_detail(
                    "Live control state changed after approval; fresh confirmation required",
                );
            }
            let live_auth_req = AgentActionRequest {
                r#ref: entry.r#ref.clone(),
                component: entry.component.clone(),
                label: live_label,
                section: live_section,
                action: resolved.action.clone(),
                args: final_args.clone(),
                confirm: live_confirm,
            };
            if let Err(res) = self.authorize_step_request(
                &entry.r#ref,
                live_row.as_deref(),
                step,
                &live_auth_req,
                options,
                two_phase_enabled,
                confirm_ttl,
                &confirm_hook,
                &host_approval_hook,
            ) {
                return res;
            }
            // Revalidate target liveness, visibility, enabled state, confirm prompt, and
            // closed-option canonicalization AFTER the post-reveal authorization callback
            // returns so policy-triggered UI mutations cannot invoke a stale/disabled target.
            let still_mounted = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token)
            };
            if !still_mounted || is_hidden(&entry) {
                return AgentStepResult::failure(
                    &entry.r#ref,
                    &step.action,
                    AgentErrorCode::NotFound,
                );
            }
            let post_auth_state = read_raw_state(&entry);
            if is_disabled(&entry, &post_auth_state) {
                return AgentStepResult::failure(
                    &entry.r#ref,
                    &step.action,
                    AgentErrorCode::Disabled,
                );
            }
            let post_auth_actions = list_actions(&entry);
            let Some(post_auth_resolved) = resolve_action_synonym(
                &step.action,
                &step.args,
                &post_auth_actions,
                &post_auth_state,
            ) else {
                return AgentStepResult::failure(
                    &entry.r#ref,
                    &step.action,
                    AgentErrorCode::UnsupportedAction,
                );
            };
            let post_auth_items = read_items(&entry);
            let mut post_auth_args = post_auth_resolved.args;
            if let Some(err) = validate_closed_item(
                entry.closed,
                post_auth_items.as_deref(),
                &post_auth_resolved.action,
                &post_auth_args,
            ) {
                return AgentStepResult::failure(&entry.r#ref, &step.action, err);
            }
            if entry.closed
                && (post_auth_resolved.action == "setValue"
                    || post_auth_resolved.action == "select")
                && let Some(canonical) =
                    resolve_closed_item_value(post_auth_items.as_deref(), post_auth_args.first())
                && !post_auth_args.is_empty()
            {
                post_auth_args[0] = Value::String(canonical);
            }
            if post_auth_resolved.action != live_auth_req.action
                || post_auth_args != live_auth_req.args
                || effective_confirm(&entry) != live_auth_req.confirm
            {
                return AgentStepResult::failure(
                    &entry.r#ref,
                    &step.action,
                    AgentErrorCode::ConfirmationDenied,
                )
                .with_detail(
                    "Live control state changed during post-reveal authorization; fresh confirmation required",
                );
            }
        }

        // Stage 7: Capture pre-action state and invoke under source = "agent".
        let before_state = read_raw_state(&entry);
        let before_comp = serialize_entry(&entry);
        let before_version = entry.version.as_ref().map(|f| f());
        let (before_commit, before_change, before_ext_seq, my_invoke_gen) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.next_invoke_gen = inner.next_invoke_gen.saturating_add(1);
            let invoke_gen = inner.next_invoke_gen;
            inner
                .invocation_gen_by_id
                .insert(entry.id.clone(), invoke_gen);
            (
                inner.last_commit_by_id.get(&entry.id).copied().unwrap_or(0),
                inner.last_change_by_id.get(&entry.id).copied().unwrap_or(0),
                inner.change_seq,
                invoke_gen,
            )
        };

        let mutation = infer_state_mutation(&resolved.action, &final_args, &before_state, &entry);

        let handler = entry
            .actions
            .iter()
            .find(|(name, _)| name == &resolved.action)
            .map(|(_, h)| h.clone());

        let Some(handler) = handler else {
            return AgentStepResult::failure(
                &entry.r#ref,
                &step.action,
                AgentErrorCode::UnsupportedAction,
            );
        };

        let exec_source = options.source.unwrap_or(ChangeSource::Agent);
        let secret_refs_before = self.snapshot_secret_refs();
        let invoke_change_start = ACTIVE_BATCH_CHANGES
            .with(|slot| slot.borrow().as_ref().map(|c| c.changes.len()).unwrap_or(0));
        let ctx = ActionContext {
            registry: self.clone(),
            r#ref: entry.r#ref.clone(),
            id: entry.id.clone(),
        };
        let track_sync = ACTIVE_BATCH_CHANGES.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|col| col.registry_id == self.instance_id() && col.track_sync_cascades)
        });
        let before_sync_values = if track_sync {
            Some(self.snapshot_live_state_values_with_tokens())
        } else {
            None
        };
        let mut deferred_obs: Vec<(String, Value, Value)> = Vec::new();
        let mut step_observed_public_keys: HashSet<String> = HashSet::new();
        let outcome = {
            let _cap = CaptureScopeGuard::enter(self.instance_id());
            let out = with_source(exec_source, || handler.invoke(&ctx, &final_args));
            if let Some((before_tokens, before_map)) = before_sync_values {
                let (after_tokens, after_map) = self.snapshot_live_state_values_with_tokens();
                let mut touched = Vec::new();
                for (pair, (after_tok, after_v)) in &after_map {
                    // Only treat changes on the SAME live registration token as a silent
                    // cascade write; a remounted replacement reclaiming an `offPage` ref
                    // has a new token and must never be overwritten as a clobber.
                    match before_map.get(pair) {
                        Some((before_tok, before_v))
                            if before_tok == after_tok && before_v != after_v =>
                        {
                            touched.push((pair.clone(), after_v.clone()));
                        }
                        None if before_tokens.get(&pair.0) == Some(after_tok) => {
                            touched.push((pair.clone(), after_v.clone()));
                        }
                        _ => {}
                    }
                }
                for (pair, (before_tok, _)) in &before_map {
                    if !after_map.contains_key(pair)
                        && after_tokens.get(&pair.0) == Some(before_tok)
                    {
                        touched.push((pair.clone(), Value::Null));
                    }
                }
                if !touched.is_empty() {
                    let reg_id = self.instance_id();
                    ACTIVE_BATCH_CHANGES.with(|slot| {
                        if let Some(col) = slot.borrow_mut().as_mut()
                            && col.registry_id == reg_id
                        {
                            for (pair, val) in touched {
                                col.sync_touched.insert(pair, val);
                            }
                        }
                    });
                }
            }
            // Always scrub pre/post secret events (even on Canceled/Error).
            self.scrub_captured_secret_events(&secret_refs_before, invoke_change_start);
            let (still_mounted_after_invoke, post_invoke_gen) = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let mounted = inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token);
                let inv_gen = inner
                    .invocation_gen_by_id
                    .get(&entry.id)
                    .copied()
                    .unwrap_or(0);
                (mounted, inv_gen)
            };
            // Always capture synchronous target transitions BEFORE `run_settle` (including
            // `ActionOutcome::Ok`) ONLY if no concurrent invocation superseded this step
            // while the handler ran; per-key external writes are filtered inside
            // `append_diff_into_batch`, and observer publishing on `Ok`/`Pending` is
            // deferred until after `run_settle` so settle-time secrecy/visibility changes
            // are applied before any subscriber sees them.
            if still_mounted_after_invoke && !is_hidden(&entry) && post_invoke_gen == my_invoke_gen
            {
                let was_secret = is_secret(&entry, &before_state);
                let after_raw = read_raw_state(&entry);
                let secret_event = was_secret || is_secret(&entry, &after_raw);
                let after_comp = serialize_entry(&entry);
                let is_failed = matches!(out, ActionOutcome::Canceled | ActionOutcome::Error(_));
                deferred_obs = self.append_diff_into_batch(
                    &entry,
                    &before_state,
                    &before_comp,
                    &after_raw,
                    &after_comp,
                    secret_event,
                    invoke_change_start,
                    exec_source,
                    is_failed,
                    is_failed,
                    before_ext_seq,
                    &mut step_observed_public_keys,
                );
            }
            out
        };

        let mut ok = true;
        let mut is_pending = false;
        let mut error = None;
        match outcome {
            ActionOutcome::Ok => {}
            ActionOutcome::Pending => {
                is_pending = true;
            }
            ActionOutcome::Canceled => {
                ok = false;
                error = Some(AgentErrorCode::Canceled);
            }
            ActionOutcome::Error(msg) => {
                ok = false;
                error = Some(AgentErrorCode::Other(msg));
            }
        }

        // Stage 8: Settle, verify & auto-observe.
        if ok {
            if !deferred_obs.is_empty() {
                self.queue_deferred_observer_deliveries(
                    &entry,
                    deferred_obs,
                    "agent-action",
                    exec_source,
                );
            }
            // Preserve the causal source of settle callbacks (do not override `ACTIVE_SOURCE`
            // with `exec_source`, so independent settle updates emitted via `emit_change_auto`
            // keep their own source and are never misrecorded by `AgentHistory` as agent edits).
            if exec_source == ChangeSource::Agent {
                let _settle_cap = CaptureScopeGuard::enter_settle(self.instance_id(), exec_source);
                self.run_settle(options);
            } else {
                self.run_settle(options);
            }
            // Re-scrub captured batch events after settle in case a settle callback
            // marked a control secret/masked after a synchronous event was emitted.
            self.scrub_captured_secret_events(&secret_refs_before, invoke_change_start);

            let (still_mounted, after_commit, after_change, cur_invoke_gen) = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let mounted = inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token);
                let commit = inner.last_commit_by_id.get(&entry.id).copied().unwrap_or(0);
                let change = inner.last_change_by_id.get(&entry.id).copied().unwrap_or(0);
                let inv_gen = inner
                    .invocation_gen_by_id
                    .get(&entry.id)
                    .copied()
                    .unwrap_or(0);
                (mounted, commit, change, inv_gen)
            };

            if !is_pending
                && mutation.verifiable
                && (!mutation.is_idempotent || mutation.expect_cleared)
                && still_mounted
            {
                let after_state = read_raw_state(&entry);
                let took = if mutation.expect_cleared {
                    after_state.get("value").is_none_or(Value::is_null)
                } else {
                    let after_version = entry.version.as_ref().map(|f| f());
                    let state_changed = match mutation.key.as_deref() {
                        Some(key) => after_state.get(key) != before_state.get(key),
                        None => after_state != before_state || after_version != before_version,
                    };
                    let is_controlled = mutation
                        .key
                        .as_deref()
                        .is_some_and(|k| entry.controlled_keys.iter().any(|ck| ck == k));
                    if is_controlled {
                        state_changed
                    } else {
                        state_changed
                            || after_commit != before_commit
                            || after_change != before_change
                    }
                };
                if !took {
                    ok = false;
                    error = Some(AgentErrorCode::DidNotTake);
                }
            }

            // Reconcile settled target state BEFORE invoking public observers so any
            // state writes performed by observers are never attributed to this agent action.
            if still_mounted && !is_hidden(&entry) && cur_invoke_gen == my_invoke_gen {
                let was_secret = is_secret(&entry, &before_state);
                let after_raw = read_raw_state(&entry);
                let secret_event = was_secret || is_secret(&entry, &after_raw);
                let _cap = CaptureScopeGuard::enter(self.instance_id());
                let after_comp = serialize_entry(&entry);
                let settled_obs = self.append_diff_into_batch(
                    &entry,
                    &before_state,
                    &before_comp,
                    &after_raw,
                    &after_comp,
                    secret_event,
                    invoke_change_start,
                    exec_source,
                    true,
                    false,
                    before_ext_seq,
                    &mut step_observed_public_keys,
                );
                if !settled_obs.is_empty() {
                    self.queue_deferred_observer_deliveries(
                        &entry,
                        settled_obs,
                        "agent-action",
                        exec_source,
                    );
                }
            }
        }
        // Capture the settled action state BEFORE flushing deferred public observers so
        // silent subscriber rewrites cannot diverge `results[i].state` from `changes`, then
        // recheck mount status, visibility, and redaction after the flush.
        let mut captured_step_state = if ok {
            let mounted = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token)
            };
            if mounted && !Self::is_hidden_fail_closed(&entry) {
                let comp = serialize_entry(&entry);
                (!comp.state.is_empty()).then_some(comp.state)
            } else {
                None
            }
        } else {
            None
        };

        // Flush deferred pre-settle + settled notifications + any explicit/settle events
        // queued during this step (on both success and cancel/error) in exact chronological
        // order, scrubbed against settled visibility and secrecy.
        self.flush_pending_observer_deliveries(&secret_refs_before);

        let step_state = if let Some(ref mut st) = captured_step_state {
            let still_mounted = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token)
            };
            if !still_mounted || Self::is_hidden_fail_closed(&entry) {
                None
            } else {
                if Self::is_secret_fail_closed(&entry) {
                    for (k, v) in st.iter_mut() {
                        if is_redacted_field(k) {
                            *v = Value::String(REDACTED.to_string());
                        }
                    }
                }
                captured_step_state
            }
        } else {
            None
        };

        AgentStepResult {
            ok,
            r#ref: entry.r#ref.clone(),
            action: step.action.clone(),
            error,
            detail: None,
            confirm_token: None,
            approval_id: None,
            state: step_state,
        }
    }

    #[allow(clippy::too_many_arguments, clippy::result_large_err)]
    fn authorize_step_request(
        &self,
        target_ref: &str,
        target_row: Option<&str>,
        step: &AgentStep,
        auth_req: &AgentActionRequest,
        options: &ActOptions<'_>,
        two_phase_enabled: bool,
        confirm_ttl: Duration,
        confirm_hook: &Option<ConfirmRequestHook>,
        host_approval_hook: &Option<HostApprovalHook>,
    ) -> Result<bool, AgentStepResult> {
        let mut approval_bound = false;
        if let Some(decider) = options.allow_decision {
            match decider(auth_req) {
                AllowDecision::Allow => {}
                AllowDecision::Deny => {
                    let err = if auth_req.confirm.is_some() {
                        AgentErrorCode::ConfirmationDenied
                    } else {
                        AgentErrorCode::Denied
                    };
                    return Err(AgentStepResult::failure(target_ref, &step.action, err));
                }
                AllowDecision::RequireConfirmation => {
                    if let Some(token) = step.confirm_token.as_deref() {
                        if let Err(token_err) =
                            self.verify_and_consume_confirm_token(token, auth_req)
                        {
                            return Err(AgentStepResult::failure(
                                target_ref,
                                &step.action,
                                AgentErrorCode::ConfirmationDenied,
                            )
                            .with_detail(confirm_token_error_detail(token_err)));
                        }
                        approval_bound = true;
                    } else {
                        let token = match self.mint_registry_confirm_token(auth_req, confirm_ttl) {
                            Ok(t) => t,
                            Err(err) => {
                                return Err(AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::ConfirmationDenied,
                                )
                                .with_detail(err));
                            }
                        };
                        if let Some(hook) = confirm_hook {
                            hook(auth_req, &token);
                        }
                        let prompt = auth_req
                            .confirm
                            .clone()
                            .unwrap_or_else(|| "Confirmation required".to_string());
                        return Err(AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationRequired,
                        )
                        .with_confirm_token(token)
                        .with_detail(prompt));
                    }
                }
                AllowDecision::RequireHostApproval => {
                    let now_secs = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let prompt = auth_req
                        .confirm
                        .clone()
                        .unwrap_or_else(|| "Host approval required".to_string());
                    if let Some(approval_id) = step.approval_id.as_deref() {
                        let outcome = {
                            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                            inner
                                .host_approvals
                                .retain(|_, (info, _)| info.expires_at_secs >= now_secs);
                            match inner.host_approvals.get(approval_id) {
                                None => Err((
                                    AgentErrorCode::ConfirmationDenied,
                                    "Approval request not found, expired, or already used"
                                        .to_string(),
                                )),
                                Some((entry, approved_row))
                                    if entry.request.r#ref != auth_req.r#ref
                                        || entry.request.component != auth_req.component
                                        || entry.request.label != auth_req.label
                                        || entry.request.section != auth_req.section
                                        || approved_row.as_deref() != target_row
                                        || entry.request.action != auth_req.action
                                        || entry.request.args != auth_req.args
                                        || entry.request.confirm != auth_req.confirm =>
                                {
                                    Err((
                                        AgentErrorCode::ConfirmationDenied,
                                        "Approval request does not match reviewed target, action, or arguments"
                                            .to_string(),
                                    ))
                                }
                                Some((entry, _)) if entry.status == ApprovalStatus::Pending => {
                                    Err((AgentErrorCode::PendingApproval, prompt.clone()))
                                }
                                Some((entry, _)) if entry.status == ApprovalStatus::Denied => {
                                    inner.host_approvals.remove(approval_id);
                                    Err((
                                        AgentErrorCode::ConfirmationDenied,
                                        "Host denied approval".to_string(),
                                    ))
                                }
                                Some(_) => {
                                    // Approved: consume atomically for single-use execution.
                                    inner.host_approvals.remove(approval_id);
                                    Ok(())
                                }
                            }
                        };
                        if let Err((code, detail)) = outcome {
                            let mut res = AgentStepResult::failure(target_ref, &step.action, code)
                                .with_detail(detail);
                            if res.error == Some(AgentErrorCode::PendingApproval) {
                                res = res.with_approval_id(approval_id);
                            }
                            return Err(res);
                        }
                        approval_bound = true;
                    } else {
                        const MAX_PENDING_HOST_APPROVALS: usize = 64;
                        const MAX_APPROVAL_ARGS_BYTES: usize = 64 * 1024;
                        let args_bytes = serde_json::to_vec(&auth_req.args)
                            .map(|b| b.len())
                            .unwrap_or(usize::MAX);
                        if args_bytes > MAX_APPROVAL_ARGS_BYTES {
                            return Err(AgentStepResult::failure(
                                target_ref,
                                &step.action,
                                AgentErrorCode::ConfirmationDenied,
                            )
                            .with_detail("Host approval request arguments exceed size limit"));
                        }
                        let expires_at_secs = now_secs.saturating_add(confirm_ttl.as_secs().max(1));
                        let (approval_id, coalesced) = {
                            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                            inner
                                .host_approvals
                                .retain(|_, (info, _)| info.expires_at_secs >= now_secs);
                            // Coalesce identical pending requests so retries without `approvalId`
                            // do not flood the host approval queue or UI.
                            if let Some((existing, _)) =
                                inner.host_approvals.values().find(|(info, row)| {
                                    info.status == ApprovalStatus::Pending
                                        && info.request.r#ref == auth_req.r#ref
                                        && info.request.component == auth_req.component
                                        && info.request.label == auth_req.label
                                        && info.request.section == auth_req.section
                                        && row.as_deref() == target_row
                                        && info.request.action == auth_req.action
                                        && info.request.args == auth_req.args
                                        && info.request.confirm == auth_req.confirm
                                })
                            {
                                (existing.id.clone(), true)
                            } else {
                                // Only active (`Pending` / `Approved`) entries consume prompt capacity;
                                // prune denied entries if total map size exceeds 2x the active cap.
                                let active_count = inner
                                    .host_approvals
                                    .values()
                                    .filter(|(info, _)| info.status != ApprovalStatus::Denied)
                                    .count();
                                if active_count >= MAX_PENDING_HOST_APPROVALS {
                                    return Err(AgentStepResult::failure(
                                        target_ref,
                                        &step.action,
                                        AgentErrorCode::ConfirmationDenied,
                                    )
                                    .with_detail("Too many pending host approval requests"));
                                }
                                if inner.host_approvals.len() >= MAX_PENDING_HOST_APPROVALS * 2 {
                                    inner.host_approvals.retain(|_, (info, _)| {
                                        info.status != ApprovalStatus::Denied
                                    });
                                }
                                let approval_id = match try_generate_approval_id() {
                                    Ok(id) => id,
                                    Err(err) => {
                                        return Err(AgentStepResult::failure(
                                            target_ref,
                                            &step.action,
                                            AgentErrorCode::ConfirmationDenied,
                                        )
                                        .with_detail(err));
                                    }
                                };
                                inner.host_approvals.insert(
                                    approval_id.clone(),
                                    (
                                        PendingApprovalInfo {
                                            id: approval_id.clone(),
                                            request: auth_req.clone(),
                                            expires_at_secs,
                                            status: ApprovalStatus::Pending,
                                        },
                                        target_row.map(str::to_string),
                                    ),
                                );
                                (approval_id, false)
                            }
                        };
                        if !coalesced && let Some(hook) = host_approval_hook {
                            hook(&approval_id, auth_req);
                        }
                        return Err(AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::PendingApproval,
                        )
                        .with_approval_id(approval_id)
                        .with_detail(prompt));
                    }
                }
            }
        } else if auth_req.confirm.is_some() {
            if let Some(token) = step.confirm_token.as_deref() {
                if let Err(token_err) = self.verify_and_consume_confirm_token(token, auth_req) {
                    return Err(AgentStepResult::failure(
                        target_ref,
                        &step.action,
                        AgentErrorCode::ConfirmationDenied,
                    )
                    .with_detail(confirm_token_error_detail(token_err)));
                }
                approval_bound = true;
            } else if let Some(allow) = options.allow {
                if !allow(auth_req) {
                    return Err(AgentStepResult::failure(
                        target_ref,
                        &step.action,
                        AgentErrorCode::ConfirmationDenied,
                    ));
                }
            } else if two_phase_enabled {
                let token = match self.mint_registry_confirm_token(auth_req, confirm_ttl) {
                    Ok(t) => t,
                    Err(err) => {
                        return Err(AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationDenied,
                        )
                        .with_detail(err));
                    }
                };
                if let Some(hook) = confirm_hook {
                    hook(auth_req, &token);
                }
                let prompt = auth_req
                    .confirm
                    .clone()
                    .unwrap_or_else(|| "Confirmation required".to_string());
                return Err(AgentStepResult::failure(
                    target_ref,
                    &step.action,
                    AgentErrorCode::ConfirmationRequired,
                )
                .with_confirm_token(token)
                .with_detail(prompt));
            } else {
                return Err(AgentStepResult::failure(
                    target_ref,
                    &step.action,
                    AgentErrorCode::ConfirmationDenied,
                ));
            }
        } else if let Err(err) = authorize_action(auth_req, options.allow) {
            return Err(AgentStepResult::failure(target_ref, &step.action, err));
        }
        Ok(approval_bound)
    }

    fn expand_reveal_chain(&self, chain: &[ResolvedRevealLink], options: &ActOptions<'_>) -> bool {
        for link in chain {
            let live_entries = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.snapshot_live_entries()
            };

            let Some(revealer) = resolve_revealer_live(
                &live_entries,
                link.revealer_target.as_deref(),
                link.revealer_id.as_deref(),
                link.revealer_ref.as_deref(),
            ) else {
                return false;
            };

            let current_state = read_raw_state(&revealer);
            if is_disabled(&revealer, &current_state) {
                return false;
            }

            let reveal_action = link
                .action
                .as_deref()
                .unwrap_or(if link.value.is_boolean() {
                    "setOpen"
                } else {
                    "setValue"
                });

            let available = list_actions(&revealer);
            let Some(mut resolved) = resolve_action_synonym(
                reveal_action,
                std::slice::from_ref(&link.value),
                &available,
                &current_state,
            ) else {
                return false;
            };
            let rev_items = read_items(&revealer);
            if validate_closed_item(
                revealer.closed,
                rev_items.as_deref(),
                &resolved.action,
                &resolved.args,
            )
            .is_some()
            {
                return false;
            }
            if revealer.closed
                && matches!(resolved.action.as_str(), "setValue" | "select")
                && let Some(canonical) =
                    resolve_closed_item_value(rev_items.as_deref(), resolved.args.first())
            {
                resolved.args[0] = Value::String(canonical);
            }

            let state_key = match resolved.action.as_str() {
                "setOpen" => Some("open"),
                "setValue" => Some("value"),
                _ => None,
            };
            let already_revealed = state_key.is_some_and(|k| {
                current_state.contains_key(k) && current_state.get(k) == resolved.args.first()
            });

            if !already_revealed {
                // Authorize EVERY automatic reveal mutation independently:
                // - Confirm-gated revealers NEVER auto-expand silently.
                // - Any host `allow_decision` / `allow` policy MUST explicitly allow the
                //   revealer's own action (child credentials never bypass revealer policy).
                let rev_confirm = effective_confirm(&revealer);
                if rev_confirm.is_some() {
                    return false;
                }
                let rev_req = AgentActionRequest {
                    r#ref: revealer.r#ref.clone(),
                    component: revealer.component.clone(),
                    label: read_label(&revealer),
                    section: non_empty_opt(revealer.scope.section.as_deref()),
                    action: resolved.action.clone(),
                    args: resolved.args.clone(),
                    confirm: rev_confirm,
                };
                let policy_invoked = options.allow_decision.is_some() || options.allow.is_some();
                if let Some(decider) = options.allow_decision {
                    if decider(&rev_req) != AllowDecision::Allow {
                        return false;
                    }
                } else if let Some(allow_fn) = options.allow
                    && !allow_fn(&rev_req)
                {
                    return false;
                }
                // Recheck registration, visibility, confirm, disabled, and resolved action/args
                // after running a host authorization callback so callbacks that unmount/disable
                // or mutate the revealer can never execute a stale or altered reveal action.
                if policy_invoked {
                    let still_live = {
                        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        inner
                            .entries_by_id
                            .get(&revealer.id)
                            .is_some_and(|e| e.token == revealer.token)
                    };
                    if !still_live || is_hidden(&revealer) || effective_confirm(&revealer).is_some()
                    {
                        return false;
                    }
                    let fresh_state = read_raw_state(&revealer);
                    if is_disabled(&revealer, &fresh_state) {
                        return false;
                    }
                    let fresh_actions = list_actions(&revealer);
                    let Some(mut fresh_resolved) = resolve_action_synonym(
                        reveal_action,
                        std::slice::from_ref(&link.value),
                        &fresh_actions,
                        &fresh_state,
                    ) else {
                        return false;
                    };
                    let fresh_items = read_items(&revealer);
                    if validate_closed_item(
                        revealer.closed,
                        fresh_items.as_deref(),
                        &fresh_resolved.action,
                        &fresh_resolved.args,
                    )
                    .is_some()
                    {
                        return false;
                    }
                    if revealer.closed
                        && matches!(fresh_resolved.action.as_str(), "setValue" | "select")
                        && let Some(canonical) = resolve_closed_item_value(
                            fresh_items.as_deref(),
                            fresh_resolved.args.first(),
                        )
                    {
                        fresh_resolved.args[0] = Value::String(canonical);
                    }
                    if fresh_resolved.action != resolved.action
                        || fresh_resolved.args != resolved.args
                    {
                        return false;
                    }
                }
                let Some(handler) = revealer
                    .actions
                    .iter()
                    .find(|(name, _)| name == &resolved.action)
                    .map(|(_, h)| h.clone())
                else {
                    return false;
                };

                let (before_ext_seq, my_invoke_gen) = {
                    let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner.next_invoke_gen += 1;
                    let inv_gen = inner.next_invoke_gen;
                    inner
                        .invocation_gen_by_id
                        .insert(revealer.id.clone(), inv_gen);
                    (inner.change_seq, inv_gen)
                };
                let ctx = ActionContext {
                    registry: self.clone(),
                    r#ref: revealer.r#ref.clone(),
                    id: revealer.id.clone(),
                };
                let exec_source = options.source.unwrap_or(ChangeSource::Agent);
                // Capture the revealer's raw & serialized baselines AFTER host authorization
                // immediately before invocation so policy-callback edits are never attributed
                // to the reveal action.
                let rev_before_state = read_raw_state(&revealer);
                let rev_before_comp = serialize_entry(&revealer);
                let rev_secret_refs_before = self.snapshot_secret_refs();
                let reveal_change_start = ACTIVE_BATCH_CHANGES
                    .with(|slot| slot.borrow().as_ref().map(|c| c.changes.len()).unwrap_or(0));
                let mut rev_deferred_obs: Vec<(String, Value, Value)> = Vec::new();
                let mut rev_observed_public_keys: HashSet<String> = HashSet::new();
                let outcome = {
                    let _cap = CaptureScopeGuard::enter(self.instance_id());
                    let out = with_source(exec_source, || handler.invoke(&ctx, &resolved.args));
                    self.scrub_captured_secret_events(&rev_secret_refs_before, reveal_change_start);
                    // Capture synchronous revealer transitions before `run_settle` (even on
                    // `Ok`) only when no concurrent invocation or external write superseded us,
                    // deferring observer publishing on `Ok` until after settle secrecy checks.
                    let (rev_still_mounted, rev_post_gen) = {
                        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        let mounted = inner
                            .entries_by_id
                            .get(&revealer.id)
                            .is_some_and(|e| e.token == revealer.token);
                        let inv_gen = inner
                            .invocation_gen_by_id
                            .get(&revealer.id)
                            .copied()
                            .unwrap_or(0);
                        (mounted, inv_gen)
                    };
                    if rev_still_mounted && !is_hidden(&revealer) && rev_post_gen == my_invoke_gen {
                        let rev_was_secret = is_secret(&revealer, &rev_before_state);
                        let rev_after_raw = read_raw_state(&revealer);
                        let rev_secret = rev_was_secret || is_secret(&revealer, &rev_after_raw);
                        let rev_after_comp = serialize_entry(&revealer);
                        let rev_is_failed = !matches!(out, ActionOutcome::Ok);
                        rev_deferred_obs = self.append_diff_into_batch(
                            &revealer,
                            &rev_before_state,
                            &rev_before_comp,
                            &rev_after_raw,
                            &rev_after_comp,
                            rev_secret,
                            reveal_change_start,
                            exec_source,
                            rev_is_failed,
                            rev_is_failed,
                            before_ext_seq,
                            &mut rev_observed_public_keys,
                        );
                    }
                    out
                };
                if !matches!(outcome, ActionOutcome::Ok) {
                    self.flush_pending_observer_deliveries(&rev_secret_refs_before);
                    return false;
                }
                if !rev_deferred_obs.is_empty() {
                    self.queue_deferred_observer_deliveries(
                        &revealer,
                        rev_deferred_obs,
                        "agent-action",
                        exec_source,
                    );
                }
                if exec_source == ChangeSource::Agent {
                    let _settle_cap =
                        CaptureScopeGuard::enter_settle(self.instance_id(), exec_source);
                    self.run_settle(options);
                } else {
                    self.run_settle(options);
                }
                // Re-scrub reveal-phase captured events after settle in case settle masked a control.
                self.scrub_captured_secret_events(&rev_secret_refs_before, reveal_change_start);
                let (revealer_still_mounted, cur_invoke_gen) = {
                    let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    let mounted = inner
                        .entries_by_id
                        .get(&revealer.id)
                        .is_some_and(|e| e.token == revealer.token);
                    let inv_gen = inner
                        .invocation_gen_by_id
                        .get(&revealer.id)
                        .copied()
                        .unwrap_or(0);
                    (mounted, inv_gen)
                };
                if revealer_still_mounted
                    && !is_hidden(&revealer)
                    && cur_invoke_gen == my_invoke_gen
                {
                    let rev_was_secret = is_secret(&revealer, &rev_before_state);
                    let rev_after_raw = read_raw_state(&revealer);
                    let rev_secret = rev_was_secret || is_secret(&revealer, &rev_after_raw);
                    let _cap = CaptureScopeGuard::enter(self.instance_id());
                    let rev_after_comp = serialize_entry(&revealer);
                    let rev_settled_obs = self.append_diff_into_batch(
                        &revealer,
                        &rev_before_state,
                        &rev_before_comp,
                        &rev_after_raw,
                        &rev_after_comp,
                        rev_secret,
                        reveal_change_start,
                        exec_source,
                        true,
                        false,
                        before_ext_seq,
                        &mut rev_observed_public_keys,
                    );
                    if !rev_settled_obs.is_empty() {
                        self.queue_deferred_observer_deliveries(
                            &revealer,
                            rev_settled_obs,
                            "agent-action",
                            exec_source,
                        );
                    }
                }
                self.flush_pending_observer_deliveries(&rev_secret_refs_before);
            }
        }
        true
    }

    #[allow(clippy::type_complexity)]
    fn snapshot_live_state_values_with_tokens(
        &self,
    ) -> (
        HashMap<String, u64>,
        HashMap<(String, String), (u64, Value)>,
    ) {
        let entries = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.snapshot_live_entries()
        };
        let mut tokens = HashMap::new();
        let mut values = HashMap::new();
        for entry in entries {
            if is_hidden(&entry) {
                continue;
            }
            let comp = serialize_entry(&entry);
            let r = comp.r#ref;
            let tok = entry.token;
            tokens.insert(r.clone(), tok);
            for (k, v) in comp.state {
                values.insert((r.clone(), k), (tok, v));
            }
        }
        (tokens, values)
    }

    fn is_secret_fail_closed(entry: &LiveEntry) -> bool {
        if entry.secret || entry.scope.secret.unwrap_or(false) {
            return true;
        }
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let raw = read_raw_state(entry);
            is_secret(entry, &raw)
        }))
        .unwrap_or(true)
    }

    fn is_hidden_fail_closed(entry: &LiveEntry) -> bool {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| is_hidden(entry))).unwrap_or(true)
    }

    fn snapshot_secret_refs(&self) -> HashSet<String> {
        let live_entries = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.snapshot_live_entries()
        };
        live_entries
            .into_iter()
            .filter_map(|e| Self::is_secret_fail_closed(&e).then_some(e.r#ref.clone()))
            .collect()
    }

    fn scrub_captured_secret_events(
        &self,
        secret_refs_before: &HashSet<String>,
        change_start: usize,
    ) {
        let has_captured = ACTIVE_BATCH_CHANGES.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|col| col.changes.len() > change_start)
        });
        if !has_captured {
            return;
        }
        let (live_entries, registry_unmounted_secrets, registry_unmounted_hiddens) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.active_batch_unmounted_secret_refs.clone(),
                inner.active_batch_unmounted_hidden_refs.clone(),
            )
        };
        let mut secret_refs = secret_refs_before.clone();
        secret_refs.extend(registry_unmounted_secrets);
        let mut hidden_refs: HashSet<String> = registry_unmounted_hiddens;
        // Check visibility and secrecy across live entries and any newly masked/hidden
        // controls that unmounted during this batch (isolating unrelated provider panics
        // fail-closed so disposed sibling signals never abort an action).
        for e in live_entries {
            if Self::is_hidden_fail_closed(&e) {
                hidden_refs.insert(e.r#ref.clone());
            }
            if Self::is_secret_fail_closed(&e) {
                secret_refs.insert(e.r#ref.clone());
            }
        }
        ACTIVE_BATCH_CHANGES.with(|slot| {
            let mut guard = slot.borrow_mut();
            if let Some(col) = guard.as_mut() {
                for r in &col.unmounted_secret_refs {
                    secret_refs.insert(r.clone());
                }
                for r in &col.unmounted_hidden_refs {
                    hidden_refs.insert(r.clone());
                }
                if !hidden_refs.is_empty() {
                    let mut idx = 0;
                    col.changes.retain(|ev| {
                        let keep = idx < change_start || !hidden_refs.contains(&ev.r#ref);
                        idx += 1;
                        keep
                    });
                }
                if secret_refs.is_empty() {
                    return;
                }
                for ev in &mut col.changes[change_start..] {
                    if secret_refs.contains(&ev.r#ref) {
                        ev.value = Value::String(REDACTED.to_string());
                        ev.previous = Value::String(REDACTED.to_string());
                    }
                }
            }
        });
    }

    fn queue_deferred_observer_deliveries(
        &self,
        entry: &Arc<LiveEntry>,
        items: Vec<(String, Value, Value)>,
        reason: &str,
        source: ChangeSource,
    ) {
        let registry_id = self.instance_id();
        let label = read_label(entry);
        let section = non_empty_opt(entry.scope.section.as_deref());
        let hist_groups = current_history_groups();
        DEFERRED_OBSERVERS.with(|map| {
            let mut guard = map.borrow_mut();
            if let Some(st) = guard.get_mut(&registry_id) {
                for (key, value, previous) in items {
                    let change = ObservedChange {
                        r#ref: entry.r#ref.clone(),
                        component: entry.component.clone(),
                        id: entry.id.clone(),
                        label: label.clone(),
                        section: section.clone(),
                        key,
                        value,
                        previous,
                        reason: reason.to_string(),
                        source,
                    };
                    st.queue
                        .push_back((Arc::clone(entry), change, true, hist_groups.clone()));
                }
            }
        });
    }

    fn flush_pending_observer_deliveries(&self, secret_refs_before: &HashSet<String>) {
        let registry_id = self.instance_id();
        let started_drain = DEFERRED_OBSERVERS.with(|map| {
            let mut guard = map.borrow_mut();
            if let Some(st) = guard.get_mut(&registry_id) {
                st.secret_refs_before
                    .extend(secret_refs_before.iter().cloned());
                // Only the outermost active batch drains the shared FIFO queue so a nested
                // `act_batch()` never flushes its events ahead of earlier outer events.
                if st.nesting_depth <= 1 && !st.draining && !st.queue.is_empty() {
                    st.draining = true;
                    return true;
                }
            }
            false
        });
        if !started_drain {
            return;
        }
        struct DrainGuard(u64);
        impl Drop for DrainGuard {
            fn drop(&mut self) {
                let leftover_closers: Vec<Box<dyn FnOnce()>> = DEFERRED_OBSERVERS.with(|map| {
                    let mut guard = map.borrow_mut();
                    let mut closers = Vec::new();
                    if let Some(st) = guard.get_mut(&self.0) {
                        st.draining = false;
                        st.secret_refs_before.clear();
                        if st.queue.is_empty() {
                            for (_, list) in st.deferred_group_closers.drain() {
                                closers.extend(list);
                            }
                            if st.nesting_depth == 0 {
                                guard.remove(&self.0);
                            }
                        }
                    }
                    closers
                });
                for close_fn in leftover_closers {
                    close_fn();
                }
            }
        }
        let _drain_guard = DrainGuard(registry_id);

        let (live_entries, registry_unmounted_secrets, registry_unmounted_hiddens) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.active_batch_unmounted_secret_refs.clone(),
                inner.active_batch_unmounted_hidden_refs.clone(),
            )
        };
        let mut secret_refs = secret_refs_before.clone();
        DEFERRED_OBSERVERS.with(|map| {
            if let Some(st) = map.borrow().get(&registry_id) {
                secret_refs.extend(st.secret_refs_before.iter().cloned());
            }
        });
        secret_refs.extend(registry_unmounted_secrets);
        let mut hidden_refs = registry_unmounted_hiddens;
        ACTIVE_BATCH_CHANGES.with(|slot| {
            if let Some(col) = slot.borrow().as_ref()
                && col.registry_id == registry_id
            {
                for r in &col.unmounted_secret_refs {
                    secret_refs.insert(r.clone());
                }
                for r in &col.unmounted_hidden_refs {
                    hidden_refs.insert(r.clone());
                }
            }
        });
        for e in &live_entries {
            if Self::is_secret_fail_closed(e) {
                secret_refs.insert(e.r#ref.clone());
            }
        }
        // Drain strictly FIFO so nested batch events and subscriber-emitted changes
        // execute strictly in chronological order behind earlier pending events.
        while let Some((entry, mut change, from_invoke, hist_groups)) =
            DEFERRED_OBSERVERS.with(|map| {
                let mut guard = map.borrow_mut();
                guard
                    .get_mut(&registry_id)
                    .and_then(|st| st.queue.pop_front())
            })
        {
            let (still_same_reg, reg_unmounted_secret, reg_unmounted_hidden, subs) = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let same = inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token);
                let unmounted_sec = inner
                    .active_batch_unmounted_secret_refs
                    .contains(&change.r#ref);
                let unmounted_hid = inner
                    .active_batch_unmounted_hidden_refs
                    .contains(&change.r#ref);
                (
                    same,
                    unmounted_sec,
                    unmounted_hid,
                    inner.subscriptions.clone(),
                )
            };
            let hidden = hidden_refs.contains(&change.r#ref)
                || reg_unmounted_hidden
                || (still_same_reg && Self::is_hidden_fail_closed(&entry));
            if !hidden {
                // Recheck secrecy right before delivering each event so an earlier synchronous
                // observer that marks a control secret immediately redacts subsequent deliveries.
                let now_secret = secret_refs.contains(&change.r#ref)
                    || reg_unmounted_secret
                    || (still_same_reg && Self::is_secret_fail_closed(&entry));
                if now_secret {
                    secret_refs.insert(change.r#ref.clone());
                    change.value = Value::String(REDACTED.to_string());
                    change.previous = Value::String(REDACTED.to_string());
                }
                struct FlushObserverGuard {
                    prev_groups: Vec<u64>,
                    prev_token: Option<(u64, u64)>,
                }
                impl Drop for FlushObserverGuard {
                    fn drop(&mut self) {
                        CURRENT_OBSERVER_EVENT_TOKEN.with(|c| c.set(self.prev_token));
                        replace_history_groups(std::mem::take(&mut self.prev_groups));
                        DELIVERING_TO_OBSERVERS.with(|c| c.set(c.get().saturating_sub(1)));
                    }
                }
                DELIVERING_TO_OBSERVERS.with(|c| c.set(c.get() + 1));
                let prev_groups = replace_history_groups(hist_groups.clone());
                let prev_token = CURRENT_OBSERVER_EVENT_TOKEN
                    .with(|c| c.replace(Some((registry_id, entry.token))));
                let _flush_obs_guard = FlushObserverGuard {
                    prev_groups,
                    prev_token,
                };
                with_source(ChangeSource::Programmatic, || {
                    if from_invoke {
                        // Deliver outside `CaptureScopeGuard` so observer-emitted writes are NEVER
                        // captured into `ActResult.changes`, while marking this specific delivery
                        // as our own invoke write for `AgentHistory`'s undo observer.
                        let _own = OwnInvokeDeliveryGuard::set(Some(registry_id));
                        for sub in &subs {
                            if matches_observe_options(&change, &sub.options) {
                                (sub.listener)(&change);
                            }
                        }
                    } else {
                        for sub in &subs {
                            if matches_observe_options(&change, &sub.options) {
                                (sub.listener)(&change);
                            }
                        }
                    }
                });
            }
            // If this was the last queued event for any closed `record_batch` group, commit
            // each ready group immediately so undo entries stay in exact chronological position.
            if !hist_groups.is_empty() {
                let ready_closers: Vec<Box<dyn FnOnce()>> = DEFERRED_OBSERVERS.with(|map| {
                    let mut guard = map.borrow_mut();
                    let mut closers = Vec::new();
                    if let Some(st) = guard.get_mut(&registry_id) {
                        for &gid in &hist_groups {
                            if !st.queue.iter().any(|(_, _, _, gs)| gs.contains(&gid))
                                && let Some(list) = st.deferred_group_closers.remove(&gid)
                            {
                                closers.extend(list);
                            }
                        }
                    }
                    closers
                });
                for close_fn in ready_closers {
                    close_fn();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn append_diff_into_batch(
        &self,
        entry: &LiveEntry,
        before_raw: &BTreeMap<String, Value>,
        before_comp: &AgentComponent,
        after_raw: &BTreeMap<String, Value>,
        after_comp: &AgentComponent,
        secret_event: bool,
        change_start: usize,
        exec_source: ChangeSource,
        reconcile_reported: bool,
        publish_to_observers: bool,
        before_ext_seq: u64,
        step_observed_public_keys: &mut HashSet<String>,
    ) -> Vec<(String, Value, Value)> {
        let external_keys: HashSet<String> = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .last_external_change_by_id_key
                .iter()
                .filter_map(|((entry_id, key), &seq)| {
                    if entry_id == &entry.id && seq > before_ext_seq {
                        Some(key.clone())
                    } else {
                        None
                    }
                })
                .collect()
        };
        let mut to_notify: Vec<(String, Value, Value)> = Vec::new();
        let mut deferred_notify: Vec<(String, Value, Value)> = Vec::new();
        ACTIVE_BATCH_CHANGES.with(|slot| {
            let mut guard = slot.borrow_mut();
            let Some(col) = guard.as_mut() else {
                return;
            };
            // Record public keys observed in THIS invocation's intermediate post-invoke
            // snapshot so post-settle reconciliation detects any transient public state key
            // that later clears/disappears without carrying over into subsequent steps or
            // inventing removals for custom event-only keys.
            if !reconcile_reported {
                for k in after_comp.state.keys() {
                    step_observed_public_keys.insert(k.clone());
                }
                if after_comp.text.is_some() {
                    step_observed_public_keys.insert("text".to_string());
                }
            }
            let captured = &mut col.changes;
            let mut keys: Vec<String> = before_raw
                .keys()
                .chain(after_raw.keys())
                .chain(before_comp.state.keys())
                .chain(after_comp.state.keys())
                .cloned()
                .collect();
            if reconcile_reported {
                for ev in &captured[change_start..] {
                    if ev.r#ref == entry.r#ref && step_observed_public_keys.contains(&ev.key) {
                        keys.push(ev.key.clone());
                    }
                }
            }
            if before_comp.text.is_some() || after_comp.text.is_some() {
                keys.push("text".to_string());
            }
            keys.sort();
            keys.dedup();
            for key in &keys {
                if is_reserved_component_field(key) && key != "text" {
                    continue;
                }
                if external_keys.contains(key) {
                    continue;
                }
                let raw_prev = before_raw.get(key).cloned().unwrap_or(Value::Null);
                let raw_next = after_raw.get(key).cloned().unwrap_or(Value::Null);
                let (ser_prev, ser_next) = if key == "text" {
                    let prev_text = before_comp
                        .text
                        .as_ref()
                        .map(|t| serde_json::to_value(t).unwrap_or(Value::Null))
                        .unwrap_or_else(|| raw_prev.clone());
                    let next_text = after_comp
                        .text
                        .as_ref()
                        .map(|t| serde_json::to_value(t).unwrap_or(Value::Null))
                        .unwrap_or_else(|| raw_next.clone());
                    (prev_text, next_text)
                } else if key == "pending" || key == "disabled" {
                    // Normalize omitted falsy boolean status keys consistently across Rust
                    // and TSX so clearing `pending` / `disabled` always emits `true -> false`.
                    (
                        Value::Bool(before_comp.state.get(key) == Some(&Value::Bool(true))),
                        Value::Bool(after_comp.state.get(key) == Some(&Value::Bool(true))),
                    )
                } else if key == "error" {
                    // Normalize empty/absent `error` to `null` consistently across Rust and TSX.
                    let norm_err = |v: Option<&Value>| match v {
                        Some(Value::String(s)) if !s.is_empty() => Value::String(s.clone()),
                        _ => Value::Null,
                    };
                    (
                        norm_err(before_comp.state.get(key)),
                        norm_err(after_comp.state.get(key)),
                    )
                } else {
                    (
                        before_comp.state.get(key).cloned().unwrap_or(Value::Null),
                        after_comp.state.get(key).cloned().unwrap_or(Value::Null),
                    )
                };
                let is_normalized_status =
                    matches!(key.as_str(), "text" | "pending" | "disabled" | "error");
                let next_val = if secret_event {
                    Value::String(REDACTED.to_string())
                } else if is_normalized_status {
                    ser_next.clone()
                } else {
                    after_comp
                        .state
                        .get(key)
                        .cloned()
                        .unwrap_or(raw_next.clone())
                };
                let last_reported = captured[change_start..]
                    .iter()
                    .rev()
                    .find(|c| c.r#ref == after_comp.r#ref && c.key == *key)
                    .cloned();
                if let Some(prev_ev) = last_reported {
                    // Do not reconcile an already-emitted explicit key before `run_settle`
                    // (a controlled control's backing state may catch up during settle).
                    if !reconcile_reported || prev_ev.value == next_val {
                        continue;
                    }
                    let prev_for_ev = if secret_event {
                        Value::String(REDACTED.to_string())
                    } else {
                        prev_ev.value
                    };
                    if entry.auto_observe && publish_to_observers {
                        // Publish settled normalization to observers/AgentHistory ONLY when
                        // `auto_observe` is enabled and observer delivery is active.
                        to_notify.push((key.clone(), next_val, prev_for_ev));
                    } else {
                        if entry.auto_observe {
                            deferred_notify.push((
                                key.clone(),
                                next_val.clone(),
                                prev_for_ev.clone(),
                            ));
                        }
                        captured.push(ObservedChange {
                            r#ref: after_comp.r#ref.clone(),
                            component: after_comp.component.clone(),
                            id: entry.id.clone(),
                            label: after_comp.label.clone(),
                            section: after_comp.section.clone(),
                            key: key.clone(),
                            value: next_val,
                            previous: prev_for_ev,
                            reason: "agent-action".to_string(),
                            source: exec_source,
                        });
                    }
                } else {
                    // Detect changes in serialized normalized values (or raw state for
                    // secret/non-normalized keys so secret transitions still emit redacted diffs).
                    let unchanged = if is_normalized_status && !secret_event {
                        ser_prev == ser_next
                    } else {
                        raw_prev == raw_next && ser_prev == ser_next
                    };
                    if unchanged {
                        continue;
                    }
                    let prev_val = if secret_event {
                        Value::String(REDACTED.to_string())
                    } else if is_normalized_status {
                        ser_prev
                    } else {
                        before_comp.state.get(key).cloned().unwrap_or(raw_prev)
                    };
                    if entry.auto_observe && publish_to_observers {
                        // Publish unreported keys on auto-observed controls to observers
                        // (including `AgentHistory`) and the active batch without duplicating
                        // keys that already emitted an explicit change event.
                        to_notify.push((key.clone(), next_val, prev_val));
                    } else {
                        if entry.auto_observe {
                            deferred_notify.push((key.clone(), next_val.clone(), prev_val.clone()));
                        }
                        captured.push(ObservedChange {
                            r#ref: after_comp.r#ref.clone(),
                            component: after_comp.component.clone(),
                            id: entry.id.clone(),
                            label: after_comp.label.clone(),
                            section: after_comp.section.clone(),
                            key: key.clone(),
                            value: next_val,
                            previous: prev_val,
                            reason: "agent-action".to_string(),
                            source: exec_source,
                        });
                    }
                }
            }
        });
        if !to_notify.is_empty() {
            let _cap = CaptureScopeGuard::enter(self.instance_id());
            for (key, next_val, prev_val) in to_notify {
                // Stop emitting synthesized changes if an earlier observer replaced or
                // unmounted this registration so changes are never attributed to a new ref.
                let still_same_reg = {
                    let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner
                        .entries_by_id
                        .get(&entry.id)
                        .is_some_and(|e| e.token == entry.token)
                };
                if !still_same_reg {
                    break;
                }
                self.emit_change_with_redaction(
                    &entry.id,
                    Some(entry.token),
                    key,
                    next_val,
                    prev_val,
                    "agent-action",
                    exec_source,
                    secret_event,
                    false,
                );
            }
        }
        deferred_notify
    }
}

fn merge_descriptor_actions(
    actions: Vec<(String, ActionHandler)>,
    context_actions: Vec<(String, ContextActionHandler)>,
    action_order: Vec<String>,
) -> Vec<(String, EntryAction)> {
    let mut plain_map: HashMap<String, ActionHandler> = actions.into_iter().collect();
    let mut ctx_map: HashMap<String, ContextActionHandler> = context_actions.into_iter().collect();
    let mut merged = Vec::with_capacity(plain_map.len() + ctx_map.len());

    for name in action_order {
        if let Some(handler) = ctx_map.remove(&name) {
            plain_map.remove(&name);
            merged.push((name, EntryAction::WithContext(handler)));
        } else if let Some(handler) = plain_map.remove(&name) {
            merged.push((name, EntryAction::Plain(handler)));
        }
    }

    // Preserve any handlers pushed directly onto `descriptor.actions`.
    for (name, handler) in plain_map {
        merged.push((name, EntryAction::Plain(handler)));
    }
    for (name, handler) in ctx_map {
        merged.push((name, EntryAction::WithContext(handler)));
    }

    merged
}

fn non_empty_opt(s: Option<&str>) -> Option<String> {
    s.filter(|v| !v.is_empty()).map(str::to_string)
}

fn read_label(entry: &LiveEntry) -> Option<String> {
    entry
        .label
        .as_ref()
        .and_then(|f| f())
        .filter(|s| !s.is_empty())
}

fn read_raw_state(entry: &LiveEntry) -> BTreeMap<String, Value> {
    let mut state = (entry.state)();
    // Preserve raw status values (`pending: false`, `error: ""`/`null`) in `read_raw_state`
    // so setter verification (e.g. idempotent `setPending(false)`) compares against the
    // actual state; public snapshot normalization omits falsy/empty status keys in `serialize_entry`.
    if let Some(pf) = &entry.pending {
        state.insert("pending".to_string(), Value::Bool(pf()));
    }
    if let Some(ef) = &entry.error {
        match ef() {
            Some(msg) => {
                state.insert("error".to_string(), Value::String(msg));
            }
            None => {
                state.insert("error".to_string(), Value::Null);
            }
        }
    }
    state
}

fn read_items(entry: &LiveEntry) -> Option<Vec<AgentItem>> {
    entry.items.as_ref().map(|f| f())
}

fn is_hidden(entry: &LiveEntry) -> bool {
    if entry.scope.hidden.unwrap_or(false) {
        return true;
    }
    if entry.hidden.as_ref().is_some_and(|f| f()) {
        return true;
    }
    false
}

fn is_secret(entry: &LiveEntry, raw_state: &BTreeMap<String, Value>) -> bool {
    entry.secret
        || entry.scope.secret.unwrap_or(false)
        || raw_state.get("masked") == Some(&Value::Bool(true))
}

fn is_disabled(entry: &LiveEntry, raw_state: &BTreeMap<String, Value>) -> bool {
    if let Some(f) = &entry.disabled {
        return f();
    }
    raw_state.get("disabled") == Some(&Value::Bool(true))
}

fn effective_confirm(entry: &LiveEntry) -> Option<String> {
    non_empty_opt(entry.confirm.as_deref())
        .or_else(|| non_empty_opt(entry.scope.confirm.as_deref()))
}

fn list_actions(entry: &LiveEntry) -> Vec<String> {
    entry.actions.iter().map(|(name, _)| name.clone()).collect()
}

fn is_reserved_component_field(key: &str) -> bool {
    matches!(
        key,
        "ref"
            | "component"
            | "label"
            | "testId"
            | "section"
            | "row"
            | "confirm"
            | "offPage"
            | "reveals"
            | "items"
            | "more"
            | "text"
            | "actions"
    )
}

fn serialize_entry(entry: &LiveEntry) -> AgentComponent {
    let raw_state = read_raw_state(entry);
    let secret = is_secret(entry, &raw_state);
    let disabled = is_disabled(entry, &raw_state);
    let label = read_label(entry);
    let raw_items = read_items(entry);

    let actions = if disabled {
        Vec::new()
    } else {
        list_actions(entry)
    };

    let mut state_out = BTreeMap::new();
    let mut state_text: Option<Vec<String>> = None;

    for (k, v) in raw_state {
        if k == "text" {
            if let Value::Array(arr) = v {
                let lines: Vec<String> = arr
                    .into_iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect();
                if !lines.is_empty() {
                    state_text = Some(lines);
                }
            }
            continue;
        }
        if is_reserved_component_field(&k) {
            continue;
        }
        // Normalize semantic status keys in public snapshot projection: omit falsy `pending`
        // and empty/null `error` while keeping raw values intact in `read_raw_state`.
        if k == "pending" && v != Value::Bool(true) {
            continue;
        }
        if k == "error" && !matches!(&v, Value::String(s) if !s.is_empty()) {
            continue;
        }
        let val = if is_redacted_field(&k) {
            redact_value(v, secret)
        } else {
            v
        };
        state_out.insert(k, val);
    }

    // Always project the effective disabled predicate (`disabled_fn` overrides raw state)
    // so snapshots, `expect`, and incremental `changes` agree with action gating.
    if disabled {
        state_out.insert("disabled".to_string(), Value::Bool(true));
    } else if entry.disabled.is_some() {
        state_out.remove("disabled");
    }

    let raw_text = entry
        .text
        .as_ref()
        .map(|f| f())
        .filter(|lines| !lines.is_empty())
        .or(state_text);

    let text = raw_text.map(|lines| {
        if secret {
            vec![REDACTED.to_string()]
        } else {
            lines
        }
    });

    let (items, more) = match raw_items {
        Some(list) if !list.is_empty() => {
            if list.len() > MAX_SNAPSHOT_ITEMS {
                let extra = list.len() - MAX_SNAPSHOT_ITEMS;
                (
                    Some(list.into_iter().take(MAX_SNAPSHOT_ITEMS).collect()),
                    Some(extra),
                )
            } else {
                (Some(list), None)
            }
        }
        _ => (None, None),
    };

    let test_id = entry
        .test_id_fn
        .as_ref()
        .and_then(|f| f())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| entry.test_id.clone());

    AgentComponent {
        r#ref: entry.r#ref.clone(),
        component: entry.component.clone(),
        label,
        test_id,
        section: non_empty_opt(entry.scope.section.as_deref()),
        row: non_empty_opt(entry.scope.row.as_deref()),
        confirm: effective_confirm(entry),
        off_page: None,
        reveals: if entry.reveals { Some(true) } else { None },
        items,
        more,
        text,
        actions,
        state: state_out,
    }
}

fn evaluate_expect_step(step: &AgentStep, target_comp: Option<&AgentComponent>) -> AgentStepResult {
    let pairs: Vec<(String, Value)> = if step.args.len() == 1
        && let Some(obj) = step.args[0].as_object()
        && !obj.is_empty()
    {
        obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    } else if step.args.len() == 2
        && let Some(key) = step.args[0].as_str()
    {
        vec![(key.to_string(), step.args[1].clone())]
    } else {
        return AgentStepResult::failure(
            &step.r#ref,
            &step.action,
            AgentErrorCode::Other("invalid-expect-args".to_string()),
        )
        .with_detail("expect requires { key: expected } or [key, expected]");
    };

    let Some(comp) = target_comp else {
        if pairs.len() == 1 && pairs[0].0 == "visible" && pairs[0].1 == Value::Bool(false) {
            return AgentStepResult::success(&step.r#ref, &step.action);
        }
        return AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::NotFound);
    };

    let comp_val = serde_json::to_value(comp).unwrap_or(Value::Null);
    let obj = comp_val.as_object();
    for (key, expected) in &pairs {
        let actual = match key.as_str() {
            "visible" => Value::Bool(comp.off_page != Some(true)),
            "disabled" => obj
                .and_then(|m| m.get("disabled"))
                .cloned()
                .unwrap_or(Value::Bool(false)),
            "pending" => obj
                .and_then(|m| m.get("pending"))
                .cloned()
                .unwrap_or(Value::Bool(false)),
            "offPage" => Value::Bool(comp.off_page == Some(true)),
            other => obj
                .and_then(|m| m.get(other))
                .cloned()
                .unwrap_or(Value::Null),
        };
        if actual != *expected {
            return AgentStepResult::failure(
                &comp.r#ref,
                &step.action,
                AgentErrorCode::ExpectationFailed,
            )
            .with_detail(format!("Expected {key}={expected}, got {actual}"));
        }
    }

    AgentStepResult::success(&comp.r#ref, &step.action)
}

enum TargetMatch<T> {
    Found(T),
    Ambiguous(String),
    NotFound,
}

fn row_matches(entry_row: Option<&str>, row_filter: Option<&str>) -> bool {
    let Some(filter) = row_filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    entry_row.is_some_and(|r| r.trim().eq_ignore_ascii_case(filter))
}

fn section_matches_exact(entry_section: Option<&str>, sec_needle: &str) -> bool {
    entry_section.is_some_and(|s| s.trim().eq_ignore_ascii_case(sec_needle))
}

fn section_matches_fuzzy(entry_section: Option<&str>, sec_needle: &str) -> bool {
    let needle = sec_needle.trim().to_lowercase();
    entry_section.is_some_and(|s| {
        let lower = s.trim().to_lowercase();
        lower == needle || lower.ends_with(&format!("> {needle}")) || lower.contains(&needle)
    })
}

fn format_ambiguous_candidates(
    target: &str,
    candidates: impl Iterator<Item = (String, Option<String>, Option<String>)>,
) -> String {
    let desc: Vec<String> = candidates
        .map(|(r, sec, row)| {
            let mut tags = Vec::new();
            if let Some(s) = sec.filter(|s| !s.is_empty()) {
                tags.push(s);
            }
            if let Some(rw) = row.filter(|s| !s.is_empty()) {
                tags.push(format!("row={rw}"));
            }
            if tags.is_empty() {
                r
            } else {
                format!("{r} ({})", tags.join(", "))
            }
        })
        .collect();
    format!("Multiple matches for \"{target}\": {}", desc.join(", "))
}

fn resolve_live_target(
    live_entries: &[Arc<LiveEntry>],
    target: &str,
    row_filter: Option<&str>,
) -> TargetMatch<Arc<LiveEntry>> {
    // 1. Exact runtime `ref` match.
    if let Some(by_ref) = live_entries
        .iter()
        .find(|e| e.r#ref == target && !is_hidden(e))
    {
        return TargetMatch::Found(Arc::clone(by_ref));
    }

    // 2. "Section > Label" path targeting.
    if let Some((sec_part, lbl_part)) = target.rsplit_once(" > ") {
        let sec_needle = sec_part.trim().to_lowercase();
        let lbl_needle = lbl_part.trim().to_lowercase();
        if !sec_needle.is_empty() && !lbl_needle.is_empty() {
            let mut matches: Vec<Arc<LiveEntry>> = live_entries
                .iter()
                .filter(|e| {
                    !is_hidden(e)
                        && row_matches(e.scope.row.as_deref(), row_filter)
                        && read_label(e).is_some_and(|l| l.trim().to_lowercase() == lbl_needle)
                        && section_matches_exact(e.scope.section.as_deref(), &sec_needle)
                })
                .cloned()
                .collect();
            if matches.is_empty() {
                matches = live_entries
                    .iter()
                    .filter(|e| {
                        !is_hidden(e)
                            && row_matches(e.scope.row.as_deref(), row_filter)
                            && read_label(e).is_some_and(|l| l.trim().to_lowercase() == lbl_needle)
                            && section_matches_fuzzy(e.scope.section.as_deref(), &sec_needle)
                    })
                    .cloned()
                    .collect();
            }
            if matches.len() == 1 {
                return TargetMatch::Found(matches.into_iter().next().unwrap());
            }
            if matches.len() > 1 {
                let detail = format_ambiguous_candidates(
                    target,
                    matches.iter().map(|e| {
                        (
                            e.r#ref.clone(),
                            e.scope.section.clone(),
                            e.scope.row.clone(),
                        )
                    }),
                );
                return TargetMatch::Ambiguous(detail);
            }
        }
    }

    // 3. Case-insensitive trimmed `label` match (with ambiguity check & optional row filter).
    let needle = target.trim().to_lowercase();
    let label_matches: Vec<Arc<LiveEntry>> = live_entries
        .iter()
        .filter(|e| {
            !is_hidden(e)
                && row_matches(e.scope.row.as_deref(), row_filter)
                && read_label(e).is_some_and(|l| l.trim().to_lowercase() == needle)
        })
        .cloned()
        .collect();
    if label_matches.len() == 1 {
        return TargetMatch::Found(label_matches.into_iter().next().unwrap());
    }
    if label_matches.len() > 1 {
        let detail = format_ambiguous_candidates(
            target,
            label_matches.iter().map(|e| {
                (
                    e.r#ref.clone(),
                    e.scope.section.clone(),
                    e.scope.row.clone(),
                )
            }),
        );
        return TargetMatch::Ambiguous(detail);
    }

    // 4. Exact instance `id` fallback.
    if let Some(by_id) = live_entries.iter().find(|e| {
        e.id == target && !is_hidden(e) && row_matches(e.scope.row.as_deref(), row_filter)
    }) {
        return TargetMatch::Found(Arc::clone(by_id));
    }

    TargetMatch::NotFound
}

fn resolve_off_page_target<'a>(
    off_page_entries: &'a [OffPageEntry],
    target: &str,
    row_filter: Option<&str>,
) -> TargetMatch<&'a OffPageEntry> {
    // 1. Exact runtime `ref` match.
    if let Some(by_ref) = off_page_entries.iter().find(|e| e.r#ref == target) {
        return TargetMatch::Found(by_ref);
    }

    // 2. "Section > Label" path targeting.
    if let Some((sec_part, lbl_part)) = target.rsplit_once(" > ") {
        let sec_needle = sec_part.trim().to_lowercase();
        let lbl_needle = lbl_part.trim().to_lowercase();
        if !sec_needle.is_empty() && !lbl_needle.is_empty() {
            let mut matches: Vec<&'a OffPageEntry> = off_page_entries
                .iter()
                .filter(|e| {
                    row_matches(e.row.as_deref(), row_filter)
                        && e.label
                            .as_deref()
                            .is_some_and(|l| l.trim().to_lowercase() == lbl_needle)
                        && section_matches_exact(e.section.as_deref(), &sec_needle)
                })
                .collect();
            if matches.is_empty() {
                matches = off_page_entries
                    .iter()
                    .filter(|e| {
                        row_matches(e.row.as_deref(), row_filter)
                            && e.label
                                .as_deref()
                                .is_some_and(|l| l.trim().to_lowercase() == lbl_needle)
                            && section_matches_fuzzy(e.section.as_deref(), &sec_needle)
                    })
                    .collect();
            }
            if matches.len() == 1 {
                return TargetMatch::Found(matches[0]);
            }
            if matches.len() > 1 {
                let detail = format_ambiguous_candidates(
                    target,
                    matches
                        .iter()
                        .map(|e| (e.r#ref.clone(), e.section.clone(), e.row.clone())),
                );
                return TargetMatch::Ambiguous(detail);
            }
        }
    }

    // 3. Case-insensitive trimmed `label` match.
    let needle = target.trim().to_lowercase();
    let label_matches: Vec<&'a OffPageEntry> = off_page_entries
        .iter()
        .filter(|e| {
            row_matches(e.row.as_deref(), row_filter)
                && e.label
                    .as_deref()
                    .is_some_and(|l| l.trim().to_lowercase() == needle)
        })
        .collect();
    if label_matches.len() == 1 {
        return TargetMatch::Found(label_matches[0]);
    }
    if label_matches.len() > 1 {
        let detail = format_ambiguous_candidates(
            target,
            label_matches
                .iter()
                .map(|e| (e.r#ref.clone(), e.section.clone(), e.row.clone())),
        );
        return TargetMatch::Ambiguous(detail);
    }

    // 4. Exact instance `id` fallback.
    if let Some(by_id) = off_page_entries
        .iter()
        .find(|e| e.id == target && row_matches(e.row.as_deref(), row_filter))
    {
        return TargetMatch::Found(by_id);
    }

    TargetMatch::NotFound
}

fn resolve_revealer_live(
    live_entries: &[Arc<LiveEntry>],
    target: Option<&str>,
    revealer_id: Option<&str>,
    revealer_ref: Option<&str>,
) -> Option<Arc<LiveEntry>> {
    if let Some(id) = revealer_id
        && let Some(e) = live_entries.iter().find(|e| e.id == id && !is_hidden(e))
    {
        return Some(Arc::clone(e));
    }
    if let Some(r) = revealer_ref
        && let Some(e) = live_entries.iter().find(|e| e.r#ref == r && !is_hidden(e))
    {
        return Some(Arc::clone(e));
    }
    if let Some(t) = target {
        if let Some(e) = live_entries.iter().find(|e| e.r#ref == t && !is_hidden(e)) {
            return Some(Arc::clone(e));
        }
        if let Some(e) = live_entries.iter().find(|e| e.id == t && !is_hidden(e)) {
            return Some(Arc::clone(e));
        }
        let needle = t.trim().to_lowercase();
        for e in live_entries {
            if is_hidden(e) {
                continue;
            }
            if let Some(label) = read_label(e)
                && label.trim().to_lowercase() == needle
            {
                return Some(Arc::clone(e));
            }
        }
    }
    None
}

fn revealer_exists(
    link: &ResolvedRevealLink,
    live_entries: &[Arc<LiveEntry>],
    off_page_entries: &[OffPageEntry],
) -> bool {
    if resolve_revealer_live(
        live_entries,
        link.revealer_target.as_deref(),
        link.revealer_id.as_deref(),
        link.revealer_ref.as_deref(),
    )
    .is_some()
    {
        return true;
    }

    for off in off_page_entries {
        if link.revealer_ref.as_deref() == Some(off.r#ref.as_str()) {
            return true;
        }
        if link.revealer_id.as_deref() == Some(off.id.as_str()) {
            return true;
        }
        if let Some(target) = link.revealer_target.as_deref() {
            if off.r#ref == target || off.id == target {
                return true;
            }
            if off
                .label
                .as_deref()
                .is_some_and(|l| l.trim().to_lowercase() == target.trim().to_lowercase())
            {
                return true;
            }
        }
    }

    false
}

fn snapshot_reveal_chain(
    scope: &AgentScopeMeta,
    live_entries: &[Arc<LiveEntry>],
    off_page_entries: &[OffPageEntry],
) -> Vec<ResolvedRevealLink> {
    scope
        .normalized_reveals()
        .into_iter()
        .map(|binding| {
            if let Some(live) =
                resolve_revealer_live(live_entries, Some(&binding.revealer), None, None)
            {
                return ResolvedRevealLink {
                    revealer_ref: Some(live.r#ref.clone()),
                    revealer_id: Some(live.id.clone()),
                    revealer_target: Some(binding.revealer),
                    value: binding.value,
                    action: binding.action,
                };
            }
            let target_lower = binding.revealer.trim().to_lowercase();
            if let Some(off) = off_page_entries.iter().find(|off| {
                off.r#ref == binding.revealer
                    || off.id == binding.revealer
                    || off
                        .label
                        .as_deref()
                        .is_some_and(|l| l.trim().to_lowercase() == target_lower)
            }) {
                return ResolvedRevealLink {
                    revealer_ref: Some(off.r#ref.clone()),
                    revealer_id: Some(off.id.clone()),
                    revealer_target: Some(binding.revealer),
                    value: binding.value,
                    action: binding.action,
                };
            }
            ResolvedRevealLink {
                revealer_ref: None,
                revealer_id: None,
                revealer_target: Some(binding.revealer),
                value: binding.value,
                action: binding.action,
            }
        })
        .collect()
}

fn same_reveal_link(a: &ResolvedRevealLink, b: &ResolvedRevealLink) -> bool {
    if a.value != b.value {
        return false;
    }
    if let (Some(ar), Some(br)) = (&a.revealer_ref, &b.revealer_ref) {
        return ar == br;
    }
    if let (Some(ai), Some(bi)) = (&a.revealer_id, &b.revealer_id) {
        return ai == bi;
    }
    if let (Some(at), Some(bt)) = (&a.revealer_target, &b.revealer_target) {
        return at.trim().to_lowercase() == bt.trim().to_lowercase();
    }
    false
}

fn same_reveal_chain(a: &[ResolvedRevealLink], b: &[ResolvedRevealLink]) -> bool {
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(x, y)| same_reveal_link(x, y))
}

#[allow(clippy::too_many_arguments)]
fn find_matching_off_page(
    off_page_order: &[String],
    off_page_by_ref: &HashMap<String, OffPageEntry>,
    component: &str,
    id: &str,
    explicit_id: bool,
    label: Option<&str>,
    section: Option<&str>,
    reveal_chain: &[ResolvedRevealLink],
) -> Option<String> {
    if reveal_chain.is_empty() || off_page_by_ref.is_empty() {
        return None;
    }

    for r in off_page_order {
        let Some(off) = off_page_by_ref.get(r) else {
            continue;
        };
        if off.component != component {
            continue;
        }
        if !same_reveal_chain(&off.reveal_chain, reveal_chain) {
            continue;
        }
        if explicit_id || off.explicit_id {
            if explicit_id && off.explicit_id && off.id == id {
                return Some(off.r#ref.clone());
            }
            continue;
        }
        if off.label.as_deref().unwrap_or("") == label.unwrap_or("")
            && off.section.as_deref().unwrap_or("") == section.unwrap_or("")
        {
            return Some(off.r#ref.clone());
        }
    }
    None
}

fn filter_items(items: Vec<AgentItem>, needle: Option<&str>) -> Vec<AgentItem> {
    match needle {
        Some(n) => items
            .into_iter()
            .filter(|item| {
                item.label.to_lowercase().contains(n) || item.value.to_lowercase().contains(n)
            })
            .collect(),
        None => items,
    }
}

fn matches_observe_options(change: &ObservedChange, opts: &ObserveOptions) -> bool {
    if let Some(ref_filter) = opts.r#ref.as_deref().filter(|s| !s.is_empty())
        && change.r#ref != ref_filter
    {
        return false;
    }
    if let Some(comp_filter) = opts.component.as_deref().filter(|s| !s.is_empty())
        && change.component.to_lowercase() != comp_filter.trim().to_lowercase()
    {
        return false;
    }
    if let Some(sec_filter) = opts.section.as_deref().filter(|s| !s.is_empty()) {
        let needle = sec_filter.trim().to_lowercase();
        let matches = change
            .section
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains(&needle));
        if !matches {
            return false;
        }
    }
    true
}

struct MutationCheck {
    verifiable: bool,
    key: Option<String>,
    is_idempotent: bool,
    expect_cleared: bool,
}

fn extract_setter_key(action: &str) -> Option<String> {
    let rest = action.strip_prefix("set")?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    if !first.is_ascii_uppercase() {
        return None;
    }
    let mut key = String::with_capacity(rest.len());
    key.push(first.to_ascii_lowercase());
    key.push_str(chars.as_str());
    Some(key)
}

fn infer_state_mutation(
    resolved_action: &str,
    final_args: &[Value],
    before_state: &BTreeMap<String, Value>,
    entry: &LiveEntry,
) -> MutationCheck {
    if let Some(key) = extract_setter_key(resolved_action) {
        let is_tracked =
            before_state.contains_key(&key) || entry.controlled_keys.iter().any(|ck| ck == &key);
        if is_tracked {
            let is_idempotent =
                before_state.contains_key(&key) && before_state.get(&key) == final_args.first();
            return MutationCheck {
                verifiable: true,
                key: Some(key),
                is_idempotent,
                expect_cleared: false,
            };
        }
    }

    if resolved_action == "select" && before_state.contains_key("value") {
        return MutationCheck {
            verifiable: true,
            key: Some("value".to_string()),
            is_idempotent: before_state.get("value") == final_args.first(),
            expect_cleared: false,
        };
    }

    if resolved_action == "clearSelection"
        && (before_state.contains_key("value")
            || entry.controlled_keys.iter().any(|ck| ck == "value"))
    {
        // `clearSelection` clears a selection to `null` (absent/null). Even an empty string
        // `""` is a real string value (e.g. an empty-string option or open combobox value),
        // so `clearSelection` is verified to settle to absent/`null` (never merely to `""`).
        let already_empty = before_state.get("value").is_none_or(Value::is_null);
        return MutationCheck {
            verifiable: true,
            key: Some("value".to_string()),
            is_idempotent: already_empty,
            expect_cleared: true,
        };
    }

    if matches!(resolved_action, "open" | "show") && before_state.contains_key("open") {
        return MutationCheck {
            verifiable: true,
            key: Some("open".to_string()),
            is_idempotent: before_state.get("open") == Some(&Value::Bool(true)),
            expect_cleared: false,
        };
    }

    if matches!(resolved_action, "close" | "hide") && before_state.contains_key("open") {
        return MutationCheck {
            verifiable: true,
            key: Some("open".to_string()),
            is_idempotent: before_state.get("open") == Some(&Value::Bool(false)),
            expect_cleared: false,
        };
    }

    if resolved_action == "toggle" {
        let key = if before_state.contains_key("open") {
            Some("open")
        } else if before_state.contains_key("checked") {
            Some("checked")
        } else if before_state.contains_key("pressed") {
            Some("pressed")
        } else {
            None
        };
        if let Some(k) = key {
            return MutationCheck {
                verifiable: true,
                key: Some(k.to_string()),
                is_idempotent: false,
                expect_cleared: false,
            };
        }
    }

    if resolved_action == "clear" {
        let key = if before_state.contains_key("value") {
            Some("value")
        } else if before_state.contains_key("query") {
            Some("query")
        } else if before_state.contains_key("values") {
            Some("values")
        } else {
            None
        };
        if let Some(k) = key {
            let is_idempotent = match before_state.get(k) {
                Some(Value::String(s)) => s.is_empty(),
                Some(Value::Null) => true,
                Some(Value::Array(arr)) => arr.is_empty(),
                _ => false,
            };
            return MutationCheck {
                verifiable: true,
                key: Some(k.to_string()),
                is_idempotent,
                expect_cleared: false,
            };
        }
    }

    if resolved_action == "reorder" && before_state.contains_key("order") {
        return MutationCheck {
            verifiable: true,
            key: Some("order".to_string()),
            is_idempotent: before_state.get("order") == final_args.first(),
            expect_cleared: false,
        };
    }

    if matches!(resolved_action, "move" | "moveUp" | "moveDown")
        && let Some(Value::Array(order)) = before_state.get("order")
    {
        let idx = final_args
            .first()
            .and_then(|target| order.iter().position(|item| item == target));
        let is_idempotent = match (resolved_action, idx) {
            ("move", Some(i)) => final_args
                .get(1)
                .and_then(Value::as_u64)
                .is_some_and(|dest| dest as usize == i),
            ("moveUp", Some(0)) => true,
            ("moveDown", Some(i)) => i + 1 == order.len(),
            _ => false,
        };
        return MutationCheck {
            verifiable: true,
            key: Some("order".to_string()),
            is_idempotent,
            expect_cleared: false,
        };
    }

    MutationCheck {
        verifiable: false,
        key: None,
        is_idempotent: false,
        expect_cleared: false,
    }
}
