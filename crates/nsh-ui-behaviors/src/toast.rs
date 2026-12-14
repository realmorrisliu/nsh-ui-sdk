//! Pure notification/toast queue with deduplication, bounded stack size,
//! duration metadata, expiry ticking, and dismiss/acknowledge state.

use std::fmt;

/// Default maximum number of visible toasts retained by [`ToastQueue::default`].
pub const DEFAULT_MAX_TOASTS: usize = 5;

/// Visual and semantic severity level of a [`ToastItem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum ToastSeverity {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl ToastSeverity {
    /// Returns the canonical kebab-case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }

    /// Recommended auto-dismiss duration in milliseconds for this severity.
    ///
    /// [`ToastSeverity::Error`] returns `None` (persistent until manually
    /// dismissed or acknowledged) by default.
    pub const fn default_duration_ms(self) -> Option<u64> {
        match self {
            Self::Info => Some(4_000),
            Self::Success => Some(3_000),
            Self::Warning => Some(6_000),
            Self::Error => None,
        }
    }
}

impl AsRef<str> for ToastSeverity {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ToastSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Notification/toast entry managed by [`ToastQueue`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ToastItem {
    /// Monotonically assigned identifier (populated by [`ToastQueue::push`]).
    pub id: u64,
    /// Optional deduplication key; pushing another toast with the same key
    /// updates the existing entry in place and increments `count`.
    pub dedupe_key: Option<String>,
    /// Short headline text.
    pub title: String,
    /// Optional secondary detail body.
    pub message: Option<String>,
    /// Severity level (`info`, `success`, `warning`, `error`).
    pub severity: ToastSeverity,
    /// Optional auto-dismiss duration in milliseconds (`None` = sticky/manual).
    pub duration_ms: Option<u64>,
    /// Optional action button label (e.g. `"Undo"` or `"Retry"`).
    pub action_label: Option<String>,
    /// Number of occurrences collapsed into this toast via `dedupe_key`.
    pub count: usize,
    /// Creation or last-deduplication timestamp in milliseconds.
    pub created_at_ms: u64,
    /// Whether the user has acknowledged this toast (e.g. clicked/focused it).
    pub acknowledged: bool,
}

impl ToastItem {
    /// Creates a new [`ToastItem`] with [`ToastSeverity::Info`] and its default duration.
    pub fn new(title: impl Into<String>) -> Self {
        let severity = ToastSeverity::Info;
        Self {
            id: 0,
            dedupe_key: None,
            title: title.into(),
            message: None,
            severity,
            duration_ms: severity.default_duration_ms(),
            action_label: None,
            count: 1,
            created_at_ms: 0,
            acknowledged: false,
        }
    }

    /// Sets the secondary detail message.
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Sets the severity and updates `duration_ms` to that severity's default.
    pub fn severity(mut self, severity: ToastSeverity) -> Self {
        self.severity = severity;
        self.duration_ms = severity.default_duration_ms();
        self
    }

    /// Sets a deduplication key.
    pub fn dedupe_key(mut self, key: impl Into<String>) -> Self {
        self.dedupe_key = Some(key.into());
        self
    }

    /// Explicitly sets the auto-dismiss duration in milliseconds (`None` = persistent).
    pub fn duration_ms(mut self, duration_ms: Option<u64>) -> Self {
        self.duration_ms = duration_ms;
        self
    }

    /// Sets an optional action button label.
    pub fn action_label(mut self, label: impl Into<String>) -> Self {
        self.action_label = Some(label.into());
        self
    }

    /// Returns the timestamp (in milliseconds) at which this toast expires, if timed.
    pub const fn expires_at_ms(&self) -> Option<u64> {
        match self.duration_ms {
            Some(d) => Some(self.created_at_ms.saturating_add(d)),
            None => None,
        }
    }
}

/// Outcome returned by [`ToastQueue::push`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ToastEnqueueOutcome {
    /// A new toast was added with `id`; `evicted` lists IDs removed due to `max_visible`.
    Enqueued { id: u64, evicted: Vec<u64> },
    /// An existing toast with the same `dedupe_key` was updated in place.
    Deduplicated { id: u64, count: usize },
}

/// Pure-Rust notification/toast queue with deduplication, max stack size,
/// deterministic expiry ticking, and dismiss/acknowledge state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ToastQueue {
    max_visible: usize,
    next_id: u64,
    items: Vec<ToastItem>,
}

impl Default for ToastQueue {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_TOASTS)
    }
}

impl ToastQueue {
    /// Creates an empty [`ToastQueue`] retaining at most `max_visible` active toasts
    /// (`0` disables eviction / unbounded).
    pub fn new(max_visible: usize) -> Self {
        Self {
            max_visible,
            next_id: 1,
            items: Vec::new(),
        }
    }

    /// Returns the configured maximum stack size (`0` = unbounded).
    pub const fn max_visible(&self) -> usize {
        self.max_visible
    }

    /// Updates the maximum stack size, immediately evicting oldest toasts if needed.
    pub fn set_max_visible(&mut self, max_visible: usize) -> Vec<u64> {
        self.max_visible = max_visible;
        self.enforce_capacity()
    }

    /// Returns all active toasts in oldest-to-newest order.
    pub fn items(&self) -> &[ToastItem] {
        &self.items
    }

    /// Looks up an active toast by `id`.
    pub fn get(&self, id: u64) -> Option<&ToastItem> {
        self.items.iter().find(|t| t.id == id)
    }

    /// Number of currently active toasts.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` when no toasts are active.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Enqueues a [`ToastItem`] at timestamp `now_ms`, deduplicating in place
    /// when `dedupe_key` matches an active toast.
    pub fn push(&mut self, mut item: ToastItem, now_ms: u64) -> ToastEnqueueOutcome {
        if let Some(ref key) = item.dedupe_key
            && let Some(existing) = self
                .items
                .iter_mut()
                .find(|t| t.dedupe_key.as_deref() == Some(key.as_str()))
        {
            existing.title = item.title;
            existing.message = item.message;
            existing.severity = item.severity;
            existing.duration_ms = item.duration_ms;
            existing.action_label = item.action_label;
            existing.created_at_ms = now_ms;
            existing.acknowledged = false;
            existing.count = existing.count.saturating_add(1);
            return ToastEnqueueOutcome::Deduplicated {
                id: existing.id,
                count: existing.count,
            };
        }

        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        item.id = id;
        item.count = 1;
        item.created_at_ms = now_ms;
        item.acknowledged = false;
        self.items.push(item);

        let evicted = self.enforce_capacity();
        ToastEnqueueOutcome::Enqueued { id, evicted }
    }

    /// Marks the toast with `id` as acknowledged without removing it.
    ///
    /// Returns `true` if the toast was found.
    pub fn acknowledge(&mut self, id: u64) -> bool {
        if let Some(item) = self.items.iter_mut().find(|t| t.id == id) {
            item.acknowledged = true;
            true
        } else {
            false
        }
    }

    /// Dismisses and removes the toast with `id`, returning it if present.
    pub fn dismiss(&mut self, id: u64) -> Option<ToastItem> {
        let pos = self.items.iter().position(|t| t.id == id)?;
        Some(self.items.remove(pos))
    }

    /// Dismisses and removes the active toast matching `dedupe_key`, if present.
    pub fn dismiss_by_dedupe_key(&mut self, key: &str) -> Option<ToastItem> {
        let pos = self
            .items
            .iter()
            .position(|t| t.dedupe_key.as_deref() == Some(key))?;
        Some(self.items.remove(pos))
    }

    /// Dismisses all active toasts and returns them in order.
    pub fn dismiss_all(&mut self) -> Vec<ToastItem> {
        std::mem::take(&mut self.items)
    }

    /// Expires and removes all timed toasts whose `duration_ms` has elapsed at `now_ms`.
    pub fn tick(&mut self, now_ms: u64) -> Vec<ToastItem> {
        let mut expired = Vec::new();
        let mut remaining = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            let is_expired = item
                .duration_ms
                .is_some_and(|d| now_ms.saturating_sub(item.created_at_ms) >= d);
            if is_expired {
                expired.push(item);
            } else {
                remaining.push(item);
            }
        }
        self.items = remaining;
        expired
    }

    /// Returns the earliest expiry timestamp (in milliseconds) across all active
    /// timed toasts, so a host timer can schedule the next [`ToastQueue::tick`].
    pub fn next_expiry_ms(&self) -> Option<u64> {
        self.items.iter().filter_map(ToastItem::expires_at_ms).min()
    }

    fn enforce_capacity(&mut self) -> Vec<u64> {
        if self.max_visible == 0 || self.items.len() <= self.max_visible {
            return Vec::new();
        }
        let excess = self.items.len() - self.max_visible;
        self.items.drain(..excess).map(|t| t.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_evicts_and_tracks_ack_and_dismiss() {
        let mut queue = ToastQueue::new(2);

        let o1 = queue.push(
            ToastItem::new("Saved")
                .severity(ToastSeverity::Success)
                .dedupe_key("save"),
            1_000,
        );
        assert_eq!(
            o1,
            ToastEnqueueOutcome::Enqueued {
                id: 1,
                evicted: vec![]
            }
        );

        // Duplicate key updates in place and bumps count
        let o2 = queue.push(
            ToastItem::new("Saved again")
                .severity(ToastSeverity::Success)
                .dedupe_key("save"),
            2_000,
        );
        assert_eq!(o2, ToastEnqueueOutcome::Deduplicated { id: 1, count: 2 });
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.get(1).map(|t| t.title.as_str()), Some("Saved again"));

        // Acknowledge marks flag without removing
        assert!(queue.acknowledge(1));
        assert!(queue.get(1).expect("toast 1").acknowledged);

        // Pushing 2 more evicts oldest (id 1) due to max_visible = 2
        queue.push(
            ToastItem::new("Warning").severity(ToastSeverity::Warning),
            2_500,
        );
        let o4 = queue.push(
            ToastItem::new("Error").severity(ToastSeverity::Error),
            3_000,
        );
        assert_eq!(
            o4,
            ToastEnqueueOutcome::Enqueued {
                id: 3,
                evicted: vec![1]
            }
        );
        assert_eq!(queue.len(), 2);
        assert!(queue.get(1).is_none());

        let dismissed = queue.dismiss(2).expect("dismiss id 2");
        assert_eq!(dismissed.title, "Warning");
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn tick_expires_timed_toasts_and_preserves_sticky_errors() {
        let mut queue = ToastQueue::new(5);
        queue.push(
            ToastItem::new("Copied")
                .severity(ToastSeverity::Success)
                .duration_ms(Some(2_000)),
            1_000,
        );
        queue.push(
            ToastItem::new("Sync failed").severity(ToastSeverity::Error),
            1_000,
        );

        assert_eq!(queue.next_expiry_ms(), Some(3_000));
        assert!(queue.tick(2_999).is_empty());

        let expired = queue.tick(3_000);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].title, "Copied");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.next_expiry_ms(), None);
        assert_eq!(queue.items()[0].severity, ToastSeverity::Error);
    }
}
