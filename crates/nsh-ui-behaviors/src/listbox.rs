//! Shared filterable & keyboard-navigable listbox engine used by Combobox,
//! Select, CommandPalette, and Tree/Menu lists.

use crate::fuzzy::fuzzy_score;

/// Whether the listbox moves real widget focus or virtual active-descendant highlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListboxFocusMode {
    Real,
    #[default]
    Virtual,
}

/// Navigation commands understood by [`ListboxEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListboxMove {
    Next,
    Prev,
    First,
    Last,
    PageUp(usize),
    PageDown(usize),
}

/// Single entry tracked by [`ListboxEngine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListboxItem<K> {
    pub key: K,
    pub label: String,
    pub keywords: Vec<String>,
    pub disabled: bool,
}

impl<K> ListboxItem<K> {
    pub fn new(key: K, label: impl Into<String>) -> Self {
        Self {
            key,
            label: label.into(),
            keywords: Vec::new(),
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn keywords<I, S>(mut self, keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }
}

/// Configuration for [`ListboxEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListboxConfig {
    pub loop_nav: bool,
    pub focus_mode: ListboxFocusMode,
    pub default_page_size: usize,
}

impl Default for ListboxConfig {
    fn default() -> Self {
        Self {
            loop_nav: true,
            focus_mode: ListboxFocusMode::Virtual,
            default_page_size: 10,
        }
    }
}

/// Pure-Rust filterable, disabled-skipping listbox state machine.
#[derive(Debug, Clone)]
pub struct ListboxEngine<K> {
    items: Vec<ListboxItem<K>>,
    query: String,
    highlighted: Option<K>,
    config: ListboxConfig,
}

impl<K: Clone + PartialEq> ListboxEngine<K> {
    pub fn new(items: Vec<ListboxItem<K>>, config: ListboxConfig) -> Self {
        let mut engine = Self {
            items,
            query: String::new(),
            highlighted: None,
            config,
        };
        engine.sync_highlight();
        engine
    }

    pub fn config(&self) -> ListboxConfig {
        self.config
    }

    pub fn focus_mode(&self) -> ListboxFocusMode {
        self.config.focus_mode
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn highlighted(&self) -> Option<&K> {
        self.highlighted.as_ref()
    }

    pub fn items(&self) -> &[ListboxItem<K>] {
        &self.items
    }

    pub fn set_items(&mut self, items: Vec<ListboxItem<K>>) {
        self.items = items;
        self.sync_highlight();
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.highlighted = self
            .filtered_items()
            .into_iter()
            .find(|item| !item.disabled)
            .map(|item| item.key.clone());
    }

    pub fn set_highlighted(&mut self, key: Option<K>) -> bool {
        let Some(k) = key else {
            self.highlighted = None;
            return true;
        };
        let valid = self
            .filtered_items()
            .into_iter()
            .any(|item| !item.disabled && item.key == k);
        if valid {
            self.highlighted = Some(k);
        }
        valid
    }

    /// Returns items matching the current query, ranked deterministically by [`fuzzy_score`].
    pub fn filtered_items(&self) -> Vec<&ListboxItem<K>> {
        let q = self.query.trim();
        if q.is_empty() {
            return self.items.iter().collect();
        }
        let mut scored: Vec<(f64, usize, &ListboxItem<K>)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                let mut best = fuzzy_score(&item.label, q);
                for kw in &item.keywords {
                    let s = fuzzy_score(kw, q);
                    if s > best {
                        best = s;
                    }
                }
                (best > 0.0).then_some((best, idx, item))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, _, item)| item).collect()
    }

    /// Ensures the highlighted key refers to an enabled visible item, or falls back to the first one.
    pub fn sync_highlight(&mut self) -> Option<&K> {
        let enabled: Vec<K> = self
            .filtered_items()
            .into_iter()
            .filter(|item| !item.disabled)
            .map(|item| item.key.clone())
            .collect();
        if let Some(cur) = &self.highlighted
            && enabled.iter().any(|k| k == cur)
        {
            return self.highlighted.as_ref();
        }
        self.highlighted = enabled.into_iter().next();
        self.highlighted.as_ref()
    }

    /// Moves the highlight according to `cmd`, skipping disabled items.
    pub fn navigate(&mut self, cmd: ListboxMove) -> Option<&K> {
        let enabled: Vec<K> = self
            .filtered_items()
            .into_iter()
            .filter(|item| !item.disabled)
            .map(|item| item.key.clone())
            .collect();
        if enabled.is_empty() {
            self.highlighted = None;
            return None;
        }
        let cur_idx = self
            .highlighted
            .as_ref()
            .and_then(|cur| enabled.iter().position(|k| k == cur));
        let len = enabled.len();
        let next_idx = match cmd {
            ListboxMove::First => 0,
            ListboxMove::Last => len - 1,
            ListboxMove::Next => match cur_idx {
                None => 0,
                Some(i) if i + 1 < len => i + 1,
                Some(_) if self.config.loop_nav => 0,
                Some(i) => i,
            },
            ListboxMove::Prev => match cur_idx {
                None => len - 1,
                Some(0) if self.config.loop_nav => len - 1,
                Some(0) => 0,
                Some(i) => i - 1,
            },
            ListboxMove::PageDown(step) => {
                let s = if step == 0 {
                    self.config.default_page_size.max(1)
                } else {
                    step
                };
                match cur_idx {
                    None => 0,
                    Some(i) => (i + s).min(len - 1),
                }
            }
            ListboxMove::PageUp(step) => {
                let s = if step == 0 {
                    self.config.default_page_size.max(1)
                } else {
                    step
                };
                match cur_idx {
                    None => 0,
                    Some(i) => i.saturating_sub(s),
                }
            }
        };
        self.highlighted = Some(enabled[next_idx].clone());
        self.highlighted.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_with_fuzzy_score_and_skips_disabled_items() {
        let mut lb = ListboxEngine::new(
            vec![
                ListboxItem::new("open", "Open Settings"),
                ListboxItem::new("disabled", "Settings (Locked)").disabled(true),
                ListboxItem::new("settings", "Settings"),
                ListboxItem::new("git", "Git Push"),
            ],
            ListboxConfig::default(),
        );
        lb.set_query("set");
        let keys: Vec<&str> = lb.filtered_items().into_iter().map(|i| i.key).collect();
        assert_eq!(keys, vec!["settings", "disabled", "open"]);
        assert_eq!(lb.highlighted(), Some(&"settings"));
        assert_eq!(lb.navigate(ListboxMove::Next), Some(&"open"));
        assert_eq!(lb.navigate(ListboxMove::Next), Some(&"settings"));
        assert_eq!(lb.navigate(ListboxMove::Last), Some(&"open"));
        assert_eq!(lb.navigate(ListboxMove::PageUp(5)), Some(&"settings"));
    }
}
