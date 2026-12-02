import { type JSX, mount, platform, Scroll, signal, Text, View, type ViewProps } from "nsh";
import { Button, Switch } from "nsh/base";
import { Window } from "nsh/desktop";
import { createParts, definePrimitive } from "nsh-ui-sdk";
import { AgentScope, createAgent, WithAgent } from "nsh-ui-sdk/agent";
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
      class={props.class ?? "rounded bg-muted px-3 py-2"}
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

  const snapshotText = signal("No snapshot taken");
  const lastObserved = signal("No changes observed");
  const actResultText = signal("Idle");
  const offPageResultText = signal("OffPage Idle");
  const confirmPolicy = signal<"deny" | "approve">("deny");

  observe((change: ObservedChange) => {
    lastObserved.set(
      `${change.component}.${change.key}=${JSON.stringify(change.value)} (${change.source})`
    );
  });

  const runSnapshot = () => {
    const snap = agent.snapshot();
    const summary = snap
      .map(
        (c) =>
          `${c.component}[${c.label ?? c.ref}${c.offPage ? ":offPage" : ""}]:${c.actions.join(",")}`
      )
      .join(" | ");
    snapshotText.set(`count=${snap.length} | ${summary}`);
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
  };

  const runOffPageAct = async () => {
    const snapBefore = agent.snapshot();
    const compactBefore = snapBefore.find((c) => c.label === "Compact Mode");
    const wasOffPage = Boolean(compactBefore?.offPage);
    const results = await agent.act([
      { ref: "Compact Mode", action: "toggle" },
    ]);
    const r = results[0];
    offPageResultText.set(
      `wasOffPage=${wasOffPage} result=${r.ok ? "ok" : r.error} compact=${compactMode()}`
    );
  };

  return (
    <Scroll class="flex-1 bg-background" contentClass="gap-4 p-4">
      <Text class="text-lg font-bold text-foreground">NSH UI SDK Showcase</Text>

      <AgentScope section="Search">
        <View class="gap-2 rounded-lg border border-border p-3">
          <Text class="font-semibold text-foreground">SearchField (FocusRecovery)</Text>
          <SearchField.Root
            accessibilityLabel="Filter items"
            value={searchValue()}
            onValueChange={(v) => searchValue.set(v)}
            class="flex-row items-center gap-2"
          >
            <SearchField.Input
              placeholder="Type to search"
              class="flex-1 rounded border border-input px-3 py-2 text-foreground"
            />
            <SearchField.Clear class="rounded bg-muted px-3 py-2">
              <Text class="text-foreground">Clear</Text>
            </SearchField.Clear>
          </SearchField.Root>
          <Text class="text-xs text-muted-foreground">{`Query: "${searchValue()}"`}</Text>
        </View>
      </AgentScope>

      <AgentScope section="Workspace">
        <View class="gap-2 rounded-lg border border-border p-3">
          <Text class="font-semibold text-foreground">Tabs (RovingFocus + Selection)</Text>
          <Tabs.Root
            accessibilityLabel="Main Tabs"
            controller={tabsCtrl}
            value={activeTab()}
            onValueChange={(v) => activeTab.set(v)}
            class="gap-2"
          >
            <Tabs.List class="flex-row gap-2">
              <Tabs.Tab
                value="general"
                label="General"
                class="rounded border border-border px-3 py-1.5 selected:bg-primary"
              >
                {(state) => (
                  <Text class={state().selected ? "text-primary-foreground" : "text-foreground"}>
                    General
                  </Text>
                )}
              </Tabs.Tab>
              <Tabs.Tab
                value="security"
                label="Security"
                class="rounded border border-border px-3 py-1.5 selected:bg-primary"
              >
                {(state) => (
                  <Text class={state().selected ? "text-primary-foreground" : "text-foreground"}>
                    Security
                  </Text>
                )}
              </Tabs.Tab>
            </Tabs.List>

            <Tabs.Panel value="general" class="gap-2 rounded bg-muted p-2">
              <Text class="text-foreground">General panel content</Text>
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
                  trackClass="w-11 rounded-full bg-background p-0.5 checked:bg-primary"
                  thumbClass="size-5 rounded-full bg-foreground checked:translate-x-5"
                >
                  <Text class="text-foreground">
                    {compactMode() ? "Compact Mode On" : "Compact Mode Off"}
                  </Text>
                </Switch>
              </WithAgent>
            </Tabs.Panel>
            <Tabs.Panel value="security" class="rounded bg-muted p-2">
              <Text class="text-foreground">Security panel content</Text>
            </Tabs.Panel>
          </Tabs.Root>
        </View>
      </AgentScope>

      <AgentScope section="Tags">
        <View class="gap-2 rounded-lg border border-border p-3">
          <Text class="font-semibold text-foreground">TagList (PropSpec.from + Scroll Target)</Text>
          <TagList.Root
            horizontal
            activeTag={activeTag()}
            onActiveTagChange={(t) => activeTag.set(t)}
            contentClass="flex-row gap-2"
          >
            <TagList.Item value="v0.2">
              <TagList.Badge class="rounded border border-border px-2.5 py-1">
                {(state) => (
                  <Text class="text-foreground">
                    {`Tag:${state().inheritedValue}${state().active ? "*" : ""}`}
                  </Text>
                )}
              </TagList.Badge>
            </TagList.Item>
            <TagList.Item value="rust-ipc">
              <TagList.Badge class="rounded border border-border px-2.5 py-1">
                {(state) => (
                  <Text class="text-foreground">
                    {`Tag:${state().inheritedValue}${state().active ? "*" : ""}`}
                  </Text>
                )}
              </TagList.Badge>
            </TagList.Item>
          </TagList.Root>
          <Text class="text-xs text-muted-foreground">{`Active Tag: ${activeTag()}`}</Text>
        </View>
      </AgentScope>

      <AgentScope section="Stack">
        <View class="gap-2 rounded-lg border border-border p-3">
          <Text class="font-semibold text-foreground">Combobox (Popup + Overlay + Typeahead)</Text>
          <Combobox.Root
            accessibilityLabel="Target Language"
            value={framework()}
            onValueChange={(v) => framework.set(v)}
            class="gap-2"
          >
            <Combobox.Trigger class="flex-row items-center justify-between rounded border border-input px-3 py-2">
              {(state) => (
                <Text class="text-foreground">{`Selected: ${state().value ?? "none"}`}</Text>
              )}
            </Combobox.Trigger>
            <Combobox.Content class="w-64 gap-1 rounded-lg border border-border bg-background p-2">
              <Combobox.Input
                placeholder="Filter languages"
                class="rounded border border-input px-2 py-1 text-foreground"
              />
              <Each of={FRAMEWORKS} key={(item) => item.value}>
                {(item) => (
                  <Combobox.Item
                    value={item().value}
                    label={item().label}
                    class="rounded px-2 py-1.5 selected:bg-primary"
                  >
                    {(state) => (
                      <Text
                        class={
                          state().selected
                            ? "text-primary-foreground"
                            : state().highlighted
                              ? "font-semibold text-foreground"
                              : "text-foreground"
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
      </AgentScope>

      <AgentScope section="Priorities">
        <View class="gap-2 rounded-lg border border-border p-3">
          <Text class="font-semibold text-foreground">SortableList (Reorder + RovingFocus)</Text>
          <SortableList.Root
            accessibilityLabel="Priority Queue"
            order={itemOrder()}
            onOrderChange={(next) => itemOrder.set(next)}
            class="gap-1"
          >
            <Each of={itemOrder()} key={(item) => item}>
              {(item, idx) => (
                <SortableList.Item
                  value={item()}
                  label={item()}
                  class="flex-row items-center justify-between rounded border border-border px-3 py-2"
                >
                  <Text class="text-foreground">{`${idx() + 1}. ${item()}`}</Text>
                </SortableList.Item>
              )}
            </Each>
          </SortableList.Root>
          <View class="flex-row gap-2">
            <Button
              onPress={() => {
                const cur = itemOrder();
                if (cur.length > 1) {
                  itemOrder.set([...cur.slice(1), cur[0]]);
                }
              }}
              class="rounded border border-border px-3 py-1"
            >
              <Text class="text-foreground">Rotate Order</Text>
            </Button>
          </View>
          <Text class="text-xs text-muted-foreground">{`Order: ${itemOrder().join(" > ")}`}</Text>
        </View>
      </AgentScope>

      <AgentScope section="Preferences">
        <View class="gap-2 rounded-lg border border-border p-3">
          <Text class="font-semibold text-foreground">nsh/base Switch via WithAgent</Text>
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
              thumbClass="size-5 rounded-full bg-background checked:translate-x-5"
            >
              <Text class="text-foreground">
                {notifyEnabled() ? "Notifications On" : "Notifications Off"}
              </Text>
            </Switch>
          </WithAgent>
        </View>
      </AgentScope>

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
            thumbClass="size-5 rounded-full bg-background checked:translate-x-5"
          >
            <Text class="text-foreground">
              {autoRenew() ? "Auto Renew On" : "Auto Renew Off"}
            </Text>
          </Switch>
        </WithAgent>
      </AgentScope>

      <View class="gap-2 rounded-lg border border-border bg-muted p-3">
        <Text class="font-semibold text-foreground">Agent Inspector</Text>
        <View class="flex-row flex-wrap gap-2">
          <Button onPress={runSnapshot} class="rounded bg-primary px-3 py-1.5">
            <Text class="text-primary-foreground">Take Snapshot</Text>
          </Button>
          <Button onPress={runAgentAct} class="rounded border border-border bg-background px-3 py-1.5">
            <Text class="text-foreground">Run Agent Act</Text>
          </Button>
          <Button onPress={runOffPageAct} class="rounded border border-border bg-background px-3 py-1.5">
            <Text class="text-foreground">Act Off-Page</Text>
          </Button>
          <Button
            onPress={() =>
              confirmPolicy.set(confirmPolicy() === "deny" ? "approve" : "deny")
            }
            class="rounded border border-border bg-background px-3 py-1.5"
          >
            <Text class="text-foreground">{`Confirm Policy: ${confirmPolicy()}`}</Text>
          </Button>
        </View>
        <Text class="text-xs text-foreground">{snapshotText()}</Text>
        <Text class="text-xs text-foreground">{`Act: ${actResultText()}`}</Text>
        <Text class="text-xs text-foreground">{offPageResultText()}</Text>
        <Text class="text-xs text-muted-foreground">{`Observe: ${lastObserved()}`}</Text>
      </View>
    </Scroll>
  );
}

const isDesktop =
  platform.os === "macos" ||
  platform.os === "windows" ||
  platform.os === "linux";

mount(() => (isDesktop ? <Window id="main">{App}</Window> : <App />));
