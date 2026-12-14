//! Inline editor trigger-character autocomplete (e.g. `/` commands, `@` mentions)
//! built on [`ListboxEngine`] and [`crate::fuzzy::fuzzy_score`].
//!
//! Detects the active trigger span at the editor cursor, filters & ranks
//! candidates via [`ListboxEngine`], navigates highlighted items, and returns
//! exact UTF-8 byte replacement ranges on accept.

use crate::listbox::{ListboxConfig, ListboxEngine, ListboxItem, ListboxMove};

/// Configuration for a single inline trigger character (e.g. `'/'` or `'@'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TriggerConfig {
    /// Character that opens autocomplete (e.g. `'/'`, `'@'`, `'#'`).
    pub trigger: char,
    /// Require the trigger to appear at index 0 or immediately after whitespace
    /// so mid-word characters like `user@example.com` do not open the menu
    /// (default: `true`).
    pub require_word_boundary: bool,
    /// Allow whitespace inside the query following the trigger (default: `false`).
    pub allow_spaces_in_query: bool,
    /// Minimum query length (in Unicode scalar values) after the trigger before
    /// opening (default: `0`).
    pub min_query_len: usize,
    /// Optional maximum query length (in Unicode scalar values) before giving up
    /// on matching an open trigger span (default: `Some(64)`).
    pub max_query_len: Option<usize>,
    /// Append a trailing space to the accepted replacement text (default: `true`).
    pub insert_trailing_space: bool,
}

impl TriggerConfig {
    /// Creates a new [`TriggerConfig`] for `trigger` with sensible defaults.
    pub fn new(trigger: char) -> Self {
        Self {
            trigger,
            require_word_boundary: true,
            allow_spaces_in_query: false,
            min_query_len: 0,
            max_query_len: Some(64),
            insert_trailing_space: true,
        }
    }

    /// Sets whether the trigger must start at index 0 or after whitespace.
    pub fn require_word_boundary(mut self, require: bool) -> Self {
        self.require_word_boundary = require;
        self
    }

    /// Sets whether whitespace characters are allowed inside the trigger query.
    pub fn allow_spaces_in_query(mut self, allow: bool) -> Self {
        self.allow_spaces_in_query = allow;
        self
    }

    /// Sets the minimum query length (in characters) before activating.
    pub fn min_query_len(mut self, len: usize) -> Self {
        self.min_query_len = len;
        self
    }

    /// Sets the optional maximum query length (in characters).
    pub fn max_query_len(mut self, len: Option<usize>) -> Self {
        self.max_query_len = len;
        self
    }

    /// Sets whether a trailing space is appended when accepting a candidate.
    pub fn insert_trailing_space(mut self, insert: bool) -> Self {
        self.insert_trailing_space = insert;
        self
    }
}

/// Active trigger span detected in editor text at the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TriggerSpan {
    /// Trigger character that started this span.
    pub trigger: char,
    /// Inclusive UTF-8 byte index of the trigger character.
    pub start: usize,
    /// Exclusive UTF-8 byte index of the cursor.
    pub end: usize,
    /// Query substring between the trigger character and cursor.
    pub query: String,
}

/// Candidate item displayed in [`TriggerAutocomplete`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AutocompleteItem<K> {
    /// Stable item key.
    pub key: K,
    /// Primary display label used for fuzzy matching and rendering.
    pub label: String,
    /// Text inserted into the editor when accepted (defaults to `label`).
    pub insert_text: String,
    /// Optional secondary description for menu rows.
    pub description: Option<String>,
    /// Extra search keywords passed to [`ListboxEngine`] fuzzy scoring.
    pub keywords: Vec<String>,
    /// Disabled items are skipped during keyboard navigation and cannot be accepted.
    pub disabled: bool,
}

impl<K> AutocompleteItem<K> {
    /// Creates a new enabled [`AutocompleteItem`] whose `insert_text` defaults to `label`.
    pub fn new(key: K, label: impl Into<String>) -> Self {
        let label = label.into();
        Self {
            key,
            insert_text: label.clone(),
            label,
            description: None,
            keywords: Vec::new(),
            disabled: false,
        }
    }

    /// Overrides the text inserted into the editor upon accept.
    pub fn insert_text(mut self, text: impl Into<String>) -> Self {
        self.insert_text = text.into();
        self
    }

    /// Sets an optional secondary description.
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Adds search keywords for fuzzy matching.
    pub fn keywords<I, S>(mut self, keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    /// Marks the item as disabled or enabled.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Result returned when an autocomplete candidate is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AutocompleteAccept<K> {
    /// Key of the accepted item.
    pub key: K,
    /// Trigger character that initiated the completion.
    pub trigger: char,
    /// Inclusive UTF-8 byte start of the range to replace (starts at the trigger char).
    pub replace_start: usize,
    /// Exclusive UTF-8 byte end of the range to replace (cursor position).
    pub replace_end: usize,
    /// Replacement string (including trailing space if configured).
    pub replacement: String,
    /// Recommended UTF-8 byte cursor position after applying the replacement.
    pub new_cursor: usize,
}

impl<K> AutocompleteAccept<K> {
    /// Applies this replacement to `text`, returning `(updated_text, new_cursor)`.
    ///
    /// Out-of-bounds or non-char-boundary ranges are clamped safely.
    pub fn apply(&self, text: &str) -> (String, usize) {
        let start = clamp_char_boundary(text, self.replace_start);
        let end = clamp_char_boundary(text, self.replace_end).max(start);
        let mut out = String::with_capacity(text.len() - (end - start) + self.replacement.len());
        out.push_str(&text[..start]);
        out.push_str(&self.replacement);
        out.push_str(&text[end..]);
        let cursor = start + self.replacement.len();
        (out, cursor)
    }
}

#[derive(Debug, Clone)]
struct TriggerSlot<K> {
    config: TriggerConfig,
    items: Vec<AutocompleteItem<K>>,
    listbox: ListboxEngine<K>,
}

impl<K: Clone + PartialEq> TriggerSlot<K> {
    fn new(config: TriggerConfig, listbox_config: ListboxConfig) -> Self {
        Self {
            config,
            items: Vec::new(),
            listbox: ListboxEngine::new(Vec::new(), listbox_config),
        }
    }

    fn set_items(&mut self, items: Vec<AutocompleteItem<K>>) {
        let lb_items: Vec<ListboxItem<K>> = items
            .iter()
            .map(|item| {
                ListboxItem::new(item.key.clone(), item.label.clone())
                    .keywords(item.keywords.iter().cloned())
                    .disabled(item.disabled)
            })
            .collect();
        self.items = items;
        self.listbox.set_items(lb_items);
    }

    fn filtered_items(&self) -> Vec<&AutocompleteItem<K>> {
        self.listbox
            .filtered_items()
            .into_iter()
            .filter_map(|lb_item| self.items.iter().find(|item| item.key == lb_item.key))
            .collect()
    }
}

/// Pure-Rust inline trigger-character autocomplete state machine.
///
/// Supports one or multiple triggers (e.g. `/` commands and `@` mentions in the
/// same text composer), fuzzy filtering via [`ListboxEngine`], keyboard
/// navigation, Escape dismissal, and exact replacement ranges on accept.
#[derive(Debug, Clone)]
pub struct TriggerAutocomplete<K> {
    slots: Vec<TriggerSlot<K>>,
    active_slot: Option<usize>,
    active_span: Option<TriggerSpan>,
    dismissed_anchor: Option<(char, usize)>,
}

impl<K: Clone + PartialEq> TriggerAutocomplete<K> {
    /// Creates a [`TriggerAutocomplete`] for a single [`TriggerConfig`].
    pub fn new(config: TriggerConfig) -> Self {
        Self::with_triggers(vec![config])
    }

    /// Creates a [`TriggerAutocomplete`] supporting multiple trigger characters.
    pub fn with_triggers(configs: Vec<TriggerConfig>) -> Self {
        let lb_cfg = ListboxConfig::default();
        let slots = configs
            .into_iter()
            .map(|cfg| TriggerSlot::new(cfg, lb_cfg))
            .collect();
        Self {
            slots,
            active_slot: None,
            active_span: None,
            dismissed_anchor: None,
        }
    }

    /// Sets the candidate items for the first/default trigger.
    pub fn set_items(&mut self, items: Vec<AutocompleteItem<K>>) {
        if let Some(slot) = self.slots.first_mut() {
            slot.set_items(items);
        }
    }

    /// Sets the candidate items for a specific `trigger` character.
    ///
    /// Returns `true` if a slot with `trigger` exists.
    pub fn set_items_for_trigger(
        &mut self,
        trigger: char,
        items: Vec<AutocompleteItem<K>>,
    ) -> bool {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.config.trigger == trigger) {
            slot.set_items(items);
            true
        } else {
            false
        }
    }

    /// Returns `true` when an autocomplete trigger span is currently active and open.
    pub const fn is_open(&self) -> bool {
        self.active_span.is_some()
    }

    /// Returns the currently active [`TriggerSpan`], if open.
    pub fn active_span(&self) -> Option<&TriggerSpan> {
        self.active_span.as_ref()
    }

    /// Inspects `text` at UTF-8 byte offset `cursor`, updating open/closed state
    /// and fuzzy-filtering candidates in the active [`ListboxEngine`].
    ///
    /// Returns the active [`TriggerSpan`] if autocomplete is open, or `None`.
    pub fn update_text(&mut self, text: &str, cursor: usize) -> Option<&TriggerSpan> {
        let safe_cursor = clamp_char_boundary(text, cursor);

        // Pick the rightmost (closest to cursor) valid trigger across all slots.
        let mut best: Option<(usize, TriggerSpan)> = None;
        for (slot_idx, slot) in self.slots.iter().enumerate() {
            if let Some(span) = detect_trigger_span(text, safe_cursor, slot.config) {
                let replace = match &best {
                    None => true,
                    Some((_, prev)) => span.start > prev.start,
                };
                if replace {
                    best = Some((slot_idx, span));
                }
            }
        }

        let Some((slot_idx, span)) = best else {
            self.active_slot = None;
            self.active_span = None;
            self.dismissed_anchor = None;
            return None;
        };

        if self.dismissed_anchor == Some((span.trigger, span.start)) {
            self.active_slot = None;
            self.active_span = None;
            return None;
        }
        self.dismissed_anchor = None;

        let query_changed = self.active_slot != Some(slot_idx)
            || self
                .active_span
                .as_ref()
                .is_none_or(|prev| prev.query != span.query || prev.start != span.start);

        self.active_slot = Some(slot_idx);
        if query_changed {
            self.slots[slot_idx].listbox.set_query(span.query.clone());
        }
        self.active_span = Some(span);
        self.active_span.as_ref()
    }

    /// Returns the filtered and fuzzy-ranked candidate items for the active trigger.
    pub fn filtered_items(&self) -> Vec<&AutocompleteItem<K>> {
        let Some(slot_idx) = self.active_slot else {
            return Vec::new();
        };
        self.slots[slot_idx].filtered_items()
    }

    /// Returns the currently highlighted candidate key, if any.
    pub fn highlighted(&self) -> Option<&K> {
        let slot_idx = self.active_slot?;
        self.slots[slot_idx].listbox.highlighted()
    }

    /// Explicitly sets the highlighted candidate key (e.g. on pointer hover).
    pub fn set_highlighted(&mut self, key: Option<K>) -> bool {
        let Some(slot_idx) = self.active_slot else {
            return false;
        };
        self.slots[slot_idx].listbox.set_highlighted(key)
    }

    /// Navigates the highlighted candidate using [`ListboxMove`], skipping disabled items.
    pub fn navigate(&mut self, cmd: ListboxMove) -> Option<&K> {
        let slot_idx = self.active_slot?;
        self.slots[slot_idx].listbox.navigate(cmd)
    }

    /// Accepts the currently highlighted candidate, closing the popup and returning
    /// the replacement range & text.
    pub fn accept(&mut self) -> Option<AutocompleteAccept<K>> {
        let key = self.highlighted()?.clone();
        self.accept_key(&key)
    }

    /// Accepts a specific candidate by `key` (e.g. on pointer click), closing the
    /// popup and returning the replacement range & text.
    pub fn accept_key(&mut self, key: &K) -> Option<AutocompleteAccept<K>> {
        let slot_idx = self.active_slot?;
        let span = self.active_span.as_ref()?;
        let slot = &self.slots[slot_idx];
        let item = slot
            .filtered_items()
            .into_iter()
            .find(|item| !item.disabled && &item.key == key)?;

        let mut replacement = item.insert_text.clone();
        if slot.config.insert_trailing_space && !replacement.ends_with(' ') {
            replacement.push(' ');
        }
        let new_cursor = span.start + replacement.len();
        let accepted = AutocompleteAccept {
            key: item.key.clone(),
            trigger: span.trigger,
            replace_start: span.start,
            replace_end: span.end,
            replacement,
            new_cursor,
        };

        self.active_slot = None;
        self.active_span = None;
        self.dismissed_anchor = None;
        Some(accepted)
    }

    /// Dismisses the popup for the current trigger span (e.g. on Escape) so it
    /// remains closed while editing that same span until the cursor leaves it.
    pub fn dismiss(&mut self) {
        if let Some(span) = self.active_span.take() {
            self.dismissed_anchor = Some((span.trigger, span.start));
        }
        self.active_slot = None;
    }

    /// Clears all active and dismissed state.
    pub fn reset(&mut self) {
        self.active_slot = None;
        self.active_span = None;
        self.dismissed_anchor = None;
    }
}

fn clamp_char_boundary(text: &str, offset: usize) -> usize {
    let mut pos = offset.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn detect_trigger_span(text: &str, cursor: usize, config: TriggerConfig) -> Option<TriggerSpan> {
    let prefix = &text[..cursor];
    let mut query_chars = 0usize;

    for (idx, ch) in prefix.char_indices().rev() {
        if ch == config.trigger {
            if config.require_word_boundary && idx > 0 {
                let prev_char = prefix[..idx].chars().next_back();
                if let Some(prev) = prev_char
                    && !prev.is_whitespace()
                {
                    return None;
                }
            }
            if query_chars < config.min_query_len {
                return None;
            }
            if let Some(max_len) = config.max_query_len
                && query_chars > max_len
            {
                return None;
            }
            let query_start = idx + ch.len_utf8();
            return Some(TriggerSpan {
                trigger: ch,
                start: idx,
                end: cursor,
                query: prefix[query_start..].to_string(),
            });
        }

        if !config.allow_spaces_in_query && ch.is_whitespace() {
            return None;
        }
        query_chars += 1;
        if let Some(max_len) = config.max_query_len
            && query_chars > max_len
        {
            return None;
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_command_detection_filtering_navigation_and_accept() {
        let mut ac = TriggerAutocomplete::new(TriggerConfig::new('/'));
        ac.set_items(vec![
            AutocompleteItem::new("clear", "clear").insert_text("/clear"),
            AutocompleteItem::new("compact", "compact")
                .insert_text("/compact")
                .keywords(["summarize"]),
            AutocompleteItem::new("help", "help")
                .insert_text("/help")
                .disabled(true),
        ]);

        let text = "Please /co";
        let span = ac.update_text(text, text.len()).expect("active span");
        assert_eq!(span.trigger, '/');
        assert_eq!(span.start, 7);
        assert_eq!(span.end, 10);
        assert_eq!(span.query, "co");

        let filtered: Vec<&str> = ac.filtered_items().into_iter().map(|i| i.key).collect();
        assert_eq!(filtered, vec!["compact"]);
        assert_eq!(ac.highlighted(), Some(&"compact"));

        let accepted = ac.accept().expect("accept");
        assert_eq!(accepted.replace_start, 7);
        assert_eq!(accepted.replace_end, 10);
        assert_eq!(accepted.replacement, "/compact ");
        let (updated, new_cursor) = accepted.apply(text);
        assert_eq!(updated, "Please /compact ");
        assert_eq!(new_cursor, updated.len());
        assert!(!ac.is_open());
    }

    #[test]
    fn word_boundary_prevents_email_trigger_and_supports_multi_trigger() {
        let mut ac = TriggerAutocomplete::with_triggers(vec![
            TriggerConfig::new('/'),
            TriggerConfig::new('@'),
        ]);
        ac.set_items_for_trigger(
            '@',
            vec![
                AutocompleteItem::new("alice", "Alice Chen").insert_text("@alice"),
                AutocompleteItem::new("bob", "Bob Lin").insert_text("@bob"),
            ],
        );

        // Email address should not trigger '@'
        assert!(ac.update_text("mail user@ali", 13).is_none());
        assert!(!ac.is_open());

        // Whitespace-preceded '@' opens mentions
        let text = "Ask @al about it";
        let span = ac.update_text(text, 7).expect("mention span");
        assert_eq!(span.trigger, '@');
        assert_eq!(span.start, 4);
        assert_eq!(span.end, 7);
        assert_eq!(span.query, "al");

        let accepted = ac.accept().expect("accept mention");
        let (updated, cursor) = accepted.apply(text);
        assert_eq!(updated, "Ask @alice  about it");
        assert_eq!(cursor, 11);
    }

    #[test]
    fn dismiss_suppresses_current_span_until_cursor_leaves() {
        let mut ac = TriggerAutocomplete::new(TriggerConfig::new('/'));
        ac.set_items(vec![
            AutocompleteItem::new("a", "alpha"),
            AutocompleteItem::new("b", "beta"),
        ]);

        assert!(ac.update_text("/a", 2).is_some());
        ac.dismiss();
        assert!(!ac.is_open());

        // Continuing to type in the same span stays dismissed
        assert!(ac.update_text("/al", 3).is_none());

        // Typing a space clears the span; a new trigger re-opens
        assert!(ac.update_text("/al ", 4).is_none());
        assert!(ac.update_text("/al /b", 6).is_some());
        assert_eq!(ac.navigate(ListboxMove::First), Some(&"b"));
    }

    #[test]
    fn handles_unicode_and_non_boundary_cursor_safely() {
        let mut ac = TriggerAutocomplete::new(TriggerConfig::new('@'));
        ac.set_items(vec![
            AutocompleteItem::new("cafe", "Café").insert_text("@cafe"),
        ]);

        let text = "你好 @caf";
        // Mid-UTF-8 byte offset should not panic
        let _ = ac.update_text(text, 1);
        let span = ac.update_text(text, text.len()).expect("unicode span");
        assert_eq!(span.query, "caf");
        let accepted = ac.accept().expect("accept");
        let (updated, _) = accepted.apply(text);
        assert_eq!(updated, "你好 @cafe ");
    }
}
