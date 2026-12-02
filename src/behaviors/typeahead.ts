import type { KeyEvent } from "nsh";

export interface TypeaheadItem {
  key: string;
  label: string;
  disabled?: boolean;
}

export interface TypeaheadOptions {
  /** Ordered candidate items to search through. */
  items: () => readonly TypeaheadItem[];
  /** Currently active/highlighted item key to start cycling from. */
  activeKey?: () => string | null;
  /** Reset buffer delay in milliseconds (default: 500). */
  timeout?: number;
  /** Callback when a matching item is found. */
  onMatch: (key: string, query: string) => void;
}

export interface Typeahead {
  onKeyDown(event: KeyEvent): boolean;
  match(query: string): string | null;
  reset(): void;
}

export function isComposingKeyEvent(event: KeyEvent): boolean {
  const anyEvent = event as KeyEvent & { isComposing?: boolean; keyCode?: number };
  return (
    anyEvent.isComposing === true ||
    event.key === "Process" ||
    anyEvent.keyCode === 229
  );
}

export function isTypeaheadKey(event: KeyEvent): boolean {
  if (isComposingKeyEvent(event)) {
    return false;
  }
  if (event.modifiers.control || event.modifiers.platform || event.modifiers.alt) {
    return false;
  }
  return event.key.length === 1 && event.key.trim().length > 0;
}

/**
 * Buffered keyboard typeahead matching for menus, listboxes, and comboboxes.
 */
export function createTypeahead(options: TypeaheadOptions): Typeahead {
  const timeout = options.timeout ?? 500;
  let buffer = "";
  let timer: ReturnType<typeof setTimeout> | undefined;

  const reset = () => {
    buffer = "";
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
  };

  const match = (rawQuery: string): string | null => {
    const query = rawQuery.trim().toLowerCase();
    if (!query) return null;

    const candidates = options.items().filter((item) => !item.disabled);
    if (candidates.length === 0) return null;

    const currentKey = options.activeKey?.() ?? null;
    const startIdx = currentKey
      ? candidates.findIndex((item) => item.key === currentKey)
      : -1;

    // Repeated single character (e.g. "a", "a", "a") cycles across items starting with "a".
    const repeatedChar =
      query.length > 1 && query.split("").every((ch) => ch === query[0]);
    const search = repeatedChar ? query[0] : query;
    const offset = repeatedChar || query.length === 1 ? Math.max(0, startIdx + 1) : 0;

    const ordered = [
      ...candidates.slice(offset),
      ...candidates.slice(0, offset),
    ];

    const found = ordered.find((item) =>
      item.label.trim().toLowerCase().startsWith(search)
    );
    return found ? found.key : null;
  };

  return {
    reset,
    match,
    onKeyDown(event) {
      if (!isTypeaheadKey(event)) return false;
      buffer += event.key;
      if (timer !== undefined) clearTimeout(timer);
      timer = setTimeout(reset, timeout);

      const found = match(buffer);
      if (found) {
        options.onMatch(found, buffer);
        return true;
      }
      return false;
    },
  };
}
