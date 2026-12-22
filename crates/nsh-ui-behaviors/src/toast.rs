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

/// Trigger source distinguishing ephemeral user-action toasts from persistent
/// system/collaborator notifications (Kubai 016).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum ToastOrigin {
    /// Triggered directly by the user's current action (auto-dismisses by severity).
    #[default]
    UserAction,
    /// Initiated asynchronously by the system or another user (persists until dismissed).
    SystemNotification,
}

impl ToastOrigin {
    /// Returns the canonical kebab-case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserAction => "user-action",
            Self::SystemNotification => "system-notification",
        }
    }

    /// Returns the default auto-dismiss duration for this origin and `severity`.
    ///
    /// [`ToastOrigin::SystemNotification`] always defaults to `None` (persistent)
    /// so important background notifications never vanish unread.
    pub const fn default_duration_ms(self, severity: ToastSeverity) -> Option<u64> {
        match self {
            Self::UserAction => severity.default_duration_ms(),
            Self::SystemNotification => None,
        }
    }

    /// Returns `true` when this origin persists until explicitly dismissed by default.
    pub const fn is_persistent_by_default(self) -> bool {
        matches!(self, Self::SystemNotification)
    }
}

impl AsRef<str> for ToastOrigin {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ToastOrigin {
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
    /// Trigger origin (`user-action` vs `system-notification`, Kubai 016).
    #[cfg_attr(feature = "serde", serde(default))]
    pub origin: ToastOrigin,
    /// Optional progress percentage (`0..=100`) for short async tasks that
    /// transition in place to their final result (Kubai 016).
    #[cfg_attr(feature = "serde", serde(default))]
    pub progress_percent: Option<u8>,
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
    /// Creates a new [`ToastItem`] with [`ToastSeverity::Info`], [`ToastOrigin::UserAction`],
    /// and its default duration.
    pub fn new(title: impl Into<String>) -> Self {
        let severity = ToastSeverity::Info;
        let origin = ToastOrigin::UserAction;
        Self {
            id: 0,
            dedupe_key: None,
            title: title.into(),
            message: None,
            severity,
            origin,
            progress_percent: None,
            duration_ms: origin.default_duration_ms(severity),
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

    /// Sets the severity and updates `duration_ms` according to `(origin, severity)`
    /// (preserving persistence for active progress toasts and system notifications).
    pub fn severity(mut self, severity: ToastSeverity) -> Self {
        self.severity = severity;
        self.duration_ms = if self.progress_percent.is_some() {
            None
        } else {
            self.origin.default_duration_ms(severity)
        };
        self
    }

    /// Sets the trigger origin (`UserAction` vs `SystemNotification`) and updates
    /// default persistence semantics accordingly.
    pub fn origin(mut self, origin: ToastOrigin) -> Self {
        self.origin = origin;
        self.duration_ms = if self.progress_percent.is_some() {
            None
        } else {
            origin.default_duration_ms(self.severity)
        };
        self
    }

    /// Shorthand for `.origin(ToastOrigin::SystemNotification)` (persistent until dismissed).
    pub fn notification(self) -> Self {
        self.origin(ToastOrigin::SystemNotification)
    }

    /// Marks this toast as an in-progress async task (`0..=100`, clamped) and
    /// keeps it persistent (`duration_ms = None`) until resolved in place.
    pub fn progress_percent(mut self, percent: Option<u8>) -> Self {
        self.progress_percent = percent.map(|p| p.min(100));
        if self.progress_percent.is_some() {
            self.duration_ms = None;
        }
        self
    }

    /// Convenience helper accepting a normalized progress ratio in `0.0..=1.0`.
    pub fn progress_ratio(self, ratio: f32) -> Self {
        let clamped = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.progress_percent(Some((clamped * 100.0).round() as u8))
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
            existing.origin = item.origin;
            existing.progress_percent = item.progress_percent;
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

    /// Updates an active progress toast in place without spawning a duplicate
    /// entry or bumping `count` (Kubai 016).
    ///
    /// Returns `true` if a toast with `id` was found.
    pub fn update_progress(&mut self, id: u64, percent: u8, message: Option<String>) -> bool {
        let Some(item) = self.items.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        item.progress_percent = Some(percent.min(100));
        item.duration_ms = None;
        if let Some(msg) = message {
            item.message = Some(msg);
        }
        true
    }

    /// Transitions an active progress toast in place into its final result
    /// (Kubai 016: never spawn a second toast when an in-progress task finishes).
    ///
    /// Clears `progress_percent`, updates `title`/`message`/`severity`, resets
    /// `created_at_ms` to `now_ms`, and applies default duration semantics for
    /// `(item.origin, severity)` (so `UserAction` + `Success` auto-dismisses,
    /// while `Error` or `SystemNotification` remains persistent).
    pub fn resolve_in_place(
        &mut self,
        id: u64,
        title: impl Into<String>,
        message: Option<String>,
        severity: ToastSeverity,
        now_ms: u64,
    ) -> bool {
        let Some(item) = self.items.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        item.title = title.into();
        item.message = message;
        item.severity = severity;
        item.progress_percent = None;
        item.duration_ms = item.origin.default_duration_ms(severity);
        item.created_at_ms = now_ms;
        item.acknowledged = false;
        true
    }

    /// Same as [`ToastQueue::resolve_in_place`], locating the active toast by `dedupe_key`.
    pub fn resolve_by_dedupe_key_in_place(
        &mut self,
        key: &str,
        title: impl Into<String>,
        message: Option<String>,
        severity: ToastSeverity,
        now_ms: u64,
    ) -> bool {
        let Some(id) = self
            .items
            .iter()
            .find(|t| t.dedupe_key.as_deref() == Some(key))
            .map(|t| t.id)
        else {
            return false;
        };
        self.resolve_in_place(id, title, message, severity, now_ms)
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

    #[test]
    fn origin_controls_persistence_and_progress_resolves_in_place() {
        let mut queue = ToastQueue::new(5);

        // SystemNotification persists even for Info/Success severity (Kubai 016).
        let sys_id = match queue.push(
            ToastItem::new("Weekly report ready")
                .severity(ToastSeverity::Success)
                .notification(),
            1_000,
        ) {
            ToastEnqueueOutcome::Enqueued { id, .. } => id,
            _ => panic!("expected enqueued"),
        };
        assert_eq!(
            queue.get(sys_id).expect("sys").origin,
            ToastOrigin::SystemNotification
        );
        assert_eq!(queue.get(sys_id).expect("sys").duration_ms, None);
        assert!(queue.tick(100_000).is_empty());

        // UserAction progress toast stays persistent while running, then resolves
        // in place into a timed Success toast with the exact same ID.
        let upload_id = match queue.push(
            ToastItem::new("Uploading report.pdf")
                .dedupe_key("upload-1")
                .progress_ratio(0.25),
            2_000,
        ) {
            ToastEnqueueOutcome::Enqueued { id, .. } => id,
            _ => panic!("expected enqueued"),
        };
        assert_eq!(
            queue.get(upload_id).expect("upload").progress_percent,
            Some(25)
        );
        assert_eq!(queue.get(upload_id).expect("upload").duration_ms, None);

        assert!(queue.update_progress(upload_id, 75, Some("75% uploaded".to_string())));
        assert_eq!(
            queue.get(upload_id).expect("upload").progress_percent,
            Some(75)
        );
        assert_eq!(queue.len(), 2);

        assert!(queue.resolve_by_dedupe_key_in_place(
            "upload-1",
            "Uploaded report.pdf",
            None,
            ToastSeverity::Success,
            5_000,
        ));
        let resolved = queue.get(upload_id).expect("resolved");
        assert_eq!(resolved.title, "Uploaded report.pdf");
        assert_eq!(resolved.progress_percent, None);
        assert_eq!(resolved.duration_ms, Some(3_000));
        assert_eq!(resolved.created_at_ms, 5_000);
        assert_eq!(queue.len(), 2);

        // Auto-dismisses 3_000ms after resolution, while system notification stays.
        let expired = queue.tick(8_000);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].id, upload_id);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.items()[0].id, sys_id);
    }
}
