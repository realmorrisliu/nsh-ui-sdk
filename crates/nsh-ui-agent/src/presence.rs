//! Agent presence events, actor attribution, and RAII subscriptions for
//! Human-Agent Co-use virtual cursors.
//!
//! This module is pure Rust with zero UI dependencies. [`AgentRegistry`] emits
//! non-blocking [`AgentPresenceEvent`] notifications whenever an agent executes
//! actions via `act()` / `act_batch()`, automatically redacting details for
//! `secret` controls so sensitive values never leak into presence labels.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::guard::is_redacted_field;

/// Identifies the agent performing an action (supports multi-agent attribution).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentActor {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_hint: Option<String>,
}

impl Default for AgentActor {
    fn default() -> Self {
        Self {
            id: "agent".to_string(),
            name: "Agent".to_string(),
            color_hint: None,
        }
    }
}

impl AgentActor {
    /// Creates an actor with explicit `id` and display `name`.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            color_hint: None,
        }
    }

    /// Attaches an optional color hint (e.g. a hex color or hue token) for UI rendering.
    pub fn with_color_hint(mut self, color_hint: impl Into<String>) -> Self {
        let trimmed = color_hint.into().trim().to_string();
        self.color_hint = (!trimmed.is_empty()).then_some(trimmed);
        self
    }
}

/// Lifecycle phase of an agent's visual presence on a target control or domain action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentPresencePhase {
    Hovering,
    Acting,
    Settled,
    #[default]
    Idle,
}

/// Semantic presence notification emitted by [`crate::AgentRegistry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPresenceEvent {
    pub actor: AgentActor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub phase: AgentPresencePhase,
    #[serde(default)]
    pub secret: bool,
    pub seq: u64,
}

impl AgentPresenceEvent {
    /// Creates a sentinel `Idle` event with empty action and no target, used to clear
    /// presence state across subscribers (e.g. when a live bridge detaches).
    pub fn clear_all() -> Self {
        Self {
            actor: AgentActor::default(),
            target_ref: None,
            control_id: None,
            label: None,
            section: None,
            action: String::new(),
            detail: None,
            phase: AgentPresencePhase::Idle,
            secret: false,
            seq: 0,
        }
    }

    /// Returns `true` when this event is a global presence clear sentinel.
    pub fn is_clear_all(&self) -> bool {
        self.phase == AgentPresencePhase::Idle
            && self.target_ref.is_none()
            && self.control_id.is_none()
            && self.action.is_empty()
    }
}

/// Callback sink receiving [`AgentPresenceEvent`] notifications from [`crate::AgentRegistry`].
pub type PresenceSink = Arc<dyn Fn(AgentPresenceEvent) + Send + Sync>;

thread_local! {
    static ACTIVE_ACTOR: RefCell<Option<AgentActor>> = const { RefCell::new(None) };
}

struct ActorResetGuard(Option<AgentActor>);

impl Drop for ActorResetGuard {
    fn drop(&mut self) {
        let prev = self.0.take();
        ACTIVE_ACTOR.with(|slot| {
            *slot.borrow_mut() = prev;
        });
    }
}

/// Executes `f` with the thread-local ambient [`AgentActor`] set to `actor`
/// (panic-safe RAII reset on exit).
pub fn with_agent_actor<R>(actor: AgentActor, f: impl FnOnce() -> R) -> R {
    let previous = ACTIVE_ACTOR.with(|slot| slot.borrow_mut().replace(actor));
    let _guard = ActorResetGuard(previous);
    f()
}

/// Returns the ambient [`AgentActor`] if currently executing inside [`with_agent_actor`].
pub fn current_agent_actor() -> Option<AgentActor> {
    ACTIVE_ACTOR.with(|slot| slot.borrow().clone())
}

const MAX_DETAIL_CHARS: usize = 32;

/// Formats a concise, redacted presence detail string from action arguments.
///
/// Always returns `None` when `secret` is `true` or when `action` targets a
/// redacted field name so credentials and sensitive inputs are never echoed.
pub(crate) fn format_presence_detail(action: &str, args: &[Value], secret: bool) -> Option<String> {
    if secret || is_redacted_action(action) {
        return None;
    }
    let first = args.first()?;
    let raw = match first {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            trimmed.to_string()
        }
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    Some(truncate_detail(&raw))
}

fn is_redacted_action(action: &str) -> bool {
    let Some(rest) = action.strip_prefix("set") else {
        return false;
    };
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let mut key = String::with_capacity(rest.len());
    key.push(first.to_ascii_lowercase());
    key.push_str(chars.as_str());
    // Standard UI fields like "value" or "text" are only redacted on `secret` controls;
    // explicit credential-named setters (e.g. `setPassword`, `setApiKey`) are always redacted.
    let lower = key.to_ascii_lowercase();
    lower.contains("password")
        || lower.contains("secret")
        || lower.contains("token")
        || lower.contains("apikey")
        || lower.contains("api_key")
        || (is_redacted_field(&key) && !matches!(key.as_str(), "value" | "text" | "query"))
}

fn truncate_detail(raw: &str) -> String {
    let mut chars = raw.chars();
    let prefix: String = chars.by_ref().take(MAX_DETAIL_CHARS).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}
