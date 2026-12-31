// Thin outer shell: mounts the Rust workbench inside `<Window id="main">` and
// hosts verified `.nshpkg` extensions in the active extension pane slot.
import { mount, platform, signal, View, type JSX } from "nsh";
import { Window } from "nsh/desktop";
import { Extensions } from "nsh/extensions";
import { App, YardHost } from "neo-yard";
import type { YardAgentStatus, YardApi, YardTheme } from "./yard-api";

const activeProjectAcc = await YardHost.activeProject();
const activeExtSlotAcc = await YardHost.activeExtSlot();
const themeAcc = await YardHost.theme();
const agentStatusesAcc = await YardHost.agentStatuses();

type PanelEntry = {
  extId: string;
  panelId: string;
  title: string;
  render: () => JSX.Element;
};

type CommandEntry = {
  id: string;
  title: string;
  run: () => void;
  callback: () => void;
};

const panelMap = new Map<string, PanelEntry>();
const commandMap = new Map<string, CommandEntry>();
const disabledExts = new Set<string>();
const installedIds = new Set<string>(Extensions.list().map((e) => e.id));
const panelsRev = signal(0);

function panelKey(extId: string, panelId: string): string {
  return `${extId}::${panelId}`;
}

function ownerOfCommand(id: string): string {
  for (const extId of installedIds) {
    if (id === extId || id.startsWith(extId + ".")) return extId;
  }
  return "";
}

function syncExtensions(): void {
  const list = Extensions.list().map((e) => {
    installedIds.add(e.id);
    return {
      id: e.id,
      version: e.version,
      build: e.build,
      api: e.api,
      state: disabledExts.has(e.id) ? "disabled" : e.state,
    };
  });
  YardHost.syncExtensions(list);
}

function registerPanelInternal(extId: string, panelId: string, title: string, render: () => JSX.Element): void {
  panelMap.set(panelKey(extId, panelId), { extId, panelId, title, render });
  panelsRev.update((n) => n + 1);
  if (!disabledExts.has(extId)) {
    YardHost.registerPanel(extId, panelId, title);
  }
}

function unregisterPanelInternal(extId: string, panelId: string): void {
  const key = panelKey(extId, panelId);
  if (panelMap.delete(key)) {
    panelsRev.update((n) => n + 1);
  }
  YardHost.unregisterPanel(extId, panelId);
}

function registerCommandInternal(id: string, title: string, run: () => void): void {
  const callback = () => {
    commandMap.get(id)?.run();
  };
  commandMap.set(id, { id, title, run, callback });
  const owner = ownerOfCommand(id);
  if (!owner || !disabledExts.has(owner)) {
    YardHost.registerCommand(id, title, callback);
  }
}

function unregisterCommandInternal(id: string): void {
  commandMap.delete(id);
  YardHost.unregisterCommand(id);
}

function disableExtension(id: string): void {
  if (disabledExts.has(id)) return;
  disabledExts.add(id);
  for (const p of panelMap.values()) {
    if (p.extId === id) YardHost.unregisterPanel(id, p.panelId);
  }
  for (const c of commandMap.values()) {
    if (ownerOfCommand(c.id) === id) YardHost.unregisterCommand(c.id);
  }
  syncExtensions();
}

function enableExtension(id: string): void {
  if (!disabledExts.delete(id)) return;
  for (const p of panelMap.values()) {
    if (p.extId === id) YardHost.registerPanel(id, p.panelId, p.title);
  }
  for (const c of commandMap.values()) {
    if (ownerOfCommand(c.id) === id) YardHost.registerCommand(c.id, c.title, c.callback);
  }
  syncExtensions();
}

async function uninstallExtension(id: string): Promise<void> {
  try {
    await Extensions.uninstall(id);
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    YardHost.notify(`卸载扩展失败: ${msg}`);
    return;
  }
  for (const [key, p] of Array.from(panelMap.entries())) {
    if (p.extId === id) {
      panelMap.delete(key);
      YardHost.unregisterPanel(id, p.panelId);
    }
  }
  for (const [cid, c] of Array.from(commandMap.entries())) {
    if (ownerOfCommand(cid) === id) {
      commandMap.delete(cid);
      YardHost.unregisterCommand(cid);
    }
  }
  disabledExts.delete(id);
  installedIds.delete(id);
  panelsRev.update((n) => n + 1);
  syncExtensions();
}

function handleExtensionAction(action: string): void {
  const sep = action.indexOf(":");
  if (sep < 0) return;
  const kind = action.slice(0, sep);
  const id = action.slice(sep + 1);
  if (kind === "disable") {
    disableExtension(id);
  } else if (kind === "enable") {
    enableExtension(id);
  } else if (kind === "uninstall") {
    void uninstallExtension(id);
  }
}

const api: YardApi = {
  activeProject: () => activeProjectAcc(),
  theme: () => themeAcc() as unknown as YardTheme,
  agentStatuses: () => {
    const out: Record<string, YardAgentStatus> = {};
    for (const entry of agentStatusesAcc()) {
      out[entry.address] = {
        state: entry.state as YardAgentStatus["state"],
        msg: entry.msg,
      };
    }
    return out;
  },
  listDir: (projectId, relPath) => YardHost.listDir(projectId, relPath),
  readText: (projectId, relPath) => YardHost.readText(projectId, relPath),
  writeText: (projectId, relPath, content) => YardHost.writeText(projectId, relPath, content),
  deleteFile: (projectId, relPath) => YardHost.deleteFile(projectId, relPath),
  ensureGitBranch: (projectId, branchName) => YardHost.ensureGitBranch(projectId, branchName),
  captureText: () => YardHost.captureText(),
  openFile: (projectId, relPath) => YardHost.openFile(projectId, relPath),
  listInstalledAgents: (projectId) => YardHost.listInstalledAgents(projectId),
  launchAgent: async (projectId, cliKey, title, prompt) => {
    const res = await YardHost.launchAgent(projectId, cliKey, title, prompt);
    return { tabId: res.tabId, terminalAddress: res.terminalAddress ?? null };
  },
  focusTerminal: (address) => YardHost.focusTerminal(address),
  notify: (msg) => {
    YardHost.notify(msg);
  },
  clipboardWrite: (text) => YardHost.clipboardWrite(text),
  registerPanel: (extId, panelId, title, render) => registerPanelInternal(extId, panelId, title, render),
  unregisterPanel: (extId, panelId) => unregisterPanelInternal(extId, panelId),
  openPanel: (extId, panelId) => {
    YardHost.openPanel(extId, panelId);
  },
  registerCommand: (id, title, run) => registerCommandInternal(id, title, run),
  unregisterCommand: (id) => unregisterCommandInternal(id),
};

YardHost.setExtensionActionHandler(handleExtensionAction);
await Extensions.activate(api);
syncExtensions();

function activePanel(): PanelEntry | null {
  const slot = activeExtSlotAcc();
  if (!slot) return null;
  panelsRev();
  return panelMap.get(panelKey(slot.extId, slot.panelId)) ?? null;
}

function slotVisible(): boolean {
  const slot = activeExtSlotAcc();
  if (!slot || slot.occluded) return false;
  panelsRev();
  return panelMap.has(panelKey(slot.extId, slot.panelId));
}

function ExtensionSlot() {
  return (
    <View
      style={{
        position: "absolute",
        left: activeExtSlotAcc()?.x ?? 0,
        top: activeExtSlotAcc()?.y ?? 0,
        width: activeExtSlotAcc()?.width ?? 0,
        height: activeExtSlotAcc()?.height ?? 0,
        overflow: "hidden",
        zIndex: 40,
        display: slotVisible() ? "flex" : "none",
        opacity: slotVisible() ? 1 : 0,
        pointerEvents: slotVisible() ? "auto" : "none",
      }}
    >
      <If when={activePanel()}>{(p) => p().render()}</If>
    </View>
  );
}

mount(() => (
  <Window
    id="main"
    title="Yard"
    frame={platform.os === "macos" ? "default" : "none"}
    minSize={{ width: 680, height: 420 }}
    defaultSize={{ width: 1280, height: 800 }}
    defaultPosition="center"
    transparent={platform.os === "macos" && themeAcc().glassOn}
    backdrop={themeAcc().glassOn && platform.os === "windows" ? "sidebar" : "none"}
  >
    <View style={{ flex: 1, position: "relative" }}>
      <App />
      <ExtensionSlot />
    </View>
  </Window>
));
