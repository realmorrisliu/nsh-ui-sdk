//! Bounded undo/redo snapshot history stack.

use std::collections::VecDeque;

/// Default maximum number of past snapshots retained by [`UndoStack::default`].
pub const DEFAULT_MAX_HISTORY: usize = 100;

/// Bounded undo/redo history stack tracking a current snapshot together with
/// past (undo) and future (redo) timelines.
///
/// # Example
/// ```
/// use nsh_ui_behaviors::UndoStack;
///
/// let mut history = UndoStack::with_initial("v1", 10);
/// history.push("v2");
/// history.push("v3");
///
/// assert_eq!(history.undo(), Some(&"v2"));
/// assert_eq!(history.undo(), Some(&"v1"));
/// assert_eq!(history.undo(), None);
/// assert_eq!(history.redo(), Some(&"v2"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UndoStack<T> {
    max_history: usize,
    past: VecDeque<T>,
    current: Option<T>,
    future: Vec<T>,
}

impl<T> Default for UndoStack<T> {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_HISTORY)
    }
}

impl<T> UndoStack<T> {
    /// Creates an empty [`UndoStack`] that retains up to `max_history` undo steps.
    pub fn new(max_history: usize) -> Self {
        Self {
            max_history,
            past: VecDeque::new(),
            current: None,
            future: Vec::new(),
        }
    }

    /// Creates an [`UndoStack`] initialized with `initial` as the current state.
    pub fn with_initial(initial: T, max_history: usize) -> Self {
        Self {
            max_history,
            past: VecDeque::new(),
            current: Some(initial),
            future: Vec::new(),
        }
    }

    /// Returns the current state, if any.
    pub fn current(&self) -> Option<&T> {
        self.current.as_ref()
    }

    /// Records a new state, moving the previous current state onto the undo
    /// history (evicting the oldest entry if `max_history` is exceeded) and
    /// discarding any redo branch.
    pub fn push(&mut self, state: T) {
        self.future.clear();
        if let Some(prev) = self.current.replace(state)
            && self.max_history > 0
        {
            while self.past.len() >= self.max_history {
                self.past.pop_front();
            }
            self.past.push_back(prev);
        }
    }

    /// Records `state` only if it differs from [`UndoStack::current`].
    ///
    /// Returns `true` if `state` was pushed, or `false` if it matched the
    /// current state and was ignored.
    pub fn push_if_changed(&mut self, state: T) -> bool
    where
        T: PartialEq,
    {
        if self.current.as_ref() == Some(&state) {
            return false;
        }
        self.push(state);
        true
    }

    /// Steps backward one snapshot, moving the current state onto the redo stack.
    ///
    /// Returns the newly restored current state, or `None` if no undo history
    /// exists.
    pub fn undo(&mut self) -> Option<&T> {
        let prev = self.past.pop_back()?;
        if let Some(cur) = self.current.replace(prev) {
            self.future.push(cur);
        }
        self.current.as_ref()
    }

    /// Steps forward one snapshot from the redo stack, moving the current state
    /// back onto the undo stack.
    ///
    /// Returns the newly restored current state, or `None` if no redo history
    /// exists.
    pub fn redo(&mut self) -> Option<&T> {
        let next = self.future.pop()?;
        if let Some(cur) = self.current.replace(next)
            && self.max_history > 0
        {
            while self.past.len() >= self.max_history {
                self.past.pop_front();
            }
            self.past.push_back(cur);
        }
        self.current.as_ref()
    }

    /// Clears the current state as well as all undo and redo history.
    pub fn clear(&mut self) {
        self.past.clear();
        self.current = None;
        self.future.clear();
    }

    /// Clears undo and redo history while preserving [`UndoStack::current`].
    pub fn clear_history(&mut self) {
        self.past.clear();
        self.future.clear();
    }

    /// Returns `true` if [`UndoStack::undo`] can step backward.
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    /// Returns `true` if [`UndoStack::redo`] can step forward.
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Number of available undo steps.
    pub fn undo_len(&self) -> usize {
        self.past.len()
    }

    /// Number of available redo steps.
    pub fn redo_len(&self) -> usize {
        self.future.len()
    }

    /// Maximum number of undo steps retained.
    pub const fn max_history(&self) -> usize {
        self.max_history
    }

    /// Updates the maximum undo history bound, immediately evicting the oldest
    /// entries if the current undo history exceeds `max_history`.
    pub fn set_max_history(&mut self, max_history: usize) {
        self.max_history = max_history;
        while self.past.len() > max_history {
            self.past.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_undo_redo_and_branch_invalidation() {
        let mut stack = UndoStack::new(10);
        assert_eq!(stack.current(), None);
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());

        stack.push("v1");
        assert_eq!(stack.current(), Some(&"v1"));
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());

        stack.push("v2");
        stack.push("v3");
        assert_eq!(stack.current(), Some(&"v3"));
        assert!(stack.can_undo());
        assert_eq!(stack.undo_len(), 2);

        assert_eq!(stack.undo(), Some(&"v2"));
        assert!(stack.can_undo());
        assert!(stack.can_redo());
        assert_eq!(stack.redo_len(), 1);

        assert_eq!(stack.undo(), Some(&"v1"));
        assert!(!stack.can_undo());
        assert!(stack.can_redo());
        assert_eq!(stack.undo(), None);
        assert_eq!(stack.current(), Some(&"v1"));

        assert_eq!(stack.redo(), Some(&"v2"));
        assert_eq!(stack.current(), Some(&"v2"));

        // Pushing a new branch clears the redo stack ("v3" is discarded).
        stack.push("v2-alt");
        assert!(!stack.can_redo());
        assert_eq!(stack.redo(), None);
        assert_eq!(stack.current(), Some(&"v2-alt"));
        assert_eq!(stack.undo(), Some(&"v2"));
    }

    #[test]
    fn bounded_history_evicts_oldest_entries_and_supports_zero_bound() {
        let mut stack = UndoStack::with_initial(0, 3);
        for v in 1..=5 {
            stack.push(v);
        }
        // Past should retain only [2, 3, 4], with current = 5.
        assert_eq!(stack.current(), Some(&5));
        assert_eq!(stack.undo_len(), 3);
        assert_eq!(stack.undo(), Some(&4));
        assert_eq!(stack.undo(), Some(&3));
        assert_eq!(stack.undo(), Some(&2));
        assert_eq!(stack.undo(), None);

        // Shrinking max_history trims oldest undo entries.
        assert_eq!(stack.redo(), Some(&3));
        assert_eq!(stack.redo(), Some(&4));
        assert_eq!(stack.undo_len(), 2);
        stack.set_max_history(1);
        assert_eq!(stack.undo_len(), 1);
        assert_eq!(stack.undo(), Some(&3));
        assert_eq!(stack.undo(), None);

        // Zero-bounded stack retains no past history.
        let mut zero = UndoStack::new(0);
        zero.push("a");
        zero.push("b");
        assert_eq!(zero.current(), Some(&"b"));
        assert!(!zero.can_undo());
        assert_eq!(zero.undo(), None);
    }

    #[test]
    fn clear_clear_history_and_push_if_changed() {
        let mut stack = UndoStack::with_initial("same", 5);
        assert!(!stack.push_if_changed("same"));
        assert!(!stack.can_undo());

        assert!(stack.push_if_changed("next"));
        assert!(stack.can_undo());

        stack.clear_history();
        assert_eq!(stack.current(), Some(&"next"));
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());

        stack.push("final");
        stack.clear();
        assert_eq!(stack.current(), None);
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());
    }
}
