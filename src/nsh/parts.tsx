import {
  type Accessor,
  type Bounds,
  type Context,
  type JSX,
  type KeyEvent,
  type MouseEvent,
  Overlay,
  type OverlayPosition,
  type OverlayProps,
  type PanEvent,
  type Point,
  type PressEvent,
  Scroll,
  type ScrollEvent,
  type ScrollProps,
  View,
  type ViewProps,
  type ViewRef,
  cleanup,
  context,
  effect,
  signal,
  split,
  untracked,
} from "nsh";
import { Input, type InputProps } from "nsh/base";
import { AgentScope } from "../agent/index";
import { captureScopeFor } from "../agent/registry";
import { keyOf as partKeyOf } from "../kernel/primitive";
import { subscribePart } from "../kernel/selects";
import { sameSlotBinding, sameSlotState } from "../kernel/store";
import type {
  ApiOf,
  BaseSlotProps,
  BuiltinSlotTarget,
  Feature,
  OptionsOf,
  Part,
  PartView,
  Primitive,
  PrimitiveInstance,
  PropSpec,
  SlotBinding,
  SlotDefinition,
  SlotProps,
  SlotStateOf,
  StateOf,
} from "../kernel/types";
import {
  invokeKeyDown,
  invokeKeyUp,
  invokeMouseEnter,
  invokeMouseLeave,
  invokePanEnd,
  invokePanStart,
  invokePress,
  mergeAccessibilityState,
  mergeCaptureKeys,
} from "./bindings";

let nextInstanceId = 1;

function makeInstanceId(name: string): string {
  return `${name}-${nextInstanceId++}`;
}

export interface PrimitiveHandle<P extends Primitive<any, any, any, any>> {
  readonly instance: PrimitiveInstance<OptionsOf<P>, StateOf<P>, ApiOf<P>>;
  readonly api: ApiOf<P>;
  readonly state: Accessor<StateOf<P>>;
}

/**
 * Instantiates a `definePrimitive` blueprint inside an NSH component,
 * synchronizing reactive options, maintaining a signal of its state,
 * attaching optional Feature extensions, and destroying it on component cleanup.
 */
export function usePrimitive<P extends Primitive<any, any, any, any>>(
  primitive: P,
  options: OptionsOf<P>,
  features?: readonly Feature<OptionsOf<P>, StateOf<P>, ApiOf<P>, any>[]
): PrimitiveHandle<P> {
  const initialOptions = untracked(() => ({ ...options }));
  const instance = primitive.create({
    ...initialOptions,
    id: makeInstanceId(primitive.name),
  });
  captureScopeFor(instance);

  if (features) {
    for (const feature of features) {
      instance.use(feature);
    }
  }

  const stateSignal = signal(instance.store.get());
  const unsub = instance.store.subscribe(() => {
    stateSignal.set(instance.store.get());
  });

  let firstSync = true;
  effect(() => {
    const next: Record<string, unknown> = {};
    for (const key of Object.keys(options)) {
      next[key] = (options as Record<string, unknown>)[key];
    }
    if (firstSync) {
      firstSync = false;
      return;
    }
    instance.syncOptions(next as OptionsOf<P>);
  });

  cleanup(() => {
    unsub();
    instance.destroy();
  });

  return {
    instance,
    api: instance.api,
    state: stateSignal,
  };
}

export type CustomSlotComponent<P = any> = (props: P) => JSX.Element;

export type SlotTarget = BuiltinSlotTarget | CustomSlotComponent<any>;

export type SlotElementMap<Slots extends Record<string, any>> = {
  [K in keyof Slots]?: SlotTarget;
};

type SlotHostProps<T extends SlotTarget> = T extends "input"
  ? Omit<InputProps, "children">
  : T extends "overlay"
    ? OverlayProps
    : T extends "scroll"
      ? ScrollProps
      : T extends CustomSlotComponent<infer P>
        ? P
        : ViewProps;

export type PartChildren<SlotState> =
  | JSX.Element
  | ((state: Accessor<SlotState>) => JSX.Element);

export type PartComponentProps<
  P extends Primitive<any, any, any, any>,
  S extends keyof P["slots"] & string,
  T extends SlotTarget = "view",
> = Omit<SlotHostProps<T>, "children" | keyof SlotProps<P["slots"][S]>> &
  SlotProps<P["slots"][S]> & {
    children?: PartChildren<SlotStateOf<P["slots"][S]>>;
  };

export type RootPartProps<
  P extends Primitive<any, any, any, any>,
  T extends SlotTarget = "view",
> = OptionsOf<P> &
  Omit<SlotHostProps<T>, "children" | keyof OptionsOf<P>> & {
    features?: readonly Feature<OptionsOf<P>, StateOf<P>, ApiOf<P>, any>[];
    children?: PartChildren<StateOf<P>>;
  };

function pascalCase(slot: string): string {
  return slot
    .split(/[-_]+/)
    .map((part) => (part ? part[0].toUpperCase() + part.slice(1) : ""))
    .join("");
}

const SLOT_HOST_KEYS = [
  "id",
  "value",
  "children",
  "ref",
  "role",
  "accessibilityLabel",
  "accessibilityHint",
  "accessibilityDescription",
  "accessibilityState",
  "accessibilityValue",
  "accessibilityLiveRegion",
  "accessibilityControls",
  "accessibilityActiveDescendant",
  "focusable",
  "disabled",
  "captureKeys",
  "pan",
  "panActivation",
  "selectable",
  "placeholder",
  "readonly",
  "masked",
  "horizontal",
  "scrollable",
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
  "onScroll",
  "onScrollEnd",
  "anchor",
  "placement",
  "align",
  "offset",
  "margin",
  "onPressOutside",
  "onCancel",
  "onPosition",
] as const;

interface SlotOwnProps extends SlotBinding {
  id?: string;
  children?: PartChildren<any>;
  ref?: ViewRef | ((ref: ViewRef) => void);
  [key: string]: unknown;
}

type SlotAncestorRecord = Record<string, Accessor<Record<string, unknown>>>;

function parseFromSpec(
  spec: PropSpec | undefined
): { slot: string; prop?: string } | undefined {
  if (!spec || typeof spec === "string" || !spec.from) return undefined;
  const dot = spec.from.indexOf(".");
  if (dot >= 0) {
    return { slot: spec.from.slice(0, dot), prop: spec.from.slice(dot + 1) };
  }
  return { slot: spec.from };
}

function assignRef(target: unknown, ref: ViewRef) {
  if (typeof target === "function") {
    (target as (r: ViewRef) => void)(ref);
  }
}

function readSlotView<State extends object, Api, Props extends BaseSlotProps>(
  slotDef: SlotDefinition<State, Api, Props, any>,
  state: State,
  part: Part<State, Api, Props>
) {
  const partView: PartView<Api, Props> = {
    id: part.id,
    key: part.key,
    props: part.props,
    api: part.api,
  };
  const present = slotDef.present ? slotDef.present(state, partView) : true;
  const projected = slotDef.state ? slotDef.state(state, partView) : state;
  const binding: SlotBinding = slotDef.bindings
    ? slotDef.bindings(state, part)
    : {};
  return { present, projected, binding };
}

function createSlotRenderer<
  P extends Primitive<any, any, any, any>,
  S extends keyof P["slots"] & string,
>(
  ctx: Context<PrimitiveInstance | undefined>,
  slotAncestorsCtx: Context<SlotAncestorRecord>,
  rootTestIdCtx: Context<(() => string | undefined) | undefined>,
  slotName: S,
  fallbackSlotDef: SlotDefinition<any, any, any, any>,
  target: SlotTarget,
  ownOptionKeys: readonly string[]
) {
  return function SlotComponent(props: Record<string, unknown>): JSX.Element {
    const instance = ctx();
    const getRootTestId = rootTestIdCtx();
    if (!instance) {
      throw new Error(
        `nsh-ui-sdk: <${pascalCase(slotName)}> must be rendered inside its Root component.`
      );
    }

    const activeSlotDef = (): SlotDefinition<any, any, any, any> =>
      (instance.slots as Record<string, SlotDefinition<any, any, any, any>>)[
        slotName
      ] ?? fallbackSlotDef;

    const slotPropSpec = activeSlotDef().props ?? {};
    const propKeys = Object.keys(slotPropSpec);
    const fromMap = new Map<string, { slot: string; prop?: string }>();
    for (const k of propKeys) {
      const parsed = parseFromSpec(slotPropSpec[k]);
      if (parsed) fromMap.set(k, parsed);
    }

    const splitKeys = [
      ...new Set([...SLOT_HOST_KEYS, ...ownOptionKeys, ...propKeys]),
    ];
    const [ownRaw, rest] = split(props, splitKeys);
    const own = ownRaw as SlotOwnProps;
    const parentAncestors = slotAncestorsCtx();

    const buildSlotProps = (): Record<string, unknown> => {
      const out: Record<string, unknown> = {};
      for (const k of propKeys) {
        if (own[k] !== undefined) {
          out[k] = own[k];
          continue;
        }
        const fromSpec = fromMap.get(k);
        if (fromSpec) {
          const parentGetter = parentAncestors[fromSpec.slot];
          if (parentGetter) {
            const parentProps = parentGetter();
            const sourceKey = fromSpec.prop ?? k;
            const inherited = parentProps[sourceKey];
            if (inherited !== undefined) {
              out[k] = inherited;
            }
          }
        }
      }
      if (own.id !== undefined) out.id = own.id;
      if (own.value !== undefined) out.value = own.value;
      if (own.disabled !== undefined) out.disabled = own.disabled;
      if (own.accessibilityLabel !== undefined) {
        out.accessibilityLabel = own.accessibilityLabel;
      }
      return out;
    };

    const initialSlotProps = untracked(buildSlotProps);
    const slotPropsSig = signal<Record<string, unknown>>(initialSlotProps);
    let part = instance.part(slotName, initialSlotProps as BaseSlotProps);
    let releaseLease = instance.lease(part);
    const initial = readSlotView(activeSlotDef(), instance.store.get(), part);

    const presentSig = signal<boolean>(initial.present);
    const stateSig = signal<unknown>(initial.projected);
    const bindingSig = signal<SlotBinding>(initial.binding);

    let lastProjected = initial.projected;
    let lastBinding = initial.binding;
    let latestBinding: SlotBinding = initial.binding;

    const refresh = () => {
      const next = readSlotView(activeSlotDef(), instance.store.get(), part);
      latestBinding = next.binding;
      presentSig.set(next.present);
      if (!sameSlotState(lastProjected, next.projected)) {
        lastProjected = next.projected;
        stateSig.set(next.projected);
      }
      if (!sameSlotBinding(lastBinding, next.binding)) {
        lastBinding = next.binding;
        bindingSig.set(next.binding);
      }
    };

    let unsub = subscribePart(
      instance.store,
      part,
      activeSlotDef().selects,
      refresh
    );
    const unsubSlots = instance.onSlotsChange((changedSlot) => {
      if (changedSlot === slotName) {
        unsub();
        unsub = subscribePart(
          instance.store,
          part,
          activeSlotDef().selects,
          refresh
        );
        refresh();
      }
    });
    const unsubRefChange = instance.onRefChange((changedSlot) => {
      if (changedSlot !== slotName) {
        refresh();
      }
    });

    let unbindRef: (() => void) | undefined;
    let firstEffect = true;
    effect(() => {
      const nextProps = buildSlotProps();
      const nextKey = partKeyOf(nextProps as BaseSlotProps & { value?: unknown });
      if (nextKey !== part.key) {
        unsub();
        const activeRef = part.ref;
        unbindRef?.();
        unbindRef = undefined;
        releaseLease();
        part = instance.part(slotName, nextProps as BaseSlotProps);
        releaseLease = instance.lease(part);
        unsub = subscribePart(
          instance.store,
          part,
          activeSlotDef().selects,
          refresh
        );
        if (activeRef) {
          unbindRef = instance.bindRef(part, activeRef);
        }
      } else {
        part.props = nextProps;
      }
      slotPropsSig.set(nextProps);
      if (firstEffect) {
        firstEffect = false;
        return;
      }
      refresh();
    });

    cleanup(() => {
      unsub();
      unsubSlots();
      unsubRefChange();
      unbindRef?.();
      unbindRef = undefined;
      releaseLease();
    });

    // Allocate every event wrapper ONCE per slot instance (no per-update closure allocations).
    // Handlers dispatch through `latestBinding` so fresh closures do not trigger `bindingSig`.
    const isDisabled = (): boolean | undefined =>
      own.disabled ?? bindingSig().disabled;

    const handleRef = (el: ViewRef) => {
      unbindRef?.();
      unbindRef = instance.bindRef(part, el);
      assignRef(own.ref, el);
    };

    const handlePress = (e: PressEvent) =>
      invokePress(part, activeSlotDef(), latestBinding, own.onPress, isDisabled(), e);

    const handleLongPress = (e: PressEvent) => {
      if (isDisabled()) return;
      latestBinding.onLongPress?.(e);
      own.onLongPress?.(e);
    };

    const handlePressDown = (e: PressEvent) => {
      if (isDisabled()) return;
      latestBinding.onPressDown?.(e);
      own.onPressDown?.(e);
    };

    const handlePressUp = (e: PressEvent) => {
      if (isDisabled()) return;
      latestBinding.onPressUp?.(e);
      own.onPressUp?.(e);
    };

    const handleKeyDown = (e: KeyEvent) =>
      invokeKeyDown(latestBinding, own.onKeyDown, isDisabled(), e);

    const handleKeyUp = (e: KeyEvent) =>
      invokeKeyUp(latestBinding, own.onKeyUp, isDisabled(), e);

    const handleFocus = () => {
      latestBinding.onFocus?.();
      own.onFocus?.();
    };

    const handleBlur = () => {
      latestBinding.onBlur?.();
      own.onBlur?.();
    };

    const handleFocusIn = () => {
      latestBinding.onFocusIn?.();
      own.onFocusIn?.();
    };

    const handleFocusOut = () => {
      latestBinding.onFocusOut?.();
      own.onFocusOut?.();
    };

    const handleMouseEnter = (e: MouseEvent) =>
      invokeMouseEnter(latestBinding, own.onMouseEnter, e);

    const handleMouseLeave = (e: MouseEvent) =>
      invokeMouseLeave(latestBinding, own.onMouseLeave, e);

    const handleLayout = (e: { bounds: Bounds }) => {
      latestBinding.onLayout?.(e);
      own.onLayout?.(e);
    };

    const handlePanStart = (e: PanEvent) =>
      invokePanStart(latestBinding, own.onPanStart, isDisabled(), e);

    const handlePanEnd = (e: PanEvent) =>
      invokePanEnd(latestBinding, own.onPanEnd, isDisabled(), e);

    const handleChange = (e: { value: string }) => {
      latestBinding.onChange?.(e);
      own.onChange?.(e);
    };

    const handleSubmit = (e: { text: string }) => {
      latestBinding.onSubmit?.(e);
      own.onSubmit?.(e);
    };

    const handlePressOutside = (e: { pagePosition: Point }) => {
      latestBinding.onPressOutside?.(e);
      own.onPressOutside?.(e);
    };

    const handleCancel = () => {
      latestBinding.onCancel?.();
      own.onCancel?.();
    };

    const handlePosition = (e: OverlayPosition) => {
      latestBinding.onPosition?.(e);
      own.onPosition?.(e);
    };

    const handleScroll = (e: ScrollEvent) => {
      latestBinding.onScroll?.(e);
      own.onScroll?.(e);
    };

    const handleScrollEnd = (e: { offset: Point }) => {
      latestBinding.onScrollEnd?.(e);
      own.onScrollEnd?.(e);
    };

    const nextAncestors: SlotAncestorRecord = {
      ...parentAncestors,
      [slotName]: slotPropsSig,
    };

    const resolveChildren = (): JSX.Element => {
      const children = own.children;
      if (typeof children === "function" && children.length > 0) {
        return (children as (s: Accessor<unknown>) => JSX.Element)(stateSig);
      }
      return children as JSX.Element;
    };

    const renderBody = (): JSX.Element => {
      const needsRevealScope = Boolean(
        activeSlotDef().present && instance.agent?.reveals && part.key
      );
      return (
        <slotAncestorsCtx.Provider value={nextAncestors}>
          {needsRevealScope ? (
            <AgentScope revealBy={instance} revealValue={part.key}>
              {resolveChildren()}
            </AgentScope>
          ) : (
            resolveChildren()
          )}
        </slotAncestorsCtx.Provider>
      );
    };

    const renderElement = (): JSX.Element => {
      const derivedTestId = (): string | undefined => {
        const explicitRestTestId = (rest as { testID?: string }).testID;
        if (typeof explicitRestTestId === "string") {
          const trimmed = explicitRestTestId.trim();
          return trimmed || undefined;
        }
        const rootTestId = getRootTestId
          ? getRootTestId()
          : (() => {
              const rootOpts = instance.options() as Record<string, unknown>;
              return typeof rootOpts.testID === "string" &&
                rootOpts.testID.trim()
                ? rootOpts.testID.trim()
                : undefined;
            })();
        if (slotName === "root") {
          return rootTestId;
        }
        const itemKey =
          typeof own.id === "string" && own.id.length > 0
            ? own.id
            : typeof own.value === "string" || typeof own.value === "number"
              ? String(own.value)
              : undefined;
        if (rootTestId && itemKey !== undefined) {
          if (
            slotName === "tab" ||
            slotName === "item" ||
            slotName === "option"
          ) {
            return `${rootTestId}.${itemKey}`;
          }
          if (slotName === "panel") {
            return `${rootTestId}.panel.${itemKey}`;
          }
        }
        return undefined;
      };

      if (target === "input") {
        const inputRest = rest as Omit<InputProps, "children">;
        return (
          <Input
            {...inputRest}
            testID={derivedTestId()}
            ref={handleRef}
            role={own.role ?? bindingSig().role}
            accessibilityLabel={
              own.accessibilityLabel ?? bindingSig().accessibilityLabel
            }
            accessibilityHint={
              own.accessibilityHint ?? bindingSig().accessibilityHint
            }
            accessibilityDescription={
              own.accessibilityDescription ??
              bindingSig().accessibilityDescription
            }
            accessibilityState={mergeAccessibilityState(
              bindingSig().accessibilityState,
              own.accessibilityState,
              isDisabled()
            )}
            accessibilityValue={
              own.accessibilityValue ?? bindingSig().accessibilityValue
            }
            accessibilityLiveRegion={
              own.accessibilityLiveRegion ??
              bindingSig().accessibilityLiveRegion
            }
            accessibilityControls={
              own.accessibilityControls ?? bindingSig().accessibilityControls
            }
            accessibilityActiveDescendant={
              own.accessibilityActiveDescendant ??
              bindingSig().accessibilityActiveDescendant
            }
            focusable={own.focusable ?? bindingSig().focusable}
            disabled={isDisabled()}
            captureKeys={mergeCaptureKeys(
              bindingSig().captureKeys,
              own.captureKeys
            )}
            value={own.value ?? bindingSig().value}
            placeholder={own.placeholder ?? bindingSig().placeholder}
            readonly={own.readonly ?? bindingSig().readonly}
            masked={own.masked ?? bindingSig().masked}
            onChange={own.onChange || bindingSig().onChange ? handleChange : undefined}
            onSubmit={own.onSubmit || bindingSig().onSubmit ? handleSubmit : undefined}
            onPress={
              own.onPress || bindingSig().onPress || activeSlotDef().press
                ? handlePress
                : undefined
            }
            onKeyDown={own.onKeyDown || bindingSig().onKeyDown ? handleKeyDown : undefined}
            onKeyUp={own.onKeyUp || bindingSig().onKeyUp ? handleKeyUp : undefined}
            onFocus={own.onFocus || bindingSig().onFocus ? handleFocus : undefined}
            onBlur={own.onBlur || bindingSig().onBlur ? handleBlur : undefined}
            onFocusIn={own.onFocusIn || bindingSig().onFocusIn ? handleFocusIn : undefined}
            onFocusOut={
              own.onFocusOut || bindingSig().onFocusOut ? handleFocusOut : undefined
            }
            onLayout={own.onLayout || bindingSig().onLayout ? handleLayout : undefined}
          />
        );
      }

      if (target === "overlay") {
        const overlayRest = rest as OverlayProps;
        return (
          <Overlay
            {...overlayRest}
            testID={derivedTestId()}
            ref={handleRef}
            anchor={own.anchor ?? bindingSig().anchor}
            placement={own.placement ?? bindingSig().placement}
            align={own.align ?? bindingSig().align}
            offset={own.offset ?? bindingSig().offset}
            margin={own.margin ?? bindingSig().margin}
            onPressOutside={
              own.onPressOutside || bindingSig().onPressOutside
                ? handlePressOutside
                : undefined
            }
            onCancel={own.onCancel || bindingSig().onCancel ? handleCancel : undefined}
            onPosition={
              own.onPosition || bindingSig().onPosition ? handlePosition : undefined
            }
            role={own.role ?? bindingSig().role}
            accessibilityLabel={
              own.accessibilityLabel ?? bindingSig().accessibilityLabel
            }
            accessibilityHint={
              own.accessibilityHint ?? bindingSig().accessibilityHint
            }
            accessibilityDescription={
              own.accessibilityDescription ??
              bindingSig().accessibilityDescription
            }
            accessibilityState={mergeAccessibilityState(
              bindingSig().accessibilityState,
              own.accessibilityState,
              isDisabled()
            )}
            accessibilityLiveRegion={
              own.accessibilityLiveRegion ??
              bindingSig().accessibilityLiveRegion
            }
            focusable={own.focusable ?? bindingSig().focusable}
            disabled={isDisabled()}
            captureKeys={mergeCaptureKeys(
              bindingSig().captureKeys,
              own.captureKeys
            )}
            onPress={
              own.onPress || bindingSig().onPress || activeSlotDef().press
                ? handlePress
                : undefined
            }
            onKeyDown={own.onKeyDown || bindingSig().onKeyDown ? handleKeyDown : undefined}
            onKeyUp={own.onKeyUp || bindingSig().onKeyUp ? handleKeyUp : undefined}
            onFocus={own.onFocus || bindingSig().onFocus ? handleFocus : undefined}
            onBlur={own.onBlur || bindingSig().onBlur ? handleBlur : undefined}
            onFocusIn={own.onFocusIn || bindingSig().onFocusIn ? handleFocusIn : undefined}
            onFocusOut={
              own.onFocusOut || bindingSig().onFocusOut ? handleFocusOut : undefined
            }
            onMouseEnter={
              own.onMouseEnter || bindingSig().onMouseEnter
                ? handleMouseEnter
                : undefined
            }
            onMouseLeave={
              own.onMouseLeave || bindingSig().onMouseLeave
                ? handleMouseLeave
                : undefined
            }
            onLayout={own.onLayout || bindingSig().onLayout ? handleLayout : undefined}
            onPanStart={
              own.onPanStart || bindingSig().onPanStart ? handlePanStart : undefined
            }
            onPanEnd={own.onPanEnd || bindingSig().onPanEnd ? handlePanEnd : undefined}
            pan={own.pan ?? bindingSig().pan}
            panActivation={own.panActivation ?? bindingSig().panActivation}
          >
            {renderBody()}
          </Overlay>
        );
      }

      if (target === "scroll") {
        const scrollRest = rest as ScrollProps;
        return (
          <Scroll
            {...scrollRest}
            testID={derivedTestId()}
            ref={handleRef}
            horizontal={own.horizontal ?? bindingSig().horizontal}
            scrollable={own.scrollable ?? bindingSig().scrollable}
            onScroll={own.onScroll || bindingSig().onScroll ? handleScroll : undefined}
            onScrollEnd={
              own.onScrollEnd || bindingSig().onScrollEnd ? handleScrollEnd : undefined
            }
            role={own.role ?? bindingSig().role}
            accessibilityLabel={
              own.accessibilityLabel ?? bindingSig().accessibilityLabel
            }
            accessibilityHint={
              own.accessibilityHint ?? bindingSig().accessibilityHint
            }
            accessibilityDescription={
              own.accessibilityDescription ??
              bindingSig().accessibilityDescription
            }
            accessibilityState={mergeAccessibilityState(
              bindingSig().accessibilityState,
              own.accessibilityState,
              isDisabled()
            )}
            accessibilityValue={
              own.accessibilityValue ?? bindingSig().accessibilityValue
            }
            accessibilityLiveRegion={
              own.accessibilityLiveRegion ??
              bindingSig().accessibilityLiveRegion
            }
            accessibilityControls={
              own.accessibilityControls ?? bindingSig().accessibilityControls
            }
            accessibilityActiveDescendant={
              own.accessibilityActiveDescendant ??
              bindingSig().accessibilityActiveDescendant
            }
            focusable={own.focusable ?? bindingSig().focusable}
            disabled={isDisabled()}
            captureKeys={mergeCaptureKeys(
              bindingSig().captureKeys,
              own.captureKeys
            )}
            onPress={
              own.onPress || bindingSig().onPress || activeSlotDef().press
                ? handlePress
                : undefined
            }
            onLongPress={
              own.onLongPress || bindingSig().onLongPress
                ? handleLongPress
                : undefined
            }
            onPressDown={
              own.onPressDown || bindingSig().onPressDown
                ? handlePressDown
                : undefined
            }
            onPressUp={
              own.onPressUp || bindingSig().onPressUp ? handlePressUp : undefined
            }
            onKeyDown={own.onKeyDown || bindingSig().onKeyDown ? handleKeyDown : undefined}
            onKeyUp={own.onKeyUp || bindingSig().onKeyUp ? handleKeyUp : undefined}
            onFocus={own.onFocus || bindingSig().onFocus ? handleFocus : undefined}
            onBlur={own.onBlur || bindingSig().onBlur ? handleBlur : undefined}
            onFocusIn={own.onFocusIn || bindingSig().onFocusIn ? handleFocusIn : undefined}
            onFocusOut={
              own.onFocusOut || bindingSig().onFocusOut ? handleFocusOut : undefined
            }
            onMouseEnter={
              own.onMouseEnter || bindingSig().onMouseEnter
                ? handleMouseEnter
                : undefined
            }
            onMouseLeave={
              own.onMouseLeave || bindingSig().onMouseLeave
                ? handleMouseLeave
                : undefined
            }
            onLayout={own.onLayout || bindingSig().onLayout ? handleLayout : undefined}
            onPanStart={
              own.onPanStart || bindingSig().onPanStart ? handlePanStart : undefined
            }
            onPanEnd={own.onPanEnd || bindingSig().onPanEnd ? handlePanEnd : undefined}
            pan={own.pan ?? bindingSig().pan}
            panActivation={own.panActivation ?? bindingSig().panActivation}
          >
            {renderBody()}
          </Scroll>
        );
      }

      if (typeof target === "function") {
        const CustomComponent = target;
        return (
          <CustomComponent
            {...rest}
            testID={derivedTestId()}
            ref={handleRef}
            role={own.role ?? bindingSig().role}
            accessibilityLabel={
              own.accessibilityLabel ?? bindingSig().accessibilityLabel
            }
            accessibilityHint={
              own.accessibilityHint ?? bindingSig().accessibilityHint
            }
            accessibilityDescription={
              own.accessibilityDescription ??
              bindingSig().accessibilityDescription
            }
            accessibilityState={mergeAccessibilityState(
              bindingSig().accessibilityState,
              own.accessibilityState,
              isDisabled()
            )}
            accessibilityValue={
              own.accessibilityValue ?? bindingSig().accessibilityValue
            }
            accessibilityLiveRegion={
              own.accessibilityLiveRegion ??
              bindingSig().accessibilityLiveRegion
            }
            accessibilityControls={
              own.accessibilityControls ?? bindingSig().accessibilityControls
            }
            accessibilityActiveDescendant={
              own.accessibilityActiveDescendant ??
              bindingSig().accessibilityActiveDescendant
            }
            focusable={own.focusable ?? bindingSig().focusable}
            disabled={isDisabled()}
            captureKeys={mergeCaptureKeys(
              bindingSig().captureKeys,
              own.captureKeys
            )}
            value={own.value ?? bindingSig().value}
            placeholder={own.placeholder ?? bindingSig().placeholder}
            readonly={own.readonly ?? bindingSig().readonly}
            masked={own.masked ?? bindingSig().masked}
            anchor={own.anchor ?? bindingSig().anchor}
            placement={own.placement ?? bindingSig().placement}
            align={own.align ?? bindingSig().align}
            offset={own.offset ?? bindingSig().offset}
            margin={own.margin ?? bindingSig().margin}
            pan={own.pan ?? bindingSig().pan}
            panActivation={own.panActivation ?? bindingSig().panActivation}
            onPress={
              own.onPress || bindingSig().onPress || activeSlotDef().press
                ? handlePress
                : undefined
            }
            onLongPress={
              own.onLongPress || bindingSig().onLongPress
                ? handleLongPress
                : undefined
            }
            onPressDown={
              own.onPressDown || bindingSig().onPressDown
                ? handlePressDown
                : undefined
            }
            onPressUp={
              own.onPressUp || bindingSig().onPressUp ? handlePressUp : undefined
            }
            onKeyDown={own.onKeyDown || bindingSig().onKeyDown ? handleKeyDown : undefined}
            onKeyUp={own.onKeyUp || bindingSig().onKeyUp ? handleKeyUp : undefined}
            onFocus={own.onFocus || bindingSig().onFocus ? handleFocus : undefined}
            onBlur={own.onBlur || bindingSig().onBlur ? handleBlur : undefined}
            onFocusIn={own.onFocusIn || bindingSig().onFocusIn ? handleFocusIn : undefined}
            onFocusOut={
              own.onFocusOut || bindingSig().onFocusOut ? handleFocusOut : undefined
            }
            onMouseEnter={
              own.onMouseEnter || bindingSig().onMouseEnter
                ? handleMouseEnter
                : undefined
            }
            onMouseLeave={
              own.onMouseLeave || bindingSig().onMouseLeave
                ? handleMouseLeave
                : undefined
            }
            onLayout={own.onLayout || bindingSig().onLayout ? handleLayout : undefined}
            onPanStart={
              own.onPanStart || bindingSig().onPanStart ? handlePanStart : undefined
            }
            onPanEnd={own.onPanEnd || bindingSig().onPanEnd ? handlePanEnd : undefined}
            onChange={own.onChange || bindingSig().onChange ? handleChange : undefined}
            onSubmit={own.onSubmit || bindingSig().onSubmit ? handleSubmit : undefined}
            onPressOutside={
              own.onPressOutside || bindingSig().onPressOutside
                ? handlePressOutside
                : undefined
            }
            onCancel={own.onCancel || bindingSig().onCancel ? handleCancel : undefined}
            onPosition={
              own.onPosition || bindingSig().onPosition ? handlePosition : undefined
            }
            onScroll={own.onScroll || bindingSig().onScroll ? handleScroll : undefined}
            onScrollEnd={
              own.onScrollEnd || bindingSig().onScrollEnd ? handleScrollEnd : undefined
            }
          >
            {renderBody()}
          </CustomComponent>
        );
      }

      const viewRest = rest as ViewProps;
      return (
        <View
          {...viewRest}
          testID={derivedTestId()}
          ref={handleRef}
          selectable={own.selectable ?? bindingSig().selectable}
          role={own.role ?? bindingSig().role}
          accessibilityLabel={
            own.accessibilityLabel ?? bindingSig().accessibilityLabel
          }
          accessibilityHint={
            own.accessibilityHint ?? bindingSig().accessibilityHint
          }
          accessibilityDescription={
            own.accessibilityDescription ??
            bindingSig().accessibilityDescription
          }
          accessibilityState={mergeAccessibilityState(
            bindingSig().accessibilityState,
            own.accessibilityState,
            isDisabled()
          )}
          accessibilityValue={
            own.accessibilityValue ?? bindingSig().accessibilityValue
          }
          accessibilityLiveRegion={
            own.accessibilityLiveRegion ??
            bindingSig().accessibilityLiveRegion
          }
          accessibilityControls={
            own.accessibilityControls ?? bindingSig().accessibilityControls
          }
          accessibilityActiveDescendant={
            own.accessibilityActiveDescendant ??
            bindingSig().accessibilityActiveDescendant
          }
          focusable={own.focusable ?? bindingSig().focusable}
          disabled={isDisabled()}
          captureKeys={mergeCaptureKeys(
            bindingSig().captureKeys,
            own.captureKeys
          )}
          pan={own.pan ?? bindingSig().pan}
          panActivation={own.panActivation ?? bindingSig().panActivation}
          onPress={
            own.onPress || bindingSig().onPress || activeSlotDef().press
              ? handlePress
              : undefined
          }
          onLongPress={
            own.onLongPress || bindingSig().onLongPress
              ? handleLongPress
              : undefined
          }
          onPressDown={
            own.onPressDown || bindingSig().onPressDown
              ? handlePressDown
              : undefined
          }
          onPressUp={
            own.onPressUp || bindingSig().onPressUp ? handlePressUp : undefined
          }
          onKeyDown={own.onKeyDown || bindingSig().onKeyDown ? handleKeyDown : undefined}
          onKeyUp={own.onKeyUp || bindingSig().onKeyUp ? handleKeyUp : undefined}
          onFocus={own.onFocus || bindingSig().onFocus ? handleFocus : undefined}
          onBlur={own.onBlur || bindingSig().onBlur ? handleBlur : undefined}
          onFocusIn={own.onFocusIn || bindingSig().onFocusIn ? handleFocusIn : undefined}
          onFocusOut={
            own.onFocusOut || bindingSig().onFocusOut ? handleFocusOut : undefined
          }
          onMouseEnter={
            own.onMouseEnter || bindingSig().onMouseEnter
              ? handleMouseEnter
              : undefined
          }
          onMouseLeave={
            own.onMouseLeave || bindingSig().onMouseLeave
              ? handleMouseLeave
              : undefined
          }
          onLayout={own.onLayout || bindingSig().onLayout ? handleLayout : undefined}
          onPanStart={
            own.onPanStart || bindingSig().onPanStart ? handlePanStart : undefined
          }
          onPanEnd={own.onPanEnd || bindingSig().onPanEnd ? handlePanEnd : undefined}
        >
          {renderBody()}
        </View>
      );
    };

    if (activeSlotDef().present) {
      return <If when={presentSig()}>{() => renderElement()}</If>;
    }
    return renderElement();
  };
}

export type PascalCase<S extends string> = S extends `${infer Head}-${infer Tail}`
  ? `${Capitalize<Head>}${PascalCase<Tail>}`
  : S extends `${infer Head}_${infer Tail}`
    ? `${Capitalize<Head>}${PascalCase<Tail>}`
    : Capitalize<S>;

export type PartsOf<
  P extends Primitive<any, any, any, any>,
  Map extends SlotElementMap<P["slots"]> = {},
> = {
  Root: (
    props: RootPartProps<
      P,
      "root" extends keyof Map
        ? NonNullable<Map["root"]> extends SlotTarget
          ? NonNullable<Map["root"]>
          : "view"
        : "view"
    >
  ) => JSX.Element;
} & {
  [K in Exclude<keyof P["slots"] & string, "root"> as PascalCase<K>]: (
    props: PartComponentProps<
      P,
      K,
      K extends keyof Map
        ? NonNullable<Map[K]> extends SlotTarget
          ? NonNullable<Map[K]>
          : "view"
        : "view"
    >
  ) => JSX.Element;
};

/**
 * Projects a `definePrimitive` definition into ready-to-use NSH TSX compound
 * components (`Root` plus each named slot in PascalCase).
 *
 * Slot targets accept `"view"`, `"input"`, `"overlay"`, `"scroll"`, or a custom
 * component function `(props) => JSX.Element` (such as an `nsh/base` component).
 */
export function createParts<
  P extends Primitive<any, any, any, any>,
  Map extends SlotElementMap<P["slots"]> = {},
>(primitive: P, targets: Map = {} as Map): PartsOf<P, Map> {
  const ctx = context<PrimitiveInstance | undefined>(undefined);
  const slotAncestorsCtx = context<SlotAncestorRecord>({});
  const rootTestIdCtx = context<(() => string | undefined) | undefined>(
    undefined
  );
  const optionKeys = Object.keys(primitive.definition.options ?? {});
  const targetMap = targets as Record<string, SlotTarget | undefined>;
  const rootTarget: SlotTarget = targetMap.root ?? "view";
  const rootSlotDef: SlotDefinition<any, any, any, any> =
    primitive.slots.root ?? {};

  const RootSlot = createSlotRenderer(
    ctx,
    slotAncestorsCtx,
    rootTestIdCtx,
    "root",
    rootSlotDef,
    rootTarget,
    optionKeys
  );

  const rootSplitKeys = [...new Set([...optionKeys, "features"])];

  function bindOptionsWithHostMeta(
    optProps: Record<string, unknown>,
    allProps: Record<string, unknown>
  ): Record<string, unknown> {
    const extraKeys = (["accessibilityLabel", "testID"] as const).filter(
      (k) => k in allProps && !(k in optProps)
    );
    if (extraKeys.length === 0) {
      return optProps;
    }
    const combined: Record<string, unknown> = {};
    for (const key of Object.keys(optProps)) {
      Object.defineProperty(combined, key, {
        enumerable: true,
        configurable: true,
        get: () => optProps[key],
      });
    }
    for (const key of extraKeys) {
      Object.defineProperty(combined, key, {
        enumerable: true,
        configurable: true,
        get: () => allProps[key],
      });
    }
    return combined;
  }

  function Root(props: Record<string, unknown>): JSX.Element {
    const [optAndFeatureProps, hostProps] = split(props, rootSplitKeys);
    const [featureOnly, optProps] = split(optAndFeatureProps, ["features"]);
    const primitiveOptions = bindOptionsWithHostMeta(optProps, props);
    const handle = usePrimitive(
      primitive,
      primitiveOptions as OptionsOf<P>,
      featureOnly.features as readonly Feature<any, any, any, any>[] | undefined
    );
    const readReactiveRootTestId = (): string | undefined => {
      const raw = props.testID;
      return typeof raw === "string" && raw.trim() ? raw.trim() : undefined;
    };
    return (
      <ctx.Provider value={handle.instance}>
        <rootTestIdCtx.Provider value={readReactiveRootTestId}>
          <RootSlot {...hostProps} />
        </rootTestIdCtx.Provider>
      </ctx.Provider>
    );
  }

  const out: Record<string, unknown> = { Root };

  for (const slotKey of Object.keys(primitive.slots)) {
    if (slotKey === "root") continue;
    const partName = pascalCase(slotKey);
    const target: SlotTarget = targetMap[slotKey] ?? "view";
    out[partName] = createSlotRenderer(
      ctx,
      slotAncestorsCtx,
      rootTestIdCtx,
      slotKey,
      primitive.slots[slotKey],
      target,
      []
    );
  }

  return out as PartsOf<P, Map>;
}
