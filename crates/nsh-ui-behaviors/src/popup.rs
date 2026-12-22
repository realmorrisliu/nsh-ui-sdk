//! Popup open/dismissal state machine and LIFO nested overlay [`LayerStack`].
//!
//! Mirrors `src/behaviors/popup.ts` from the TSX implementation of `nsh-ui-sdk`
//! so nested popups (e.g., a Combobox inside a Dialog or Popover) only dismiss
//! the top-most layer on Escape or outside press.

use std::fmt;

use crate::details::{ChangeDetails, ChangeOptions, is_dismissal};

/// Reason why a popup's open state changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum OpenChangeReason {
    TriggerPress,
    PressOutside,
    EscapeKey,
    Select,
    Hover,
    Focus,
    InputChange,
    Imperative,
}

impl OpenChangeReason {
    /// Returns the canonical kebab-case wire name matching TSX `PopupOpenChangeReason`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TriggerPress => "trigger-press",
            Self::PressOutside => "press-outside",
            Self::EscapeKey => "escape-key",
            Self::Select => "select",
            Self::Hover => "hover",
            Self::Focus => "focus",
            Self::InputChange => "input-change",
            Self::Imperative => "imperative",
        }
    }

    /// Returns `true` if this reason represents an external dismissal gesture.
    pub fn is_dismissal(self) -> bool {
        is_dismissal(self.as_str())
    }

    /// Returns `true` if closing for this reason should restore focus to the
    /// popup trigger (`escape-key` or `select`, matching TSX `createPopup`).
    pub const fn should_restore_focus_on_close(self) -> bool {
        matches!(self, Self::EscapeKey | Self::Select)
    }
}

impl AsRef<str> for OpenChangeReason {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for OpenChangeReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Dismissal gesture targeting the top-most layer in a [`LayerStack`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum LayerDismissReason {
    EscapeKey,
    PressOutside,
}

impl LayerDismissReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EscapeKey => "escape-key",
            Self::PressOutside => "press-outside",
        }
    }
}

impl AsRef<str> for LayerDismissReason {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for LayerDismissReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<LayerDismissReason> for OpenChangeReason {
    fn from(reason: LayerDismissReason) -> Self {
        match reason {
            LayerDismissReason::EscapeKey => Self::EscapeKey,
            LayerDismissReason::PressOutside => Self::PressOutside,
        }
    }
}

/// Information about a layer dismissed from a [`LayerStack`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DismissedLayer {
    pub id: String,
    pub reason: LayerDismissReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LayerRecord {
    id: String,
    dismissible: bool,
}

/// LIFO overlay layer stack coordinating nested popups so Escape or outside
/// press dismisses strictly the top-most layer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerStack {
    layers: Vec<LayerRecord>,
}

impl LayerStack {
    /// Creates an empty layer stack.
    pub fn new() -> Self {
        Self { layers: Vec::new() }
    }

    /// Registers (or promotes) a dismissible layer at the top of the stack.
    pub fn push(&mut self, id: impl Into<String>) {
        self.push_with_dismissible(id, true);
    }

    /// Registers (or promotes) a layer with an explicit `dismissible` flag.
    pub fn push_with_dismissible(&mut self, id: impl Into<String>, dismissible: bool) {
        let id = id.into();
        self.remove(&id);
        self.layers.push(LayerRecord { id, dismissible });
    }

    /// Updates the `dismissible` flag of an already-stacked layer, returning
    /// `true` if the layer was found.
    pub fn set_dismissible(&mut self, id: &str, dismissible: bool) -> bool {
        if let Some(entry) = self.layers.iter_mut().find(|l| l.id == id) {
            entry.dismissible = dismissible;
            true
        } else {
            false
        }
    }

    /// Removes a layer by `id` from anywhere in the stack. Returns `true` if it
    /// was present.
    pub fn remove(&mut self, id: &str) -> bool {
        if let Some(idx) = self.layers.iter().position(|l| l.id == id) {
            self.layers.remove(idx);
            true
        } else {
            false
        }
    }

    /// Returns the id of the top-most layer, if any.
    pub fn top(&self) -> Option<&str> {
        self.layers.last().map(|l| l.id.as_str())
    }

    /// Returns `true` when `id` is currently the top-most layer on the stack.
    pub fn is_top(&self, id: &str) -> bool {
        self.top() == Some(id)
    }

    /// Dismisses ONLY the top-most layer.
    ///
    /// If the stack is empty or the top-most layer is marked non-dismissible,
    /// returns `None` without touching any lower layers.
    pub fn dismiss_top(&mut self, reason: LayerDismissReason) -> Option<DismissedLayer> {
        self.dismiss_top_with(reason, |_, _| true)
    }

    /// Dismisses ONLY the top-most layer if `on_dismiss(id, reason)` accepts
    /// the dismissal (returns `true`).
    ///
    /// If the top-most layer is non-dismissible or `on_dismiss` returns `false`
    /// (canceled), the layer stays on the stack and `None` is returned.
    pub fn dismiss_top_with(
        &mut self,
        reason: LayerDismissReason,
        on_dismiss: impl FnOnce(&str, LayerDismissReason) -> bool,
    ) -> Option<DismissedLayer> {
        let top = self.layers.last()?;
        if !top.dismissible {
            return None;
        }
        let id = top.id.clone();
        if !on_dismiss(&id, reason) {
            return None;
        }
        self.remove(&id);
        Some(DismissedLayer { id, reason })
    }

    /// Number of open layers in the stack.
    pub fn len(&self) -> usize {
        self.layers.len()
    }

    /// Returns `true` if no layers are open.
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// Ordered layer ids from bottom to top.
    pub fn ids(&self) -> Vec<&str> {
        self.layers.iter().map(|l| l.id.as_str()).collect()
    }

    /// Clears all entries from the stack.
    pub fn clear(&mut self) {
        self.layers.clear();
    }
}

/// Detailed result returned by [`PopupState::set_open_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupTransition {
    /// `true` if the transition succeeded (including idempotent no-ops);
    /// `false` if blocked by `disabled`, non-top layer, `dismissible == false`,
    /// or canceled via `details.cancel()`.
    pub accepted: bool,
    /// `true` if `open` actually changed state.
    pub changed: bool,
    /// Resulting open state.
    pub open: bool,
    /// `true` if the UI host should restore keyboard focus to the trigger.
    pub restore_focus: bool,
}

/// Mount / animation lifecycle phase for popup overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum PopupPresence {
    Closed,
    Open,
    Exiting,
}

/// Pure popup state machine coordinated with a [`LayerStack`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupState {
    id: String,
    open: bool,
    disabled: bool,
    dismissible: bool,
    restore_focus_on_close: bool,
    animated_exit: bool,
    exiting: bool,
}

impl PopupState {
    /// Creates a closed, enabled, dismissible [`PopupState`] with focus
    /// restoration enabled.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            open: false,
            disabled: false,
            dismissible: true,
            restore_focus_on_close: true,
            animated_exit: false,
            exiting: false,
        }
    }

    pub fn with_open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn with_dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    pub fn with_restore_focus_on_close(mut self, restore_focus_on_close: bool) -> Self {
        self.restore_focus_on_close = restore_focus_on_close;
        self
    }

    /// When `true`, closing transitions enter [`PopupPresence::Exiting`] until [`Self::finish_exit`].
    pub fn with_animated_exit(mut self, animated_exit: bool) -> Self {
        self.animated_exit = animated_exit;
        self
    }

    /// Returns the current lifecycle phase (`Closed`, `Open`, or `Exiting`).
    pub const fn presence(&self) -> PopupPresence {
        if self.open {
            PopupPresence::Open
        } else if self.exiting {
            PopupPresence::Exiting
        } else {
            PopupPresence::Closed
        }
    }

    /// Returns `true` while the overlay content should remain mounted (`Open` or `Exiting`).
    pub const fn is_mounted(&self) -> bool {
        self.open || self.exiting
    }

    /// Completes an animated exit, transitioning from `Exiting` to `Closed`.
    pub fn finish_exit(&mut self) {
        self.exiting = false;
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub const fn is_open(&self) -> bool {
        self.open
    }

    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn set_disabled(&mut self, disabled: bool) {
        self.disabled = disabled;
    }

    pub const fn is_dismissible(&self) -> bool {
        self.dismissible
    }

    pub fn set_dismissible(&mut self, dismissible: bool, stack: &mut LayerStack) {
        self.dismissible = dismissible;
        if self.open {
            stack.set_dismissible(&self.id, dismissible);
        }
    }

    /// Returns `true` when this popup is open and is the top-most layer in `stack`.
    pub fn is_top(&self, stack: &LayerStack) -> bool {
        self.open && stack.is_top(&self.id)
    }

    /// Synchronizes this popup's membership in `stack` with its current `open`
    /// and `dismissible` flags.
    pub fn sync_stack(&self, stack: &mut LayerStack) {
        if self.open {
            stack.push_with_dismissible(self.id.clone(), self.dismissible);
        } else {
            stack.remove(&self.id);
        }
    }

    /// Opens the popup and pushes it onto `stack`.
    pub fn open(
        &mut self,
        stack: &mut LayerStack,
        options: ChangeOptions<OpenChangeReason>,
    ) -> bool {
        self.set_open(true, stack, options)
    }

    /// Closes the popup and removes it from `stack`.
    pub fn close(
        &mut self,
        stack: &mut LayerStack,
        options: ChangeOptions<OpenChangeReason>,
    ) -> bool {
        self.set_open(false, stack, options)
    }

    /// Toggles the popup open/closed.
    pub fn toggle(
        &mut self,
        stack: &mut LayerStack,
        options: ChangeOptions<OpenChangeReason>,
    ) -> bool {
        self.set_open(!self.open, stack, options)
    }

    /// Sets the open state, updating `stack` on change.
    pub fn set_open(
        &mut self,
        next: bool,
        stack: &mut LayerStack,
        options: ChangeOptions<OpenChangeReason>,
    ) -> bool {
        self.set_open_with(next, stack, options, |_, _| {}).accepted
    }

    /// Sets the open state, invoking `on_change(next, &mut details)` before
    /// mutating state or `stack`.
    ///
    /// Calling `details.cancel()` aborts both the state update and stack mutation.
    pub fn set_open_with(
        &mut self,
        next: bool,
        stack: &mut LayerStack,
        options: ChangeOptions<OpenChangeReason>,
        on_change: impl FnOnce(bool, &mut ChangeDetails<OpenChangeReason>),
    ) -> PopupTransition {
        if self.disabled && next {
            return PopupTransition {
                accepted: false,
                changed: false,
                open: self.open,
                restore_focus: false,
            };
        }
        if self.open == next {
            return PopupTransition {
                accepted: true,
                changed: false,
                open: self.open,
                restore_focus: false,
            };
        }

        let mut details = options.into_details(OpenChangeReason::Imperative);
        on_change(next, &mut details);
        if details.is_canceled() {
            return PopupTransition {
                accepted: false,
                changed: false,
                open: self.open,
                restore_focus: false,
            };
        }

        self.open = next;
        self.exiting = !next && self.animated_exit;
        self.sync_stack(stack);

        let restore_focus = !next && self.should_restore_focus(*details.reason());
        PopupTransition {
            accepted: true,
            changed: true,
            open: self.open,
            restore_focus,
        }
    }

    /// Handles a press-outside dismissal gesture. Only closes if this popup is
    /// dismissible and currently top-most in `stack`.
    pub fn on_press_outside(&mut self, stack: &mut LayerStack) -> bool {
        self.on_press_outside_with(stack, |_, _| {}).accepted
    }

    /// Cancellation-aware [`PopupState::on_press_outside`].
    pub fn on_press_outside_with(
        &mut self,
        stack: &mut LayerStack,
        on_change: impl FnOnce(bool, &mut ChangeDetails<OpenChangeReason>),
    ) -> PopupTransition {
        if !self.dismissible || !self.is_top(stack) {
            return PopupTransition {
                accepted: false,
                changed: false,
                open: self.open,
                restore_focus: false,
            };
        }
        self.set_open_with(
            false,
            stack,
            ChangeOptions::with_reason(OpenChangeReason::PressOutside),
            on_change,
        )
    }

    /// Handles an Escape / cancel dismissal gesture. Only closes if this popup
    /// is dismissible and currently top-most in `stack`.
    pub fn on_cancel(&mut self, stack: &mut LayerStack) -> bool {
        self.on_cancel_with(stack, |_, _| {}).accepted
    }

    /// Cancellation-aware [`PopupState::on_cancel`].
    pub fn on_cancel_with(
        &mut self,
        stack: &mut LayerStack,
        on_change: impl FnOnce(bool, &mut ChangeDetails<OpenChangeReason>),
    ) -> PopupTransition {
        if !self.dismissible || !self.is_top(stack) {
            return PopupTransition {
                accepted: false,
                changed: false,
                open: self.open,
                restore_focus: false,
            };
        }
        self.set_open_with(
            false,
            stack,
            ChangeOptions::with_reason(OpenChangeReason::EscapeKey),
            on_change,
        )
    }

    /// Returns `true` if closing for `reason` should restore focus to the trigger.
    pub const fn should_restore_focus(&self, reason: OpenChangeReason) -> bool {
        self.restore_focus_on_close && reason.should_restore_focus_on_close()
    }

    /// Removes this popup from `stack` on unmount / teardown.
    pub fn destroy(&mut self, stack: &mut LayerStack) {
        stack.remove(&self.id);
    }
}

#[path = "popup_positioning.rs"]
mod positioning;
pub use positioning::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::ChangeSource;

    #[test]
    fn nested_lifo_layers_dismiss_strictly_top_most_first() {
        let mut stack = LayerStack::new();
        let mut outer = PopupState::new("dialog-1");
        let mut inner = PopupState::new("popover-1");

        assert!(outer.open(&mut stack, ChangeOptions::default()));
        assert!(outer.is_open());
        assert!(outer.is_top(&stack));
        assert_eq!(stack.ids(), vec!["dialog-1"]);

        assert!(inner.open(&mut stack, ChangeOptions::default()));
        assert!(inner.is_open());
        assert!(inner.is_top(&stack));
        assert!(!outer.is_top(&stack));
        assert_eq!(stack.ids(), vec!["dialog-1", "popover-1"]);

        // Non-top layer ignores Escape and press-outside while nested child is open.
        assert!(!outer.on_cancel(&mut stack));
        assert!(!outer.on_press_outside(&mut stack));
        assert!(outer.is_open());
        assert!(inner.is_open());

        // First Escape dismisses ONLY top-most inner popup and requests focus restore.
        let t_inner = inner.on_cancel_with(&mut stack, |open, details| {
            assert!(!open);
            assert_eq!(*details.reason(), OpenChangeReason::EscapeKey);
            assert_eq!(details.source(), ChangeSource::Keyboard);
            assert!(details.is_dismissal());
        });
        assert!(t_inner.accepted);
        assert!(t_inner.changed);
        assert!(t_inner.restore_focus);
        assert!(!inner.is_open());
        assert!(outer.is_open());
        assert!(outer.is_top(&stack));
        assert_eq!(stack.ids(), vec!["dialog-1"]);

        // Second dismissal (press-outside) closes outer popup without restoring focus.
        let t_outer = outer.on_press_outside_with(&mut stack, |open, details| {
            assert!(!open);
            assert_eq!(*details.reason(), OpenChangeReason::PressOutside);
            assert_eq!(details.source(), ChangeSource::Pointer);
            assert!(details.is_dismissal());
        });
        assert!(t_outer.accepted);
        assert!(t_outer.changed);
        assert!(!t_outer.restore_focus);
        assert!(!outer.is_open());
        assert!(stack.is_empty());
    }

    #[test]
    fn layer_stack_promotion_non_dismissible_blocking_and_cancellation() {
        let mut stack = LayerStack::new();
        stack.push("a");
        stack.push("b");
        stack.push("a"); // Promoting "a" moves it to top.
        assert_eq!(stack.ids(), vec!["b", "a"]);
        assert!(stack.is_top("a"));

        // Canceled dismiss_top_with keeps top layer intact.
        assert!(
            stack
                .dismiss_top_with(LayerDismissReason::EscapeKey, |id, _| {
                    assert_eq!(id, "a");
                    false
                })
                .is_none()
        );
        assert_eq!(stack.ids(), vec!["b", "a"]);

        // Non-dismissible top layer blocks dismissal without falling through to "b".
        stack.push_with_dismissible("modal", false);
        assert_eq!(stack.ids(), vec!["b", "a", "modal"]);
        assert!(stack.dismiss_top(LayerDismissReason::EscapeKey).is_none());
        assert_eq!(stack.ids(), vec!["b", "a", "modal"]);

        // Removing modal unblocks top-most dismissal of "a".
        assert!(stack.remove("modal"));
        let dismissed = stack.dismiss_top(LayerDismissReason::PressOutside).unwrap();
        assert_eq!(dismissed.id, "a");
        assert_eq!(dismissed.reason, LayerDismissReason::PressOutside);
        assert_eq!(stack.ids(), vec!["b"]);
    }

    #[test]
    fn popup_disabled_non_dismissible_and_cancel_callbacks() {
        let mut stack = LayerStack::new();
        let mut popup = PopupState::new("p1").with_disabled(true);

        // Disabled popup refuses to open.
        assert!(!popup.open(&mut stack, ChangeOptions::default()));
        assert!(!popup.is_open());
        assert!(stack.is_empty());

        popup.set_disabled(false);
        // Canceled open keeps popup closed and off stack.
        let t = popup.set_open_with(
            true,
            &mut stack,
            ChangeOptions::with_reason(OpenChangeReason::TriggerPress),
            |_, d| d.cancel(),
        );
        assert!(!t.accepted);
        assert!(!t.changed);
        assert!(!popup.is_open());
        assert!(stack.is_empty());

        // Open normally, then disable: closing while disabled is still permitted.
        assert!(popup.open(&mut stack, ChangeOptions::default()));
        popup.set_disabled(true);
        assert!(popup.close(&mut stack, ChangeOptions::default()));
        assert!(!popup.is_open());
        assert!(stack.is_empty());

        // Non-dismissible popup ignores on_cancel/on_press_outside but allows close().
        popup.set_disabled(false);
        popup.set_dismissible(false, &mut stack);
        assert!(popup.open(&mut stack, ChangeOptions::default()));
        assert!(!popup.on_cancel(&mut stack));
        assert!(!popup.on_press_outside(&mut stack));
        assert!(popup.is_open());
        assert!(popup.close(
            &mut stack,
            ChangeOptions::with_reason(OpenChangeReason::Select)
        ));
        assert!(!popup.is_open());
    }

    #[test]
    fn popup_animated_exit_presence_and_finish_exit() {
        let mut stack = LayerStack::new();
        let mut popup = PopupState::new("p-anim").with_animated_exit(true);
        assert_eq!(popup.presence(), PopupPresence::Closed);
        assert!(!popup.is_mounted());

        assert!(popup.open(&mut stack, ChangeOptions::default()));
        assert_eq!(popup.presence(), PopupPresence::Open);
        assert!(popup.is_mounted());

        assert!(popup.close(&mut stack, ChangeOptions::default()));
        assert!(!popup.is_open());
        assert_eq!(popup.presence(), PopupPresence::Exiting);
        assert!(popup.is_mounted());

        popup.finish_exit();
        assert_eq!(popup.presence(), PopupPresence::Closed);
        assert!(!popup.is_mounted());

        // Re-opening cancels any active exit phase cleanly.
        assert!(popup.open(&mut stack, ChangeOptions::default()));
        assert!(popup.close(&mut stack, ChangeOptions::default()));
        assert_eq!(popup.presence(), PopupPresence::Exiting);
        assert!(popup.open(&mut stack, ChangeOptions::default()));
        assert_eq!(popup.presence(), PopupPresence::Open);
    }
}
