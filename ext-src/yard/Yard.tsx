// Yard — requirements & task board extension (com.skyland.neoyard.yard).
// Liquid Glass three-column Kanban + ledger + opaque quick-create modal +
// 360px right detail drawer with interactive checklist writeback and Agent
// dispatch. Data lives strictly in `.yard/tasks/Y-xxx.md`.

import { effect, Scroll, signal, Storage, Text, View, type JSX, type Signal } from "nsh";
import { Input } from "nsh/base";
import {
  branchSlugForTask,
  checklistProgress,
  dueState,
  formatStamp,
  parseChecklist,
  TASK_PRIORITIES,
  TASK_SOURCES,
  TASK_STATUSES,
  taskDue,
  toggleTaskChecklist,
  type TaskPriority,
  type TaskStatus,
  type YardTask,
} from "./frontmatter";
import {
  addTaskChecklistItem,
  addTaskNote,
  archiveRelPath,
  archiveTask,
  collectRequesters,
  createTask,
  dispatchTask,
  filterTasks,
  formatMarkdownSummary,
  loadArchivedTasks,
  loadTasks,
  replaceTask,
  restoreTask,
  setTaskStatus,
  sortByRequestedDesc,
  taskRelPath,
  toggleTaskAcceptance,
  updateTaskFields,
  type UpdateTaskPatch,
} from "./store";

const EXT_ID = "com.skyland.neoyard.yard";
const PANEL_ID = "board";
const REQUESTER_KEY = "com.skyland.neoyard.yard.requester";

interface YardProject {
  id: string;
  name: string;
  code: string;
  cwd: string;
  hostId: string;
  isRemote: boolean;
}

interface YardTheme {
  dark: boolean;
  glassOn: boolean;
  motionMode: "fluid" | "snappy" | "off";
  tokens: Record<string, string>;
}

interface YardAgentStatus {
  state: "blocked" | "working" | "done" | "idle" | "error";
  msg: string;
}

interface YardAgentCli {
  key: string;
  name: string;
  icon: string;
  tile: string;
  color: string;
  run: string[];
  installed: boolean;
}

interface YardAgentLaunch {
  tabId: string;
  terminalAddress: string | null;
}

interface YardApi {
  activeProject(): YardProject | null;
  theme(): YardTheme;
  agentStatuses(): Record<string, YardAgentStatus>;
  listDir(projectId: string, relPath: string): Promise<string[]>;
  readText(projectId: string, relPath: string): Promise<string>;
  writeText(projectId: string, relPath: string, content: string): Promise<void>;
  deleteFile(projectId: string, relPath: string): Promise<void>;
  ensureGitBranch(projectId: string, branchName: string): Promise<void>;
  captureText(): Promise<string>;
  openFile(projectId: string, relPath: string): Promise<void>;
  listInstalledAgents(projectId: string): Promise<YardAgentCli[]>;
  launchAgent(projectId: string, cliKey: string, title: string, prompt: string): Promise<YardAgentLaunch>;
  focusTerminal(address: string): Promise<void>;
  notify(msg: string): void;
  clipboardWrite(text: string): Promise<void>;
  registerCommand(id: string, title: string, run: () => void): void;
  unregisterCommand(id: string): void;
  registerPanel(extId: string, panelId: string, title: string, render: () => JSX.Element): void;
  unregisterPanel(extId: string, panelId: string): void;
  openPanel(extId: string, panelId: string): void;
}

type Ease = "ease-out" | `cubic-bezier(${string})` | `spring(${string})`;
type SpringKind = "liquid" | "snappy" | "gentle";

function tk(theme: YardTheme, name: string, fallback: string): string {
  const value = theme.tokens[name];
  return typeof value === "string" && value ? value : fallback;
}

function primaryFg(theme: YardTheme): string {
  return tk(theme, "primary-foreground", theme.dark ? "#08121f" : "#ffffff");
}

function motionMs(theme: YardTheme, baseMs = 220): number {
  if (theme.motionMode === "off") return 0;
  return theme.motionMode === "snappy" ? Math.round(baseMs * 0.72) : baseMs;
}

function easeFor(theme: YardTheme): Ease {
  return theme.motionMode === "fluid" ? "cubic-bezier(0.22, 1, 0.36, 1)" : "ease-out";
}

function springFor(theme: YardTheme, kind: SpringKind): Ease {
  if (theme.motionMode === "off") return "ease-out";
  if (theme.motionMode === "snappy" || kind === "snappy") return "spring(660, 40, 1)";
  if (kind === "gentle") return "spring(380, 32, 1)";
  return "spring(480, 34, 1)";
}

function trans(theme: YardTheme, props: string, baseMs = 200): {
  transitionProperty: string;
  transitionDuration: number;
  transitionTimingFunction: Ease;
} {
  return {
    transitionProperty: props,
    transitionDuration: motionMs(theme, baseMs),
    transitionTimingFunction: easeFor(theme),
  };
}

function springTrans(theme: YardTheme, kind: SpringKind, props: string, baseMs = 260): {
  transitionProperty: string;
  transitionDuration: number;
  transitionTimingFunction: Ease;
} {
  return {
    transitionProperty: props,
    transitionDuration: motionMs(theme, baseMs),
    transitionTimingFunction: springFor(theme, kind),
  };
}

function scrimBg(theme: YardTheme): string {
  return theme.dark ? "rgb(6 10 18 / 0.56)" : "rgb(15 23 42 / 0.24)";
}

function glassColumnShadow(theme: YardTheme): string {
  if (!theme.glassOn) return "none";
  return theme.dark
    ? "inset 0 1px 0 0 rgb(255 255 255 / 0.14), inset 0 -1px 0 0 rgb(255 255 255 / 0.05), 0 0 0 0.5px rgb(0 0 0 / 0.36), 0 4px 16px 0 rgb(0 0 0 / 0.18)"
    : "inset 0 1px 0 0 rgb(255 255 255 / 0.92), inset 0 -1px 0 0 rgb(255 255 255 / 0.55), 0 0 0 0.5px rgb(15 23 42 / 0.06), 0 4px 14px 0 rgb(15 23 42 / 0.04)";
}

function glassCardShadow(theme: YardTheme): string {
  if (!theme.glassOn) return "none";
  return theme.dark
    ? "inset 0 1px 0 0 rgb(255 255 255 / 0.12), inset 0 -1px 0 0 rgb(255 255 255 / 0.04), 0 1px 4px 0 rgb(0 0 0 / 0.22)"
    : "inset 0 1px 0 0 rgb(255 255 255 / 0.96), 0 0 0 0.5px rgb(15 23 42 / 0.06), 0 2px 8px 0 rgb(15 23 42 / 0.05)";
}

function glassCardHoverShadow(theme: YardTheme): string {
  if (!theme.glassOn) return "0 2px 8px 0 rgb(0 0 0 / 0.14)";
  return theme.dark
    ? "inset 0 1px 0 0 rgb(255 255 255 / 0.24), inset 0 -1px 0 0 rgb(255 255 255 / 0.07), 0 8px 20px 0 rgb(0 0 0 / 0.30)"
    : "inset 0 1px 0 0 rgb(255 255 255 / 1), 0 0 0 0.5px rgb(15 23 42 / 0.08), 0 6px 18px 0 rgb(15 23 42 / 0.10)";
}

function glassPillBg(theme: YardTheme, active: boolean): string {
  if (!active) return "transparent";
  if (!theme.glassOn) return tk(theme, "secondary", "#202736");
  return theme.dark ? "rgb(255 255 255 / 0.11)" : "rgb(255 255 255 / 0.86)";
}

function glassPillActiveShadow(theme: YardTheme): string {
  if (!theme.glassOn) return "none";
  return theme.dark
    ? "inset 0 1px 0 0 rgb(255 255 255 / 0.24), inset 0 -1px 0 0 rgb(255 255 255 / 0.12), 0 0 0 0.5px rgb(0 0 0 / 0.38), 0 1px 4px 0 rgb(0 0 0 / 0.24)"
    : "inset 0 1px 0 0 rgb(255 255 255 / 0.96), 0 0 0 0.5px rgb(0 0 0 / 0.08), 0 1px 3px 0 rgb(0 0 0 / 0.07)";
}

function glassHoverFill(theme: YardTheme): string {
  if (!theme.glassOn) return theme.dark ? "rgb(255 255 255 / 0.07)" : "rgb(15 23 42 / 0.06)";
  return theme.dark ? "rgb(255 255 255 / 0.095)" : "rgb(15 23 42 / 0.065)";
}

function glassPrimaryShadow(theme: YardTheme): string {
  if (!theme.glassOn) return "none";
  return theme.dark
    ? "inset 0 1px 0 0 rgb(255 255 255 / 0.38), inset 0 -1px 0 0 rgb(0 0 0 / 0.16), 0 2px 10px 0 rgb(0 0 0 / 0.28)"
    : "inset 0 1px 0 0 rgb(255 255 255 / 0.35), 0 2px 8px 0 rgb(11 102 212 / 0.24)";
}

function glassTrackBg(theme: YardTheme): string {
  if (!theme.glassOn) return tk(theme, "secondary", "#202736");
  return theme.dark ? "rgb(255 255 255 / 0.04)" : "rgb(15 23 42 / 0.055)";
}

function glassTrackShadow(theme: YardTheme): string {
  if (!theme.glassOn) return "none";
  return theme.dark
    ? "inset 0 1px 2px 0 rgb(0 0 0 / 0.30), inset 0 -1px 0 0 rgb(255 255 255 / 0.08)"
    : "inset 0 1px 2px 0 rgb(15 23 42 / 0.07), inset 0 -1px 0 0 rgb(255 255 255 / 0.72)";
}

function glassOverlayShadow(theme: YardTheme): string {
  if (!theme.glassOn) return "0 10px 30px 0 rgb(0 0 0 / 0.28)";
  return theme.dark
    ? "inset 0 1px 0 0 rgb(255 255 255 / 0.18), inset 0 -1px 0 0 rgb(255 255 255 / 0.08), 0 0 0 0.5px rgb(0 0 0 / 0.34), 0 16px 46px 0 rgb(0 0 0 / 0.50)"
    : "inset 0 1px 0 0 rgb(255 255 255 / 1), 0 0 0 0.5px rgb(0 0 0 / 0.12), 0 14px 40px 0 rgb(15 23 42 / 0.18)";
}

function glassDrawerShadow(theme: YardTheme): string {
  if (!theme.glassOn) return "-8px 0 24px 0 rgb(0 0 0 / 0.24)";
  return theme.dark
    ? "inset 1px 0 0 0 rgb(255 255 255 / 0.14), -14px 0 40px 0 rgb(0 0 0 / 0.48)"
    : "inset 1px 0 0 0 rgb(255 255 255 / 0.90), -12px 0 34px 0 rgb(15 23 42 / 0.14)";
}

function glassSurfaceRim(theme: YardTheme): string {
  if (!theme.glassOn) return "none";
  return theme.dark
    ? "inset 0 1px 0 0 rgb(255 255 255 / 0.10), inset 0 -1px 0 0 rgb(255 255 255 / 0.04)"
    : "inset 0 1px 0 0 rgb(255 255 255 / 0.92), 0 1px 3px 0 rgb(15 23 42 / 0.04)";
}

function StatusDot(props: { api: YardApi; state: string; size?: number }) {
  const sz = () => props.size ?? 7;
  const active = () => props.api.theme().motionMode !== "off";
  const color = () => statusColor(props.api.theme(), props.state);
  const idle = () => props.state === "idle";
  return (
    <View
      style={{
        width: sz(),
        height: sz(),
        position: "relative",
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
      }}
    >
      <If when={props.state === "blocked" && active()}>
        <View
          style={{
            position: "absolute",
            width: sz(),
            height: sz(),
            borderRadius: sz() / 2,
            backgroundColor: color(),
            opacity: 0.55,
            animationName: "ping",
            animationDuration: 1400,
            animationIterationCount: "infinite",
          }}
        />
      </If>
      <View
        style={{
          width: sz(),
          height: sz(),
          borderRadius: sz() / 2,
          backgroundColor: color(),
          opacity: idle() ? 0.48 : 1,
          animationName: props.state === "working" && active() ? "pulse" : "none",
          animationDuration: 1200,
          animationIterationCount: "infinite",
        }}
      />
    </View>
  );
}

function statusLabel(status: TaskStatus): string {
  return status === "todo" ? "待办" : status === "doing" ? "进行中" : "已完成";
}

function statusColor(theme: YardTheme, state: string): string {
  if (state === "blocked") return tk(theme, "status-blocked", "#f0a43b");
  if (state === "working") return tk(theme, "status-working", "#4d9bff");
  if (state === "done") return tk(theme, "status-done", "#34c772");
  if (state === "error") return tk(theme, "status-error", "#f26b6b");
  return tk(theme, "status-idle", "#6e7b8f");
}

function priorityBg(theme: YardTheme, priority: TaskPriority): string {
  if (priority === "p0") return tk(theme, "destructive", "#f26b6b");
  if (priority === "p1") return tk(theme, "status-blocked", "#f0a43b");
  return tk(theme, "secondary", "#202736");
}

function priorityFg(theme: YardTheme, priority: TaskPriority): string {
  if (priority === "p0") return "#ffffff";
  if (priority === "p1") return theme.dark ? "#1c1303" : "#ffffff";
  return tk(theme, "fg-secondary", "#a8b3c5");
}

function agentFor(api: YardApi, terminal: string): YardAgentStatus | null {
  if (!terminal) return null;
  return api.agentStatuses()[terminal] ?? null;
}

function DueBadge(props: { api: YardApi; task: () => YardTask }) {
  const due = () => taskDue(props.task());
  const state = () => dueState(due(), props.task().status);
  return (
    <If when={due().length > 0}>
      <View
        style={{
          paddingHorizontal: 6,
          paddingVertical: 1,
          borderRadius: 999,
          backgroundColor:
            state() === "overdue"
              ? tk(props.api.theme(), "destructive", "#f26b6b")
              : state() === "soon"
                ? tk(props.api.theme(), "status-blocked", "#f0a43b")
                : tk(props.api.theme(), "secondary", "#202736"),
        }}
      >
        <Text
          style={{
            fontSize: 9,
            fontFamily: "monospace",
            fontWeight: state() === "overdue" || state() === "soon" ? "700" : "500",
            color:
              state() === "overdue"
                ? "#ffffff"
                : state() === "soon"
                  ? props.api.theme().dark
                    ? "#1c1303"
                    : "#ffffff"
                  : tk(props.api.theme(), "fg-muted", "#7d899d"),
          }}
        >
          {state() === "overdue"
            ? `逾期 ${due()}`
            : state() === "soon"
              ? `临期 ${due()}`
              : due()}
        </Text>
      </View>
    </If>
  );
}

function inputLook(theme: YardTheme) {
  return {
    borderRadius: 8,
    borderWidth: 1,
    borderColor: theme.glassOn
      ? theme.dark
        ? "rgb(255 255 255 / 0.11)"
        : "rgb(15 23 42 / 0.10)"
      : tk(theme, "panel-border", "#2a3344"),
    backgroundColor: tk(theme, "input", "#212838"),
    boxShadow: theme.glassOn
      ? theme.dark
        ? "inset 0 1px 2px 0 rgb(0 0 0 / 0.24)"
        : "inset 0 1px 2px 0 rgb(15 23 42 / 0.05)"
      : "none",
    color: tk(theme, "foreground", "#e4eaf2"),
    paddingHorizontal: 10,
    paddingVertical: 6,
    fontSize: 12,
    ...trans(theme, "border-color, background-color, box-shadow", 160),
  };
}

function primaryButton(theme: YardTheme) {
  return {
    paddingHorizontal: 12,
    paddingVertical: 7,
    borderRadius: 8,
    backgroundColor: tk(theme, "primary", "#4d9bff"),
    boxShadow: glassPrimaryShadow(theme),
    ...springTrans(theme, "snappy", "transform, background-color, opacity, box-shadow", 180),
  };
}

function ghostButton(theme: YardTheme) {
  return {
    paddingHorizontal: 10,
    paddingVertical: 6,
    borderRadius: 8,
    borderWidth: 1,
    borderColor: theme.glassOn
      ? theme.dark
        ? "rgb(255 255 255 / 0.12)"
        : "rgb(15 23 42 / 0.10)"
      : tk(theme, "panel-border", "#2a3344"),
    backgroundColor: theme.glassOn
      ? theme.dark
        ? "rgb(255 255 255 / 0.04)"
        : "rgb(255 255 255 / 0.52)"
      : "transparent",
    boxShadow: glassSurfaceRim(theme),
    ...springTrans(theme, "snappy", "transform, background-color, border-color, box-shadow", 180),
  };
}

function Pill(props: {
  api: YardApi;
  label: string;
  active: boolean;
  onPress: () => void;
}) {
  return (
    <View
      role="button"
      onPress={props.onPress}
      style={{
        paddingHorizontal: 10,
        paddingVertical: 4,
        borderRadius: 999,
        borderWidth: 1,
        borderColor: props.active
          ? tk(props.api.theme(), "primary", "#4d9bff")
          : props.api.theme().glassOn
            ? props.api.theme().dark
              ? "rgb(255 255 255 / 0.11)"
              : "rgb(15 23 42 / 0.10)"
            : tk(props.api.theme(), "panel-border", "#2a3344"),
        backgroundColor: glassPillBg(props.api.theme(), props.active),
        boxShadow: props.active ? glassPillActiveShadow(props.api.theme()) : "none",
        ...springTrans(
          props.api.theme(),
          "snappy",
          "background-color, border-color, transform, box-shadow",
          180,
        ),
      }}
      hoverStyle={{
        backgroundColor: props.active
          ? glassPillBg(props.api.theme(), true)
          : glassHoverFill(props.api.theme()),
      }}
      activeStyle={{ transform: "scale(0.95)" }}
    >
      <Text
        style={{
          fontSize: 11,
          fontWeight: props.active ? "600" : "500",
          color: props.active
            ? tk(props.api.theme(), "foreground", "#e4eaf2")
            : tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
        }}
      >
        {props.label}
      </Text>
    </View>
  );
}

function SegmentedPill(props: {
  api: YardApi;
  label: string;
  active: boolean;
  onPress: () => void;
}) {
  return (
    <View
      role="button"
      onPress={props.onPress}
      style={{
        paddingHorizontal: 10,
        paddingVertical: 3,
        borderRadius: 999,
        backgroundColor: glassPillBg(props.api.theme(), props.active),
        boxShadow: props.active ? glassPillActiveShadow(props.api.theme()) : "none",
        ...springTrans(
          props.api.theme(),
          "liquid",
          "background-color, transform, box-shadow",
          220,
        ),
      }}
      hoverStyle={{
        backgroundColor: props.active
          ? glassPillBg(props.api.theme(), true)
          : glassHoverFill(props.api.theme()),
      }}
      activeStyle={{ transform: "scale(0.95)" }}
    >
      <Text
        style={{
          fontSize: 11,
          fontWeight: props.active ? "600" : "500",
          color: props.active
            ? tk(props.api.theme(), "foreground", "#e4eaf2")
            : tk(props.api.theme(), "fg-muted", "#7d899d"),
        }}
      >
        {props.label}
      </Text>
    </View>
  );
}

function TaskCard(props: {
  api: YardApi;
  task: () => YardTask;
  onOpen: (id: string) => void;
  onStatus: (task: YardTask, status: TaskStatus) => void;
}) {
  const task = () => props.task();
  return (
    <View
      style={{
        borderRadius: 10,
        borderWidth: 1,
        borderColor: props.api.theme().glassOn
          ? props.api.theme().dark
            ? "rgb(255 255 255 / 0.10)"
            : "rgb(15 23 42 / 0.08)"
          : tk(props.api.theme(), "panel-border", "#2a3344"),
        backgroundColor: tk(props.api.theme(), "panel", "#151a24"),
        boxShadow: glassCardShadow(props.api.theme()),
        padding: 10,
        gap: 8,
        ...springTrans(
          props.api.theme(),
          "snappy",
          "border-color, background-color, transform, box-shadow",
          200,
        ),
      }}
      hoverStyle={{
        borderColor: tk(props.api.theme(), "primary", "#4d9bff"),
        boxShadow: glassCardHoverShadow(props.api.theme()),
        transform: "translateY(-1px)",
      }}
    >
      <View
        role="button"
        onPress={() => props.onOpen(task().id)}
        style={{ gap: 6 }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 6,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Text
              style={{
                fontFamily: "monospace",
                fontSize: 11,
                color: tk(props.api.theme(), "fg-muted", "#7d899d"),
              }}
            >
              {task().id}
            </Text>
            <View
              style={{
                paddingHorizontal: 6,
                paddingVertical: 1,
                borderRadius: 999,
                backgroundColor: priorityBg(props.api.theme(), task().priority),
              }}
            >
              <Text
                style={{
                  fontSize: 9,
                  fontWeight: "700",
                  color: priorityFg(props.api.theme(), task().priority),
                }}
              >
                {task().priority.toUpperCase()}
              </Text>
            </View>
            <DueBadge api={props.api} task={task} />
          </View>
          <If when={agentFor(props.api, task().terminal)}>
            {(a) => (
              <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                <StatusDot api={props.api} state={a().state} size={7} />
                <Text
                  style={{
                    fontSize: 9,
                    color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                  }}
                >
                  {a().state}
                </Text>
              </View>
            )}
          </If>
        </View>
        <Text
          style={{
            numberOfLines: 2,
            fontSize: 13,
            fontWeight: "600",
            lineHeight: 18,
            color: tk(props.api.theme(), "foreground", "#e4eaf2"),
          }}
        >
          {task().title || "（未命名需求）"}
        </Text>
        <Text
          style={{
            numberOfLines: 1,
            fontSize: 11,
            color: tk(props.api.theme(), "fg-muted", "#7d899d"),
          }}
        >
          {`${task().requester || "未填写"} · ${task().requested_at || "—"} · ${task().source || "—"}`}
        </Text>
        <If when={checklistProgress(task()).total > 0}>
          <View style={{ gap: 4 }}>
            <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
              <Text
                style={{
                  fontSize: 10,
                  color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                }}
              >
                验收进度
              </Text>
              <Text
                style={{
                  fontSize: 10,
                  fontFamily: "monospace",
                  color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
                }}
              >
                {`${checklistProgress(task()).done}/${checklistProgress(task()).total}`}
              </Text>
            </View>
            <View
              style={{
                height: 3,
                borderRadius: 2,
                overflow: "hidden",
                backgroundColor: tk(props.api.theme(), "secondary", "#202736"),
              }}
            >
              <View
                style={{
                  height: 3,
                  borderRadius: 2,
                  width: `${Math.round(
                    (checklistProgress(task()).done /
                      Math.max(1, checklistProgress(task()).total)) *
                      100,
                  )}%`,
                  backgroundColor: tk(props.api.theme(), "status-done", "#34c772"),
                  ...trans(props.api.theme(), "background-color"),
                }}
              />
            </View>
          </View>
        </If>
      </View>
      <View style={{ flexDirection: "row", gap: 4, flexWrap: "wrap" }}>
        <Each of={TASK_STATUSES}>
          {(s) => (
            <View
              role="button"
              onPress={() => props.onStatus(task(), s())}
              style={{
                paddingHorizontal: 8,
                paddingVertical: 3,
                borderRadius: 999,
                borderWidth: 1,
                borderColor:
                  task().status === s()
                    ? tk(props.api.theme(), "primary", "#4d9bff")
                    : props.api.theme().glassOn
                      ? props.api.theme().dark
                        ? "rgb(255 255 255 / 0.10)"
                        : "rgb(15 23 42 / 0.08)"
                      : tk(props.api.theme(), "panel-border", "#2a3344"),
                backgroundColor: glassPillBg(props.api.theme(), task().status === s()),
                boxShadow:
                  task().status === s() ? glassPillActiveShadow(props.api.theme()) : "none",
                ...springTrans(
                  props.api.theme(),
                  "snappy",
                  "background-color, border-color, transform, box-shadow",
                  180,
                ),
              }}
              hoverStyle={{
                backgroundColor:
                  task().status === s()
                    ? glassPillBg(props.api.theme(), true)
                    : glassHoverFill(props.api.theme()),
              }}
              activeStyle={{ transform: "scale(0.95)" }}
            >
              <Text
                style={{
                  fontSize: 10,
                  color:
                    task().status === s()
                      ? tk(props.api.theme(), "foreground", "#e4eaf2")
                      : tk(props.api.theme(), "fg-muted", "#7d899d"),
                }}
              >
                {statusLabel(s())}
              </Text>
            </View>
          )}
        </Each>
      </View>
    </View>
  );
}

function BoardColumn(props: {
  api: YardApi;
  status: TaskStatus;
  title: string;
  tasks: () => YardTask[];
  onOpen: (id: string) => void;
  onStatus: (task: YardTask, status: TaskStatus) => void;
  onCreate: () => void;
}) {
  return (
    <View
      style={{
        flex: 1,
        minWidth: 240,
        borderRadius: 12,
        borderWidth: 1,
        borderColor: props.api.theme().glassOn
          ? props.api.theme().dark
            ? "rgb(255 255 255 / 0.09)"
            : "rgb(15 23 42 / 0.07)"
          : tk(props.api.theme(), "panel-border", "#2a3344"),
        backgroundColor: props.api.theme().glassOn
          ? props.api.theme().dark
            ? "rgb(255 255 255 / 0.032)"
            : "rgb(255 255 255 / 0.44)"
          : tk(props.api.theme(), "sidebar", "#131822"),
        boxShadow: glassColumnShadow(props.api.theme()),
        padding: 10,
        gap: 8,
        ...springTrans(
          props.api.theme(),
          "gentle",
          "background-color, border-color, box-shadow",
          260,
        ),
      }}
    >
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          paddingHorizontal: 2,
        }}
      >
        <Text
          style={{
            fontSize: 12,
            fontWeight: "700",
            color: tk(props.api.theme(), "foreground", "#e4eaf2"),
          }}
        >
          {`${props.title} (${props.tasks().length})`}
        </Text>
        <View
          role="button"
          accessibilityLabel={`在${props.title}新建需求`}
          onPress={props.onCreate}
          style={{
            width: 22,
            height: 22,
            borderRadius: 11,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: props.api.theme().glassOn
              ? props.api.theme().dark
                ? "rgb(255 255 255 / 0.08)"
                : "rgb(255 255 255 / 0.72)"
              : tk(props.api.theme(), "secondary", "#202736"),
            boxShadow: glassSurfaceRim(props.api.theme()),
            ...springTrans(props.api.theme(), "snappy", "transform, background-color", 180),
          }}
          hoverStyle={{
            backgroundColor: glassHoverFill(props.api.theme()),
            transform: "scale(1.06)",
          }}
          activeStyle={{ transform: "scale(0.9)" }}
        >
          <Text
            style={{
              fontSize: 14,
              lineHeight: 16,
              color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
            }}
          >
            +
          </Text>
        </View>
      </View>
      <Each of={props.tasks()} key={(t) => t.id}>
        {(t) => (
          <TaskCard
            api={props.api}
            task={t}
            onOpen={props.onOpen}
            onStatus={props.onStatus}
          />
        )}
      </Each>
      <If when={props.tasks().length === 0}>
        <Text
          style={{
            fontSize: 11,
            paddingVertical: 8,
            color: tk(props.api.theme(), "fg-dim", "#586376"),
          }}
        >
          暂无需求
        </Text>
      </If>
    </View>
  );
}

function LedgerRow(props: {
  api: YardApi;
  task: () => YardTask;
  onOpen: (id: string) => void;
}) {
  const task = () => props.task();
  const agent = () => agentFor(props.api, task().terminal);
  return (
    <View
      role="button"
      onPress={() => props.onOpen(task().id)}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingHorizontal: 10,
        paddingVertical: 7,
        borderRadius: 8,
        borderWidth: 1,
        borderColor: props.api.theme().glassOn
          ? props.api.theme().dark
            ? "rgb(255 255 255 / 0.08)"
            : "rgb(15 23 42 / 0.07)"
          : tk(props.api.theme(), "panel-border", "#2a3344"),
        backgroundColor: tk(props.api.theme(), "panel", "#151a24"),
        boxShadow: glassSurfaceRim(props.api.theme()),
        ...springTrans(
          props.api.theme(),
          "snappy",
          "background-color, border-color, transform, box-shadow",
          180,
        ),
      }}
      hoverStyle={{
        borderColor: tk(props.api.theme(), "primary", "#4d9bff"),
        boxShadow: glassCardHoverShadow(props.api.theme()),
      }}
      activeStyle={{ transform: "scale(0.995)" }}
    >
      <Text
        style={{
          width: 58,
          fontFamily: "monospace",
          fontSize: 11,
          color: tk(props.api.theme(), "fg-muted", "#7d899d"),
        }}
      >
        {task().id}
      </Text>
      <Text
        style={{
          numberOfLines: 1,
          flex: 1,
          minWidth: 120,
          fontSize: 12,
          fontWeight: "500",
          color: tk(props.api.theme(), "foreground", "#e4eaf2"),
        }}
      >
        {task().title || "（未命名需求）"}
      </Text>
      <Text
        style={{
          numberOfLines: 1,
          width: 76,
          fontSize: 11,
          color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
        }}
      >
        {task().requester || "—"}
      </Text>
      <Text
        style={{
          numberOfLines: 1,
          width: 126,
          fontSize: 11,
          fontFamily: "monospace",
          color: tk(props.api.theme(), "fg-muted", "#7d899d"),
        }}
      >
        {task().requested_at || "—"}
      </Text>
      <Text
        style={{
          numberOfLines: 1,
          width: 56,
          fontSize: 11,
          color: tk(props.api.theme(), "fg-muted", "#7d899d"),
        }}
      >
        {task().source || "—"}
      </Text>
      <View style={{ width: 92, alignItems: "flex-start" }}>
        <If when={taskDue(task()).length > 0}>
          <DueBadge api={props.api} task={task} />
        </If>
        <If when={taskDue(task()).length === 0}>
          <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-dim", "#586376") }}>
            —
          </Text>
        </If>
      </View>
      <View
        style={{
          width: 40,
          paddingVertical: 1,
          borderRadius: 999,
          alignItems: "center",
          backgroundColor: priorityBg(props.api.theme(), task().priority),
        }}
      >
        <Text
          style={{
            fontSize: 9,
            fontWeight: "700",
            color: priorityFg(props.api.theme(), task().priority),
          }}
        >
          {task().priority.toUpperCase()}
        </Text>
      </View>
      <Text
        style={{
          width: 64,
          fontSize: 11,
          color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
        }}
      >
        {statusLabel(task().status)}
      </Text>
      <View style={{ width: 72, flexDirection: "row", alignItems: "center", gap: 5 }}>
        <If when={agent()}>
          {(a) => <StatusDot api={props.api} state={a().state} size={7} />}
        </If>
        <Text
          style={{
            numberOfLines: 1,
            fontSize: 10,
            color: tk(props.api.theme(), "fg-muted", "#7d899d"),
          }}
        >
          {agent()?.state ?? (task().terminal || "—")}
        </Text>
      </View>
    </View>
  );
}

function InfoRow(props: { api: YardApi; label: string; value: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
      <Text
        style={{
          width: 64,
          fontSize: 11,
          color: tk(props.api.theme(), "fg-muted", "#7d899d"),
        }}
      >
        {props.label}
      </Text>
      <Text
        style={{
          flex: 1,
          fontSize: 12,
          color: tk(props.api.theme(), "foreground", "#e4eaf2"),
        }}
      >
        {props.value || "—"}
      </Text>
    </View>
  );
}

function TaskDrawer(props: {
  api: YardApi;
  task: () => YardTask | null;
  archived: () => boolean;
  open: () => boolean;
  editing: () => boolean;
  editTitle: Signal<string>;
  editRequester: Signal<string>;
  editRequestedAt: Signal<string>;
  editSource: Signal<string>;
  editPriority: Signal<TaskPriority>;
  editDue: Signal<string>;
  editRaw: Signal<string>;
  newCheck: Signal<string>;
  newNote: Signal<string>;
  useBranch: Signal<boolean>;
  agentPickerOpen: () => boolean;
  agents: () => YardAgentCli[];
  agentsLoading: () => boolean;
  agentsError: () => string;
  busyTask: () => string | null;
  onClose: () => void;
  onStartEdit: (task: YardTask) => void;
  onCancelEdit: () => void;
  onSaveEdit: (task: YardTask) => void;
  onAddCheck: (task: YardTask) => void;
  onAddNote: (task: YardTask) => void;
  onToggleCheck: (task: YardTask, index: number) => void;
  onStatus: (task: YardTask, status: TaskStatus) => void;
  onOpenMd: (task: YardTask) => void;
  onArchiveOrRestore: (task: YardTask) => void;
  onFocusTerminal: (address: string) => void;
  onToggleAgentPicker: () => void;
  onDispatch: (task: YardTask, cli: YardAgentCli) => void;
}) {
  return (
    <View
      style={{
        position: "absolute",
        top: 0,
        right: 0,
        bottom: 0,
        width: 360,
        zIndex: 20,
        borderLeftWidth: 1,
        borderColor: props.api.theme().glassOn
          ? props.api.theme().dark
            ? "rgb(255 255 255 / 0.12)"
            : "rgb(15 23 42 / 0.09)"
          : tk(props.api.theme(), "panel-border", "#2a3344"),
        backgroundColor: tk(props.api.theme(), "panel", "#151a24"),
        boxShadow: glassDrawerShadow(props.api.theme()),
        opacity: props.open() ? 1 : 0,
        pointerEvents: props.open() ? "auto" : "none",
        transform: props.open() ? "translateX(0px)" : "translateX(380px)",
        ...springTrans(props.api.theme(), "liquid", "transform, opacity", 280),
      }}
    >
      <If when={props.task()}>
        {(t) => (
          <View style={{ flex: 1, minHeight: 0 }}>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                paddingHorizontal: 14,
                paddingVertical: 10,
                borderBottomWidth: 1,
                borderColor: tk(props.api.theme(), "panel-border", "#2a3344"),
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Text
                  style={{
                    fontFamily: "monospace",
                    fontSize: 12,
                    color: tk(props.api.theme(), "primary", "#4d9bff"),
                  }}
                >
                  {t().id}
                </Text>
                <Text
                  style={{
                    fontSize: 12,
                    fontWeight: "600",
                    color: tk(props.api.theme(), "foreground", "#e4eaf2"),
                  }}
                >
                  {props.archived() ? "已归档需求" : "需求详情"}
                </Text>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <If when={!props.editing()}>
                  <View
                    role="button"
                    onPress={() => props.onStartEdit(t())}
                    style={{
                      paddingHorizontal: 8,
                      paddingVertical: 3,
                      borderRadius: 6,
                      borderWidth: 1,
                      borderColor: tk(props.api.theme(), "panel-border", "#2a3344"),
                      boxShadow: glassSurfaceRim(props.api.theme()),
                      ...springTrans(props.api.theme(), "snappy", "transform, border-color, background-color", 160),
                    }}
                    hoverStyle={{
                      backgroundColor: glassHoverFill(props.api.theme()),
                    }}
                    activeStyle={{ transform: "scale(0.95)" }}
                  >
                    <Text
                      style={{
                        fontSize: 11,
                        color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
                      }}
                    >
                      编辑
                    </Text>
                  </View>
                </If>
                <View
                  role="button"
                  accessibilityLabel="关闭详情"
                  onPress={props.onClose}
                  style={{
                    width: 24,
                    height: 24,
                    borderRadius: 12,
                    alignItems: "center",
                    justifyContent: "center",
                    ...trans(props.api.theme(), "transform, background-color"),
                  }}
                  hoverStyle={{
                    backgroundColor: tk(props.api.theme(), "secondary", "#202736"),
                  }}
                  activeStyle={{ transform: "scale(0.9)" }}
                >
                  <Text
                    style={{
                      fontSize: 15,
                      lineHeight: 17,
                      color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                    }}
                  >
                    ×
                  </Text>
                </View>
              </View>
            </View>
            <Scroll style={{ flex: 1 }} contentStyle={{ padding: 14, gap: 12 }}>
              <If when={!props.editing()}>
                <View style={{ gap: 12 }}>
                  <Text
                    style={{
                      fontSize: 16,
                      fontWeight: "600",
                      lineHeight: 22,
                      color: tk(props.api.theme(), "foreground", "#e4eaf2"),
                    }}
                  >
                    {t().title || "（未命名需求）"}
                  </Text>
                  <View
                    style={{
                      borderRadius: 10,
                      borderWidth: 1,
                      borderColor: props.api.theme().glassOn
                        ? props.api.theme().dark
                          ? "rgb(255 255 255 / 0.10)"
                          : "rgb(15 23 42 / 0.08)"
                        : tk(props.api.theme(), "panel-border", "#2a3344"),
                      backgroundColor: tk(props.api.theme(), "card", "#141923"),
                      boxShadow: glassSurfaceRim(props.api.theme()),
                      padding: 10,
                      gap: 6,
                    }}
                  >
                    <InfoRow api={props.api} label="提出人" value={t().requester} />
                    <InfoRow api={props.api} label="提出时间" value={t().requested_at} />
                    <InfoRow api={props.api} label="来源" value={t().source} />
                    <InfoRow api={props.api} label="截止日期" value={taskDue(t())} />
                    <InfoRow
                      api={props.api}
                      label="优先级"
                      value={t().priority.toUpperCase()}
                    />
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Text
                        style={{
                          width: 64,
                          fontSize: 11,
                          color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                        }}
                      >
                        终端
                      </Text>
                      <If when={agentFor(props.api, t().terminal)}>
                        {(a) => <StatusDot api={props.api} state={a().state} size={7} />}
                      </If>
                      <Text
                        style={{
                          flex: 1,
                          fontSize: 12,
                          fontFamily: "monospace",
                          color: tk(props.api.theme(), "foreground", "#e4eaf2"),
                        }}
                      >
                        {t().terminal || "未绑定"}
                      </Text>
                      <If when={t().terminal.length > 0}>
                        <View
                          role="button"
                          onPress={() => props.onFocusTerminal(t().terminal)}
                          style={{
                            paddingHorizontal: 8,
                            paddingVertical: 3,
                            borderRadius: 6,
                            borderWidth: 1,
                            borderColor: tk(props.api.theme(), "panel-border", "#2a3344"),
                            ...trans(props.api.theme(), "transform, border-color"),
                          }}
                          activeStyle={{ transform: "scale(0.95)" }}
                        >
                          <Text
                            style={{
                              fontSize: 10,
                              color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
                            }}
                          >
                            聚焦终端
                          </Text>
                        </View>
                      </If>
                    </View>
                  </View>
                </View>
              </If>
              <If when={props.editing()}>
                <View
                  style={{
                    borderRadius: 10,
                    borderWidth: 1,
                    borderColor: tk(props.api.theme(), "panel-border", "#2a3344"),
                    backgroundColor: tk(props.api.theme(), "card", "#141923"),
                    padding: 10,
                    gap: 8,
                  }}
                >
                  <Input
                    value={props.editTitle()}
                    onChange={(e) => props.editTitle.set(e.value)}
                    placeholder="需求标题"
                    style={inputLook(props.api.theme())}
                  />
                  <View style={{ flexDirection: "row", gap: 6 }}>
                    <Input
                      value={props.editRequester()}
                      onChange={(e) => props.editRequester.set(e.value)}
                      placeholder="提出人"
                      style={{ ...inputLook(props.api.theme()), flex: 1 }}
                    />
                    <Input
                      value={props.editDue()}
                      onChange={(e) => props.editDue.set(e.value)}
                      placeholder="截止 YYYY-MM-DD"
                      style={{ ...inputLook(props.api.theme()), flex: 1 }}
                    />
                  </View>
                  <Input
                    value={props.editRequestedAt()}
                    onChange={(e) => props.editRequestedAt.set(e.value)}
                    placeholder="提出时间 YYYY-MM-DD HH:mm"
                    style={inputLook(props.api.theme())}
                  />
                  <View style={{ flexDirection: "row", gap: 4, flexWrap: "wrap" }}>
                    <Each of={TASK_SOURCES} key="index">
                      {(src) => (
                        <Pill
                          api={props.api}
                          label={src()}
                          active={props.editSource() === src()}
                          onPress={() => props.editSource.set(src())}
                        />
                      )}
                    </Each>
                  </View>
                  <View style={{ flexDirection: "row", gap: 6 }}>
                    <Each of={TASK_PRIORITIES} key="index">
                      {(p) => (
                        <Pill
                          api={props.api}
                          label={p().toUpperCase()}
                          active={props.editPriority() === p()}
                          onPress={() => props.editPriority.set(p())}
                        />
                      )}
                    </Each>
                  </View>
                  <Input
                    multiline
                    value={props.editRaw()}
                    onChange={(e) => props.editRaw.set(e.value)}
                    placeholder="原话 / 背景"
                    style={{ ...inputLook(props.api.theme()), height: 76 }}
                  />
                  <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 6 }}>
                    <View
                      role="button"
                      onPress={props.onCancelEdit}
                      style={ghostButton(props.api.theme())}
                      activeStyle={{ transform: "scale(0.97)" }}
                    >
                      <Text
                        style={{
                          fontSize: 11,
                          color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
                        }}
                      >
                        取消
                      </Text>
                    </View>
                    <View
                      role="button"
                      onPress={() => props.onSaveEdit(t())}
                      style={primaryButton(props.api.theme())}
                      activeStyle={{ transform: "scale(0.97)" }}
                    >
                      <Text style={{ fontSize: 11, fontWeight: "600", color: primaryFg(props.api.theme()) }}>
                        保存
                      </Text>
                    </View>
                  </View>
                </View>
              </If>
              <If when={!props.archived()}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                  <Text
                    style={{
                      fontSize: 11,
                      color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                      marginRight: 2,
                    }}
                  >
                    状态
                  </Text>
                  <Each of={TASK_STATUSES}>
                    {(s) => (
                      <Pill
                        api={props.api}
                        label={statusLabel(s())}
                        active={t().status === s()}
                        onPress={() => props.onStatus(t(), s())}
                      />
                    )}
                  </Each>
                </View>
              </If>
              <View style={{ gap: 6 }}>
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: "space-between",
                  }}
                >
                  <Text
                    style={{
                      fontSize: 12,
                      fontWeight: "600",
                      color: tk(props.api.theme(), "foreground", "#e4eaf2"),
                    }}
                  >
                    验收清单
                  </Text>
                  <Text
                    style={{
                      fontSize: 10,
                      fontFamily: "monospace",
                      color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                    }}
                  >
                    {`${checklistProgress(t()).done}/${checklistProgress(t()).total}`}
                  </Text>
                </View>
                <If when={parseChecklist(t().acceptance).length === 0}>
                  <Text
                    style={{
                      fontSize: 11,
                      color: tk(props.api.theme(), "fg-dim", "#586376"),
                    }}
                  >
                    暂无验收项
                  </Text>
                </If>
                <Each of={parseChecklist(t().acceptance)} key={(item) => item.index}>
                  {(item) => (
                    <View
                      role="button"
                      onPress={() => props.onToggleCheck(t(), item().index)}
                      style={{
                        flexDirection: "row",
                        alignItems: "flex-start",
                        gap: 8,
                        paddingHorizontal: 8,
                        paddingVertical: 6,
                        borderRadius: 8,
                        borderWidth: 1,
                        borderColor: tk(props.api.theme(), "panel-border", "#2a3344"),
                        backgroundColor: item().checked
                          ? tk(props.api.theme(), "secondary", "#202736")
                          : "transparent",
                        ...trans(props.api.theme(), "background-color, border-color, transform"),
                      }}
                      activeStyle={{ transform: "scale(0.99)" }}
                    >
                      <View
                        style={{
                          width: 15,
                          height: 15,
                          marginTop: 1,
                          borderRadius: 4,
                          borderWidth: 1,
                          alignItems: "center",
                          justifyContent: "center",
                          borderColor: item().checked
                            ? tk(props.api.theme(), "status-done", "#34c772")
                            : tk(props.api.theme(), "fg-dim", "#586376"),
                          backgroundColor: item().checked
                            ? tk(props.api.theme(), "status-done", "#34c772")
                            : "transparent",
                          ...springTrans(props.api.theme(), "snappy", "background-color, border-color, transform", 180),
                        }}
                      >
                        <Text
                          style={{
                            fontSize: 10,
                            lineHeight: 12,
                            fontWeight: "700",
                            color: "#0b1a10",
                            opacity: item().checked ? 1 : 0,
                            transform: item().checked ? "scale(1)" : "scale(0.6)",
                            ...springTrans(props.api.theme(), "snappy", "opacity, transform", 180),
                          }}
                        >
                          ✓
                        </Text>
                      </View>
                      <Text
                        style={{
                          flex: 1,
                          fontSize: 12,
                          lineHeight: 17,
                          color: item().checked
                            ? tk(props.api.theme(), "fg-muted", "#7d899d")
                            : tk(props.api.theme(), "foreground", "#e4eaf2"),
                          textDecorationLine: item().checked ? "line-through" : "none",
                        }}
                      >
                        {item().text || "（空验收项）"}
                      </Text>
                    </View>
                  )}
                </Each>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <Input
                    value={props.newCheck()}
                    onChange={(e) => props.newCheck.set(e.value)}
                    placeholder="+ 添加验收项…"
                    style={{ ...inputLook(props.api.theme()), flex: 1, height: 28 }}
                  />
                  <View
                    role="button"
                    onPress={() => props.onAddCheck(t())}
                    style={{ ...ghostButton(props.api.theme()), height: 28, justifyContent: "center" }}
                    activeStyle={{ transform: "scale(0.95)" }}
                  >
                    <Text
                      style={{
                        fontSize: 11,
                        color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
                      }}
                    >
                      添加
                    </Text>
                  </View>
                </View>
              </View>
              <If when={!props.editing()}>
                <View style={{ gap: 6 }}>
                  <Text
                    style={{
                      fontSize: 12,
                      fontWeight: "600",
                      color: tk(props.api.theme(), "foreground", "#e4eaf2"),
                    }}
                  >
                    原话
                  </Text>
                  <View
                    style={{
                      borderRadius: 8,
                      borderWidth: 1,
                      borderColor: tk(props.api.theme(), "panel-border", "#2a3344"),
                      backgroundColor: tk(props.api.theme(), "muted", "#191f2c"),
                      padding: 10,
                    }}
                  >
                    <Text
                      style={{
                        fontSize: 12,
                        lineHeight: 18,
                        color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
                      }}
                    >
                      {t().raw || "（无）"}
                    </Text>
                  </View>
                </View>
              </If>
              <View style={{ gap: 6 }}>
                <Text
                  style={{
                    fontSize: 12,
                    fontWeight: "600",
                    color: tk(props.api.theme(), "foreground", "#e4eaf2"),
                  }}
                >
                  记录
                </Text>
                <If when={t().notes.length === 0}>
                  <Text
                    style={{
                      fontSize: 11,
                      color: tk(props.api.theme(), "fg-dim", "#586376"),
                    }}
                  >
                    暂无记录
                  </Text>
                </If>
                <Each of={t().notes.split("\n").filter((line) => line.trim().length > 0)} key="index">
                  {(line) => (
                    <Text
                      style={{
                        fontSize: 11,
                        lineHeight: 17,
                        color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                      }}
                    >
                      {line()}
                    </Text>
                  )}
                </Each>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <Input
                    value={props.newNote()}
                    onChange={(e) => props.newNote.set(e.value)}
                    placeholder="记一条进展…"
                    style={{ ...inputLook(props.api.theme()), flex: 1, height: 28 }}
                  />
                  <View
                    role="button"
                    onPress={() => props.onAddNote(t())}
                    style={{ ...ghostButton(props.api.theme()), height: 28, justifyContent: "center" }}
                    activeStyle={{ transform: "scale(0.95)" }}
                  >
                    <Text
                      style={{
                        fontSize: 11,
                        color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
                      }}
                    >
                      追加
                    </Text>
                  </View>
                </View>
              </View>
              <If when={props.agentPickerOpen() && !props.archived()}>
                <View
                  style={{
                    borderRadius: 10,
                    borderWidth: 1,
                    borderColor: props.api.theme().glassOn
                      ? props.api.theme().dark
                        ? "rgb(255 255 255 / 0.12)"
                        : "rgb(15 23 42 / 0.09)"
                      : tk(props.api.theme(), "panel-border", "#2a3344"),
                    backgroundColor: tk(props.api.theme(), "card", "#141923"),
                    boxShadow: glassCardShadow(props.api.theme()),
                    padding: 10,
                    gap: 6,
                  }}
                >
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 6,
                    }}
                  >
                    <Text
                      style={{
                        fontSize: 12,
                        fontWeight: "600",
                        color: tk(props.api.theme(), "foreground", "#e4eaf2"),
                      }}
                    >
                      选择已安装的 Agent CLI
                    </Text>
                  </View>
                  <Pill
                    api={props.api}
                    label={`${props.useBranch() ? "✓ " : ""}切到分支 ${branchSlugForTask(t())}`}
                    active={props.useBranch()}
                    onPress={() => props.useBranch.update((v) => !v)}
                  />
                  <If when={props.agentsLoading()}>
                    <Text
                      style={{
                        fontSize: 11,
                        color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                      }}
                    >
                      正在检测…
                    </Text>
                  </If>
                  <If when={props.agentsError().length > 0}>
                    <Text
                      style={{
                        fontSize: 11,
                        color: tk(props.api.theme(), "destructive", "#f26b6b"),
                      }}
                    >
                      {props.agentsError()}
                    </Text>
                  </If>
                  <If when={!props.agentsLoading() && props.agentsError().length === 0 && props.agents().length === 0}>
                    <Text
                      style={{
                        fontSize: 11,
                        color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                      }}
                    >
                      未检测到已安装的 Agent CLI
                    </Text>
                  </If>
                  <Each of={props.agents()} key={(a) => a.key}>
                    {(a) => (
                      <View
                        role="button"
                        onPress={() => props.onDispatch(t(), a())}
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 8,
                          paddingHorizontal: 8,
                          paddingVertical: 6,
                          borderRadius: 8,
                          borderWidth: 1,
                          borderColor: tk(props.api.theme(), "panel-border", "#2a3344"),
                          ...trans(props.api.theme(), "background-color, border-color, transform"),
                        }}
                        hoverStyle={{
                          backgroundColor: tk(props.api.theme(), "secondary", "#202736"),
                        }}
                        activeStyle={{ transform: "scale(0.98)" }}
                      >
                        <View
                          style={{
                            width: 20,
                            height: 20,
                            borderRadius: 6,
                            alignItems: "center",
                            justifyContent: "center",
                            backgroundColor: a().tile || tk(props.api.theme(), "secondary", "#202736"),
                          }}
                        >
                          <Text
                            style={{
                              fontSize: 10,
                              fontWeight: "700",
                              color: a().color || tk(props.api.theme(), "foreground", "#e4eaf2"),
                            }}
                          >
                            {a().name.slice(0, 1).toUpperCase()}
                          </Text>
                        </View>
                        <Text
                          style={{
                            flex: 1,
                            fontSize: 12,
                            color: tk(props.api.theme(), "foreground", "#e4eaf2"),
                          }}
                        >
                          {a().name}
                        </Text>
                        <Text
                          style={{
                            fontFamily: "monospace",
                            fontSize: 10,
                            color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                          }}
                        >
                          {a().key}
                        </Text>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
              <View style={{ height: 8 }} />
            </Scroll>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
                paddingHorizontal: 14,
                paddingVertical: 10,
                borderTopWidth: 1,
                borderColor: tk(props.api.theme(), "panel-border", "#2a3344"),
              }}
            >
              <If when={!props.archived()}>
                <View
                  role="button"
                  onPress={props.onToggleAgentPicker}
                  style={primaryButton(props.api.theme())}
                  activeStyle={{ transform: "scale(0.97)" }}
                >
                  <Text style={{ fontSize: 12, fontWeight: "600", color: primaryFg(props.api.theme()) }}>
                    {props.busyTask() === t().id ? "派发中…" : "派给 Agent"}
                  </Text>
                </View>
              </If>
              <View
                role="button"
                onPress={() => props.onOpenMd(t())}
                style={ghostButton(props.api.theme())}
                activeStyle={{ transform: "scale(0.97)" }}
              >
                <Text
                  style={{
                    fontSize: 12,
                    color: tk(props.api.theme(), "foreground", "#e4eaf2"),
                  }}
                >
                  打开 .md
                </Text>
              </View>
              <View style={{ flex: 1 }} />
              <View
                role="button"
                onPress={() => props.onArchiveOrRestore(t())}
                style={ghostButton(props.api.theme())}
                activeStyle={{ transform: "scale(0.97)" }}
              >
                <Text
                  style={{
                    fontSize: 12,
                    color: tk(props.api.theme(), "fg-muted", "#7d899d"),
                  }}
                >
                  {props.archived() ? "恢复" : "归档"}
                </Text>
              </View>
            </View>
          </View>
        )}
      </If>
    </View>
  );
}

function QuickCreateModal(props: {
  api: YardApi;
  open: Signal<boolean>;
  title: Signal<string>;
  requester: Signal<string>;
  requestedAt: Signal<string>;
  source: Signal<string>;
  priority: Signal<TaskPriority>;
  due: Signal<string>;
  raw: Signal<string>;
  acceptance: Signal<string>;
  requesters: () => string[];
  saving: () => boolean;
  onClose: () => void;
  onSubmit: () => void;
}) {
  return (
    <View
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
        zIndex: 30,
        alignItems: "center",
        justifyContent: "center",
        opacity: props.open() ? 1 : 0,
        pointerEvents: props.open() ? "auto" : "none",
        ...trans(props.api.theme(), "opacity", 180),
      }}
    >
      <View
        role="button"
        accessibilityLabel="关闭弹窗背景"
        onPress={props.onClose}
        style={{
          position: "absolute",
          left: 0,
          top: 0,
          right: 0,
          bottom: 0,
          backgroundColor: scrimBg(props.api.theme()),
        }}
      />
      <View
        style={{
          width: 520,
          maxWidth: "92%",
          maxHeight: "92%",
          borderRadius: 14,
          borderWidth: 1,
          borderColor: props.api.theme().glassOn
            ? props.api.theme().dark
              ? "rgb(255 255 255 / 0.14)"
              : "rgb(15 23 42 / 0.10)"
            : tk(props.api.theme(), "panel-border", "#2a3344"),
          backgroundColor: tk(props.api.theme(), "panel", "#151a24"),
          boxShadow: glassOverlayShadow(props.api.theme()),
          padding: 16,
          gap: 10,
          opacity: props.open() ? 1 : 0,
          transform: props.open() ? "translateY(0px) scale(1)" : "translateY(12px) scale(0.93)",
          ...springTrans(props.api.theme(), "liquid", "transform, opacity", 260),
        }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
          }}
        >
          <Text
            style={{
              fontSize: 15,
              fontWeight: "600",
              color: tk(props.api.theme(), "foreground", "#e4eaf2"),
            }}
          >
            新建需求
          </Text>
          <View
            role="button"
            accessibilityLabel="关闭新建弹窗"
            onPress={props.onClose}
            style={{
              width: 24,
              height: 24,
              borderRadius: 12,
              alignItems: "center",
              justifyContent: "center",
              ...trans(props.api.theme(), "transform, background-color"),
            }}
            hoverStyle={{
              backgroundColor: tk(props.api.theme(), "secondary", "#202736"),
            }}
            activeStyle={{ transform: "scale(0.9)" }}
          >
            <Text
              style={{
                fontSize: 15,
                lineHeight: 17,
                color: tk(props.api.theme(), "fg-muted", "#7d899d"),
              }}
            >
              ×
            </Text>
          </View>
        </View>
        <Scroll style={{ maxHeight: 520 }} contentStyle={{ gap: 10 }}>
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-muted", "#7d899d") }}>
              标题（必填）
            </Text>
            <Input
              value={props.title()}
              onChange={(e) => props.title.set(e.value)}
              placeholder="一句话说明需求"
              style={inputLook(props.api.theme())}
            />
          </View>
          <View style={{ flexDirection: "row", gap: 10 }}>
            <View style={{ flex: 1, gap: 4 }}>
              <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-muted", "#7d899d") }}>
                提出人
              </Text>
              <Input
                value={props.requester()}
                onChange={(e) => props.requester.set(e.value)}
                placeholder="姓名 / 群昵称"
                style={inputLook(props.api.theme())}
              />
            </View>
            <View style={{ flex: 1, gap: 4 }}>
              <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-muted", "#7d899d") }}>
                提出时间
              </Text>
              <Input
                value={props.requestedAt()}
                onChange={(e) => props.requestedAt.set(e.value)}
                placeholder="YYYY-MM-DD HH:mm"
                style={inputLook(props.api.theme())}
              />
            </View>
          </View>
          <If when={props.requesters().length > 0}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
              <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-muted", "#7d899d") }}>
                常用
              </Text>
              <Each of={props.requesters()} key="index">
                {(name) => (
                  <Pill
                    api={props.api}
                    label={name()}
                    active={props.requester() === name()}
                    onPress={() => props.requester.set(name())}
                  />
                )}
              </Each>
            </View>
          </If>
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-muted", "#7d899d") }}>
              来源渠道
            </Text>
            <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
              <Each of={TASK_SOURCES} key="index">
                {(source) => (
                  <Pill
                    api={props.api}
                    label={source()}
                    active={props.source() === source()}
                    onPress={() => props.source.set(source())}
                  />
                )}
              </Each>
            </View>
          </View>
          <View style={{ flexDirection: "row", gap: 10 }}>
            <View style={{ flex: 1, gap: 4 }}>
              <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-muted", "#7d899d") }}>
                优先级
              </Text>
              <View style={{ flexDirection: "row", gap: 6 }}>
                <Each of={TASK_PRIORITIES} key="index">
                  {(p) => (
                    <Pill
                      api={props.api}
                      label={p().toUpperCase()}
                      active={props.priority() === p()}
                      onPress={() => props.priority.set(p())}
                    />
                  )}
                </Each>
              </View>
            </View>
            <View style={{ flex: 1, gap: 4 }}>
              <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-muted", "#7d899d") }}>
                截止日期（可选）
              </Text>
              <Input
                value={props.due()}
                onChange={(e) => props.due.set(e.value)}
                placeholder="YYYY-MM-DD"
                style={inputLook(props.api.theme())}
              />
            </View>
          </View>
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-muted", "#7d899d") }}>
              原话 / 背景
            </Text>
            <Input
              multiline
              value={props.raw()}
              onChange={(e) => props.raw.set(e.value)}
              placeholder="原样粘贴聊天记录、会议要点或问题描述"
              style={{ ...inputLook(props.api.theme()), height: 88 }}
            />
          </View>
          <View style={{ gap: 4 }}>
            <Text style={{ fontSize: 11, color: tk(props.api.theme(), "fg-muted", "#7d899d") }}>
              验收项（每行一条）
            </Text>
            <Input
              multiline
              value={props.acceptance()}
              onChange={(e) => props.acceptance.set(e.value)}
              placeholder={"补充单元测试\n更新使用说明"}
              style={{ ...inputLook(props.api.theme()), height: 64 }}
            />
          </View>
        </Scroll>
        <View
          style={{
            flexDirection: "row",
            justifyContent: "flex-end",
            gap: 8,
            paddingTop: 4,
          }}
        >
          <View
            role="button"
            onPress={props.onClose}
            style={ghostButton(props.api.theme())}
            activeStyle={{ transform: "scale(0.97)" }}
          >
            <Text
              style={{
                fontSize: 12,
                color: tk(props.api.theme(), "fg-secondary", "#a8b3c5"),
              }}
            >
              取消
            </Text>
          </View>
          <View
            role="button"
            onPress={props.onSubmit}
            style={{
              ...primaryButton(props.api.theme()),
              opacity: props.saving() ? 0.6 : 1,
            }}
            activeStyle={{ transform: "scale(0.97)" }}
          >
            <Text style={{ fontSize: 12, fontWeight: "600", color: primaryFg(props.api.theme()) }}>
              {props.saving() ? "创建中…" : "创建需求"}
            </Text>
          </View>
        </View>
      </View>
    </View>
  );
}

const pendingCapture = signal<{ rev: number; text: string }>({ rev: 0, text: "" });

function YardView(props: { api: YardApi }) {
  const api = props.api;
  const tasks = signal<YardTask[]>([]);
  const archivedTasks = signal<YardTask[]>([]);
  const loading = signal(false);
  const error = signal("");
  const viewMode = signal<"kanban" | "ledger" | "archive">("kanban");
  const query = signal("");
  const priorityFilter = signal<"all" | TaskPriority>("all");
  const requesterFilter = signal<"all" | string>("all");
  const selectedId = signal<string | null>(null);
  const selectedArchived = signal(false);
  const drawerOpen = signal(false);
  const editing = signal(false);
  const createOpen = signal(false);
  const saving = signal(false);
  const busyTask = signal<string | null>(null);
  const useBranch = signal(false);
  const agentPickerOpen = signal(false);
  const agents = signal<YardAgentCli[]>([]);
  const agentsLoading = signal(false);
  const agentsError = signal("");
  const lastRequester = signal("");

  const formTitle = signal("");
  const formRequester = signal("");
  const formRequestedAt = signal(formatStamp());
  const formSource = signal("微信群");
  const formPriority = signal<TaskPriority>("p1");
  const formDue = signal("");
  const formRaw = signal("");
  const formAcceptance = signal("");

  const editTitle = signal("");
  const editRequester = signal("");
  const editRequestedAt = signal("");
  const editSource = signal("微信群");
  const editPriority = signal<TaskPriority>("p1");
  const editDue = signal("");
  const editRaw = signal("");
  const newCheck = signal("");
  const newNote = signal("");

  const project = () => api.activeProject();
  const theme = () => api.theme();

  let loadGen = 0;
  const runLoad = async (gen: number, projectId: string | null) => {
    await Promise.resolve();
    if (gen !== loadGen) return;
    if (!projectId) {
      tasks.set([]);
      archivedTasks.set([]);
      loading.set(false);
      error.set("");
      selectedId.set(null);
      drawerOpen.set(false);
      return;
    }
    loading.set(true);
    error.set("");
    try {
      const [list, archived] = await Promise.all([
        loadTasks(api, projectId),
        loadArchivedTasks(api, projectId).catch(() => [] as YardTask[]),
      ]);
      if (gen !== loadGen) return;
      tasks.set(list);
      archivedTasks.set(archived);
      const current = selectedId();
      const pool = selectedArchived() ? archived : list;
      if (current && !pool.some((t) => t.id === current)) {
        selectedId.set(null);
        drawerOpen.set(false);
      }
    } catch (e) {
      if (gen !== loadGen) return;
      error.set(e instanceof Error ? e.message : String(e));
    } finally {
      if (gen === loadGen) loading.set(false);
    }
  };

  effect(() => {
    const p = api.activeProject();
    const gen = ++loadGen;
    void runLoad(gen, p?.id ?? null);
  });

  let seenCaptureRev = 0;
  effect(() => {
    const cap = pendingCapture();
    if (cap.rev <= seenCaptureRev) return;
    seenCaptureRev = cap.rev;
    const rawText = cap.text;
    void Promise.resolve().then(() => {
      formTitle.set("");
      formRequester.set(lastRequester() || "");
      formRequestedAt.set(formatStamp());
      formSource.set("微信群");
      formPriority.set("p1");
      formDue.set("");
      formRaw.set(rawText);
      formAcceptance.set("");
      createOpen.set(true);
    });
  });

  void Storage.getItem(REQUESTER_KEY)
    .then((value) => {
      if (value) lastRequester.set(value);
    })
    .catch(() => {});

  const reload = async () => {
    const p = project();
    if (!p) return;
    const gen = ++loadGen;
    await runLoad(gen, p.id);
  };

  const filtered = () =>
    filterTasks(tasks(), {
      query: query(),
      priority: priorityFilter(),
      requester: requesterFilter(),
    });
  const filteredArchive = () =>
    filterTasks(archivedTasks(), {
      query: query(),
      priority: priorityFilter(),
      requester: requesterFilter(),
    });
  const blockedTasks = () =>
    tasks()
      .map((task) => ({ task, agent: agentFor(api, task.terminal) }))
      .filter((item): item is { task: YardTask; agent: YardAgentStatus } =>
        item.agent !== null && item.agent.state === "blocked",
      );
  const columnTasks = (status: TaskStatus) => filtered().filter((t) => t.status === status);
  const ledgerTasks = () => sortByRequestedDesc(filtered());
  const requesters = () => collectRequesters([...tasks(), ...archivedTasks()]);
  const selectedTask = () => {
    const id = selectedId();
    if (!id) return null;
    const pool = selectedArchived() ? archivedTasks() : tasks();
    return pool.find((t) => t.id === id) ?? null;
  };

  const openTask = (id: string, isArchived = false) => {
    selectedId.set(id);
    selectedArchived.set(isArchived);
    drawerOpen.set(true);
    editing.set(false);
    agentPickerOpen.set(false);
    agentsError.set("");
    newCheck.set("");
    newNote.set("");
  };
  const closeDrawer = () => {
    drawerOpen.set(false);
    editing.set(false);
    agentPickerOpen.set(false);
  };

  const startEdit = (task: YardTask) => {
    editTitle.set(task.title);
    editRequester.set(task.requester);
    editRequestedAt.set(task.requested_at);
    editSource.set(task.source || "微信群");
    editPriority.set(task.priority);
    editDue.set(taskDue(task));
    editRaw.set(task.raw);
    editing.set(true);
  };
  const cancelEdit = () => editing.set(false);

  const saveEdit = async (task: YardTask) => {
    const p = project();
    if (!p) return;
    const patch: UpdateTaskPatch = {
      title: editTitle(),
      requester: editRequester(),
      requested_at: editRequestedAt(),
      source: editSource(),
      priority: editPriority(),
      due: editDue(),
      raw: editRaw(),
    };
    const isArchived = selectedArchived();
    try {
      const updated = await updateTaskFields(api, p.id, task, patch, isArchived);
      if (isArchived) {
        archivedTasks.update((list) => replaceTask(list, updated));
      } else {
        tasks.update((list) => replaceTask(list, updated));
      }
      editing.set(false);
      api.notify(`已更新 ${updated.id}`);
    } catch (e) {
      api.notify(`保存失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const addCheck = async (task: YardTask) => {
    const p = project();
    const text = newCheck().trim();
    if (!p || !text) return;
    const isArchived = selectedArchived();
    try {
      const updated = await addTaskChecklistItem(api, p.id, task, text, isArchived);
      if (isArchived) {
        archivedTasks.update((list) => replaceTask(list, updated));
      } else {
        tasks.update((list) => replaceTask(list, updated));
      }
      newCheck.set("");
    } catch (e) {
      api.notify(`添加验收项失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const addNote = async (task: YardTask) => {
    const p = project();
    const text = newNote().trim();
    if (!p || !text) return;
    const isArchived = selectedArchived();
    try {
      const updated = await addTaskNote(api, p.id, task, text, isArchived);
      if (isArchived) {
        archivedTasks.update((list) => replaceTask(list, updated));
      } else {
        tasks.update((list) => replaceTask(list, updated));
      }
      newNote.set("");
    } catch (e) {
      api.notify(`追加记录失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const copySummary = async () => {
    const list = viewMode() === "archive" ? filteredArchive() : filtered();
    if (list.length === 0) {
      api.notify("没有可复制的需求");
      return;
    }
    const heading = viewMode() === "archive" ? "Yard 已归档摘要" : "Yard 需求摘要";
    const md = formatMarkdownSummary(list, heading);
    try {
      await api.clipboardWrite(md);
      api.notify(`已复制 ${list.length} 条需求摘要`);
    } catch (e) {
      api.notify(`复制失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const openCreate = () => {
    formTitle.set("");
    formRequester.set(lastRequester() || "");
    formRequestedAt.set(formatStamp());
    formSource.set("微信群");
    formPriority.set("p1");
    formDue.set("");
    formRaw.set("");
    formAcceptance.set("");
    createOpen.set(true);
  };
  const closeCreate = () => createOpen.set(false);

  const submitCreate = async () => {
    const p = project();
    if (!p || saving()) return;
    const title = formTitle().trim();
    if (!title) {
      api.notify("请填写需求标题");
      return;
    }
    saving.set(true);
    try {
      const task = await createTask(api, p.id, {
        title,
        requester: formRequester(),
        requested_at: formRequestedAt(),
        source: formSource(),
        priority: formPriority(),
        due: formDue(),
        raw: formRaw(),
        acceptanceLines: formAcceptance().split(/\r?\n/),
      });
      const requester = formRequester().trim();
      if (requester) {
        lastRequester.set(requester);
        void Storage.setItem(REQUESTER_KEY, requester).catch(() => {});
      }
      tasks.update((list) =>
        sortByRequestedDesc([task, ...list.filter((t) => t.id !== task.id)]),
      );
      createOpen.set(false);
      api.notify(`已创建 ${task.id}`);
    } catch (e) {
      api.notify(`创建失败：${e instanceof Error ? e.message : String(e)}`);
    } finally {
      saving.set(false);
    }
  };

  const changeStatus = async (task: YardTask, status: TaskStatus) => {
    const p = project();
    if (!p || task.status === status) return;
    tasks.update((list) => replaceTask(list, { ...task, status }));
    try {
      const updated = await setTaskStatus(api, p.id, task, status);
      tasks.update((list) => replaceTask(list, updated));
    } catch (e) {
      tasks.update((list) => replaceTask(list, task));
      api.notify(`状态更新失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const toggleCheck = async (task: YardTask, index: number) => {
    const p = project();
    if (!p) return;
    const isArchived = selectedArchived();
    const apply = (updated: YardTask) => {
      if (isArchived) {
        archivedTasks.update((list) => replaceTask(list, updated));
      } else {
        tasks.update((list) => replaceTask(list, updated));
      }
    };
    apply(toggleTaskChecklist(task, index));
    try {
      const updated = await toggleTaskAcceptance(api, p.id, task, index, isArchived);
      apply(updated);
    } catch (e) {
      apply(task);
      api.notify(`写回失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const archiveOrRestore = async (task: YardTask) => {
    const p = project();
    if (!p) return;
    const isArchived = selectedArchived();
    try {
      if (isArchived) {
        const restored = await restoreTask(api, p.id, task);
        archivedTasks.update((list) => list.filter((t) => t.id !== task.id));
        tasks.update((list) => sortByRequestedDesc([restored, ...list.filter((t) => t.id !== restored.id)]));
        selectedArchived.set(false);
        api.notify(`已恢复 ${restored.id}`);
      } else {
        const archived = await archiveTask(api, p.id, task);
        tasks.update((list) => list.filter((t) => t.id !== task.id));
        archivedTasks.update((list) => sortByRequestedDesc([archived, ...list.filter((t) => t.id !== archived.id)]));
        drawerOpen.set(false);
        selectedId.set(null);
        api.notify(`已归档 ${archived.id}`);
      }
    } catch (e) {
      api.notify(`${isArchived ? "恢复" : "归档"}失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const openMd = async (task: YardTask) => {
    const p = project();
    if (!p) return;
    try {
      const rel = selectedArchived() ? archiveRelPath(task.id) : taskRelPath(task.id);
      await api.openFile(p.id, rel);
    } catch (e) {
      api.notify(`打开失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const focusTerminal = async (address: string) => {
    try {
      await api.focusTerminal(address);
    } catch (e) {
      api.notify(`聚焦终端失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const toggleAgentPicker = async () => {
    const p = project();
    if (!p) return;
    if (agentPickerOpen()) {
      agentPickerOpen.set(false);
      return;
    }
    agentPickerOpen.set(true);
    agentsLoading.set(true);
    agentsError.set("");
    try {
      const list = await api.listInstalledAgents(p.id);
      agents.set(list);
    } catch (e) {
      agentsError.set(e instanceof Error ? e.message : String(e));
    } finally {
      agentsLoading.set(false);
    }
  };

  const dispatch = async (task: YardTask, cli: YardAgentCli) => {
    const p = project();
    if (!p) return;
    agentPickerOpen.set(false);
    busyTask.set(task.id);
    try {
      const wantBranch = useBranch();
      const branchName = wantBranch ? branchSlugForTask(task) : undefined;
      const { task: updated } = await dispatchTask(
        api,
        api.launchAgent,
        p.id,
        task,
        { key: cli.key, name: cli.name },
        branchName ? { branchName, ensureBranch: api.ensureGitBranch } : undefined,
      );
      tasks.update((list) => replaceTask(list, updated));
      api.notify(
        `已派给 ${cli.name}${updated.terminal ? `（终端 ${updated.terminal}）` : ""}${branchName ? ` · ${branchName}` : ""}`,
      );
    } catch (e) {
      api.notify(`派发失败：${e instanceof Error ? e.message : String(e)}`);
    } finally {
      busyTask.set(null);
    }
  };

  const initYard = async () => {
    const p = project();
    if (!p) return;
    try {
      await api.writeText(p.id, ".yard/tasks/.keep", "");
      await reload();
      api.notify("已初始化 .yard/");
    } catch (e) {
      api.notify(`初始化失败：${e instanceof Error ? e.message : String(e)}`);
    }
  };

  return (
    <View
      style={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        position: "relative",
        overflow: "hidden",
        backgroundColor: tk(theme(), "background", "#10151e"),
      }}
    >
      <View style={{ flex: 1, minHeight: 0, flexDirection: "column" }}>
        <View
          style={{
            paddingHorizontal: 12,
            paddingVertical: 8,
            gap: 8,
            borderBottomWidth: 1,
            borderColor: tk(theme(), "panel-border", "#2a3344"),
            backgroundColor: tk(theme(), "pane", "#10151e"),
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Input
              value={query()}
              onChange={(e) => query.set(e.value)}
              placeholder="搜索 ID / 标题 / 提出人 / 原话"
              style={{ ...inputLook(theme()), flex: 1, minWidth: 120, height: 30 }}
            />
            <View
              role="button"
              accessibilityLabel="刷新需求"
              onPress={() => {
                void reload();
              }}
              style={{ ...ghostButton(theme()), height: 30, justifyContent: "center" }}
              hoverStyle={{ backgroundColor: glassHoverFill(theme()) }}
              activeStyle={{ transform: "scale(0.95)" }}
            >
              <Text
                style={{
                  fontSize: 12,
                  color: tk(theme(), "fg-secondary", "#a8b3c5"),
                }}
              >
                ↻ 刷新
              </Text>
            </View>
            <View
              role="button"
              onPress={openCreate}
              style={{ ...primaryButton(theme()), height: 30, justifyContent: "center" }}
              hoverStyle={{ opacity: 0.92, transform: "translateY(-0.5px)" }}
              activeStyle={{ transform: "scale(0.95)" }}
            >
              <Text style={{ fontSize: 12, fontWeight: "600", color: primaryFg(theme()) }}>
                + 新建
              </Text>
            </View>
          </View>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 6,
              flexWrap: "wrap",
            }}
          >
            <Text style={{ fontSize: 10, color: tk(theme(), "fg-muted", "#7d899d") }}>
              优先级
            </Text>
            <Pill
              api={api}
              label="全部"
              active={priorityFilter() === "all"}
              onPress={() => priorityFilter.set("all")}
            />
            <Each of={TASK_PRIORITIES} key="index">
              {(p) => (
                <Pill
                  api={api}
                  label={p().toUpperCase()}
                  active={priorityFilter() === p()}
                  onPress={() => priorityFilter.set(p())}
                />
              )}
            </Each>
            <View style={{ width: 8 }} />
            <Text style={{ fontSize: 10, color: tk(theme(), "fg-muted", "#7d899d") }}>
              提出人
            </Text>
            <Pill
              api={api}
              label="全部"
              active={requesterFilter() === "all"}
              onPress={() => requesterFilter.set("all")}
            />
            <Each of={requesters()} key="index">
              {(name) => (
                <Pill
                  api={api}
                  label={name()}
                  active={requesterFilter() === name()}
                  onPress={() => requesterFilter.set(name())}
                />
              )}
            </Each>
            <View style={{ flex: 1, minWidth: 8 }} />
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 2,
                padding: 2,
                borderRadius: 999,
                borderWidth: 1,
                borderColor: theme().glassOn
                  ? theme().dark
                    ? "rgb(255 255 255 / 0.08)"
                    : "rgb(15 23 42 / 0.08)"
                  : tk(theme(), "panel-border", "#2a3344"),
                backgroundColor: glassTrackBg(theme()),
                boxShadow: glassTrackShadow(theme()),
              }}
            >
              <SegmentedPill
                api={api}
                label="看板"
                active={viewMode() === "kanban"}
                onPress={() => viewMode.set("kanban")}
              />
              <SegmentedPill
                api={api}
                label="台账"
                active={viewMode() === "ledger"}
                onPress={() => viewMode.set("ledger")}
              />
              <SegmentedPill
                api={api}
                label={`归档 (${archivedTasks().length})`}
                active={viewMode() === "archive"}
                onPress={() => viewMode.set("archive")}
              />
            </View>
            <View
              role="button"
              onPress={() => {
                void copySummary();
              }}
              style={{
                paddingHorizontal: 10,
                paddingVertical: 4,
                borderRadius: 999,
                borderWidth: 1,
                borderColor: theme().glassOn
                  ? theme().dark
                    ? "rgb(255 255 255 / 0.11)"
                    : "rgb(15 23 42 / 0.10)"
                  : tk(theme(), "panel-border", "#2a3344"),
                backgroundColor: theme().glassOn
                  ? theme().dark
                    ? "rgb(255 255 255 / 0.04)"
                    : "rgb(255 255 255 / 0.52)"
                  : "transparent",
                boxShadow: glassSurfaceRim(theme()),
                ...springTrans(theme(), "snappy", "transform, background-color, border-color", 180),
              }}
              hoverStyle={{
                backgroundColor: glassHoverFill(theme()),
              }}
              activeStyle={{ transform: "scale(0.95)" }}
            >
              <Text
                style={{
                  fontSize: 11,
                  color: tk(theme(), "fg-secondary", "#a8b3c5"),
                }}
              >
                复制摘要
              </Text>
            </View>
          </View>
        </View>
        <If when={blockedTasks().length > 0}>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              paddingHorizontal: 12,
              paddingVertical: 7,
              borderBottomWidth: 1,
              borderColor: tk(theme(), "status-blocked", "#f0a43b"),
              backgroundColor: theme().dark ? "rgb(51 37 14 / 0.92)" : "#fff5e0",
              boxShadow: theme().glassOn
                ? theme().dark
                  ? "inset 0 1px 0 0 rgb(240 164 59 / 0.25)"
                  : "inset 0 1px 0 0 rgb(255 255 255 / 0.85)"
                : "none",
            }}
          >
            <StatusDot api={api} state="blocked" size={8} />
            <Text
              style={{
                fontSize: 11,
                fontWeight: "700",
                color: tk(theme(), "status-blocked", "#f0a43b"),
              }}
            >
              {`需要你确认 · ${blockedTasks().length}`}
            </Text>
            <Text
              style={{
                flex: 1,
                numberOfLines: 1,
                fontSize: 11,
                color: tk(theme(), "foreground", "#e4eaf2"),
              }}
            >
              {`${blockedTasks()[0].task.id} ${blockedTasks()[0].agent.msg || "等待确认"}`}
            </Text>
            <View
              role="button"
              onPress={() => {
                void focusTerminal(blockedTasks()[0].task.terminal);
              }}
              style={{
                paddingHorizontal: 8,
                paddingVertical: 3,
                borderRadius: 6,
                borderWidth: 1,
                borderColor: tk(theme(), "status-blocked", "#f0a43b"),
                backgroundColor: theme().dark ? "rgb(240 164 59 / 0.12)" : "rgb(240 164 59 / 0.10)",
                ...springTrans(theme(), "snappy", "transform, background-color", 160),
              }}
              hoverStyle={{
                backgroundColor: theme().dark ? "rgb(240 164 59 / 0.22)" : "rgb(240 164 59 / 0.18)",
              }}
              activeStyle={{ transform: "scale(0.95)" }}
            >
              <Text
                style={{
                  fontSize: 10,
                  fontWeight: "600",
                  color: tk(theme(), "status-blocked", "#f0a43b"),
                }}
              >
                去终端 ▸
              </Text>
            </View>
          </View>
        </If>
        <If when={!project()}>
          <View
            style={{
              flex: 1,
              alignItems: "center",
              justifyContent: "center",
              padding: 24,
            }}
          >
            <Text
              style={{
                fontSize: 13,
                color: tk(theme(), "fg-muted", "#7d899d"),
              }}
            >
              请先在左侧选择一个项目
            </Text>
          </View>
        </If>
        <If when={project() && loading() && tasks().length === 0}>
          <View
            style={{
              flex: 1,
              alignItems: "center",
              justifyContent: "center",
              padding: 24,
            }}
          >
            <Text style={{ fontSize: 12, color: tk(theme(), "fg-muted", "#7d899d") }}>
              正在加载 .yard/tasks…
            </Text>
          </View>
        </If>
        <If when={project() && error().length > 0}>
          <View
            style={{
              flex: 1,
              alignItems: "center",
              justifyContent: "center",
              padding: 24,
              gap: 10,
            }}
          >
            <Text style={{ fontSize: 12, color: tk(theme(), "destructive", "#f26b6b") }}>
              {`读取失败：${error()}`}
            </Text>
            <View
              role="button"
              onPress={() => {
                void reload();
              }}
              style={ghostButton(theme())}
              activeStyle={{ transform: "scale(0.97)" }}
            >
              <Text style={{ fontSize: 12, color: tk(theme(), "foreground", "#e4eaf2") }}>
                重试
              </Text>
            </View>
          </View>
        </If>
        <If when={project() && error().length === 0 && !loading() && tasks().length === 0 && archivedTasks().length === 0}>
          <View
            style={{
              flex: 1,
              alignItems: "center",
              justifyContent: "center",
              padding: 24,
            }}
          >
            <View
              style={{
                width: 420,
                maxWidth: "92%",
                borderRadius: 14,
                borderWidth: 1,
                borderColor: theme().glassOn
                  ? theme().dark
                    ? "rgb(255 255 255 / 0.12)"
                    : "rgb(15 23 42 / 0.09)"
                  : tk(theme(), "panel-border", "#2a3344"),
                backgroundColor: tk(theme(), "panel", "#151a24"),
                boxShadow: glassOverlayShadow(theme()),
                padding: 20,
                gap: 12,
                alignItems: "center",
              }}
            >
              <Text
                style={{
                  fontSize: 16,
                  fontWeight: "600",
                  color: tk(theme(), "foreground", "#e4eaf2"),
                }}
              >
                还没有需求
              </Text>
              <Text
                style={{
                  fontSize: 12,
                  lineHeight: 18,
                  textAlign: "center",
                  color: tk(theme(), "fg-muted", "#7d899d"),
                }}
              >
                需求与任务保存在项目根目录的 .yard/tasks/Y-xxx.md，记录提出人、时间、来源、原话与验收清单，可随时派给 Agent 并追踪终端状态。
              </Text>
              <View style={{ flexDirection: "row", gap: 8 }}>
                <View
                  role="button"
                  onPress={openCreate}
                  style={primaryButton(theme())}
                  activeStyle={{ transform: "scale(0.97)" }}
                >
                  <Text style={{ fontSize: 12, fontWeight: "600", color: primaryFg(theme()) }}>
                    + 新建第一个需求
                  </Text>
                </View>
                <View
                  role="button"
                  onPress={() => {
                    void initYard();
                  }}
                  style={ghostButton(theme())}
                  activeStyle={{ transform: "scale(0.97)" }}
                >
                  <Text
                    style={{
                      fontSize: 12,
                      color: tk(theme(), "foreground", "#e4eaf2"),
                    }}
                  >
                    初始化 .yard/
                  </Text>
                </View>
              </View>
            </View>
          </View>
        </If>
        <If when={project() && error().length === 0 && (tasks().length > 0 || archivedTasks().length > 0)}>
          <View style={{ flex: 1, minHeight: 0, position: "relative" }}>
            <View
              style={{
                position: "absolute",
                left: 0,
                right: 0,
                top: 0,
                bottom: 0,
                opacity: viewMode() === "kanban" ? 1 : 0,
                pointerEvents: viewMode() === "kanban" ? "auto" : "none",
                transform: viewMode() === "kanban" ? "translateY(0px)" : "translateY(8px)",
                ...springTrans(theme(), "liquid", "opacity, transform", 260),
              }}
            >
              <Scroll
                horizontal
                style={{ flex: 1 }}
                contentStyle={{
                  flexDirection: "row",
                  alignItems: "flex-start",
                  gap: 10,
                  padding: 12,
                  minWidth: 760,
                  flexGrow: 1,
                }}
              >
                <BoardColumn
                  api={api}
                  status="todo"
                  title="待办"
                  tasks={() => columnTasks("todo")}
                  onOpen={openTask}
                  onStatus={(task, status) => {
                    void changeStatus(task, status);
                  }}
                  onCreate={openCreate}
                />
                <BoardColumn
                  api={api}
                  status="doing"
                  title="进行中"
                  tasks={() => columnTasks("doing")}
                  onOpen={openTask}
                  onStatus={(task, status) => {
                    void changeStatus(task, status);
                  }}
                  onCreate={openCreate}
                />
                <BoardColumn
                  api={api}
                  status="done"
                  title="已完成"
                  tasks={() => columnTasks("done")}
                  onOpen={openTask}
                  onStatus={(task, status) => {
                    void changeStatus(task, status);
                  }}
                  onCreate={openCreate}
                />
              </Scroll>
            </View>
            <View
              style={{
                position: "absolute",
                left: 0,
                right: 0,
                top: 0,
                bottom: 0,
                opacity: viewMode() === "ledger" ? 1 : 0,
                pointerEvents: viewMode() === "ledger" ? "auto" : "none",
                transform: viewMode() === "ledger" ? "translateY(0px)" : "translateY(8px)",
                ...springTrans(theme(), "liquid", "opacity, transform", 260),
              }}
            >
              <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 4 }}>
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingHorizontal: 10,
                    paddingVertical: 4,
                  }}
                >
                  <Text style={{ width: 58, fontSize: 10, color: tk(theme(), "fg-dim", "#586376") }}>
                    ID
                  </Text>
                  <Text style={{ flex: 1, fontSize: 10, color: tk(theme(), "fg-dim", "#586376") }}>
                    标题
                  </Text>
                  <Text style={{ width: 76, fontSize: 10, color: tk(theme(), "fg-dim", "#586376") }}>
                    提出人
                  </Text>
                  <Text style={{ width: 126, fontSize: 10, color: tk(theme(), "fg-dim", "#586376") }}>
                    提出时间
                  </Text>
                  <Text style={{ width: 56, fontSize: 10, color: tk(theme(), "fg-dim", "#586376") }}>
                    来源
                  </Text>
                  <Text style={{ width: 92, fontSize: 10, color: tk(theme(), "fg-dim", "#586376") }}>
                    截止
                  </Text>
                  <Text style={{ width: 40, fontSize: 10, color: tk(theme(), "fg-dim", "#586376") }}>
                    优先级
                  </Text>
                  <Text style={{ width: 64, fontSize: 10, color: tk(theme(), "fg-dim", "#586376") }}>
                    状态
                  </Text>
                  <Text style={{ width: 72, fontSize: 10, color: tk(theme(), "fg-dim", "#586376") }}>
                    Agent
                  </Text>
                </View>
                <If when={ledgerTasks().length === 0}>
                  <Text
                    style={{
                      fontSize: 12,
                      padding: 16,
                      color: tk(theme(), "fg-muted", "#7d899d"),
                    }}
                  >
                    没有匹配的需求
                  </Text>
                </If>
                <Each of={ledgerTasks()} key={(t) => t.id}>
                  {(t) => (
                    <LedgerRow api={api} task={t} onOpen={(id) => openTask(id, false)} />
                  )}
                </Each>
              </Scroll>
            </View>
            <View
              style={{
                position: "absolute",
                left: 0,
                right: 0,
                top: 0,
                bottom: 0,
                opacity: viewMode() === "archive" ? 1 : 0,
                pointerEvents: viewMode() === "archive" ? "auto" : "none",
                transform: viewMode() === "archive" ? "translateY(0px)" : "translateY(8px)",
                ...springTrans(theme(), "liquid", "opacity, transform", 260),
              }}
            >
              <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 4 }}>
                <Text
                  style={{
                    fontSize: 11,
                    paddingHorizontal: 10,
                    paddingBottom: 4,
                    color: tk(theme(), "fg-muted", "#7d899d"),
                  }}
                >
                  {`已归档需求（.yard/archive/）· ${filteredArchive().length}`}
                </Text>
                <If when={filteredArchive().length === 0}>
                  <Text
                    style={{
                      fontSize: 12,
                      padding: 16,
                      color: tk(theme(), "fg-muted", "#7d899d"),
                    }}
                  >
                    暂无已归档需求
                  </Text>
                </If>
                <Each of={filteredArchive()} key={(t) => t.id}>
                  {(t) => (
                    <LedgerRow api={api} task={t} onOpen={(id) => openTask(id, true)} />
                  )}
                </Each>
              </Scroll>
            </View>
          </View>
        </If>
      </View>
      <TaskDrawer
        api={api}
        task={selectedTask}
        archived={selectedArchived}
        open={drawerOpen}
        editing={editing}
        editTitle={editTitle}
        editRequester={editRequester}
        editRequestedAt={editRequestedAt}
        editSource={editSource}
        editPriority={editPriority}
        editDue={editDue}
        editRaw={editRaw}
        newCheck={newCheck}
        newNote={newNote}
        useBranch={useBranch}
        agentPickerOpen={agentPickerOpen}
        agents={agents}
        agentsLoading={agentsLoading}
        agentsError={agentsError}
        busyTask={busyTask}
        onClose={closeDrawer}
        onStartEdit={startEdit}
        onCancelEdit={cancelEdit}
        onSaveEdit={(task) => {
          void saveEdit(task);
        }}
        onAddCheck={(task) => {
          void addCheck(task);
        }}
        onAddNote={(task) => {
          void addNote(task);
        }}
        onToggleCheck={(task, index) => {
          void toggleCheck(task, index);
        }}
        onStatus={(task, status) => {
          void changeStatus(task, status);
        }}
        onOpenMd={(task) => {
          void openMd(task);
        }}
        onArchiveOrRestore={(task) => {
          void archiveOrRestore(task);
        }}
        onFocusTerminal={(address) => {
          void focusTerminal(address);
        }}
        onToggleAgentPicker={() => {
          void toggleAgentPicker();
        }}
        onDispatch={(task, cli) => {
          void dispatch(task, cli);
        }}
      />
      <QuickCreateModal
        api={api}
        open={createOpen}
        title={formTitle}
        requester={formRequester}
        requestedAt={formRequestedAt}
        source={formSource}
        priority={formPriority}
        due={formDue}
        raw={formRaw}
        acceptance={formAcceptance}
        requesters={requesters}
        saving={saving}
        onClose={closeCreate}
        onSubmit={() => {
          void submitCreate();
        }}
      />
    </View>
  );
}

export default function activate(api: YardApi) {
  api.registerPanel(EXT_ID, PANEL_ID, "Yard", () => <YardView api={api} />);
  const commandId = `${EXT_ID}.open`;
  const captureId = `${EXT_ID}.capture`;
  api.registerCommand(commandId, "Yard: 打开需求看板", () => {
    api.openPanel(EXT_ID, PANEL_ID);
  });
  api.registerCommand(captureId, "Yard: 选区/剪贴板记需求", () => {
    void api
      .captureText()
      .then((text) => {
        api.openPanel(EXT_ID, PANEL_ID);
        pendingCapture.update((prev) => ({ rev: prev.rev + 1, text: (text ?? "").trim() }));
      })
      .catch((e) => {
        api.notify(`读取选区失败：${e instanceof Error ? e.message : String(e)}`);
      });
  });
  return () => {
    api.unregisterPanel(EXT_ID, PANEL_ID);
    api.unregisterCommand(commandId);
    api.unregisterCommand(captureId);
  };
}
