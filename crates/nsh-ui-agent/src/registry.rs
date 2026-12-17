use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static NEXT_REGISTRY_ID: AtomicU64 = AtomicU64::new(1);

const MAX_PENDING_HOST_APPROVALS: usize = 64;
const MAX_APPROVAL_ARGS_BYTES: usize = 64 * 1024;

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

thread_local! {
    static ACTIVE_SOURCE: Cell<Option<ChangeSource>> = const { Cell::new(None) };
    // Thread-local nesting depth while delivering events to `observe()` subscribers
    // so observer-triggered writes are never captured into `ActResult.changes`.
    static DELIVERING_TO_OBSERVERS: Cell<usize> = const { Cell::new(0) };
    // Per-thread active batch change collector keyed by registry instance_id.
    static ACTIVE_BATCH_CHANGES: RefCell<Option<(u64, Vec<ObservedChange>)>> = const { RefCell::new(None) };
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
pub type ClosedProbeHook = Arc<dyn Fn() + Send + Sync>;
pub type ConfirmRequestHook = Arc<dyn Fn(&AgentActionRequest, &str) + Send + Sync>;

/// Lifecycle state of an out-of-band host human approval request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
}

/// Public metadata for a pending out-of-band host approval request.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalInfo {
    pub id: String,
    pub request: AgentActionRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
    pub expires_at_secs: u64,
    pub status: ApprovalStatus,
}

/// Non-blocking host notification hook invoked whenever an action pauses with
/// [`AgentErrorCode::PendingApproval`] (`"pending-approval"`).
///
/// The host should present a native confirmation prompt outside the untrusted agent
/// context and call [`AgentRegistry::approve_request`] or [`AgentRegistry::deny_request`].
pub type HostApprovalHook = Arc<dyn Fn(&str, &AgentActionRequest) + Send + Sync>;

#[derive(Debug, Clone)]
struct PendingApprovalRecord {
    info: PendingApprovalInfo,
    canonical_args: Vec<u8>,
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
    pub component: String,
    pub label: Option<LabelFn>,
    pub test_id: Option<LabelFn>,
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
            component: component.into(),
            label: None,
            test_id: None,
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

    pub fn test_id(mut self, test_id: impl Into<String>) -> Self {
        let test_id = test_id.into();
        self.test_id = Some(Arc::new(move || Some(test_id.clone())));
        self
    }

    pub fn test_id_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.test_id = Some(Arc::new(f));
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

    pub fn pending(mut self, pending: bool) -> Self {
        self.pending = Some(Arc::new(move || pending));
        self
    }

    pub fn pending_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.pending = Some(Arc::new(f));
        self
    }

    pub fn error(mut self, error: Option<String>) -> Self {
        self.error = Some(Arc::new(move || error.clone()));
        self
    }

    pub fn error_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.error = Some(Arc::new(f));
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
    /// Optional cooperative cancellation flag checked before each step and reveal hop.
    pub cancel: Option<&'a AtomicBool>,
    pub continue_on_error: bool,
}

fn is_cancelled(options: &ActOptions<'_>) -> bool {
    options.cancel.is_some_and(|c| c.load(Ordering::Acquire))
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
    explicit_id: bool,
    component: String,
    scope: AgentScopeMeta,
    label: Option<LabelFn>,
    test_id: Option<LabelFn>,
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

struct RegistryInner {
    instance_id: u64,
    wire_instance_id: String,
    app_name: Option<String>,
    windows: Vec<String>,
    next_ref_num: u64,
    next_auto_id: u64,
    next_token: u64,
    next_sub_id: u64,
    next_settle_id: u64,
    commit_seq: u64,
    change_seq: u64,
    live_order: Vec<String>,
    entries_by_ref: HashMap<String, Arc<LiveEntry>>,
    entries_by_id: HashMap<String, Arc<LiveEntry>>,
    off_page_order: Vec<String>,
    off_page_by_ref: HashMap<String, OffPageEntry>,
    off_page_ref_by_id: HashMap<String, String>,
    subscriptions: Vec<ObserveSubscription>,
    last_commit_by_id: HashMap<String, u64>,
    last_change_by_id: HashMap<String, u64>,
    settle_hook: Option<SettleHook>,
    settle_listeners: Vec<(u64, SettleHook)>,
    closed_probe_hook: Option<ClosedProbeHook>,
    two_phase_confirm: bool,
    confirm_token_ttl: Duration,
    confirm_request_hook: Option<ConfirmRequestHook>,
    confirm_hmac_key: Option<[u8; 32]>,
    used_confirm_nonces: HashMap<String, u64>,
    host_approvals: HashMap<String, PendingApprovalRecord>,
    host_approval_hook: Option<HostApprovalHook>,
}

impl RegistryInner {
    fn new() -> Self {
        let instance_id = NEXT_REGISTRY_ID.fetch_add(1, Ordering::Relaxed);
        let boot_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Self {
            instance_id,
            wire_instance_id: format!("reg-{}-{instance_id}-{boot_nanos:x}", std::process::id()),
            app_name: None,
            windows: Vec::new(),
            next_ref_num: 1,
            next_auto_id: 1,
            next_token: 1,
            next_sub_id: 1,
            next_settle_id: 1,
            commit_seq: 0,
            change_seq: 0,
            live_order: Vec::new(),
            entries_by_ref: HashMap::new(),
            entries_by_id: HashMap::new(),
            off_page_order: Vec::new(),
            off_page_by_ref: HashMap::new(),
            off_page_ref_by_id: HashMap::new(),
            subscriptions: Vec::new(),
            last_commit_by_id: HashMap::new(),
            last_change_by_id: HashMap::new(),
            settle_hook: None,
            settle_listeners: Vec::new(),
            closed_probe_hook: None,
            two_phase_confirm: false,
            confirm_token_ttl: DEFAULT_CONFIRM_TOKEN_TTL,
            confirm_request_hook: None,
            confirm_hmac_key: None,
            used_confirm_nonces: HashMap::new(),
            host_approvals: HashMap::new(),
            host_approval_hook: None,
        }
    }

    fn ensure_confirm_hmac_key(&mut self) -> Result<[u8; 32], &'static str> {
        if let Some(key) = self.confirm_hmac_key {
            return Ok(key);
        }
        let key = try_generate_confirm_key()?;
        self.confirm_hmac_key = Some(key);
        Ok(key)
    }

    fn prune_expired_approvals(&mut self, now_secs: u64) {
        self.host_approvals
            .retain(|_, rec| rec.info.expires_at_secs >= now_secs);
    }

    fn prune_expired_nonces(&mut self, now_secs: u64) {
        self.used_confirm_nonces
            .retain(|_, exp_secs| *exp_secs >= now_secs);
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
        if let Some(entry) = &removed {
            self.off_page_order.retain(|r| r != ref_id);
            if self
                .off_page_ref_by_id
                .get(&entry.id)
                .is_some_and(|r| r == ref_id)
            {
                self.off_page_ref_by_id.remove(&entry.id);
            }
        }
        removed
    }

    fn insert_off_page(&mut self, entry: OffPageEntry) {
        let ref_id = entry.r#ref.clone();
        let control_id = entry.id.clone();
        if !self.off_page_by_ref.contains_key(&ref_id) {
            self.off_page_order.push(ref_id.clone());
        }
        if let Some(prev) = self.off_page_by_ref.insert(ref_id.clone(), entry)
            && self
                .off_page_ref_by_id
                .get(&prev.id)
                .is_some_and(|r| r == &prev.r#ref)
        {
            self.off_page_ref_by_id.remove(&prev.id);
        }
        self.off_page_ref_by_id.insert(control_id, ref_id);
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

    /// Returns a stable wire-level instance identifier advertised in `ping.instanceId`
    /// so reconnect logic can verify stream identity even across PID reuse.
    pub fn wire_instance_id(&self) -> String {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .wire_instance_id
            .clone()
    }

    /// Sets the advertised application name reported in `ping.app` for generic socket discovery.
    pub fn set_app_name(&self, name: impl Into<String>) {
        let trimmed = name.into().trim().to_string();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.app_name = (!trimmed.is_empty()).then_some(trimmed);
    }

    /// Returns the advertised application name, if configured.
    pub fn app_name(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .app_name
            .clone()
    }

    /// Sets the advertised window titles reported in `ping.windows`.
    pub fn set_windows(&self, windows: Vec<String>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.windows = windows;
    }

    /// Returns the advertised window titles.
    pub fn windows(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .windows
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
            explicit_id,
            component: descriptor.component,
            scope: descriptor.scope,
            label: descriptor.label,
            test_id: descriptor.test_id,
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

        if explicit_id
            && let Some(prev) = inner.entries_by_id.get(&id).cloned()
            && prev.r#ref != r#ref
        {
            inner.entries_by_ref.remove(&prev.r#ref);
            inner.live_order.retain(|r| r != &prev.r#ref);
        }

        if !inner.entries_by_ref.contains_key(&r#ref) {
            inner.live_order.push(r#ref.clone());
        }
        inner
            .entries_by_ref
            .insert(r#ref.clone(), Arc::clone(&entry));
        inner.entries_by_id.insert(id.clone(), entry);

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
        let (entry, live_snapshot, off_page_snapshot) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(existing) = inner.entries_by_ref.get(ref_id) else {
                return;
            };
            if existing.token != token {
                return;
            }
            let Some(entry) = inner.entries_by_ref.remove(ref_id) else {
                return;
            };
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

            (
                entry,
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
            )
        };

        // Evaluate callbacks strictly outside the lock.
        let hidden = is_hidden(&entry);
        let entry_label = read_label(&entry);
        let reveal_chain = snapshot_reveal_chain(&entry.scope, &live_snapshot, &off_page_snapshot);
        let immediate_revealer = reveal_chain.last();
        // Check static secret flags before reading reactive state so full app/runtime
        // teardown never evaluates signal getters when there is no live revealer.
        let static_secret = entry.secret || entry.scope.secret.unwrap_or(false);
        let should_retain = !hidden
            && !static_secret
            && immediate_revealer
                .is_some_and(|link| revealer_exists(link, &live_snapshot, &off_page_snapshot));

        if should_retain {
            let raw_state = read_raw_state(&entry);
            // Also skip `offPage` retention if runtime state marks the control `masked: true`.
            if is_secret(&entry, &raw_state) {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.purge_off_page_depending_on(&entry.id, &entry.r#ref, entry_label.as_deref());
                return;
            }
            let mut snap = serialize_entry(&entry);
            snap.off_page = Some(true);
            snap.test_id = None;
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
        self.emit_change_internal(id, None, key, value, previous, reason, source, false);
    }

    /// Returns `true` if `id` is still live with the exact `token` from its registration.
    pub fn is_registration_live(&self, id: &str, token: u64) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .entries_by_id
            .get(id)
            .is_some_and(|entry| entry.token == token)
    }

    /// Returns the registered control `id` for a runtime `ref_id` (e.g. `"c1"`) in O(1),
    /// checking live entries first and retained/declared `offPage` entries second.
    pub fn control_id_by_ref(&self, ref_id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .entries_by_ref
            .get(ref_id)
            .map(|e| e.id.clone())
            .or_else(|| inner.off_page_by_ref.get(ref_id).map(|o| o.id.clone()))
    }

    /// Returns the runtime `ref` (e.g. `"c1"`) currently assigned to `control_id` in O(1),
    /// checking live entries first and retained/declared `offPage` entries second.
    pub fn ref_id_by_control(&self, control_id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .entries_by_id
            .get(control_id)
            .map(|e| e.r#ref.clone())
            .or_else(|| inner.off_page_ref_by_id.get(control_id).cloned())
    }

    /// Resolves an `nsh-agent/0.3` target (`ref`, `"Section > Label"`, `label`, or explicit `id`)
    /// with an optional `row` filter to its canonical control `id`.
    ///
    /// Returns `None` if no control matches or the target is ambiguous.
    pub fn resolve_target_control_id(&self, target: &str, row: Option<&str>) -> Option<String> {
        let row_filter = non_empty_opt(row);
        let (live_entries, off_page_entries) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
            )
        };
        match resolve_live_target(&live_entries, target, row_filter.as_deref()) {
            TargetMatch::Found(e) => return Some(e.id.clone()),
            TargetMatch::Ambiguous(_) => return None,
            TargetMatch::NotFound => {}
        }
        match resolve_off_page_target(&off_page_entries, target, row_filter.as_deref()) {
            TargetMatch::Found(e) => Some(e.id.clone()),
            TargetMatch::Ambiguous(_) | TargetMatch::NotFound => None,
        }
    }

    #[cfg(all(feature = "ipc-unix", unix))]
    pub(crate) fn two_phase_confirm_enabled(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .two_phase_confirm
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
        self.emit_change_internal(id, Some(token), key, value, previous, reason, source, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_change_internal(
        &self,
        id: &str,
        expected_token: Option<u64>,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
        force_secret: bool,
    ) {
        let reg_id = self.instance_id();
        let from_observer = DELIVERING_TO_OBSERVERS.with(|c| c.get() > 0);
        let has_batch = !from_observer
            && ACTIVE_BATCH_CHANGES.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|(col_reg_id, _)| *col_reg_id == reg_id)
            });

        let (entry, subs) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = inner.entries_by_id.get(id) else {
                return;
            };
            if let Some(tok) = expected_token
                && entry.token != tok
            {
                return;
            }
            inner.change_seq += 1;
            let seq = inner.change_seq;
            if let Some(slot) = inner.last_change_by_id.get_mut(id) {
                *slot = seq;
            } else {
                inner.last_change_by_id.insert(id.to_string(), seq);
            }
            if inner.subscriptions.is_empty() && !has_batch {
                return;
            }
            let Some(entry) = inner.entries_by_id.get(id).cloned() else {
                return;
            };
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

        if has_batch {
            ACTIVE_BATCH_CHANGES.with(|slot| {
                if let Some((col_reg_id, list)) = slot.borrow_mut().as_mut()
                    && *col_reg_id == reg_id
                {
                    list.push(change.clone());
                }
            });
        }

        if subs.is_empty() {
            return;
        }

        struct ObserverDepthGuard;
        impl Drop for ObserverDepthGuard {
            fn drop(&mut self) {
                DELIVERING_TO_OBSERVERS.with(|c| c.set(c.get().saturating_sub(1)));
            }
        }
        DELIVERING_TO_OBSERVERS.with(|c| c.set(c.get() + 1));
        let _obs_guard = ObserverDepthGuard;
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

    /// Configures a non-blocking host notification hook invoked whenever an action
    /// requires out-of-band human approval (`AgentErrorCode::PendingApproval`).
    pub fn set_host_approval_hook<F>(&self, hook: F)
    where
        F: Fn(&str, &AgentActionRequest) + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.host_approval_hook = Some(Arc::new(hook));
    }

    /// Clears any previously installed host approval hook.
    pub fn clear_host_approval_hook(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.host_approval_hook = None;
    }

    /// Registers a strictly read-only probe hook invoked when [`Self::query`] is called
    /// with `closed: Some(true)` so host apps can lazily call `declare_off_page(...)` for
    /// cold-start closed panels/tabs without mutating any live UI state.
    pub fn set_closed_probe_hook<F>(&self, hook: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        // Drop any replaced hook AFTER releasing `self.inner` so a hook owning
        // `RegistrationGuard`s cannot deadlock on `remove_declared_off_page`.
        let old = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.closed_probe_hook.replace(Arc::new(hook))
        };
        drop(old);
    }

    /// Clears any previously installed closed-probe hook.
    pub fn clear_closed_probe_hook(&self) {
        let old = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.closed_probe_hook.take()
        };
        drop(old);
    }

    /// Approves a pending out-of-band host approval request in-process so the next
    /// matching retry with `approvalId` executes once and consumes the approval.
    pub fn approve_request(&self, approval_id: &str) -> bool {
        let now_secs = now_unix_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.prune_expired_approvals(now_secs);
        let Some(rec) = inner.host_approvals.get_mut(approval_id) else {
            return false;
        };
        if rec.info.status != ApprovalStatus::Pending {
            return false;
        }
        rec.info.status = ApprovalStatus::Approved;
        true
    }

    /// Denies a pending out-of-band host approval request in-process so a retry with
    /// `approvalId` fails closed with `confirmation-denied`.
    pub fn deny_request(&self, approval_id: &str) -> bool {
        let now_secs = now_unix_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.prune_expired_approvals(now_secs);
        let Some(rec) = inner.host_approvals.get_mut(approval_id) else {
            return false;
        };
        if rec.info.status != ApprovalStatus::Pending {
            return false;
        }
        rec.info.status = ApprovalStatus::Denied;
        true
    }

    /// Lists all non-expired pending out-of-band host approval requests.
    pub fn pending_approvals(&self) -> Vec<PendingApprovalInfo> {
        let now_secs = now_unix_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.prune_expired_approvals(now_secs);
        inner
            .host_approvals
            .values()
            .filter(|rec| rec.info.status == ApprovalStatus::Pending)
            .map(|rec| rec.info.clone())
            .collect()
    }

    /// Mints a single-use HMAC-SHA256 `confirmToken` (`ct2`) bound to this registry's
    /// CSPRNG HMAC key and `req`.
    ///
    /// # Panics
    ///
    /// Panics if the OS CSPRNG is unavailable. Prefer [`Self::try_mint_confirm_token`]
    /// for fallible handling.
    pub fn mint_confirm_token(&self, req: &AgentActionRequest, ttl: Duration) -> String {
        match self.try_mint_confirm_token(req, ttl) {
            Ok(token) => token,
            Err(err) => panic!("OS CSPRNG unavailable for confirmToken minting: {err}"),
        }
    }

    /// Fallibly mints a single-use HMAC-SHA256 `confirmToken` (`ct2`) bound to this registry's
    /// CSPRNG HMAC key and `req`.
    pub fn try_mint_confirm_token(
        &self,
        req: &AgentActionRequest,
        ttl: Duration,
    ) -> Result<String, &'static str> {
        let key = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.ensure_confirm_hmac_key()?
        };
        try_mint_confirm_token_with_key(req, ttl, &key)
    }

    fn verify_and_consume_confirm_token(
        &self,
        token: &str,
        req: &AgentActionRequest,
    ) -> Result<(), ConfirmTokenError> {
        let now_secs = now_unix_secs();
        let key = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .ensure_confirm_hmac_key()
                .map_err(|_| ConfirmTokenError::Mismatch)?
        };
        let verified = verify_confirm_token_claims_with_key(token, req, &key)?;
        if verified.expiry_secs < now_secs {
            return Err(ConfirmTokenError::Expired);
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.prune_expired_nonces(now_secs);
        if inner.used_confirm_nonces.contains_key(&verified.nonce) {
            return Err(ConfirmTokenError::Replayed);
        }
        inner
            .used_confirm_nonces
            .insert(verified.nonce, verified.expiry_secs);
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
    pub fn query(&self, options: &AgentQueryOptions) -> AgentQueryResult {
        if options.closed == Some(true) {
            let hook = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.closed_probe_hook.clone()
            };
            if let Some(probe) = hook {
                probe();
            }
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
                cancel: None,
                continue_on_error: false,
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
        let initial_refs: HashSet<String> = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.live_order.iter().cloned().collect()
        };

        struct BatchChangesGuard {
            prev: Option<(u64, Vec<ObservedChange>)>,
            prev_obs_depth: usize,
            finished: bool,
        }
        impl BatchChangesGuard {
            fn enter(reg_id: u64) -> Self {
                let prev_obs_depth = DELIVERING_TO_OBSERVERS.with(|c| c.replace(0));
                let prev = ACTIVE_BATCH_CHANGES
                    .with(|slot| slot.borrow_mut().replace((reg_id, Vec::new())));
                Self {
                    prev,
                    prev_obs_depth,
                    finished: false,
                }
            }
            fn finish(mut self) -> Vec<ObservedChange> {
                self.finished = true;
                let taken = ACTIVE_BATCH_CHANGES
                    .with(|slot| std::mem::replace(&mut *slot.borrow_mut(), self.prev.take()));
                DELIVERING_TO_OBSERVERS.with(|c| c.set(self.prev_obs_depth));
                taken.map(|(_, ch)| ch).unwrap_or_default()
            }
        }
        impl Drop for BatchChangesGuard {
            fn drop(&mut self) {
                if self.finished {
                    return;
                }
                let prev = self.prev.take();
                ACTIVE_BATCH_CHANGES.with(|slot| {
                    *slot.borrow_mut() = prev;
                });
                DELIVERING_TO_OBSERVERS.with(|c| c.set(self.prev_obs_depth));
            }
        }

        type VisibleRawMap = HashMap<String, (Arc<LiveEntry>, BTreeMap<String, Value>, bool)>;
        let snapshot_visible_raw = || -> VisibleRawMap {
            let entries = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.snapshot_live_entries()
            };
            let mut out = HashMap::with_capacity(entries.len());
            for e in entries {
                if is_hidden(&e) {
                    continue;
                }
                let raw = read_raw_state(&e);
                let sec = is_secret(&e, &raw);
                out.insert(e.r#ref.clone(), (e, raw, sec));
            }
            out
        };

        let collector = BatchChangesGuard::enter(self.instance_id());
        let mut results = Vec::with_capacity(steps.len());
        let mut stopped_at = None;

        for (idx, step) in steps.iter().enumerate() {
            if is_cancelled(&options) {
                results.push(
                    AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Canceled)
                        .with_detail("Canceled"),
                );
                stopped_at = Some(idx);
                break;
            }
            // Read-only `expect` assertions never mutate state; skip full-registry
            // before/after diff snapshots so periodic `nsh_wait` checks stay O(1).
            if step.action == "expect" {
                let result = self.execute_step(step, &options);
                let failed = !result.ok;
                results.push(result);
                if failed && !options.continue_on_error {
                    stopped_at = Some(idx);
                    break;
                }
                continue;
            }
            let before_visible = snapshot_visible_raw();
            let step_change_start = ACTIVE_BATCH_CHANGES.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .map(|(_, list)| list.len())
                    .unwrap_or(0)
            });
            let result = self.execute_step(step, &options);
            let failed = !result.ok;
            results.push(result);

            // Synthesize redacted deltas for any visible sibling control whose state changed
            // silently during this step without emitting an explicit observe event.
            let after_visible = snapshot_visible_raw();
            let normalize = |k: &str, v: Option<&Value>| -> Value {
                match k {
                    "pending" | "disabled" => Value::Bool(v == Some(&Value::Bool(true))),
                    "error" => match v.and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        Some(msg) => Value::String(msg.to_string()),
                        None => Value::Null,
                    },
                    _ => v.cloned().unwrap_or(Value::Null),
                }
            };
            let reg_id = self.instance_id();
            ACTIVE_BATCH_CHANGES.with(|slot| {
                let mut guard = slot.borrow_mut();
                let Some((col_reg_id, list)) = guard.as_mut() else {
                    return;
                };
                if *col_reg_id != reg_id {
                    return;
                }
                for (ref_id, (entry, after_raw, after_sec)) in &after_visible {
                    let Some((_, before_raw, before_sec)) = before_visible.get(ref_id) else {
                        continue;
                    };
                    let secret_event = *before_sec || *after_sec;
                    let mut keys: Vec<&String> =
                        before_raw.keys().chain(after_raw.keys()).collect();
                    keys.sort();
                    keys.dedup();
                    for key in keys {
                        if is_reserved_component_field(key) {
                            continue;
                        }
                        // Never compare raw secret values in silent diff synthesis so a
                        // guessed write cannot use `ActResult.changes` as an equality oracle.
                        if secret_event && is_redacted_field(key) {
                            continue;
                        }
                        if list[step_change_start..]
                            .iter()
                            .any(|ev| ev.r#ref == *ref_id && ev.key == *key)
                        {
                            continue;
                        }
                        let prev = normalize(key, before_raw.get(key));
                        let next = normalize(key, after_raw.get(key));
                        if prev == next {
                            continue;
                        }
                        list.push(ObservedChange {
                            r#ref: entry.r#ref.clone(),
                            component: entry.component.clone(),
                            id: entry.id.clone(),
                            label: read_label(entry),
                            section: non_empty_opt(entry.scope.section.as_deref()),
                            key: key.clone(),
                            value: redact_value(next, secret_event),
                            previous: redact_value(prev, secret_event),
                            reason: "agent-action".to_string(),
                            source: ChangeSource::Agent,
                        });
                    }
                }
            });

            if failed && !options.continue_on_error {
                stopped_at = Some(idx);
                break;
            }
        }

        let changes = collector.finish();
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
        ActResult {
            ok,
            stopped_at,
            appeared,
            changes,
            changes_truncated: None,
            results,
        }
    }

    fn run_settle(&self, options: &ActOptions<'_>) {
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

        let mut live_entry =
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
            };

        let off_page_entry = if live_entry.is_none() {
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
        } else if let Some(off) = off_page_entry.as_ref() {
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
        } else {
            return AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::NotFound);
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

        // Stage 5: Authorization, single-use confirmToken, & host out-of-band approval
        // (BEFORE expanding revealers!).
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
                if is_cancelled(options) {
                    return AgentStepResult::failure(
                        &off.r#ref,
                        &step.action,
                        AgentErrorCode::Canceled,
                    )
                    .with_detail("Canceled");
                }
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

        let Some(entry) = live_entry else {
            return AgentStepResult::failure(&target_ref, &step.action, AgentErrorCode::NotFound);
        };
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

        // Revalidate live target identity & confirm requirement after offPage reveal so
        // an approved request cannot drift to a different action, args, label, or confirm prompt.
        let live_confirm = effective_confirm(&entry);
        if approval_bound {
            let live_label = read_label(&entry);
            let live_section = non_empty_opt(entry.scope.section.as_deref());
            let live_row = non_empty_opt(entry.scope.row.as_deref());
            if entry.r#ref != auth_req.r#ref
                || entry.component != auth_req.component
                || live_label != auth_req.label
                || live_section != auth_req.section
                || live_row != target_row
                || resolved.action != auth_req.action
                || serde_json::to_vec(&final_args).ok() != serde_json::to_vec(&auth_req.args).ok()
                || live_confirm != auth_req.confirm
            {
                return AgentStepResult::failure(
                    &entry.r#ref,
                    &step.action,
                    AgentErrorCode::ConfirmationDenied,
                )
                .with_detail(
                    "Live control state changed after approval; fresh confirmation required",
                );
            }
        } else if live_confirm.is_some() && live_confirm != auth_req.confirm {
            return AgentStepResult::failure(
                &entry.r#ref,
                &step.action,
                AgentErrorCode::ConfirmationDenied,
            )
            .with_detail("Control gained or changed confirmation requirement after reveal");
        }

        // Stage 7: Capture pre-action state and invoke under source = "agent".
        let before_state = read_raw_state(&entry);
        let before_version = entry.version.as_ref().map(|f| f());
        let (before_commit, before_change) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.last_commit_by_id.get(&entry.id).copied().unwrap_or(0),
                inner.last_change_by_id.get(&entry.id).copied().unwrap_or(0),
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

        let ctx = ActionContext {
            registry: self.clone(),
            r#ref: entry.r#ref.clone(),
            id: entry.id.clone(),
        };
        let outcome = with_source(ChangeSource::Agent, || handler.invoke(&ctx, &final_args));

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
            self.run_settle(options);

            let (still_mounted, after_commit, after_change) = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let mounted = inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token);
                let commit = inner.last_commit_by_id.get(&entry.id).copied().unwrap_or(0);
                let change = inner.last_change_by_id.get(&entry.id).copied().unwrap_or(0);
                (mounted, commit, change)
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

            if ok && !is_pending && still_mounted {
                self.emit_auto_observe_diff(
                    &entry,
                    &before_state,
                    before_change,
                    mutation.key.as_deref(),
                );
            }
        }

        let step_state = if ok {
            let mounted = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token)
            };
            if mounted {
                let comp = serialize_entry(&entry);
                if comp.state.is_empty() {
                    None
                } else {
                    Some(comp.state)
                }
            } else {
                None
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
        let token_err_detail = |token_err: ConfirmTokenError| -> &'static str {
            match token_err {
                ConfirmTokenError::Expired => "Confirmation token expired",
                ConfirmTokenError::Malformed => "Malformed confirmation token",
                ConfirmTokenError::Mismatch => {
                    "Confirmation token does not match requested action or arguments"
                }
                ConfirmTokenError::Replayed => "Confirmation token has already been used",
            }
        };

        if let Some(decider) = options.allow_decision {
            match decider(auth_req) {
                AllowDecision::Allow => Ok(false),
                AllowDecision::Deny => {
                    let err = if auth_req.confirm.is_some() {
                        AgentErrorCode::ConfirmationDenied
                    } else {
                        AgentErrorCode::Denied
                    };
                    Err(AgentStepResult::failure(target_ref, &step.action, err))
                }
                AllowDecision::RequireConfirmation => {
                    if let Some(token) = step.confirm_token.as_deref() {
                        self.verify_and_consume_confirm_token(token, auth_req)
                            .map(|()| true)
                            .map_err(|e| {
                                AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::ConfirmationDenied,
                                )
                                .with_detail(token_err_detail(e))
                            })
                    } else {
                        let token = match self.try_mint_confirm_token(auth_req, confirm_ttl) {
                            Ok(t) => t,
                            Err(msg) => {
                                return Err(AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::ConfirmationDenied,
                                )
                                .with_detail(msg));
                            }
                        };
                        if let Some(hook) = confirm_hook {
                            hook(auth_req, &token);
                        }
                        let prompt = auth_req
                            .confirm
                            .clone()
                            .unwrap_or_else(|| "Confirmation required".to_string());
                        Err(AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationRequired,
                        )
                        .with_confirm_token(token)
                        .with_detail(prompt))
                    }
                }
                AllowDecision::RequireHostApproval => {
                    let now_secs = now_unix_secs();
                    let prompt = auth_req
                        .confirm
                        .clone()
                        .unwrap_or_else(|| "Host approval required".to_string());
                    let req_args_bytes = serde_json::to_vec(&auth_req.args).unwrap_or_default();
                    let row_owned = target_row.map(str::to_string);

                    if let Some(approval_id) = step.approval_id.as_deref() {
                        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        inner.prune_expired_approvals(now_secs);
                        let Some(rec) = inner.host_approvals.get(approval_id) else {
                            return Err(AgentStepResult::failure(
                                target_ref,
                                &step.action,
                                AgentErrorCode::ConfirmationDenied,
                            )
                            .with_detail("Approval request not found, expired, or already used"));
                        };
                        if rec.info.request.r#ref != auth_req.r#ref
                            || rec.info.request.component != auth_req.component
                            || rec.info.request.label != auth_req.label
                            || rec.info.request.section != auth_req.section
                            || rec.info.row != row_owned
                            || rec.info.request.action != auth_req.action
                            || rec.canonical_args != req_args_bytes
                            || rec.info.request.confirm != auth_req.confirm
                        {
                            return Err(AgentStepResult::failure(
                                target_ref,
                                &step.action,
                                AgentErrorCode::ConfirmationDenied,
                            )
                            .with_detail(
                                "Approval request does not match reviewed target, action, or arguments",
                            ));
                        }
                        match rec.info.status {
                            ApprovalStatus::Pending => {
                                return Err(AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::PendingApproval,
                                )
                                .with_approval_id(approval_id)
                                .with_detail(prompt));
                            }
                            ApprovalStatus::Denied => {
                                inner.host_approvals.remove(approval_id);
                                return Err(AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::ConfirmationDenied,
                                )
                                .with_detail("Host denied approval"));
                            }
                            ApprovalStatus::Approved => {
                                inner.host_approvals.remove(approval_id);
                                return Ok(true);
                            }
                        }
                    }

                    if req_args_bytes.len() > MAX_APPROVAL_ARGS_BYTES {
                        return Err(AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationDenied,
                        )
                        .with_detail("Host approval request arguments exceed size limit"));
                    }

                    let (approval_id, is_new) = {
                        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        inner.prune_expired_approvals(now_secs);
                        if let Some((existing_id, _)) =
                            inner.host_approvals.iter().find(|(_, r)| {
                                r.info.status == ApprovalStatus::Pending
                                    && r.info.request.r#ref == auth_req.r#ref
                                    && r.info.request.component == auth_req.component
                                    && r.info.request.label == auth_req.label
                                    && r.info.request.section == auth_req.section
                                    && r.info.row == row_owned
                                    && r.info.request.action == auth_req.action
                                    && r.canonical_args == req_args_bytes
                                    && r.info.request.confirm == auth_req.confirm
                            })
                        {
                            (existing_id.clone(), false)
                        } else {
                            let active_count = inner
                                .host_approvals
                                .values()
                                .filter(|r| r.info.status != ApprovalStatus::Denied)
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
                                inner
                                    .host_approvals
                                    .retain(|_, r| r.info.status != ApprovalStatus::Denied);
                            }
                            let id = match try_generate_approval_id() {
                                Ok(id) => id,
                                Err(msg) => {
                                    return Err(AgentStepResult::failure(
                                        target_ref,
                                        &step.action,
                                        AgentErrorCode::ConfirmationDenied,
                                    )
                                    .with_detail(msg));
                                }
                            };
                            let ttl_secs = confirm_ttl.as_secs().max(1);
                            let record = PendingApprovalRecord {
                                info: PendingApprovalInfo {
                                    id: id.clone(),
                                    request: auth_req.clone(),
                                    row: row_owned,
                                    expires_at_secs: now_secs.saturating_add(ttl_secs),
                                    status: ApprovalStatus::Pending,
                                },
                                canonical_args: req_args_bytes,
                            };
                            inner.host_approvals.insert(id.clone(), record);
                            (id, true)
                        }
                    };
                    if is_new && let Some(hook) = host_approval_hook {
                        hook(&approval_id, auth_req);
                    }
                    Err(AgentStepResult::failure(
                        target_ref,
                        &step.action,
                        AgentErrorCode::PendingApproval,
                    )
                    .with_approval_id(approval_id)
                    .with_detail(prompt))
                }
            }
        } else if auth_req.confirm.is_some() {
            if let Some(token) = step.confirm_token.as_deref() {
                self.verify_and_consume_confirm_token(token, auth_req)
                    .map(|()| true)
                    .map_err(|e| {
                        AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationDenied,
                        )
                        .with_detail(token_err_detail(e))
                    })
            } else if let Some(allow) = options.allow {
                if allow(auth_req) {
                    Ok(false)
                } else {
                    Err(AgentStepResult::failure(
                        target_ref,
                        &step.action,
                        AgentErrorCode::ConfirmationDenied,
                    ))
                }
            } else if two_phase_enabled {
                let token = match self.try_mint_confirm_token(auth_req, confirm_ttl) {
                    Ok(t) => t,
                    Err(msg) => {
                        return Err(AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationDenied,
                        )
                        .with_detail(msg));
                    }
                };
                if let Some(hook) = confirm_hook {
                    hook(auth_req, &token);
                }
                let prompt = auth_req
                    .confirm
                    .clone()
                    .unwrap_or_else(|| "Confirmation required".to_string());
                Err(AgentStepResult::failure(
                    target_ref,
                    &step.action,
                    AgentErrorCode::ConfirmationRequired,
                )
                .with_confirm_token(token)
                .with_detail(prompt))
            } else {
                Err(AgentStepResult::failure(
                    target_ref,
                    &step.action,
                    AgentErrorCode::ConfirmationDenied,
                ))
            }
        } else {
            authorize_action(auth_req, options.allow)
                .map(|()| false)
                .map_err(|err| AgentStepResult::failure(target_ref, &step.action, err))
        }
    }

    fn expand_reveal_chain(&self, chain: &[ResolvedRevealLink], options: &ActOptions<'_>) -> bool {
        for link in chain {
            if is_cancelled(options) {
                return false;
            }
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

            let revealer_items = read_items(&revealer);
            if validate_closed_item(
                revealer.closed,
                revealer_items.as_deref(),
                &resolved.action,
                &resolved.args,
            )
            .is_some()
            {
                return false;
            }
            if revealer.closed
                && (resolved.action == "setValue" || resolved.action == "select")
                && let Some(canonical) =
                    resolve_closed_item_value(revealer_items.as_deref(), resolved.args.first())
                && !resolved.args.is_empty()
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
                // Independently authorize every automatic revealer mutation so child
                // credentials never bypass a confirm-gated or policy-restricted revealer.
                let rev_confirm = effective_confirm(&revealer);
                let rev_req = AgentActionRequest {
                    r#ref: revealer.r#ref.clone(),
                    component: revealer.component.clone(),
                    label: read_label(&revealer),
                    section: non_empty_opt(revealer.scope.section.as_deref()),
                    action: resolved.action.clone(),
                    args: resolved.args.clone(),
                    confirm: rev_confirm,
                };
                if let Some(decider) = options.allow_decision {
                    if decider(&rev_req) != AllowDecision::Allow {
                        return false;
                    }
                } else if authorize_action(&rev_req, options.allow).is_err() {
                    return false;
                }

                let Some(handler) = revealer
                    .actions
                    .iter()
                    .find(|(name, _)| name == &resolved.action)
                    .map(|(_, h)| h.clone())
                else {
                    return false;
                };

                let before_change = {
                    let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner
                        .last_change_by_id
                        .get(&revealer.id)
                        .copied()
                        .unwrap_or(0)
                };
                let ctx = ActionContext {
                    registry: self.clone(),
                    r#ref: revealer.r#ref.clone(),
                    id: revealer.id.clone(),
                };
                let outcome =
                    with_source(ChangeSource::Agent, || handler.invoke(&ctx, &resolved.args));
                if !matches!(outcome, ActionOutcome::Ok) {
                    return false;
                }
                self.run_settle(options);
                self.emit_auto_observe_diff(&revealer, &current_state, before_change, state_key);
            }
        }
        true
    }

    fn emit_auto_observe_diff(
        &self,
        entry: &LiveEntry,
        before_state: &BTreeMap<String, Value>,
        before_change: u64,
        mutated_key: Option<&str>,
    ) {
        if !entry.auto_observe || is_hidden(entry) {
            return;
        }
        let after_change = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.last_change_by_id.get(&entry.id).copied().unwrap_or(0)
        };
        if after_change != before_change {
            return;
        }
        let after_state = read_raw_state(entry);
        let secret_event = is_secret(entry, before_state) || is_secret(entry, &after_state);
        let mut keys: Vec<String> = before_state
            .keys()
            .chain(after_state.keys())
            .cloned()
            .collect();
        if let Some(mk) = mutated_key {
            keys.push(mk.to_string());
        }
        keys.sort();
        keys.dedup();
        let normalize = |k: &str, v: Option<&Value>| -> Value {
            match k {
                "pending" | "disabled" => Value::Bool(v == Some(&Value::Bool(true))),
                "error" => match v.and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    Some(msg) => Value::String(msg.to_string()),
                    None => Value::Null,
                },
                _ => v.cloned().unwrap_or(Value::Null),
            }
        };
        for key in keys {
            // For `secret` controls, never compare raw before/after values on redacted
            // fields (which would leak an equality oracle). Emit a uniform redacted event
            // unconditionally for the targeted redacted key and skip other redacted keys.
            if secret_event && is_redacted_field(&key) {
                if mutated_key == Some(key.as_str()) {
                    self.emit_change_internal(
                        &entry.id,
                        Some(entry.token),
                        key,
                        Value::String(REDACTED.to_string()),
                        Value::String(REDACTED.to_string()),
                        "agent-action",
                        ChangeSource::Agent,
                        true,
                    );
                }
                continue;
            }
            let prev = normalize(&key, before_state.get(&key));
            let next = normalize(&key, after_state.get(&key));
            if prev != next {
                self.emit_change_internal(
                    &entry.id,
                    Some(entry.token),
                    key,
                    next,
                    prev,
                    "agent-action",
                    ChangeSource::Agent,
                    secret_event,
                );
            }
        }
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

fn read_test_id(entry: &LiveEntry) -> Option<String> {
    entry
        .test_id
        .as_ref()
        .and_then(|f| f())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_raw_state(entry: &LiveEntry) -> BTreeMap<String, Value> {
    let mut map = (entry.state)();
    if let Some(pf) = &entry.pending {
        map.insert("pending".to_string(), Value::Bool(pf()));
    }
    if let Some(ef) = &entry.error {
        let val = ef()
            .filter(|s| !s.is_empty())
            .map(Value::String)
            .unwrap_or(Value::Null);
        map.insert("error".to_string(), val);
    }
    map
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
        if k == "pending" {
            if v == Value::Bool(true) {
                state_out.insert(k, Value::Bool(true));
            }
            continue;
        }
        if k == "error" {
            if let Some(msg) = v.as_str().filter(|s| !s.is_empty()) {
                let err_val = if secret {
                    Value::String(REDACTED.to_string())
                } else {
                    Value::String(msg.to_string())
                };
                state_out.insert(k, err_val);
            }
            continue;
        }
        if k == "disabled" {
            continue;
        }
        let val = if is_redacted_field(&k) {
            redact_value(v, secret)
        } else {
            v
        };
        state_out.insert(k, val);
    }

    if disabled {
        state_out.insert("disabled".to_string(), Value::Bool(true));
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

    AgentComponent {
        r#ref: entry.r#ref.clone(),
        component: entry.component.clone(),
        label,
        test_id: read_test_id(entry),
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
            if let Some(found) = matches.into_iter().next() {
                return TargetMatch::Found(found);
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
    if let Some(found) = label_matches.into_iter().next() {
        return TargetMatch::Found(found);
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
    let check = infer_state_mutation_inner(resolved_action, final_args, before_state, entry);
    // Never compare caller arguments against a `secret` control's raw value (`is_idempotent`
    // or `did-not-take` would act as a brute-force value-guessing oracle).
    if is_secret(entry, before_state) && check.key.as_deref().is_some_and(is_redacted_field) {
        return MutationCheck {
            verifiable: false,
            key: check.key,
            is_idempotent: false,
            expect_cleared: false,
        };
    }
    check
}

fn infer_state_mutation_inner(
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
        return MutationCheck {
            verifiable: true,
            key: Some("value".to_string()),
            is_idempotent: before_state.get("value").is_none_or(Value::is_null),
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

static MONOTONIC_WALL_SECS: AtomicU64 = AtomicU64::new(0);

fn now_unix_secs() -> u64 {
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    MONOTONIC_WALL_SECS
        .fetch_max(wall, Ordering::Relaxed)
        .max(wall)
}
