// Data access + pure helpers for `.yard/tasks/Y-xxx.md` and `.yard/archive/Y-xxx.md`.

import {
  appendTaskChecklist,
  appendTaskTimeline,
  appendTimeline,
  checklistProgress,
  formatStamp,
  parseChecklist,
  parseTask,
  serializeTask,
  toggleTaskChecklist,
  withTaskDue,
  taskDue,
  type TaskPriority,
  type TaskStatus,
  type YardTask,
} from "./frontmatter";

export const YARD_DIR = ".yard";
export const TASKS_DIR = ".yard/tasks";
export const ARCHIVE_DIR = ".yard/archive";

export interface YardHostIo {
  listDir(projectId: string, relPath: string): Promise<string[]>;
  readText(projectId: string, relPath: string): Promise<string>;
  writeText(projectId: string, relPath: string, content: string): Promise<void>;
  deleteFile(projectId: string, relPath: string): Promise<void>;
}

export interface YardAgentLaunchResult {
  tabId: string;
  terminalAddress: string | null;
}

export interface CreateTaskInput {
  title: string;
  requester: string;
  requested_at: string;
  source: string;
  priority: TaskPriority;
  due?: string;
  raw: string;
  acceptanceLines: string[];
}

export interface UpdateTaskPatch {
  title: string;
  requester: string;
  requested_at: string;
  source: string;
  priority: TaskPriority;
  due: string;
  raw: string;
}

export interface TaskFilter {
  query?: string;
  priority?: "all" | TaskPriority;
  requester?: "all" | string;
}

const TASK_FILE_RE = /^Y-(\d+)\.md$/i;

export function taskRelPath(id: string): string {
  return `${TASKS_DIR}/${id}.md`;
}

export function archiveRelPath(id: string): string {
  return `${ARCHIVE_DIR}/${id}.md`;
}

export function idFromFileName(name: string): string {
  return name.replace(/\.md$/i, "");
}

/** Next auto-increment id from existing `.yard/tasks` and `.yard/archive` file names. */
export function nextTaskId(fileNames: string[]): string {
  let max = 0;
  for (const name of fileNames) {
    const m = name.match(TASK_FILE_RE);
    if (!m) continue;
    const n = Number.parseInt(m[1], 10);
    if (Number.isFinite(n) && n > max) max = n;
  }
  return `Y-${String(max + 1).padStart(3, "0")}`;
}

export function createTaskFromInput(
  id: string,
  input: CreateTaskInput,
  stamp: string = formatStamp(),
): YardTask {
  const requester = input.requester.trim();
  const source = input.source.trim() || "自提";
  const requestedAt = input.requested_at.trim() || stamp;
  const acceptance = input.acceptanceLines
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
    .map((line) => `- [ ] ${line}`)
    .join("\n");
  const notes = appendTimeline("", `创建（${requester || "未填写"} · ${source}）`, stamp);
  const base: YardTask = {
    id,
    title: input.title.trim(),
    status: "todo",
    priority: input.priority,
    requester,
    requested_at: requestedAt,
    source,
    terminal: "",
    extra: {},
    raw: input.raw.trim(),
    acceptance,
    notes,
  };
  return withTaskDue(base, input.due ?? "");
}

export function sortByRequestedDesc(tasks: YardTask[]): YardTask[] {
  return [...tasks].sort((a, b) => {
    const byTime = b.requested_at.localeCompare(a.requested_at);
    if (byTime !== 0) return byTime;
    return b.id.localeCompare(a.id);
  });
}

async function loadDirTasks(io: YardHostIo, projectId: string, dir: string): Promise<YardTask[]> {
  const names = await io.listDir(projectId, dir);
  const files = names.filter((name) => /\.md$/i.test(name)).sort((a, b) => a.localeCompare(b));
  const tasks: YardTask[] = [];
  for (const name of files) {
    const content = await io.readText(projectId, `${dir}/${name}`);
    tasks.push(parseTask(content, idFromFileName(name)));
  }
  return sortByRequestedDesc(tasks);
}

/** Loads all active `.yard/tasks/Y-*.md` files, newest requested first. */
export async function loadTasks(io: YardHostIo, projectId: string): Promise<YardTask[]> {
  return loadDirTasks(io, projectId, TASKS_DIR);
}

/** Loads all archived `.yard/archive/Y-*.md` files, newest requested first. */
export async function loadArchivedTasks(io: YardHostIo, projectId: string): Promise<YardTask[]> {
  return loadDirTasks(io, projectId, ARCHIVE_DIR);
}

export async function saveTask(
  io: YardHostIo,
  projectId: string,
  task: YardTask,
  archived = false,
): Promise<void> {
  const path = archived ? archiveRelPath(task.id) : taskRelPath(task.id);
  await io.writeText(projectId, path, serializeTask(task));
}

export async function createTask(
  io: YardHostIo,
  projectId: string,
  input: CreateTaskInput,
): Promise<YardTask> {
  const [activeNames, archivedNames] = await Promise.all([
    io.listDir(projectId, TASKS_DIR),
    io.listDir(projectId, ARCHIVE_DIR).catch(() => [] as string[]),
  ]);
  const id = nextTaskId([...activeNames, ...archivedNames]);
  const task = createTaskFromInput(id, input);
  await saveTask(io, projectId, task);
  return task;
}

export async function setTaskStatus(
  io: YardHostIo,
  projectId: string,
  task: YardTask,
  status: TaskStatus,
  stamp?: string,
): Promise<YardTask> {
  if (task.status === status) return task;
  const entry =
    task.status === "done"
      ? `重开：${task.status} → ${status}`
      : `状态：${task.status} → ${status}`;
  const updated = appendTaskTimeline({ ...task, status }, entry, stamp);
  await saveTask(io, projectId, updated);
  return updated;
}

export async function toggleTaskAcceptance(
  io: YardHostIo,
  projectId: string,
  task: YardTask,
  index: number,
  archived = false,
): Promise<YardTask> {
  const updated = toggleTaskChecklist(task, index);
  await saveTask(io, projectId, updated, archived);
  return updated;
}

export async function addTaskChecklistItem(
  io: YardHostIo,
  projectId: string,
  task: YardTask,
  text: string,
  archived = false,
): Promise<YardTask> {
  const clean = text.trim();
  if (!clean) return task;
  const updated = appendTaskChecklist(task, clean);
  await saveTask(io, projectId, updated, archived);
  return updated;
}

export async function addTaskNote(
  io: YardHostIo,
  projectId: string,
  task: YardTask,
  entry: string,
  archived = false,
  stamp?: string,
): Promise<YardTask> {
  const clean = entry.trim();
  if (!clean) return task;
  const updated = appendTaskTimeline(task, clean, stamp);
  await saveTask(io, projectId, updated, archived);
  return updated;
}

export async function updateTaskFields(
  io: YardHostIo,
  projectId: string,
  task: YardTask,
  patch: UpdateTaskPatch,
  archived = false,
  stamp?: string,
): Promise<YardTask> {
  const nextBase = withTaskDue(
    {
      ...task,
      title: patch.title.trim() || task.title,
      requester: patch.requester.trim(),
      requested_at: patch.requested_at.trim() || task.requested_at,
      source: patch.source.trim() || "自提",
      priority: patch.priority,
      raw: patch.raw.trim(),
    },
    patch.due,
  );
  const changed =
    nextBase.title !== task.title ||
    nextBase.requester !== task.requester ||
    nextBase.requested_at !== task.requested_at ||
    nextBase.source !== task.source ||
    nextBase.priority !== task.priority ||
    taskDue(nextBase) !== taskDue(task) ||
    nextBase.raw !== task.raw;
  if (!changed) return task;
  const updated = appendTaskTimeline(nextBase, "更新需求信息", stamp);
  await saveTask(io, projectId, updated, archived);
  return updated;
}

export async function archiveTask(
  io: YardHostIo,
  projectId: string,
  task: YardTask,
  stamp?: string,
): Promise<YardTask> {
  const archived = appendTaskTimeline(task, "归档", stamp);
  await io.writeText(projectId, archiveRelPath(task.id), serializeTask(archived));
  await io.deleteFile(projectId, taskRelPath(task.id));
  return archived;
}

export async function restoreTask(
  io: YardHostIo,
  projectId: string,
  task: YardTask,
  stamp?: string,
): Promise<YardTask> {
  const restored = appendTaskTimeline(task, "从归档恢复", stamp);
  await io.writeText(projectId, taskRelPath(task.id), serializeTask(restored));
  await io.deleteFile(projectId, archiveRelPath(task.id));
  return restored;
}

export function promptForTask(task: YardTask, relPath: string = taskRelPath(task.id)): string {
  const items = parseChecklist(task.acceptance);
  const due = taskDue(task);
  const lines = [
    `请处理需求 ${task.id}：${task.title}`,
    `需求文件：${relPath}`,
    due ? `截止日期：${due}` : "",
    task.raw ? `原话：${task.raw}` : "",
    items.length
      ? `验收标准：\n${items.map((i) => `- [${i.checked ? "x" : " "}] ${i.text}`).join("\n")}`
      : "验收标准：按需求文件中的约定完成。",
    `完成后请更新 ${relPath} 的 status 与「记录」段。`,
  ].filter((line) => line.length > 0);
  return lines.join("\n");
}

export async function dispatchTask(
  io: YardHostIo,
  launchAgent: (
    projectId: string,
    cliKey: string,
    title: string,
    prompt: string,
  ) => Promise<YardAgentLaunchResult>,
  projectId: string,
  task: YardTask,
  cli: { key: string; name: string },
  opts?: {
    branchName?: string;
    ensureBranch?: (projectId: string, branchName: string) => Promise<void>;
  },
): Promise<{ task: YardTask; launch: YardAgentLaunchResult }> {
  let branchNote = "";
  if (opts?.branchName && opts.ensureBranch) {
    await opts.ensureBranch(projectId, opts.branchName);
    branchNote = `，分支 ${opts.branchName}`;
  }
  const relPath = taskRelPath(task.id);
  const prompt = promptForTask(task, relPath);
  const launch = await launchAgent(projectId, cli.key, `Yard ${task.id}`, prompt);
  const addr = launch.terminalAddress ?? task.terminal;
  const entry = `派给 ${cli.name}（终端 ${launch.terminalAddress ?? "启动中"}${branchNote}）`;
  const updated = appendTaskTimeline(
    { ...task, status: "doing", terminal: addr },
    entry,
  );
  await saveTask(io, projectId, updated);
  return { task: updated, launch };
}

export function formatMarkdownSummary(tasks: YardTask[], heading = "Yard 需求摘要"): string {
  const statusName = (s: TaskStatus) =>
    s === "todo" ? "待办" : s === "doing" ? "进行中" : "已完成";
  const lines: string[] = [`## ${heading}（共 ${tasks.length} 条）`, ""];
  for (const status of ["doing", "todo", "done"] as const) {
    const group = tasks.filter((t) => t.status === status);
    if (group.length === 0) continue;
    lines.push(`### ${statusName(status)}（${group.length}）`);
    for (const t of group) {
      const { done, total } = checklistProgress(t);
      const due = taskDue(t);
      const meta = [
        t.priority.toUpperCase(),
        t.requester ? `提出：${t.requester}` : "",
        t.requested_at || "",
        t.source || "",
        due ? `截止：${due}` : "",
        total > 0 ? `验收 ${done}/${total}` : "",
      ]
        .filter(Boolean)
        .join(" · ");
      lines.push(`- **${t.id}** ${t.title || "（未命名需求）"} — ${meta}`);
    }
    lines.push("");
  }
  return lines.join("\n").trimEnd() + "\n";
}

export function filterTasks(tasks: YardTask[], filter: TaskFilter): YardTask[] {
  const q = (filter.query ?? "").trim().toLowerCase();
  const priority = filter.priority ?? "all";
  const requester = filter.requester ?? "all";
  return tasks.filter((t) => {
    if (priority !== "all" && t.priority !== priority) return false;
    if (requester !== "all" && t.requester !== requester) return false;
    if (!q) return true;
    return (
      t.id.toLowerCase().includes(q) ||
      t.title.toLowerCase().includes(q) ||
      t.requester.toLowerCase().includes(q) ||
      t.raw.toLowerCase().includes(q)
    );
  });
}

export function collectRequesters(tasks: YardTask[]): string[] {
  const seen = new Set<string>();
  for (const t of tasks) {
    const r = t.requester.trim();
    if (r) seen.add(r);
  }
  return Array.from(seen).sort((a, b) => a.localeCompare(b, "zh"));
}

export function taskProgressLabel(task: YardTask): string {
  const { done, total } = checklistProgress(task);
  return total > 0 ? `${done}/${total}` : "0/0";
}

export function replaceTask(tasks: YardTask[], updated: YardTask): YardTask[] {
  return sortByRequestedDesc(tasks.map((t) => (t.id === updated.id ? updated : t)));
}
