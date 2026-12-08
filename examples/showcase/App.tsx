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
import { type AgentComponent, AgentScope, createAgent, WithAgent } from "nsh-ui-sdk/agent";
import { observe, type ObservedChange } from "nsh-ui-sdk/observe";
import {
  combobox,
  createTabsController,
  searchField,
  sortableList,
  tabs,
} from "nsh-ui-sdk/primitives";

/** Custom host component delegated via `createParts` function target. */
function CustomClearButton(props: ViewProps): JSX.Element {
  return (
    <View
      {...props}
      class={props.class ?? "rounded-md border border-border bg-muted px-3 py-1.5"}
    />
  );
}

/** Demonstrates `PropSpec.from` parent-slot prop inheritance & `"scroll"` target. */
const tagList = definePrimitive({
  name: "tag-list",
  options: {
    activeTag: "string",
    onActiveTagChange: "callback",
  },
  state: (opts: { activeTag?: string; onActiveTagChange?: (v: string) => void }) => ({
    activeTag: opts.activeTag ?? "v0.2",
  }),
  sync: (opts) => (opts.activeTag === undefined ? {} : { activeTag: opts.activeTag }),
  api: (ctx) => ({
    selectTag: (tag: string) => {
      ctx.options().onActiveTagChange?.(tag);
      if (ctx.options().activeTag === undefined) {
        ctx.store.set({ activeTag: tag });
      }
      return true;
    },
  }),
  slots: (slot) => ({
    root: slot({}),
    item: slot<{ value: string }, { active: boolean; value: string }>({
      props: { value: "string" },
      state: (state, part) => ({
        active: state.activeTag === part.props.value,
        value: part.props.value,
      }),
      bindings: (_, part) => ({
        role: "group",
        accessibilityLabel: `Tag ${part.props.value}`,
      }),
    }),
    badge: slot<{ value?: string }, { inheritedValue: string; active: boolean }>({
      props: {
        value: { kind: "string", from: "item" },
      },
      state: (state, part) => ({
        inheritedValue: part.props.value ?? "",
        active: state.activeTag === part.props.value,
      }),
      bindings: (_, part) => ({
        role: "button",
        focusable: true,
        accessibilityLabel: `Select tag ${part.props.value ?? ""}`,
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
    label: () => "Release Tags",
  },
});

const SearchField = createParts(searchField, {
  input: "input",
  clear: CustomClearButton,
});
const Tabs = createParts(tabs);
const Combobox = createParts(combobox, { input: "input", content: "overlay" });
const SortableList = createParts(sortableList);
const TagList = createParts(tagList, { root: "scroll" });

const FRAMEWORKS = [
  { value: "rust", label: "Rust" },
  { value: "ts", label: "TypeScript" },
  { value: "swift", label: "Swift" },
  { value: "kotlin", label: "Kotlin" },
];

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
    parts.push(`${k}: ${JSON.stringify(v)}`);
  }
  return parts.length > 0 ? parts.join(" · ") : "stateless";
}

const isDesktop =
  platform.os === "macos" ||
  platform.os === "windows" ||
  platform.os === "linux";

function App() {
  const agent = createAgent();

  const searchValue = signal("");
  const activeTab = signal<string | null>("general");
  const tabsCtrl = createTabsController<string>();
  const compactMode = signal(false);
  const framework = signal<string | null>("rust");
  const itemOrder = signal<string[]>(["Alpha", "Beta", "Gamma"]);
  const notifyEnabled = signal(true);
  const autoRenew = signal(false);
  const apiKey = signal("sk-live-1234");
  const debugFlag = signal("internal-only");
  const activeTag = signal("v0.2");

  const snapshotItems = signal<AgentComponent[]>([]);
  const snapshotText = signal("No snapshot taken");
  const lastObserved = signal("No changes observed");
  const observeFeed = signal<string[]>([]);
  const actResultText = signal("Idle");
  const offPageResultText = signal("OffPage Idle");
  const confirmPolicy = signal<"deny" | "approve">("deny");
  const demoRunning = signal(false);
  const demoStepLabel = signal("Ready");

  let demoTimers: ReturnType<typeof setTimeout>[] = [];
  const clearDemoTimers = () => {
    for (const id of demoTimers) clearTimeout(id);
    demoTimers = [];
  };
  cleanup(clearDemoTimers);

  const refreshSnapshot = (emitText: boolean) => {
    const snap = agent.snapshot();
    snapshotItems.set(snap);
    if (emitText) {
      const summary = snap
        .map(
          (c) =>
            `${c.component}[${c.label ?? c.ref}${c.offPage ? ":offPage" : ""}]:${c.actions.join(",")}`
        )
        .join(" | ");
      snapshotText.set(`count=${snap.length} | ${summary}`);
    }
    return snap;
  };

  const initTimer = setTimeout(() => {
    snapshotItems.set(agent.snapshot());
  }, 0);
  cleanup(() => clearTimeout(initTimer));

  observe((change: ObservedChange) => {
    const line = `${change.component}.${change.key}=${JSON.stringify(change.value)} (${change.source})`;
    lastObserved.set(line);
    observeFeed.set([line, ...observeFeed().slice(0, 4)]);
  });

  const runSnapshot = () => {
    refreshSnapshot(true);
  };

  const runAgentAct = async () => {
    const results = await agent.act(
      [
        { ref: "Main Tabs", action: "select", args: ["security"] },
        { ref: "Email Notifications", action: "setChecked", args: [false] },
        { ref: "Priority Queue", action: "move", args: ["Gamma", 0] },
        { ref: "Auto Renew", action: "setChecked", args: [true] },
      ],
      {
        continueOnError: true,
        allow: async (req) => {
          if (req.confirm) {
            return confirmPolicy() === "approve";
          }
          return true;
        },
      }
    );
    actResultText.set(
      results.map((r) => `${r.ref}:${r.action}=${r.ok ? "ok" : r.error}`).join("; ")
    );
    refreshSnapshot(false);
  };

  const runOffPageAct = async () => {
    const snapBefore = agent.snapshot();
    const compactBefore = snapBefore.find((c) => c.label === "Compact Mode");
    const wasOffPage = Boolean(compactBefore?.offPage);
    const results = await agent.act([{ ref: "Compact Mode", action: "toggle" }]);
    const r = results[0];
    offPageResultText.set(
      `wasOffPage=${wasOffPage} result=${r.ok ? "ok" : r.error} compact=${compactMode()}`
    );
    refreshSnapshot(false);
  };

  const resetDemoState = () => {
    clearDemoTimers();
    demoRunning.set(false);
    demoStepLabel.set("Ready");
    searchValue.set("");
    activeTab.set("general");
    compactMode.set(false);
    framework.set("rust");
    itemOrder.set(["Alpha", "Beta", "Gamma"]);
    notifyEnabled.set(true);
    autoRenew.set(false);
    activeTag.set("v0.2");
    confirmPolicy.set("deny");
    actResultText.set("Idle");
    offPageResultText.set("OffPage Idle");
    lastObserved.set("No changes observed");
    observeFeed.set([]);
    setTimeout(() => refreshSnapshot(true), 0);
  };

  const playDemo = () => {
    if (demoRunning()) {
      clearDemoTimers();
      demoRunning.set(false);
      demoStepLabel.set("Stopped");
      return;
    }
    resetDemoState();
    demoRunning.set(true);

    const schedule = (ms: number, label: string, fn: () => void | Promise<void>) => {
      const id = setTimeout(() => {
        if (!demoRunning()) return;
        demoStepLabel.set(label);
        void fn();
      }, ms);
      demoTimers.push(id);
    };

    schedule(300, "1/6 · Inspect semantic tree", () => {
      runSnapshot();
    });
    schedule(1800, "2/6 · User filters Search & Tags", () => {
      searchValue.set("nsh");
      activeTag.set("rust-ipc");
      refreshSnapshot(false);
    });
    schedule(3600, "3/6 · Switch tab -> Compact Mode goes offPage", () => {
      searchValue.set("");
      activeTab.set("security");
      setTimeout(() => refreshSnapshot(false), 30);
    });
    schedule(5800, "4/6 · Agent auto-reveals offPage Compact Mode", async () => {
      await runOffPageAct();
    });
    schedule(8200, "5/6 · Batch act (confirmPolicy: deny)", async () => {
      await runAgentAct();
    });
    schedule(11000, "6/6 · Approve guardrail & retry confirm step", async () => {
      confirmPolicy.set("approve");
      await runAgentAct();
    });
    schedule(13400, "Demo complete", () => {
      demoRunning.set(false);
    });
  };

  const schemeLabel = () => (colorScheme() === "dark" ? "Light" : "Dark");
  const offPageCount = () => snapshotItems().filter((c) => c.offPage).length;

  const searchCard = (
    <AgentScope section="Search">
      <View class="flex-1 min-w-0 gap-3 rounded-xl border border-border bg-card p-4">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="flex-1 min-w-0 text-sm font-semibold text-foreground">
            SearchField (FocusRecovery)
          </Text>
          <View class="shrink-0 rounded-full bg-muted px-2 py-0.5">
            <Text class="text-xs text-muted-foreground">search</Text>
          </View>
        </View>
        <SearchField.Root
          accessibilityLabel="Filter items"
          value={searchValue()}
          onValueChange={(v) => searchValue.set(v)}
          class="flex-row items-center gap-2"
        >
          <SearchField.Input
            placeholder="Type to search"
            class="flex-1 min-w-0 rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground"
          />
          <SearchField.Clear class="rounded-md border border-border bg-muted px-3 py-2">
            <Text class="text-xs font-medium text-foreground">Clear</Text>
          </SearchField.Clear>
        </SearchField.Root>
        <Text class="text-xs text-muted-foreground">{`Query: "${searchValue()}"`}</Text>
      </View>
    </AgentScope>
  );

  const comboboxCard = (
    <AgentScope section="Stack">
      <View class="flex-1 min-w-0 gap-3 rounded-xl border border-border bg-card p-4">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="flex-1 min-w-0 text-sm font-semibold text-foreground">
            Combobox (Overlay + Typeahead)
          </Text>
          <View class="shrink-0 rounded-full bg-muted px-2 py-0.5">
            <Text class="text-xs text-muted-foreground">combobox</Text>
          </View>
        </View>
        <Combobox.Root
          accessibilityLabel="Target Language"
          value={framework()}
          onValueChange={(v) => framework.set(v)}
          class="gap-2"
        >
          <Combobox.Trigger class="flex-row items-center justify-between rounded-md border border-input bg-background px-3 py-2">
            {(state) => (
              <Text class="text-sm text-foreground">
                {`Selected: ${state().value ?? "none"}`}
              </Text>
            )}
          </Combobox.Trigger>
          <Combobox.Content class="w-64 gap-1 rounded-xl border border-border bg-popover p-2">
            <Combobox.Input
              placeholder="Filter languages"
              class="rounded-md border border-input bg-background px-2.5 py-1.5 text-sm text-foreground"
            />
            <Each of={FRAMEWORKS} key={(item) => item.value}>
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
                          : state().highlighted
                            ? "text-sm font-semibold text-foreground"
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
        <Text class="text-xs text-muted-foreground">
          Overlay placement + live typeahead filtering
        </Text>
      </View>
    </AgentScope>
  );

  const tabsCard = (
    <AgentScope section="Workspace">
      <View class="flex-1 min-w-0 gap-3 rounded-xl border border-border bg-card p-4">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="flex-1 min-w-0 text-sm font-semibold text-foreground">
            Tabs (RovingFocus + Selection)
          </Text>
          <View class="shrink-0 rounded-full bg-muted px-2 py-0.5">
            <Text class="text-xs text-muted-foreground">offPage</Text>
          </View>
        </View>
        <Tabs.Root
          accessibilityLabel="Main Tabs"
          controller={tabsCtrl}
          value={activeTab()}
          onValueChange={(v) => activeTab.set(v)}
          class="gap-3"
        >
          <Tabs.List class="flex-row gap-1.5 self-start rounded-lg bg-muted p-1">
            <Tabs.Tab
              value="general"
              label="General"
              class="rounded-md px-3 py-1.5 selected:bg-primary"
            >
              {(state) => (
                <Text
                  class={
                    state().selected
                      ? "text-xs font-semibold text-primary-foreground"
                      : "text-xs font-medium text-muted-foreground"
                  }
                >
                  General
                </Text>
              )}
            </Tabs.Tab>
            <Tabs.Tab
              value="security"
              label="Security"
              class="rounded-md px-3 py-1.5 selected:bg-primary"
            >
              {(state) => (
                <Text
                  class={
                    state().selected
                      ? "text-xs font-semibold text-primary-foreground"
                      : "text-xs font-medium text-muted-foreground"
                  }
                >
                  Security
                </Text>
              )}
            </Tabs.Tab>
          </Tabs.List>

          <Tabs.Panel
            value="general"
            class="gap-2.5 rounded-lg border border-border bg-background p-3"
          >
            <Text class="text-xs font-medium text-muted-foreground">
              General panel content
            </Text>
            <WithAgent
              component="switch"
              label="Compact Mode"
              state={() => ({ checked: compactMode() })}
              actions={{
                setChecked: (checked: boolean) => {
                  compactMode.set(checked);
                  return true;
                },
              }}
            >
              <Switch
                accessibilityLabel="Compact Mode"
                checked={compactMode()}
                onChange={({ checked }) => compactMode.set(checked)}
                class="flex-row items-center gap-3"
                trackClass="w-11 rounded-full bg-muted p-0.5 checked:bg-primary"
                thumbClass="size-5 rounded-full bg-card checked:translate-x-5"
              >
                <Text class="text-sm text-foreground">
                  {compactMode() ? "Compact Mode On" : "Compact Mode Off"}
                </Text>
              </Switch>
            </WithAgent>
          </Tabs.Panel>

          <Tabs.Panel
            value="security"
            class="gap-1.5 rounded-lg border border-border bg-background p-3"
          >
            <Text class="text-xs font-medium text-muted-foreground">
              Security panel content
            </Text>
            <Text class="text-xs text-muted-foreground">
              Compact Mode unmounted into offPage: true
            </Text>
          </Tabs.Panel>
        </Tabs.Root>
      </View>
    </AgentScope>
  );

  const sortableCard = (
    <AgentScope section="Priorities">
      <View class="flex-1 min-w-0 gap-3 rounded-xl border border-border bg-card p-4">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="flex-1 min-w-0 text-sm font-semibold text-foreground">
            SortableList (Reorder)
          </Text>
          <Button
            onPress={() => {
              const cur = itemOrder();
              if (cur.length > 1) {
                itemOrder.set([...cur.slice(1), cur[0]]);
              }
            }}
            class="shrink-0 rounded-md border border-border bg-background px-2.5 py-1"
          >
            <Text class="text-xs font-medium text-foreground">Rotate Order</Text>
          </Button>
        </View>
        <SortableList.Root
          accessibilityLabel="Priority Queue"
          order={itemOrder()}
          onOrderChange={(next) => itemOrder.set(next)}
          class="gap-1.5"
        >
          <Each of={itemOrder()} key={(item) => item}>
            {(item, idx) => (
              <SortableList.Item
                value={item()}
                label={item()}
                class="flex-row items-center justify-between rounded-lg border border-border bg-background px-3 py-2"
              >
                <Text class="text-sm font-medium text-foreground">
                  {`${idx() + 1}. ${item()}`}
                </Text>
                <Text class="text-xs text-muted-foreground">row</Text>
              </SortableList.Item>
            )}
          </Each>
        </SortableList.Root>
        <Text class="text-xs text-muted-foreground">
          {`Order: ${itemOrder().join(" > ")}`}
        </Text>
      </View>
    </AgentScope>
  );

  const tagListCard = (
    <AgentScope section="Tags">
      <View class="flex-1 min-w-0 gap-3 rounded-xl border border-border bg-card p-4">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="flex-1 min-w-0 text-sm font-semibold text-foreground">
            TagList (PropSpec.from)
          </Text>
          <View class="shrink-0 rounded-full bg-muted px-2 py-0.5">
            <Text class="text-xs text-muted-foreground">scroll</Text>
          </View>
        </View>
        <TagList.Root
          horizontal
          activeTag={activeTag()}
          onActiveTagChange={(t) => activeTag.set(t)}
          contentClass="flex-row gap-2"
        >
          <TagList.Item value="v0.2">
            <TagList.Badge class="rounded-lg border border-border bg-background px-3 py-1.5">
              {(state) => (
                <Text class="text-sm font-medium text-foreground">
                  {`Tag:${state().inheritedValue}${state().active ? "*" : ""}`}
                </Text>
              )}
            </TagList.Badge>
          </TagList.Item>
          <TagList.Item value="rust-ipc">
            <TagList.Badge class="rounded-lg border border-border bg-background px-3 py-1.5">
              {(state) => (
                <Text class="text-sm font-medium text-foreground">
                  {`Tag:${state().inheritedValue}${state().active ? "*" : ""}`}
                </Text>
              )}
            </TagList.Badge>
          </TagList.Item>
        </TagList.Root>
        <Text class="text-xs text-muted-foreground">{`Active Tag: ${activeTag()}`}</Text>
      </View>
    </AgentScope>
  );

  const guardrailsCard = (
    <View class="flex-1 min-w-0 gap-3 rounded-xl border border-border bg-card p-4">
      <View class="flex-row items-center justify-between gap-2">
        <Text class="flex-1 min-w-0 text-sm font-semibold text-foreground">
          nsh/base Switch via WithAgent
        </Text>
        <View class="shrink-0 rounded-full bg-muted px-2 py-0.5">
          <Text class="text-xs text-muted-foreground">guardrails</Text>
        </View>
      </View>

      <AgentScope section="Preferences">
        <WithAgent
          component="switch"
          label="Email Notifications"
          state={() => ({ checked: notifyEnabled() })}
          actions={{
            setChecked: (checked: boolean) => {
              notifyEnabled.set(checked);
              return true;
            },
          }}
        >
          <Switch
            accessibilityLabel="Email Notifications"
            checked={notifyEnabled()}
            onChange={({ checked }) => notifyEnabled.set(checked)}
            class="flex-row items-center gap-3"
            trackClass="w-11 rounded-full bg-muted p-0.5 checked:bg-primary"
            thumbClass="size-5 rounded-full bg-card checked:translate-x-5"
          >
            <Text class="text-sm text-foreground">
              {notifyEnabled() ? "Notifications On" : "Notifications Off"}
            </Text>
          </Switch>
        </WithAgent>
      </AgentScope>

      <AgentScope section="Billing" confirm="Approve billing change">
        <WithAgent
          component="switch"
          label="Auto Renew"
          state={() => ({ checked: autoRenew() })}
          actions={{
            setChecked: (checked: boolean) => {
              autoRenew.set(checked);
              return true;
            },
          }}
        >
          <Switch
            accessibilityLabel="Auto Renew"
            checked={autoRenew()}
            onChange={({ checked }) => autoRenew.set(checked)}
            class="flex-row items-center gap-3"
            trackClass="w-11 rounded-full bg-muted p-0.5 checked:bg-primary"
            thumbClass="size-5 rounded-full bg-card checked:translate-x-5"
          >
            <View class="flex-row items-center gap-2">
              <Text class="text-sm text-foreground">
                {autoRenew() ? "Auto Renew On" : "Auto Renew Off"}
              </Text>
              <View class="rounded-full border border-border bg-muted px-2 py-0.5">
                <Text class="text-xs text-muted-foreground">confirm</Text>
              </View>
            </View>
          </Switch>
        </WithAgent>
      </AgentScope>

      <View class="flex-row gap-2">
        <View class="rounded-md bg-muted px-2 py-1">
          <Text class="text-xs text-muted-foreground">Secret: [redacted]</Text>
        </View>
        <View class="rounded-md bg-muted px-2 py-1">
          <Text class="text-xs text-muted-foreground">Internal: hidden</Text>
        </View>
      </View>
    </View>
  );

  const hiddenScopes = (
    <View class="hidden">
      <AgentScope section="Credentials" secret>
        <SearchField.Root
          accessibilityLabel="API Secret"
          value={apiKey()}
          onValueChange={(v) => apiKey.set(v)}
          class="hidden"
        >
          <SearchField.Input masked placeholder="Secret" />
        </SearchField.Root>
      </AgentScope>

      <AgentScope section="Internal" hidden>
        <SearchField.Root
          accessibilityLabel="Hidden Debug"
          value={debugFlag()}
          onValueChange={(v) => debugFlag.set(v)}
          class="hidden"
        >
          <SearchField.Input placeholder="Hidden" />
        </SearchField.Root>
      </AgentScope>
    </View>
  );

  const inspectorSections = (
    <View class="gap-2.5">
      <View class="flex-row items-center justify-between">
        <Text class="text-sm font-bold text-foreground">Agent Inspector</Text>
        <View class="rounded-full border border-border bg-muted px-2.5 py-0.5">
          <Text class="text-xs font-medium text-muted-foreground">
            {`${snapshotItems().length} controls · ${offPageCount()} offPage`}
          </Text>
        </View>
      </View>

      <View class="gap-1.5 rounded-xl border border-border bg-background p-2.5">
        <View class="flex-row gap-1.5">
          <Button onPress={runSnapshot} class="flex-1 items-center rounded-md bg-primary px-2.5 py-1.5">
            <Text class="text-xs font-semibold text-primary-foreground">Take Snapshot</Text>
          </Button>
          <Button
            onPress={runAgentAct}
            class="flex-1 items-center rounded-md border border-border bg-card px-2.5 py-1.5"
          >
            <Text class="text-xs font-semibold text-foreground">Run Agent Act</Text>
          </Button>
        </View>
        <View class="flex-row gap-1.5">
          <Button
            onPress={runOffPageAct}
            class="flex-1 items-center rounded-md border border-border bg-card px-2.5 py-1.5"
          >
            <Text class="text-xs font-medium text-foreground">Act Off-Page</Text>
          </Button>
          <Button
            onPress={() =>
              confirmPolicy.set(confirmPolicy() === "deny" ? "approve" : "deny")
            }
            class="flex-1 items-center rounded-md border border-border bg-card px-2.5 py-1.5"
          >
            <Text class="text-xs font-medium text-foreground">
              {`Confirm Policy: ${confirmPolicy()}`}
            </Text>
          </Button>
        </View>
      </View>

      <View class="gap-1 rounded-xl border border-border bg-background p-2.5">
        <Text class="text-xs font-semibold text-muted-foreground">Execution & Observe</Text>
        <Text class="text-xs text-foreground">{`Act: ${actResultText()}`}</Text>
        <Text class="text-xs text-foreground">{offPageResultText()}</Text>
        <Text class="text-xs text-muted-foreground">{`Observe: ${lastObserved()}`}</Text>
        <Each of={observeFeed().slice(0, 2)} key={(line) => line}>
          {(line) => (
            <View class="rounded bg-muted px-2 py-0.5">
              <Text class="text-xs text-muted-foreground">{line()}</Text>
            </View>
          )}
        </Each>
      </View>

      <View class="gap-1">
        <Text class="text-xs font-semibold text-muted-foreground">
          Live Snapshot Tree (nsh-agent/0.3)
        </Text>
        <Each
          of={snapshotItems()}
          key={(item) =>
            `${item.ref}:${item.label ?? item.component}:${item.offPage ? "1" : "0"}`
          }
        >
          {(item) => (
            <View class="gap-0.5 rounded-lg border border-border bg-background px-2.5 py-1">
              <View class="flex-row items-center justify-between gap-2">
                <View class="flex-1 min-w-0 flex-row items-center gap-1.5">
                  <View class="shrink-0 rounded bg-primary px-1.5 py-0.5">
                    <Text class="text-xs font-bold text-primary-foreground">{item().ref}</Text>
                  </View>
                  <Text class="flex-1 min-w-0 text-xs font-semibold text-foreground">
                    {item().label ?? item().component}
                  </Text>
                </View>
                <View class="shrink-0 flex-row items-center gap-1">
                  <Text class="text-xs text-muted-foreground">{item().component}</Text>
                  {item().offPage ? (
                    <View class="rounded bg-muted px-1.5 py-0.5">
                      <Text class="text-xs font-medium text-destructive">offPage</Text>
                    </View>
                  ) : null}
                  {item().confirm ? (
                    <View class="rounded bg-muted px-1.5 py-0.5">
                      <Text class="text-xs font-medium text-muted-foreground">confirm</Text>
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

      <View class="gap-1 rounded-xl border border-border bg-background p-2.5">
        <Text class="text-xs font-semibold text-muted-foreground">Raw Snapshot Summary</Text>
        <Text class="text-xs text-muted-foreground">{snapshotText()}</Text>
      </View>
    </View>
  );

  if (!isDesktop) {
    return (
      <Scroll class="flex-1 bg-background" contentClass="gap-4 p-4">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-lg font-bold text-foreground">NSH UI SDK Showcase</Text>
          <Button
            onPress={() => setColorScheme(colorScheme() === "dark" ? "light" : "dark")}
            class="rounded-md border border-border bg-card px-2.5 py-1"
          >
            <Text class="text-xs text-foreground">{schemeLabel()}</Text>
          </Button>
        </View>
        {searchCard}
        {tabsCard}
        {tagListCard}
        {comboboxCard}
        {sortableCard}
        {guardrailsCard}
        {hiddenScopes}
        <View class="rounded-xl border border-border bg-card p-3">{inspectorSections}</View>
      </Scroll>
    );
  }

  return (
    <View class="flex-1 bg-background">
      <View class="flex-row items-center justify-between border-b border-border bg-card px-5 py-3">
        <View class="flex-row items-center gap-3">
          <Text class="text-base font-bold text-foreground">NSH UI SDK Showcase</Text>
          <View class="rounded-full border border-border bg-muted px-2.5 py-0.5">
            <Text class="text-xs font-medium text-muted-foreground">v0.9.0 · nsh-agent/0.3</Text>
          </View>
          <Text class="text-xs text-muted-foreground">
            {`Headless Primitives + Semantic MCP Bridge · ${demoStepLabel()}`}
          </Text>
        </View>
        <View class="flex-row items-center gap-2">
          <Button onPress={playDemo} class="rounded-md bg-primary px-3 py-1.5">
            <Text class="text-xs font-medium text-primary-foreground">
              {demoRunning() ? "Stop Demo" : "Play Demo"}
            </Text>
          </Button>
          <Button
            onPress={resetDemoState}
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
          <View class="flex-row gap-4">
            {searchCard}
            {comboboxCard}
          </View>
          <View class="flex-row gap-4">
            {tabsCard}
            {sortableCard}
          </View>
          <View class="flex-row gap-4">
            {tagListCard}
            {guardrailsCard}
          </View>
          {hiddenScopes}
        </Scroll>

        <Scroll
          class="shrink-0 border-l border-border bg-card"
          style={{ width: 400 }}
          contentClass="gap-2.5 p-3.5"
        >
          {inspectorSections}
        </Scroll>
      </View>
    </View>
  );
}

mount(() =>
  isDesktop ? (
    <Window
      id="main"
      title="nsh-ui-sdk · Headless UI + Agent Bridge"
      defaultSize={{ width: 1240, height: 860 }}
      minSize={{ width: 960, height: 640 }}
      defaultPosition="center"
    >
      {App}
    </Window>
  ) : (
    <App />
  )
);
