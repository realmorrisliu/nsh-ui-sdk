import type { Part, PartView, SelectsSpec, Store } from "./types";

type NarrowListener = () => void;

interface NarrowedIndex<State extends object> {
  /** key -> stringified value -> listeners */
  selectors: Map<string, Map<string, Set<NarrowListener>>>;
  /** key -> fallback listeners interested in any change to key */
  wildcard: Map<string, Set<NarrowListener>>;
}

const narrowedStores = new WeakMap<Store<any>, NarrowedIndex<any>>();

function ensureNarrowed<State extends object>(
  store: Store<State>
): NarrowedIndex<State> {
  const existing = narrowedStores.get(store);
  if (existing) return existing;

  const index: NarrowedIndex<State> = {
    selectors: new Map(),
    wildcard: new Map(),
  };
  narrowedStores.set(store, index);

  store.setFanout((changed, previous) => {
    const next = store.get();
    const toRun = new Set<NarrowListener>();

    for (const key of changed) {
      const valueMap = index.selectors.get(key);
      if (valueMap) {
        const prevVal = (previous as Record<string, unknown>)[key];
        const nextVal = (next as Record<string, unknown>)[key];
        collectForValue(valueMap, prevVal, toRun);
        collectForValue(valueMap, nextVal, toRun);
      }
      const wild = index.wildcard.get(key);
      if (wild) {
        for (const fn of wild) toRun.add(fn);
      }
    }

    for (const fn of toRun) {
      fn();
    }
  });

  return index;
}

function collectForValue(
  valueMap: Map<string, Set<NarrowListener>>,
  val: unknown,
  out: Set<NarrowListener>
) {
  if (Array.isArray(val)) {
    for (const item of val) {
      const set = valueMap.get(String(item));
      if (set) {
        for (const fn of set) out.add(fn);
      }
    }
    return;
  }
  const set = valueMap.get(String(val));
  if (set) {
    for (const fn of set) out.add(fn);
  }
}

/**
 * Declares which state keys and values a slot depends on so list-wide transitions
 * (such as moving `highlighted` from option A to option B) notify only O(1) affected parts.
 */
export function selects<
  State extends object,
  Api = any,
  Props = any,
>(
  reads: SelectsSpec<State, Api, Props>
): SelectsSpec<State, Api, Props> {
  return reads;
}

/**
 * Subscribes `listener` to `store` for only the keys/values declared in `reads`,
 * or falls back to full store subscription when `reads` is absent.
 */
export function subscribePart<
  State extends object,
  Api,
  Props extends { id?: string },
>(
  store: Store<State>,
  part: Part<State, Api, Props>,
  reads: SelectsSpec<State, Api, Props> | undefined,
  listener: NarrowListener
): () => void {
  if (!reads) {
    return store.subscribe(() => listener());
  }

  const index = ensureNarrowed(store);
  const cleanups: (() => void)[] = [];
  const view: PartView<Api, Props> = {
    id: part.id,
    key: part.key,
    props: part.props,
    api: part.api,
  };

  for (const key of Object.keys(reads)) {
    const spec = reads[key];
    if (spec === undefined) continue;

    if (spec === "*") {
      let set = index.wildcard.get(key);
      if (!set) {
        set = new Set();
        index.wildcard.set(key, set);
      }
      set.add(listener);
      const capturedSet = set;
      cleanups.push(() => {
        capturedSet.delete(listener);
      });
      continue;
    }

    const values = typeof spec === "function" ? spec(view) : spec;
    let valueMap = index.selectors.get(key);
    if (!valueMap) {
      valueMap = new Map();
      index.selectors.set(key, valueMap);
    }

    for (const val of values) {
      const token = String(val);
      let set = valueMap.get(token);
      if (!set) {
        set = new Set();
        valueMap.set(token, set);
      }
      set.add(listener);
      const capturedMap = valueMap;
      const capturedToken = token;
      cleanups.push(() => {
        const target = capturedMap.get(capturedToken);
        if (!target) return;
        target.delete(listener);
        if (target.size === 0) {
          capturedMap.delete(capturedToken);
        }
      });
    }
  }

  if (cleanups.length === 0) {
    return store.subscribe(() => listener());
  }

  return () => {
    for (const fn of cleanups) fn();
  };
}
