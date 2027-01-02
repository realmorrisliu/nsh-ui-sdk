import type { FanoutFn, Listener, Store } from "./types";

/**
 * Shallow equality for state values (primitives via `Object.is`, arrays element-by-element)
 * so controlled array props with identical members do not trigger redundant updates.
 */
export function sameValue(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) {
    return false;
  }
  for (let i = 0; i < a.length; i++) {
    if (!Object.is(a[i], b[i])) return false;
  }
  return true;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null) return false;
  const proto = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

/**
 * Cycle-safe structural equality for slot projected state objects/arrays.
 */
export function sameSlotState(a: unknown, b: unknown): boolean {
  return sameWithin(a, b, undefined, false);
}

/**
 * Structural equality for `SlotBinding` snapshots: treats any two function
 * handlers (`on*`) as equal when both are present so fresh inline closures in
 * `bindings()` do not bust memoization, while `undefined <-> fn` transitions
 * still update host JSX event subscriptions.
 */
export function sameSlotBinding(a: unknown, b: unknown): boolean {
  return sameWithin(a, b, undefined, true);
}

function sameWithin(
  a: unknown,
  b: unknown,
  open: unknown[] | undefined,
  ignoreFnIdentity: boolean
): boolean {
  if (Object.is(a, b)) return true;
  if (ignoreFnIdentity && typeof a === "function" && typeof b === "function") {
    return true;
  }
  const arrays = Array.isArray(a) && Array.isArray(b);
  if (!arrays && !(isPlainObject(a) && isPlainObject(b))) {
    return false;
  }
  if (open) {
    for (let i = 0; i < open.length; i += 2) {
      if (open[i] === a && open[i + 1] === b) return true;
    }
  }
  const within = open ?? [];
  within.push(a, b);
  try {
    if (arrays) {
      const left = a as unknown[];
      const right = b as unknown[];
      if (left.length !== right.length) return false;
      for (let i = 0; i < left.length; i++) {
        if (!sameWithin(left[i], right[i], within, ignoreFnIdentity)) {
          return false;
        }
      }
      return true;
    }
    const left = a as Record<string, unknown>;
    const right = b as Record<string, unknown>;
    const keys = Object.keys(left);
    if (keys.length !== Object.keys(right).length) return false;
    for (const key of keys) {
      if (
        !(key in right) ||
        !sameWithin(left[key], right[key], within, ignoreFnIdentity)
      ) {
        return false;
      }
    }
    return true;
  } finally {
    within.length -= 2;
  }
}

export function createStore<State extends object>(
  initial: State,
  liveKeys: readonly (keyof State & string)[] = []
): Store<State> {
  let state: State = { ...initial };
  let ver = 0;
  const liveSet = new Set<string>([...liveKeys]);
  const listeners = new Set<Listener<State>>();
  let fanout: FanoutFn<State> | undefined;

  return {
    get() {
      return state;
    },
    version() {
      return ver;
    },
    setFanout(fn) {
      fanout = fn;
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    set(patch, options) {
      const resolved = typeof patch === "function" ? patch(state) : patch;
      const changed: (keyof State & string)[] = [];
      const previous = state;

      for (const key of Object.keys(resolved) as (keyof State & string)[]) {
        const nextVal = resolved[key];
        if (!sameValue(previous[key], nextVal)) {
          changed.push(key);
        }
      }

      if (changed.length === 0) {
        return changed;
      }

      state = { ...previous, ...resolved };
      ver++;

      if (options?.silent) {
        return changed;
      }

      const liveOnly = changed.every((k) => liveSet.has(k));
      for (const listener of [...listeners]) {
        listener(changed, previous, liveOnly);
      }
      fanout?.(changed, previous, liveOnly);

      return changed;
    },
  };
}
