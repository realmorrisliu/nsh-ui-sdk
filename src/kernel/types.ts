import type {
  AccessibilityRole,
  AccessibilityState,
  Align,
  AnimatedValue,
  Bounds,
  KeyEvent,
  MouseEvent,
  OverlayPosition,
  PanActivation,
  PanEvent,
  Placement,
  Point,
  PressEvent,
  ScrollEvent,
  ViewRef,
} from "nsh";
import type { ChangeDetails, ChangeSource } from "./details";

export type PropKind =
  | "string"
  | "number"
  | "boolean"
  | "list"
  | "value"
  | "callback"
  | "action"
  | "id"
  | "key";

export type PropSpec = PropKind | { kind: PropKind; from?: string; required?: boolean };

export type OptionsSchema<Options> = {
  options?: { [K in keyof Options]?: PropSpec };
};

export interface BaseSlotProps {
  id?: string;
}

export interface SlotEvents {
  onPress?: (e: PressEvent) => void;
  onLongPress?: (e: PressEvent) => void;
  onPressDown?: (e: PressEvent) => void;
  onPressUp?: (e: PressEvent) => void;
  onKeyDown?: (e: KeyEvent) => void;
  onKeyUp?: (e: KeyEvent) => void;
  onFocus?: () => void;
  onBlur?: () => void;
  onFocusIn?: () => void;
  onFocusOut?: () => void;
  onMouseEnter?: (e: MouseEvent) => void;
  onMouseLeave?: (e: MouseEvent) => void;
  onLayout?: (e: { bounds: Bounds }) => void;
  onPanStart?: (e: PanEvent) => void;
  onPanEnd?: (e: PanEvent) => void;
}

/**
 * Common NSH native accessibility, focus, gesture, and interaction bindings
 * shared by all built-in host element targets.
 */
export interface CommonSlotBinding extends SlotEvents {
  role?: AccessibilityRole;
  accessibilityLabel?: string;
  accessibilityHint?: string;
  accessibilityDescription?: string;
  accessibilityState?: AccessibilityState;
  accessibilityValue?: {
    min?: number;
    max?: number;
    now?: number;
    text?: string;
  };
  accessibilityLiveRegion?: "none" | "polite" | "assertive";
  accessibilityControls?: ViewRef | null;
  accessibilityActiveDescendant?: ViewRef | null;
  focusable?: boolean;
  disabled?: boolean;
  captureKeys?: "none" | "all" | "text" | readonly string[];
  pan?: { x?: AnimatedValue; y?: AnimatedValue };
  panActivation?: PanActivation;
}

export interface ViewSlotBinding extends CommonSlotBinding {
  selectable?: boolean;
}

export interface InputSlotBinding extends CommonSlotBinding {
  value?: string;
  placeholder?: string;
  readonly?: boolean;
  masked?: boolean;
  onChange?: (e: { value: string }) => void;
  onSubmit?: (e: { text: string }) => void;
}

export interface OverlaySlotBinding extends CommonSlotBinding {
  anchor?: ViewRef | Point | Bounds | null;
  placement?: Placement;
  align?: Align;
  offset?: number;
  margin?: number;
  onPressOutside?: (e: { pagePosition: Point }) => void;
  onCancel?: () => void;
  onPosition?: (e: OverlayPosition) => void;
}

export interface ScrollSlotBinding extends CommonSlotBinding {
  horizontal?: boolean;
  scrollable?: boolean;
  onScroll?: (e: ScrollEvent) => void;
  onScrollEnd?: (e: { offset: Point }) => void;
}

export type BuiltinSlotTarget = "view" | "input" | "overlay" | "scroll";

export type SlotBindingFor<T extends BuiltinSlotTarget = "view"> =
  T extends "input"
    ? InputSlotBinding
    : T extends "overlay"
      ? OverlaySlotBinding
      : T extends "scroll"
        ? ScrollSlotBinding
        : ViewSlotBinding;

/**
 * Strongly-typed NSH native accessibility, focus, and interaction bindings
 * emitted by a primitive slot (replaces DOM `attrs` / `live` / `direct`).
 */
export interface SlotBinding
  extends ViewSlotBinding,
    InputSlotBinding,
    OverlaySlotBinding,
    ScrollSlotBinding {}

export type Listener<State extends object = any> = (
  changedKeys: readonly (keyof State & string)[],
  previous: State,
  liveOnly: boolean
) => void;

export type FanoutFn<State extends object = any> = (
  changedKeys: readonly (keyof State & string)[],
  previous: State,
  liveOnly: boolean
) => void;

export interface Store<State extends object> {
  get(): State;
  set(
    patch: Partial<State> | ((prev: State) => Partial<State>),
    options?: { silent?: boolean }
  ): readonly (keyof State & string)[];
  subscribe(listener: Listener<State>): () => void;
  setFanout(fn: FanoutFn<State> | undefined): void;
  version(): number;
}

export interface PartView<Api, Props> {
  readonly id: string;
  readonly key: string;
  readonly props: Props;
  readonly api: Api;
}

export interface Part<
  State extends object = any,
  Api = any,
  Props extends { id?: string } = any,
> {
  readonly slot: string;
  readonly key: string;
  readonly mapKey: string;
  readonly id: string;
  readonly api: Api;
  readonly store: Store<State>;
  props: Props;
  ref: ViewRef | undefined;
}

export interface SelectsSpec<
  State extends object = any,
  Api = any,
  Props = any,
> {
  [key: string]:
    | "*"
    | readonly unknown[]
    | ((part: PartView<Api, Props>) => readonly unknown[])
    | undefined;
}

export interface SlotDefinition<
  State extends object = any,
  Api = any,
  Props extends { id?: string } = { id?: string },
  SlotState = State,
> {
  /** Optional explicit props schema for documentation and agent validation. */
  props?: { [K in keyof Props]?: PropSpec };
  /** Conditional rendering predicate (like `present: (s) => s.open`). */
  present?: (state: State, part: PartView<Api, Props>) => boolean;
  /** Projects primitive state into the slot's render state (passed to JSX children/render props). */
  state?: (state: State, part: PartView<Api, Props>) => SlotState;
  /** Optional O(1) key/value subscription narrowing for long lists. */
  selects?: SelectsSpec<State, Api, Props>;
  /** Produces typed NSH native accessibility, focus, and event bindings. */
  bindings?: (
    state: State,
    part: Part<State, Api, Props>
  ) => SlotBinding;
  /** Shorthand press handler bound to `onPress` unless disabled. */
  press?: (part: Part<State, Api, Props>, event: unknown) => void;
  /** Runs when the NSH `ViewRef` mounts; optional cleanup runs on unmount. */
  bind?: (
    ref: ViewRef,
    part: Part<State, Api, Props>
  ) => void | (() => void);
}

export type SlotFactory<State extends object, Api> = <
  Props extends object = BaseSlotProps,
  SlotState = State,
>(
  def: SlotDefinition<State, Api, Props & BaseSlotProps, SlotState>
) => SlotDefinition<State, Api, Props & BaseSlotProps, SlotState>;

export type SlotProps<S> =
  S extends SlotDefinition<any, any, infer P, any> ? P : BaseSlotProps;

export type SlotStateOf<S> =
  S extends SlotDefinition<any, any, any, infer SS> ? SS : unknown;

export interface PrimitiveContext<
  Options extends object = any,
  State extends object = any,
  Slot extends string = string,
> {
  readonly id: string;
  readonly label: string;
  readonly store: Store<State>;
  options(): Options;
  onOptions(listener: (options: Options) => void): () => void;
  onDestroy(cleanup: () => void): void;
  ref(slot: Slot, key?: string): ViewRef | undefined;
  refs(slot: Slot): { key: string; ref: ViewRef; props: any }[];
  parts(): Iterable<Part<State, any, any>>;
}

export interface AgentItem {
  value: string;
  label: string;
  disabled?: boolean;
}

export interface AgentSurface<State extends object = any, Api = any> {
  /** API method names exposed to `agent.act()`. */
  actions?: string[];
  /** True when valid values must come from `items`. */
  closed?: boolean;
  /** Extract structured options/items for snapshot & query. */
  items?: (api: Api, state: State) => AgentItem[];
  /** True when hidden panels/content become visible when activated (e.g. Tabs). */
  reveals?: boolean;
  /** Whether the component should currently appear in snapshots. */
  shown?: (state: State) => boolean;
  /** Whether values must be redacted as `"[redacted]"`. */
  secret?: boolean;
  /** Optional readable label fallback if no accessibilityLabel is given. */
  label?: (options: any, state: State) => string | undefined;
  /** Optional readable text summary (e.g. dialog title, list summary). */
  text?: (state: State, api: Api) => string[] | undefined;
}

export type AnySlot = SlotDefinition<any, any, any, any>;

export interface FeatureContext<
  Options extends object = any,
  State extends object = any,
  Api extends object = any,
  Slots extends Record<string, AnySlot> = any,
> {
  readonly instance: PrimitiveInstance<Options, State, Api, Slots>;
  readonly id: string;
  readonly store: Store<State>;
  readonly api: Api;
  options(): Options;
  onOptions(listener: (options: Options) => void): () => void;
  onDestroy(cleanup: () => void): void;
  /** Extends an existing slot's bindings/hooks or registers a new slot on this instance. */
  extendSlot<S extends string>(
    slot: S,
    extension: Partial<SlotDefinition<State, Api, any, any>>
  ): () => void;
  /** Attaches additional methods onto this instance's API (restored on dispose). */
  extendApi(methods: Record<string, unknown>): () => void;
}

export interface FeatureSetupResult<
  Ext extends Record<string, unknown> = Record<string, unknown>,
> {
  api?: Ext;
  cleanup?: () => void;
}

export interface Feature<
  Options extends object = any,
  State extends object = any,
  Api extends object = any,
  Slots extends Record<string, AnySlot> = any,
  Ext extends Record<string, unknown> = Record<string, unknown>,
> {
  readonly name: string;
  setup(
    context: FeatureContext<Options, State, Api, Slots>
  ): void | (() => void) | FeatureSetupResult<Ext>;
}

export interface PrimitiveDefinition<
  Options extends object,
  State extends object,
  Api extends object,
  Slots extends Record<string, AnySlot>,
> {
  name: string;
  label?: string;
  options?: { [K in keyof Options]?: PropSpec };
  state: (options: Options) => State;
  live?: (keyof State & string)[];
  sync?: (options: Options) => Partial<State>;
  controlled?: (keyof State & string)[];
  commits?: (keyof State & string)[];
  api: (context: PrimitiveContext<Options, State, string>) => Api;
  slots: (slot: SlotFactory<State, NoInfer<Api>>) => Slots;
  features?: readonly Feature<Options, State, NoInfer<Api>, NoInfer<Slots>>[];
  agent?: AgentSurface<NoInfer<State>, NoInfer<Api>>;
  /** When true, defers feature setup and registry watching until `wake()` or slot mount. */
  asleep?: boolean;
}

export interface PrimitiveInstance<
  Options extends object = any,
  State extends object = any,
  Api extends object = any,
  Slots extends Record<string, any> = any,
> {
  readonly id: string;
  readonly name: string;
  readonly label: string;
  readonly store: Store<State>;
  readonly api: Api;
  readonly slots: Slots;
  readonly partsMap: ReadonlyMap<string, Part<State, Api, any>>;
  readonly agent?: AgentSurface<State, Api>;
  readonly controlledKeys: readonly string[];
  readonly commitKeys: readonly string[];
  readonly features: ReadonlySet<string>;
  options(): Options;
  syncOptions(next: Options): void;
  part<S extends keyof Slots & string>(
    slot: S,
    props?: SlotProps<Slots[S]>
  ): Part<State, Api, SlotProps<Slots[S]>>;
  /** Holds an active mount/render lease on `part` so unused parts are swept on microtask. */
  lease(part: Part<State, Api, any>): () => void;
  bindRef(part: Part<State, Api, any>, ref: ViewRef | undefined): () => void;
  /** Subscribes to `bindRef` mount/unmount notifications across slots on this instance. */
  onRefChange(listener: (slot: string, key: string) => void): () => void;
  /** Attaches an optional Feature extension to this primitive instance. Returns a dispose function. */
  use<Ext extends Record<string, unknown> = Record<string, unknown>>(
    feature: Feature<Options, State, Api, Slots, Ext>
  ): () => void;
  /** Subscribes to dynamic slot definition updates (e.g. from `instance.use(feature)`). */
  onSlotsChange(listener: (slot: string) => void): () => void;
  /** Returns `true` when this primitive is still deferred in `asleep` mode. */
  isAsleep(): boolean;
  /** Wakes an `asleep` primitive, attaching deferred features and registering watchers. */
  wake(): void;
  destroy(): void;
}

export interface Primitive<
  Options extends object = any,
  State extends object = any,
  Api extends object = any,
  Slots extends Record<string, AnySlot> = any,
> {
  readonly name: string;
  readonly label: string;
  readonly definition: PrimitiveDefinition<Options, State, Api, Slots>;
  readonly slots: Slots;
  create(
    initialOptions: Options & { id: string; asleep?: boolean }
  ): PrimitiveInstance<Options, State, Api, Slots>;
}

export type OptionsOf<P> =
  P extends Primitive<infer O, any, any, any> ? O : never;
export type StateOf<P> =
  P extends Primitive<any, infer S, any, any> ? S : never;
export type ApiOf<P> =
  P extends Primitive<any, any, infer A, any> ? A : never;
export type SlotsOf<P> =
  P extends Primitive<any, any, any, infer SL> ? SL : never;
export type SlotName<P> = keyof SlotsOf<P> & string;
export type ChangeHandler<V, R extends string = string> = (
  value: V,
  details: ChangeDetails<R>
) => void;
export type ChangeSourceOf = ChangeSource;
