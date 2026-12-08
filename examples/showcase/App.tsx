import {
  cleanup,
  colorScheme,
  type JSX,
  mount,
  platform,
  Scroll,
  setColorScheme,
  signal,
  Text,
  View,
  type ViewProps,
} from "nsh";
import { Button, Switch } from "nsh/base";
import { Window } from "nsh/desktop";
import { createParts, definePrimitive } from "nsh-ui-sdk";
import {
  type AgentComponent,
  AgentScope,
  createAgent,
  declareOffPage,
  REDACTED,
  useAgentBinding,
} from "nsh-ui-sdk/agent";
import { observe, type ObservedChange } from "nsh-ui-sdk/observe";
import {
  combobox,
  createTabsController,
  searchField,
  sortableList,
  tabs,
} from "nsh-ui-sdk/primitives";

/** Custom host clear button delegated via `createParts` function target. */
function CustomClearButton(props: ViewProps): JSX.Element {
  return (
    <View
      {...props}
      class={props.class ?? "rounded-md border border-border bg-muted px-2.5 py-1.5"}
    />
  );
}

/** Custom headless channel selector demonstrating `PropSpec.from` + `"scroll"` target. */
const channelTagList = definePrimitive({
  name: "tag-list",
  options: {
    activeTag: "string",
    onActiveTagChange: "callback",
  },
  state: (opts: { activeTag?: string; onActiveTagChange?: (v: string) => void }) => ({
    value: opts.activeTag ?? "Stable",
  }),
  sync: (opts) => (opts.activeTag === undefined ? {} : { value: opts.activeTag }),
  api: (ctx) => ({
    selectTag: (tag: string) => {
      ctx.options().onActiveTagChange?.(tag);
      if (ctx.options().activeTag === undefined) {
        ctx.store.set({ value: tag });
      }
      return true;
    },
  }),
  slots: (slot) => ({
    root: slot({}),
    item: slot<{ value: string }, { active: boolean; value: string }>({
      props: { value: "string" },
      state: (state, part) => ({
        active: state.value === part.props.value,
        value: part.props.value,
      }),
      bindings: (_, part) => ({
        role: "group",
        accessibilityLabel: `Channel ${part.props.value}`,
      }),
    }),
    badge: slot<{ value?: string }, { inheritedValue: string; active: boolean }>({
      props: {
        value: { kind: "string", from: "item" },
      },
      state: (state, part) => ({
        inheritedValue: part.props.value ?? "",
        active: state.value === part.props.value,
      }),
      bindings: (_, part) => ({
        role: "button",
        focusable: true,
        accessibilityLabel: `Select channel ${part.props.value ?? ""}`,
      }),
      press: (part) => {
        if (part.props.value) {
          part.api.selectTag(part.props.value);
        }
      },
    }),
  }),
  agent: {
    actions: ["selectTag"],
    label: () => "Release Channel",
  },
});

const SearchField = createParts(searchField, {
  input: "input",
  clear: CustomClearButton,
});
const Tabs = createParts(tabs);
const Combobox = createParts(combobox, { input: "input", content: "overlay" });
const SortableList = createParts(sortableList);
const ChannelTags = createParts(channelTagList, { root: "scroll" });

const ENVIRONMENTS = [
  { value: "production", label: "Production (us-east)" },
  { value: "staging", label: "Staging (eu-west)" },
  { value: "preview", label: "Preview" },
  { value: "local", label: "Local" },
];

const INITIAL_PIPELINE = [
  "Build universal binary",
  "Sign & notarize DMG",
  "Publish v0.9.0 release",
];

const STEP_META: Record<string, string> = {
  "Build universal binary": "arm64 + x86_64",
  "Sign & notarize DMG": "Developer ID",
  "Publish v0.9.0 release": "GitHub + Brew",
};

const CHANNELS = ["Stable", "Beta", "Canary"];

const RESERVED_KEYS = new Set([
  "ref",
  "component",
  "label",
  "section",
  "row",
  "confirm",
  "offPage",
  "reveals",
  "items",
  "more",
  "text",
  "actions",
]);

function formatStateSummary(comp: AgentComponent): string {
  const parts: string[] = [];
  for (const [k, v] of Object.entries(comp)) {
    if (RESERVED_KEYS.has(k) || v === undefined) continue;
    if (Array.isArray(v)) {
      parts.push(v.length > 0 ? `${k}: ${v.length} items (top: "${v[0]}")` : `${k}: []`);
    } else {
      parts.push(`${k}: ${JSON.stringify(v)}`);
    }
  }
  return parts.length > 0 ? parts.join(" · ") : "ready";
}

function formatObservedValue(value: unknown): string {
  if (Array.isArray(value)) {
    return value.length > 0 ? `[top: "${String(value[0])}"]` : "[]";
  }
  return JSON.stringify(value);
}

const isDesktop =
  platform.os === "macos" ||
  platform.os === "windows" ||
  platform.os === "linux";

interface PendingConfirmState {
  ref: string;
  action: string;
  detail: string;
  token: string;
}

interface ObserveEntry {
  id: string;
  source: string;
  label: string;
  key: string;
  valueText: string;
}

function AutoDeployRow(props: {
  checked: () => boolean;
  onSetChecked: (next: boolean) => void;
}): JSX.Element {
  const binding = useAgentBinding({
    id: "settings-auto-deploy",
    component: "switch",
    label: () => "Auto-Deploy",
    state: () => ({ checked: props.checked() }),
    actions: {
      setChecked: (next: boolean) => {
        const prev = props.checked();
        props.onSetChecked(next);
        if (next !== prev) {
          binding.emitChange("checked", next, prev, "agent-act");
        }
        return true;
      },
      toggle: () => {
        const prev = props.checked();
        const next = !prev;
        props.onSetChecked(next);
        binding.emitChange("checked", next, prev, "agent-act");
        return true;
      },
    },
  });

  return (
    <View class="gap-2 rounded-xl border border-border bg-card p-3.5">
      <View class="flex-row items-center justify-between gap-2">
        <View class="flex-1 min-w-0 gap-0.5">
          <Text class="text-sm font-semibold text-foreground">Auto-Deploy on Push</Text>
          <Text class="text-xs text-muted-foreground">
            Automatically ship signed builds when main CI turns green
          </Text>
        </View>
        <View
          class={
            props.checked()
              ? "shrink-0 rounded-full bg-primary px-2 py-0.5"
              : "shrink-0 rounded-full border border-border bg-muted px-2 py-0.5"
          }
        >
          <Text
            class={
              props.checked()
                ? "text-xs font-semibold text-primary-foreground"
                : "text-xs font-medium text-muted-foreground"
            }
          >
            {props.checked() ? "ON" : "OFF"}
          </Text>
        </View>
      </View>
      <Switch
        accessibilityLabel="Auto-Deploy"
        checked={props.checked()}
        onChange={({ checked }) => {
          const prev = props.checked();
          props.onSetChecked(checked);
          if (checked !== prev) {
            binding.emitChange("checked", checked, prev, "press");
          }
        }}
        class="flex-row items-center gap-3 pt-1"
        trackClass="w-11 rounded-full bg-muted p-0.5 checked:bg-primary"
        thumbClass="size-5 rounded-full bg-card checked:translate-x-5"
      >
        <Text class="text-sm font-medium text-foreground">
          {props.checked() ? "Auto-Deploy Enabled" : "Auto-Deploy Disabled"}
        </Text>
      </Switch>
    </View>
  );
}

function SigningKeyRow(props: {
  secretValue: () => string;
  onUpdateSecret: (next: string) => void;
  onRotate: () => void;
}): JSX.Element {
  const binding = useAgentBinding({
    id: "settings-signing-key",
    component: "secret-input",
    label: () => "Signing API Key",
    secret: true,
    state: () => ({ value: props.secretValue() }),
    actions: {
      setValue: (next: string) => {
        const prev = props.secretValue();
        props.onUpdateSecret(next);
        binding.emitChange("value", next, prev, "agent-act");
        return true;
      },
      clear: () => {
        const prev = props.secretValue();
        props.onUpdateSecret("");
        binding.emitChange("value", "", prev, "agent-act");
        return true;
      },
    },
  });

  return (
    <View class="gap-2 rounded-xl border border-border bg-card p-3.5">
      <View class="flex-row items-center justify-between gap-2">
        <Text class="flex-1 min-w-0 text-sm font-semibold text-foreground">
          Signing API Key
        </Text>
        <View class="shrink-0 rounded-full border border-border bg-muted px-2 py-0.5">
          <Text class="text-xs font-medium text-muted-foreground">
            {`secret -> ${REDACTED}`}
          </Text>
        </View>
      </View>
      <View class="flex-row items-center justify-between gap-2 rounded-lg border border-input bg-background px-3 py-2">
        <Text class="flex-1 min-w-0 text-sm font-medium text-foreground">
          {props.secretValue() ? "••••••••••••••••••••" : "(empty)"}
        </Text>
        <Button
          onPress={() => {
            const prev = props.secretValue();
            props.onRotate();
            binding.emitChange("value", props.secretValue(), prev, "press");
          }}
          class="shrink-0 rounded-md border border-border bg-muted px-2.5 py-1"
        >
          <Text class="text-xs font-medium text-foreground">Rotate Key</Text>
        </Button>
      </View>
      <Text class="text-xs text-muted-foreground">
        Masked at runtime: AI snapshots and observe() only ever see [redacted]
      </Text>
    </View>
  );
}

function PurgeCacheRow(props: {
  purgeCount: () => number;
  onPurge: () => void;
}): JSX.Element {
  const binding = useAgentBinding({
    id: "settings-purge-cache",
    component: "button",
    label: () => "Purge Production Cache",
    confirm: "Purge live Production CDN & edge caches?",
    state: () => ({ purgeCount: props.purgeCount() }),
    actions: {
      press: () => {
        const prev = props.purgeCount();
        props.onPurge();
        binding.emitChange("purgeCount", prev + 1, prev, "agent-act");
        return true;
      },
    },
  });

  return (
    <View class="gap-2 rounded-xl border border-destructive bg-card p-3.5">
      <View class="flex-row items-center justify-between gap-2">
        <Text class="flex-1 min-w-0 text-sm font-semibold text-destructive">
          Danger Zone · Edge CDN
        </Text>
        <View class="shrink-0 rounded-full border border-destructive bg-muted px-2 py-0.5">
          <Text class="text-xs font-semibold text-destructive">confirmToken</Text>
        </View>
      </View>
      <View class="flex-row items-center justify-between gap-3">
        <View class="flex-1 min-w-0 gap-0.5">
          <Text class="text-xs text-foreground">
            {props.purgeCount() === 0
              ? "Edge Cache: Warm (38 regions)"
              : `Edge Cache: Purged ${props.purgeCount()}x`}
          </Text>
          <Text class="text-xs text-muted-foreground">
            AI calls block fail-closed until a human approves confirmToken
          </Text>
        </View>
        <Button
          onPress={() => {
            const prev = props.purgeCount();
            props.onPurge();
            binding.emitChange("purgeCount", prev + 1, prev, "press");
          }}
          class="shrink-0 rounded-md border border-destructive bg-background px-3 py-1.5"
        >
          <Text class="text-xs font-semibold text-destructive">
            Purge Cache
          </Text>
        </Button>
      </View>
    </View>
  );
}

function App() {
  const agent = createAgent();
  const tabsCtrl = createTabsController<string>();

  const activeTab = signal<string | null>("deployments");
  const searchValue = signal("");
  const environment = signal<string | null>("production");
  const channel = signal("Stable");
  const pipelineOrder = signal<string[]>([...INITIAL_PIPELINE]);

  const autoDeploy = signal(false);
  const signingKey = signal("nsh_live_9f4a8c2e1b");
  const keyVersion = signal(1);
  const purgeCount = signal(0);

  const snapshotItems = signal<AgentComponent[]>([]);
  const observeFeed = signal<ObserveEntry[]>([]);
  const mcpCallTitle = signal("Idle · click an AI Command above, or Play Story");
  const mcpCallDetail = signal(
    "Semantic tree exposes every control + offPage tabs without pixels"
  );
  const mcpCallOk = signal(true);
  const pendingConfirm = signal<PendingConfirmState | null>(null);

  const demoRunning = signal(false);
  const demoStepLabel = signal("Ready · 16s Walkthrough");

  let observeSeq = 0;
  let demoTimers: ReturnType<typeof setTimeout>[] = [];
  let undeclareList: Array<() => void> = [];

  const clearDemoTimers = () => {
    for (const id of demoTimers) clearTimeout(id);
    demoTimers = [];
  };
  cleanup(clearDemoTimers);
  cleanup(() => {
    for (const u of undeclareList) u();
    undeclareList = [];
  });

  const refreshSnapshot = () => {
    const snap = agent.snapshot();
    snapshotItems.set(snap);
    return snap;
  };

  const initTimer = setTimeout(() => {
    undeclareList.push(
      declareOffPage({
        id: "settings-auto-deploy",
        component: "switch",
        label: "Auto-Deploy",
        section: "Settings",
        revealBy: "Release Tabs",
        revealValue: "settings",
        actions: ["setChecked", "toggle"],
      }),
      declareOffPage({
        id: "settings-signing-key",
        component: "secret-input",
        label: "Signing API Key",
        section: "Settings",
        secret: true,
        revealBy: "Release Tabs",
        revealValue: "settings",
        actions: ["setValue", "clear"],
      }),
      declareOffPage({
        id: "settings-purge-cache",
        component: "button",
        label: "Purge Production Cache",
        section: "Settings",
        confirm: "Purge live Production CDN & edge caches?",
        revealBy: "Release Tabs",
        revealValue: "settings",
        actions: ["press"],
      })
    );
    refreshSnapshot();
  }, 0);
  cleanup(() => clearTimeout(initTimer));

  observe((change: ObservedChange) => {
    const isAgent = change.source === "agent" || change.reason === "agent-act";
    const entry: ObserveEntry = {
      id: `obs-${++observeSeq}`,
      source: isAgent ? "agent" : change.source,
      label: change.label ?? change.component,
      key: change.key,
      valueText: formatObservedValue(change.value),
    };
    observeFeed.set([entry, ...observeFeed().slice(0, 2)]);
  });

  const runInspect = () => {
    pendingConfirm.set(null);
    const snap = refreshSnapshot();
    const offCount = snap.filter((c) => c.offPage).length;
    mcpCallOk.set(true);
    mcpCallTitle.set(`nsh_snapshot() -> ${snap.length} controls (${offCount} offPage)`);
    mcpCallDetail.set(
      "Settings controls discovered pre-mount; Signing API Key locked to [redacted]"
    );
  };

  const runEnableAutoDeploy = async () => {
    pendingConfirm.set(null);
    const before = agent.snapshot().find((c) => c.label === "Auto-Deploy");
    const wasOffPage = Boolean(before?.offPage);
    const [res] = await agent.act([
      { ref: "Auto-Deploy", action: "setChecked", args: [true] },
    ]);
    refreshSnapshot();
    setTimeout(() => refreshSnapshot(), 30);
    if (res.ok) {
      mcpCallOk.set(true);
      mcpCallTitle.set(
        `nsh_act({ ref: "Auto-Deploy", action: "setChecked", args: [true] })`
      );
      mcpCallDetail.set(
        wasOffPage
          ? "Auto-revealed offPage via Release Tabs -> settings · checked: true"
          : "Executed directly on Settings -> Auto-Deploy · checked: true"
      );
    } else {
      mcpCallOk.set(false);
      mcpCallTitle.set(`Blocked: ${res.error ?? "error"}`);
      mcpCallDetail.set(res.detail ?? "Action failed");
    }
  };

  const runTriggerPurge = async () => {
    const [res] = await agent.act(
      [{ ref: "Purge Production Cache", action: "press" }],
      { twoPhaseConfirm: true }
    );
    refreshSnapshot();
    if (!res.ok && res.error === "confirmation-required" && res.confirmToken) {
      pendingConfirm.set({
        ref: res.ref,
        action: res.action,
        detail: res.detail ?? "Purge live Production CDN & edge caches?",
        token: res.confirmToken,
      });
      mcpCallOk.set(false);
      mcpCallTitle.set("BLOCKED · confirmation-required (fail-closed)");
      mcpCallDetail.set(
        `Minted HMAC confirmToken (${res.confirmToken.slice(0, 18)}...)`
      );
    } else if (res.ok) {
      pendingConfirm.set(null);
      mcpCallOk.set(true);
      mcpCallTitle.set(`Executed Purge Production Cache (purgeCount: ${purgeCount()})`);
      mcpCallDetail.set("Completed cache purge");
    }
  };

  const approvePendingConfirm = async () => {
    const pending = pendingConfirm();
    if (!pending) return;
    const [res] = await agent.act(
      [
        {
          ref: "Purge Production Cache",
          action: "press",
          confirmToken: pending.token,
        },
      ],
      { twoPhaseConfirm: true }
    );
    pendingConfirm.set(null);
    refreshSnapshot();
    if (res.ok) {
      mcpCallOk.set(true);
      mcpCallTitle.set(
        `APPROVED & Executed · Purge Production Cache (${purgeCount()}x)`
      );
      mcpCallDetail.set(
        `Verified confirmToken ${pending.token.slice(0, 18)}... -> Edge cache cleared`
      );
    } else {
      mcpCallOk.set(false);
      mcpCallTitle.set(`Verification failed: ${res.error ?? "denied"}`);
      mcpCallDetail.set(res.detail ?? "Token verification rejected");
    }
  };

  const denyPendingConfirm = () => {
    const pending = pendingConfirm();
    if (!pending) return;
    pendingConfirm.set(null);
    mcpCallOk.set(false);
    mcpCallTitle.set("DENIED by human · Purge Production Cache blocked");
    mcpCallDetail.set("No mutation occurred; confirmToken discarded");
  };

  const resetAll = () => {
    clearDemoTimers();
    demoRunning.set(false);
    demoStepLabel.set("Ready · 16s Walkthrough");
    activeTab.set("deployments");
    searchValue.set("");
    environment.set("production");
    channel.set("Stable");
    pipelineOrder.set([...INITIAL_PIPELINE]);
    autoDeploy.set(false);
    purgeCount.set(0);
    pendingConfirm.set(null);
    observeFeed.set([]);
    mcpCallOk.set(true);
    mcpCallTitle.set("Idle · click an AI Command above, or Play Story");
    mcpCallDetail.set(
      "Semantic tree exposes every control + offPage tabs without pixels"
    );
    setTimeout(() => refreshSnapshot(), 20);
  };

  const playStory = () => {
    if (demoRunning()) {
      clearDemoTimers();
      demoRunning.set(false);
      demoStepLabel.set("Stopped");
      return;
    }
    resetAll();
    demoRunning.set(true);

    const schedule = (ms: number, label: string, fn: () => void | Promise<void>) => {
      const id = setTimeout(() => {
        if (!demoRunning()) return;
        demoStepLabel.set(label);
        void fn();
      }, ms);
      demoTimers.push(id);
    };

    schedule(350, "Step 1/4 · AI inspects live semantic tree (3 offPage)", () => {
      runInspect();
    });

    schedule(3100, "Step 2/4 · AI switches Channel -> Canary & prioritizes Publish", async () => {
      await agent.act([
        { ref: "Release Channel", action: "selectTag", args: ["Canary"] },
        { ref: "Deployment Queue", action: "move", args: ["Publish v0.9.0 release", 0] },
      ]);
      refreshSnapshot();
      mcpCallOk.set(true);
      mcpCallTitle.set(
        `nsh_act([Release Channel -> "Canary", Deployment Queue.move -> top])`
      );
      mcpCallDetail.set("Zero pixel clicks: direct semantic action batch succeeded");
    });

    schedule(6400, "Step 3/4 · AI auto-reveals offPage Settings -> Auto-Deploy ON", async () => {
      await runEnableAutoDeploy();
    });

    schedule(10000, "Step 4/4 · Fail-closed confirmToken gate waits for Human", async () => {
      await runTriggerPurge();
    });

    schedule(13400, "Approved · Executing with signed confirmToken", async () => {
      await approvePendingConfirm();
    });

    schedule(15600, "Story complete · Ready for replay", () => {
      demoRunning.set(false);
    });
  };

  const filteredPipeline = () => {
    const q = searchValue().trim().toLowerCase();
    const list = pipelineOrder();
    if (!q) return list;
    return list.filter((step) => step.toLowerCase().includes(q));
  };

  const envDisplayLabel = () =>
    ENVIRONMENTS.find((e) => e.value === environment())?.label ?? "Select target";

  const offPageCount = () => snapshotItems().filter((c) => c.offPage).length;
  const schemeLabel = () => (colorScheme() === "dark" ? "Light" : "Dark");

  const searchCard = (
    <View class="flex-1 min-w-0 gap-2 rounded-xl border border-border bg-card p-3.5">
      <View class="flex-row items-center justify-between gap-2">
        <Text class="flex-1 min-w-0 text-xs font-semibold text-muted-foreground">
          Filter Pipeline
        </Text>
        <View class="shrink-0 rounded-full bg-muted px-2 py-0.5">
          <Text class="text-xs text-muted-foreground">
            {`${filteredPipeline().length}/${pipelineOrder().length}`}
          </Text>
        </View>
      </View>
      <SearchField.Root
        accessibilityLabel="Filter Pipeline"
        value={searchValue()}
        onValueChange={(v) => searchValue.set(v)}
        class="flex-row items-center gap-2"
      >
        <SearchField.Input
          placeholder="Filter release steps..."
          class="flex-1 min-w-0 rounded-md border border-input bg-background px-2.5 py-1.5 text-sm text-foreground"
        />
        <SearchField.Clear class="shrink-0 rounded-md border border-border bg-muted px-2.5 py-1.5">
          <Text class="text-xs font-medium text-foreground">Clear</Text>
        </SearchField.Clear>
      </SearchField.Root>
    </View>
  );

  const envCard = (
    <View class="flex-1 min-w-0 gap-2 rounded-xl border border-border bg-card p-3.5">
      <View class="flex-row items-center justify-between gap-2">
        <Text class="flex-1 min-w-0 text-xs font-semibold text-muted-foreground">
          Target Environment
        </Text>
        <View class="shrink-0 rounded-full bg-muted px-2 py-0.5">
          <Text class="text-xs text-muted-foreground">combobox</Text>
        </View>
      </View>
      <Combobox.Root
        accessibilityLabel="Target Environment"
        value={environment()}
        onValueChange={(v) => environment.set(v)}
        class="gap-1.5"
      >
        <Combobox.Trigger class="flex-row items-center justify-between rounded-md border border-input bg-background px-3 py-1.5">
          <Text class="text-sm font-medium text-foreground">{envDisplayLabel()}</Text>
        </Combobox.Trigger>
        <Combobox.Content class="w-64 gap-1 rounded-xl border border-border bg-popover p-2">
          <Combobox.Input
            placeholder="Filter environments..."
            class="rounded-md border border-input bg-background px-2.5 py-1.5 text-sm text-foreground"
          />
          <Each of={ENVIRONMENTS} key={(item) => item.value}>
            {(item) => (
              <Combobox.Item
                value={item().value}
                label={item().label}
                class="rounded-md px-2.5 py-1.5 selected:bg-primary"
              >
                {(state) => (
                  <Text
                    class={
                      state().selected
                        ? "text-sm font-medium text-primary-foreground"
                        : "text-sm text-foreground"
                    }
                  >
                    {item().label}
                  </Text>
                )}
              </Combobox.Item>
            )}
          </Each>
        </Combobox.Content>
      </Combobox.Root>
    </View>
  );

  const channelCard = (
    <View class="gap-2 rounded-xl border border-border bg-card p-3.5">
      <View class="flex-row items-center justify-between gap-2">
        <Text class="flex-1 min-w-0 text-xs font-semibold text-muted-foreground">
          Release Channel
        </Text>
        <Text class="shrink-0 text-xs font-medium text-foreground">
          {`Active: ${channel()}`}
        </Text>
      </View>
      <ChannelTags.Root
        horizontal
        activeTag={channel()}
        onActiveTagChange={(t) => channel.set(t)}
        contentClass="flex-row gap-2"
      >
        <Each of={CHANNELS} key={(c) => c}>
          {(ch) => (
            <ChannelTags.Item value={ch()}>
              <ChannelTags.Badge>
                {(state) => (
                  <View
                    class={
                      state().active
                        ? "rounded-lg border border-primary bg-primary px-3.5 py-1.5"
                        : "rounded-lg border border-border bg-background px-3.5 py-1.5"
                    }
                  >
                    <Text
                      class={
                        state().active
                          ? "text-xs font-semibold text-primary-foreground"
                          : "text-xs font-medium text-foreground"
                      }
                    >
                      {state().inheritedValue}
                    </Text>
                  </View>
                )}
              </ChannelTags.Badge>
            </ChannelTags.Item>
          )}
        </Each>
      </ChannelTags.Root>
    </View>
  );

  const queueCard = (
    <View class="gap-2.5 rounded-xl border border-border bg-card p-3.5">
      <View class="flex-row items-center justify-between gap-2">
        <View class="flex-1 min-w-0 gap-0.5">
          <Text class="text-sm font-semibold text-foreground">Deployment Queue</Text>
          <Text class="text-xs text-muted-foreground">
            SortableList primitive · semantic move & priority ordering
          </Text>
        </View>
        <Button
          onPress={() => {
            const cur = pipelineOrder();
            if (cur.length > 1) {
              pipelineOrder.set([cur[cur.length - 1], ...cur.slice(0, cur.length - 1)]);
            }
          }}
          class="shrink-0 rounded-md border border-border bg-background px-2.5 py-1"
        >
          <Text class="text-xs font-medium text-foreground">Promote Last</Text>
        </Button>
      </View>
      <SortableList.Root
        accessibilityLabel="Deployment Queue"
        order={pipelineOrder()}
        onOrderChange={(next) => pipelineOrder.set(next)}
        class="gap-1.5"
      >
        <Each of={filteredPipeline()} key={(step) => step}>
          {(step, idx) => (
            <SortableList.Item
              value={step()}
              label={step()}
              class="flex-row items-center justify-between gap-2 rounded-lg border border-border bg-background px-3 py-2"
            >
              <View class="flex-1 min-w-0 flex-row items-center gap-2.5">
                <View class="shrink-0 rounded bg-muted px-1.5 py-0.5">
                  <Text class="text-xs font-bold text-foreground">{`${idx() + 1}`}</Text>
                </View>
                <Text class="flex-1 min-w-0 text-sm font-medium text-foreground">
                  {step()}
                </Text>
              </View>
              <View class="shrink-0 rounded-full bg-muted px-2 py-0.5">
                <Text class="text-xs text-muted-foreground">
                  {STEP_META[step()] ?? "step"}
                </Text>
              </View>
            </SortableList.Item>
          )}
        </Each>
      </SortableList.Root>
      {filteredPipeline().length === 0 ? (
        <Text class="text-xs text-muted-foreground">
          No steps match the current filter.
        </Text>
      ) : null}
    </View>
  );

  const summaryStrip = (
    <View class="flex-row flex-wrap items-center justify-between gap-2 rounded-xl border border-border bg-card px-3.5 py-2.5">
      <View class="gap-0.5">
        <Text class="text-xs text-muted-foreground">Target</Text>
        <Text class="text-xs font-semibold text-foreground">{environment() ?? "none"}</Text>
      </View>
      <View class="gap-0.5">
        <Text class="text-xs text-muted-foreground">Channel</Text>
        <Text class="text-xs font-semibold text-foreground">{channel()}</Text>
      </View>
      <View class="gap-0.5">
        <Text class="text-xs text-muted-foreground">Auto-Deploy</Text>
        <Text class="text-xs font-semibold text-foreground">
          {autoDeploy() ? "ON" : "OFF"}
        </Text>
      </View>
      <View class="gap-0.5">
        <Text class="text-xs text-muted-foreground">Edge Cache</Text>
        <Text class="text-xs font-semibold text-foreground">
          {purgeCount() === 0 ? "Warm" : `Purged ${purgeCount()}x`}
        </Text>
      </View>
    </View>
  );

  const leftAppPane = (
    <View class="gap-3.5">
      <Tabs.Root
        accessibilityLabel="Release Tabs"
        controller={tabsCtrl}
        value={activeTab()}
        onValueChange={(v) => activeTab.set(v)}
        class="gap-3"
      >
        <View class="flex-row items-center justify-between gap-2">
          <Tabs.List class="flex-row gap-1 rounded-lg border border-border bg-card p-1">
            <Tabs.Tab
              value="deployments"
              label="Deployments"
              class="rounded-md px-3.5 py-1.5 selected:bg-primary"
            >
              {(state) => (
                <Text
                  class={
                    state().selected
                      ? "text-xs font-semibold text-primary-foreground"
                      : "text-xs font-medium text-muted-foreground"
                  }
                >
                  Deployments
                </Text>
              )}
            </Tabs.Tab>
            <Tabs.Tab
              value="settings"
              label="Settings"
              class="rounded-md px-3.5 py-1.5 selected:bg-primary"
            >
              {(state) => (
                <Text
                  class={
                    state().selected
                      ? "text-xs font-semibold text-primary-foreground"
                      : "text-xs font-medium text-muted-foreground"
                  }
                >
                  Settings
                </Text>
              )}
            </Tabs.Tab>
          </Tabs.List>
          <View class="shrink-0 flex-row items-center gap-1.5">
            <View class="rounded-full border border-border bg-card px-2.5 py-1">
              <Text class="text-xs font-medium text-foreground">
                {autoDeploy() ? "Auto-Deploy ON" : "Auto-Deploy OFF"}
              </Text>
            </View>
          </View>
        </View>

        <Tabs.Panel value="deployments" class="gap-3">
          <AgentScope section="Deployments">
            <View class="gap-3">
              {isDesktop ? (
                <View class="flex-row gap-3">
                  {searchCard}
                  {envCard}
                </View>
              ) : (
                <View class="gap-3">
                  {searchCard}
                  {envCard}
                </View>
              )}
              {channelCard}
              {queueCard}
              {summaryStrip}
            </View>
          </AgentScope>
        </Tabs.Panel>

        <Tabs.Panel value="settings" class="gap-3">
          <AgentScope section="Settings">
            <View class="gap-3">
              <View class="flex-row items-center justify-between rounded-lg border border-border bg-muted px-3 py-2">
                <Text class="flex-1 min-w-0 text-xs font-medium text-foreground">
                  Lazy Settings Panel · Revealed cleanly via Tabs
                </Text>
                <View class="shrink-0 rounded bg-primary px-2 py-0.5">
                  <Text class="text-xs font-semibold text-primary-foreground">Mounted</Text>
                </View>
              </View>
              <AutoDeployRow
                checked={autoDeploy}
                onSetChecked={(next) => autoDeploy.set(next)}
              />
              <SigningKeyRow
                secretValue={signingKey}
                onUpdateSecret={(next) => signingKey.set(next)}
                onRotate={() => {
                  const nextVer = keyVersion() + 1;
                  keyVersion.set(nextVer);
                  signingKey.set(`nsh_live_rotated_${nextVer}`);
                }}
              />
              <PurgeCacheRow
                purgeCount={purgeCount}
                onPurge={() => purgeCount.set(purgeCount() + 1)}
              />
            </View>
          </AgentScope>
        </Tabs.Panel>
      </Tabs.Root>
    </View>
  );

  const pending = () => pendingConfirm();

  const agentPane = (
    <View class="gap-1.5">
      <View class="flex-row items-center justify-between gap-2">
        <View class="flex-1 min-w-0">
          <Text class="text-sm font-bold text-foreground">Live AI Agent (MCP)</Text>
          <Text class="text-xs text-muted-foreground">
            Zero screenshots · Zero pixel coordinates
          </Text>
        </View>
        <View class="shrink-0 rounded-full border border-border bg-background px-2.5 py-0.5">
          <Text class="text-xs font-semibold text-foreground">
            {`${snapshotItems().length} controls · ${offPageCount()} offPage`}
          </Text>
        </View>
      </View>

      <View class="gap-1 rounded-xl border border-border bg-background p-2">
        <Text class="text-xs font-semibold text-muted-foreground">
          AI Commands (nsh-agent/0.3)
        </Text>
        <Button
          onPress={runInspect}
          class="flex-row items-center justify-between gap-2 rounded-lg border border-border bg-card px-2.5 py-1"
        >
          <Text class="flex-1 min-w-0 text-xs font-semibold text-foreground">
            1. "Inspect app"
          </Text>
          <View class="shrink-0 rounded bg-primary px-1.5 py-0.5">
            <Text class="text-xs font-semibold text-primary-foreground">nsh_snapshot</Text>
          </View>
        </Button>
        <Button
          onPress={runEnableAutoDeploy}
          class="flex-row items-center justify-between gap-2 rounded-lg border border-border bg-card px-2.5 py-1"
        >
          <Text class="flex-1 min-w-0 text-xs font-semibold text-foreground">
            2. "Enable Auto-Deploy in Settings"
          </Text>
          <View class="shrink-0 rounded bg-muted px-1.5 py-0.5">
            <Text class="text-xs font-medium text-foreground">offPage act</Text>
          </View>
        </Button>
        <Button
          onPress={runTriggerPurge}
          class="flex-row items-center justify-between gap-2 rounded-lg border border-border bg-card px-2.5 py-1"
        >
          <Text class="flex-1 min-w-0 text-xs font-semibold text-foreground">
            3. "Purge Production Cache"
          </Text>
          <View class="shrink-0 rounded bg-muted px-1.5 py-0.5">
            <Text class="text-xs font-medium text-destructive">confirmToken</Text>
          </View>
        </Button>
      </View>

      {pending() ? (
        <View class="gap-1 rounded-xl border border-destructive bg-background p-2">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs font-bold text-destructive">
              HUMAN APPROVAL REQUIRED
            </Text>
            <View class="shrink-0 rounded border border-destructive bg-card px-1.5 py-0.5">
              <Text class="text-xs font-semibold text-destructive">
                BLOCKED
              </Text>
            </View>
          </View>
          <Text class="text-xs font-medium text-foreground">{pending()!.detail}</Text>
          <Text class="text-xs text-muted-foreground">
            {`confirmToken: ${pending()!.token.slice(0, 26)}...`}
          </Text>
          <View class="flex-row gap-2 pt-0.5">
            <Button
              onPress={denyPendingConfirm}
              class="flex-1 items-center rounded-md border border-border bg-card px-2.5 py-1"
            >
              <Text class="text-xs font-semibold text-foreground">Deny</Text>
            </Button>
            <Button
              onPress={approvePendingConfirm}
              class="flex-1 items-center rounded-md bg-primary px-2.5 py-1"
            >
              <Text class="text-xs font-semibold text-primary-foreground">
                Approve & Execute
              </Text>
            </Button>
          </View>
        </View>
      ) : (
        <View class="gap-0.5 rounded-xl border border-border bg-background p-2">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs font-semibold text-muted-foreground">MCP Result</Text>
            <View
              class={
                mcpCallOk()
                  ? "rounded bg-muted px-1.5 py-0.5"
                  : "rounded border border-destructive bg-card px-1.5 py-0.5"
              }
            >
              <Text
                class={
                  mcpCallOk()
                    ? "text-xs font-medium text-foreground"
                    : "text-xs font-semibold text-destructive"
                }
              >
                {mcpCallOk() ? "OK" : "BLOCKED"}
              </Text>
            </View>
          </View>
          <Text class="text-xs font-semibold text-foreground">{mcpCallTitle()}</Text>
          <Text class="text-xs text-muted-foreground">{mcpCallDetail()}</Text>
        </View>
      )}

      <View class="gap-0.5">
        <View class="flex-row items-center justify-between pb-0.5">
          <Text class="text-xs font-semibold text-muted-foreground">
            Live Semantic Tree (nsh_snapshot)
          </Text>
          <Text class="text-xs text-muted-foreground">redacted + offPage</Text>
        </View>
        <Each
          of={snapshotItems()}
          key={(item) =>
            `${item.ref}:${item.label ?? item.component}:${item.offPage ? "1" : "0"}`
          }
        >
          {(item) => (
            <View class="rounded-lg border border-border bg-background px-2.5 py-0.5">
              <View class="flex-row items-center justify-between gap-1.5">
                <View class="flex-1 min-w-0 flex-row items-center gap-1.5">
                  <View class="shrink-0 rounded bg-primary px-1.5 py-0.5">
                    <Text class="text-xs font-bold text-primary-foreground">
                      {item().ref}
                    </Text>
                  </View>
                  <Text class="flex-1 min-w-0 text-xs font-semibold text-foreground">
                    {item().label ?? item().component}
                  </Text>
                </View>
                <View class="shrink-0 flex-row items-center gap-1">
                  {item().offPage ? (
                    <View class="rounded bg-muted px-1.5 py-0.5">
                      <Text class="text-xs font-semibold text-destructive">offPage</Text>
                    </View>
                  ) : null}
                  {item().value === REDACTED ? (
                    <View class="rounded bg-muted px-1.5 py-0.5">
                      <Text class="text-xs font-medium text-foreground">redacted</Text>
                    </View>
                  ) : null}
                  {item().confirm ? (
                    <View class="rounded bg-muted px-1.5 py-0.5">
                      <Text class="text-xs font-semibold text-destructive">confirm</Text>
                    </View>
                  ) : null}
                </View>
              </View>
              <Text class="text-xs text-muted-foreground">
                {`${item().section ? `${item().section} · ` : ""}${formatStateSummary(item())}`}
              </Text>
            </View>
          )}
        </Each>
      </View>

      <View class="gap-1 rounded-xl border border-border bg-background p-2">
        <View class="flex-row items-center justify-between">
          <Text class="text-xs font-semibold text-muted-foreground">
            observe() Audit Stream
          </Text>
          <Text class="text-xs text-muted-foreground">user vs agent</Text>
        </View>
        {observeFeed().length === 0 ? (
          <Text class="text-xs text-muted-foreground">
            Interact with any control or trigger an AI command...
          </Text>
        ) : (
          <Each of={observeFeed()} key={(ev) => ev.id}>
            {(ev) => (
              <View class="flex-row items-center justify-between gap-2 rounded bg-muted px-2 py-0.5">
                <Text class="flex-1 min-w-0 text-xs text-foreground">
                  {`${ev().label}.${ev().key} = ${ev().valueText}`}
                </Text>
                <View
                  class={
                    ev().source === "agent"
                      ? "shrink-0 rounded bg-primary px-1.5 py-0.5"
                      : "shrink-0 rounded border border-border bg-background px-1.5 py-0.5"
                  }
                >
                  <Text
                    class={
                      ev().source === "agent"
                        ? "text-xs font-semibold text-primary-foreground"
                        : "text-xs font-medium text-muted-foreground"
                    }
                  >
                    {ev().source === "agent" ? "agent" : "user"}
                  </Text>
                </View>
              </View>
            )}
          </Each>
        )}
      </View>
    </View>
  );

  if (!isDesktop) {
    return (
      <Scroll class="flex-1 bg-background" contentClass="gap-4 p-4">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-base font-bold text-foreground">Release Console</Text>
          <View class="flex-row items-center gap-1.5">
            <Button
              onPress={playStory}
              class="rounded-md bg-primary px-2.5 py-1"
            >
              <Text class="text-xs font-semibold text-primary-foreground">
                {demoRunning() ? "Stop" : "Play Story"}
              </Text>
            </Button>
            <Button
              onPress={() =>
                setColorScheme(colorScheme() === "dark" ? "light" : "dark")
              }
              class="rounded-md border border-border bg-card px-2.5 py-1"
            >
              <Text class="text-xs text-foreground">{schemeLabel()}</Text>
            </Button>
          </View>
        </View>
        {leftAppPane}
        <View class="rounded-xl border border-border bg-card p-3">{agentPane}</View>
      </Scroll>
    );
  }

  return (
    <View class="flex-1 bg-background">
      <View class="flex-row items-center justify-between gap-3 border-b border-border bg-card px-5 py-2.5">
        <View class="flex-row items-center gap-2.5">
          <View class="rounded-md bg-primary px-2 py-0.5">
            <Text class="text-xs font-bold text-primary-foreground">nsh-ui-sdk</Text>
          </View>
          <Text class="text-base font-bold text-foreground">Release Console</Text>
          <Text class="text-xs text-muted-foreground">
            Native macOS App + Semantic MCP Bridge (v0.9.0)
          </Text>
        </View>

        <View class="flex-row items-center gap-2">
          <View class="rounded-full border border-border bg-background px-2.5 py-1">
            <Text class="text-xs font-medium text-muted-foreground">
              {demoStepLabel()}
            </Text>
          </View>
          <Button onPress={playStory} class="rounded-md bg-primary px-3 py-1.5">
            <Text class="text-xs font-semibold text-primary-foreground">
              {demoRunning() ? "Stop" : "Play Story"}
            </Text>
          </Button>
          <Button
            onPress={resetAll}
            class="rounded-md border border-border bg-background px-3 py-1.5"
          >
            <Text class="text-xs font-medium text-foreground">Reset</Text>
          </Button>
          <Button
            onPress={() => setColorScheme(colorScheme() === "dark" ? "light" : "dark")}
            class="rounded-md border border-border bg-background px-3 py-1.5"
          >
            <Text class="text-xs font-medium text-foreground">{schemeLabel()}</Text>
          </Button>
        </View>
      </View>

      <View class="flex-1 min-h-0 flex-row overflow-hidden">
        <Scroll class="flex-1 min-w-0 bg-background" contentClass="gap-4 p-5">
          {leftAppPane}
        </Scroll>

        <Scroll
          class="shrink-0 border-l border-border bg-card"
          style={{ width: 472 }}
          contentClass="gap-1.5 p-2.5"
        >
          {agentPane}
        </Scroll>
      </View>
    </View>
  );
}

mount(() =>
  isDesktop ? (
    <Window
      id="main"
      title="nsh-ui-sdk — Release Console + Live AI Agent"
      defaultSize={{ width: 1280, height: 930 }}
      minSize={{ width: 980, height: 660 }}
      defaultPosition="center"
    >
      {App}
    </Window>
  ) : (
    <App />
  )
);
