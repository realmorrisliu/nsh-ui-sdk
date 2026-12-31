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
import { createChange, createParts, definePrimitive } from "nsh-ui-sdk";
import { createLayerStack } from "nsh-ui-sdk/behaviors";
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
  createDialogController,
  createMenuController,
  createTabsController,
  dialog,
  menu,
  searchField,
  sortableList,
  tabs,
} from "nsh-ui-sdk/primitives";

/** Custom slot component demonstrating `createParts` function delegation. */
function ClearFilterButton(props: ViewProps): JSX.Element {
  return (
    <View
      {...props}
      class={
        props.class ??
        "shrink-0 border border-border bg-muted px-2.5 py-1.5"
      }
    >
      {props.children}
    </View>
  );
}

/** Custom headless Release Channel primitive (`PropSpec.from` + `"scroll"` target + `createChange`). */
const channelSegmented = definePrimitive({
  name: "tag-list",
  options: {
    value: "string",
    onValueChange: "callback",
  },
  state: (opts: { value?: string; onValueChange?: (v: string) => void }) => ({
    value: opts.value ?? "Stable",
  }),
  controlled: ["value"],
  sync: (opts) => (opts.value === undefined ? {} : { value: opts.value }),
  api: (ctx) => {
    const change = createChange<
      { value?: string; onValueChange?: (v: string) => void },
      { value: string }
    >(ctx);
    return {
      selectTag: (tag: string, reason: "item-press" | "imperative" = "imperative") =>
        change("value", tag, { reason }),
    };
  },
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
      bindings: (state, part) => ({
        role: "button",
        focusable: true,
        accessibilityLabel: `Select channel ${part.props.value ?? ""}`,
        accessibilityState: {
          selected: state.value === part.props.value,
        },
        captureKeys: ["enter", "space"],
        onKeyDown: (event) => {
          if ((event.key === "Enter" || event.key === " ") && part.props.value) {
            part.api.selectTag(part.props.value, "item-press");
          }
        },
      }),
      press: (part) => {
        if (part.props.value) {
          part.api.selectTag(part.props.value, "item-press");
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
  clear: ClearFilterButton,
});
const Tabs = createParts(tabs);
const Combobox = createParts(combobox, { input: "input", content: "overlay" });
const ChannelTags = createParts(channelSegmented, { root: "scroll" });
const SortableList = createParts(sortableList);
const Menu = createParts(menu, { content: "overlay" });
const Dialog = createParts(dialog, { content: "overlay" });

const REGIONS = [
  { value: "europe", label: "Europe (eu-west)" },
  { value: "us-east", label: "North America (us-east)" },
  { value: "ap-east", label: "Asia Pacific (ap-east)" },
];

const CHANNELS = ["Stable", "Beta", "Canary"];

const INITIAL_QUEUE = [
  "Compile arm64 + x86_64",
  "Notarize Developer ID",
  "Publish GitHub release",
];

const QUEUE_NOTES: Record<string, string> = {
  "Compile arm64 + x86_64": "universal2",
  "Notarize Developer ID": "stapled dmg",
  "Publish GitHub release": "tag v0.9.0",
};

type SkinMode = "editorial" | "macos";
type FieldKey =
  | "Search"
  | "Region"
  | "Channel"
  | "Queue"
  | "Menu"
  | "Webhook"
  | "Auto-Deploy"
  | "Signing Key"
  | "Purge Cache";

interface TraceLine {
  id: string;
  code: string;
  note: string;
  state: "active" | "done" | "blocked";
}

interface ObserveLine {
  id: string;
  label: string;
  key: string;
  valueText: string;
  source: string;
}

interface PendingConfirm {
  detail: string;
  token: string;
}

const isDesktop =
  platform.os === "macos" ||
  platform.os === "windows" ||
  platform.os === "linux";

const SHOWCASE_TOKENS = {
  white: "#FFFFFF",
  surfaceLight: "#EFEFF4",
  borderLight: "#D1D1D6",
  muted: "#6E6E73",
  borderDark: "#3A3A3C",
  surfaceDark: "#1C1C1E",
  ink: "#111111",
  accent: "#007AFF",
  accentDark: "#60A5FA",
  accentWashLight: "#E5EEFF",
  accentWashDark: "#10203D",
  danger: "#D92D20",
  ok: "#0E8A42",
  scrim: "#00000058",
} as const;

function tk(skin: () => SkinMode) {
  const dark = colorScheme() === "dark";
  const ed = skin() === "editorial";
  const T = SHOWCASE_TOKENS;

  return {
    dark,
    ed,
    radius: ed ? 0 : 8,
    btnRadius: ed ? 0 : 6,
    modalRadius: ed ? 0 : 12,
    sidebarBg: ed ? (dark ? T.ink : T.white) : dark ? T.ink : T.surfaceLight,
    mainBg: ed ? (dark ? T.ink : T.white) : dark ? T.surfaceDark : T.white,
    topbarBg: ed ? (dark ? T.ink : T.white) : dark ? T.surfaceDark : T.surfaceLight,
    surfaceBg: ed ? (dark ? T.surfaceDark : T.surfaceLight) : dark ? T.surfaceDark : T.surfaceLight,
    groupBg: ed ? "transparent" : dark ? T.surfaceDark : T.surfaceLight,
    inputBg: ed ? (dark ? T.ink : T.white) : dark ? T.ink : T.white,
    hairline: dark ? T.borderDark : T.borderLight,
    strongBorder: ed ? (dark ? T.white : T.ink) : dark ? T.borderDark : T.borderLight,
    text: dark ? T.white : T.ink,
    muted: T.muted,
    accent: dark ? T.accentDark : T.accent,
    accentWash: dark ? T.accentWashDark : T.accentWashLight,
    accentText: dark ? T.accentDark : T.accent,
    danger: T.danger,
    dangerWash: dark ? T.surfaceDark : T.surfaceLight,
    ok: T.ok,
    modalShadow: ed
      ? undefined
      : dark
        ? `0 20px 48px ${T.scrim}`
        : `0 18px 42px ${T.scrim}`,
  };
}

function FocusSection(props: {
  skin: () => SkinMode;
  title: string;
  active: () => boolean;
  done: () => boolean;
  danger?: boolean;
  children: JSX.Element;
}): JSX.Element {
  return (
    <View
      style={{
        borderRadius: tk(props.skin).radius,
        borderWidth: props.active() ? 2 : 1,
        borderColor: props.active()
          ? props.danger
            ? tk(props.skin).danger
            : tk(props.skin).accent
          : tk(props.skin).hairline,
        backgroundColor: props.active()
          ? props.danger
            ? tk(props.skin).dangerWash
            : tk(props.skin).ed
              ? "transparent"
              : tk(props.skin).accentWash
          : tk(props.skin).groupBg,
        padding: props.active() ? 11 : 12,
        gap: 8,
      }}
    >
      <View class="flex-row items-center justify-between gap-2">
        <Text
          style={{
            fontSize: 12,
            fontWeight: "600",
            color: props.active()
              ? props.danger
                ? tk(props.skin).danger
                : tk(props.skin).accentText
              : tk(props.skin).text,
          }}
        >
          {props.title}
        </Text>
        {props.active() ? (
          <Text
            style={{
              fontFamily: "Menlo",
              fontSize: 10.5,
              fontWeight: "600",
              color: props.danger
                ? tk(props.skin).danger
                : tk(props.skin).accentText,
            }}
          >
            {props.danger ? "confirm required" : "active"}
          </Text>
        ) : props.done() ? (
          <Text
            style={{
              fontFamily: "Menlo",
              fontSize: 10.5,
              color: tk(props.skin).ok,
            }}
          >
            done
          </Text>
        ) : null}
      </View>
      {props.children}
    </View>
  );
}

function AutoDeployRow(props: {
  skin: () => SkinMode;
  checked: () => boolean;
  onSetChecked: (next: boolean) => void;
}): JSX.Element {
  const binding = useAgentBinding({
    id: "sec-auto-deploy",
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
    <View class="flex-row items-center justify-between gap-3">
      <View class="flex-1 min-w-0 gap-0.5">
        <Text style={{ fontSize: 13.5, fontWeight: "500", color: tk(props.skin).text }}>
          Ship signed builds automatically when main CI passes
        </Text>
        <Text
          style={{
            fontFamily: "Menlo",
            fontSize: 11,
            color: props.checked() ? tk(props.skin).ok : tk(props.skin).muted,
          }}
        >
          {props.checked() ? "checked: true (auto-deploy on)" : "checked: false"}
        </Text>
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
        class="shrink-0 flex-row items-center gap-2"
        trackClass="w-11 rounded-full p-0.5"
        trackStyle={{
          backgroundColor: props.checked()
            ? tk(props.skin).ed
              ? tk(props.skin).accent
              : tk(props.skin).ok
            : tk(props.skin).dark
              ? SHOWCASE_TOKENS.borderDark
              : SHOWCASE_TOKENS.borderLight,
        }}
        thumbClass="size-5 rounded-full checked:translate-x-5"
        thumbStyle={{ backgroundColor: SHOWCASE_TOKENS.white }}
      >
        <Text style={{ fontSize: 12, fontWeight: "600", color: tk(props.skin).text }}>
          {props.checked() ? "Auto-Deploy ON" : "OFF"}
        </Text>
      </Switch>
    </View>
  );
}

function SigningKeyRow(props: {
  skin: () => SkinMode;
  secretValue: () => string;
  onUpdateSecret: (next: string) => void;
  onRotate: () => void;
}): JSX.Element {
  const binding = useAgentBinding({
    id: "sec-signing-key",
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
    <View class="gap-2">
      <View
        class="flex-row items-center justify-between gap-2"
        style={{
          borderRadius: tk(props.skin).btnRadius,
          borderWidth: 1,
          borderColor: tk(props.skin).hairline,
          backgroundColor: tk(props.skin).inputBg,
          paddingLeft: 12,
          paddingRight: 8,
          paddingTop: 7,
          paddingBottom: 7,
        }}
      >
        <Text
          style={{
            fontFamily: "Menlo",
            fontSize: 13,
            color: tk(props.skin).text,
          }}
        >
          {props.secretValue() ? "••••••••••••••••••••••••" : "(empty)"}
        </Text>
        <Button
          accessibilityLabel="Rotate Signing Key"
          onPress={() => {
            const prev = props.secretValue();
            props.onRotate();
            binding.emitChange("value", props.secretValue(), prev, "press");
          }}
          style={{
            borderRadius: tk(props.skin).btnRadius,
            borderWidth: 1,
            borderColor: tk(props.skin).strongBorder,
            backgroundColor: tk(props.skin).surfaceBg,
            paddingLeft: 10,
            paddingRight: 10,
            paddingTop: 4,
            paddingBottom: 4,
          }}
        >
          <Text style={{ fontSize: 11.5, fontWeight: "600", color: tk(props.skin).text }}>
            Rotate Key
          </Text>
        </Button>
      </View>
      <Text style={{ fontSize: 11.5, color: tk(props.skin).muted }}>
        {`Secret scope: snapshot() and observe() always receive ${REDACTED}`}
      </Text>
    </View>
  );
}

function PurgeCacheRow(props: {
  skin: () => SkinMode;
  purgeCount: () => number;
  onPurge: () => void;
}): JSX.Element {
  const binding = useAgentBinding({
    id: "sec-purge-cache",
    component: "button",
    label: () => "Purge Edge Cache",
    confirm: "Purge live edge cache across 38 regions?",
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
    <View class="flex-row items-center justify-between gap-3">
      <View class="flex-1 min-w-0 gap-0.5">
        <Text style={{ fontSize: 13.5, fontWeight: "500", color: tk(props.skin).text }}>
          {props.purgeCount() === 0
            ? "Edge CDN status: Warm (38 regions)"
            : `Edge CDN status: Purged ${props.purgeCount()}x`}
        </Text>
        <Text style={{ fontSize: 11.5, color: tk(props.skin).muted }}>
          Protected by confirm guardrail; AI invocations block fail-closed for confirmToken
        </Text>
      </View>
      <Button
        accessibilityLabel="Purge Cache"
        onPress={() => {
          const prev = props.purgeCount();
          props.onPurge();
          binding.emitChange("purgeCount", prev + 1, prev, "press");
        }}
        style={{
          borderRadius: tk(props.skin).btnRadius,
          borderWidth: 1,
          borderColor: tk(props.skin).danger,
          backgroundColor: tk(props.skin).dangerWash,
          paddingLeft: 12,
          paddingRight: 12,
          paddingTop: 6,
          paddingBottom: 6,
        }}
      >
        <Text style={{ fontSize: 12, fontWeight: "600", color: tk(props.skin).danger }}>
          Purge Cache
        </Text>
      </Button>
    </View>
  );
}

function formatObserveVal(v: unknown): string {
  if (Array.isArray(v)) {
    return v.length > 0 ? `[top: "${String(v[0])}"]` : "[]";
  }
  return JSON.stringify(v);
}

function MenuOptionLabel(props: {
  skin: () => SkinMode;
  focused: () => boolean;
  text: string;
}): JSX.Element {
  return (
    <View
      style={{
        borderRadius: tk(props.skin).btnRadius,
        paddingLeft: 10,
        paddingRight: 10,
        paddingTop: 6,
        paddingBottom: 6,
        backgroundColor: props.focused()
          ? tk(props.skin).ed
            ? tk(props.skin).text
            : tk(props.skin).accent
          : "transparent",
      }}
    >
      <Text
        style={{
          fontSize: 12.5,
          fontWeight: props.focused() ? "600" : "400",
          color: props.focused()
            ? tk(props.skin).ed
              ? tk(props.skin).mainBg
              : SHOWCASE_TOKENS.white
            : tk(props.skin).text,
        }}
      >
        {props.text}
      </Text>
    </View>
  );
}

function App() {
  const agent = createAgent();
  const layerStack = createLayerStack();
  const tabsCtrl = createTabsController<string>();
  const menuCtrl = createMenuController();
  const dialogCtrl = createDialogController();

  const skin = signal<SkinMode>("editorial");
  const activeTab = signal<string | null>("pipeline");
  const filterQuery = signal("");
  const region = signal<string | null>("europe");
  const channel = signal("Stable");
  const queueOrder = signal<string[]>([...INITIAL_QUEUE]);
  const checksumStatus = signal("Pending");
  const webhookUrl = signal("https://hooks.example.com/staging");
  const dialogOpen = signal(false);

  const autoDeploy = signal(false);
  const signingKey = signal("nsh_live_9f4a8c2e1b");
  const keyVer = signal(1);
  const purgeCount = signal(0);
  const internalDebug = signal("debug-secret-trace");

  const started = signal(false);
  const running = signal(false);
  const currentAct = signal<0 | 1 | 2 | 3 | 4>(0);
  const activeField = signal<FieldKey | null>(null);
  const doneFields = signal<FieldKey[]>([]);
  const trace = signal<TraceLine[]>([]);
  const observeFeed = signal<ObserveLine[]>([]);
  const pendingConfirm = signal<PendingConfirm | null>(null);
  const finalStatus = signal<{ ok: boolean; message: string } | null>(null);

  let traceSeq = 0;
  let observeSeq = 0;
  let timers: ReturnType<typeof setTimeout>[] = [];
  let undeclareList: Array<() => void> = [];

  const clearTimers = () => {
    for (const id of timers) clearTimeout(id);
    timers = [];
  };
  cleanup(clearTimers);
  cleanup(() => {
    for (const u of undeclareList) u();
    undeclareList = [];
  });

  const stopObserve = observe((change: ObservedChange) => {
    const isAgent = change.source === "agent" || change.reason === "agent-act";
    observeFeed.set([
      {
        id: `obs-${++observeSeq}`,
        label: change.label ?? change.component,
        key: change.key,
        valueText: formatObserveVal(change.value),
        source: isAgent ? "agent" : "user",
      },
      ...observeFeed().slice(0, 1),
    ]);
  });
  cleanup(stopObserve);

  const initTimer = setTimeout(() => {
    undeclareList.push(
      declareOffPage({
        component: "search-field",
        label: "Webhook URL",
        section: "Webhook",
        revealBy: "Webhook Dialog",
        revealValue: true,
        actions: ["setValue", "clear"],
      }),
      declareOffPage({
        id: "sec-auto-deploy",
        component: "switch",
        label: "Auto-Deploy",
        section: "Security",
        revealBy: "Workspace Tabs",
        revealValue: "security",
        actions: ["setChecked", "toggle"],
      }),
      declareOffPage({
        id: "sec-signing-key",
        component: "secret-input",
        label: "Signing API Key",
        section: "Security",
        secret: true,
        revealBy: "Workspace Tabs",
        revealValue: "security",
        actions: ["setValue", "clear"],
      }),
      declareOffPage({
        id: "sec-purge-cache",
        component: "button",
        label: "Purge Edge Cache",
        section: "Security",
        confirm: "Purge live edge cache across 38 regions?",
        revealBy: "Workspace Tabs",
        revealValue: "security",
        actions: ["press"],
      })
    );
  }, 0);
  cleanup(() => clearTimeout(initTimer));

  const markDone = (key: FieldKey) => {
    if (!doneFields().includes(key)) {
      doneFields.set([...doneFields(), key]);
    }
  };

  const pushTrace = (entry: Omit<TraceLine, "id">) => {
    const updated = trace().map((t) =>
      t.state === "active" ? { ...t, state: "done" as const } : t
    );
    trace.set([...updated, { ...entry, id: `tr-${++traceSeq}` }]);
  };

  const resetDemo = () => {
    clearTimers();
    started.set(false);
    running.set(false);
    currentAct.set(0);
    activeField.set(null);
    doneFields.set([]);
    trace.set([]);
    observeFeed.set([]);
    pendingConfirm.set(null);
    finalStatus.set(null);
    activeTab.set("pipeline");
    filterQuery.set("");
    region.set("europe");
    channel.set("Stable");
    queueOrder.set([...INITIAL_QUEUE]);
    checksumStatus.set("Pending");
    webhookUrl.set("https://hooks.example.com/staging");
    dialogOpen.set(false);
    autoDeploy.set(false);
    keyVer.set(1);
    signingKey.set("nsh_live_9f4a8c2e1b");
    purgeCount.set(0);
  };

  const handleMenuSelect = (val: string) => {
    if (val === "verify-checksums") {
      checksumStatus.set("Verified");
    } else if (val === "open-webhook") {
      dialogOpen.set(true);
    } else if (val === "reset-order") {
      queueOrder.set([...INITIAL_QUEUE]);
    }
  };

  const runFullWorkflow = (handsFreeTour: boolean) => {
    if (running()) return;
    resetDemo();
    started.set(true);
    running.set(true);

    const stepMs = handsFreeTour ? 1550 : 340;
    const dialogPauseMs = handsFreeTour ? 1850 : 480;
    const overlayHoldMs = handsFreeTour ? 750 : 60;
    const overlayGapMs = handsFreeTour ? 750 : 0;

    const at = (ms: number, fn: () => void | Promise<void>) => {
      const id = setTimeout(() => {
        void fn();
      }, ms);
      timers.push(id);
    };

    const pause = (ms: number) =>
      new Promise<void>((resolve) => {
        const id = setTimeout(resolve, ms);
        timers.push(id);
      });

    // Act 1: Snapshot, hidden debug isolation, SearchField + FocusRecovery, Combobox, TagList, SortableList
    let cursor = 120;
    at(cursor, () => {
      currentAct.set(1);
      const snap: AgentComponent[] = agent.snapshot();
      const offCount = snap.filter((c) => c.offPage).length;
      const hasHidden = snap.some((c) => c.label === "Internal Debug");
      const secretSnap = snap.find((c) => c.label === "Signing API Key");
      pushTrace({
        code: "agent.snapshot()",
        note: `${snap.length} controls (${offCount} offPage) · Internal hidden=${!hasHidden} · Key=${String(secretSnap?.value ?? REDACTED)}`,
        state: "active",
      });
    });

    cursor += stepMs;
    at(cursor, async () => {
      activeField.set("Search");
      await agent.act([
        { ref: "Filter Steps", action: "setValue", args: ["Publish"] },
      ]);
      pushTrace({
        code: 'act("Filter Steps", "setValue", ["Publish"])',
        note: "Narrowed queue to 1 matching step",
        state: "active",
      });
    });

    cursor += stepMs;
    at(cursor, async () => {
      await agent.act([{ ref: "Filter Steps", action: "clear" }]);
      markDone("Search");
      pushTrace({
        code: 'act("Filter Steps", "clear")',
        note: "Cleared query · FocusRecovery restored input focus",
        state: "active",
      });
    });

    cursor += stepMs;
    at(cursor, async () => {
      activeField.set("Region");
      await agent.act([{ ref: "Region", action: "open" }]);
      await pause(overlayHoldMs);
      if (!running()) return;
      await agent.act([
        { ref: "Region", action: "setValue", args: ["ap-east"] },
        { ref: "Region", action: "close" },
      ]);
      markDone("Region");
      pushTrace({
        code: 'act("Region", "setValue", ["ap-east"])',
        note: "Selected Asia Pacific (ap-east) via Combobox overlay",
        state: "active",
      });
    });

    cursor += stepMs + overlayGapMs;
    at(cursor, async () => {
      activeField.set("Channel");
      await agent.act([
        { ref: "Release Channel", action: "selectTag", args: ["Canary"] },
      ]);
      markDone("Channel");
      if (handsFreeTour) {
        await pause(650);
        if (!running()) return;
      }
      activeField.set("Queue");
      await agent.act([
        { ref: "Pipeline Queue", action: "move", args: ["Publish GitHub release", 0] },
      ]);
      markDone("Queue");
      pushTrace({
        code: 'act(["Release Channel" -> "Canary", "Pipeline Queue".move -> #1])',
        note: "Custom PropSpec.from + SortableList moved release to top",
        state: "active",
      });
    });

    // Act 2: Menu + Cold-Start Dialog offPage auto-reveal
    cursor += stepMs + (handsFreeTour ? 650 : 0);
    at(cursor, async () => {
      currentAct.set(2);
      activeField.set("Menu");
      await agent.act([{ ref: "Release Menu", action: "setOpen", args: [true] }]);
      await pause(overlayHoldMs);
      if (!running()) return;
      await agent.act([
        { ref: "Release Menu", action: "selectItem", args: ["verify-checksums"] },
      ]);
      markDone("Menu");
      pushTrace({
        code: 'act("Release Menu", "selectItem", ["verify-checksums"])',
        note: "LayerStack Menu verified SHA-256 checksums",
        state: "active",
      });
    });

    cursor += stepMs + overlayGapMs;
    at(cursor, async () => {
      activeField.set("Webhook");
      const [res] = await agent.act([
        {
          ref: "Webhook URL",
          action: "setValue",
          args: ["https://hooks.example.com/v0.9"],
        },
      ]);
      if (res.ok) {
        markDone("Webhook");
        pushTrace({
          code: 'act("Webhook URL", "setValue", ["https://hooks.example.com/v0.9"])',
          note: "Auto-opened offPage Webhook Dialog via LayerStack",
          state: "active",
        });
      }
    });

    cursor += dialogPauseMs;
    at(cursor, async () => {
      await agent.act([{ ref: "Webhook Dialog", action: "setOpen", args: [false] }]);
    });

    // Act 3: Cross-Tab offPage auto-reveal + Secret masking
    cursor += stepMs;
    at(cursor, async () => {
      currentAct.set(3);
      activeField.set("Auto-Deploy");
      const [r1] = await agent.act([
        { ref: "Auto-Deploy", action: "setChecked", args: [true] },
      ]);
      if (r1.ok) {
        markDone("Auto-Deploy");
      }
      activeField.set("Signing Key");
      const [r2] = await agent.act([
        { ref: "Signing API Key", action: "setValue", args: ["nsh_live_rotated_v2"] },
      ]);
      if (r2.ok) {
        markDone("Signing Key");
      }
      pushTrace({
        code: 'act(["Auto-Deploy" -> true, "Signing API Key" -> new])',
        note: `Auto-switched to Security tab · key stays ${REDACTED}`,
        state: "active",
      });
    });

    // Act 4: Fail-closed confirmToken gate
    cursor += stepMs;
    at(cursor, async () => {
      currentAct.set(4);
      activeField.set("Purge Cache");
      const [res] = await agent.act(
        [{ ref: "Purge Edge Cache", action: "press" }],
        { twoPhaseConfirm: true }
      );
      if (!res.ok && res.error === "confirmation-required" && res.confirmToken) {
        pushTrace({
          code: 'act("Purge Edge Cache", "press")',
          note: "Blocked fail-closed: confirmation-required (HMAC confirmToken minted)",
          state: "blocked",
        });
        pendingConfirm.set({
          detail: res.detail ?? "Purge live edge cache across 38 regions?",
          token: res.confirmToken,
        });
        if (!handsFreeTour) {
          running.set(false);
        }
      }
    });

    if (handsFreeTour) {
      cursor += 2800;
      at(cursor, async () => {
        await approvePending();
      });
    }
  };

  const approvePending = async () => {
    const pending = pendingConfirm();
    if (!pending) return;
    const [res] = await agent.act(
      [
        {
          ref: "Purge Edge Cache",
          action: "press",
          confirmToken: pending.token,
        },
      ],
      { twoPhaseConfirm: true }
    );
    pendingConfirm.set(null);
    running.set(false);
    if (res.ok) {
      markDone("Purge Cache");
      activeField.set(null);
      const checks = await agent.act([
        { ref: "Auto-Deploy", action: "expect", args: ["checked", true] },
        { ref: "Internal Debug", action: "expect", args: ["visible", false] },
      ]);
      const passedCount = checks.filter((c) => c.ok).length;
      trace.set(
        trace().map((t) =>
          t.state === "blocked" || t.state === "active"
            ? { ...t, state: "done" }
            : t
        )
      );
      finalStatus.set({
        ok: true,
        message: `Verified confirmToken · Purged ${purgeCount()}x · expect(${passedCount}/2) passed`,
      });
    }
  };

  const denyPending = () => {
    if (!pendingConfirm()) return;
    pendingConfirm.set(null);
    activeField.set(null);
    running.set(false);
    finalStatus.set({
      ok: false,
      message: "Denied by human · Edge cache left untouched",
    });
  };

  const filteredQueue = () => {
    const q = filterQuery().trim().toLowerCase();
    const list = queueOrder();
    if (!q) return list;
    return list.filter((s) => s.toLowerCase().includes(q));
  };

  const regionLabel = () =>
    REGIONS.find((r) => r.value === region())?.label ?? "Select region";

  const clauseStyle = (key: FieldKey, danger = false) => {
    if (activeField() === key) {
      return {
        color: danger ? tk(skin).danger : tk(skin).accentText,
        fontWeight: "700" as const,
      };
    }
    if (doneFields().includes(key)) {
      return {
        color: tk(skin).ok,
        fontWeight: "600" as const,
      };
    }
    return {
      color: tk(skin).text,
      fontWeight: "400" as const,
    };
  };

  const topBar = (
    <View
      class={
        isDesktop
          ? "flex-row items-center justify-between gap-3 px-5 py-2.5"
          : "flex-wrap flex-row items-center justify-between gap-2 px-4 py-2.5"
      }
      style={{
        backgroundColor: tk(skin).topbarBg,
        borderBottomWidth: 1,
        borderColor: tk(skin).hairline,
      }}
    >
      <View class="flex-row items-center gap-2">
        <Text style={{ fontSize: 15, fontWeight: "700", color: tk(skin).text }}>
          Shipyard
        </Text>
        <Text style={{ fontFamily: "Menlo", fontSize: 11, color: tk(skin).muted }}>
          v0.9.0
        </Text>
        {isDesktop ? (
          <View class="flex-row items-center gap-2">
            <Text style={{ fontSize: 12, color: tk(skin).muted }}>·</Text>
            <Text style={{ fontSize: 12, color: tk(skin).muted }}>
              nsh-ui-sdk · nsh-agent/0.3
            </Text>
          </View>
        ) : null}
      </View>

      <View class="flex-row items-center gap-2">
        <View
          class="flex-row"
          style={{
            borderRadius: tk(skin).btnRadius,
            borderWidth: 1,
            borderColor: tk(skin).hairline,
            backgroundColor: tk(skin).surfaceBg,
            padding: 2,
            gap: 2,
          }}
        >
          <Button
            accessibilityLabel="Skin Editorial"
            onPress={() => skin.set("editorial")}
            style={{
              borderRadius: tk(skin).btnRadius,
              backgroundColor:
                skin() === "editorial" ? tk(skin).text : "transparent",
              paddingLeft: 10,
              paddingRight: 10,
              paddingTop: 4,
              paddingBottom: 4,
            }}
          >
            <Text
              style={{
                fontSize: 11.5,
                fontWeight: skin() === "editorial" ? "600" : "500",
                color:
                  skin() === "editorial" ? tk(skin).mainBg : tk(skin).muted,
              }}
            >
              Editorial
            </Text>
          </Button>
          <Button
            accessibilityLabel="Skin macOS"
            onPress={() => skin.set("macos")}
            style={{
              borderRadius: tk(skin).btnRadius,
              backgroundColor: skin() === "macos" ? tk(skin).text : "transparent",
              paddingLeft: 10,
              paddingRight: 10,
              paddingTop: 4,
              paddingBottom: 4,
            }}
          >
            <Text
              style={{
                fontSize: 11.5,
                fontWeight: skin() === "macos" ? "600" : "500",
                color: skin() === "macos" ? tk(skin).mainBg : tk(skin).muted,
              }}
            >
              macOS
            </Text>
          </Button>
        </View>

        <Button
          accessibilityLabel="Toggle Theme"
          onPress={() => setColorScheme(tk(skin).dark ? "light" : "dark")}
          style={{
            borderRadius: tk(skin).btnRadius,
            borderWidth: 1,
            borderColor: tk(skin).hairline,
            backgroundColor: tk(skin).surfaceBg,
            paddingLeft: 10,
            paddingRight: 10,
            paddingTop: 5,
            paddingBottom: 5,
          }}
        >
          <Text style={{ fontSize: 11.5, fontWeight: "600", color: tk(skin).text }}>
            {tk(skin).dark ? "Light" : "Dark"}
          </Text>
        </Button>
      </View>
    </View>
  );

  const sessionPane = (
    <View
      class={isDesktop ? "shrink-0 flex-col" : "w-full"}
      style={{
        ...(isDesktop ? { width: 420 } : {}),
        backgroundColor: tk(skin).sidebarBg,
        borderRightWidth: isDesktop ? 1 : 0,
        borderBottomWidth: isDesktop ? 0 : 1,
        borderColor: tk(skin).hairline,
      }}
    >
      {/* 4-Act Progress Strip */}
      <View
        class="flex-row items-center justify-between px-4 py-2.5"
        style={{ borderBottomWidth: 1, borderColor: tk(skin).hairline }}
      >
        <Each
          of={[
            { n: 1, label: "1 Inspect" },
            { n: 2, label: "2 Overlays" },
            { n: 3, label: "3 Off-Page" },
            { n: 4, label: "4 Guardrail" },
          ]}
          key={(a) => String(a.n)}
        >
          {(act) => (
            <Text
              style={{
                fontFamily: "Menlo",
                fontSize: 10.5,
                fontWeight: currentAct() === act().n ? "700" : "400",
                color:
                  currentAct() === act().n
                    ? tk(skin).accentText
                    : currentAct() > act().n
                      ? tk(skin).ok
                      : tk(skin).muted,
              }}
            >
              {act().label}
            </Text>
          )}
        </Each>
      </View>

      {/* Session Transcript */}
      <Scroll class={isDesktop ? "flex-1 min-h-0" : "shrink-0"} contentClass="gap-2 p-3.5">
        <View
          style={{
            borderRadius: tk(skin).radius,
            borderWidth: 1,
            borderColor: tk(skin).hairline,
            backgroundColor: tk(skin).mainBg,
            padding: 10,
          }}
        >
          <Text style={{ fontSize: 12.5, lineHeight: 18, color: tk(skin).text }}>
            {"Prepare v0.9.0: "}
            <Text style={clauseStyle("Search")}>filter & clear steps</Text>
            {", move to "}
            <Text style={clauseStyle("Region")}>Asia Pacific</Text>
            {" "}
            <Text style={clauseStyle("Channel")}>Canary</Text>
            {", "}
            <Text style={clauseStyle("Queue")}>prioritize release</Text>
            {", "}
            <Text style={clauseStyle("Menu")}>verify checksums</Text>
            {", set "}
            <Text style={clauseStyle("Webhook")}>webhook URL</Text>
            {", enable "}
            <Text style={clauseStyle("Auto-Deploy")}>Auto-Deploy</Text>
            {", rotate "}
            <Text style={clauseStyle("Signing Key")}>signing key</Text>
            {", and "}
            <Text style={clauseStyle("Purge Cache", true)}>purge edge cache</Text>
            {"."}
          </Text>
        </View>

        {!started() ? (
          <Text style={{ fontSize: 12.5, lineHeight: 19, color: tk(skin).muted }}>
            Press Run Agent for the interactive flow (stops for your approval
            before purging cache), or Auto Tour for a hands-free walkthrough across
            all 4 acts.
          </Text>
        ) : (
          <View class="gap-1">
            <Each of={trace()} key={(t) => t.id}>
              {(item) => (
                <View
                  style={{
                    borderRadius: tk(skin).radius,
                    backgroundColor:
                      item().state === "active"
                        ? tk(skin).ed
                          ? tk(skin).accent
                          : tk(skin).accentWash
                        : item().state === "blocked"
                          ? tk(skin).dangerWash
                          : "transparent",
                    paddingLeft: 8,
                    paddingRight: 8,
                    paddingTop: 2,
                    paddingBottom: 2,
                  }}
                >
                  <Text
                    style={{
                      fontFamily: "Menlo",
                      fontSize: 10.5,
                      fontWeight: item().state === "done" ? "500" : "700",
                      color:
                        item().state === "active" && tk(skin).ed
                          ? SHOWCASE_TOKENS.white
                          : item().state === "blocked"
                            ? tk(skin).danger
                            : item().state === "active"
                              ? tk(skin).accentText
                              : tk(skin).text,
                    }}
                  >
                    {`→ ${item().code}`}
                  </Text>
                  <Text
                    style={{
                      fontFamily: "Menlo",
                      fontSize: 10,
                      color:
                        item().state === "active" && tk(skin).ed
                          ? SHOWCASE_TOKENS.accentWashLight
                          : item().state === "blocked"
                            ? tk(skin).danger
                            : tk(skin).muted,
                    }}
                  >
                    {item().note}
                  </Text>
                </View>
              )}
            </Each>

            {pendingConfirm() ? (
              <View
                style={{
                  marginTop: 4,
                  borderRadius: tk(skin).radius,
                  borderWidth: 1,
                  borderColor: tk(skin).danger,
                  backgroundColor: tk(skin).dangerWash,
                  padding: 11,
                  gap: 5,
                }}
              >
                <Text
                  style={{
                    fontSize: 12.5,
                    fontWeight: "700",
                    color: tk(skin).danger,
                  }}
                >
                  Confirmation required
                </Text>
                <Text style={{ fontSize: 12, color: tk(skin).text }}>
                  {pendingConfirm()!.detail}
                </Text>
                <Text
                  style={{
                    fontFamily: "Menlo",
                    fontSize: 10.5,
                    color: tk(skin).muted,
                  }}
                >
                  {`confirmToken: ${pendingConfirm()!.token.slice(0, 26)}...`}
                </Text>
                <View class="flex-row gap-2 pt-1">
                  <Button
                    accessibilityLabel="Deny"
                    onPress={denyPending}
                    style={{
                      flex: 1,
                      alignItems: "center",
                      borderRadius: tk(skin).btnRadius,
                      borderWidth: 1,
                      borderColor: tk(skin).strongBorder,
                      backgroundColor: tk(skin).mainBg,
                      paddingTop: 6,
                      paddingBottom: 6,
                    }}
                  >
                    <Text style={{ fontSize: 12, fontWeight: "600", color: tk(skin).text }}>
                      Deny
                    </Text>
                  </Button>
                  <Button
                    accessibilityLabel="Approve"
                    onPress={approvePending}
                    style={{
                      flex: 1,
                      alignItems: "center",
                      borderRadius: tk(skin).btnRadius,
                      backgroundColor: tk(skin).accent,
                      paddingTop: 6,
                      paddingBottom: 6,
                    }}
                  >
                    <Text style={{ fontSize: 12, fontWeight: "600", color: SHOWCASE_TOKENS.white }}>
                      Approve
                    </Text>
                  </Button>
                </View>
              </View>
            ) : null}

            {finalStatus() ? (
              <View
                style={{
                  marginTop: 4,
                  borderRadius: tk(skin).radius,
                  borderWidth: 1,
                  borderColor: finalStatus()!.ok ? tk(skin).ok : tk(skin).hairline,
                  paddingLeft: 10,
                  paddingRight: 10,
                  paddingTop: 7,
                  paddingBottom: 7,
                }}
              >
                <Text
                  style={{
                    fontFamily: "Menlo",
                    fontSize: 11,
                    fontWeight: "600",
                    color: finalStatus()!.ok ? tk(skin).ok : tk(skin).muted,
                  }}
                >
                  {finalStatus()!.message}
                </Text>
              </View>
            ) : null}
          </View>
        )}
      </Scroll>

      {/* Quiet Observe Stream Footer */}
      <View
        class="gap-1 px-4 py-2"
        style={{ borderTopWidth: 1, borderColor: tk(skin).hairline }}
      >
        <View class="flex-row items-center justify-between">
          <Text
            style={{
              fontFamily: "Menlo",
              fontSize: 10.5,
              fontWeight: "600",
              color: tk(skin).muted,
            }}
          >
            observe()
          </Text>
          <Text style={{ fontFamily: "Menlo", fontSize: 10, color: tk(skin).muted }}>
            agent / user
          </Text>
        </View>
        {observeFeed().length === 0 ? (
          <Text style={{ fontFamily: "Menlo", fontSize: 10.5, color: tk(skin).muted }}>
            waiting for semantic mutations...
          </Text>
        ) : (
          <Each of={observeFeed()} key={(ev) => ev.id}>
            {(ev) => (
              <Text
                style={{
                  fontFamily: "Menlo",
                  fontSize: 10.5,
                  color:
                    ev().source === "agent"
                      ? tk(skin).accentText
                      : tk(skin).text,
                }}
              >
                {`[${ev().source}] ${ev().label}.${ev().key} = ${ev().valueText}`}
              </Text>
            )}
          </Each>
        )}
      </View>

      {/* Bottom Action Bar */}
      <View
        class="flex-row items-center justify-between gap-2 px-4 py-3"
        style={{ borderTopWidth: 1, borderColor: tk(skin).hairline }}
      >
        <Button
          accessibilityLabel="Auto Tour"
          onPress={() => runFullWorkflow(true)}
          style={{
            borderRadius: tk(skin).btnRadius,
            borderWidth: 1,
            borderColor: tk(skin).hairline,
            backgroundColor: tk(skin).mainBg,
            paddingLeft: 12,
            paddingRight: 12,
            paddingTop: 7,
            paddingBottom: 7,
          }}
        >
          <Text style={{ fontSize: 12, fontWeight: "600", color: tk(skin).text }}>
            Auto Tour
          </Text>
        </Button>

        <View class="flex-row items-center gap-2">
          {started() ? (
            <Button
              accessibilityLabel="Reset"
              onPress={resetDemo}
              style={{
                borderRadius: tk(skin).btnRadius,
                borderWidth: 1,
                borderColor: tk(skin).hairline,
                backgroundColor: tk(skin).mainBg,
                paddingLeft: 12,
                paddingRight: 12,
                paddingTop: 7,
                paddingBottom: 7,
              }}
            >
              <Text style={{ fontSize: 12, fontWeight: "600", color: tk(skin).text }}>
                Reset
              </Text>
            </Button>
          ) : null}
          <Button
            accessibilityLabel="Run Agent"
            onPress={() => runFullWorkflow(false)}
            style={{
              borderRadius: tk(skin).btnRadius,
              backgroundColor: tk(skin).accent,
              paddingLeft: 16,
              paddingRight: 16,
              paddingTop: 7,
              paddingBottom: 7,
            }}
          >
            <Text style={{ fontSize: 12, fontWeight: "600", color: SHOWCASE_TOKENS.white }}>
              {running() ? "Running..." : "Run Agent"}
            </Text>
          </Button>
        </View>
      </View>
    </View>
  );

  const workspacePane = (
    <Scroll
      class="flex-1 min-w-0"
      style={{ backgroundColor: tk(skin).mainBg }}
      contentClass="p-6 gap-4"
    >
      <Tabs.Root
        testID="shipyard.tabs"
        accessibilityLabel="Workspace Tabs"
        controller={tabsCtrl}
        value={activeTab()}
        onValueChange={(v) => activeTab.set(v)}
        class="gap-4"
      >
        {/* Workspace Header: Tabs + Menu + Dialog Trigger */}
        <View
          class="flex-row items-center justify-between gap-3 pb-3"
          style={{ borderBottomWidth: 1, borderColor: tk(skin).hairline }}
        >
          <Tabs.List
            style={{
              flexDirection: "row",
              gap: skin() === "editorial" ? 18 : 4,
              borderRadius: tk(skin).btnRadius,
              backgroundColor:
                skin() === "editorial" ? "transparent" : tk(skin).surfaceBg,
              padding: skin() === "editorial" ? 0 : 3,
            }}
          >
            <Tabs.Tab
              value="pipeline"
              label="Pipeline"
              style={{
                borderRadius: tk(skin).btnRadius,
                backgroundColor:
                  skin() === "macos" && activeTab() === "pipeline"
                    ? tk(skin).mainBg
                    : "transparent",
                borderBottomWidth: skin() === "editorial" ? 2 : 0,
                borderColor:
                  skin() === "editorial" && activeTab() === "pipeline"
                    ? tk(skin).text
                    : "transparent",
                paddingLeft: skin() === "editorial" ? 2 : 12,
                paddingRight: skin() === "editorial" ? 2 : 12,
                paddingTop: 6,
                paddingBottom: 6,
              }}
            >
              {(state) => (
                <Text
                  style={{
                    fontSize: 13,
                    fontWeight: state().selected ? "600" : "500",
                    color: state().selected ? tk(skin).text : tk(skin).muted,
                  }}
                >
                  Pipeline
                </Text>
              )}
            </Tabs.Tab>
            <Tabs.Tab
              value="security"
              label="Security"
              style={{
                borderRadius: tk(skin).btnRadius,
                backgroundColor:
                  skin() === "macos" && activeTab() === "security"
                    ? tk(skin).mainBg
                    : "transparent",
                borderBottomWidth: skin() === "editorial" ? 2 : 0,
                borderColor:
                  skin() === "editorial" && activeTab() === "security"
                    ? tk(skin).text
                    : "transparent",
                paddingLeft: skin() === "editorial" ? 2 : 12,
                paddingRight: skin() === "editorial" ? 2 : 12,
                paddingTop: 6,
                paddingBottom: 6,
              }}
            >
              {(state) => (
                <Text
                  style={{
                    fontSize: 13,
                    fontWeight: state().selected ? "600" : "500",
                    color: state().selected ? tk(skin).text : tk(skin).muted,
                  }}
                >
                  Security
                </Text>
              )}
            </Tabs.Tab>
          </Tabs.List>

          {/* Menu + Dialog Trigger */}
          <View class="flex-row items-center gap-2">
            <Menu.Root
              accessibilityLabel="Release Menu"
              controller={menuCtrl}
              stack={layerStack}
              align="end"
              onSelect={handleMenuSelect}
            >
              <Menu.Trigger
                style={{
                  borderRadius: tk(skin).btnRadius,
                  borderWidth: activeField() === "Menu" ? 2 : 1,
                  borderColor:
                    activeField() === "Menu"
                      ? tk(skin).accent
                      : tk(skin).hairline,
                  backgroundColor: tk(skin).mainBg,
                  paddingLeft: activeField() === "Menu" ? 10 : 11,
                  paddingRight: activeField() === "Menu" ? 10 : 11,
                  paddingTop: activeField() === "Menu" ? 5 : 6,
                  paddingBottom: activeField() === "Menu" ? 5 : 6,
                }}
              >
                <Text style={{ fontSize: 12.5, fontWeight: "500", color: tk(skin).text }}>
                  Actions ▾
                </Text>
              </Menu.Trigger>
              <Menu.Content
                style={{
                  width: 220,
                  borderRadius: tk(skin).radius,
                  borderWidth: 1,
                  borderColor: tk(skin).strongBorder,
                  backgroundColor: tk(skin).mainBg,
                  padding: 4,
                  gap: 2,
                  ...(tk(skin).modalShadow
                    ? { boxShadow: tk(skin).modalShadow }
                    : {}),
                }}
              >
                <Menu.Item
                  value="verify-checksums"
                  label="Verify SHA-256 Checksums"
                >
                  {(st) => (
                    <MenuOptionLabel
                      skin={skin}
                      focused={() => st().focused}
                      text="Verify SHA-256 Checksums"
                    />
                  )}
                </Menu.Item>
                <Menu.Item
                  value="open-webhook"
                  label="Configure Webhook"
                >
                  {(st) => (
                    <MenuOptionLabel
                      skin={skin}
                      focused={() => st().focused}
                      text="Configure Webhook"
                    />
                  )}
                </Menu.Item>
                <Menu.Item
                  value="reset-order"
                  label="Reset Queue Order"
                >
                  {(st) => (
                    <MenuOptionLabel
                      skin={skin}
                      focused={() => st().focused}
                      text="Reset Queue Order"
                    />
                  )}
                </Menu.Item>
              </Menu.Content>
            </Menu.Root>

            <Button
              accessibilityLabel="Webhook"
              onPress={() => dialogOpen.set(true)}
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 6,
                borderRadius: tk(skin).btnRadius,
                borderWidth: activeField() === "Webhook" ? 2 : 1,
                borderColor:
                  activeField() === "Webhook"
                    ? tk(skin).accent
                    : tk(skin).hairline,
                backgroundColor: tk(skin).mainBg,
                paddingLeft: activeField() === "Webhook" ? 10 : 11,
                paddingRight: activeField() === "Webhook" ? 10 : 11,
                paddingTop: activeField() === "Webhook" ? 5 : 6,
                paddingBottom: activeField() === "Webhook" ? 5 : 6,
              }}
            >
              <Text style={{ fontSize: 12.5, fontWeight: "500", color: tk(skin).text }}>
                Webhook
              </Text>
              {skin() === "macos" ? (
                <Text
                  style={{
                    fontFamily: "Menlo",
                    fontSize: 10.5,
                    color: tk(skin).muted,
                  }}
                >
                  ⌘K
                </Text>
              ) : null}
            </Button>
          </View>
        </View>

        {/* Tab 1: Pipeline */}
        <Tabs.Panel value="pipeline" class="gap-4">
          <AgentScope section="Pipeline">
            <View class="gap-4">
              {/* Row: Region + Release Channel */}
              <View class={isDesktop ? "flex-row gap-4" : "gap-4"}>
                <View class="flex-1 min-w-0">
                  <FocusSection
                    skin={skin}
                    title="Target Region"
                    active={() => activeField() === "Region"}
                    done={() => doneFields().includes("Region")}
                  >
                    <Combobox.Root
                      accessibilityLabel="Region"
                      stack={layerStack}
                      value={region()}
                      onValueChange={(v) => region.set(v)}
                      class="gap-1.5"
                    >
                      <Combobox.Trigger
                        class="flex-row items-center justify-between"
                        style={{
                          borderRadius: tk(skin).btnRadius,
                          borderWidth: 1,
                          borderColor: tk(skin).hairline,
                          backgroundColor: tk(skin).inputBg,
                          paddingLeft: 11,
                          paddingRight: 11,
                          paddingTop: 8,
                          paddingBottom: 8,
                        }}
                      >
                        <Text
                          style={{
                            fontSize: 13.5,
                            fontWeight: "500",
                            color: tk(skin).text,
                          }}
                        >
                          {regionLabel()}
                        </Text>
                        <Text style={{ fontSize: 11, color: tk(skin).muted }}>
                          ▾
                        </Text>
                      </Combobox.Trigger>
                      <Combobox.Content
                        style={{
                          width: 340,
                          borderRadius: tk(skin).radius,
                          borderWidth: 1,
                          borderColor: tk(skin).strongBorder,
                          backgroundColor: tk(skin).mainBg,
                          padding: 6,
                          gap: 4,
                          ...(tk(skin).modalShadow
                            ? { boxShadow: tk(skin).modalShadow }
                            : {}),
                        }}
                      >
                        <Combobox.Input
                          placeholder="Filter regions..."
                          class="text-sm text-foreground"
                          style={{
                            borderRadius: tk(skin).btnRadius,
                            borderWidth: 1,
                            borderColor: tk(skin).hairline,
                            backgroundColor: tk(skin).inputBg,
                            paddingLeft: 10,
                            paddingRight: 10,
                            paddingTop: 6,
                            paddingBottom: 6,
                          }}
                        />
                        <Each of={REGIONS} key={(item) => item.value}>
                          {(item) => (
                            <Combobox.Item
                              value={item().value}
                              label={item().label}
                            >
                              {(st) => (
                                <View
                                  class="flex-row items-center justify-between"
                                  style={{
                                    borderRadius: tk(skin).btnRadius,
                                    paddingLeft: 10,
                                    paddingRight: 10,
                                    paddingTop: 7,
                                    paddingBottom: 7,
                                    backgroundColor: st().highlighted
                                      ? tk(skin).ed
                                        ? tk(skin).text
                                        : tk(skin).accent
                                      : st().selected
                                        ? tk(skin).surfaceBg
                                        : "transparent",
                                  }}
                                >
                                  <Text
                                    style={{
                                      fontSize: 13,
                                      fontWeight:
                                        st().highlighted || st().selected
                                          ? "600"
                                          : "400",
                                      color: st().highlighted
                                        ? tk(skin).ed
                                          ? tk(skin).mainBg
                                          : SHOWCASE_TOKENS.white
                                        : tk(skin).text,
                                    }}
                                  >
                                    {item().label}
                                  </Text>
                                  {st().selected ? (
                                    <Text
                                      style={{
                                        fontSize: 12,
                                        fontWeight: "600",
                                        color: st().highlighted
                                          ? tk(skin).ed
                                            ? tk(skin).mainBg
                                            : SHOWCASE_TOKENS.white
                                          : tk(skin).accentText,
                                      }}
                                    >
                                      ✓
                                    </Text>
                                  ) : null}
                                </View>
                              )}
                            </Combobox.Item>
                          )}
                        </Each>
                      </Combobox.Content>
                    </Combobox.Root>
                  </FocusSection>
                </View>

                <View class="flex-1 min-w-0">
                  <FocusSection
                    skin={skin}
                    title="Release Channel"
                    active={() => activeField() === "Channel"}
                    done={() => doneFields().includes("Channel")}
                  >
                    <ChannelTags.Root
                      horizontal
                      value={channel()}
                      onValueChange={(t) => channel.set(t)}
                      contentClass="flex-row gap-2"
                    >
                      <Each of={CHANNELS} key={(c) => c}>
                        {(ch) => (
                          <ChannelTags.Item value={ch()}>
                            <ChannelTags.Badge>
                              {(st) => (
                                <View
                                  style={{
                                    borderRadius: tk(skin).btnRadius,
                                    borderWidth: 1,
                                    borderColor: st().active
                                      ? tk(skin).text
                                      : tk(skin).hairline,
                                    backgroundColor: st().active
                                      ? tk(skin).text
                                      : tk(skin).inputBg,
                                    paddingLeft: 14,
                                    paddingRight: 14,
                                    paddingTop: 7,
                                    paddingBottom: 7,
                                  }}
                                >
                                  <Text
                                    style={{
                                      fontSize: 13,
                                      fontWeight: st().active ? "600" : "500",
                                      color: st().active
                                        ? tk(skin).mainBg
                                        : tk(skin).text,
                                    }}
                                  >
                                    {st().inheritedValue}
                                  </Text>
                                </View>
                              )}
                            </ChannelTags.Badge>
                          </ChannelTags.Item>
                        )}
                      </Each>
                    </ChannelTags.Root>
                  </FocusSection>
                </View>
              </View>

              {/* Pipeline Queue: SearchField + SortableList */}
              <FocusSection
                skin={skin}
                title="Pipeline Queue"
                active={() =>
                  activeField() === "Search" || activeField() === "Queue"
                }
                done={() =>
                  doneFields().includes("Search") &&
                  doneFields().includes("Queue")
                }
              >
                <View class="gap-3">
                  <View class="flex-row items-center gap-2">
                    <View class="flex-1 min-w-0">
                      <SearchField.Root
                        accessibilityLabel="Filter Steps"
                        value={filterQuery()}
                        onValueChange={(v) => filterQuery.set(v)}
                        class="flex-row items-center gap-2"
                      >
                        <SearchField.Input
                          placeholder="Filter pipeline steps..."
                          class="flex-1 min-w-0 text-sm text-foreground"
                          style={{
                            borderRadius: tk(skin).btnRadius,
                            borderWidth: 1,
                            borderColor: tk(skin).hairline,
                            backgroundColor: tk(skin).inputBg,
                            paddingLeft: 11,
                            paddingRight: 11,
                            paddingTop: 7,
                            paddingBottom: 7,
                          }}
                        />
                        <SearchField.Clear
                          class="shrink-0"
                          style={{
                            borderRadius: tk(skin).btnRadius,
                            borderWidth: 1,
                            borderColor: tk(skin).hairline,
                            backgroundColor: tk(skin).surfaceBg,
                            paddingLeft: 10,
                            paddingRight: 10,
                            paddingTop: 7,
                            paddingBottom: 7,
                          }}
                        >
                          <Text
                            style={{
                              fontSize: 12,
                              fontWeight: "600",
                              color: tk(skin).text,
                            }}
                          >
                            Clear
                          </Text>
                        </SearchField.Clear>
                      </SearchField.Root>
                    </View>
                    <Button
                      accessibilityLabel="Promote Last"
                      onPress={() => {
                        const cur = queueOrder();
                        if (cur.length > 1) {
                          queueOrder.set([
                            cur[cur.length - 1],
                            ...cur.slice(0, cur.length - 1),
                          ]);
                        }
                      }}
                      style={{
                        borderRadius: tk(skin).btnRadius,
                        borderWidth: 1,
                        borderColor: tk(skin).hairline,
                        backgroundColor: tk(skin).mainBg,
                        paddingLeft: 11,
                        paddingRight: 11,
                        paddingTop: 7,
                        paddingBottom: 7,
                      }}
                    >
                      <Text
                        style={{
                          fontSize: 12,
                          fontWeight: "500",
                          color: tk(skin).text,
                        }}
                      >
                        Promote Last
                      </Text>
                    </Button>
                  </View>

                  <SortableList.Root
                    accessibilityLabel="Pipeline Queue"
                    order={queueOrder()}
                    onOrderChange={(next) => queueOrder.set(next)}
                    style={{
                      minHeight: 132,
                      borderTopWidth: 1,
                      borderColor: tk(skin).hairline,
                    }}
                  >
                    <Each of={filteredQueue()} key={(step) => step}>
                      {(step, idx) => (
                        <SortableList.Item
                          value={step()}
                          label={step()}
                          style={{
                            borderBottomWidth: 1,
                            borderColor: tk(skin).hairline,
                          }}
                        >
                          {(st) => (
                            <View
                              class="flex-row items-center justify-between gap-3 px-1.5 py-2.5"
                              style={{
                                backgroundColor: st().grabbed
                                  ? tk(skin).accentWash
                                  : "transparent",
                              }}
                            >
                              <View class="flex-1 min-w-0 flex-row items-center gap-2.5">
                                <Text
                                  style={{
                                    fontFamily: "Menlo",
                                    fontSize: 11,
                                    color: st().grabbed
                                      ? tk(skin).accentText
                                      : tk(skin).muted,
                                  }}
                                >
                                  ⋮⋮
                                </Text>
                                <Text
                                  style={{
                                    fontFamily: "Menlo",
                                    fontSize: 11.5,
                                    fontWeight: st().grabbed ? "700" : "400",
                                    color: st().grabbed
                                      ? tk(skin).accentText
                                      : tk(skin).muted,
                                  }}
                                >
                                  {`0${(st().index >= 0 ? st().index : idx()) + 1}`}
                                </Text>
                                <Text
                                  class="flex-1 min-w-0"
                                  style={{
                                    fontSize: 13.5,
                                    fontWeight: st().grabbed ? "600" : "500",
                                    color: tk(skin).text,
                                  }}
                                >
                                  {step()}
                                </Text>
                              </View>
                              <Text
                                class="shrink-0"
                                style={{
                                  fontFamily: "Menlo",
                                  fontSize: 11,
                                  color: tk(skin).muted,
                                }}
                              >
                                {QUEUE_NOTES[step()] ?? "step"}
                              </Text>
                            </View>
                          )}
                        </SortableList.Item>
                      )}
                    </Each>
                  </SortableList.Root>
                </View>
              </FocusSection>
            </View>
          </AgentScope>
        </Tabs.Panel>

        {/* Tab 2: Security (lazy mounted; cold-start offPage) */}
        <Tabs.Panel value="security" class="gap-4">
          <AgentScope section="Security">
            <View class="gap-3.5">
              <FocusSection
                skin={skin}
                title="Auto-Deploy on Push"
                active={() => activeField() === "Auto-Deploy"}
                done={() => doneFields().includes("Auto-Deploy")}
              >
                <AutoDeployRow
                  skin={skin}
                  checked={autoDeploy}
                  onSetChecked={(next) => autoDeploy.set(next)}
                />
              </FocusSection>

              <FocusSection
                skin={skin}
                title="Signing API Key"
                active={() => activeField() === "Signing Key"}
                done={() => doneFields().includes("Signing Key")}
              >
                <SigningKeyRow
                  skin={skin}
                  secretValue={signingKey}
                  onUpdateSecret={(next) => signingKey.set(next)}
                  onRotate={() => {
                    const next = keyVer() + 1;
                    keyVer.set(next);
                    signingKey.set(`nsh_live_rotated_${next}`);
                  }}
                />
              </FocusSection>

              <FocusSection
                skin={skin}
                title="Purge Edge Cache"
                active={() => activeField() === "Purge Cache"}
                done={() => doneFields().includes("Purge Cache")}
                danger
              >
                <PurgeCacheRow
                  skin={skin}
                  purgeCount={purgeCount}
                  onPurge={() => purgeCount.set(purgeCount() + 1)}
                />
              </FocusSection>
            </View>
          </AgentScope>
        </Tabs.Panel>
      </Tabs.Root>

      {/* Quiet Workspace Status Footer */}
      <View
        class="flex-row flex-wrap items-center justify-between gap-2 pt-3"
        style={{ borderTopWidth: 1, borderColor: tk(skin).hairline }}
      >
        <Text style={{ fontFamily: "Menlo", fontSize: 11, color: tk(skin).muted }}>
          {`Checksums: ${checksumStatus()} · Webhook: ${webhookUrl().replace("https://", "")}`}
        </Text>
        <Text style={{ fontFamily: "Menlo", fontSize: 11, color: tk(skin).muted }}>
          {`Auto-Deploy: ${autoDeploy() ? "ON" : "OFF"} · Cache: ${
            purgeCount() === 0 ? "Warm" : `Purged ${purgeCount()}x`
          }`}
        </Text>
      </View>

      {/* Hidden Scope: strictly excluded from snapshot() / query() / act() */}
      <View class="hidden">
        <AgentScope section="Internal" hidden>
          <SearchField.Root
            accessibilityLabel="Internal Debug"
            value={internalDebug()}
            onValueChange={(v) => internalDebug.set(v)}
            class="hidden"
          >
            <SearchField.Input placeholder="Internal" />
          </SearchField.Root>
        </AgentScope>
      </View>
    </Scroll>
  );

  const renderDialogNodes = () => (
    <Dialog.Content
      style={{
        top: 0,
        left: 0,
        right: 0,
        bottom: 0,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <Dialog.Backdrop
        style={{
          position: "absolute",
          top: 0,
          left: 0,
          right: 0,
          bottom: 0,
          backgroundColor: SHOWCASE_TOKENS.scrim,
        }}
      />
      <View
        style={{
          width: isDesktop ? 460 : 340,
          borderRadius: tk(skin).modalRadius,
          borderWidth: 1,
          borderColor: tk(skin).strongBorder,
          backgroundColor: tk(skin).mainBg,
          padding: 20,
          gap: 14,
          ...(tk(skin).modalShadow
            ? { boxShadow: tk(skin).modalShadow }
            : {}),
        }}
      >
        <View class="flex-row items-center justify-between gap-2">
          <Text style={{ fontSize: 15, fontWeight: "700", color: tk(skin).text }}>
            Release Webhook
          </Text>
          <Text style={{ fontFamily: "Menlo", fontSize: 11, color: tk(skin).muted }}>
            Esc to close
          </Text>
        </View>
        <Text style={{ fontSize: 12.5, color: tk(skin).muted }}>
          Off-page control: when Agent sets Webhook URL while closed, Dialog
          opens via LayerStack automatically.
        </Text>
        <AgentScope
          section="Webhook"
          revealBy="Webhook Dialog"
          revealValue={true}
        >
          <SearchField.Root
            accessibilityLabel="Webhook URL"
            value={webhookUrl()}
            onValueChange={(v) => webhookUrl.set(v)}
            class="gap-1.5"
          >
            <Text style={{ fontSize: 12, fontWeight: "600", color: tk(skin).text }}>
              Webhook URL
            </Text>
            <SearchField.Input
              placeholder="https://hooks.example.com/..."
              class="text-sm text-foreground"
              style={{
                fontFamily: "Menlo",
                borderRadius: tk(skin).btnRadius,
                borderWidth: 1,
                borderColor: tk(skin).accent,
                backgroundColor: tk(skin).inputBg,
                paddingLeft: 11,
                paddingRight: 11,
                paddingTop: 8,
                paddingBottom: 8,
              }}
            />
          </SearchField.Root>
        </AgentScope>
        <View class="flex-row justify-end pt-1">
          <Dialog.Close
            style={{
              borderRadius: tk(skin).btnRadius,
              backgroundColor: tk(skin).text,
              paddingLeft: 14,
              paddingRight: 14,
              paddingTop: 6,
              paddingBottom: 6,
            }}
          >
            <Text
              style={{
                fontSize: 12,
                fontWeight: "600",
                color: tk(skin).mainBg,
              }}
            >
              Done
            </Text>
          </Dialog.Close>
        </View>
      </View>
    </Dialog.Content>
  );

  const handleRootShortcut = (e: {
    key: string;
    modifiers: { platform: boolean; control: boolean };
  }) => {
    if (
      (e.modifiers.platform || e.modifiers.control) &&
      e.key.toLowerCase() === "k"
    ) {
      dialogOpen.set(!dialogOpen());
    }
  };

  if (!isDesktop) {
    return (
      <Dialog.Root
        accessibilityLabel="Webhook Dialog"
        controller={dialogCtrl}
        stack={layerStack}
        open={dialogOpen()}
        onOpenChange={(next) => dialogOpen.set(next)}
        captureKeys={["mod+k"]}
        onKeyDown={handleRootShortcut}
        class="relative flex-1"
        style={{ backgroundColor: tk(skin).mainBg }}
      >
        {topBar}
        <Scroll class="flex-1">
          {sessionPane}
          {workspacePane}
        </Scroll>
        {renderDialogNodes()}
      </Dialog.Root>
    );
  }

  return (
    <Dialog.Root
      accessibilityLabel="Webhook Dialog"
      controller={dialogCtrl}
      stack={layerStack}
      open={dialogOpen()}
      onOpenChange={(next) => dialogOpen.set(next)}
      captureKeys={["mod+k"]}
      onKeyDown={handleRootShortcut}
      class="relative flex-1"
      style={{ backgroundColor: tk(skin).mainBg }}
    >
      {topBar}
      <View class="flex-1 min-h-0 flex-row overflow-hidden">
        {sessionPane}
        {workspacePane}
      </View>
      {renderDialogNodes()}
    </Dialog.Root>
  );
}

mount(() =>
  isDesktop ? (
    <Window
      id="main"
      title="Shipyard — nsh-ui-sdk Showcase"
      defaultSize={{ width: 1280, height: 820 }}
      minSize={{ width: 980, height: 680 }}
      defaultPosition="center"
    >
      {App}
    </Window>
  ) : (
    <App />
  )
);
