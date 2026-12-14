//! Pure global shortcut registry with edit-state guards, modal scope stack,
//! and CommandPalette display metadata.

use std::fmt;

/// Modifier keys participating in a [`ShortcutChord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShortcutModifiers {
    /// Command (macOS) / Super / Meta modifier.
    pub cmd: bool,
    /// Control modifier.
    pub ctrl: bool,
    /// Option / Alt modifier.
    pub alt: bool,
    /// Shift modifier.
    pub shift: bool,
}

impl ShortcutModifiers {
    /// No modifiers pressed.
    pub const NONE: Self = Self {
        cmd: false,
        ctrl: false,
        alt: false,
        shift: false,
    };

    /// Command / Meta modifier only.
    pub const CMD: Self = Self {
        cmd: true,
        ctrl: false,
        alt: false,
        shift: false,
    };

    /// Control modifier only.
    pub const CTRL: Self = Self {
        cmd: false,
        ctrl: true,
        alt: false,
        shift: false,
    };

    /// Option / Alt modifier only.
    pub const ALT: Self = Self {
        cmd: false,
        ctrl: false,
        alt: true,
        shift: false,
    };

    /// Shift modifier only.
    pub const SHIFT: Self = Self {
        cmd: false,
        ctrl: false,
        alt: false,
        shift: true,
    };

    /// Returns a copy with `cmd` enabled.
    pub const fn with_cmd(mut self) -> Self {
        self.cmd = true;
        self
    }

    /// Returns a copy with `ctrl` enabled.
    pub const fn with_ctrl(mut self) -> Self {
        self.ctrl = true;
        self
    }

    /// Returns a copy with `alt` enabled.
    pub const fn with_alt(mut self) -> Self {
        self.alt = true;
        self
    }

    /// Returns a copy with `shift` enabled.
    pub const fn with_shift(mut self) -> Self {
        self.shift = true;
        self
    }
}

/// Key + modifier combination for a shortcut binding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShortcutChord {
    /// Normalized lowercase key identifier (e.g. `"k"`, `"enter"`, `"escape"`, `"["`).
    pub key: String,
    /// Required modifier flags.
    pub modifiers: ShortcutModifiers,
}

impl ShortcutChord {
    /// Creates a new [`ShortcutChord`], normalizing `key` to lowercase.
    pub fn new(key: impl Into<String>, modifiers: ShortcutModifiers) -> Self {
        Self {
            key: key.into().trim().to_ascii_lowercase(),
            modifiers,
        }
    }

    /// Convenience constructor for a bare key without modifiers.
    pub fn bare(key: impl Into<String>) -> Self {
        Self::new(key, ShortcutModifiers::NONE)
    }

    /// Convenience constructor for `Cmd+<key>`.
    pub fn cmd(key: impl Into<String>) -> Self {
        Self::new(key, ShortcutModifiers::CMD)
    }

    /// Convenience constructor for `Cmd+Shift+<key>`.
    pub fn cmd_shift(key: impl Into<String>) -> Self {
        Self::new(key, ShortcutModifiers::CMD.with_shift())
    }

    /// Convenience constructor for `Ctrl+<key>`.
    pub fn ctrl(key: impl Into<String>) -> Self {
        Self::new(key, ShortcutModifiers::CTRL)
    }

    /// Returns `true` if `key` and `modifiers` match this chord (case-insensitive on `key`).
    pub fn matches(&self, key: &str, modifiers: ShortcutModifiers) -> bool {
        self.modifiers == modifiers && self.key.eq_ignore_ascii_case(key.trim())
    }

    /// Formats the chord in cross-platform text form (e.g. `"Cmd+Shift+P"`).
    pub fn display_text(&self) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(5);
        if self.modifiers.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_string());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_string());
        }
        if self.modifiers.cmd {
            parts.push("Cmd".to_string());
        }
        parts.push(format_key_text(&self.key));
        parts.join("+")
    }

    /// Formats the chord using compact macOS symbols (e.g. `"⌘⇧P"`).
    pub fn display_symbols(&self) -> String {
        let mut out = String::new();
        if self.modifiers.ctrl {
            out.push('⌃');
        }
        if self.modifiers.alt {
            out.push('⌥');
        }
        if self.modifiers.shift {
            out.push('⇧');
        }
        if self.modifiers.cmd {
            out.push('⌘');
        }
        out.push_str(&format_key_symbol(&self.key));
        out
    }
}

impl fmt::Display for ShortcutChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_text())
    }
}

fn format_key_text(key: &str) -> String {
    match key {
        "escape" | "esc" => "Esc".to_string(),
        "enter" | "return" => "Enter".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Delete".to_string(),
        "tab" => "Tab".to_string(),
        "space" | " " => "Space".to_string(),
        "arrowup" | "up" => "Up".to_string(),
        "arrowdown" | "down" => "Down".to_string(),
        "arrowleft" | "left" => "Left".to_string(),
        "arrowright" | "right" => "Right".to_string(),
        other if other.len() == 1 => other.to_ascii_uppercase(),
        other => other.to_string(),
    }
}

fn format_key_symbol(key: &str) -> String {
    match key {
        "escape" | "esc" => "⎋".to_string(),
        "enter" | "return" => "↩".to_string(),
        "backspace" => "⌫".to_string(),
        "delete" => "⌦".to_string(),
        "tab" => "⇥".to_string(),
        "space" | " " => "␣".to_string(),
        "arrowup" | "up" => "↑".to_string(),
        "arrowdown" | "down" => "↓".to_string(),
        "arrowleft" | "left" => "←".to_string(),
        "arrowright" | "right" => "→".to_string(),
        other if other.len() == 1 => other.to_ascii_uppercase(),
        other => other.to_string(),
    }
}

/// Condition controlling when a [`ShortcutBinding`] may fire relative to text editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum ShortcutWhen {
    /// Fires even while a text input or editor has focus (e.g. `Cmd+K`, `Escape`).
    Always,
    /// Suppressed while a text input or editor has focus (e.g. single-key `j`/`k`/`/`).
    #[default]
    NotEditing,
}

impl ShortcutWhen {
    /// Returns the canonical kebab-case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::NotEditing => "not-editing",
        }
    }

    /// Returns `true` if this condition allows firing given `is_editing`.
    pub const fn allows(self, is_editing: bool) -> bool {
        match self {
            Self::Always => true,
            Self::NotEditing => !is_editing,
        }
    }
}

impl AsRef<str> for ShortcutWhen {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ShortcutWhen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A scope entry on the [`ShortcutRegistry`] scope stack.
///
/// Additive scopes (`blocks_lower = false`) layer contextual bindings on top of
/// lower/global bindings. Modal scopes (`blocks_lower = true`) pause all lower
/// and global shortcuts while open (e.g. a native modal alert or confirm sheet).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShortcutScope {
    /// Unique identifier for this scope (e.g. `"editor"`, `"modal-alert"`).
    pub id: String,
    /// When `true`, blocks all shortcuts belonging to lower scopes and the global scope.
    pub blocks_lower: bool,
}

impl ShortcutScope {
    /// Creates an additive scope that inherits lower and global bindings.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            blocks_lower: false,
        }
    }

    /// Creates a modal barrier scope that pauses all lower and global bindings.
    pub fn modal(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            blocks_lower: true,
        }
    }

    /// Sets whether this scope blocks lower and global bindings.
    pub fn blocks_lower(mut self, blocks_lower: bool) -> Self {
        self.blocks_lower = blocks_lower;
        self
    }
}

/// Registered keyboard shortcut definition with CommandPalette metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShortcutBinding {
    /// Stable command / action identifier.
    pub id: String,
    /// Human-readable label shown in CommandPalette / cheat sheets.
    pub label: String,
    /// Optional grouping category for CommandPalette display.
    pub group: Option<String>,
    /// Optional longer description.
    pub description: Option<String>,
    /// Trigger chord.
    pub chord: ShortcutChord,
    /// Edit-state guard (`Always` vs `NotEditing`).
    pub when: ShortcutWhen,
    /// Optional scope id; `None` means global scope.
    pub scope: Option<String>,
    /// Whether this binding is currently enabled.
    pub enabled: bool,
}

impl ShortcutBinding {
    /// Creates a new enabled global shortcut binding with [`ShortcutWhen::NotEditing`].
    pub fn new(id: impl Into<String>, label: impl Into<String>, chord: ShortcutChord) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            group: None,
            description: None,
            chord,
            when: ShortcutWhen::NotEditing,
            scope: None,
            enabled: true,
        }
    }

    /// Sets the [`ShortcutWhen`] condition.
    pub fn when(mut self, when: ShortcutWhen) -> Self {
        self.when = when;
        self
    }

    /// Restricts this binding to the named [`ShortcutScope`].
    pub fn scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// Sets the CommandPalette group label.
    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// Sets the optional description.
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets whether the binding is enabled.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Runtime evaluation context passed to [`ShortcutRegistry::resolve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShortcutContext {
    /// `true` when a text field, textarea, or editable surface currently has focus.
    pub is_editing: bool,
    /// `true` to globally pause all shortcut dispatch regardless of scope.
    pub paused: bool,
}

impl ShortcutContext {
    /// Context for normal (non-editing, unpaused) key dispatch.
    pub const NORMAL: Self = Self {
        is_editing: false,
        paused: false,
    };

    /// Context when a text input/editor has focus.
    pub const EDITING: Self = Self {
        is_editing: true,
        paused: false,
    };
}

/// Display metadata projected for CommandPalette and keyboard shortcut cheat sheets.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShortcutDisplayEntry {
    pub id: String,
    pub label: String,
    pub group: Option<String>,
    pub description: Option<String>,
    pub shortcut_text: String,
    pub shortcut_symbols: String,
    pub scope: Option<String>,
    pub active: bool,
    pub enabled: bool,
}

/// Pure-Rust global shortcut registry with scope-stack precedence and modal pause.
#[derive(Debug, Clone, Default)]
pub struct ShortcutRegistry {
    bindings: Vec<ShortcutBinding>,
    scope_stack: Vec<ShortcutScope>,
}

impl ShortcutRegistry {
    /// Creates an empty [`ShortcutRegistry`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a binding, replacing any existing binding with the same `id` in place.
    pub fn register(&mut self, binding: ShortcutBinding) {
        if let Some(existing) = self.bindings.iter_mut().find(|b| b.id == binding.id) {
            *existing = binding;
        } else {
            self.bindings.push(binding);
        }
    }

    /// Unregisters a binding by `id`. Returns `true` if a binding was removed.
    pub fn unregister(&mut self, id: &str) -> bool {
        let before = self.bindings.len();
        self.bindings.retain(|b| b.id != id);
        self.bindings.len() != before
    }

    /// Enables or disables a registered binding by `id`. Returns `true` if found.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> bool {
        if let Some(binding) = self.bindings.iter_mut().find(|b| b.id == id) {
            binding.enabled = enabled;
            true
        } else {
            false
        }
    }

    /// Returns all registered bindings in registration order.
    pub fn bindings(&self) -> &[ShortcutBinding] {
        &self.bindings
    }

    /// Looks up a binding by `id`.
    pub fn get(&self, id: &str) -> Option<&ShortcutBinding> {
        self.bindings.iter().find(|b| b.id == id)
    }

    /// Pushes a [`ShortcutScope`] onto the top of the scope stack.
    pub fn push_scope(&mut self, scope: ShortcutScope) {
        self.scope_stack.push(scope);
    }

    /// Convenience helper pushing a modal barrier scope that pauses all lower
    /// and global shortcuts until popped (e.g. while a native alert is open).
    pub fn push_modal_pause(&mut self, id: impl Into<String>) {
        self.push_scope(ShortcutScope::modal(id));
    }

    /// Pops the topmost [`ShortcutScope`] from the scope stack.
    pub fn pop_scope(&mut self) -> Option<ShortcutScope> {
        self.scope_stack.pop()
    }

    /// Removes the topmost occurrence of a scope by `id` (useful when scopes
    /// close out of strict LIFO order). Returns `true` if removed.
    pub fn remove_scope(&mut self, id: &str) -> bool {
        if let Some(pos) = self.scope_stack.iter().rposition(|s| s.id == id) {
            self.scope_stack.remove(pos);
            true
        } else {
            false
        }
    }

    /// Returns the current scope stack from bottom (oldest) to top (most recent).
    pub fn scope_stack(&self) -> &[ShortcutScope] {
        &self.scope_stack
    }

    /// Returns the visible scope chain from highest priority (top) down to the
    /// first modal barrier (inclusive), along with whether global (`None`) scope
    /// is reachable.
    fn visible_scopes(&self) -> (Vec<&str>, bool) {
        let mut visible = Vec::new();
        for scope in self.scope_stack.iter().rev() {
            visible.push(scope.id.as_str());
            if scope.blocks_lower {
                return (visible, false);
            }
        }
        (visible, true)
    }

    /// Returns `true` if `scope_id` (`None` = global) is currently active
    /// (not blocked by a modal barrier on the scope stack).
    pub fn is_scope_active(&self, scope_id: Option<&str>) -> bool {
        let (visible, global_open) = self.visible_scopes();
        match scope_id {
            None => global_open,
            Some(id) => visible.contains(&id),
        }
    }

    /// Resolves the highest-priority enabled binding matching `key`, `modifiers`,
    /// and `ctx`.
    ///
    /// Precedence: topmost visible scope -> lower visible scopes -> global scope
    /// (unless blocked by a modal barrier). Within the same scope, the first
    /// registered matching binding wins.
    pub fn resolve(
        &self,
        key: &str,
        modifiers: ShortcutModifiers,
        ctx: ShortcutContext,
    ) -> Option<&ShortcutBinding> {
        if ctx.paused {
            return None;
        }
        let (visible, global_open) = self.visible_scopes();

        for scope_id in visible {
            if let Some(binding) = self.bindings.iter().find(|b| {
                b.enabled
                    && b.scope.as_deref() == Some(scope_id)
                    && b.when.allows(ctx.is_editing)
                    && b.chord.matches(key, modifiers)
            }) {
                return Some(binding);
            }
        }

        if global_open {
            return self.bindings.iter().find(|b| {
                b.enabled
                    && b.scope.is_none()
                    && b.when.allows(ctx.is_editing)
                    && b.chord.matches(key, modifiers)
            });
        }

        None
    }

    /// Projects all registered bindings into CommandPalette display entries,
    /// annotating each with formatted shortcut strings and whether its scope is
    /// currently active.
    pub fn command_palette_entries(&self) -> Vec<ShortcutDisplayEntry> {
        self.bindings
            .iter()
            .map(|b| ShortcutDisplayEntry {
                id: b.id.clone(),
                label: b.label.clone(),
                group: b.group.clone(),
                description: b.description.clone(),
                shortcut_text: b.chord.display_text(),
                shortcut_symbols: b.chord.display_symbols(),
                scope: b.scope.clone(),
                active: b.enabled && self.is_scope_active(b.scope.as_deref()),
                enabled: b.enabled,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_always_and_not_editing_conditions() {
        let mut reg = ShortcutRegistry::new();
        reg.register(
            ShortcutBinding::new("palette.open", "Command Palette", ShortcutChord::cmd("k"))
                .when(ShortcutWhen::Always)
                .group("Navigation"),
        );
        reg.register(
            ShortcutBinding::new("list.next", "Next Item", ShortcutChord::bare("j"))
                .when(ShortcutWhen::NotEditing),
        );

        // Normal context: both resolve
        assert_eq!(
            reg.resolve("k", ShortcutModifiers::CMD, ShortcutContext::NORMAL)
                .map(|b| b.id.as_str()),
            Some("palette.open")
        );
        assert_eq!(
            reg.resolve("j", ShortcutModifiers::NONE, ShortcutContext::NORMAL)
                .map(|b| b.id.as_str()),
            Some("list.next")
        );

        // Editing context: Always fires, NotEditing is suppressed
        assert_eq!(
            reg.resolve("K", ShortcutModifiers::CMD, ShortcutContext::EDITING)
                .map(|b| b.id.as_str()),
            Some("palette.open")
        );
        assert_eq!(
            reg.resolve("j", ShortcutModifiers::NONE, ShortcutContext::EDITING),
            None
        );
    }

    #[test]
    fn scope_stack_overrides_and_modal_pause_blocks_lower_scopes() {
        let mut reg = ShortcutRegistry::new();
        reg.register(
            ShortcutBinding::new("global.save", "Save", ShortcutChord::cmd("s"))
                .when(ShortcutWhen::Always),
        );
        reg.register(
            ShortcutBinding::new("editor.save", "Save Buffer", ShortcutChord::cmd("s"))
                .when(ShortcutWhen::Always)
                .scope("editor"),
        );
        reg.register(
            ShortcutBinding::new(
                "modal.dismiss",
                "Dismiss Alert",
                ShortcutChord::bare("escape"),
            )
            .when(ShortcutWhen::Always)
            .scope("native-alert"),
        );

        // Global scope active by default
        assert_eq!(
            reg.resolve("s", ShortcutModifiers::CMD, ShortcutContext::NORMAL)
                .map(|b| b.id.as_str()),
            Some("global.save")
        );

        // Additive editor scope takes precedence over global
        reg.push_scope(ShortcutScope::new("editor"));
        assert_eq!(
            reg.resolve("s", ShortcutModifiers::CMD, ShortcutContext::NORMAL)
                .map(|b| b.id.as_str()),
            Some("editor.save")
        );

        // Modal pause blocks both editor and global, while allowing modal's own scope
        reg.push_modal_pause("native-alert");
        assert!(!reg.is_scope_active(None));
        assert!(!reg.is_scope_active(Some("editor")));
        assert!(reg.is_scope_active(Some("native-alert")));
        assert_eq!(
            reg.resolve("s", ShortcutModifiers::CMD, ShortcutContext::NORMAL),
            None
        );
        assert_eq!(
            reg.resolve("escape", ShortcutModifiers::NONE, ShortcutContext::NORMAL)
                .map(|b| b.id.as_str()),
            Some("modal.dismiss")
        );

        // Popping modal restores editor scope
        reg.pop_scope();
        assert_eq!(
            reg.resolve("s", ShortcutModifiers::CMD, ShortcutContext::NORMAL)
                .map(|b| b.id.as_str()),
            Some("editor.save")
        );
    }

    #[test]
    fn formats_command_palette_display_metadata() {
        let mut reg = ShortcutRegistry::new();
        reg.register(
            ShortcutBinding::new("cmd.run", "Run Action", ShortcutChord::cmd_shift("p"))
                .group("Commands")
                .description("Execute a workspace command"),
        );

        let entries = reg.command_palette_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].shortcut_text, "Shift+Cmd+P");
        assert_eq!(entries[0].shortcut_symbols, "⇧⌘P");
        assert_eq!(entries[0].group.as_deref(), Some("Commands"));
        assert!(entries[0].active);

        reg.push_modal_pause("alert");
        let paused_entries = reg.command_palette_entries();
        assert!(!paused_entries[0].active);
    }
}
