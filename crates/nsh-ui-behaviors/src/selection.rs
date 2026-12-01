//! Single and multiple selection state machine with Shift-range anchor tracking
//! and cancellation-safe updates.
//!
//! Mirrors `src/behaviors/selection.ts` from the TSX implementation of `nsh-ui-sdk`.

use std::collections::HashSet;
use std::hash::Hash;

use crate::details::{ChangeDetails, ChangeSource};

/// Selection cardinality mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum SelectionMode {
    #[default]
    Single,
    Multiple,
}

/// Options controlling range selection in [`SelectionModel::extend`] and
/// [`SelectionModel::extend_with`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtendOptions<K> {
    /// Fallback starting key if no valid anchor is currently set.
    pub from: Option<K>,
    /// When `true`, unions the computed range with the anchor's base selection
    /// instead of replacing it.
    pub additive: bool,
}

impl<K> Default for ExtendOptions<K> {
    fn default() -> Self {
        Self {
            from: None,
            additive: false,
        }
    }
}

impl<K> ExtendOptions<K> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from(mut self, key: K) -> Self {
        self.from = Some(key);
        self
    }

    pub fn additive(mut self, additive: bool) -> Self {
        self.additive = additive;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SelectionAnchor<K> {
    key: K,
    base: Vec<K>,
}

fn same_members<K: Eq + Hash>(a: &[K], b: &[K]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let set: HashSet<&K> = b.iter().collect();
    a.iter().all(|item| set.contains(item))
}

fn dedup_preserve_order<K: Eq + Hash>(keys: impl IntoIterator<Item = K>) -> Vec<K> {
    let mut out = Vec::new();
    for key in keys {
        if !out.contains(&key) {
            out.push(key);
        }
    }
    out
}

/// Single and multiple selection state machine with Shift-range anchor tracking
/// and cancellation-safe updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionModel<K = String> {
    mode: SelectionMode,
    selected: Vec<K>,
    anchor: Option<SelectionAnchor<K>>,
}

impl<K> Default for SelectionModel<K> {
    fn default() -> Self {
        Self::new(SelectionMode::Single)
    }
}

impl<K> SelectionModel<K> {
    /// Creates an empty selection model in the given [`SelectionMode`].
    pub fn new(mode: SelectionMode) -> Self {
        Self {
            mode,
            selected: Vec::new(),
            anchor: None,
        }
    }

    /// Creates an empty single-selection model.
    pub fn single() -> Self {
        Self::new(SelectionMode::Single)
    }

    /// Creates an empty multi-selection model.
    pub fn multiple() -> Self {
        Self::new(SelectionMode::Multiple)
    }

    /// Returns the active [`SelectionMode`].
    pub const fn mode(&self) -> SelectionMode {
        self.mode
    }

    /// Updates the active [`SelectionMode`].
    pub fn set_mode(&mut self, mode: SelectionMode) {
        self.mode = mode;
    }

    /// Returns `true` when in [`SelectionMode::Multiple`].
    pub const fn is_multiple(&self) -> bool {
        matches!(self.mode, SelectionMode::Multiple)
    }

    /// Returns the currently selected keys in insertion order.
    pub fn selected(&self) -> &[K] {
        &self.selected
    }

    /// Returns the current Shift-range anchor key, if any.
    pub fn anchor(&self) -> Option<&K> {
        self.anchor.as_ref().map(|a| &a.key)
    }

    /// Clears the stored Shift-range anchor.
    pub fn reset_anchor(&mut self) {
        self.anchor = None;
    }
}

impl<K: Clone + Eq + Hash> SelectionModel<K> {
    /// Creates a selection model initialized with `keys` (deduplicated in order).
    pub fn with_selected(mode: SelectionMode, keys: impl IntoIterator<Item = K>) -> Self {
        Self {
            mode,
            selected: dedup_preserve_order(keys),
            anchor: None,
        }
    }

    /// Replaces the stored selected keys directly (for controlled synchronization).
    pub fn set_selected(&mut self, keys: impl IntoIterator<Item = K>) {
        self.selected = dedup_preserve_order(keys);
    }

    /// Returns `true` if `key` is currently selected.
    pub fn is_selected(&self, key: &K) -> bool {
        self.selected.contains(key)
    }

    /// Explicitly sets (or clears) the range selection anchor, snapshotting the
    /// current selection as the anchor's base.
    pub fn set_anchor(&mut self, key: Option<K>) {
        self.anchor = key.map(|k| SelectionAnchor {
            key: k,
            base: self.selected.clone(),
        });
    }

    /// Replaces the selection with `[key]`.
    pub fn replace(&mut self, key: K) -> bool {
        let mut details = ChangeDetails::new("imperative", ChangeSource::Programmatic);
        self.replace_with(key, |_| true, &mut details, |_, _| {})
    }

    /// Replaces the selection with `[key]`, honoring `selectable` and allowing
    /// `on_change` to abort the write via `details.cancel()`.
    ///
    /// On cancellation, neither `selected` nor `anchor` is mutated.
    pub fn replace_with<R>(
        &mut self,
        key: K,
        selectable: impl Fn(&K) -> bool,
        details: &mut ChangeDetails<R>,
        on_change: impl FnOnce(&[K], &mut ChangeDetails<R>),
    ) -> bool {
        if !selectable(&key) {
            return false;
        }
        if self.selected.len() == 1 && self.selected[0] == key {
            self.anchor = Some(SelectionAnchor {
                key: key.clone(),
                base: vec![key],
            });
            return true;
        }
        let next = vec![key.clone()];
        on_change(&next, details);
        if details.is_canceled() {
            return false;
        }
        self.selected = next.clone();
        self.anchor = Some(SelectionAnchor { key, base: next });
        true
    }

    /// Toggles `key` in the selection (deselecting in single mode if already
    /// selected, or adding/removing in multiple mode).
    pub fn toggle(&mut self, key: K) -> bool {
        let mut details = ChangeDetails::new("imperative", ChangeSource::Programmatic);
        self.toggle_with(key, |_| true, &mut details, |_, _| {})
    }

    /// Toggles `key`, honoring `selectable` and cancellation via `details.cancel()`.
    ///
    /// On cancellation, neither `selected` nor `anchor` is mutated.
    pub fn toggle_with<R>(
        &mut self,
        key: K,
        selectable: impl Fn(&K) -> bool,
        details: &mut ChangeDetails<R>,
        on_change: impl FnOnce(&[K], &mut ChangeDetails<R>),
    ) -> bool {
        if !selectable(&key) {
            return false;
        }
        if !self.is_multiple() {
            if self.selected.contains(&key) {
                let next: Vec<K> = Vec::new();
                on_change(&next, details);
                if details.is_canceled() {
                    return false;
                }
                self.selected = next;
                self.anchor = None;
                return true;
            }
            return self.replace_with(key, selectable, details, on_change);
        }

        let next: Vec<K> = if self.selected.contains(&key) {
            self.selected
                .iter()
                .filter(|k| *k != &key)
                .cloned()
                .collect()
        } else {
            let mut v = self.selected.clone();
            v.push(key.clone());
            v
        };
        on_change(&next, details);
        if details.is_canceled() {
            return false;
        }
        self.selected = next.clone();
        self.anchor = Some(SelectionAnchor { key, base: next });
        true
    }

    /// Selects `key` using the active mode (`toggle` in multiple mode, `replace`
    /// in single mode).
    pub fn select(&mut self, key: K) -> bool {
        if self.is_multiple() {
            self.toggle(key)
        } else {
            self.replace(key)
        }
    }

    /// Selects `key` using the active mode, honoring `selectable` and cancellation.
    pub fn select_with<R>(
        &mut self,
        key: K,
        selectable: impl Fn(&K) -> bool,
        details: &mut ChangeDetails<R>,
        on_change: impl FnOnce(&[K], &mut ChangeDetails<R>),
    ) -> bool {
        if self.is_multiple() {
            self.toggle_with(key, selectable, details, on_change)
        } else {
            self.replace_with(key, selectable, details, on_change)
        }
    }

    /// Extends the selection from the current anchor (or `options.from` / `to`)
    /// through `to` within `order`, skipping items where `selectable` returns `false`.
    ///
    /// In single-selection mode, delegates to [`SelectionModel::replace_with`].
    pub fn extend(
        &mut self,
        to: K,
        order: &[K],
        selectable: impl Fn(&K) -> bool,
        options: ExtendOptions<K>,
    ) -> bool {
        let mut details = ChangeDetails::new("imperative", ChangeSource::Programmatic);
        self.extend_with(to, order, selectable, options, &mut details, |_, _| {})
    }

    /// Cancellation-safe range extension matching `SelectionModel::extend` in TSX.
    ///
    /// On cancellation or when `to` is absent from `order`, neither `selected`
    /// nor `anchor` is mutated.
    pub fn extend_with<R>(
        &mut self,
        to: K,
        order: &[K],
        selectable: impl Fn(&K) -> bool,
        options: ExtendOptions<K>,
        details: &mut ChangeDetails<R>,
        on_change: impl FnOnce(&[K], &mut ChangeDetails<R>),
    ) -> bool {
        if !self.is_multiple() {
            return self.replace_with(to, selectable, details, on_change);
        }

        let end_index = match order.iter().position(|k| k == &to) {
            Some(idx) => idx,
            None => return false,
        };

        let candidate_anchor = match &self.anchor {
            Some(existing) if order.contains(&existing.key) => existing.clone(),
            _ => {
                let start = match options.from {
                    Some(from_key) if order.contains(&from_key) => from_key,
                    _ => to,
                };
                SelectionAnchor {
                    key: start,
                    base: self.selected.clone(),
                }
            }
        };

        let start_index = match order.iter().position(|k| k == &candidate_anchor.key) {
            Some(idx) => idx,
            None => return false,
        };

        let lo = start_index.min(end_index);
        let hi = start_index.max(end_index);

        let mut next: Vec<K> = Vec::new();
        let mut seen: HashSet<K> = HashSet::new();
        if options.additive {
            for k in &candidate_anchor.base {
                if seen.insert(k.clone()) {
                    next.push(k.clone());
                }
            }
        }
        for k in &order[lo..=hi] {
            if selectable(k) && seen.insert(k.clone()) {
                next.push(k.clone());
            }
        }

        if same_members(&next, &self.selected) {
            self.anchor = Some(candidate_anchor);
            return true;
        }

        on_change(&next, details);
        if details.is_canceled() {
            return false;
        }

        self.selected = next;
        self.anchor = Some(candidate_anchor);
        true
    }

    /// Toggles between selecting all eligible items in `order` and clearing the
    /// selection. Returns `false` in single-selection mode.
    pub fn toggle_all(&mut self, order: &[K], selectable: impl Fn(&K) -> bool) -> bool {
        let mut details = ChangeDetails::new("imperative", ChangeSource::Programmatic);
        self.toggle_all_with(order, selectable, &mut details, |_, _| {})
    }

    /// Cancellation-safe `toggle_all`.
    pub fn toggle_all_with<R>(
        &mut self,
        order: &[K],
        selectable: impl Fn(&K) -> bool,
        details: &mut ChangeDetails<R>,
        on_change: impl FnOnce(&[K], &mut ChangeDetails<R>),
    ) -> bool {
        if !self.is_multiple() {
            return false;
        }
        let eligible: Vec<K> = order.iter().filter(|k| selectable(k)).cloned().collect();
        let all_selected =
            !eligible.is_empty() && eligible.iter().all(|k| self.selected.contains(k));
        let next = if all_selected { Vec::new() } else { eligible };

        if same_members(&next, &self.selected) {
            return true;
        }
        on_change(&next, details);
        if details.is_canceled() {
            return false;
        }
        self.selected = next;
        true
    }

    /// Clears all selected keys and resets the anchor.
    pub fn clear(&mut self) -> bool {
        let mut details = ChangeDetails::new("imperative", ChangeSource::Programmatic);
        self.clear_with(&mut details, |_, _| {})
    }

    /// Cancellation-safe `clear`. On cancellation, `selected` and `anchor` remain
    /// untouched.
    pub fn clear_with<R>(
        &mut self,
        details: &mut ChangeDetails<R>,
        on_change: impl FnOnce(&[K], &mut ChangeDetails<R>),
    ) -> bool {
        if self.selected.is_empty() {
            return true;
        }
        let next: Vec<K> = Vec::new();
        on_change(&next, details);
        if details.is_canceled() {
            return false;
        }
        self.selected = next;
        self.anchor = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_and_multiple_mode_transitions() {
        let order = ["a", "b", "c", "d"];
        let selectable = |k: &&str| *k != "c";

        let mut sel = SelectionModel::multiple();
        assert!(sel.replace("a"));
        assert_eq!(sel.selected(), &["a"]);
        assert_eq!(sel.anchor(), Some(&"a"));

        // Shift-range extend from anchor "a" to "d" skips disabled "c".
        assert!(sel.extend("d", &order, selectable, ExtendOptions::default()));
        assert_eq!(sel.selected(), &["a", "b", "d"]);
        assert_eq!(sel.anchor(), Some(&"a"));

        // toggle_all clears because all eligible items are selected.
        assert!(sel.toggle_all(&order, selectable));
        assert!(sel.selected().is_empty());

        // toggle_all again selects all eligible items.
        assert!(sel.toggle_all(&order, selectable));
        assert_eq!(sel.selected(), &["a", "b", "d"]);

        // Switch to single mode: select replaces instead of toggling.
        sel.set_mode(SelectionMode::Single);
        assert!(sel.select("b"));
        assert_eq!(sel.selected(), &["b"]);
        assert!(sel.is_selected(&"b"));

        // toggle_all is rejected in single mode.
        assert!(!sel.toggle_all(&order, selectable));
        assert_eq!(sel.selected(), &["b"]);

        // Toggling the already-selected item in single mode deselects it.
        assert!(sel.toggle("b"));
        assert!(sel.selected().is_empty());
        assert_eq!(sel.anchor(), None);
    }

    #[test]
    fn disabled_items_are_skipped_in_replace_toggle_and_extend() {
        let order = ["a", "b", "c", "d"];
        let selectable = |k: &&str| *k != "c";

        let mut sel = SelectionModel::multiple();
        let mut d = ChangeDetails::new("item-press", ChangeSource::Pointer);
        assert!(!sel.replace_with("c", selectable, &mut d, |_, _| panic!("should not fire")));
        assert!(sel.selected().is_empty());
        assert_eq!(sel.anchor(), None);

        assert!(!sel.toggle_with("c", selectable, &mut d, |_, _| panic!("should not fire")));
        assert!(sel.selected().is_empty());

        // Single-mode extend onto disabled item also fails cleanly.
        sel.set_mode(SelectionMode::Single);
        assert!(!sel.extend("c", &order, selectable, ExtendOptions::default()));
        assert!(sel.selected().is_empty());
    }

    #[test]
    fn cancellation_preserves_selection_and_anchor() {
        let order = ["a", "b", "c", "d"];
        let selectable = |k: &&str| *k != "c";

        let mut sel = SelectionModel::multiple();
        assert!(sel.replace("a"));
        assert_eq!(sel.anchor(), Some(&"a"));

        // Cancel toggle on "b": selection and anchor stay at "a".
        let mut d = ChangeDetails::new("item-press", ChangeSource::Pointer);
        let ok = sel.toggle_with("b", selectable, &mut d, |_next, details| {
            details.cancel();
        });
        assert!(!ok);
        assert!(d.is_canceled());
        assert_eq!(sel.selected(), &["a"]);
        assert_eq!(sel.anchor(), Some(&"a"));

        // Cancel clear: selection and anchor stay intact.
        let mut d2 = ChangeDetails::new("escape-key", ChangeSource::Keyboard);
        let ok2 = sel.clear_with(&mut d2, |_, details| details.cancel());
        assert!(!ok2);
        assert_eq!(sel.selected(), &["a"]);
        assert_eq!(sel.anchor(), Some(&"a"));

        // Cancel extend when no anchor was set: anchor must remain None!
        sel.reset_anchor();
        let mut d3 = ChangeDetails::new("item-press", ChangeSource::Pointer);
        let ok3 = sel.extend_with(
            "d",
            &order,
            selectable,
            ExtendOptions::new().from("b"),
            &mut d3,
            |_, details| details.cancel(),
        );
        assert!(!ok3);
        assert_eq!(sel.selected(), &["a"]);
        assert_eq!(sel.anchor(), None);
    }

    #[test]
    fn additive_and_reverse_range_extension_and_stale_anchor_recovery() {
        let order = ["a", "b", "c", "d", "e"];
        let selectable = |k: &&str| *k != "d";

        let mut sel = SelectionModel::multiple();
        assert!(sel.toggle("a"));
        assert!(sel.toggle("e"));
        // Anchor is now "e" with base ["a", "e"].

        // Reverse non-additive extend from "e" back to "c" (skips "d").
        assert!(sel.extend("c", &order, selectable, ExtendOptions::default()));
        assert_eq!(sel.selected(), &["c", "e"]);

        // Additive extend from anchor "e" to "c" preserves anchor's base ["a", "e"].
        assert!(sel.extend("c", &order, selectable, ExtendOptions::new().additive(true)));
        assert_eq!(sel.selected(), &["a", "e", "c"]);

        // If anchor key disappears from `order`, falls back to `options.from`.
        let new_order = ["a", "b", "c"];
        assert!(sel.extend("c", &new_order, |_| true, ExtendOptions::new().from("b")));
        assert_eq!(sel.anchor(), Some(&"b"));
        assert_eq!(sel.selected(), &["b", "c"]);

        // Extend to a key not in order fails without corrupting state.
        assert!(!sel.extend("missing", &new_order, |_| true, ExtendOptions::default()));
        assert_eq!(sel.selected(), &["b", "c"]);
    }
}
