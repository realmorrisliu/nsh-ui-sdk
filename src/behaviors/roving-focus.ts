import type { KeyEvent, ViewRef } from "nsh";
import type { BaseSlotProps, Part, PrimitiveContext } from "../kernel/types";
import { createOrder } from "../nsh/order";
import { isComposingKeyEvent } from "./typeahead";

export type RovingOrientation = "horizontal" | "vertical" | "both";
export type RovingDir = "ltr" | "rtl";

export interface RovingFocusOptions<
  State extends object,
  Props = any,
> {
  /** State key holding the active/tab-stop item key (`string | null`). */
  key: keyof State & string;
  /** Which arrow keys navigate between items (default: `"horizontal"`). */
  orientation?: () => RovingOrientation;
  /** Reading direction (`"ltr"` or `"rtl"`, swaps Left/Right in horizontal orientation). */
  dir?: () => RovingDir;
  /** Whether arrow navigation wraps from last to first (default: `true`). */
  loop?: () => boolean;
  /** Whether an item is disabled and skipped during navigation. */
  disabled?: (item: { key: string; props: Props }) => boolean;
  /** Optional hook called when focus moves to an item (e.g. automatic tab activation). */
  onMove?: (key: string, event: KeyEvent) => void;
  /** Keys captured via NSH `captureKeys` on each item. */
  captureKeys?: () => readonly string[];
}

export interface RovingFocus<Props extends BaseSlotProps = any> {
  focusable(state: Record<string, any>, part: Part<any, any, Props>): boolean;
  setStop(key: string | null): void;
  /**
   * Imperatively updates an item's explicit numeric `order` (for headless callers
   * that reorder items without updating `part.props.order`).
   */
  setOrder(key: string, order: number | undefined): void;
  move(step: "previous" | "next" | "first" | "last", event?: KeyEvent): string | null;
  onKeyDown(part: Part<any, any, Props>, event: KeyEvent): void;
  captureKeys(): readonly string[];
  bind(ref: ViewRef, part: Part<any, any, Props>): () => void;
  order(): readonly { key: string; ref: ViewRef; props: Props }[];
}

/**
 * Roving focus (tab-stop) behavior for NSH: maintains a single `focusable` stop
 * across a collection of items, navigates with arrow keys / Home / End, skips
 * disabled items, calls `ViewRef.focus()` & `reveal()`, and falls back cleanly
 * when the current stop unmounts.
 *
 * ### Ordering in TSX (`order` prop)
 * Items default to mount sequence. Whenever items are dynamically reordered
 * (e.g. sorting/dragging inside `<Each>`) or conditionally inserted ahead of
 * existing siblings (`<If>`), pass a finite numeric `order` prop (such as
 * `order={index}`). `createRovingFocus` reads `part.props.order` and
 * `part.props.disabled` live on every navigation step so in-place reorders take
 * effect immediately without remounting `ViewRef`s.
 */
export function createRovingFocus<
  State extends Record<string, any>,
  Props extends { id?: string; disabled?: boolean; order?: number } = any,
>(
  context: PrimitiveContext<any, State, string>,
  options: RovingFocusOptions<State, Props>
): RovingFocus<Props> {
  const ordered = createOrder<{
    key: string;
    ref: ViewRef;
    readonly props: Props;
    readonly order?: number;
  }>();

  const orientation = options.orientation ?? (() => "horizontal");
  const readingDir = options.dir ?? (() => "ltr");
  const loop = options.loop ?? (() => true);
  const isItemDisabled =
    options.disabled ?? ((item) => Boolean(item.props?.disabled));

  const enabledItems = () =>
    ordered.items().filter((item) => !isItemDisabled(item));

  const currentStop = (state: Record<string, any>): string | null => {
    const val = state[options.key];
    if (typeof val === "string" && val.length > 0) {
      const entry = ordered.get(val);
      if (!entry || !isItemDisabled(entry)) {
        return val;
      }
    }
    const first = enabledItems()[0];
    return first ? first.key : null;
  };

  const setStop = (nextKey: string | null) => {
    context.store.set({ [options.key]: nextKey } as Partial<State>);
  };

  const moveTo = (
    target: { key: string; ref: ViewRef } | undefined,
    event?: KeyEvent
  ): string | null => {
    if (!target) return null;
    setStop(target.key);
    target.ref.focus();
    target.ref.reveal({ vertical: "nearest", horizontal: "nearest" });
    if (event) {
      options.onMove?.(target.key, event);
    }
    return target.key;
  };

  const move = (
    step: "previous" | "next" | "first" | "last",
    event?: KeyEvent
  ): string | null => {
    const items = enabledItems();
    if (items.length === 0) return null;

    if (step === "first") return moveTo(items[0], event);
    if (step === "last") return moveTo(items[items.length - 1], event);

    const activeKey = currentStop(context.store.get());
    const idx = activeKey ? items.findIndex((item) => item.key === activeKey) : -1;
    const delta = step === "next" ? 1 : -1;

    if (idx < 0) {
      return moveTo(step === "next" ? items[0] : items[items.length - 1], event);
    }

    let nextIdx = idx + delta;
    if (loop()) {
      nextIdx = (nextIdx + items.length) % items.length;
    } else {
      nextIdx = Math.max(0, Math.min(items.length - 1, nextIdx));
    }

    if (nextIdx === idx && !loop()) {
      return items[idx].key;
    }
    return moveTo(items[nextIdx], event);
  };

  const captureKeys = () => {
    if (options.captureKeys) return options.captureKeys();
    const dir = orientation();
    if (dir === "horizontal") return ["left", "right", "home", "end"];
    if (dir === "vertical") return ["up", "down", "home", "end"];
    return ["left", "right", "up", "down", "home", "end"];
  };

  const onKeyDown = (part: Part<any, any, Props>, event: KeyEvent) => {
    if (isComposingKeyEvent(event)) return;
    const dir = orientation();
    const isRtl = readingDir() === "rtl";
    const key = event.key;
    if (key === "Home") {
      move("first", event);
      return;
    }
    if (key === "End") {
      move("last", event);
      return;
    }
    if (dir === "horizontal" || dir === "both") {
      if (key === "ArrowLeft") {
        setStop(part.key);
        move(isRtl ? "next" : "previous", event);
        return;
      }
      if (key === "ArrowRight") {
        setStop(part.key);
        move(isRtl ? "previous" : "next", event);
        return;
      }
    }
    if (dir === "vertical" || dir === "both") {
      if (key === "ArrowUp") {
        setStop(part.key);
        move("previous", event);
        return;
      }
      if (key === "ArrowDown") {
        setStop(part.key);
        move("next", event);
        return;
      }
    }
  };

  context.onDestroy(() => {
    ordered.clear();
  });

  return {
    focusable(state, part) {
      if (isItemDisabled({ key: part.key, props: part.props })) {
        return false;
      }
      const stop = currentStop(state);
      return stop === part.key;
    },
    setStop,
    setOrder(key, order) {
      ordered.setOrder(key, order);
    },
    move,
    onKeyDown,
    captureKeys,
    order() {
      return ordered.items();
    },
    bind(ref, part) {
      // Read `part.props` and `part.props?.order` dynamically via getters so
      // in-place prop updates (reorders, dynamic disabled toggles) take effect
      // without requiring a ViewRef unmount/remount.
      const entry = {
        key: part.key,
        ref,
        get props() {
          return part.props;
        },
        get order() {
          return part.props?.order;
        },
      };
      const unregister = ordered.register(entry);
      if (
        context.store.get()[options.key] == null &&
        !isItemDisabled({ key: part.key, props: part.props })
      ) {
        setStop(part.key);
      }

      return () => {
        const wasStop = context.store.get()[options.key] === part.key;
        unregister();
        if (wasStop) {
          const fallback = enabledItems()[0];
          setStop(fallback ? fallback.key : null);
        }
      };
    },
  };
}
