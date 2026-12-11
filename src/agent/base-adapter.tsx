import { type JSX, cleanup } from "nsh";
import {
  type ExternalAgentTarget,
  emitExternalChange,
  registerExternal,
} from "./registry";

let nextExternalId = 1;

export interface AgentBindingOptions
  extends Omit<ExternalAgentTarget, "id" | "explicitId"> {
  id?: string;
}

/**
 * Registers any public `nsh` or `nsh/base` component into the semantic Agent
 * Registry so `createAgent()` and `observe()` see it alongside `definePrimitive`
 * components.
 */
export function useAgentBinding(options: AgentBindingOptions): {
  id: string;
  emitChange: (key: string, value: unknown, previous: unknown, reason?: string) => void;
} {
  const explicitId = options.id !== undefined;
  const id = options.id ?? `ext-${options.component}-${nextExternalId++}`;
  const unregister = registerExternal({
    ...options,
    id,
    explicitId,
  });

  cleanup(unregister);

  return {
    id,
    emitChange(key, value, previous, reason = "press") {
      emitExternalChange(id, key, value, previous, reason);
    },
  };
}

export interface WithAgentProps extends Omit<AgentBindingOptions, "label"> {
  label?: string | (() => string | undefined);
  children?: JSX.Element;
}

/**
 * Declarative wrapper to expose an `nsh/base` component (like `<Switch>` or `<Button>`)
 * inside `<AgentScope>` to `createAgent()`.
 */
export function WithAgent(props: WithAgentProps): JSX.Element {
  useAgentBinding({
    id: props.id,
    component: props.component,
    label: () =>
      typeof props.label === "function" ? props.label() : props.label,
    testId: props.testId,
    state: () => props.state(),
    actions: props.actions,
    items: props.items,
    closed: props.closed,
    reveals: props.reveals,
    probeClosed: props.probeClosed,
    secret: props.secret,
    hidden: props.hidden,
    confirm: props.confirm,
    disabled: props.disabled,
    pending: props.pending,
    error: props.error,
    revealBy: props.revealBy,
    revealValue: props.revealValue,
    revealAction: props.revealAction,
  });

  return props.children as JSX.Element;
}
