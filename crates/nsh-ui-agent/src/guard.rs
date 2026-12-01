use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::types::{AgentErrorCode, AgentItem, REDACTED};

/// Authorization request passed to an `allow` policy callback.
///
/// Always carries the resolved canonical `action` and canonicalized `args`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentActionRequest {
    #[serde(rename = "ref")]
    pub r#ref: String,
    pub component: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    pub action: String,
    pub args: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}

/// Canonical action and arguments produced by `resolve_action_synonym`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedAction {
    pub action: String,
    pub args: Vec<Value>,
}

/// Returns `true` when `key` must be redacted under `secret` mode.
pub fn is_redacted_field(key: &str) -> bool {
    matches!(key, "value" | "values" | "query" | "checked" | "pressed")
}

/// Replaces `value` with `"[redacted]"` when `secret` is `true`.
pub fn redact_value(value: Value, secret: bool) -> Value {
    if secret {
        Value::String(REDACTED.to_string())
    } else {
        value
    }
}

/// JavaScript-equivalent truthiness check for synonym boolean negation.
pub(crate) fn value_is_truthy(val: Option<&Value>) -> bool {
    match val {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// Converts a JSON value to its string key form for closed option matching.
/// Returns `None` for `None` or `Value::Null`.
fn value_to_option_needle(val: Option<&Value>) -> Option<String> {
    match val {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        Some(other) => Some(other.to_string()),
    }
}

/// Resolves a requested action name against a component's native `actions` list,
/// falling back to canonical `nsh-agent/0.2` synonyms (`open`/`show`, `close`/`hide`,
/// `toggle`, `select`) when the native action is not present.
pub fn resolve_action_synonym(
    requested_action: &str,
    raw_args: &[Value],
    available_actions: &[String],
    state: &BTreeMap<String, Value>,
) -> Option<ResolvedAction> {
    if available_actions.iter().any(|a| a == requested_action) {
        return Some(ResolvedAction {
            action: requested_action.to_string(),
            args: raw_args.to_vec(),
        });
    }

    let has = |name: &str| available_actions.iter().any(|a| a == name);

    match requested_action {
        "open" | "show" => {
            if has("setOpen") {
                Some(ResolvedAction {
                    action: "setOpen".to_string(),
                    args: vec![Value::Bool(true)],
                })
            } else {
                None
            }
        }
        "close" | "hide" => {
            if has("setOpen") {
                Some(ResolvedAction {
                    action: "setOpen".to_string(),
                    args: vec![Value::Bool(false)],
                })
            } else {
                None
            }
        }
        "toggle" => {
            if has("setOpen") {
                Some(ResolvedAction {
                    action: "setOpen".to_string(),
                    args: vec![Value::Bool(!value_is_truthy(state.get("open")))],
                })
            } else if has("setChecked") {
                Some(ResolvedAction {
                    action: "setChecked".to_string(),
                    args: vec![Value::Bool(!value_is_truthy(state.get("checked")))],
                })
            } else if has("setPressed") {
                Some(ResolvedAction {
                    action: "setPressed".to_string(),
                    args: vec![Value::Bool(!value_is_truthy(state.get("pressed")))],
                })
            } else {
                None
            }
        }
        "select" => {
            if has("setValue") {
                Some(ResolvedAction {
                    action: "setValue".to_string(),
                    args: raw_args.to_vec(),
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Validates an action argument against a `closed` item list.
/// Returns `Some(AgentErrorCode::InvalidOption(arg))` when the option is missing or disabled.
pub fn validate_closed_item(
    closed: bool,
    items: Option<&[AgentItem]>,
    action: &str,
    args: &[Value],
) -> Option<AgentErrorCode> {
    if !closed {
        return None;
    }
    let items = items?;
    if action != "setValue" && action != "select" {
        return None;
    }
    let needle = value_to_option_needle(args.first())?;
    let needle_lower = needle.to_lowercase();
    let found = items.iter().any(|item| {
        !item.is_disabled() && (item.value == needle || item.label.to_lowercase() == needle_lower)
    });
    if found {
        None
    } else {
        Some(AgentErrorCode::InvalidOption(needle))
    }
}

/// Resolves an option value or case-insensitive label against enabled items to its canonical `item.value`.
pub fn resolve_closed_item_value(
    items: Option<&[AgentItem]>,
    arg: Option<&Value>,
) -> Option<String> {
    let items = items?;
    let needle = value_to_option_needle(arg)?;
    if let Some(by_value) = items
        .iter()
        .find(|item| !item.is_disabled() && item.value == needle)
    {
        return Some(by_value.value.clone());
    }
    let needle_lower = needle.to_lowercase();
    items
        .iter()
        .find(|item| !item.is_disabled() && item.label.to_lowercase() == needle_lower)
        .map(|item| item.value.clone())
}

/// Evaluates `confirm` (fail-closed when `allow` is `None`) and optional `allow` policy callback.
pub fn authorize_action(
    request: &AgentActionRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
) -> Result<(), AgentErrorCode> {
    if request.confirm.is_some() {
        match allow {
            None => Err(AgentErrorCode::ConfirmationDenied),
            Some(cb) if cb(request) => Ok(()),
            Some(_) => Err(AgentErrorCode::ConfirmationDenied),
        }
    } else if let Some(cb) = allow {
        if cb(request) {
            Ok(())
        } else {
            Err(AgentErrorCode::Denied)
        }
    } else {
        Ok(())
    }
}
