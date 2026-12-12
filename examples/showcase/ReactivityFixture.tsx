import {
  type JSX,
  mount,
  platform,
  signal,
  Text,
  View,
} from "nsh";
import { Button } from "nsh/base";
import { Window } from "nsh/desktop";
import { createParts, definePrimitive } from "nsh-ui-sdk";
import { AgentScope, createAgent } from "nsh-ui-sdk/agent";
import { combobox, tabs } from "nsh-ui-sdk/primitives";

const Tabs = createParts(tabs);
const Combobox = createParts(combobox, { input: "input", content: "overlay" });

const selectableItem = definePrimitive({
  name: "dyn-select-box",
  options: {
    selected: "string",
    accessibilityLabel: "string",
  },
  state: (opts: { selected?: string; accessibilityLabel?: string }) => ({
    selected: opts.selected ?? "alpha",
  }),
  sync: (opts) => (opts.selected === undefined ? {} : { selected: opts.selected }),
  api: (ctx) => ({
    pick: (val: string) => {
      ctx.store.set({ selected: val });
      return true;
    },
  }),
  slots: (slot) => ({
    root: slot({}),
    option: slot<{ value: string }, { active: boolean; value: string }>({
      props: { value: "string" },
      selects: {
        selected: ({ key }) => [key],
      },
      state: (state, part) => ({
        active: state.selected === part.props.value,
        value: part.props.value,
      }),
      bindings: (_, part) => ({
        role: "button",
        focusable: true,
        accessibilityLabel: `Opt ${part.props.value}`,
      }),
    }),
  }),
});

const DynBox = createParts(selectableItem);

function ReactivityFixture(): JSX.Element {
  const agent = createAgent();
  const outerTab = signal<string | null>("home");
  const childRefs = signal("Refs: none");
  const firstChildRef = signal<string | null>(null);
  const childToggle = signal(false);

  const dynKey = signal("alpha");
  const reactiveChildText = signal("Child v1");
  const rows = signal(["r1", "r2", "r3"]);
  const comboboxVal = signal<string | null>("rust");

  const recordNestedRef = () => {
    const outer = agent.snapshot().find((c) => c.label === "Outer Nav");
    const comp = agent
      .snapshot()
      .find((c) => c.label === "Nested Dynamic Tabs" && !c.offPage);
    if (!comp) return;
    const prev = firstChildRef();
    const tid = outer?.testId ?? "none";
    if (!prev) {
      firstChildRef.set(comp.ref);
      childRefs.set(`Refs: first=${comp.ref} outerTestId=${tid}`);
    } else {
      childRefs.set(
        `Refs: first=${prev} second=${comp.ref} same=${prev === comp.ref} outerTestId=${tid}`
      );
    }
  };

  return (
    <View class="gap-2 p-3">
      <AgentScope section="Outer">
        <Tabs.Root
          accessibilityLabel="Outer Nav"
          testID="outer.tabs"
          value={outerTab()}
          onValueChange={(v) => outerTab.set(v)}
        >
          <Tabs.List class="flex-row gap-2">
            <Tabs.Tab value="home" label="Home">
              <Text>Home</Text>
            </Tabs.Tab>
            <Tabs.Tab value="away" label="Away">
              <Text>Away</Text>
            </Tabs.Tab>
          </Tabs.List>

          <Tabs.Panel value="home">
            <Tabs.Root accessibilityLabel="Nested Dynamic Tabs" defaultValue="n1">
              <Tabs.List class="flex-row gap-2">
                <Tabs.Tab value="n1" label="Nested One">
                  <Text>Nested One</Text>
                </Tabs.Tab>
              </Tabs.List>
              <Tabs.Panel value="n1">
                {() => <Text>{reactiveChildText()}</Text>}
              </Tabs.Panel>
            </Tabs.Root>
          </Tabs.Panel>

          <Tabs.Panel value="away">
            <Text>Away Panel</Text>
          </Tabs.Panel>
        </Tabs.Root>
      </AgentScope>

      <Button onPress={recordNestedRef}>
        <Text>Inspect Nested Ref</Text>
      </Button>
      <Text>{childRefs()}</Text>

      <DynBox.Root selected="beta">
        <DynBox.Option value={dynKey()}>
          {(state) => (
            <Text>{`DynOpt:${state().value}:${state().active ? "on" : "off"}`}</Text>
          )}
        </DynBox.Option>
      </DynBox.Root>

      <Button onPress={() => dynKey.set(dynKey() === "alpha" ? "beta" : "alpha")}>
        <Text>Switch DynKey</Text>
      </Button>
      <Button onPress={() => reactiveChildText.set("Child v2")}>
        <Text>Update Reactive Child</Text>
      </Button>
      <Button onPress={() => rows.set([])}>
        <Text>Clear Rows</Text>
      </Button>

      <Tabs.Root defaultValue="r1">
        <Tabs.List>
          <Each of={rows()} key={(r: string) => r}>
            {(r: () => string) => (
              <Tabs.Tab value={r()} label={`Row ${r()}`}>
                <Text>{r()}</Text>
              </Tabs.Tab>
            )}
          </Each>
        </Tabs.List>
      </Tabs.Root>

      <Combobox.Root
        defaultOpen
        accessibilityLabel="Default Open Combo"
        value={comboboxVal()}
        onValueChange={(v) => comboboxVal.set(v)}
      >
        <Combobox.Trigger>
          <Text>ComboTrigger</Text>
        </Combobox.Trigger>
        <Combobox.Content>
          <Combobox.Item value="rust" label="Rust Option">
            <Text>Rust Option</Text>
          </Combobox.Item>
        </Combobox.Content>
      </Combobox.Root>

      <If when={childToggle()}>
        {() => <Text>Toggled</Text>}
      </If>
    </View>
  );
}

const isDesktop =
  platform.os === "macos" ||
  platform.os === "windows" ||
  platform.os === "linux";

mount(() => (isDesktop ? <Window id="main">{ReactivityFixture}</Window> : <ReactivityFixture />));
