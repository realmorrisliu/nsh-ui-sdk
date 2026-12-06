//! Zero-glue reactive child mounting synchronized with both `nsh_core::effect`
//! and [`AgentRegistry::on_settle`].
//!
//! When an `offPage: true` subtree mounts dynamically based on open/tab state,
//! [`use_revealed_scope`] mounts children in an isolated sub-root inheriting the
//! ambient [`AgentRegistry`] and [`AgentScope`](crate::AgentScope), keeps them
//! synchronized across normal UI reactivity (`effect`), and also flushes mount
//! / teardown synchronously during `AgentRegistry::act` settle steps.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use nsh_core::element::{Owner, create_root};
use nsh_core::prelude::{cleanup, effect, provide_context, untracked};

use crate::agent::{current_agent_scope, provide_agent_registry, use_agent_registry};

static NEXT_SETTLE_SLOT: AtomicU64 = AtomicU64::new(1);

type SettleCallbackEntry = (u64, Rc<dyn Fn()>);

thread_local! {
    static LOCAL_SETTLE_CALLBACKS: RefCell<HashMap<u64, SettleCallbackEntry>> =
        RefCell::new(HashMap::new());
}

fn invoke_local_settle(slot_id: u64) {
    let cb = LOCAL_SETTLE_CALLBACKS.with(|map| {
        map.try_borrow()
            .ok()
            .and_then(|m| m.get(&slot_id).map(|(_, cb)| Rc::clone(cb)))
    });
    if let Some(callback) = cb {
        callback();
    }
}

/// Flushes all revealed child scopes belonging to `registry_instance_id` without
/// creating reactive subscriptions in the caller's tracking scope.
pub(crate) fn flush_scopes_for_registry(registry_instance_id: u64) {
    let callbacks: Vec<Rc<dyn Fn()>> = LOCAL_SETTLE_CALLBACKS.with(|map| {
        map.try_borrow()
            .ok()
            .map(|m| {
                m.values()
                    .filter(|(reg_id, _)| *reg_id == registry_instance_id)
                    .map(|(_, cb)| Rc::clone(cb))
                    .collect()
            })
            .unwrap_or_default()
    });
    for callback in callbacks {
        callback();
    }
}

/// Handle to a conditionally mounted revealed child scope created by [`use_revealed_scope`].
#[derive(Clone)]
pub struct RevealedScope<T: Clone + 'static> {
    value: Rc<RefCell<Option<T>>>,
    is_open: Rc<dyn Fn() -> bool>,
    sync_fn: Rc<dyn Fn(bool)>,
}

impl<T: Clone + 'static> RevealedScope<T> {
    /// Returns the currently mounted child value when the scope is open.
    pub fn current(&self) -> Option<T> {
        self.value
            .try_borrow()
            .ok()
            .and_then(|slot| slot.as_ref().cloned())
    }

    /// Evaluates whether the scope condition is currently active.
    pub fn is_open(&self) -> bool {
        untracked(|| (self.is_open)())
    }

    /// Manually reconciles child mount/unmount with the current `is_open()` state.
    pub fn sync(&self) {
        (self.sync_fn)(self.is_open());
    }
}

/// Conditionally mounts `mount()` in a child reactive owner whenever `is_open()` is `true`,
/// inheriting the ambient [`AgentRegistry`] and [`AgentScopeMeta`](crate::AgentScopeMeta).
///
/// Both reactive updates (`effect`) and Agent IPC `act` steps (`AgentRegistry::on_settle`)
/// synchronize the child owner automatically without manual sync hooks or custom contexts.
pub fn use_revealed_scope<T, P, M>(is_open: P, mount: M) -> RevealedScope<T>
where
    T: Clone + 'static,
    P: Fn() -> bool + 'static,
    M: Fn() -> T + 'static,
{
    let registry = use_agent_registry();
    let parent_scope = current_agent_scope();

    let is_open_rc: Rc<dyn Fn() -> bool> = Rc::new(is_open);
    let mount_rc: Rc<dyn Fn() -> T> = Rc::new(mount);

    let child_owner: Rc<RefCell<Option<Owner>>> = Rc::new(RefCell::new(None));
    let value: Rc<RefCell<Option<T>>> = Rc::new(RefCell::new(None));
    let syncing = Rc::new(Cell::new(false));

    let sync_fn: Rc<dyn Fn(bool)> = {
        let child_owner = Rc::clone(&child_owner);
        let value = Rc::clone(&value);
        let syncing = Rc::clone(&syncing);
        let mount_rc = Rc::clone(&mount_rc);
        let reg_opt = registry.clone();
        Rc::new(move |open: bool| {
            if syncing.get() {
                return;
            }
            syncing.set(true);

            if open {
                let already_open = child_owner
                    .try_borrow()
                    .ok()
                    .is_some_and(|slot| slot.is_some());
                if !already_open {
                    let reg = reg_opt.clone();
                    let scope = parent_scope.clone();
                    let m = Rc::clone(&mount_rc);
                    let (owner, val) = create_root(move || {
                        if let Some(r) = reg {
                            provide_agent_registry(r);
                        }
                        provide_context(scope);
                        m()
                    });
                    if let Ok(mut slot) = value.try_borrow_mut() {
                        *slot = Some(val);
                    }
                    let prev = child_owner
                        .try_borrow_mut()
                        .ok()
                        .and_then(|mut slot| slot.replace(owner));
                    if let Some(old) = prev {
                        old.dispose();
                    }
                }
            } else {
                if let Ok(mut slot) = value.try_borrow_mut() {
                    *slot = None;
                }
                let prev = child_owner
                    .try_borrow_mut()
                    .ok()
                    .and_then(|mut slot| slot.take());
                if let Some(old) = prev {
                    old.dispose();
                }
            }

            syncing.set(false);
        })
    };

    // Reactively mount/unmount when UI signals change.
    {
        let is_open_eff = Rc::clone(&is_open_rc);
        let sync_eff = Rc::clone(&sync_fn);
        effect(move || {
            sync_eff(is_open_eff());
        });
    }

    // Also reconcile synchronously during `AgentRegistry::act` settle steps so
    // revealing a modal/tab immediately materializes its child controls in the same batch.
    let mut settle_slot_id: Option<u64> = None;
    let mut settle_guard = None;
    if let Some(reg) = registry {
        let reg_instance_id = reg.instance_id();
        let slot_id = NEXT_SETTLE_SLOT.fetch_add(1, Ordering::Relaxed);
        let is_open_settle = Rc::clone(&is_open_rc);
        let sync_settle = Rc::clone(&sync_fn);
        LOCAL_SETTLE_CALLBACKS.with(|map| {
            if let Ok(mut m) = map.try_borrow_mut() {
                m.insert(
                    slot_id,
                    (
                        reg_instance_id,
                        Rc::new(move || {
                            let active = untracked(|| is_open_settle());
                            sync_settle(active);
                        }),
                    ),
                );
            }
        });
        settle_slot_id = Some(slot_id);
        settle_guard = Some(reg.on_settle(move || invoke_local_settle(slot_id)));
    }

    {
        let child_cleanup = Rc::clone(&child_owner);
        let value_cleanup = Rc::clone(&value);
        cleanup(move || {
            drop(settle_guard);
            if let Some(slot_id) = settle_slot_id {
                LOCAL_SETTLE_CALLBACKS.with(|map| {
                    if let Ok(mut m) = map.try_borrow_mut() {
                        m.remove(&slot_id);
                    }
                });
            }
            if let Ok(mut slot) = value_cleanup.try_borrow_mut() {
                *slot = None;
            }
            let prev = child_cleanup
                .try_borrow_mut()
                .ok()
                .and_then(|mut slot| slot.take());
            if let Some(old) = prev {
                old.dispose();
            }
        });
    }

    sync_fn(untracked(|| (is_open_rc)()));

    RevealedScope {
        value,
        is_open: is_open_rc,
        sync_fn,
    }
}

/// Convenience wrapper around [`use_revealed_scope`] for revealed subtrees that
/// publish child controls solely via `use_*_parts` / [`use_part`](crate::use_part).
pub fn use_revealed_scope_unit<P, M>(is_open: P, mount: M) -> RevealedScope<()>
where
    P: Fn() -> bool + 'static,
    M: Fn() + 'static,
{
    use_revealed_scope(is_open, mount)
}
