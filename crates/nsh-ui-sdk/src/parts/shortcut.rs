use std::collections::HashMap;

use nsh_core::prelude::{cleanup, effect, provide_context, signal, use_context};
use nsh_ui_behaviors::{
    ShortcutBinding, ShortcutContext, ShortcutDisplayEntry, ShortcutModifiers, ShortcutRegistry,
    ShortcutScope,
};

use super::*;

type ShortcutHandler = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct ShortcutRegistryInner {
    registry: ShortcutRegistry,
    handlers: HashMap<String, ShortcutHandler>,
}

/// Reactive ambient shortcut registry wrapping [`nsh_ui_behaviors::ShortcutRegistry`].
///
/// Provide once near the application root via [`provide_shortcut_registry`], look up
/// from child components via [`use_shortcut_registry`], and scope contextual or modal-pause
/// layers with [`use_shortcut_scope`] / [`use_modal_shortcut_pause`].
#[derive(Clone)]
pub struct ShortcutRegistryHandle {
    inner: Arc<Mutex<ShortcutRegistryInner>>,
    revision: Signal<u64>,
}

impl Default for ShortcutRegistryHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl ShortcutRegistryHandle {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(ShortcutRegistryInner::default())),
            revision: signal(0),
        }
    }

    fn bump(&self) {
        let next = untracked(|| self.revision.try_get()).unwrap_or(0) + 1;
        let _ = self.revision.try_set(next);
    }

    /// Registers a shortcut binding paired with its handler callback.
    pub fn register<F>(&self, binding: ShortcutBinding, handler: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let id = binding.id.clone();
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.registry.register(binding);
            inner.handlers.insert(id, Arc::new(handler));
        }
        self.bump();
    }

    /// Unregisters a shortcut binding and its handler by `id`.
    pub fn unregister(&self, id: &str) -> bool {
        let removed = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.handlers.remove(id);
            inner.registry.unregister(id)
        };
        if removed {
            self.bump();
        }
        removed
    }

    /// Enables or disables a registered binding by `id`.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> bool {
        let found = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registry
            .set_enabled(id, enabled);
        if found {
            self.bump();
        }
        found
    }

    /// Pushes a [`ShortcutScope`] onto the scope stack.
    pub fn push_scope(&self, scope: ShortcutScope) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registry
            .push_scope(scope);
        self.bump();
    }

    /// Pushes a modal barrier scope that pauses all lower and global shortcuts until popped.
    pub fn push_modal_pause(&self, id: impl Into<String>) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registry
            .push_modal_pause(id);
        self.bump();
    }

    /// Pops the topmost [`ShortcutScope`] from the scope stack.
    pub fn pop_scope(&self) -> Option<ShortcutScope> {
        let popped = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registry
            .pop_scope();
        if popped.is_some() {
            self.bump();
        }
        popped
    }

    /// Removes the topmost occurrence of a scope by `id`.
    pub fn remove_scope(&self, id: &str) -> bool {
        let removed = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registry
            .remove_scope(id);
        if removed {
            self.bump();
        }
        removed
    }

    /// Returns `true` if `scope_id` (`None` = global) is currently active (reactive read).
    pub fn is_scope_active(&self, scope_id: Option<&str>) -> bool {
        let _ = self.revision.try_get();
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registry
            .is_scope_active(scope_id)
    }

    /// Resolves the highest-precedence matching binding without invoking its handler.
    pub fn resolve(
        &self,
        key: &str,
        modifiers: ShortcutModifiers,
        ctx: ShortcutContext,
    ) -> Option<ShortcutBinding> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registry
            .resolve(key, modifiers, ctx)
            .cloned()
    }

    /// Resolves and invokes the matching shortcut handler, returning its binding `id` if handled.
    pub fn dispatch(
        &self,
        key: &str,
        modifiers: ShortcutModifiers,
        ctx: ShortcutContext,
    ) -> Option<String> {
        let (id, handler) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let binding = inner.registry.resolve(key, modifiers, ctx)?;
            let handler = inner.handlers.get(&binding.id).cloned();
            (binding.id.clone(), handler)
        };
        if let Some(cb) = handler {
            with_agent_source(AgentChangeSource::Pointer, || cb());
        }
        Some(id)
    }

    /// Returns CommandPalette display metadata for all registered shortcuts (reactive read).
    pub fn command_palette_entries(&self) -> Vec<ShortcutDisplayEntry> {
        let _ = self.revision.try_get();
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registry
            .command_palette_entries()
    }

    /// Projects active/registered shortcuts directly into [`CommandPaletteItem`]s for
    /// [`crate::CommandPalettePartsConfig::items_fn`].
    pub fn command_palette_items(&self) -> Vec<CommandPaletteItem> {
        self.command_palette_entries()
            .into_iter()
            .map(|entry| {
                let mut item = CommandPaletteItem::new(entry.id, entry.label)
                    .shortcut(entry.shortcut_symbols)
                    .disabled(!entry.enabled || !entry.active);
                if let Some(group) = entry.group {
                    item = item.group(group);
                }
                item
            })
            .collect()
    }
}

/// Provides a fresh [`ShortcutRegistryHandle`] in ambient `nsh-core` context and returns it.
pub fn provide_shortcut_registry() -> ShortcutRegistryHandle {
    let handle = ShortcutRegistryHandle::new();
    provide_context(handle.clone());
    handle
}

/// Looks up the nearest ambient [`ShortcutRegistryHandle`].
pub fn use_shortcut_registry() -> Option<ShortcutRegistryHandle> {
    use_context::<ShortcutRegistryHandle>()
}

/// Pushes a [`ShortcutScope`] onto the ambient [`ShortcutRegistryHandle`] for the
/// lifetime of the current reactive `Owner`, removing it automatically on cleanup.
pub fn use_shortcut_scope(scope: ShortcutScope) {
    let Some(registry) = use_shortcut_registry() else {
        return;
    };
    let id = scope.id.clone();
    registry.push_scope(scope);
    cleanup(move || {
        registry.remove_scope(&id);
    });
}

/// Reactively pushes a modal shortcut-pause scope whenever `active` is `true`, and
/// removes it when `active` becomes `false` or the owning component unmounts.
pub fn use_modal_shortcut_pause(id: impl Into<String>, active: Signal<bool>) {
    let Some(registry) = use_shortcut_registry() else {
        return;
    };
    let id = id.into();
    let reg_eff = registry.clone();
    let id_eff = id.clone();
    effect(move || {
        if active.get() {
            reg_eff.remove_scope(&id_eff);
            reg_eff.push_modal_pause(id_eff.clone());
        } else {
            reg_eff.remove_scope(&id_eff);
        }
    });
    cleanup(move || {
        registry.remove_scope(&id);
    });
}
