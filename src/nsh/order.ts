import type { ViewRef } from "nsh";

export interface OrderedEntry {
  key: string;
  ref: ViewRef;
  /**
   * Optional explicit numeric sort key for TSX collections.
   *
   * When items are dynamically reordered or conditionally inserted ahead of
   * existing siblings (for example inside `<Each>` or `<If>`), pass `order={index}`
   * so keyboard navigation matches visual order without needing DOM queries.
   */
  order?: number;
}

export interface OrderedCollection<Entry extends OrderedEntry> {
  /** Registers or updates an entry by `entry.key`. Returns a safe unregister cleanup. */
  register(entry: Entry): () => void;
  /** Imperatively overrides an already-registered entry's explicit `order`. */
  setOrder(key: string, order: number | undefined): void;
  /** Forces the sorted cache to recompute on the next `items()` call. */
  invalidate(): void;
  /** Returns all mounted entries in deterministic order (`order` ascending, then mount seq). */
  items(): readonly Entry[];
  /** Looks up a mounted entry by key. */
  get(key: string): Entry | undefined;
  /** Clears all entries. */
  clear(): void;
}

function isFiniteOrder(value: number | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

/**
 * Tracks a collection of mounted slot items in deterministic order.
 *
 * In NSH TSX (QuickJS), roving focus and composite collections rely on mount
 * sequence plus explicit `order` props (rather than a DOM `MutationObserver` or
 * Rust-only `watch_order`):
 * - Entries with a finite numeric `order` sort in ascending `order` before
 *   unordered entries (strict weak ordering; ties break by mount sequence).
 * - Unordered entries sort by mount sequence.
 * - Dynamic `order` updates (via live `entry.order` getters, re-`register`, or
 *   `setOrder`) invalidate the cached ordering automatically.
 */
export function createOrder<Entry extends OrderedEntry>(): OrderedCollection<Entry> {
  let seq = 0;
  const entries = new Map<
    string,
    { entry: Entry; seq: number; overrideOrder?: number; hasOverride: boolean }
  >();
  let cached: Entry[] | undefined;
  let cachedOrders: (number | undefined)[] | undefined;

  const resolveOrder = (record: {
    entry: Entry;
    overrideOrder?: number;
    hasOverride: boolean;
  }): number | undefined =>
    record.hasOverride ? record.overrideOrder : record.entry.order;

  const isCacheValid = (): boolean => {
    if (!cached || !cachedOrders || cached.length !== entries.size) {
      return false;
    }
    let idx = 0;
    for (const record of entries.values()) {
      if (resolveOrder(record) !== cachedOrders[idx++]) {
        return false;
      }
    }
    return true;
  };

  return {
    register(entry: Entry): () => void {
      const existing = entries.get(entry.key);
      const itemSeq = existing ? existing.seq : seq++;
      entries.set(entry.key, {
        entry,
        seq: itemSeq,
        overrideOrder: undefined,
        hasOverride: false,
      });
      cached = undefined;
      cachedOrders = undefined;

      return () => {
        const current = entries.get(entry.key);
        if (current && current.entry === entry) {
          entries.delete(entry.key);
          cached = undefined;
          cachedOrders = undefined;
        }
      };
    },

    setOrder(key: string, order: number | undefined) {
      const record = entries.get(key);
      if (!record) return;
      record.overrideOrder = order;
      record.hasOverride = true;
      cached = undefined;
      cachedOrders = undefined;
    },

    invalidate() {
      cached = undefined;
      cachedOrders = undefined;
    },

    items(): readonly Entry[] {
      if (isCacheValid()) return cached!;
      const snapshot: { entry: Entry; seq: number; order: number | undefined }[] = [];
      const rawOrders: (number | undefined)[] = [];
      for (const record of entries.values()) {
        const order = resolveOrder(record);
        rawOrders.push(order);
        snapshot.push({ entry: record.entry, seq: record.seq, order });
      }
      snapshot.sort((a, b) => {
        const hasA = isFiniteOrder(a.order);
        const hasB = isFiniteOrder(b.order);
        if (hasA && hasB) {
          if (a.order !== b.order) return a.order! - b.order!;
          return a.seq - b.seq;
        }
        if (hasA !== hasB) {
          return hasA ? -1 : 1;
        }
        return a.seq - b.seq;
      });
      cached = snapshot.map((item) => item.entry);
      cachedOrders = rawOrders;
      return cached;
    },

    get(key: string): Entry | undefined {
      return entries.get(key)?.entry;
    },

    clear() {
      entries.clear();
      cached = undefined;
      cachedOrders = undefined;
    },
  };
}
