use std::collections::BTreeMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::types::{AgentErrorCode, AgentItem, REDACTED};

/// Authorization outcome returned by an `AllowDecision` host policy callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowDecision {
    Allow,
    Deny,
    RequireConfirmation,
}

/// Default time-to-live for stateless two-phase confirmation tokens (60 seconds).
pub const DEFAULT_CONFIRM_TOKEN_TTL: Duration = Duration::from_secs(60);

/// Verification failure reason for a stateless `confirmToken`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmTokenError {
    Malformed,
    Expired,
    Mismatch,
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn sip_mac_tag(keys: [u64; 2], payload: &[u8]) -> [u8; 16] {
    let mut h1 = 0x736f_6d65_7073_6575u64 ^ keys[0];
    let mut h2 = 0x646f_7261_6e64_6f6du64 ^ keys[1];
    for (idx, &byte) in payload.iter().enumerate() {
        h1 ^= (byte as u64).wrapping_add((idx as u64).wrapping_mul(0x9E37_79B1));
        h1 = h1.rotate_left(13).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h2 ^= (byte as u64).rotate_left((idx % 64) as u32) ^ h1;
        h2 = h2.rotate_right(17).wrapping_mul(0x94D0_49BB_1331_11EB);
    }
    h1 = splitmix64(h1 ^ (payload.len() as u64) ^ keys[1]);
    h2 = splitmix64(h2 ^ (payload.len() as u64).rotate_left(29) ^ keys[0]);
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&h1.to_be_bytes());
    out[8..].copy_from_slice(&h2.to_be_bytes());
    out
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn decode_hex_16(hex: &str) -> Option<[u8; 16]> {
    if hex.len() != 32 {
        return None;
    }
    let bytes = hex.as_bytes();
    let hex_val = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut out = [0u8; 16];
    let (chunks, _) = bytes.as_chunks::<2>();
    for (i, chunk) in chunks.iter().enumerate() {
        let hi = hex_val(chunk[0])?;
        let lo = hex_val(chunk[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn canonical_confirm_payload(expiry_secs: u64, request: &AgentActionRequest) -> Vec<u8> {
    let args_json = serde_json::to_string(&request.args).unwrap_or_else(|_| "[]".to_string());
    let prompt = request.confirm.as_deref().unwrap_or("");
    format!(
        "ct1|{expiry_secs}|{}|{}|{}|{}",
        request.r#ref, request.action, args_json, prompt
    )
    .into_bytes()
}

fn process_confirm_keys() -> [u64; 2] {
    static KEYS: OnceLock<[u64; 2]> = OnceLock::new();
    *KEYS.get_or_init(|| {
        let s1 = RandomState::new();
        let s2 = RandomState::new();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let mut h1 = s1.build_hasher();
        h1.write_u32(std::process::id());
        h1.write_u64(nanos);
        let mut h2 = s2.build_hasher();
        h2.write_u64(nanos.rotate_left(19));
        h2.write_u32(std::process::id() ^ 0xA5A5_5A5A);
        [splitmix64(h1.finish()), splitmix64(h2.finish())]
    })
}

/// Mints a stateless two-phase confirmation token bound to `request` and valid for `ttl`.
pub fn mint_confirm_token(request: &AgentActionRequest, ttl: Duration) -> String {
    mint_confirm_token_at(request, current_unix_secs(), ttl, process_confirm_keys())
}

/// Mints a confirmation token with an explicit timestamp and key pair (primarily for testing).
pub fn mint_confirm_token_at(
    request: &AgentActionRequest,
    now_secs: u64,
    ttl: Duration,
    keys: [u64; 2],
) -> String {
    let expiry_secs = now_secs.saturating_add(ttl.as_secs().max(1));
    let payload = canonical_confirm_payload(expiry_secs, request);
    let tag = sip_mac_tag(keys, &payload);
    format!("ct1.{expiry_secs}.{}", encode_hex(&tag))
}

/// Verifies a stateless two-phase confirmation token against `request` using current wall clock time.
pub fn verify_confirm_token(
    token: &str,
    request: &AgentActionRequest,
) -> Result<(), ConfirmTokenError> {
    verify_confirm_token_at(token, request, current_unix_secs(), process_confirm_keys())
}

/// Verifies a confirmation token against explicit timestamp and key pair (primarily for testing).
pub fn verify_confirm_token_at(
    token: &str,
    request: &AgentActionRequest,
    now_secs: u64,
    keys: [u64; 2],
) -> Result<(), ConfirmTokenError> {
    let mut parts = token.split('.');
    let Some("ct1") = parts.next() else {
        return Err(ConfirmTokenError::Malformed);
    };
    let Some(exp_str) = parts.next() else {
        return Err(ConfirmTokenError::Malformed);
    };
    let Some(hex_tag) = parts.next() else {
        return Err(ConfirmTokenError::Malformed);
    };
    if parts.next().is_some() {
        return Err(ConfirmTokenError::Malformed);
    }
    let expiry_secs: u64 = exp_str.parse().map_err(|_| ConfirmTokenError::Malformed)?;
    let provided_tag = decode_hex_16(hex_tag).ok_or(ConfirmTokenError::Malformed)?;
    if now_secs > expiry_secs {
        return Err(ConfirmTokenError::Expired);
    }
    let payload = canonical_confirm_payload(expiry_secs, request);
    let expected_tag = sip_mac_tag(keys, &payload);
    let diff = provided_tag
        .iter()
        .zip(expected_tag.iter())
        .fold(0u8, |acc, (&a, &b)| acc | (a ^ b));
    if diff == 0 {
        Ok(())
    } else {
        Err(ConfirmTokenError::Mismatch)
    }
}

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
        "click" => {
            if has("press") {
                Some(ResolvedAction {
                    action: "press".to_string(),
                    args: raw_args.to_vec(),
                })
            } else {
                None
            }
        }
        "press" => {
            if has("click") {
                Some(ResolvedAction {
                    action: "click".to_string(),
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
