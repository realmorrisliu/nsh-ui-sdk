/**
 * Shared filterable & keyboard-navigable listbox engine matching
 * `crates/nsh-ui-behaviors/src/listbox.rs`.
 */

import { fuzzyScore } from "./fuzzy";

export type ListboxFocusMode = "real" | "virtual";

export type ListboxMove =
  | "next"
  | "prev"
  | "first"
  | "last"
  | "pageUp"
  | "pageDown";

export interface ListboxItem<K = string> {
  key: K;
  label: string;
  keywords?: readonly string[];
  disabled?: boolean;
}

export interface ListboxOptions<K = string> {
  items: () => readonly ListboxItem<K>[];
  query?: () => string;
  highlighted: () => K | null;
  onHighlight: (key: K | null) => void;
  focusMode?: ListboxFocusMode;
  loop?: boolean | (() => boolean);
  pageSize?: number;
  score?: (item: ListboxItem<K>, query: string) => number;
}

export interface ListboxBehavior<K = string> {
  focusMode: () => ListboxFocusMode;
  filteredItems: () => ListboxItem<K>[];
  highlighted: () => K | null;
  syncHighlight: () => K | null;
  move: (cmd: ListboxMove, pageSize?: number) => K | null;
  onKeyDown: (event: { key?: string }) => boolean;
}

function defaultScore<K>(item: ListboxItem<K>, query: string): number {
  let best = Math.max(
    fuzzyScore(item.label, query),
    fuzzyScore(String(item.key), query)
  );
  if (item.keywords) {
    for (const kw of item.keywords) {
      const s = fuzzyScore(kw, query);
      if (s > best) best = s;
    }
  }
  return best;
}

export function createListbox<K = string>(
  options: ListboxOptions<K>
): ListboxBehavior<K> {
  const focusMode = options.focusMode ?? "virtual";
  const defaultPageSize = Math.max(1, options.pageSize ?? 10);
  const scoreFn = options.score ?? defaultScore;

  const isLoop = () =>
    typeof options.loop === "function"
      ? options.loop()
      : (options.loop ?? true);

  const filteredItems = (): ListboxItem<K>[] => {
    const all = options.items();
    const q = (options.query?.() ?? "").trim();
    if (q.length === 0) return [...all];
    const scored: { item: ListboxItem<K>; index: number; score: number }[] = [];
    for (let index = 0; index < all.length; index++) {
      const item = all[index];
      const s = scoreFn(item, q);
      if (s > 0) {
        scored.push({ item, index, score: s });
      }
    }
    scored.sort((a, b) =>
      b.score !== a.score ? b.score - a.score : a.index - b.index
    );
    return scored.map((entry) => entry.item);
  };

  const enabledKeys = (): K[] =>
    filteredItems()
      .filter((item) => !item.disabled)
      .map((item) => item.key);

  const syncHighlight = (): K | null => {
    const enabled = enabledKeys();
    const cur = options.highlighted();
    if (cur !== null && enabled.includes(cur)) {
      return cur;
    }
    const next = enabled[0] ?? null;
    if (next !== cur) {
      options.onHighlight(next);
    }
    return next;
  };

  const move = (cmd: ListboxMove, pageSize?: number): K | null => {
    const enabled = enabledKeys();
    if (enabled.length === 0) {
      if (options.highlighted() !== null) {
        options.onHighlight(null);
      }
      return null;
    }
    const cur = options.highlighted();
    const curIdx = cur === null ? -1 : enabled.indexOf(cur);
    const len = enabled.length;
    const step = Math.max(1, pageSize ?? defaultPageSize);
    let nextIdx = 0;

    if (cmd === "first") {
      nextIdx = 0;
    } else if (cmd === "last") {
      nextIdx = len - 1;
    } else if (cmd === "next") {
      if (curIdx < 0) nextIdx = 0;
      else if (curIdx + 1 < len) nextIdx = curIdx + 1;
      else nextIdx = isLoop() ? 0 : curIdx;
    } else if (cmd === "prev") {
      if (curIdx < 0) nextIdx = len - 1;
      else if (curIdx > 0) nextIdx = curIdx - 1;
      else nextIdx = isLoop() ? len - 1 : 0;
    } else if (cmd === "pageDown") {
      nextIdx = curIdx < 0 ? 0 : Math.min(len - 1, curIdx + step);
    } else if (cmd === "pageUp") {
      nextIdx = curIdx < 0 ? 0 : Math.max(0, curIdx - step);
    }

    const target = enabled[nextIdx] ?? null;
    options.onHighlight(target);
    return target;
  };

  const onKeyDown = (event: { key?: string }): boolean => {
    switch (event.key) {
      case "ArrowDown":
        move("next");
        return true;
      case "ArrowUp":
        move("prev");
        return true;
      case "Home":
        move("first");
        return true;
      case "End":
        move("last");
        return true;
      case "PageDown":
        move("pageDown");
        return true;
      case "PageUp":
        move("pageUp");
        return true;
      default:
        return false;
    }
  };

  return {
    focusMode: () => focusMode,
    filteredItems,
    highlighted: () => options.highlighted(),
    syncHighlight,
    move,
    onKeyDown,
  };
}
