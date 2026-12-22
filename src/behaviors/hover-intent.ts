/**
 * Pure hover-intent state machines and cascade-menu safe-triangle geometry
 * (Kubai 002 & 025), mirroring `crates/nsh-ui-behaviors/src/hover_intent.rs`.
 */

export const DEFAULT_WARMUP_DELAY_MS = 400;
export const DEFAULT_CARD_WARMUP_DELAY_MS = 600;
export const DEFAULT_PREVIEW_WARMUP_DELAY_MS = 800;
export const DEFAULT_COOLDOWN_MS = 400;
export const DEFAULT_GRACE_PERIOD_MS = 200;
export const LARGE_PREVIEW_GRACE_PERIOD_MS = 400;

export const DEFAULT_CASCADE_OPEN_DELAY_MS = 220;
export const DEFAULT_CASCADE_CLOSE_DELAY_MS = 360;
export const DEFAULT_CASCADE_DWELL_CEILING_MS = 1_200;

export type HoverSizeTier = "lightweight" | "card" | "large-preview";

export interface HoverGroupConfig {
  warmupDelayMs?: number;
  cooldownMs?: number;
  gracePeriodMs?: number;
  tier?: HoverSizeTier;
}

export type HoverGroupAction<K = string> =
  | { type: "none" }
  | { type: "open"; key: K }
  | { type: "close"; key: K };

export interface HoverGroupIntent<K = string> {
  activeKey(): K | null;
  pendingKey(): K | null;
  isWarm(): boolean;
  nextDeadlineMs(): number | null;
  onTriggerEnter(key: K, nowMs: number): HoverGroupAction<K>;
  onTriggerLeave(nowMs: number): HoverGroupAction<K>;
  onContentEnter(nowMs: number): HoverGroupAction<K>;
  onContentLeave(nowMs: number): HoverGroupAction<K>;
  dismissImmediate(nowMs: number): HoverGroupAction<K>;
  tick(nowMs: number): HoverGroupAction<K>;
  reset(): void;
}

function tierDefaults(tier: HoverSizeTier): { warmup: number; grace: number } {
  switch (tier) {
    case "card":
      return { warmup: DEFAULT_CARD_WARMUP_DELAY_MS, grace: 250 };
    case "large-preview":
      return {
        warmup: DEFAULT_PREVIEW_WARMUP_DELAY_MS,
        grace: LARGE_PREVIEW_GRACE_PERIOD_MS,
      };
    case "lightweight":
    default:
      return {
        warmup: DEFAULT_WARMUP_DELAY_MS,
        grace: DEFAULT_GRACE_PERIOD_MS,
      };
  }
}

export function createHoverGroupIntent<K = string>(
  config: HoverGroupConfig = {}
): HoverGroupIntent<K> {
  const defaults = tierDefaults(config.tier ?? "lightweight");
  const warmupDelayMs = Math.max(0, config.warmupDelayMs ?? defaults.warmup);
  const cooldownMs = Math.max(0, config.cooldownMs ?? DEFAULT_COOLDOWN_MS);
  const gracePeriodMs = Math.max(0, config.gracePeriodMs ?? defaults.grace);

  let activeKey: K | null = null;
  let pendingKey: K | null = null;
  let warm = false;
  let pointerInTrigger = false;
  let pointerInContent = false;
  let openDeadlineMs: number | null = null;
  let closeDeadlineMs: number | null = null;
  let cooldownDeadlineMs: number | null = null;

  const startCooldown = (nowMs: number) => {
    if (cooldownMs === 0) {
      warm = false;
      cooldownDeadlineMs = null;
    } else {
      cooldownDeadlineMs = nowMs + cooldownMs;
    }
  };

  const maybeScheduleClose = (nowMs: number): HoverGroupAction<K> => {
    if (pointerInTrigger || pointerInContent || activeKey === null) {
      return { type: "none" };
    }
    if (gracePeriodMs === 0) {
      const closed = activeKey;
      activeKey = null;
      startCooldown(nowMs);
      return { type: "close", key: closed };
    }
    closeDeadlineMs = nowMs + gracePeriodMs;
    return { type: "none" };
  };

  return {
    activeKey: () => activeKey,
    pendingKey: () => pendingKey,
    isWarm: () => warm,
    nextDeadlineMs() {
      const candidates = [
        openDeadlineMs,
        closeDeadlineMs,
        cooldownDeadlineMs,
      ].filter((v): v is number => v !== null);
      return candidates.length > 0 ? Math.min(...candidates) : null;
    },
    onTriggerEnter(key, nowMs) {
      if (cooldownDeadlineMs !== null && nowMs >= cooldownDeadlineMs) {
        warm = false;
        cooldownDeadlineMs = null;
      }
      pointerInTrigger = true;
      closeDeadlineMs = null;
      cooldownDeadlineMs = null;

      if (activeKey === key) {
        pendingKey = null;
        openDeadlineMs = null;
        return { type: "none" };
      }
      if (warm || warmupDelayMs === 0) {
        pendingKey = null;
        openDeadlineMs = null;
        warm = true;
        activeKey = key;
        return { type: "open", key };
      }
      pendingKey = key;
      openDeadlineMs = nowMs + warmupDelayMs;
      return { type: "none" };
    },
    onTriggerLeave(nowMs) {
      pointerInTrigger = false;
      pendingKey = null;
      openDeadlineMs = null;
      return maybeScheduleClose(nowMs);
    },
    onContentEnter(_nowMs) {
      pointerInContent = true;
      closeDeadlineMs = null;
      cooldownDeadlineMs = null;
      return { type: "none" };
    },
    onContentLeave(nowMs) {
      pointerInContent = false;
      return maybeScheduleClose(nowMs);
    },
    dismissImmediate(nowMs) {
      pointerInTrigger = false;
      pointerInContent = false;
      pendingKey = null;
      openDeadlineMs = null;
      closeDeadlineMs = null;
      if (activeKey !== null) {
        const closed = activeKey;
        activeKey = null;
        startCooldown(nowMs);
        return { type: "close", key: closed };
      }
      return { type: "none" };
    },
    tick(nowMs) {
      if (openDeadlineMs !== null && nowMs >= openDeadlineMs) {
        openDeadlineMs = null;
        if (pendingKey !== null) {
          const key = pendingKey;
          pendingKey = null;
          warm = true;
          activeKey = key;
          return { type: "open", key };
        }
      }
      if (closeDeadlineMs !== null && nowMs >= closeDeadlineMs) {
        closeDeadlineMs = null;
        if (!pointerInTrigger && !pointerInContent && activeKey !== null) {
          const closed = activeKey;
          activeKey = null;
          startCooldown(nowMs);
          return { type: "close", key: closed };
        }
      }
      if (cooldownDeadlineMs !== null && nowMs >= cooldownDeadlineMs) {
        cooldownDeadlineMs = null;
        if (activeKey === null) {
          warm = false;
        }
      }
      return { type: "none" };
    },
    reset() {
      activeKey = null;
      pendingKey = null;
      warm = false;
      pointerInTrigger = false;
      pointerInContent = false;
      openDeadlineMs = null;
      closeDeadlineMs = null;
      cooldownDeadlineMs = null;
    },
  };
}

export interface Point2D {
  x: number;
  y: number;
}

export type SubmenuSide = "right" | "left";

export interface SubmenuBounds {
  x: number;
  y: number;
  width: number;
  height: number;
  side: SubmenuSide;
}

export function pointInTriangle(
  p: Point2D,
  a: Point2D,
  b: Point2D,
  c: Point2D
): boolean {
  if (
    !Number.isFinite(p.x) ||
    !Number.isFinite(p.y) ||
    !Number.isFinite(a.x) ||
    !Number.isFinite(a.y) ||
    !Number.isFinite(b.x) ||
    !Number.isFinite(b.y) ||
    !Number.isFinite(c.x) ||
    !Number.isFinite(c.y)
  ) {
    return false;
  }
  const cross = (p1: Point2D, p2: Point2D, p3: Point2D) =>
    (p1.x - p3.x) * (p2.y - p3.y) - (p2.x - p3.x) * (p1.y - p3.y);
  if (Math.abs(cross(a, b, c)) <= 1e-9) return false;
  const d1 = cross(p, a, b);
  const d2 = cross(p, b, c);
  const d3 = cross(p, c, a);
  const hasNeg = d1 < -1e-9 || d2 < -1e-9 || d3 < -1e-9;
  const hasPos = d1 > 1e-9 || d2 > 1e-9 || d3 > 1e-9;
  return !(hasNeg && hasPos);
}

export function pointInSafeTriangle(
  cursor: Point2D,
  prevCursor: Point2D,
  submenu: SubmenuBounds
): boolean {
  if (submenu.side === "right" && cursor.x <= prevCursor.x) return false;
  if (submenu.side === "left" && cursor.x >= prevCursor.x) return false;
  const edgeX =
    submenu.side === "right"
      ? submenu.x
      : submenu.x + Math.max(0, submenu.width);
  const top: Point2D = { x: edgeX, y: submenu.y };
  const bottom: Point2D = {
    x: edgeX,
    y: submenu.y + Math.max(0, submenu.height),
  };
  return pointInTriangle(cursor, prevCursor, top, bottom);
}
