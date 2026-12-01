//! Change attribution, cancellation details, and dismissal reason classification.
//!
//! Mirrors `src/kernel/details.ts` from the TSX implementation of `nsh-ui-sdk`.

use std::cell::RefCell;
use std::fmt;

/// Origin of a state transition in `nsh-ui-sdk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum ChangeSource {
    Pointer,
    Keyboard,
    Programmatic,
    Agent,
    Virtual,
}

impl ChangeSource {
    /// Returns the canonical kebab-case wire name matching the TSX SDK.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pointer => "pointer",
            Self::Keyboard => "keyboard",
            Self::Programmatic => "programmatic",
            Self::Agent => "agent",
            Self::Virtual => "virtual",
        }
    }
}

impl AsRef<str> for ChangeSource {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ChangeSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

thread_local! {
    static SOURCE_STACK: RefCell<Vec<ChangeSource>> = const { RefCell::new(Vec::new()) };
}

struct SourceGuard;

impl Drop for SourceGuard {
    fn drop(&mut self) {
        SOURCE_STACK.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

/// Executes `f` while attributing any state changes triggered on this thread to
/// `source` (for example, [`ChangeSource::Agent`] inside `agent.act()`).
///
/// The source stack is restored even if `f` unwinds.
pub fn with_source<T>(source: ChangeSource, f: impl FnOnce() -> T) -> T {
    SOURCE_STACK.with(|stack| {
        stack.borrow_mut().push(source);
    });
    let _guard = SourceGuard;
    f()
}

/// Returns the currently active ambient [`ChangeSource`] from [`with_source`], if any.
pub fn current_source() -> Option<ChangeSource> {
    SOURCE_STACK.with(|stack| stack.borrow().last().copied())
}

/// Resolves the effective [`ChangeSource`] for a transition `reason` and an
/// optional explicit `source`.
///
/// Precedence matches `src/kernel/details.ts`:
/// 1. Ambient source installed via [`with_source`]
/// 2. Explicit `source` argument
/// 3. Heuristic classification from `reason` (keyboard / pointer / programmatic)
pub fn resolve_source(reason: &str, explicit: Option<ChangeSource>) -> ChangeSource {
    if let Some(active) = current_source() {
        return active;
    }
    if let Some(source) = explicit {
        return source;
    }
    match reason {
        "keyboard" | "escape-key" | "list-navigation" | "typeahead" | "arrow-key" | "enter-key"
        | "space-key" | "tab-key" | "input-change" => ChangeSource::Keyboard,
        "press" | "item-press" | "trigger-press" | "press-outside" | "backdrop-press" | "hover"
        | "drag" | "swipe" | "long-press" => ChangeSource::Pointer,
        _ => ChangeSource::Programmatic,
    }
}

/// Returns `true` if `reason` represents an external dismissal gesture.
pub fn is_dismissal(reason: &str) -> bool {
    matches!(
        reason,
        "escape-key" | "cancel" | "press-outside" | "backdrop-press" | "swipe" | "focus-out"
    )
}

/// Context passed to change handlers.
///
/// Calling [`ChangeDetails::cancel`] prevents uncontrolled state writes and
/// signals internal behaviors (such as selection anchors or popup lifecycles)
/// to abort without mutating state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeDetails<R = String> {
    reason: R,
    source: ChangeSource,
    canceled: bool,
}

impl<R> ChangeDetails<R> {
    /// Creates a new un-canceled [`ChangeDetails`] with an explicit `source`.
    pub fn new(reason: R, source: ChangeSource) -> Self {
        Self {
            reason,
            source,
            canceled: false,
        }
    }

    /// Creates a [`ChangeDetails`] whose [`ChangeSource`] is resolved via
    /// [`resolve_source`].
    pub fn resolved(reason: R, explicit_source: Option<ChangeSource>) -> Self
    where
        R: AsRef<str>,
    {
        let source = resolve_source(reason.as_ref(), explicit_source);
        Self::new(reason, source)
    }

    /// The reason describing why this transition occurred.
    pub fn reason(&self) -> &R {
        &self.reason
    }

    /// The attributed origin of this transition.
    pub const fn source(&self) -> ChangeSource {
        self.source
    }

    /// Marks this transition as canceled so the caller aborts any state write.
    pub fn cancel(&mut self) {
        self.canceled = true;
    }

    /// Returns `true` if [`ChangeDetails::cancel`] was called.
    pub const fn is_canceled(&self) -> bool {
        self.canceled
    }

    /// Returns `true` if this change's reason represents a dismissal gesture.
    pub fn is_dismissal(&self) -> bool
    where
        R: AsRef<str>,
    {
        is_dismissal(self.reason.as_ref())
    }
}

/// Optional reason and source metadata supplied when requesting a state change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeOptions<R = String> {
    pub reason: Option<R>,
    pub source: Option<ChangeSource>,
}

impl<R> Default for ChangeOptions<R> {
    fn default() -> Self {
        Self {
            reason: None,
            source: None,
        }
    }
}

impl<R> ChangeOptions<R> {
    /// Creates empty options (`reason: None, source: None`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates options with a specific `reason`.
    pub fn with_reason(reason: R) -> Self {
        Self {
            reason: Some(reason),
            source: None,
        }
    }

    /// Creates options with an explicit [`ChangeSource`].
    pub fn with_source(source: ChangeSource) -> Self {
        Self {
            reason: None,
            source: Some(source),
        }
    }

    /// Sets the change `reason`.
    pub fn reason(mut self, reason: R) -> Self {
        self.reason = Some(reason);
        self
    }

    /// Sets an explicit [`ChangeSource`].
    pub fn source(mut self, source: ChangeSource) -> Self {
        self.source = Some(source);
        self
    }

    /// Resolves these options into concrete [`ChangeDetails`], falling back to
    /// `default_reason` when `self.reason` is `None`.
    pub fn into_details(self, default_reason: R) -> ChangeDetails<R>
    where
        R: AsRef<str>,
    {
        let reason = self.reason.unwrap_or(default_reason);
        ChangeDetails::resolved(reason, self.source)
    }

    /// Resolves the [`ChangeSource`] without consuming `self`.
    pub fn resolve_source(&self, default_reason: &str) -> ChangeSource
    where
        R: AsRef<str>,
    {
        let reason_str = self
            .reason
            .as_ref()
            .map(AsRef::as_ref)
            .unwrap_or(default_reason);
        resolve_source(reason_str, self.source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_details_cancel_and_dismissal() {
        let mut d = ChangeDetails::resolved("escape-key", None);
        assert_eq!(d.reason(), &"escape-key");
        assert_eq!(d.source(), ChangeSource::Keyboard);
        assert!(d.is_dismissal());
        assert!(!d.is_canceled());

        d.cancel();
        assert!(d.is_canceled());

        let non_dismissal = ChangeDetails::resolved("trigger-press", None);
        assert_eq!(non_dismissal.source(), ChangeSource::Pointer);
        assert!(!non_dismissal.is_dismissal());
    }

    #[test]
    fn is_dismissal_matches_all_canonical_reasons() {
        for reason in [
            "escape-key",
            "cancel",
            "press-outside",
            "backdrop-press",
            "swipe",
            "focus-out",
        ] {
            assert!(is_dismissal(reason), "expected {reason} to be a dismissal");
        }
        for reason in ["imperative", "trigger-press", "select", "hover", "keyboard"] {
            assert!(
                !is_dismissal(reason),
                "expected {reason} not to be a dismissal"
            );
        }
    }

    #[test]
    fn with_source_overrides_explicit_and_nested_restores_on_unwind() {
        assert_eq!(current_source(), None);
        assert_eq!(resolve_source("trigger-press", None), ChangeSource::Pointer);
        assert_eq!(
            resolve_source("imperative", Some(ChangeSource::Virtual)),
            ChangeSource::Virtual
        );

        let outer = with_source(ChangeSource::Agent, || {
            assert_eq!(current_source(), Some(ChangeSource::Agent));
            assert_eq!(
                resolve_source("trigger-press", Some(ChangeSource::Pointer)),
                ChangeSource::Agent
            );
            let inner = with_source(ChangeSource::Keyboard, || {
                assert_eq!(current_source(), Some(ChangeSource::Keyboard));
                resolve_source("imperative", None)
            });
            assert_eq!(current_source(), Some(ChangeSource::Agent));
            inner
        });
        assert_eq!(outer, ChangeSource::Keyboard);
        assert_eq!(current_source(), None);

        // Verify unwind safety.
        let panicked = std::panic::catch_unwind(|| {
            with_source(ChangeSource::Agent, || {
                assert_eq!(current_source(), Some(ChangeSource::Agent));
                panic!("simulated failure");
            });
        });
        assert!(panicked.is_err());
        assert_eq!(current_source(), None);
    }

    #[test]
    fn change_options_into_details_uses_default_reason_and_resolves_source() {
        let details = ChangeOptions::<&str>::new().into_details("press-outside");
        assert_eq!(*details.reason(), "press-outside");
        assert_eq!(details.source(), ChangeSource::Pointer);
        assert!(details.is_dismissal());

        let explicit = ChangeOptions::with_reason("imperative")
            .source(ChangeSource::Virtual)
            .into_details("fallback");
        assert_eq!(*explicit.reason(), "imperative");
        assert_eq!(explicit.source(), ChangeSource::Virtual);
        assert!(!explicit.is_dismissal());
    }
}
