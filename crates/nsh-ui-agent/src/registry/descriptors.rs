#![forbid(unsafe_code)]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use super::{ACTIVE_SOURCE, AgentRegistry};
use crate::guard::AgentActionRequest;
use crate::types::{AgentItem, AgentRevealBinding, AgentScopeMeta, ChangeSource, ObservedChange};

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
pub(super) struct PendingApprovalRecord {
    pub(super) info: PendingApprovalInfo,
    pub(super) canonical_args: Vec<u8>,
}

/// Execution context passed to [`ComponentDescriptor::action_with_context`] handlers.
///
/// Gives action closures direct access to the control's assigned runtime `ref` and
/// instance `id` plus [`Self::emit_change`] / [`Self::emit_commit`] helpers without
/// manually pinning `.id(...)` or cloning [`AgentRegistry`].
#[derive(Clone, Debug)]
pub struct ActionContext {
    pub(super) registry: AgentRegistry,
    pub(super) r#ref: String,
    pub(super) id: String,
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
    pub(super) context_actions: Vec<(String, ContextActionHandler)>,
    pub(super) action_order: Vec<String>,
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

pub(super) fn default_actions_for_component(component: &str) -> Vec<String> {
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
