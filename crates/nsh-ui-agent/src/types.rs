use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// Validation error returned when constructing a validated domain identifier
/// ([`RefId`], [`ActionName`], or [`SubscriptionId`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainIdError {
    /// Input was empty.
    Empty { kind: &'static str },
    /// Input contained disallowed whitespace or control characters.
    InvalidFormat {
        kind: &'static str,
        detail: &'static str,
    },
}

impl fmt::Display for DomainIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty { kind } => write!(f, "{kind} must not be empty"),
            Self::InvalidFormat { kind, detail } => write!(f, "invalid {kind}: {detail}"),
        }
    }
}

impl std::error::Error for DomainIdError {}

/// Validated `nsh-agent/0.3` component reference identifier (e.g. `"c1"`).
///
/// Guarantees a non-empty string with no leading/trailing whitespace and no
/// control characters. Serializes transparently as a JSON string and validates
/// on deserialization.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct RefId(String);

impl RefId {
    /// Validates and constructs a [`RefId`].
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, DomainIdError> {
        let s = raw.as_ref();
        if s.is_empty() {
            return Err(DomainIdError::Empty { kind: "RefId" });
        }
        if s.trim() != s {
            return Err(DomainIdError::InvalidFormat {
                kind: "RefId",
                detail: "must not have leading or trailing whitespace",
            });
        }
        if s.chars().any(char::is_control) {
            return Err(DomainIdError::InvalidFormat {
                kind: "RefId",
                detail: "must not contain control characters",
            });
        }
        Ok(Self(s.to_string()))
    }

    /// Constructs the canonical runtime component ref `"c{seq}"` (e.g. `"c1"`).
    pub fn from_seq(seq: u64) -> Self {
        let id = Self(format!("c{seq}"));
        debug_assert!(id.is_runtime_ref());
        id
    }

    /// Returns `true` if this ref matches the canonical runtime `"c<digits>"` format.
    pub fn is_runtime_ref(&self) -> bool {
        self.0
            .strip_prefix('c')
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
    }

    /// Borrows the underlying identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the newtype and returns the owned `String`.
    pub fn into_inner(self) -> String {
        self.0
    }
}

/// Validated `nsh-agent/0.3` semantic action name (e.g. `"press"`, `"setValue"`).
///
/// Guarantees a non-empty string with no whitespace or control characters.
/// Serializes transparently as a JSON string and validates on deserialization.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ActionName(String);

impl ActionName {
    /// Validates and constructs an [`ActionName`].
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, DomainIdError> {
        let s = raw.as_ref();
        if s.is_empty() {
            return Err(DomainIdError::Empty { kind: "ActionName" });
        }
        if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(DomainIdError::InvalidFormat {
                kind: "ActionName",
                detail: "must not contain whitespace or control characters",
            });
        }
        Ok(Self(s.to_string()))
    }

    /// Borrows the underlying action name string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the newtype and returns the owned `String`.
    pub fn into_inner(self) -> String {
        self.0
    }
}

/// Validated `nsh-agent/0.3` IPC `observe` subscription identifier (e.g. `"sub-1"`).
///
/// Guarantees a non-empty string with no whitespace or control characters.
/// Serializes transparently as a JSON string and validates on deserialization.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct SubscriptionId(String);

impl SubscriptionId {
    /// Validates and constructs a [`SubscriptionId`].
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, DomainIdError> {
        let s = raw.as_ref();
        if s.is_empty() {
            return Err(DomainIdError::Empty {
                kind: "SubscriptionId",
            });
        }
        if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(DomainIdError::InvalidFormat {
                kind: "SubscriptionId",
                detail: "must not contain whitespace or control characters",
            });
        }
        Ok(Self(s.to_string()))
    }

    /// Constructs the canonical IPC subscription id `"sub-{seq}"` (e.g. `"sub-1"`).
    pub fn from_seq(seq: u64) -> Self {
        let id = Self(format!("sub-{seq}"));
        debug_assert!(id.0.starts_with("sub-"));
        id
    }

    /// Borrows the underlying subscription identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the newtype and returns the owned `String`.
    pub fn into_inner(self) -> String {
        self.0
    }
}

macro_rules! impl_domain_id_traits {
    ($ty:ident) => {
        impl AsRef<str> for $ty {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl Borrow<str> for $ty {
            fn borrow(&self) -> &str {
                self.as_str()
            }
        }

        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl FromStr for $ty {
            type Err = DomainIdError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::parse(s)
            }
        }

        impl TryFrom<&str> for $ty {
            type Error = DomainIdError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::parse(value)
            }
        }

        impl TryFrom<String> for $ty {
            type Error = DomainIdError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::parse(&value)
            }
        }

        impl From<$ty> for String {
            fn from(value: $ty) -> Self {
                value.into_inner()
            }
        }

        impl PartialEq<str> for $ty {
            fn eq(&self, other: &str) -> bool {
                self.as_str() == other
            }
        }

        impl PartialEq<&str> for $ty {
            fn eq(&self, other: &&str) -> bool {
                self.as_str() == *other
            }
        }

        impl PartialEq<String> for $ty {
            fn eq(&self, other: &String) -> bool {
                self.as_str() == other.as_str()
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(deserializer)?;
                Self::parse(&raw).map_err(serde::de::Error::custom)
            }
        }
    };
}

impl_domain_id_traits!(RefId);
impl_domain_id_traits!(ActionName);
impl_domain_id_traits!(SubscriptionId);

/// Unified Agent Protocol identifier.
pub const PROTOCOL_VERSION: &str = "nsh-agent/0.3";

/// Specification schema version.
pub const SPEC_VERSION: &str = "0.3.0";

/// Sentinel string substituted for secret values in snapshots, queries, and observations.
pub const REDACTED: &str = "[redacted]";

/// Maximum number of items included directly in `AgentComponent::items` before truncation.
pub const MAX_SNAPSHOT_ITEMS: usize = 25;

/// Default maximum number of top-level components returned by `snapshot()` before `more` truncation.
pub const MAX_SNAPSHOT_COMPONENTS: usize = 100;

/// Structured option or row entry exposed by collection/selection controls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentItem {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
}

impl AgentItem {
    /// Creates an enabled item with `"disabled": false`.
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            disabled: Some(false),
        }
    }

    /// Creates an item with an explicit `disabled` flag.
    pub fn with_disabled(
        value: impl Into<String>,
        label: impl Into<String>,
        disabled: bool,
    ) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            disabled: Some(disabled),
        }
    }

    /// Returns `true` when this item is disabled.
    pub fn is_disabled(&self) -> bool {
        self.disabled.unwrap_or(false)
    }
}

/// Serialized representation of a single semantic UI control returned by `snapshot()` and `query()`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentComponent {
    #[serde(rename = "ref")]
    pub r#ref: String,
    pub component: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(rename = "testId", default, skip_serializing_if = "Option::is_none")]
    pub test_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    #[serde(rename = "offPage", default, skip_serializing_if = "Option::is_none")]
    pub off_page: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reveals: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<AgentItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<Vec<String>>,
    pub actions: Vec<String>,
    #[serde(flatten)]
    pub state: BTreeMap<String, Value>,
}

impl AgentComponent {
    /// Returns the component's runtime ref handle (e.g. `"c1"`).
    pub fn ref_id(&self) -> &str {
        &self.r#ref
    }

    /// Parses the component's runtime ref as a validated [`RefId`].
    pub fn try_ref_id(&self) -> Result<RefId, DomainIdError> {
        RefId::parse(&self.r#ref)
    }

    /// Returns `true` when this snapshot represents an `offPage` retained component.
    pub fn is_off_page(&self) -> bool {
        self.off_page.unwrap_or(false)
    }
}

/// Filter options for `AgentRegistry::snapshot`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSnapshotOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(
        rename = "includeOffPage",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub include_off_page: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl AgentSnapshotOptions {
    pub fn include_off_page_or_default(&self) -> bool {
        self.include_off_page.unwrap_or(true)
    }
}

/// Filter options for `AgentRegistry::query`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentQueryOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(
        rename = "includeOffPage",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub include_off_page: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
}

impl AgentQueryOptions {
    pub fn include_off_page_or_default(&self) -> bool {
        self.include_off_page.unwrap_or(true)
    }
}

/// Result returned by `AgentRegistry::query`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentQueryResult {
    pub components: Vec<AgentComponent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<AgentItem>>,
}

/// Single semantic action step passed to `AgentRegistry::act`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentStep {
    #[serde(rename = "ref")]
    pub r#ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
    pub action: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<Value>,
    #[serde(
        rename = "confirmToken",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub confirm_token: Option<String>,
    #[serde(
        rename = "approvalId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub approval_id: Option<String>,
}

impl AgentStep {
    pub fn new(target: impl Into<String>, action: impl Into<String>) -> Self {
        Self {
            r#ref: target.into(),
            row: None,
            action: action.into(),
            args: Vec::new(),
            confirm_token: None,
            approval_id: None,
        }
    }

    /// Constructs an [`AgentStep`] from validated [`RefId`] and [`ActionName`] newtypes.
    pub fn from_typed(ref_id: RefId, action: ActionName) -> Self {
        Self::new(ref_id, action)
    }

    /// Validates this step's `ref` target as a [`RefId`].
    pub fn try_ref_id(&self) -> Result<RefId, DomainIdError> {
        RefId::parse(&self.r#ref)
    }

    /// Validates this step's `action` name as an [`ActionName`].
    pub fn try_action_name(&self) -> Result<ActionName, DomainIdError> {
        ActionName::parse(&self.action)
    }

    pub fn with_row(mut self, row: impl Into<String>) -> Self {
        self.row = Some(row.into());
        self
    }

    pub fn with_args(mut self, args: impl Into<Vec<Value>>) -> Self {
        self.args = args.into();
        self
    }

    pub fn with_arg(mut self, arg: impl Into<Value>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn with_confirm_token(mut self, token: impl Into<String>) -> Self {
        self.confirm_token = Some(token.into());
        self
    }

    pub fn with_approval_id(mut self, approval_id: impl Into<String>) -> Self {
        self.approval_id = Some(approval_id.into());
        self
    }
}

/// Canonical error codes defined by `nsh-agent/0.3`, plus custom action errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentErrorCode {
    NotFound,
    Ambiguous,
    Disabled,
    UnsupportedAction,
    InvalidOption(String),
    ConfirmationDenied,
    ConfirmationRequired,
    PendingApproval,
    ExpectationFailed,
    Denied,
    Canceled,
    DidNotTake,
    Other(String),
}

impl AgentErrorCode {
    pub fn to_wire_string(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for AgentErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("not-found"),
            Self::Ambiguous => f.write_str("ambiguous"),
            Self::Disabled => f.write_str("disabled"),
            Self::UnsupportedAction => f.write_str("unsupported-action"),
            Self::InvalidOption(value) => write!(f, "invalid-option:{value}"),
            Self::ConfirmationDenied => f.write_str("confirmation-denied"),
            Self::ConfirmationRequired => f.write_str("confirmation-required"),
            Self::PendingApproval => f.write_str("pending-approval"),
            Self::ExpectationFailed => f.write_str("expectation-failed"),
            Self::Denied => f.write_str("denied"),
            Self::Canceled => f.write_str("canceled"),
            Self::DidNotTake => f.write_str("did-not-take"),
            Self::Other(msg) => f.write_str(msg),
        }
    }
}

impl FromStr for AgentErrorCode {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let code = match s {
            "not-found" => Self::NotFound,
            "ambiguous" => Self::Ambiguous,
            "disabled" => Self::Disabled,
            "unsupported-action" => Self::UnsupportedAction,
            "confirmation-denied" => Self::ConfirmationDenied,
            "confirmation-required" => Self::ConfirmationRequired,
            "pending-approval" => Self::PendingApproval,
            "expectation-failed" => Self::ExpectationFailed,
            "denied" => Self::Denied,
            "canceled" => Self::Canceled,
            "did-not-take" => Self::DidNotTake,
            other => {
                if let Some(val) = other.strip_prefix("invalid-option:") {
                    Self::InvalidOption(val.to_string())
                } else {
                    Self::Other(other.to_string())
                }
            }
        };
        Ok(code)
    }
}

impl Serialize for AgentErrorCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for AgentErrorCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Self::from_str(&s).unwrap_or(Self::Other(s)))
    }
}

impl PartialEq<str> for AgentErrorCode {
    fn eq(&self, other: &str) -> bool {
        match self {
            Self::NotFound => other == "not-found",
            Self::Ambiguous => other == "ambiguous",
            Self::Disabled => other == "disabled",
            Self::UnsupportedAction => other == "unsupported-action",
            Self::InvalidOption(value) => {
                other.strip_prefix("invalid-option:") == Some(value.as_str())
            }
            Self::ConfirmationDenied => other == "confirmation-denied",
            Self::ConfirmationRequired => other == "confirmation-required",
            Self::PendingApproval => other == "pending-approval",
            Self::ExpectationFailed => other == "expectation-failed",
            Self::Denied => other == "denied",
            Self::Canceled => other == "canceled",
            Self::DidNotTake => other == "did-not-take",
            Self::Other(msg) => other == msg.as_str(),
        }
    }
}

impl PartialEq<&str> for AgentErrorCode {
    fn eq(&self, other: &&str) -> bool {
        self == *other
    }
}

/// Per-step execution result returned by `AgentRegistry::act`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentStepResult {
    pub ok: bool,
    #[serde(rename = "ref")]
    pub r#ref: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<AgentErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(
        rename = "confirmToken",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub confirm_token: Option<String>,
    #[serde(
        rename = "approvalId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub approval_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<BTreeMap<String, Value>>,
}

impl AgentStepResult {
    pub fn success(ref_id: impl Into<String>, action: impl Into<String>) -> Self {
        Self {
            ok: true,
            r#ref: ref_id.into(),
            action: action.into(),
            error: None,
            detail: None,
            confirm_token: None,
            approval_id: None,
            state: None,
        }
    }

    pub fn failure(
        ref_id: impl Into<String>,
        action: impl Into<String>,
        error: AgentErrorCode,
    ) -> Self {
        Self {
            ok: false,
            r#ref: ref_id.into(),
            action: action.into(),
            error: Some(error),
            detail: None,
            confirm_token: None,
            approval_id: None,
            state: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn with_confirm_token(mut self, token: impl Into<String>) -> Self {
        self.confirm_token = Some(token.into());
        self
    }

    pub fn with_approval_id(mut self, approval_id: impl Into<String>) -> Self {
        self.approval_id = Some(approval_id.into());
        self
    }

    pub fn with_state(mut self, state: BTreeMap<String, Value>) -> Self {
        if !state.is_empty() {
            self.state = Some(state);
        }
        self
    }
}

/// Causal origin of a component state transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeSource {
    Pointer,
    Keyboard,
    Programmatic,
    Agent,
    Virtual,
}

/// State transition event emitted to `observe()` subscribers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservedChange {
    #[serde(rename = "ref")]
    pub r#ref: String,
    pub component: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    pub key: String,
    pub value: Value,
    pub previous: Value,
    pub reason: String,
    pub source: ChangeSource,
}

/// Optional filters applied to `AgentRegistry::observe`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObserveOptions {
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

/// Reveal link connecting a descendant component to an enclosing `reveals: true` control.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRevealBinding {
    /// Revealer `ref`, instance `id`, or accessible `label`.
    pub revealer: String,
    /// Value passed to the revealer action (e.g. tab key `"security"`, or `true`).
    pub value: Value,
    /// Optional action override on the revealer (defaults to `"setOpen"` for booleans, `"setValue"` otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

impl AgentRevealBinding {
    pub fn new(revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        Self {
            revealer: revealer.into(),
            value: value.into(),
            action: None,
        }
    }

    pub fn with_action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }
}

/// Scope metadata inherited from enclosing `<AgentScope>` / `with_agent_scope` boundaries.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentScopeMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// Single reveal binding (shorthand; normalized into `reveals`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reveal: Option<AgentRevealBinding>,
    /// Ordered chain of enclosing reveal bindings from outermost to innermost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reveals: Vec<AgentRevealBinding>,
}

impl AgentScopeMeta {
    /// Returns the normalized ordered reveal chain (outermost to innermost).
    pub fn normalized_reveals(&self) -> Vec<AgentRevealBinding> {
        if !self.reveals.is_empty() {
            self.reveals.clone()
        } else if let Some(reveal) = &self.reveal {
            vec![reveal.clone()]
        } else {
            Vec::new()
        }
    }

    /// Merges a child scope onto `self`, joining `section` with `" > "` and appending `reveals`.
    pub fn merge(&self, child: &AgentScopeMeta) -> AgentScopeMeta {
        let mut combined_reveals = self.normalized_reveals();
        combined_reveals.extend(child.normalized_reveals());

        let section = match (&self.section, &child.section) {
            (Some(parent), Some(inner)) if !parent.is_empty() && !inner.is_empty() => {
                Some(format!("{parent} > {inner}"))
            }
            (_, Some(inner)) if !inner.is_empty() => Some(inner.clone()),
            (Some(parent), _) if !parent.is_empty() => Some(parent.clone()),
            _ => None,
        };

        let reveal = combined_reveals.last().cloned();

        AgentScopeMeta {
            section,
            row: child.row.clone().or_else(|| self.row.clone()),
            secret: child.secret.or(self.secret),
            hidden: child.hidden.or(self.hidden),
            confirm: child.confirm.clone().or_else(|| self.confirm.clone()),
            reveal,
            reveals: combined_reveals,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_id_validation_and_serde_round_trip() {
        let seq = RefId::from_seq(42);
        assert_eq!(seq, "c42");
        assert!(seq.is_runtime_ref());
        assert_eq!(seq.as_ref(), "c42");
        assert_eq!(seq.to_string(), "c42");

        let parsed: RefId = serde_json::from_str("\"c7\"").expect("valid RefId json");
        assert_eq!(parsed, "c7");
        assert_eq!(serde_json::to_string(&parsed).expect("serialize"), "\"c7\"");

        assert!(RefId::parse("").is_err());
        assert!(RefId::parse(" c1").is_err());
        assert!(RefId::parse("c1\n").is_err());
        assert!(serde_json::from_str::<RefId>("\"\"").is_err());
        assert!(serde_json::from_str::<RefId>("\" c1 \"").is_err());
    }

    #[test]
    fn action_name_validation_and_step_ergonomics() {
        let action = ActionName::parse("setValue").expect("valid ActionName");
        let ref_id = RefId::from_seq(1);
        let step = AgentStep::from_typed(ref_id.clone(), action.clone());
        assert_eq!(step.try_ref_id(), Ok(ref_id));
        assert_eq!(step.try_action_name(), Ok(action));

        assert!(ActionName::parse("").is_err());
        assert!(ActionName::parse("set value").is_err());
        assert!(ActionName::parse("press\t").is_err());
        assert!(serde_json::from_str::<ActionName>("\"bad action\"").is_err());
    }

    #[test]
    fn subscription_id_validation_and_conversions() {
        let sub = SubscriptionId::from_seq(9);
        assert_eq!(sub, "sub-9");
        let owned: String = sub.clone().into();
        assert_eq!(owned, "sub-9");
        assert_eq!(SubscriptionId::try_from("sub-9"), Ok(sub));

        assert!(SubscriptionId::parse("").is_err());
        assert!(SubscriptionId::parse("sub 1").is_err());
        assert!(serde_json::from_str::<SubscriptionId>("\"sub\\n1\"").is_err());
    }
}
