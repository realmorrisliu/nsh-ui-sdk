/**
 * Pure notification/toast queue with origin-aware persistence semantics
 * (`user-action` vs `system-notification`) and in-place progress-to-result
 * transitions (Kubai 016), mirroring `crates/nsh-ui-behaviors/src/toast.rs`.
 */

export const DEFAULT_MAX_TOASTS = 5;

export type ToastSeverity = "info" | "success" | "warning" | "error";

export type ToastOrigin = "user-action" | "system-notification";

/**
 * Returns the default auto-dismiss duration in milliseconds for `(origin, severity)`.
 *
 * `system-notification` and `error` default to `null` (persistent until dismissed).
 */
export function defaultToastDurationMs(
  severity: ToastSeverity,
  origin: ToastOrigin = "user-action"
): number | null {
  if (origin === "system-notification") {
    return null;
  }
  switch (severity) {
    case "info":
      return 4_000;
    case "success":
      return 3_000;
    case "warning":
      return 6_000;
    case "error":
      return null;
  }
}

export interface ToastInput {
  title: string;
  message?: string | null;
  severity?: ToastSeverity;
  origin?: ToastOrigin;
  dedupeKey?: string | null;
  progressPercent?: number | null;
  durationMs?: number | null;
  actionLabel?: string | null;
}

export interface ToastItem {
  id: number;
  dedupeKey: string | null;
  title: string;
  message: string | null;
  severity: ToastSeverity;
  origin: ToastOrigin;
  progressPercent: number | null;
  durationMs: number | null;
  actionLabel: string | null;
  count: number;
  createdAtMs: number;
  acknowledged: boolean;
}

export type ToastEnqueueOutcome =
  | { type: "enqueued"; id: number; evicted: number[] }
  | { type: "deduplicated"; id: number; count: number };

export interface ToastQueue {
  maxVisible(): number;
  setMaxVisible(maxVisible: number): number[];
  items(): readonly ToastItem[];
  get(id: number): ToastItem | undefined;
  len(): number;
  isEmpty(): boolean;
  push(input: ToastInput, nowMs: number): ToastEnqueueOutcome;
  updateProgress(
    id: number,
    percent: number,
    message?: string | null
  ): boolean;
  resolveInPlace(
    id: number,
    title: string,
    message: string | null,
    severity: ToastSeverity,
    nowMs: number
  ): boolean;
  resolveByDedupeKeyInPlace(
    key: string,
    title: string,
    message: string | null,
    severity: ToastSeverity,
    nowMs: number
  ): boolean;
  acknowledge(id: number): boolean;
  dismiss(id: number): ToastItem | undefined;
  dismissByDedupeKey(key: string): ToastItem | undefined;
  dismissAll(): ToastItem[];
  tick(nowMs: number): ToastItem[];
  nextExpiryMs(): number | null;
}

function clampPercent(value: number | null | undefined): number | null {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return null;
  }
  return Math.max(0, Math.min(100, Math.round(value)));
}

function resolveDuration(input: ToastInput): number | null {
  const severity: ToastSeverity = input.severity ?? "info";
  const origin: ToastOrigin = input.origin ?? "user-action";
  const progress = clampPercent(input.progressPercent);
  if (input.durationMs !== undefined) {
    return input.durationMs;
  }
  if (progress !== null) {
    return null;
  }
  return defaultToastDurationMs(severity, origin);
}

export function createToastQueue(
  initialMaxVisible = DEFAULT_MAX_TOASTS
): ToastQueue {
  let maxVisible = Math.max(0, Math.floor(initialMaxVisible));
  let nextId = 1;
  let items: ToastItem[] = [];

  const enforceCapacity = (): number[] => {
    if (maxVisible === 0 || items.length <= maxVisible) {
      return [];
    }
    const excess = items.length - maxVisible;
    return items.splice(0, excess).map((t) => t.id);
  };

  const resolveInPlace = (
    id: number,
    title: string,
    message: string | null,
    severity: ToastSeverity,
    nowMs: number
  ): boolean => {
    const item = items.find((t) => t.id === id);
    if (!item) return false;
    item.title = title;
    item.message = message;
    item.severity = severity;
    item.progressPercent = null;
    item.durationMs = defaultToastDurationMs(severity, item.origin);
    item.createdAtMs = nowMs;
    item.acknowledged = false;
    return true;
  };

  return {
    maxVisible: () => maxVisible,
    setMaxVisible(next) {
      maxVisible = Math.max(0, Math.floor(next));
      return enforceCapacity();
    },
    items: () => items,
    get: (id) => items.find((t) => t.id === id),
    len: () => items.length,
    isEmpty: () => items.length === 0,
    push(input, nowMs) {
      const severity: ToastSeverity = input.severity ?? "info";
      const origin: ToastOrigin = input.origin ?? "user-action";
      const progressPercent = clampPercent(input.progressPercent);
      const durationMs = resolveDuration(input);
      const dedupeKey = input.dedupeKey ?? null;

      if (dedupeKey !== null) {
        const existing = items.find((t) => t.dedupeKey === dedupeKey);
        if (existing) {
          existing.title = input.title;
          existing.message = input.message ?? null;
          existing.severity = severity;
          existing.origin = origin;
          existing.progressPercent = progressPercent;
          existing.durationMs = durationMs;
          existing.actionLabel = input.actionLabel ?? null;
          existing.createdAtMs = nowMs;
          existing.acknowledged = false;
          existing.count += 1;
          return {
            type: "deduplicated",
            id: existing.id,
            count: existing.count,
          };
        }
      }

      const id = nextId++;
      items.push({
        id,
        dedupeKey,
        title: input.title,
        message: input.message ?? null,
        severity,
        origin,
        progressPercent,
        durationMs,
        actionLabel: input.actionLabel ?? null,
        count: 1,
        createdAtMs: nowMs,
        acknowledged: false,
      });
      const evicted = enforceCapacity();
      return { type: "enqueued", id, evicted };
    },
    updateProgress(id, percent, message) {
      const item = items.find((t) => t.id === id);
      if (!item) return false;
      item.progressPercent = clampPercent(percent);
      item.durationMs = null;
      if (message !== undefined) {
        item.message = message;
      }
      return true;
    },
    resolveInPlace,
    resolveByDedupeKeyInPlace(key, title, message, severity, nowMs) {
      const item = items.find((t) => t.dedupeKey === key);
      if (!item) return false;
      return resolveInPlace(item.id, title, message, severity, nowMs);
    },
    acknowledge(id) {
      const item = items.find((t) => t.id === id);
      if (!item) return false;
      item.acknowledged = true;
      return true;
    },
    dismiss(id) {
      const idx = items.findIndex((t) => t.id === id);
      if (idx < 0) return undefined;
      return items.splice(idx, 1)[0];
    },
    dismissByDedupeKey(key) {
      const idx = items.findIndex((t) => t.dedupeKey === key);
      if (idx < 0) return undefined;
      return items.splice(idx, 1)[0];
    },
    dismissAll() {
      const prev = items;
      items = [];
      return prev;
    },
    tick(nowMs) {
      const expired: ToastItem[] = [];
      const remaining: ToastItem[] = [];
      for (const item of items) {
        if (
          item.durationMs !== null &&
          Math.max(0, nowMs - item.createdAtMs) >= item.durationMs
        ) {
          expired.push(item);
        } else {
          remaining.push(item);
        }
      }
      items = remaining;
      return expired;
    },
    nextExpiryMs() {
      let min: number | null = null;
      for (const item of items) {
        if (item.durationMs !== null) {
          const exp = item.createdAtMs + item.durationMs;
          if (min === null || exp < min) {
            min = exp;
          }
        }
      }
      return min;
    },
  };
}
