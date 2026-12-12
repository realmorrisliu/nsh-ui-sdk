import { declareOffPage, type OffPageDescriptor } from "../agent/index";
import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";
import { selects } from "../kernel/selects";

export type AccordionChangeReason = "trigger-press" | "keyboard" | "imperative";

export interface AccordionItemSlotProps {
  id?: string;
  value: string;
  label?: string;
  disabled?: boolean;
}

export type AccordionController = ReturnType<typeof createAccordionController>;

export function createAccordionController() {
  return createController<{
    getExpanded: () => string[];
    isExpanded: (key: string) => boolean;
    expand: (key: string, options?: ChangeOptions<AccordionChangeReason>) => boolean;
    collapse: (key: string, options?: ChangeOptions<AccordionChangeReason>) => boolean;
    toggle: (key: string, options?: ChangeOptions<AccordionChangeReason>) => boolean;
    setExpanded: (
      keys: string[],
      options?: ChangeOptions<AccordionChangeReason>
    ) => boolean;
  }>();
}

export interface AccordionOptions {
  type?: "single" | "multiple";
  collapsible?: boolean;
  expanded?: string[];
  defaultExpanded?: string[];
  onExpandedChange?: (
    expanded: string[],
    details: ChangeDetails<AccordionChangeReason>
  ) => void;
  disabled?: boolean;
  accessibilityLabel?: string;
  offPage?: OffPageDescriptor[];
  controller?: AccordionController;
}

export interface AccordionState {
  expanded: string[];
  disabled?: boolean;
}

export const accordion = definePrimitive({
  name: "accordion",
  options: {
    type: "string",
    collapsible: "boolean",
    expanded: "value",
    defaultExpanded: "value",
    onExpandedChange: "callback",
    disabled: "boolean",
    accessibilityLabel: "string",
    offPage: "value",
    controller: "value",
  },
  state: (options: AccordionOptions): AccordionState => ({
    expanded: [...(options.expanded ?? options.defaultExpanded ?? [])],
    disabled: options.disabled,
  }),
  controlled: ["expanded"],
  sync: (options) => {
    const patch: Partial<AccordionState> = {};
    if (options.expanded !== undefined) patch.expanded = [...options.expanded];
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => {
    const change = createChange<
      AccordionOptions,
      AccordionState,
      AccordionChangeReason
    >(context);

    const initialOffPage = context.options().offPage;
    if (Array.isArray(initialOffPage)) {
      for (const stub of initialOffPage) {
        const unsub = declareOffPage({
          ...stub,
          revealBy: stub.revealBy ?? context.id,
        });
        context.onDestroy(unsub);
      }
    }

    const setExpanded = (
      next: string[],
      opts: ChangeOptions<AccordionChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      const mode = context.options().type ?? "single";
      const normalized =
        mode === "single"
          ? next.length > 0
            ? [next[next.length - 1]]
            : []
          : Array.from(new Set(next));
      return change("expanded", normalized, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    const expand = (
      key: string,
      opts: ChangeOptions<AccordionChangeReason> = {}
    ): boolean => {
      const cur = context.store.get().expanded;
      if (cur.includes(key)) return true;
      const mode = context.options().type ?? "single";
      return setExpanded(mode === "single" ? [key] : [...cur, key], opts);
    };

    const collapse = (
      key: string,
      opts: ChangeOptions<AccordionChangeReason> = {}
    ): boolean => {
      const cur = context.store.get().expanded;
      if (!cur.includes(key)) return true;
      const mode = context.options().type ?? "single";
      const collapsible = context.options().collapsible ?? true;
      if (mode === "single" && !collapsible && cur.length <= 1) return false;
      return setExpanded(
        cur.filter((k) => k !== key),
        opts
      );
    };

    const toggle = (
      key: string,
      opts: ChangeOptions<AccordionChangeReason> = {}
    ): boolean => {
      return context.store.get().expanded.includes(key)
        ? collapse(key, opts)
        : expand(key, opts);
    };

    return {
      getExpanded: () => context.store.get().expanded,
      isExpanded: (key: string) => context.store.get().expanded.includes(key),
      expand,
      collapse,
      toggle,
      setExpanded,
      internal: {
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({
      bindings: (_state, part) => ({
        role: "group",
        accessibilityLabel: part.api.internal.options().accessibilityLabel,
      }),
    }),
    trigger: slot<AccordionItemSlotProps, { expanded: boolean }>({
      props: { value: "string", label: "string", disabled: "boolean" },
      selects: selects<AccordionState, any, AccordionItemSlotProps>({
        expanded: ({ key }) => [key],
      }),
      state: (state, part) => ({
        expanded: state.expanded.includes(part.key),
      }),
      bindings: (state, part) => {
        const disabled = Boolean(state.disabled || part.props.disabled);
        const expanded = state.expanded.includes(part.key);
        return {
          role: "button",
          focusable: !disabled,
          disabled,
          accessibilityLabel: part.props.label ?? part.key,
          accessibilityState: { expanded, disabled },
          captureKeys: ["enter", "space"],
          onKeyDown: (event) => {
            if (disabled) return;
            if (event.key === "Enter" || event.key === " ") {
              part.api.toggle(part.key, { reason: "keyboard", event });
            }
          },
        };
      },
      press: (part, event) => {
        if (!part.props.disabled) {
          part.api.toggle(part.key, { reason: "trigger-press", event });
        }
      },
    }),
    panel: slot<AccordionItemSlotProps, { expanded: boolean }>({
      props: { value: "string", label: "string" },
      present: (state, part) => state.expanded.includes(part.key),
      state: (state, part) => ({
        expanded: state.expanded.includes(part.key),
      }),
      bindings: (_state, part) => ({
        role: "region",
        accessibilityLabel: part.props.label ?? part.key,
      }),
    }),
  }),
  agent: {
    actions: ["expand", "collapse", "toggle", "setExpanded"],
    reveals: true,
    label: (opts: AccordionOptions) => opts.accessibilityLabel,
  },
});
