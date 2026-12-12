import type { ViewRef } from "nsh";
import { connectController } from "./controller";
import { createChangeDetails, resolveSource } from "./details";
import { createStore, sameValue } from "./store";
import type {
  AnySlot,
  BaseSlotProps,
  Feature,
  FeatureContext,
  Part,
  Primitive,
  PrimitiveContext,
  PrimitiveDefinition,
  PrimitiveInstance,
  SlotBinding,
  SlotDefinition,
  SlotFactory,
  SlotProps,
} from "./types";
import { watchers, watchWhileKept } from "./watchers";

const DEFAULT_CONTROLLED = ["open", "value", "checked"];

const EVENT_BINDING_KEYS = new Set<string>([
  "onPress",
  "onLongPress",
  "onPressDown",
  "onPressUp",
  "onKeyDown",
  "onKeyUp",
  "onFocus",
  "onBlur",
  "onFocusIn",
  "onFocusOut",
  "onMouseEnter",
  "onMouseLeave",
  "onLayout",
  "onPanStart",
  "onPanEnd",
  "onChange",
  "onSubmit",
  "onPressOutside",
  "onCancel",
  "onPosition",
  "onScroll",
  "onScrollEnd",
]);

export function keyOf(props: BaseSlotProps & { value?: unknown } = {}): string {
  if (props.id !== undefined) return String(props.id);
  if (props.value !== undefined && props.value !== null) {
    return String(props.value);
  }
  return "";
}

function scheduleMicrotask(fn: () => void) {
  if (typeof queueMicrotask === "function") {
    queueMicrotask(fn);
  } else {
    Promise.resolve().then(fn);
  }
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  if (typeof v !== "object" || v === null) return false;
  const proto = Object.getPrototypeOf(v);
  return proto === Object.prototype || proto === null;
}

function mergeCaptureKeys(
  a: SlotBinding["captureKeys"],
  b: SlotBinding["captureKeys"]
): SlotBinding["captureKeys"] {
  if (!a || a === "none") return b;
  if (!b || b === "none") return a;
  if (a === "all" || b === "all") return "all";
  if (a === "text" || b === "text") return "text";
  return [...new Set([...a, ...b])];
}

function mergeSlotBindings(base: SlotBinding, ext: SlotBinding): SlotBinding {
  const out: Record<string, unknown> = { ...base };
  for (const key of Object.keys(ext)) {
    const extVal = (ext as Record<string, unknown>)[key];
    if (extVal === undefined) continue;
    const baseVal = out[key];

    if (key === "accessibilityState" && isPlainObject(baseVal) && isPlainObject(extVal)) {
      out[key] = { ...baseVal, ...extVal };
    } else if (key === "captureKeys") {
      out[key] = mergeCaptureKeys(
        baseVal as SlotBinding["captureKeys"],
        extVal as SlotBinding["captureKeys"]
      );
    } else if (
      EVENT_BINDING_KEYS.has(key) &&
      typeof baseVal === "function" &&
      typeof extVal === "function"
    ) {
      const fnA = baseVal as (...args: unknown[]) => void;
      const fnB = extVal as (...args: unknown[]) => void;
      out[key] = (...args: unknown[]) => {
        fnA(...args);
        fnB(...args);
      };
    } else {
      out[key] = extVal;
    }
  }
  return out as SlotBinding;
}

function composeSlotPair(
  base: AnySlot | undefined,
  ext: Partial<AnySlot>
): AnySlot {
  if (!base) return { ...ext };
  return {
    props:
      base.props || ext.props
        ? { ...base.props, ...ext.props }
        : undefined,
    selects:
      base.selects || ext.selects
        ? { ...base.selects, ...ext.selects }
        : undefined,
    present:
      base.present && ext.present
        ? (state, part) => base.present!(state, part) && ext.present!(state, part)
        : (ext.present ?? base.present),
    state:
      base.state && ext.state
        ? (state, part) => {
            const a = base.state!(state, part);
            const b = ext.state!(state, part);
            if (isPlainObject(a) && isPlainObject(b)) {
              return { ...a, ...b };
            }
            return b;
          }
        : (ext.state ?? base.state),
    bindings:
      base.bindings && ext.bindings
        ? (state, part) =>
            mergeSlotBindings(base.bindings!(state, part), ext.bindings!(state, part))
        : (ext.bindings ?? base.bindings),
    press:
      base.press && ext.press
        ? (part, event) => {
            base.press!(part, event);
            ext.press!(part, event);
          }
        : (ext.press ?? base.press),
    bind:
      base.bind && ext.bind
        ? (ref, part) => {
            const cleanBase = base.bind!(ref, part);
            const cleanExt = ext.bind!(ref, part);
            return () => {
              if (typeof cleanExt === "function") cleanExt();
              if (typeof cleanBase === "function") cleanBase();
            };
          }
        : (ext.bind ?? base.bind),
  };
}

/**
 * Defines a composable primitive Feature extension that can be attached
 * to any compatible primitive instance via `instance.use(feature)` or
 * declared in `PrimitiveDefinition.features`.
 */
export function defineFeature<
  Options extends object = any,
  State extends object = any,
  Api extends object = any,
  Slots extends Record<string, AnySlot> = any,
  Ext extends Record<string, unknown> = Record<string, unknown>,
>(
  feature: Feature<Options, State, Api, Slots, Ext>
): Feature<Options, State, Api, Slots, Ext> {
  return feature;
}

/**
 * Defines a markup-free UI primitive composed of state, controlled sync,
 * composable behaviors (`api`), typed NSH slots, optional Feature extensions,
 * and optional Agent Bridge metadata.
 */
export function definePrimitive<
  Options extends object,
  State extends object,
  Api extends object,
  Slots extends Record<string, AnySlot>,
>(
  definition: PrimitiveDefinition<Options, State, Api, Slots>
): Primitive<Options, State, Api, Slots> {
  const slotFactory: SlotFactory<State, Api> = (def) => def;
  const templateSlots = definition.slots(slotFactory);
  const name = definition.name;
  const label = definition.label ?? name;

  type SlotKey = keyof Slots & string;

  return {
    name,
    label,
    definition,
    slots: templateSlots,
    create(initialOptions) {
      let options: Options = initialOptions;
      const id = initialOptions.id;
      const baseState = definition.state(options);
      const initialSync = definition.sync?.(options);
      const initialState = initialSync
        ? { ...baseState, ...initialSync }
        : baseState;

      const store = createStore(initialState, definition.live ?? []);
      const instanceSlots: Record<string, AnySlot> = { ...templateSlots };
      const slotExtensions = new Map<string, Partial<AnySlot>[]>();
      const slotChangeListeners = new Set<(slot: string) => void>();
      const refChangeListeners = new Set<(slot: string, key: string) => void>();
      const partsMap = new Map<string, Part<State, Api, any>>();
      const partLeases = new Map<string, number>();
      let sweepScheduled = false;
      const optionsListeners = new Set<(opts: Options) => void>();
      const pendingSyncEvents: Array<() => void> = [];
      let drainingSyncEvents = false;
      const destroyCallbacks = new Set<() => void>();
      const attachedFeatures = new Map<string, () => void>();
      const deferredFeatures: Feature<Options, State, Api, Slots>[] = [];
      const featureNames = new Set<string>();
      let asleep = Boolean(
        (initialOptions as { asleep?: boolean }).asleep ?? definition.asleep
      );
      let watchAttached = false;
      let destroyed = false;

      const scheduleSweep = () => {
        if (sweepScheduled || destroyed) return;
        sweepScheduled = true;
        scheduleMicrotask(() => {
          sweepScheduled = false;
          if (destroyed) return;
          for (const [mapKey, entry] of partsMap) {
            if ((partLeases.get(mapKey) ?? 0) === 0 && entry.ref === undefined) {
              partsMap.delete(mapKey);
            }
          }
        });
      };

      const notifyRefChange = (slot: string, key: string) => {
        for (const listener of [...refChangeListeners]) {
          listener(slot, key);
        }
      };

      const recomputeSlot = (slotName: string) => {
        const list = slotExtensions.get(slotName);
        const base = (templateSlots as Record<string, AnySlot>)[slotName];
        if (!list || list.length === 0) {
          if (base) {
            instanceSlots[slotName] = base;
          } else {
            delete instanceSlots[slotName];
          }
        } else {
          let current: AnySlot | undefined = base;
          for (const ext of list) {
            current = composeSlotPair(current, ext);
          }
          if (current) {
            instanceSlots[slotName] = current;
          }
        }
        for (const listener of [...slotChangeListeners]) {
          listener(slotName);
        }
      };

      const controlledKeys =
        definition.controlled ??
        DEFAULT_CONTROLLED.filter((key) => key in initialState);
      const commitKeys = definition.commits ?? [];

      const context: PrimitiveContext<Options, State, string> = {
        id,
        label,
        store,
        options: () => options,
        onOptions(listener) {
          optionsListeners.add(listener);
          return () => optionsListeners.delete(listener);
        },
        onDestroy(cleanup) {
          if (destroyed) {
            cleanup();
            return;
          }
          destroyCallbacks.add(cleanup);
        },
        ref(slot, key) {
          if (key !== undefined) {
            return partsMap.get(`${slot}:${key}`)?.ref;
          }
          for (const part of partsMap.values()) {
            if (part.slot === slot && part.ref) {
              return part.ref;
            }
          }
          return undefined;
        },
        refs(slot) {
          const out: { key: string; ref: ViewRef; props: any }[] = [];
          for (const part of partsMap.values()) {
            if (part.slot === slot && part.ref) {
              out.push({ key: part.key, ref: part.ref, props: part.props });
            }
          }
          return out;
        },
        parts() {
          return partsMap.values();
        },
      };

      const api = definition.api(context);

      const extendSlot = <S extends string>(
        slotName: S,
        extension: Partial<SlotDefinition<State, Api, any, any>>
      ): (() => void) => {
        let list = slotExtensions.get(slotName);
        if (!list) {
          list = [];
          slotExtensions.set(slotName, list);
        }
        list.push(extension as Partial<AnySlot>);
        recomputeSlot(slotName);

        let removed = false;
        return () => {
          if (removed) return;
          removed = true;
          const active = slotExtensions.get(slotName);
          if (!active) return;
          const idx = active.indexOf(extension as Partial<AnySlot>);
          if (idx >= 0) {
            active.splice(idx, 1);
            if (active.length === 0) {
              slotExtensions.delete(slotName);
            }
            recomputeSlot(slotName);
          }
        };
      };

      const extendApi = (methods: Record<string, unknown>): (() => void) => {
        const target = api as Record<string, unknown>;
        const previous = new Map<string, { existed: boolean; value: unknown }>();
        for (const key of Object.keys(methods)) {
          previous.set(key, {
            existed: Object.prototype.hasOwnProperty.call(target, key),
            value: target[key],
          });
          target[key] = methods[key];
        }
        let undone = false;
        return () => {
          if (undone) return;
          undone = true;
          for (const [key, prev] of previous) {
            if (prev.existed) {
              target[key] = prev.value;
            } else {
              delete target[key];
            }
          }
        };
      };

      const instance: PrimitiveInstance<Options, State, Api, Slots> = {
        id,
        name,
        label,
        store,
        api,
        slots: instanceSlots as Slots,
        partsMap,
        agent: definition.agent,
        controlledKeys,
        commitKeys,
        features: featureNames,
        options: () => options,
        syncOptions(next) {
          const prevOpts = options as Record<string, unknown>;
          const prevStore = store.get() as Record<string, unknown>;
          const currOpts = next as Record<string, unknown>;
          const effectivePending = (
            st: Record<string, unknown>,
            opts: Record<string, unknown>
          ): boolean => ("pending" in st ? st.pending : opts.pending) === true;
          const effectiveError = (
            st: Record<string, unknown>,
            opts: Record<string, unknown>
          ): string | null => {
            const raw = "error" in st ? st.error : opts.error;
            return typeof raw === "string" && raw.length > 0 ? raw : null;
          };
          const prevPending = effectivePending(prevStore, prevOpts);
          const prevError = effectiveError(prevStore, prevOpts);

          options = next;
          const synced = definition.sync?.(next);
          const storeWillCommit =
            Boolean(synced) &&
            Object.keys(synced as Record<string, unknown>).some(
              (k) =>
                !sameValue(prevStore[k], (synced as Record<string, unknown>)[k])
            );

          // Compute effective `pending` / `error` from the exact state `store.set()`
          // will commit (respecting its `sameValue` no-op check) and enqueue status +
          // option notifications BEFORE calling `store.set(synced)` while holding the
          // drain guard so reentrant `syncOptions()` calls drain strictly FIFO.
          const nextStore = storeWillCommit
            ? ({ ...prevStore, ...synced } as Record<string, unknown>)
            : prevStore;
          const syncSource = resolveSource("sync", "programmatic");
          const nextPending = effectivePending(nextStore, currOpts);
          if (prevPending !== nextPending) {
            pendingSyncEvents.push(() => {
              try {
                watchers.change?.(
                  id,
                  "pending",
                  nextPending,
                  createChangeDetails("sync", syncSource),
                  prevPending
                );
              } catch {
                // Isolate throwing status observers so option/controller listeners still run.
              }
            });
          }
          const nextError = effectiveError(nextStore, currOpts);
          if (prevError !== nextError) {
            pendingSyncEvents.push(() => {
              try {
                watchers.change?.(
                  id,
                  "error",
                  nextError,
                  createChangeDetails("sync", syncSource),
                  prevError
                );
              } catch {
                // Isolate throwing status observers so option/controller listeners still run.
              }
            });
          }
          pendingSyncEvents.push(() => {
            for (const listener of [...optionsListeners]) {
              listener(next);
            }
          });
          if (!drainingSyncEvents) {
            drainingSyncEvents = true;
            try {
              if (synced) {
                store.set(synced);
              }
              while (pendingSyncEvents.length > 0) {
                const emit = pendingSyncEvents.shift()!;
                emit();
              }
            } finally {
              // Discard any remaining queued notifications if a subscriber or options
              // listener threw so stale events never replay during a later unrelated sync.
              pendingSyncEvents.length = 0;
              drainingSyncEvents = false;
            }
          } else if (synced) {
            store.set(synced);
          }
        },
        part<S extends SlotKey>(
          slot: S,
          props: SlotProps<Slots[S]> = {} as SlotProps<Slots[S]>
        ) {
          const key = keyOf(props as BaseSlotProps & { value?: unknown });
          const mapKey = `${slot}:${key}`;
          let existing = partsMap.get(mapKey);
          if (!existing) {
            existing = {
              slot,
              key,
              mapKey,
              id,
              api,
              store,
              props,
              ref: undefined,
            };
            partsMap.set(mapKey, existing);
          } else {
            existing.props = props;
          }
          return existing as Part<State, Api, SlotProps<Slots[S]>>;
        },
        lease(part) {
          const mapKey = part.mapKey;
          partLeases.set(mapKey, (partLeases.get(mapKey) ?? 0) + 1);
          let released = false;
          return () => {
            if (released || destroyed) return;
            released = true;
            const next = (partLeases.get(mapKey) ?? 1) - 1;
            if (next <= 0) {
              partLeases.delete(mapKey);
              scheduleSweep();
            } else {
              partLeases.set(mapKey, next);
            }
          };
        },
        bindRef(part, ref) {
          part.ref = ref;
          if (!ref) {
            notifyRefChange(part.slot, part.key);
            return () => {};
          }
          if (asleep) {
            instance.wake();
          }
          const releaseRefLease = instance.lease(part);
          const slotDef = instanceSlots[part.slot];
          const clean = slotDef?.bind?.(ref, part);
          notifyRefChange(part.slot, part.key);
          return () => {
            if (typeof clean === "function") {
              clean();
            }
            if (part.ref === ref) {
              part.ref = undefined;
            }
            releaseRefLease();
            notifyRefChange(part.slot, part.key);
          };
        },
        onRefChange(listener) {
          refChangeListeners.add(listener);
          return () => refChangeListeners.delete(listener);
        },
        isAsleep() {
          return asleep;
        },
        wake() {
          if (!asleep || destroyed) return;
          asleep = false;
          const queued = deferredFeatures.splice(0, deferredFeatures.length);
          for (const feature of queued) {
            instance.use(feature);
          }
          if (!watchAttached) {
            watchAttached = true;
            const stopWatching = watchWhileKept(instance);
            destroyCallbacks.add(stopWatching);
          }
        },
        use(feature) {
          if (destroyed) {
            return () => {};
          }
          if (asleep) {
            if (!deferredFeatures.some((f) => f.name === feature.name)) {
              deferredFeatures.push(feature);
            }
            return () => {
              const idx = deferredFeatures.indexOf(feature);
              if (idx >= 0) {
                deferredFeatures.splice(idx, 1);
              }
              attachedFeatures.get(feature.name)?.();
            };
          }
          const existingDispose = attachedFeatures.get(feature.name);
          if (existingDispose) {
            return existingDispose;
          }

          const localCleanups: (() => void)[] = [];
          const featureCtx: FeatureContext<Options, State, Api, Slots> = {
            instance,
            id,
            store,
            api,
            options: () => options,
            onOptions(listener) {
              const off = context.onOptions(listener);
              localCleanups.push(off);
              return off;
            },
            onDestroy(cb) {
              localCleanups.push(cb);
            },
            extendSlot(slotName, ext) {
              const off = extendSlot(slotName, ext);
              localCleanups.push(off);
              return off;
            },
            extendApi(methods) {
              const off = extendApi(methods);
              localCleanups.push(off);
              return off;
            },
          };

          const result = feature.setup(featureCtx);
          if (typeof result === "function") {
            localCleanups.push(result);
          } else if (result && typeof result === "object") {
            if (result.api) {
              localCleanups.push(extendApi(result.api));
            }
            if (result.cleanup) {
              localCleanups.push(result.cleanup);
            }
          }

          let disposed = false;
          const dispose = () => {
            if (disposed) return;
            disposed = true;
            attachedFeatures.delete(feature.name);
            featureNames.delete(feature.name);
            destroyCallbacks.delete(dispose);
            for (let i = localCleanups.length - 1; i >= 0; i--) {
              localCleanups[i]();
            }
            localCleanups.length = 0;
          };

          attachedFeatures.set(feature.name, dispose);
          featureNames.add(feature.name);
          destroyCallbacks.add(dispose);
          return dispose;
        },
        onSlotsChange(listener) {
          slotChangeListeners.add(listener);
          return () => slotChangeListeners.delete(listener);
        },
        destroy() {
          if (destroyed) return;
          destroyed = true;
          for (const cb of [...destroyCallbacks]) {
            cb();
          }
          destroyCallbacks.clear();
          deferredFeatures.length = 0;
          attachedFeatures.clear();
          featureNames.clear();
          optionsListeners.clear();
          pendingSyncEvents.length = 0;
          slotChangeListeners.clear();
          refChangeListeners.clear();
          slotExtensions.clear();
          partLeases.clear();
          partsMap.clear();
        },
      };

      if (definition.features) {
        for (const feature of definition.features) {
          instance.use(feature);
        }
      }

      if (
        "controller" in options ||
        definition.options?.["controller" as keyof Options]
      ) {
        connectController(
          context as PrimitiveContext<{ controller?: unknown }, State, string>,
          api
        );
      }

      if (!asleep) {
        watchAttached = true;
        const stopWatching = watchWhileKept(instance);
        destroyCallbacks.add(stopWatching);
      }

      return instance;
    },
  };
}
