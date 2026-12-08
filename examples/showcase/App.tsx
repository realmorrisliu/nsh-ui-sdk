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
import {
  combobox,
  createTabsController,
  searchField,
  tabs,
} from "nsh-ui-sdk/primitives";

/** Custom clear slot component passed to `createParts`. */
function ClearTagButton(props: ViewProps): JSX.Element {
  return (
    <View
      {...props}
      class={
        props.class ??
        "shrink-0 rounded-lg border border-border bg-muted px-2.5 py-1.5"
      }
    >
      {props.children}
    </View>
  );
}

/** Custom headless Release Channel primitive (`PropSpec.from` + `"scroll"` target). */
const channelSegmented = definePrimitive({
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
  clear: ClearTagButton,
});
const Tabs = createParts(tabs);
const Combobox = createParts(combobox, { input: "input", content: "overlay" });
const ChannelTags = createParts(channelSegmented, { root: "scroll" });

const REGIONS = [
  { value: "europe", label: "Europe (eu-west)" },
  { value: "us-east", label: "North America (us-east)" },
  { value: "ap-east", label: "Asia Pacific (ap-east)" },
];

const CHANNELS = ["Stable", "Beta", "Canary"];

type FieldKey = "Region" | "Channel" | "Tag" | "Auto-Deploy" | "Signing Key" | "Purge Cache";

interface TraceEntry {
  id: string;
  target?: FieldKey;
  code: string;
  detail: string;
  status: "active" | "done" | "blocked";
}

interface PendingApproval {
  detail: string;
  token: string;
}

const isDesktop =
  platform.os === "macos" ||
  platform.os === "windows" ||
  platform.os === "linux";

function pal() {
  const dark = colorScheme() === "dark";
  return {
    dark,
    sidebarBg: dark ? "#111114" : "#FFFFFF",
    stageBg: dark ? "#09090B" : "#F4F4F6",
    cardBg: dark ? "#141418" : "#FFFFFF",
    surfaceBg: dark ? "#1C1C21" : "#F4F4F5",
    inputBg: dark ? "#0E0E12" : "#FFFFFF",
    border: dark ? "#27272A" : "#E4E4E7",
    borderStrong: dark ? "#3F3F46" : "#D4D4D8",
    text: dark ? "#FAFAFA" : "#09090B",
    muted: dark ? "#A1A1AA" : "#71717A",
    blue: dark ? "#3B82F6" : "#0070F3",
    blueTint: dark ? "#172554" : "#EFF6FF",
    blueChangedBorder: dark ? "#1D4ED8" : "#93C5FD",
    blueText: dark ? "#60A5FA" : "#0070F3",
    emerald: dark ? "#34D399" : "#059669",
    emeraldTint: dark ? "#064E3B" : "#ECFDF5",
    red: dark ? "#F87171" : "#DC2626",
    redBorder: dark ? "#EF4444" : "#DC2626",
    redTint: dark ? "#450A0A" : "#FEF2F2",
    promptBg: dark ? "#1E1E24" : "#18181B",
    promptText: "#FAFAFA",
    cardShadow: dark
      ? "0 2px 6px #00000066, 0 22px 48px #00000080"
      : "0 1px 3px #0000000d, 0 18px 42px #00000014",
    blueGlow: dark ? "0 0 0 3px #3B82F638" : "0 0 0 3px #0070F326",
    redGlow: dark ? "0 0 0 3px #EF444438" : "0 0 0 3px #DC262626",
  };
}

function SpotlightField(props: {
  label: string;
  active: () => boolean;
  changed: () => boolean;
  danger?: boolean;
  children: JSX.Element;
}): JSX.Element {
  return (
    <View
      style={{
        borderRadius: 12,
        borderWidth: 2,
        borderColor:
          props.active() && props.danger
            ? pal().redBorder
            : props.active()
              ? pal().blue
              : props.changed()
                ? pal().blueChangedBorder
                : "transparent",
        backgroundColor:
          props.active() && props.danger
            ? pal().redTint
            : props.active()
              ? pal().blueTint
              : "transparent",
        padding: 10,
        gap: 8,
        ...(props.active()
          ? { boxShadow: props.danger ? pal().redGlow : pal().blueGlow }
          : {}),
      }}
    >
      <View class="flex-row items-center justify-between gap-2">
        <Text
          style={{
            fontFamily: "Menlo",
            fontSize: 10,
            letterSpacing: 0.6,
            fontWeight: "600",
            color:
              props.active() && props.danger
                ? pal().red
                : props.active()
                  ? pal().blueText
                  : pal().muted,
          }}
        >
          {props.label.toUpperCase()}
        </Text>
        {props.active() && props.danger ? (
          <View
            style={{
              borderRadius: 999,
              backgroundColor: pal().redBorder,
              paddingLeft: 8,
              paddingRight: 8,
              paddingTop: 2,
              paddingBottom: 2,
            }}
          >
            <Text style={{ fontSize: 10, fontWeight: "700", color: "#FFFFFF" }}>
              WAITING FOR APPROVAL
            </Text>
          </View>
        ) : props.active() ? (
          <View
            style={{
              borderRadius: 999,
              backgroundColor: pal().blue,
              paddingLeft: 8,
              paddingRight: 8,
              paddingTop: 2,
              paddingBottom: 2,
            }}
          >
            <Text style={{ fontSize: 10, fontWeight: "700", color: "#FFFFFF" }}>
              AI EDITING
            </Text>
          </View>
        ) : props.changed() ? (
          <Text
            style={{
              fontFamily: "Menlo",
              fontSize: 10,
              fontWeight: "600",
              color: pal().emerald,
            }}
          >
            updated
          </Text>
        ) : null}
      </View>
      {props.children}
    </View>
  );
}

function AutoDeployRow(props: {
  checked: () => boolean;
  onSetChecked: (next: boolean) => void;
}): JSX.Element {
  useAgentBinding({
    id: "settings-auto-deploy",
    component: "switch",
    label: () => "Auto-Deploy",
    state: () => ({ checked: props.checked() }),
    actions: {
      setChecked: (next: boolean) => {
        props.onSetChecked(next);
        return true;
      },
      toggle: () => {
        props.onSetChecked(!props.checked());
        return true;
      },
    },
  });

  return (
    <View class="flex-row items-center justify-between gap-3">
      <View class="flex-1 min-w-0 gap-0.5">
        <Text style={{ fontSize: 14, fontWeight: "600", color: pal().text }}>
          Auto-Deploy on Push
        </Text>
        <Text style={{ fontSize: 12, color: pal().muted }}>
          Ship signed builds automatically when CI turns green
        </Text>
      </View>
      <View class="shrink-0 flex-row items-center gap-2.5">
        <View
          style={{
            borderRadius: 999,
            borderWidth: 1,
            borderColor: props.checked() ? pal().emerald : pal().border,
            backgroundColor: props.checked() ? pal().emeraldTint : pal().surfaceBg,
            paddingLeft: 8,
            paddingRight: 8,
            paddingTop: 2,
            paddingBottom: 2,
          }}
        >
          <Text
            style={{
              fontFamily: "Menlo",
              fontSize: 10,
              fontWeight: "700",
              color: props.checked() ? pal().emerald : pal().muted,
            }}
          >
            {props.checked() ? "ON" : "OFF"}
          </Text>
        </View>
        <Switch
          accessibilityLabel="Auto-Deploy"
          checked={props.checked()}
          onChange={({ checked }) => props.onSetChecked(checked)}
          class="flex-row items-center gap-2"
          trackClass="w-11 rounded-full bg-muted p-0.5 checked:bg-primary"
          thumbClass="size-5 rounded-full bg-card checked:translate-x-5"
        >
          <Text style={{ fontSize: 12, fontWeight: "600", color: pal().text }}>
            {props.checked() ? "Auto-Deploy Enabled" : "Off"}
          </Text>
        </Switch>
      </View>
    </View>
  );
}

function SigningKeyRow(props: {
  secretValue: () => string;
  onUpdateSecret: (next: string) => void;
  onRotate: () => void;
}): JSX.Element {
  useAgentBinding({
    id: "settings-signing-key",
    component: "secret-input",
    label: () => "Signing API Key",
    secret: true,
    state: () => ({ value: props.secretValue() }),
    actions: {
      setValue: (next: string) => {
        props.onUpdateSecret(next);
        return true;
      },
      clear: () => {
        props.onUpdateSecret("");
        return true;
      },
    },
  });

  return (
    <View class="gap-2">
      <View class="flex-row items-center justify-between gap-2">
        <Text style={{ fontSize: 13, fontWeight: "600", color: pal().text }}>
          Signing API Key
        </Text>
        <View
          style={{
            borderRadius: 6,
            borderWidth: 1,
            borderColor: pal().border,
            backgroundColor: pal().surfaceBg,
            paddingLeft: 7,
            paddingRight: 7,
            paddingTop: 2,
            paddingBottom: 2,
          }}
        >
          <Text
            style={{
              fontFamily: "Menlo",
              fontSize: 10,
              fontWeight: "600",
              color: pal().muted,
            }}
          >
            {`AI sees ${REDACTED}`}
          </Text>
        </View>
      </View>
      <View
        class="flex-row items-center justify-between gap-2"
        style={{
          borderRadius: 8,
          borderWidth: 1,
          borderColor: pal().border,
          backgroundColor: pal().inputBg,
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
            color: pal().text,
          }}
        >
          {props.secretValue() ? "••••••••••••••••••••" : "(empty)"}
        </Text>
        <Button
          onPress={props.onRotate}
          style={{
            borderRadius: 6,
            borderWidth: 1,
            borderColor: pal().border,
            backgroundColor: pal().surfaceBg,
            paddingLeft: 10,
            paddingRight: 10,
            paddingTop: 4,
            paddingBottom: 4,
          }}
        >
          <Text style={{ fontSize: 11, fontWeight: "600", color: pal().text }}>
            Rotate
          </Text>
        </Button>
      </View>
    </View>
  );
}

function PurgeCacheRow(props: {
  purgeCount: () => number;
  onPurge: () => void;
}): JSX.Element {
  useAgentBinding({
    id: "settings-purge-cache",
    component: "button",
    label: () => "Purge Production Cache",
    confirm: "Purge live Production CDN & edge caches?",
    state: () => ({ purgeCount: props.purgeCount() }),
    actions: {
      press: () => {
        props.onPurge();
        return true;
      },
    },
  });

  return (
    <View class="flex-row items-center justify-between gap-3">
      <View class="flex-1 min-w-0 gap-0.5">
        <View class="flex-row items-center gap-2">
          <Text style={{ fontSize: 13, fontWeight: "600", color: pal().red }}>
            Purge Production Cache
          </Text>
          <View
            style={{
              borderRadius: 5,
              borderWidth: 1,
              borderColor: pal().redBorder,
              backgroundColor: pal().redTint,
              paddingLeft: 6,
              paddingRight: 6,
              paddingTop: 1,
              paddingBottom: 1,
            }}
          >
            <Text
              style={{
                fontFamily: "Menlo",
                fontSize: 9,
                fontWeight: "700",
                color: pal().red,
              }}
            >
              confirmToken
            </Text>
          </View>
        </View>
        <Text style={{ fontSize: 12, color: pal().muted }}>
          {props.purgeCount() === 0
            ? "Edge Cache: Warm (38 global regions)"
            : `Edge Cache: Purged ${props.purgeCount()}x`}
        </Text>
      </View>
      <Button
        onPress={props.onPurge}
        style={{
          borderRadius: 8,
          borderWidth: 1,
          borderColor: pal().redBorder,
          backgroundColor: pal().redTint,
          paddingLeft: 12,
          paddingRight: 12,
          paddingTop: 7,
          paddingBottom: 7,
        }}
      >
        <Text style={{ fontSize: 12, fontWeight: "600", color: pal().red }}>
          Purge Cache
        </Text>
      </Button>
    </View>
  );
}

function App() {
  const agent = createAgent();
  const tabsCtrl = createTabsController<string>();

  const activeTab = signal<string | null>("general");
  const region = signal<string | null>("europe");
  const channel = signal("Stable");
  const releaseTag = signal("v0.9.0");

  const autoDeploy = signal(false);
  const signingKey = signal("nsh_live_9f4a8c2e1b");
  const keyVersion = signal(1);
  const purgeCount = signal(0);

  const sent = signal(false);
  const running = signal(false);
  const activeField = signal<FieldKey | null>(null);
  const changedFields = signal<FieldKey[]>([]);
  const tabsHighlighted = signal(false);
  const trace = signal<TraceEntry[]>([]);
  const pendingApproval = signal<PendingApproval | null>(null);
  const outcomeNote = signal<{ ok: boolean; text: string } | null>(null);

  let seq = 0;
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

  const initTimer = setTimeout(() => {
    undeclareList.push(
      declareOffPage({
        id: "settings-auto-deploy",
        component: "switch",
        label: "Auto-Deploy",
        section: "Security",
        revealBy: "Project Tabs",
        revealValue: "security",
        actions: ["setChecked", "toggle"],
      }),
      declareOffPage({
        id: "settings-signing-key",
        component: "secret-input",
        label: "Signing API Key",
        section: "Security",
        secret: true,
        revealBy: "Project Tabs",
        revealValue: "security",
        actions: ["setValue", "clear"],
      }),
      declareOffPage({
        id: "settings-purge-cache",
        component: "button",
        label: "Purge Production Cache",
        section: "Security",
        confirm: "Purge live Production CDN & edge caches?",
        revealBy: "Project Tabs",
        revealValue: "security",
        actions: ["press"],
      })
    );
  }, 0);
  cleanup(() => clearTimeout(initTimer));

  const markDone = (key: FieldKey) => {
    if (!changedFields().includes(key)) {
      changedFields.set([...changedFields(), key]);
    }
  };

  const addTrace = (entry: Omit<TraceEntry, "id">) => {
    const prev = trace().map((t) =>
      t.status === "active" ? { ...t, status: "done" as const } : t
    );
    trace.set([...prev, { ...entry, id: `tr-${++seq}` }]);
  };

  const resetAll = () => {
    clearTimers();
    sent.set(false);
    running.set(false);
    activeField.set(null);
    changedFields.set([]);
    tabsHighlighted.set(false);
    trace.set([]);
    pendingApproval.set(null);
    outcomeNote.set(null);
    activeTab.set("general");
    region.set("europe");
    channel.set("Stable");
    releaseTag.set("v0.9.0");
    autoDeploy.set(false);
    purgeCount.set(0);
  };

  const runPromptSequence = (autoApproveAfterDelay: boolean) => {
    if (running()) return;
    resetAll();
    sent.set(true);
    running.set(true);

    const stepDelay = autoApproveAfterDelay ? 1050 : 600;

    const schedule = (ms: number, fn: () => void | Promise<void>) => {
      const id = setTimeout(() => {
        void fn();
      }, ms);
      timers.push(id);
    };

    schedule(180, () => {
      const snap: AgentComponent[] = agent.snapshot();
      const offCount = snap.filter((c) => c.offPage).length;
      const secretComp = snap.find((c) => c.label === "Signing API Key");
      addTrace({
        code: "nsh_snapshot()",
        detail: `${snap.length} controls (${offCount} offPage) · Signing Key: ${String(secretComp?.value ?? REDACTED)}`,
        status: "active",
      });
    });

    schedule(180 + stepDelay, async () => {
      activeField.set("Region");
      await agent.act([{ ref: "Region", action: "open" }]);
      await new Promise((r) => setTimeout(r, 80));
      const [res] = await agent.act([
        { ref: "Region", action: "setValue", args: ["ap-east"] },
        { ref: "Region", action: "close" },
      ]);
      if (res.ok) {
        markDone("Region");
        addTrace({
          target: "Region",
          code: 'nsh_act("Region", "ap-east")',
          detail: "Region updated -> Asia Pacific (ap-east)",
          status: "active",
        });
      }
    });

    schedule(180 + stepDelay * 2 + 120, async () => {
      activeField.set("Channel");
      const [res] = await agent.act([
        { ref: "Release Channel", action: "selectTag", args: ["Canary"] },
      ]);
      if (res.ok) {
        markDone("Channel");
        addTrace({
          target: "Channel",
          code: 'nsh_act("Release Channel", "Canary")',
          detail: "Channel updated -> Canary",
          status: "active",
        });
      }
    });

    schedule(180 + stepDelay * 3 + 120, async () => {
      tabsHighlighted.set(true);
      activeField.set("Auto-Deploy");
      const [res] = await agent.act([
        { ref: "Auto-Deploy", action: "setChecked", args: [true] },
      ]);
      if (res.ok) {
        markDone("Auto-Deploy");
        addTrace({
          target: "Auto-Deploy",
          code: 'nsh_act("Auto-Deploy", true)',
          detail: "Auto-revealed offPage Security tab -> checked: true",
          status: "active",
        });
      }
      setTimeout(() => tabsHighlighted.set(false), 600);
    });

    schedule(180 + stepDelay * 4 + 120, async () => {
      activeField.set("Purge Cache");
      const [res] = await agent.act(
        [{ ref: "Purge Production Cache", action: "press" }],
        { twoPhaseConfirm: true }
      );
      if (!res.ok && res.error === "confirmation-required" && res.confirmToken) {
        addTrace({
          target: "Purge Cache",
          code: 'nsh_act("Purge Production Cache")',
          detail: "Blocked fail-closed · confirmation-required",
          status: "blocked",
        });
        pendingApproval.set({
          detail: res.detail ?? "Purge live Production CDN & edge caches?",
          token: res.confirmToken,
        });
        if (!autoApproveAfterDelay) {
          running.set(false);
        }
      }
    });

    if (autoApproveAfterDelay) {
      schedule(180 + stepDelay * 4 + 2700, async () => {
        await approveConfirm();
      });
    }
  };

  const approveConfirm = async () => {
    const pending = pendingApproval();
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
    pendingApproval.set(null);
    running.set(false);
    if (res.ok) {
      markDone("Purge Cache");
      activeField.set(null);
      trace.set(
        trace().map((t) =>
          t.status === "blocked" || t.status === "active"
            ? { ...t, status: "done" }
            : t
        )
      );
      outcomeNote.set({
        ok: true,
        text: `Verified confirmToken · Production cache purged (${purgeCount()}x)`,
      });
    }
  };

  const denyConfirm = () => {
    if (!pendingApproval()) return;
    pendingApproval.set(null);
    activeField.set(null);
    running.set(false);
    outcomeNote.set({
      ok: false,
      text: "Denied by human · Production cache untouched",
    });
  };

  const regionLabel = () =>
    REGIONS.find((r) => r.value === region())?.label ?? "Select region";

  const stageStatus = () => {
    const p = pal();
    if (pendingApproval()) {
      return {
        dot: p.red,
        bg: p.redTint,
        border: p.redBorder,
        textColor: p.red,
        label: "Paused · Waiting for human approval",
      };
    }
    if (activeField()) {
      return {
        dot: p.blue,
        bg: p.blueTint,
        border: p.blueChangedBorder,
        textColor: p.blueText,
        label: `AI operating · ${activeField()}`,
      };
    }
    if (outcomeNote()?.ok) {
      return {
        dot: p.emerald,
        bg: p.emeraldTint,
        border: p.emerald,
        textColor: p.emerald,
        label: "Completed · 4 semantic actions, 0 screenshots",
      };
    }
    return {
      dot: p.muted,
      bg: p.cardBg,
      border: p.border,
      textColor: p.muted,
      label: "Native macOS App · Built with nsh-ui-sdk",
    };
  };

  const phraseStyle = (key: FieldKey, isDanger = false) => {
    const isActive = activeField() === key;
    const isDone = changedFields().includes(key);
    if (isActive && isDanger) {
      return { color: "#FCA5A5", fontWeight: "700" as const };
    }
    if (isActive) {
      return { color: "#60A5FA", fontWeight: "700" as const };
    }
    if (isDone) {
      return { color: "#6EE7B7", fontWeight: "600" as const };
    }
    return { color: "#E4E4E7", fontWeight: "400" as const };
  };

  const chatSidebar = (
    <View
      class={isDesktop ? "shrink-0 flex-col justify-between" : "w-full"}
      style={{
        ...(isDesktop ? { width: 440 } : {}),
        backgroundColor: pal().sidebarBg,
        borderRightWidth: isDesktop ? 1 : 0,
        borderBottomWidth: isDesktop ? 0 : 1,
        borderColor: pal().border,
      }}
    >
      {/* Header */}
      <View
        class="gap-1 px-5 py-4"
        style={{ borderBottomWidth: 1, borderColor: pal().border }}
      >
        <View class="flex-row items-center justify-between gap-2">
          <View class="flex-row items-center gap-2">
            <View
              style={{
                width: 8,
                height: 8,
                borderRadius: 999,
                backgroundColor: pal().blue,
              }}
            />
            <Text style={{ fontSize: 15, fontWeight: "700", color: pal().text }}>
              nsh-ui-sdk
            </Text>
            <View
              style={{
                borderRadius: 6,
                borderWidth: 1,
                borderColor: pal().border,
                backgroundColor: pal().surfaceBg,
                paddingLeft: 7,
                paddingRight: 7,
                paddingTop: 2,
                paddingBottom: 2,
              }}
            >
              <Text
                style={{
                  fontFamily: "Menlo",
                  fontSize: 10,
                  fontWeight: "600",
                  color: pal().muted,
                }}
              >
                nsh-agent/0.3
              </Text>
            </View>
          </View>
          <Button
            accessibilityLabel="Toggle Color Scheme"
            onPress={() => setColorScheme(pal().dark ? "light" : "dark")}
            style={{
              borderRadius: 8,
              borderWidth: 1,
              borderColor: pal().border,
              backgroundColor: pal().surfaceBg,
              paddingLeft: 10,
              paddingRight: 10,
              paddingTop: 5,
              paddingBottom: 5,
            }}
          >
            <Text style={{ fontSize: 11, fontWeight: "600", color: pal().text }}>
              {pal().dark ? "Light" : "Dark"}
            </Text>
          </Button>
        </View>
        <Text style={{ fontSize: 12, color: pal().muted }}>
          Natural language drives live native UI. Zero screenshots.
        </Text>
      </View>

      {/* Transcript */}
      <Scroll class="flex-1 min-h-0" contentClass="gap-3.5 p-5">
        {!sent() ? (
          <View class="flex-1 justify-center gap-3 pt-4">
            <Text
              style={{
                fontSize: 14,
                lineHeight: 22,
                color: pal().text,
              }}
            >
              Use the prompt below to watch an AI agent inspect this native
              macOS card, update controls directly, auto-open Security, and
              pause for your approval.
            </Text>
            <View class="flex-row flex-wrap gap-1.5">
              <Each
                of={[
                  "0 screenshots",
                  "offPage auto-reveal",
                  "[redacted] secrets",
                  "confirmToken gate",
                ]}
                key={(chip) => chip}
              >
                {(chip) => (
                  <View
                    style={{
                      borderRadius: 999,
                      borderWidth: 1,
                      borderColor: pal().border,
                      backgroundColor: pal().surfaceBg,
                      paddingLeft: 9,
                      paddingRight: 9,
                      paddingTop: 3,
                      paddingBottom: 3,
                    }}
                  >
                    <Text
                      style={{
                        fontFamily: "Menlo",
                        fontSize: 10,
                        color: pal().muted,
                      }}
                    >
                      {chip()}
                    </Text>
                  </View>
                )}
              </Each>
            </View>
          </View>
        ) : (
          <View class="gap-3.5">
            {/* User prompt bubble with live phrase highlights */}
            <View
              style={{
                marginLeft: 20,
                borderRadius: 16,
                backgroundColor: pal().promptBg,
                paddingLeft: 14,
                paddingRight: 14,
                paddingTop: 12,
                paddingBottom: 12,
              }}
            >
              <Text style={{ fontSize: 13.5, lineHeight: 20, color: pal().promptText }}>
                {"Switch region to "}
                <Text style={phraseStyle("Region")}>Asia Pacific</Text>
                {", set channel to "}
                <Text style={phraseStyle("Channel")}>Canary</Text>
                {", enable "}
                <Text style={phraseStyle("Auto-Deploy")}>Auto-Deploy in Security</Text>
                {", and "}
                <Text style={phraseStyle("Purge Cache", true)}>
                  purge the production cache
                </Text>
                {"."}
              </Text>
            </View>

            {/* Streaming tool calls */}
            <Each of={trace()} key={(t) => t.id}>
              {(item) => (
                <View
                  style={{
                    borderLeftWidth: 2,
                    borderColor:
                      item().status === "blocked"
                        ? pal().redBorder
                        : item().status === "active"
                          ? pal().blue
                          : pal().borderStrong,
                    backgroundColor:
                      item().status === "blocked"
                        ? pal().redTint
                        : item().status === "active"
                          ? pal().blueTint
                          : "transparent",
                    borderRadius: 6,
                    paddingLeft: 10,
                    paddingRight: 8,
                    paddingTop: 5,
                    paddingBottom: 5,
                    gap: 2,
                  }}
                >
                  <Text
                    style={{
                      fontFamily: "Menlo",
                      fontSize: 11.5,
                      fontWeight:
                        item().status === "active" || item().status === "blocked"
                          ? "700"
                          : "600",
                      color:
                        item().status === "blocked"
                          ? pal().red
                          : item().status === "active"
                            ? pal().blueText
                            : pal().text,
                    }}
                  >
                    {`-> ${item().code}`}
                  </Text>
                  <Text
                    style={{
                      fontFamily: "Menlo",
                      fontSize: 11,
                      color:
                        item().status === "blocked" ? pal().red : pal().muted,
                    }}
                  >
                    {item().detail}
                  </Text>
                </View>
              )}
            </Each>

            {/* Inline Human Approval Card */}
            {pendingApproval() ? (
              <View
                style={{
                  borderRadius: 12,
                  borderWidth: 1.5,
                  borderColor: pal().redBorder,
                  backgroundColor: pal().redTint,
                  padding: 12,
                  gap: 8,
                }}
              >
                <View class="flex-row items-center justify-between gap-2">
                  <Text
                    style={{
                      fontFamily: "Menlo",
                      fontSize: 11,
                      fontWeight: "700",
                      color: pal().red,
                    }}
                  >
                    APPROVAL REQUIRED
                  </Text>
                  <View
                    style={{
                      borderRadius: 5,
                      backgroundColor: pal().redBorder,
                      paddingLeft: 7,
                      paddingRight: 7,
                      paddingTop: 2,
                      paddingBottom: 2,
                    }}
                  >
                    <Text
                      style={{
                        fontFamily: "Menlo",
                        fontSize: 9.5,
                        fontWeight: "700",
                        color: "#FFFFFF",
                      }}
                    >
                      BLOCKED
                    </Text>
                  </View>
                </View>
                <Text style={{ fontSize: 13, fontWeight: "600", color: pal().text }}>
                  {pendingApproval()!.detail}
                </Text>
                <Text style={{ fontFamily: "Menlo", fontSize: 10.5, color: pal().muted }}>
                  {`confirmToken · ${pendingApproval()!.token.slice(0, 24)}...`}
                </Text>
                <View class="flex-row gap-2 pt-1">
                  <Button
                    accessibilityLabel="Deny"
                    onPress={denyConfirm}
                    style={{
                      flex: 1,
                      alignItems: "center",
                      borderRadius: 8,
                      borderWidth: 1,
                      borderColor: pal().borderStrong,
                      backgroundColor: pal().cardBg,
                      paddingTop: 7,
                      paddingBottom: 7,
                    }}
                  >
                    <Text style={{ fontSize: 12, fontWeight: "600", color: pal().text }}>
                      Deny
                    </Text>
                  </Button>
                  <Button
                    accessibilityLabel="Approve & Run"
                    onPress={approveConfirm}
                    style={{
                      flex: 1,
                      alignItems: "center",
                      borderRadius: 8,
                      backgroundColor: pal().blue,
                      paddingTop: 7,
                      paddingBottom: 7,
                    }}
                  >
                    <Text style={{ fontSize: 12, fontWeight: "600", color: "#FFFFFF" }}>
                      Approve & Run
                    </Text>
                  </Button>
                </View>
              </View>
            ) : null}

            {/* Final result pill */}
            {outcomeNote() ? (
              <View
                style={{
                  borderRadius: 10,
                  borderWidth: 1,
                  borderColor: outcomeNote()!.ok ? pal().emerald : pal().border,
                  backgroundColor: outcomeNote()!.ok
                    ? pal().emeraldTint
                    : pal().surfaceBg,
                  paddingLeft: 12,
                  paddingRight: 12,
                  paddingTop: 8,
                  paddingBottom: 8,
                }}
              >
                <Text
                  style={{
                    fontFamily: "Menlo",
                    fontSize: 11.5,
                    fontWeight: "600",
                    color: outcomeNote()!.ok ? pal().emerald : pal().muted,
                  }}
                >
                  {outcomeNote()!.text}
                </Text>
              </View>
            ) : null}
          </View>
        )}
      </Scroll>

      {/* Bottom Composer */}
      <View class="p-4" style={{ borderTopWidth: 1, borderColor: pal().border }}>
        <View
          style={{
            borderRadius: 14,
            borderWidth: 1,
            borderColor: pal().borderStrong,
            backgroundColor: pal().surfaceBg,
            padding: 12,
            gap: 10,
          }}
        >
          <Text
            style={{
              fontSize: 13,
              lineHeight: 19,
              color: sent() ? pal().muted : pal().text,
            }}
          >
            {running()
              ? "Operating live native UI controls..."
              : "Switch region to Asia Pacific, set channel to Canary, enable Auto-Deploy in Security, and purge the production cache."}
          </Text>
          <View class="flex-row items-center justify-between gap-2">
            <Button
              accessibilityLabel="Auto Demo"
              onPress={() => runPromptSequence(true)}
              style={{
                borderRadius: 8,
                borderWidth: 1,
                borderColor: pal().border,
                backgroundColor: pal().cardBg,
                paddingLeft: 11,
                paddingRight: 11,
                paddingTop: 6,
                paddingBottom: 6,
              }}
            >
              <Text style={{ fontSize: 11.5, fontWeight: "600", color: pal().text }}>
                Auto Demo
              </Text>
            </Button>
            <View class="flex-row items-center gap-2">
              {sent() ? (
                <Button
                  accessibilityLabel="Reset"
                  onPress={resetAll}
                  style={{
                    borderRadius: 8,
                    borderWidth: 1,
                    borderColor: pal().border,
                    backgroundColor: pal().cardBg,
                    paddingLeft: 12,
                    paddingRight: 12,
                    paddingTop: 6,
                    paddingBottom: 6,
                  }}
                >
                  <Text style={{ fontSize: 12, fontWeight: "600", color: pal().text }}>
                    Reset
                  </Text>
                </Button>
              ) : null}
              <Button
                accessibilityLabel="Send"
                onPress={() => runPromptSequence(false)}
                style={{
                  borderRadius: 8,
                  backgroundColor: pal().blue,
                  paddingLeft: 16,
                  paddingRight: 16,
                  paddingTop: 6,
                  paddingBottom: 6,
                }}
              >
                <Text style={{ fontSize: 12, fontWeight: "700", color: "#FFFFFF" }}>
                  {running() ? "Working..." : "Send"}
                </Text>
              </Button>
            </View>
          </View>
        </View>
      </View>
    </View>
  );

  const appCard = (
    <View
      style={{
        ...(isDesktop ? { width: 520 } : {}),
        borderRadius: 18,
        borderWidth: 1,
        borderColor: pal().border,
        backgroundColor: pal().cardBg,
        padding: 24,
        gap: 18,
        boxShadow: pal().cardShadow,
      }}
    >
      <Tabs.Root
        accessibilityLabel="Project Tabs"
        controller={tabsCtrl}
        value={activeTab()}
        onValueChange={(v) => activeTab.set(v)}
        class="gap-4"
      >
        {/* Card Header */}
        <View class="flex-row items-center justify-between gap-3">
          <View class="flex-row items-center gap-3">
            <View
              class="items-center justify-center"
              style={{
                width: 34,
                height: 34,
                borderRadius: 10,
                backgroundColor: pal().text,
              }}
            >
              <Text
                style={{
                  fontSize: 15,
                  fontWeight: "700",
                  color: pal().cardBg,
                }}
              >
                A
              </Text>
            </View>
            <View class="gap-0.5">
              <Text style={{ fontSize: 16, fontWeight: "700", color: pal().text }}>
                acme / web
              </Text>
              <Text style={{ fontSize: 12, color: pal().muted }}>
                Project settings
              </Text>
            </View>
          </View>

          <Tabs.List
            style={{
              flexDirection: "row",
              gap: 4,
              borderRadius: 10,
              borderWidth: tabsHighlighted() ? 2 : 1,
              borderColor: tabsHighlighted() ? pal().blue : pal().border,
              backgroundColor: pal().surfaceBg,
              padding: 3,
              ...(tabsHighlighted() ? { boxShadow: pal().blueGlow } : {}),
            }}
          >
            <Tabs.Tab
              value="general"
              label="General"
              class="rounded-md px-3 py-1.5"
              style={{
                backgroundColor:
                  activeTab() === "general" ? pal().cardBg : "transparent",
                borderRadius: 7,
              }}
            >
              {(state) => (
                <Text
                  style={{
                    fontSize: 12,
                    fontWeight: state().selected ? "600" : "500",
                    color: state().selected ? pal().text : pal().muted,
                  }}
                >
                  General
                </Text>
              )}
            </Tabs.Tab>
            <Tabs.Tab
              value="security"
              label="Security"
              class="rounded-md px-3 py-1.5"
              style={{
                backgroundColor:
                  activeTab() === "security" ? pal().cardBg : "transparent",
                borderRadius: 7,
              }}
            >
              {(state) => (
                <Text
                  style={{
                    fontSize: 12,
                    fontWeight: state().selected ? "600" : "500",
                    color: state().selected ? pal().text : pal().muted,
                  }}
                >
                  Security
                </Text>
              )}
            </Tabs.Tab>
          </Tabs.List>
        </View>

        {/* General Tab */}
        <Tabs.Panel value="general" class="gap-2.5">
          <AgentScope section="General">
            <View class="gap-2.5">
              <SpotlightField
                label="Region"
                active={() => activeField() === "Region"}
                changed={() => changedFields().includes("Region")}
              >
                <Combobox.Root
                  accessibilityLabel="Region"
                  value={region()}
                  onValueChange={(v) => region.set(v)}
                  class="gap-1.5"
                >
                  <Combobox.Trigger
                    class="flex-row items-center justify-between"
                    style={{
                      borderRadius: 9,
                      borderWidth: 1,
                      borderColor: pal().borderStrong,
                      backgroundColor: pal().inputBg,
                      paddingLeft: 12,
                      paddingRight: 12,
                      paddingTop: 9,
                      paddingBottom: 9,
                    }}
                  >
                    <Text style={{ fontSize: 14, fontWeight: "500", color: pal().text }}>
                      {regionLabel()}
                    </Text>
                    <Text style={{ fontSize: 12, color: pal().muted }}>▾</Text>
                  </Combobox.Trigger>
                  <Combobox.Content
                    class="w-72 gap-1 p-2"
                    style={{
                      borderRadius: 12,
                      borderWidth: 1,
                      borderColor: pal().borderStrong,
                      backgroundColor: pal().cardBg,
                    }}
                  >
                    <Combobox.Input
                      placeholder="Filter regions..."
                      class="rounded-md border border-input bg-background px-2.5 py-1.5 text-sm text-foreground"
                    />
                    <Each of={REGIONS} key={(item) => item.value}>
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
              </SpotlightField>

              <SpotlightField
                label="Release Channel"
                active={() => activeField() === "Channel"}
                changed={() => changedFields().includes("Channel")}
              >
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
                              style={{
                                borderRadius: 9,
                                borderWidth: 1,
                                borderColor: state().active ? pal().text : pal().border,
                                backgroundColor: state().active
                                  ? pal().text
                                  : pal().inputBg,
                                paddingLeft: 16,
                                paddingRight: 16,
                                paddingTop: 7,
                                paddingBottom: 7,
                              }}
                            >
                              <Text
                                style={{
                                  fontSize: 13,
                                  fontWeight: state().active ? "600" : "500",
                                  color: state().active ? pal().cardBg : pal().text,
                                }}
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
              </SpotlightField>

              <SpotlightField
                label="Release Tag"
                active={() => activeField() === "Tag"}
                changed={() => changedFields().includes("Tag")}
              >
                <SearchField.Root
                  accessibilityLabel="Release Tag"
                  value={releaseTag()}
                  onValueChange={(v) => releaseTag.set(v)}
                  class="flex-row items-center gap-2"
                >
                  <SearchField.Input
                    placeholder="v0.9.0"
                    class="flex-1 min-w-0 text-sm text-foreground"
                    style={{
                      borderRadius: 9,
                      borderWidth: 1,
                      borderColor: pal().borderStrong,
                      backgroundColor: pal().inputBg,
                      paddingLeft: 12,
                      paddingRight: 12,
                      paddingTop: 8,
                      paddingBottom: 8,
                    }}
                  />
                  <SearchField.Clear class="shrink-0">
                    <Text class="text-xs font-semibold text-foreground">Clear</Text>
                  </SearchField.Clear>
                </SearchField.Root>
              </SpotlightField>
            </View>
          </AgentScope>
        </Tabs.Panel>

        {/* Security Tab (lazy mounted; offPage on cold start) */}
        <Tabs.Panel value="security" class="gap-2.5">
          <AgentScope section="Security">
            <View class="gap-2.5">
              <SpotlightField
                label="Deployment Automation"
                active={() => activeField() === "Auto-Deploy"}
                changed={() => changedFields().includes("Auto-Deploy")}
              >
                <AutoDeployRow
                  checked={autoDeploy}
                  onSetChecked={(next) => autoDeploy.set(next)}
                />
              </SpotlightField>

              <SpotlightField
                label="Credentials"
                active={() => activeField() === "Signing Key"}
                changed={() => changedFields().includes("Signing Key")}
              >
                <SigningKeyRow
                  secretValue={signingKey}
                  onUpdateSecret={(next) => signingKey.set(next)}
                  onRotate={() => {
                    const next = keyVersion() + 1;
                    keyVersion.set(next);
                    signingKey.set(`nsh_live_rotated_${next}`);
                  }}
                />
              </SpotlightField>

              <SpotlightField
                label="Danger Zone"
                active={() => activeField() === "Purge Cache"}
                changed={() => changedFields().includes("Purge Cache")}
                danger
              >
                <PurgeCacheRow
                  purgeCount={purgeCount}
                  onPurge={() => purgeCount.set(purgeCount() + 1)}
                />
              </SpotlightField>
            </View>
          </AgentScope>
        </Tabs.Panel>
      </Tabs.Root>

      {/* Subtle Summary Footer */}
      <View
        class="flex-row items-center justify-between pt-3"
        style={{ borderTopWidth: 1, borderColor: pal().border }}
      >
        <Text style={{ fontFamily: "Menlo", fontSize: 11, color: pal().muted }}>
          {`Auto-Deploy: ${autoDeploy() ? "ON" : "OFF"} · Cache: ${
            purgeCount() === 0 ? "Warm" : `Purged ${purgeCount()}x`
          }`}
        </Text>
        <Text style={{ fontFamily: "Menlo", fontSize: 11, color: pal().muted }}>
          {activeTab() === "general" ? "Security: offPage" : "Security: active"}
        </Text>
      </View>
    </View>
  );

  if (!isDesktop) {
    return (
      <Scroll
        class="flex-1"
        style={{ backgroundColor: pal().stageBg }}
        contentClass="gap-4 pb-6"
      >
        {chatSidebar}
        <View class="px-4 gap-3">
          <View
            class="self-start flex-row items-center gap-2"
            style={{
              borderRadius: 999,
              borderWidth: 1,
              borderColor: stageStatus().border,
              backgroundColor: stageStatus().bg,
              paddingLeft: 10,
              paddingRight: 10,
              paddingTop: 4,
              paddingBottom: 4,
            }}
          >
            <View
              style={{
                width: 6,
                height: 6,
                borderRadius: 999,
                backgroundColor: stageStatus().dot,
              }}
            />
            <Text
              style={{
                fontSize: 11,
                fontWeight: "600",
                color: stageStatus().textColor,
              }}
            >
              {stageStatus().label}
            </Text>
          </View>
          {appCard}
        </View>
      </Scroll>
    );
  }

  return (
    <View class="flex-1 flex-row overflow-hidden" style={{ backgroundColor: pal().stageBg }}>
      {chatSidebar}
      <View class="flex-1 min-w-0 items-center justify-center p-8 gap-4">
        <View
          class="flex-row items-center gap-2"
          style={{
            borderRadius: 999,
            borderWidth: 1,
            borderColor: stageStatus().border,
            backgroundColor: stageStatus().bg,
            paddingLeft: 12,
            paddingRight: 12,
            paddingTop: 5,
            paddingBottom: 5,
          }}
        >
          <View
            style={{
              width: 7,
              height: 7,
              borderRadius: 999,
              backgroundColor: stageStatus().dot,
            }}
          />
          <Text
            style={{
              fontFamily: "Menlo",
              fontSize: 11,
              fontWeight: "600",
              color: stageStatus().textColor,
            }}
          >
            {stageStatus().label}
          </Text>
        </View>
        {appCard}
      </View>
    </View>
  );
}

mount(() =>
  isDesktop ? (
    <Window
      id="main"
      title="nsh-ui-sdk — AI-Driven Native UI"
      defaultSize={{ width: 1200, height: 780 }}
      minSize={{ width: 960, height: 640 }}
      defaultPosition="center"
    >
      {App}
    </Window>
  ) : (
    <App />
  )
);
