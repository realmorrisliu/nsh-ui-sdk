import type { ViewRef } from "nsh";

export interface OrderedEntry {
  key: string;
  ref: ViewRef;
  order?: number;
}

/**
 * Tracks a collection of mounted slot items in deterministic order.
 *
 * Unlike browser DOM (`Node.compareDocumentPosition` + `MutationObserver`),
 * NSH's QuickJS runtime does not yet expose `nsh_core::element::watch_order` to TSX.
 * Entries are ordered by explicit `order` when provided, falling back to mount sequence.
 */
export function createOrder<Entry extends OrderedEntry>() {
  let seq = 0;
  const entries = new Map<string, { entry: Entry; seq: number }>();
  let cached: Entry[] | undefined;

  return {
    register(entry: Entry): () => void {
      const existing = entries.get(entry.key);
      const itemSeq = existing ? existing.seq : seq++;
      entries.set(entry.key, { entry, seq: itemSeq });
      cached = undefined;

      return () => {
        const current = entries.get(entry.key);
        if (current && current.entry === entry) {
          entries.delete(entry.key);
          cached = undefined;
        }
      };
    },

    items(): readonly Entry[] {
      if (cached) return cached;
      const list = [...entries.values()];
      list.sort((a, b) => {
        const ao = a.entry.order;
        const bo = b.entry.order;
        if (ao !== undefined && bo !== undefined && ao !== bo) {
          return ao - bo;
        }
        return a.seq - b.seq;
      });
      cached = list.map((item) => item.entry);
      return cached;
    },

    get(key: string): Entry | undefined {
      return entries.get(key)?.entry;
    },

    clear() {
      entries.clear();
      cached = undefined;
    },
  };
}
