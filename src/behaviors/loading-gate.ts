/**
 * Pure loading-visibility state machine enforcing Kubai 017: `300ms` delay
 * before showing a loading indicator and `500ms` minimum hold once shown.
 */

export const DEFAULT_LOADING_DELAY_MS = 300;
export const DEFAULT_LOADING_MIN_HOLD_MS = 500;

export type LoadingPhase = "idle" | "pending" | "visible" | "holding";

export interface LoadingGateConfig {
  delayMs?: number;
  minHoldMs?: number;
}

export interface LoadingGate {
  phase(): LoadingPhase;
  isVisible(): boolean;
  isLoading(): boolean;
  begin(nowMs: number): boolean;
  end(nowMs: number): boolean;
  tick(nowMs: number): boolean;
  nextDeadlineMs(): number | null;
  reset(): void;
}

export function createLoadingGate(config: LoadingGateConfig = {}): LoadingGate {
  const delayMs = Math.max(0, config.delayMs ?? DEFAULT_LOADING_DELAY_MS);
  const minHoldMs = Math.max(0, config.minHoldMs ?? DEFAULT_LOADING_MIN_HOLD_MS);

  let phase: LoadingPhase = "idle";
  let startedAtMs: number | null = null;
  let shownAtMs: number | null = null;

  const isVisible = () => phase === "visible" || phase === "holding";

  return {
    phase: () => phase,
    isVisible,
    isLoading: () => phase === "pending" || phase === "visible",
    begin(nowMs) {
      if (phase === "idle") {
        startedAtMs = nowMs;
        if (delayMs === 0) {
          phase = "visible";
          shownAtMs = nowMs;
        } else {
          phase = "pending";
          shownAtMs = null;
        }
      } else if (phase === "holding") {
        phase = "visible";
      }
      return isVisible();
    },
    end(nowMs) {
      if (phase === "pending") {
        phase = "idle";
        startedAtMs = null;
        shownAtMs = null;
      } else if (phase === "visible") {
        const elapsed = shownAtMs === null ? minHoldMs : Math.max(0, nowMs - shownAtMs);
        if (elapsed >= minHoldMs) {
          phase = "idle";
          startedAtMs = null;
          shownAtMs = null;
        } else {
          phase = "holding";
        }
      }
      return isVisible();
    },
    tick(nowMs) {
      if (phase === "pending" && startedAtMs !== null && nowMs - startedAtMs >= delayMs) {
        phase = "visible";
        shownAtMs = Math.min(startedAtMs + delayMs, nowMs);
      } else if (phase === "holding" && shownAtMs !== null && nowMs - shownAtMs >= minHoldMs) {
        phase = "idle";
        startedAtMs = null;
        shownAtMs = null;
      }
      return isVisible();
    },
    nextDeadlineMs() {
      if (phase === "pending" && startedAtMs !== null) {
        return startedAtMs + delayMs;
      }
      if (phase === "holding" && shownAtMs !== null) {
        return shownAtMs + minHoldMs;
      }
      return null;
    },
    reset() {
      phase = "idle";
      startedAtMs = null;
      shownAtMs = null;
    },
  };
}
