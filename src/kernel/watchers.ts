import type { ChangeDetails, ChangeSource } from "./details";
import type { PrimitiveInstance } from "./types";

export interface Watchers {
  add?: (instance: PrimitiveInstance) => () => void;
  change?: (
    id: string,
    key: string,
    value: unknown,
    details: ChangeDetails,
    previous: unknown
  ) => void;
  commit?: (
    id: string,
    key: string,
    value: unknown,
    details: { reason: string; source: ChangeSource }
  ) => void;
  cancel?: (id: string, key: string, source: ChangeSource) => void;
}

/**
 * Global zero-overhead watcher slots consumed by `nsh-ui-sdk/agent` and `nsh-ui-sdk/observe`.
 */
export const watchers: Watchers = {};

interface PendingEntry {
  instanceRef?: WeakRef<PrimitiveInstance>;
  instance?: PrimitiveInstance;
  unwatch?: () => void;
}

const earlier = new Set<PendingEntry>();

/**
 * Registers an instance with `watchers` when active, or queues it weakly
 * so a late-initialized `createAgent()` / `observe()` still discovers mounted components.
 */
export function watchWhileKept(instance: PrimitiveInstance): () => void {
  if (watchers.add) {
    return watchers.add(instance);
  }

  const entry: PendingEntry =
    typeof WeakRef !== "undefined"
      ? { instanceRef: new WeakRef(instance) }
      : { instance };

  earlier.add(entry);

  // Periodically prune dead WeakRefs so long-lived apps don't accumulate stubs.
  if (earlier.size % 500 === 0) {
    for (const item of earlier) {
      if (item.instanceRef && !item.instanceRef.deref()) {
        earlier.delete(item);
      }
    }
  }

  return () => {
    entry.unwatch?.();
    entry.unwatch = undefined;
    earlier.delete(entry);
  };
}

/**
 * Flushes components mounted before `watchers.add` was installed.
 */
export function watchEarlier() {
  if (!watchers.add) return;
  for (const entry of [...earlier]) {
    earlier.delete(entry);
    const instance = entry.instanceRef ? entry.instanceRef.deref() : entry.instance;
    if (instance) {
      entry.unwatch = watchers.add(instance);
    }
  }
}
