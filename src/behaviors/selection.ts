export interface SelectionWhy<Reason extends string = string> {
  reason: Reason;
  event?: unknown;
}

export interface SelectionOptions<
  Key extends string = string,
  Reason extends string = string,
> {
  /** Reads the currently selected keys. */
  keys: () => readonly Key[];
  /** Writes the next keys; returning `false` indicates the change was canceled. */
  set: (keys: Key[], why: SelectionWhy<Reason>) => boolean;
  /** Ordered list of selectable item keys. */
  order: () => readonly Key[];
  /** Predicate indicating whether an item can be selected (default: all true). */
  selectable?: (key: Key) => boolean;
  /** Whether multiple items may be selected at once (default: false). */
  multiple?: () => boolean;
}

export interface SelectionModel<
  Key extends string = string,
  Reason extends string = string,
> {
  isSelected(key: Key): boolean;
  replace(key: Key, why: SelectionWhy<Reason>): boolean;
  toggle(key: Key, why: SelectionWhy<Reason>): boolean;
  select(key: Key, why: SelectionWhy<Reason>): boolean;
  extend(
    to: Key,
    options: { from?: Key | null; additive?: boolean },
    why: SelectionWhy<Reason>
  ): boolean;
  toggleAll(why: SelectionWhy<Reason>): boolean;
  clear(why: SelectionWhy<Reason>): boolean;
  anchor(): Key | null;
  setAnchor(key: Key | null): void;
  resetAnchor(): void;
}

function sameMembers(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false;
  const set = new Set([...b]);
  return a.every((item) => set.has(item));
}

/**
 * Single and multiple selection state machine with Shift-range anchor tracking
 * and cancellation-safe updates.
 */
export function createSelection<
  Key extends string = string,
  Reason extends string = string,
>(options: SelectionOptions<Key, Reason>): SelectionModel<Key, Reason> {
  const selectable = options.selectable ?? (() => true);
  const multiple = options.multiple ?? (() => false);
  let anchor: { key: Key; base: readonly Key[] } | null = null;

  return {
    isSelected(key) {
      return options.keys().includes(key);
    },

    replace(key, why) {
      if (!selectable(key)) return false;
      const current = options.keys();
      if (current.length === 1 && current[0] === key) {
        anchor = { key, base: [key] };
        return true;
      }
      if (!options.set([key], why)) return false;
      anchor = { key, base: [key] };
      return true;
    },

    toggle(key, why) {
      if (!selectable(key)) return false;
      const current = options.keys();
      if (!multiple()) {
        if (current.includes(key)) {
          if (!options.set([], why)) return false;
          anchor = null;
          return true;
        }
        return this.replace(key, why);
      }
      const next = current.includes(key)
        ? current.filter((k) => k !== key)
        : [...current, key];
      if (!options.set(next, why)) return false;
      anchor = { key, base: next };
      return true;
    },

    select(key, why) {
      return multiple() ? this.toggle(key, why) : this.replace(key, why);
    },

    extend(to, { from = null, additive = false }, why) {
      if (!multiple()) {
        return this.replace(to, why);
      }
      const list = options.order();
      if (!anchor || !list.includes(anchor.key)) {
        const start = from && list.includes(from) ? from : to;
        anchor = { key: start, base: options.keys() };
      }
      const startIndex = list.indexOf(anchor.key);
      const endIndex = list.indexOf(to);
      if (startIndex < 0 || endIndex < 0) return false;

      const lo = Math.min(startIndex, endIndex);
      const hi = Math.max(startIndex, endIndex);
      const range = list.slice(lo, hi + 1).filter(selectable);

      const nextSet = new Set<Key>(additive ? [...anchor.base] : []);
      for (const k of range) nextSet.add(k);
      const next = [...nextSet];

      if (sameMembers(next, options.keys())) return true;
      return options.set(next, why);
    },

    toggleAll(why) {
      if (!multiple()) return false;
      const eligible = options.order().filter(selectable);
      const current = options.keys();
      const allSelected =
        eligible.length > 0 && eligible.every((k) => current.includes(k));
      const next = allSelected ? [] : eligible;
      if (sameMembers(next, current)) return true;
      return options.set(next, why);
    },

    clear(why) {
      if (options.keys().length === 0) return true;
      if (!options.set([], why)) return false;
      anchor = null;
      return true;
    },

    anchor() {
      return anchor?.key ?? null;
    },

    setAnchor(key) {
      anchor = key === null ? null : { key, base: [...options.keys()] };
    },

    resetAnchor() {
      anchor = null;
    },
  };
}
