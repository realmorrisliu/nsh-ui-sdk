use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::types::{AgentComponent, AgentStep, AgentStepResult, ObservedChange, PROTOCOL_VERSION};

/// Request correlation identifier (`string | number`, or `null` for parse errors).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IpcId {
    String(String),
    Number(i64),
    Null,
}

impl From<&str> for IpcId {
    fn from(s: &str) -> Self {
        Self::String(s.to_string())
    }
}

impl From<String> for IpcId {
    fn from(s: String) -> Self {
        Self::String(s)
    }
}

impl From<i64> for IpcId {
    fn from(n: i64) -> Self {
        Self::Number(n)
    }
}

/// Client → Server NDJSON request envelope (`nsh-agent/0.2` §3.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcRequest {
    pub id: IpcId,
    pub method: String,
    #[serde(default = "default_params")]
    pub params: Value,
}

fn default_params() -> Value {
    json!({})
}

impl IpcRequest {
    pub fn new(id: impl Into<IpcId>, method: impl Into<String>, params: Value) -> Self {
        Self {
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// Protocol/transport-level error payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcError {
    pub code: String,
    pub message: String,
}

impl IpcError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Server → Client NDJSON response envelope (`nsh-agent/0.2` §3.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcResponse {
    pub id: IpcId,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<IpcError>,
}

impl IpcResponse {
    pub fn ok(id: IpcId, result: Value) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: IpcId, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(IpcError::new(code, message)),
        }
    }
}

/// Server → Client streaming event frame for `observe` subscriptions (`nsh-agent/0.2` §3.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcEvent {
    pub event: String,
    #[serde(rename = "subscriptionId")]
    pub subscription_id: String,
    pub data: ObservedChange,
}

impl IpcEvent {
    pub fn change(subscription_id: impl Into<String>, data: ObservedChange) -> Self {
        Self {
            event: "change".to_string(),
            subscription_id: subscription_id.into(),
            data,
        }
    }
}

/// Result payload returned by `ping`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingResult {
    pub protocol: String,
    pub runtime: String,
    pub pid: u32,
    #[serde(
        default,
        rename = "instanceId",
        skip_serializing_if = "Option::is_none"
    )]
    pub instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
    #[serde(
        default,
        rename = "commandCatalog",
        skip_serializing_if = "Option::is_none"
    )]
    pub command_catalog: Option<bool>,
    pub capabilities: Vec<String>,
}

impl PingResult {
    pub fn current_rust() -> Self {
        Self {
            protocol: PROTOCOL_VERSION.to_string(),
            runtime: "rust".to_string(),
            pid: std::process::id(),
            instance_id: None,
            app: None,
            windows: Vec::new(),
            command_catalog: None,
            capabilities: vec![
                "snapshot".to_string(),
                "query".to_string(),
                "act".to_string(),
                "observe".to_string(),
                "offPage".to_string(),
                "synonyms".to_string(),
                "expect".to_string(),
                "confirmToken".to_string(),
                "sectionPath".to_string(),
                "snapshotLimit".to_string(),
            ],
        }
    }

    pub fn with_instance_id(mut self, instance_id: impl Into<String>) -> Self {
        let id = instance_id.into();
        self.instance_id = (!id.trim().is_empty()).then_some(id);
        self
    }

    pub fn with_app(mut self, app: Option<String>) -> Self {
        self.app = app.filter(|s| !s.trim().is_empty());
        self
    }

    pub fn with_windows(mut self, windows: Vec<String>) -> Self {
        self.windows = windows;
        self
    }

    /// Advertises the optional `nsh-agent/0.3` `commandCatalog` capability on `ping`.
    pub fn with_command_catalog(mut self, enabled: bool) -> Self {
        if enabled {
            self.command_catalog = Some(true);
            if !self.capabilities.iter().any(|c| c == "commandCatalog") {
                self.capabilities.push("commandCatalog".to_string());
            }
        } else {
            self.command_catalog = None;
            self.capabilities.retain(|c| c != "commandCatalog");
        }
        self
    }

    /// Returns `true` when the server advertises the optional `commandCatalog` capability.
    pub fn has_command_catalog(&self) -> bool {
        self.command_catalog == Some(true)
            || self.capabilities.iter().any(|c| c == "commandCatalog")
    }
}

/// Result payload returned by `snapshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotResult {
    pub components: Vec<AgentComponent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<usize>,
}

/// Params payload for `act`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActParams {
    pub steps: Vec<AgentStep>,
    #[serde(rename = "continueOnError", default)]
    pub continue_on_error: bool,
}

/// Result payload returned by `act`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActResult {
    pub ok: bool,
    #[serde(rename = "stoppedAt", default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub appeared: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<ObservedChange>,
    #[serde(
        rename = "changesTruncated",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub changes_truncated: Option<bool>,
    pub results: Vec<AgentStepResult>,
}

/// Result payload returned by `observe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObserveResult {
    #[serde(rename = "subscriptionId")]
    pub subscription_id: String,
}

impl ObserveResult {
    /// Parses `subscription_id` as a validated [`crate::types::SubscriptionId`].
    pub fn try_subscription_id(
        &self,
    ) -> Result<crate::types::SubscriptionId, crate::types::DomainIdError> {
        crate::types::SubscriptionId::parse(&self.subscription_id)
    }
}

/// Params payload for `unobserve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnobserveParams {
    #[serde(rename = "subscriptionId")]
    pub subscription_id: String,
}

impl UnobserveParams {
    /// Parses `subscription_id` as a validated [`crate::types::SubscriptionId`].
    pub fn try_subscription_id(
        &self,
    ) -> Result<crate::types::SubscriptionId, crate::types::DomainIdError> {
        crate::types::SubscriptionId::parse(&self.subscription_id)
    }
}

/// Result payload returned by `unobserve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnobserveResult {
    pub unsubscribed: bool,
}
