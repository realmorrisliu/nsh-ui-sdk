import { createController } from "../kernel/controller";
import { definePrimitive } from "../kernel/primitive";

export type StatusLiveRegion = "none" | "polite" | "assertive";

export type StatusController = ReturnType<typeof createStatusController>;

export function createStatusController() {
  return createController<{
    getValue: () => string | undefined;
    getText: () => readonly string[];
    isBusy: () => boolean;
  }>();
}

export interface StatusOptions {
  value?: string;
  text?: string | readonly string[];
  busy?: boolean;
  liveRegion?: StatusLiveRegion;
  disabled?: boolean;
  pending?: boolean;
  error?: string;
  accessibilityLabel?: string;
  accessibilityDescription?: string;
  controller?: StatusController;
}

export interface StatusState {
  value?: string;
  text: readonly string[];
  busy: boolean;
  disabled?: boolean;
}

function normalizeText(text: string | readonly string[] | undefined): readonly string[] {
  if (text === undefined) return [];
  if (typeof text === "string") return text.length > 0 ? [text] : [];
  return [...text];
}

/**
 * Read-only headless Status region primitive for live status summaries,
 * progress banners, and semantic Agent Bridge observation (`actions: []`).
 *
 * Uses `role: "summary"` on `nsh 0.9.0`; once a post-`0.9.0` release
 * (`v0.9.1` / `v0.10.0`) ships `AccessibilityRole::Status` (`"status"`,
 * merged in `longbridge/nsh#5101`), this slot can switch to `"status"`.
 */
export const status = definePrimitive({
  name: "status",
  options: {
    value: "string",
    text: "value",
    busy: "boolean",
    liveRegion: "string",
    disabled: "boolean",
    pending: "boolean",
    error: "string",
    accessibilityLabel: "string",
    accessibilityDescription: "string",
    controller: "value",
  },
  state: (options: StatusOptions): StatusState => ({
    value: options.value,
    text: normalizeText(options.text),
    busy: Boolean(options.busy),
    disabled: options.disabled,
  }),
  sync: (options) => {
    const patch: Partial<StatusState> = {};
    if (options.value !== undefined) patch.value = options.value;
    if (options.text !== undefined) patch.text = normalizeText(options.text);
    if (options.busy !== undefined) patch.busy = Boolean(options.busy);
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => ({
    getValue: () => context.store.get().value,
    getText: () => context.store.get().text,
    isBusy: () => context.store.get().busy,
    internal: {
      options: () => context.options(),
    },
  }),
  slots: (slot) => ({
    root: slot<
      {},
      { value?: string; text: readonly string[]; busy: boolean; disabled: boolean }
    >({
      state: (state) => ({
        value: state.value,
        text: state.text,
        busy: state.busy,
        disabled: Boolean(state.disabled),
      }),
      bindings: (state, part) => {
        const opts = part.api.internal.options();
        return {
          // NOTE: Using accessibilityRole "summary" on nsh 0.9.0 until a
          // post-0.9.0 release (v0.9.1 / v0.10.0) ships native "status" (#5101).
          role: "summary",
          accessibilityLabel: opts.accessibilityLabel,
          accessibilityDescription: opts.accessibilityDescription,
          accessibilityLiveRegion: opts.liveRegion ?? "polite",
          accessibilityState: {
            busy: state.busy,
            disabled: Boolean(state.disabled),
          },
        };
      },
    }),
    message: slot<{}, { value?: string; text: readonly string[]; busy: boolean }>({
      state: (state) => ({
        value: state.value,
        text: state.text,
        busy: state.busy,
      }),
    }),
  }),
  agent: {
    actions: [],
    label: (opts: StatusOptions) => opts.accessibilityLabel,
    text: (state: StatusState) =>
      state.text.length > 0 ? [...state.text] : undefined,
  },
});
