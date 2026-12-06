//! Process-local ambient store for live [`super::parts`] controllers.
//!
//! Each `use_*_parts` hook automatically publishes its controller into this store
//! keyed by `(registry.instance_id(), TypeId::of::<T>(), id)` and removes it in
//! `nsh_core::prelude::cleanup` using a generation token so stale unmounts never
//! overwrite remounted siblings. Views can then call [`use_part`] with no manual
//! context structs.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use nsh_core::prelude::cleanup;
use nsh_ui_agent::AgentRegistry;

use crate::agent::use_agent_registry;

static NEXT_PART_GEN: AtomicU64 = AtomicU64::new(1);

type PartKey = (u64, TypeId, String);

struct StoredPart {
    generation: u64,
    value: Box<dyn Any>,
}

thread_local! {
    static PARTS_STORE: RefCell<HashMap<PartKey, StoredPart>> = RefCell::new(HashMap::new());
}

/// Publishes `part` into the ambient parts store for the active owner and cleans
/// up this exact generation when that owner disposes.
pub(crate) fn register_part_handle<T: Clone + 'static>(id: &str, part: T) {
    let Some(registry) = use_agent_registry() else {
        return;
    };
    let instance_id = registry.instance_id();
    let key: PartKey = (instance_id, TypeId::of::<T>(), id.to_string());
    let generation = NEXT_PART_GEN.fetch_add(1, Ordering::Relaxed);

    PARTS_STORE.with(|store| {
        if let Ok(mut map) = store.try_borrow_mut() {
            map.insert(
                key.clone(),
                StoredPart {
                    generation,
                    value: Box::new(part),
                },
            );
        }
    });

    cleanup(move || {
        PARTS_STORE.with(|store| {
            if let Ok(mut map) = store.try_borrow_mut()
                && map
                    .get(&key)
                    .is_some_and(|entry| entry.generation == generation)
            {
                map.remove(&key);
            }
        });
    });
}

/// Looks up a live headless parts controller by semantic `id` in the ambient [`AgentRegistry`].
pub fn use_part<T: Clone + 'static>(id: &str) -> Option<T> {
    let registry = use_agent_registry()?;
    use_part_in(&registry, id)
}

/// Looks up a live headless parts controller by semantic `id` inside a specific [`AgentRegistry`].
pub fn use_part_in<T: Clone + 'static>(registry: &AgentRegistry, id: &str) -> Option<T> {
    let instance_id = registry.instance_id();
    let key: PartKey = (instance_id, TypeId::of::<T>(), id.to_string());
    let lookup = || {
        PARTS_STORE.with(|store| {
            store.try_borrow().ok().and_then(|map| {
                map.get(&key)
                    .and_then(|entry| entry.value.downcast_ref::<T>().cloned())
            })
        })
    };
    if let Some(found) = lookup() {
        return Some(found);
    }
    crate::revealed::flush_scopes_for_registry(instance_id);
    lookup()
}
