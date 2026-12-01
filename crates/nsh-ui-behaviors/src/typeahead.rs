//! Buffered keyboard typeahead matching for menus, listboxes, and comboboxes.
//!
//! Mirrors `src/behaviors/typeahead.ts` from the TSX implementation of `nsh-ui-sdk`,
//! using injectable [`Duration`] and [`Instant`] so timeouts are deterministic
//! and tests never need to sleep.

use std::time::{Duration, Instant};

/// Default buffer reset timeout matching `src/behaviors/typeahead.ts` (500 ms).
pub const DEFAULT_TYPEAHEAD_TIMEOUT: Duration = Duration::from_millis(500);

/// Candidate item searchable by [`Typeahead`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TypeaheadItem<K = String> {
    pub key: K,
    pub label: String,
    pub disabled: bool,
}

impl<K> TypeaheadItem<K> {
    /// Creates an enabled typeahead item.
    pub fn new(key: K, label: impl Into<String>) -> Self {
        Self {
            key,
            label: label.into(),
            disabled: false,
        }
    }

    /// Marks whether this item is disabled (skipped during matching).
    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Returns `true` if `ch` is a non-whitespace character eligible for typeahead.
pub fn is_typeahead_char(ch: char) -> bool {
    !ch.is_whitespace() && !ch.is_control()
}

/// Returns `true` if a key string with the given modifier state should feed
/// typeahead (single non-whitespace character with no Ctrl/Meta/Alt modifiers).
pub fn is_typeahead_key(key: &str, ctrl: bool, meta: bool, alt: bool) -> bool {
    if ctrl || meta || alt {
        return false;
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) => is_typeahead_char(ch),
        _ => false,
    }
}

/// Buffered keyboard typeahead state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typeahead {
    timeout: Duration,
    buffer: String,
    last_input: Option<Instant>,
}

impl Default for Typeahead {
    fn default() -> Self {
        Self::new()
    }
}

impl Typeahead {
    /// Creates a [`Typeahead`] with [`DEFAULT_TYPEAHEAD_TIMEOUT`] (500 ms).
    pub fn new() -> Self {
        Self::with_timeout(DEFAULT_TYPEAHEAD_TIMEOUT)
    }

    /// Creates a [`Typeahead`] with a custom reset `timeout`.
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            timeout,
            buffer: String::new(),
            last_input: None,
        }
    }

    /// Returns the configured buffer reset timeout.
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Updates the buffer reset timeout.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// Returns the currently accumulated query buffer.
    pub fn buffer(&self) -> &str {
        &self.buffer
    }

    /// Clears the accumulated query buffer and timestamp.
    pub fn reset(&mut self) {
        self.buffer.clear();
        self.last_input = None;
    }

    /// Feeds a key press using [`Instant::now()`] and returns the matched item's
    /// key, if any.
    pub fn push_key<'a, K: PartialEq>(
        &mut self,
        key: &str,
        items: &'a [TypeaheadItem<K>],
        active_key: Option<&K>,
    ) -> Option<&'a K> {
        self.push_key_at(key, Instant::now(), items, active_key)
    }

    /// Feeds a key press at an explicit timestamp `now`, resetting the buffer
    /// first if at least `timeout` has elapsed since the previous keystroke.
    pub fn push_key_at<'a, K: PartialEq>(
        &mut self,
        key: &str,
        now: Instant,
        items: &'a [TypeaheadItem<K>],
        active_key: Option<&K>,
    ) -> Option<&'a K> {
        self.push_key_event_at(key, false, false, false, now, items, active_key)
    }

    /// Feeds a key event with modifier flags using [`Instant::now()`].
    #[allow(clippy::too_many_arguments)]
    pub fn push_key_event<'a, K: PartialEq>(
        &mut self,
        key: &str,
        ctrl: bool,
        meta: bool,
        alt: bool,
        items: &'a [TypeaheadItem<K>],
        active_key: Option<&K>,
    ) -> Option<&'a K> {
        self.push_key_event_at(key, ctrl, meta, alt, Instant::now(), items, active_key)
    }

    /// Feeds a key event with modifier flags at an explicit timestamp `now`.
    ///
    /// Non-typeahead keys (e.g. `"ArrowDown"`, `" "`, or shortcuts with Ctrl/Meta/Alt)
    /// return `None` without modifying the buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn push_key_event_at<'a, K: PartialEq>(
        &mut self,
        key: &str,
        ctrl: bool,
        meta: bool,
        alt: bool,
        now: Instant,
        items: &'a [TypeaheadItem<K>],
        active_key: Option<&K>,
    ) -> Option<&'a K> {
        if !is_typeahead_key(key, ctrl, meta, alt) {
            return None;
        }

        if let Some(last) = self.last_input
            && now.saturating_duration_since(last) >= self.timeout
        {
            self.buffer.clear();
        }
        self.last_input = Some(now);
        self.buffer.push_str(key);

        Self::match_query(&self.buffer, items, active_key)
    }

    /// Convenience instance wrapper for [`Typeahead::match_query`].
    pub fn match_items<'a, K: PartialEq>(
        &self,
        raw_query: &str,
        items: &'a [TypeaheadItem<K>],
        active_key: Option<&K>,
    ) -> Option<&'a K> {
        Self::match_query(raw_query, items, active_key)
    }

    /// Matches `raw_query` against enabled `items` starting from `active_key`.
    ///
    /// - Skips disabled items.
    /// - Case-insensitive prefix match after trimming whitespace.
    /// - Single-character queries and repeated single-character queries (e.g.
    ///   `"a"`, `"aa"`, `"aaa"`) cycle from the item immediately after
    ///   `active_key`, wrapping around to the start.
    /// - Multi-character distinct prefixes (e.g. `"av"`) search from the
    ///   beginning of the enabled items list.
    pub fn match_query<'a, K: PartialEq>(
        raw_query: &str,
        items: &'a [TypeaheadItem<K>],
        active_key: Option<&K>,
    ) -> Option<&'a K> {
        let query = raw_query.trim().to_lowercase();
        if query.is_empty() {
            return None;
        }

        let candidates: Vec<&TypeaheadItem<K>> =
            items.iter().filter(|item| !item.disabled).collect();
        if candidates.is_empty() {
            return None;
        }

        let start_idx =
            active_key.and_then(|ak| candidates.iter().position(|item| &item.key == ak));

        let mut chars = query.chars();
        let first_char = chars.next()?;
        let char_count = 1 + chars.clone().count();
        let repeated_char = char_count > 1 && chars.all(|ch| ch == first_char);

        let search = if repeated_char {
            &query[..first_char.len_utf8()]
        } else {
            query.as_str()
        };

        let offset = if repeated_char || char_count == 1 {
            match start_idx {
                Some(idx) => (idx + 1) % candidates.len(),
                None => 0,
            }
        } else {
            0
        };

        candidates[offset..]
            .iter()
            .chain(&candidates[..offset])
            .find(|item| item.label.trim().to_lowercase().starts_with(search))
            .map(|item| &item.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<TypeaheadItem<&'static str>> {
        vec![
            TypeaheadItem::new("apple", "Apple"),
            TypeaheadItem::new("apricot", "Apricot").with_disabled(true),
            TypeaheadItem::new("avocado", "Avocado"),
            TypeaheadItem::new("banana", "Banana"),
        ]
    }

    #[test]
    fn repeated_single_char_cycles_skips_disabled_and_wraps() {
        let items = sample_items();
        let mut ta = Typeahead::new();
        let t0 = Instant::now();
        let mut active: Option<&str> = None;

        // First "a" matches Apple.
        let m1 = ta.push_key_at("a", t0, &items, active.as_ref()).copied();
        assert_eq!(m1, Some("apple"));
        active = m1;

        // Second "a" within timeout skips disabled Apricot and moves to Avocado.
        let m2 = ta
            .push_key_at(
                "a",
                t0 + Duration::from_millis(100),
                &items,
                active.as_ref(),
            )
            .copied();
        assert_eq!(m2, Some("avocado"));
        active = m2;

        // Third "a" wraps back around to Apple.
        let m3 = ta
            .push_key_at(
                "a",
                t0 + Duration::from_millis(200),
                &items,
                active.as_ref(),
            )
            .copied();
        assert_eq!(m3, Some("apple"));
        assert_eq!(ta.buffer(), "aaa");
    }

    #[test]
    fn multi_char_prefix_and_timeout_reset() {
        let items = sample_items();
        let mut ta = Typeahead::with_timeout(Duration::from_millis(300));
        let t0 = Instant::now();

        // Type "a" then "v" quickly -> matches Avocado by prefix.
        let m1 = ta.push_key_at("a", t0, &items, None).copied();
        assert_eq!(m1, Some("apple"));
        let m2 = ta
            .push_key_at("v", t0 + Duration::from_millis(120), &items, m1.as_ref())
            .copied();
        assert_eq!(m2, Some("avocado"));
        assert_eq!(ta.buffer(), "av");

        // After timeout (300ms), typing "b" resets buffer instead of searching "avb".
        let m3 = ta
            .push_key_at("b", t0 + Duration::from_millis(420), &items, m2.as_ref())
            .copied();
        assert_eq!(m3, Some("banana"));
        assert_eq!(ta.buffer(), "b");

        ta.reset();
        assert_eq!(ta.buffer(), "");
    }

    #[test]
    fn ignores_modifiers_whitespace_and_non_character_keys() {
        let items = sample_items();
        let mut ta = Typeahead::new();
        let t0 = Instant::now();

        assert!(
            ta.push_key_event_at("a", true, false, false, t0, &items, None)
                .is_none()
        );
        assert!(
            ta.push_key_event_at("a", false, true, false, t0, &items, None)
                .is_none()
        );
        assert!(
            ta.push_key_event_at("a", false, false, true, t0, &items, None)
                .is_none()
        );
        assert!(ta.push_key_at(" ", t0, &items, None).is_none());
        assert!(ta.push_key_at("ArrowDown", t0, &items, None).is_none());
        assert_eq!(ta.buffer(), "");
    }

    #[test]
    fn all_disabled_or_empty_returns_none() {
        let items = vec![TypeaheadItem::new("only", "Only").with_disabled(true)];
        assert_eq!(Typeahead::match_query("o", &items, None), None);
        assert_eq!(Typeahead::match_query("   ", &items, None), None);
        let empty: Vec<TypeaheadItem<&str>> = Vec::new();
        assert_eq!(Typeahead::match_query("a", &empty, None), None);
    }
}
