// Strict frontmatter + 3-section markdown codec for `.yard/tasks/Y-xxx.md`.
// Core fields (8): id, title, status, priority, requester, requested_at,
// source, terminal. Unknown frontmatter fields are preserved on write.

export type TaskStatus = "todo" | "doing" | "done";
export type TaskPriority = "p0" | "p1" | "p2";

export const TASK_STATUSES: readonly TaskStatus[] = ["todo", "doing", "done"];
export const TASK_PRIORITIES: readonly TaskPriority[] = ["p0", "p1", "p2"];
export const TASK_SOURCES: readonly string[] = ["微信群", "飞书", "会议", "Issue", "口头", "自提"];

export const CORE_FIELDS: readonly string[] = [
  "id",
  "title",
  "status",
  "priority",
  "requester",
  "requested_at",
  "source",
  "terminal",
];

export interface ChecklistItem {
  /** Zero-based index among checklist lines in the `验收` section. */
  index: number;
  text: string;
  checked: boolean;
}

export interface YardTask {
  id: string;
  title: string;
  status: TaskStatus;
  priority: TaskPriority;
  requester: string;
  requested_at: string;
  source: string;
  terminal: string;
  /** Unknown frontmatter fields preserved verbatim on write. */
  extra: Record<string, string>;
  /** `## 原话` section body. */
  raw: string;
  /** `## 验收` section body (raw markdown, checklist lines included). */
  acceptance: string;
  /** `## 记录` section body. */
  notes: string;
}

function oneLine(value: string): string {
  return String(value ?? "").replace(/\r\n?/g, "\n").replace(/\n+/g, " ").trim();
}

function trimSection(lines: string[]): string {
  let start = 0;
  let end = lines.length;
  while (start < end && lines[start].trim() === "") start++;
  while (end > start && lines[end - 1].trim() === "") end--;
  return lines.slice(start, end).join("\n");
}

function parseSections(body: string): { raw: string; acceptance: string; notes: string } {
  const buckets: Record<"raw" | "acceptance" | "notes", string[]> = {
    raw: [],
    acceptance: [],
    notes: [],
  };
  let current: "raw" | "acceptance" | "notes" | null = null;
  for (const line of body.split("\n")) {
    const heading = line.match(/^##\s+(原话|验收|记录)\s*$/);
    if (heading) {
      current = heading[1] === "原话" ? "raw" : heading[1] === "验收" ? "acceptance" : "notes";
      continue;
    }
    if (current) buckets[current].push(line);
  }
  return {
    raw: trimSection(buckets.raw),
    acceptance: trimSection(buckets.acceptance),
    notes: trimSection(buckets.notes),
  };
}

/** Parses a task markdown file. `fallbackId` is used when frontmatter has no `id`. */
export function parseTask(content: string, fallbackId = "Y-000"): YardTask {
  let text = String(content ?? "").replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n");
  const fields: Record<string, string> = {};
  let body = text;

  if (text.startsWith("---\n")) {
    const rest = text.slice(4);
    const lines = rest.split("\n");
    let close = -1;
    for (let i = 0; i < lines.length; i++) {
      if (lines[i].trim() === "---") {
        close = i;
        break;
      }
    }
    if (close >= 0) {
      for (let i = 0; i < close; i++) {
        const line = lines[i];
        if (line.trim() === "" || line.trimStart().startsWith("#")) continue;
        const colon = line.indexOf(":");
        if (colon <= 0) continue;
        const key = line.slice(0, colon).trim();
        if (!key) continue;
        fields[key] = line.slice(colon + 1).trim();
      }
      body = lines.slice(close + 1).join("\n");
    }
  }

  const status = fields.status === "doing" || fields.status === "done" ? fields.status : "todo";
  const priority =
    fields.priority === "p0" || fields.priority === "p1" || fields.priority === "p2"
      ? fields.priority
      : "p2";
  const extra: Record<string, string> = {};
  for (const [key, value] of Object.entries(fields)) {
    if (!CORE_FIELDS.includes(key)) extra[key] = value;
  }
  const sections = parseSections(body);
  return {
    id: fields.id?.trim() || fallbackId,
    title: fields.title ?? "",
    status,
    priority,
    requester: fields.requester ?? "",
    requested_at: fields.requested_at ?? "",
    source: fields.source ?? "",
    terminal: fields.terminal ?? "",
    extra,
    raw: sections.raw,
    acceptance: sections.acceptance,
    notes: sections.notes,
  };
}

/** Serializes a task back to canonical markdown (core fields first, then unknown fields). */
export function serializeTask(task: YardTask): string {
  const out: string[] = ["---"];
  out.push(`id: ${oneLine(task.id)}`);
  out.push(`title: ${oneLine(task.title)}`);
  out.push(`status: ${task.status}`);
  out.push(`priority: ${task.priority}`);
  out.push(`requester: ${oneLine(task.requester)}`);
  out.push(`requested_at: ${oneLine(task.requested_at)}`);
  out.push(`source: ${oneLine(task.source)}`);
  out.push(`terminal: ${oneLine(task.terminal)}`);
  for (const [key, value] of Object.entries(task.extra ?? {})) {
    if (CORE_FIELDS.includes(key)) continue;
    const cleanKey = oneLine(key).replace(/:/g, "");
    if (!cleanKey) continue;
    out.push(`${cleanKey}: ${oneLine(value)}`);
  }
  out.push("---", "");
  out.push("## 原话");
  if (task.raw) out.push(task.raw.replace(/\r\n?/g, "\n"));
  out.push("");
  out.push("## 验收");
  if (task.acceptance) out.push(task.acceptance.replace(/\r\n?/g, "\n"));
  out.push("");
  out.push("## 记录");
  if (task.notes) out.push(task.notes.replace(/\r\n?/g, "\n"));
  return out.join("\n").replace(/\n+$/, "") + "\n";
}

/** Parses checklist lines (`- [ ]` / `- [x]`) from the `验收` section body. */
export function parseChecklist(acceptance: string): ChecklistItem[] {
  const items: ChecklistItem[] = [];
  let index = 0;
  for (const line of String(acceptance ?? "").split(/\r?\n/)) {
    const m = line.match(/^\s*[-*]\s+\[([ xX])\]\s*(.*)$/);
    if (!m) continue;
    items.push({ index: index++, text: m[2], checked: m[1].toLowerCase() === "x" });
  }
  return items;
}

/** Toggles the checkbox of the `index`-th checklist line, leaving other lines untouched. */
export function toggleChecklistItem(acceptance: string, index: number): string {
  const lines = String(acceptance ?? "").split(/\r?\n/);
  let count = 0;
  const out = lines.map((line) => {
    const m = line.match(/^(\s*[-*]\s+\[)([ xX])(\]\s*)(.*)$/);
    if (!m) return line;
    const current = count++;
    if (current !== index) return line;
    const next = m[2].toLowerCase() === "x" ? " " : "x";
    return `${m[1]}${next}${m[3]}${m[4]}`;
  });
  return out.join("\n");
}

export function checklistProgress(task: YardTask): { done: number; total: number } {
  const items = parseChecklist(task.acceptance);
  let done = 0;
  for (const item of items) if (item.checked) done++;
  return { done, total: items.length };
}

export function toggleTaskChecklist(task: YardTask, index: number): YardTask {
  return { ...task, acceptance: toggleChecklistItem(task.acceptance, index) };
}

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

/** Local timestamp formatted as `YYYY-MM-DD HH:mm`. */
export function formatStamp(date: Date = new Date()): string {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(
    date.getHours(),
  )}:${pad2(date.getMinutes())}`;
}

/** Appends one `- <stamp> <entry>` line to the `记录` section. */
export function appendTimeline(notes: string, entry: string, stamp: string = formatStamp()): string {
  const line = `- ${stamp} ${entry}`;
  const base = String(notes ?? "").replace(/\s+$/, "");
  return base ? `${base}\n${line}` : line;
}

export function appendTaskTimeline(task: YardTask, entry: string, stamp?: string): YardTask {
  return { ...task, notes: appendTimeline(task.notes, entry, stamp) };
}

/** Appends one `- [ ] <text>` line to the `验收` section body. */
export function appendChecklistItem(acceptance: string, text: string): string {
  const clean = text.replace(/\r\n?/g, "\n").replace(/\n+/g, " ").trim();
  if (!clean) return acceptance;
  const line = `- [ ] ${clean}`;
  const base = String(acceptance ?? "").replace(/\s+$/, "");
  return base ? `${base}\n${line}` : line;
}

export function appendTaskChecklist(task: YardTask, text: string): YardTask {
  return { ...task, acceptance: appendChecklistItem(task.acceptance, text) };
}

/** Local calendar date formatted as `YYYY-MM-DD`. */
export function formatDate(date: Date = new Date()): string {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

export type DueState = "none" | "normal" | "soon" | "overdue";

/** Reads optional `due` (`YYYY-MM-DD`) stored in preserved `extra` metadata. */
export function taskDue(task: YardTask): string {
  return (task.extra?.due ?? "").trim();
}

/** Returns a copy of `task` with `extra.due` updated (deleted when blank). */
export function withTaskDue(task: YardTask, due: string): YardTask {
  const clean = due.trim();
  const extra = { ...(task.extra ?? {}) };
  if (clean) {
    extra.due = clean;
  } else {
    delete extra.due;
  }
  return { ...task, extra };
}

/** Classifies a task's due date relative to `today` (`YYYY-MM-DD`). */
export function dueState(due: string, status: TaskStatus, today: string = formatDate()): DueState {
  const clean = due.trim();
  if (!clean || status === "done") return "none";
  const mDue = clean.match(/^(\d{4})-(\d{2})-(\d{2})$/);
  const mNow = today.match(/^(\d{4})-(\d{2})-(\d{2})$/);
  if (!mDue || !mNow) return "normal";
  const dueUtc = Date.UTC(Number(mDue[1]), Number(mDue[2]) - 1, Number(mDue[3]));
  const nowUtc = Date.UTC(Number(mNow[1]), Number(mNow[2]) - 1, Number(mNow[3]));
  const diffDays = Math.round((dueUtc - nowUtc) / 86_400_000);
  if (diffDays < 0) return "overdue";
  if (diffDays <= 2) return "soon";
  return "normal";
}

/** Safe lowercase git branch suggestion for a task (`feat/y-001`). */
export function branchSlugForTask(task: YardTask): string {
  const slug = task.id
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return `feat/${slug || "task"}`;
}
