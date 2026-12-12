import { type JSX, context } from "nsh";
import type { PrimitiveInstance } from "../kernel/types";
import {
  type Agent,
  type AgentRevealBinding,
  type AgentScopeMeta,
  createAgentRegistryApi,
  setScopeReader,
} from "./registry";

const AgentScopeContext = context<AgentScopeMeta>({});

setScopeReader(() => AgentScopeContext());

export interface AgentScopeProps {
  /** Hierarchical section label (nested scopes join with `" > "`). */
  section?: string;
  /** Optional row identifier for disambiguating repeated controls across rows. */
  row?: string;
  /** Redacts values of descendant components as `"[redacted]"`. */
  secret?: boolean;
  /** Excludes descendant components from `agent.snapshot()` / `act()` / `query()` / `observe()`. */
  hidden?: boolean;
  /** Marks descendant components as requiring explicit confirmation in `act()`. */
  confirm?: string;
  /**
   * Enclosing revealer (`ref`, instance `id`, accessible `label`, or `PrimitiveInstance`)
   * that can re-mount descendants when they go `offPage` (e.g. a `Tabs` root).
   */
  revealBy?: string | PrimitiveInstance;
  /** Value passed to the revealer to re-mount this subtree (e.g. tab key `"security"`). */
  revealValue?: unknown;
  /** Optional revealer action override (defaults to `"setValue"`, or `"setOpen"` for booleans). */
  revealAction?: string;
  children?: JSX.Element;
}

/**
 * NSH context-based semantic boundary for the Agent Bridge.
 * Replaces DOM `data-agent-*` / `aria-label` section walking with explicit,
 * cross-platform hierarchical metadata and `offPage` revealer bindings.
 */
export function AgentScope(props: AgentScopeProps): JSX.Element {
  const parent = AgentScopeContext();
  const nextSection =
    parent.section && props.section
      ? `${parent.section} > ${props.section}`
      : props.section ?? parent.section;

  const parentReveals: AgentRevealBinding[] =
    parent.reveals && parent.reveals.length > 0
      ? [...parent.reveals]
      : parent.reveal
        ? [parent.reveal]
        : [];

  const ownReveal: AgentRevealBinding | undefined =
    props.revealBy !== undefined
      ? {
          revealer: props.revealBy,
          value: props.revealValue,
          ...(props.revealAction ? { action: props.revealAction } : {}),
        }
      : undefined;

  const nextReveals = ownReveal ? [...parentReveals, ownReveal] : parentReveals;

  const value: AgentScopeMeta = {
    section: nextSection,
    row: props.row ?? parent.row,
    secret: props.secret ?? parent.secret,
    hidden: props.hidden ?? parent.hidden,
    confirm: props.confirm ?? parent.confirm,
    ...(nextReveals.length > 0
      ? {
          reveal: nextReveals[nextReveals.length - 1],
          reveals: nextReveals,
        }
      : {}),
  };

  return (
    <AgentScopeContext.Provider value={value}>
      {props.children}
    </AgentScopeContext.Provider>
  );
}

/**
 * Creates a semantic runtime Agent Bridge for inspecting (`snapshot` / `query`)
 * and driving (`act` / `subscribe`) live NSH UI primitives and `WithAgent` components.
 */
export function createAgent(): Agent {
  return createAgentRegistryApi();
}

export {
  MAX_SNAPSHOT_COMPONENTS,
  PROTOCOL_VERSION,
  SPEC_VERSION,
  captureScopeFor,
  declareOffPage,
  setScopeReader,
  type Agent,
  type AgentActBatchResult,
  type AgentActOptions,
  type AgentComponent,
  type AgentQueryOptions,
  type AgentQueryResult,
  type AgentRevealBinding,
  type AgentScopeMeta,
  type AgentSnapshotOptions,
  type AgentStep,
  type AgentStepResult,
  type ApprovalStatus,
  type ClosedProbeHook,
  type ConfirmRequestHook,
  type ExternalAgentTarget,
  type HostApprovalHook,
  type ObserveOptions,
  type ObservedChange,
  type OffPageDescriptor,
  type PendingApprovalInfo,
  type SnapshotPageResult,
} from "./registry";
export {
  DEFAULT_CONFIRM_TOKEN_TTL_MS,
  REDACTED,
  canonicalJsonStringify,
  generateApprovalId,
  hmacSha256,
  hmacSha256Hex,
  mintConfirmToken,
  mintConfirmTokenAt,
  resolveActionSynonym,
  setSecureRandomProvider,
  sha256,
  verifyConfirmToken,
  verifyConfirmTokenAt,
  type AgentActionRequest,
  type AgentErrorCode,
  type AllowCallback,
  type AllowContext,
  type AllowDecision,
  type ConfirmTokenError,
  type ResolvedAction,
} from "./guard";
export {
  WithAgent,
  useAgentBinding,
  type AgentBindingOptions,
  type WithAgentProps,
} from "./base-adapter";
