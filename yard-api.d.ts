// Types of the host API Neo Yard passes to verified `.nshpkg` extensions
// (`Extensions.activate(api)`). Extensions use `import type` only; the API
// object is handed over at run time by `App.tsx`.

import type { JSX } from "nsh";

/** Active project context (`api.activeProject()`). */
export interface YardProject {
  id: string;
  name: string;
  code: string;
  cwd: string;
  hostId: string;
  isRemote: boolean;
}

/** Geometry and identity of the active extension pane (`YardHost.activeExtSlot()`). */
export interface YardExtSlot {
  tabId: string;
  extId: string;
  panelId: string;
  projectId: string;
  x: number;
  y: number;
  width: number;
  height: number;
  occluded: boolean;
}

/** Current appearance, motion mode and color tokens (`api.theme()`). */
export interface YardTheme {
  dark: boolean;
  glassOn: boolean;
  motionMode: "fluid" | "snappy" | "off";
  tokens: Record<string, string>;
}

/** Live status of one Agent terminal (`api.agentStatuses()`). */
export interface YardAgentStatus {
  state: "blocked" | "working" | "done" | "idle" | "error";
  msg: string;
}

/** One Agent CLI installed on the project host. */
export interface YardAgentCli {
  key: string;
  name: string;
  icon: string;
  tile: string;
  color: string;
  run: string[];
  installed: boolean;
}

/** Result of launching an Agent terminal. */
export interface YardAgentLaunch {
  tabId: string;
  terminalAddress: string | null;
}

/** Host API handed to an extension's default `activate(api)` export. */
export interface YardApi {
  /** Active project context, reactive. */
  activeProject(): YardProject | null;
  /** Theme, glass material, motion mode and color tokens, reactive. */
  theme(): YardTheme;
  /** Agent terminal statuses keyed by `hc` address, reactive. */
  agentStatuses(): Record<string, YardAgentStatus>;
  /** Lists direct child names of a `.yard/` directory on the project host. */
  listDir(projectId: string, relPath: string): Promise<string[]>;
  /** Reads a UTF-8 text file inside `.yard/`. */
  readText(projectId: string, relPath: string): Promise<string>;
  /** Atomically writes a UTF-8 text file inside `.yard/` (creates parents). */
  writeText(projectId: string, relPath: string, content: string): Promise<void>;
  /** Deletes a file strictly inside `.yard/` on the project host. */
  deleteFile(projectId: string, relPath: string): Promise<void>;
  /** Creates or checks out a git branch on the project host. */
  ensureGitBranch(projectId: string, branchName: string): Promise<void>;
  /** Returns active terminal selection if present, else system clipboard text. */
  captureText(): Promise<string>;
  /** Opens a `.yard/` file in an Editor tab. */
  openFile(projectId: string, relPath: string): Promise<void>;
  /** Probes Agent CLIs installed on the project host. */
  listInstalledAgents(projectId: string): Promise<YardAgentCli[]>;
  /** Launches an Agent CLI in a terminal tab and sends `prompt` as its first input. */
  launchAgent(projectId: string, cliKey: string, title: string, prompt: string): Promise<YardAgentLaunch>;
  /** Focuses the terminal tab bound to `address`. */
  focusTerminal(address: string): Promise<void>;
  /** Shows a status-bar flash and toast notification. */
  notify(msg: string): void;
  /** Writes text to the system clipboard. */
  clipboardWrite(text: string): Promise<void>;
  /** Registers a command in the `Ctrl+K` command palette. */
  registerCommand(id: string, title: string, run: () => void): void;
  /** Removes a command from the command palette. */
  unregisterCommand(id: string): void;
  /** Registers a panel for the `+` menu and Settings; `render` draws the panel. */
  registerPanel(extId: string, panelId: string, title: string, render: () => JSX.Element): void;
  /** Removes a registered panel and closes its tabs. */
  unregisterPanel(extId: string, panelId: string): void;
  /** Opens a registered panel in a flat tab. */
  openPanel(extId: string, panelId: string): void;
}
