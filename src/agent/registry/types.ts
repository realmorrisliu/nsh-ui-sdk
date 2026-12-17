import type { ChangeSource } from "../../kernel/details";
import type { AgentItem, PrimitiveInstance } from "../../kernel/types";
import type { AgentActionRequest, AllowCallback } from "../guard";

export const PROTOCOL_VERSION = "nsh-agent/0.3";
export const SPEC_VERSION = "0.3.0";
export const MAX_SNAPSHOT_COMPONENTS = 100;

export interface AgentRevealBinding {
  /** Revealer `ref`, instance `id`, accessible `label`, or `PrimitiveInstance`. */
  revealer: string | PrimitiveInstance;
  /** Value passed to the revealer action (e.g. tab key `"security"`, or `true`). */
  value: unknown;
  /** Optional action override on the revealer (defaults to `"setValue"`, or `"setOpen"` for booleans). */
  action?: string;
}

export interface AgentScopeMeta {
  section?: string;
  row?: string;
  secret?: boolean;
  hidden?: boolean;
  confirm?: string;
  /** Single reveal binding (shorthand; normalized into `reveals`). */
  reveal?: AgentRevealBinding;
  /** Ordered chain of enclosing reveal bindings from outermost to innermost. */
  reveals?: AgentRevealBinding[];
}

export interface AgentComponent {
  ref: string;
  component: string;
  label?: string;
  testId?: string;
  section?: string;
  row?: string;
  confirm?: string;
  offPage?: boolean;
  reveals?: boolean;
  items?: AgentItem[];
  more?: number;
  text?: string[];
  actions: string[];
  [state: string]: unknown;
}

export interface AgentStep {
  ref: string;
  row?: string;
  action: string;
  args?: unknown[];
  confirmToken?: string;
  approvalId?: string;
}

export interface AgentStepResult {
  ok: boolean;
  ref: string;
  action: string;
  error?: string;
  detail?: string;
  confirmToken?: string;
  approvalId?: string;
  state?: Record<string, unknown>;
}

export interface SnapshotPageResult {
  components: AgentComponent[];
  more?: number;
}

export interface AgentActBatchResult {
  ok: boolean;
  stoppedAt?: number;
  appeared: string[];
  changes: ObservedChange[];
  results: AgentStepResult[];
}

export interface ObservedChange {
  ref: string;
  component: string;
  id: string;
  label?: string;
  section?: string;
  key: string;
  value: unknown;
  previous: unknown;
  reason: string;
  source: ChangeSource;
}

export interface ObserveOptions {
  ref?: string;
  component?: string;
  section?: string;
}

export interface ExternalAgentTarget {
  id: string;
  /** True when the caller explicitly supplied `id` (used for stable offPage remount matching). */
  explicitId?: boolean;
  component: string;
  label?: () => string | undefined;
  testId?: string;
  state: () => Record<string, unknown>;
  actions: Record<string, (...args: any[]) => unknown>;
  items?: () => AgentItem[];
  closed?: boolean;
  reveals?: boolean;
  secret?: boolean;
  hidden?: boolean;
  confirm?: string;
  row?: string;
  disabled?: () => boolean;
  pending?: () => boolean;
  error?: () => string | null | undefined;
  revealBy?: string | PrimitiveInstance;
  revealValue?: unknown;
  revealAction?: string;
}

export interface RegistryEntry {
  ref: string;
  id: string;
  explicitId: boolean;
  component: string;
  scope: AgentScopeMeta;
  instance?: PrimitiveInstance;
  external?: ExternalAgentTarget;
}

export interface ResolvedRevealLink {
  revealerRef?: string;
  revealerId?: string;
  revealerTarget?: string;
  value: unknown;
  action?: string;
}

export interface OffPageDescriptor {
  id?: string;
  component: string;
  label?: string;
  section?: string;
  row?: string;
  secret?: boolean;
  closed?: boolean;
  reveals?: boolean;
  confirm?: string;
  items?: AgentItem[];
  actions?: string[];
  scope?: AgentScopeMeta;
  revealBy?: string | PrimitiveInstance;
  revealValue?: unknown;
  revealAction?: string;
}

export interface OffPageEntry {
  declaredToken?: number;
  ref: string;
  id: string;
  explicitId: boolean;
  component: string;
  label?: string;
  section?: string;
  row?: string;
  secret: boolean;
  closed: boolean;
  confirm?: string;
  disabled: boolean;
  items?: AgentItem[];
  revealChain: ResolvedRevealLink[];
  snapshot: AgentComponent;
}

export interface ObserveSubscription {
  listener: (change: ObservedChange) => void;
  options?: ObserveOptions;
}


export type ConfirmRequestHook = (
  action: AgentActionRequest,
  confirmToken: string
) => void;

export interface AgentSnapshotOptions {
  section?: string;
  includeOffPage?: boolean;
  /** Maximum top-level components to return (default `100`; `0` means unlimited). */
  limit?: number;
}

export interface AgentQueryOptions {
  within?: string;
  text?: string;
  component?: string;
  section?: string;
  includeOffPage?: boolean;
  /** When `true`, invokes any host-registered read-only probe hook to declare cold-start offPage entries. */
  closed?: boolean;
}

export type ClosedProbeHook = () => void;

export interface AgentQueryResult {
  components: AgentComponent[];
  items?: AgentItem[];
}

export type ApprovalStatus = "pending" | "approved" | "denied";

export interface PendingApprovalInfo {
  id: string;
  request: AgentActionRequest;
  row?: string;
  expiresAtSecs: number;
  status: ApprovalStatus;
}

export type HostApprovalHook = (
  approvalId: string,
  request: AgentActionRequest
) => void;

export interface PendingApprovalRecord {
  info: PendingApprovalInfo;
  argsJson: string;
  originalArgsJson: string;
}


export interface AgentActOptions {
  allow?: AllowCallback;
  /** Optional `AbortSignal` to cancel queued or in-flight `act()` / `allow()` waits. */
  signal?: AbortSignal;
  /** Optional timeout (ms) for awaiting async `allow` callbacks before aborting. */
  allowTimeoutMs?: number;
  /** When `true`, continue executing remaining steps after a failure instead of fail-fast. */
  continueOnError?: boolean;
  /** Override registry-level stateless two-phase `confirmToken` mode for this batch. */
  twoPhaseConfirm?: boolean;
  /** Override `confirmToken` expiry TTL (ms) for minted tokens in this batch. */
  confirmTokenTtlMs?: number;
  /** Optional confirmation request hook invoked when minting a `confirmToken`. */
  onConfirmRequest?: ConfirmRequestHook;
  /** Optional host notification hook invoked when pausing for out-of-band human approval. */
  onHostApprovalRequest?: HostApprovalHook;
}

export interface Agent {
  snapshot(options?: AgentSnapshotOptions): AgentComponent[];
  snapshotPage(options?: AgentSnapshotOptions): SnapshotPageResult;
  query(options?: AgentQueryOptions): AgentQueryResult;
  declareOffPage(descriptor: OffPageDescriptor): () => void;
  act(
    steps: AgentStep[],
    options?: AgentActOptions
  ): Promise<AgentStepResult[]>;
  actBatch(
    steps: AgentStep[],
    options?: AgentActOptions
  ): Promise<AgentActBatchResult>;
  subscribe(
    listener: (change: ObservedChange) => void,
    options?: ObserveOptions
  ): () => void;
  setTwoPhaseConfirm(enabled: boolean, ttlMs?: number): void;
  onConfirmRequest(hook?: ConfirmRequestHook): void;
  onHostApprovalRequest(hook?: HostApprovalHook): void;
  onClosedProbe(hook?: ClosedProbeHook): void;
  approveRequest(approvalId: string): boolean;
  denyRequest(approvalId: string): boolean;
  pendingApprovals(): PendingApprovalInfo[];
}

export type TargetMatch<T> =
  | { kind: "found"; value: T }
  | { kind: "ambiguous"; detail: string }
  | { kind: "not-found" };

export interface MutationCheck {
  verifiable: boolean;
  key?: string;
  isIdempotent?: boolean;
  expectCleared?: boolean;
}

export interface StepRuntimeConfig {
  twoPhaseConfirm: boolean;
  confirmTokenTtlMs: number;
  confirmRequestHook?: ConfirmRequestHook;
  hostApprovalHook?: HostApprovalHook;
}
