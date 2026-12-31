import { describe, expect, test } from "bun:test";
import { parseTask } from "../frontmatter";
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
  nextTaskId,
  promptForTask,
  replaceTask,
  restoreTask,
  setTaskStatus,
  taskRelPath,
  toggleTaskAcceptance,
  updateTaskFields,
  type YardHostIo,
} from "../store";

function memIo(files: Map<string, string>): YardHostIo {
  const listDirPrefix = (prefix: string): string[] =>
    Array.from(files.keys())
      .filter((k) => k.startsWith(`${prefix}/`))
      .map((k) => k.slice(prefix.length + 1))
      .filter((name) => !name.includes("/"));

  return {
    async listDir(_projectId: string, relPath: string): Promise<string[]> {
      if (relPath === ".yard/tasks" || relPath === ".yard/archive") {
        return listDirPrefix(relPath);
      }
      if (relPath === ".yard") return ["tasks", "archive"];
      return [];
    },
    async readText(_projectId: string, relPath: string): Promise<string> {
      const value = files.get(relPath);
      if (value === undefined) throw new Error(`not found: ${relPath}`);
      return value;
    },
    async writeText(_projectId: string, relPath: string, content: string): Promise<void> {
      files.set(relPath, content);
    },
    async deleteFile(_projectId: string, relPath: string): Promise<void> {
      files.delete(relPath);
    },
  };
}

describe("yard store", () => {
  test("generates auto-increment task ids", () => {
    expect(nextTaskId([])).toBe("Y-001");
    expect(nextTaskId(["Y-001.md", "Y-007.md", "notes.txt"])).toBe("Y-008");
    expect(nextTaskId(["Y-0999.md"])).toBe("Y-1000");
    expect(nextTaskId(["readme.md", "Y-002.md"])).toBe("Y-003");
  });

  test("creates, loads, and writes back tasks", async () => {
    const files = new Map<string, string>();
    const io = memIo(files);
    const first = await createTask(io, "p1", {
      title: "  修复空标题  ",
      requester: "小王",
      requested_at: "2026-12-31 00:25",
      source: "微信群",
      priority: "p1",
      raw: "原话内容",
      acceptanceLines: ["补充测试", " ", "更新文档"],
    });
    expect(first.id).toBe("Y-001");
    expect(first.title).toBe("修复空标题");
    expect(first.status).toBe("todo");
    expect(files.get(taskRelPath("Y-001"))).toContain("## 验收\n- [ ] 补充测试\n- [ ] 更新文档");

    const second = await createTask(io, "p1", {
      title: "第二个需求",
      requester: "小李",
      requested_at: "2026-12-31 01:00",
      source: "飞书",
      priority: "p0",
      raw: "",
      acceptanceLines: [],
    });
    expect(second.id).toBe("Y-002");

    const loaded = await loadTasks(io, "p1");
    expect(loaded.map((t) => t.id)).toEqual(["Y-002", "Y-001"]);

    const toggled = await toggleTaskAcceptance(io, "p1", loaded[1], 0);
    expect(toggled.acceptance.split("\n")[0]).toBe("- [x] 补充测试");
    const reread = parseTask(files.get(taskRelPath("Y-001"))!);
    expect(reread.acceptance.split("\n")[0]).toBe("- [x] 补充测试");

    const updated = replaceTask(loaded, toggled);
    expect(updated.find((t) => t.id === "Y-001")!.acceptance).toContain("- [x] 补充测试");
  });

  test("filters tasks and collects requesters", () => {
    const a = parseTask(
      "---\nid: Y-001\ntitle: 修复空标题\nstatus: todo\npriority: p1\nrequester: 小王\nrequested_at: 2026-12-31 00:25\nsource: 微信群\nterminal: \n---\n## 原话\n移动端崩溃\n## 验收\n## 记录\n",
    );
    const b = parseTask(
      "---\nid: Y-002\ntitle: 添加导出\nstatus: doing\npriority: p0\nrequester: 小李\nrequested_at: 2026-12-31 01:00\nsource: 飞书\nterminal: t3\n---\n## 原话\n周报\n## 验收\n## 记录\n",
    );
    const tasks = [a, b];
    expect(filterTasks(tasks, { query: "崩溃" }).map((t) => t.id)).toEqual(["Y-001"]);
    expect(filterTasks(tasks, { priority: "p0" }).map((t) => t.id)).toEqual(["Y-002"]);
    expect(filterTasks(tasks, { requester: "小王", query: "y-001" }).map((t) => t.id)).toEqual([
      "Y-001",
    ]);
    expect(collectRequesters(tasks)).toEqual(["小李", "小王"]);
  });

  test("dispatch builds prompt, launches agent, updates status/terminal/notes", async () => {
    const files = new Map<string, string>();
    const io = memIo(files);
    const task = await createTask(io, "p1", {
      title: "修复空标题",
      requester: "小王",
      requested_at: "2026-12-31 00:25",
      source: "微信群",
      priority: "p1",
      raw: "移动端崩溃",
      acceptanceLines: ["补充测试"],
    });
    const prompt = promptForTask(task);
    expect(prompt).toContain("Y-001");
    expect(prompt).toContain(".yard/tasks/Y-001.md");
    expect(prompt).toContain("- [ ] 补充测试");

    let seenPrompt = "";
    const { task: updated, launch } = await dispatchTask(
      io,
      async (_projectId, cliKey, title, sentPrompt) => {
        seenPrompt = sentPrompt;
        expect(cliKey).toBe("opencode");
        expect(title).toBe("Yard Y-001");
        return { tabId: "t-9", terminalAddress: "t14" };
      },
      "p1",
      task,
      { key: "opencode", name: "opencode" },
    );
    expect(seenPrompt).toContain("移动端崩溃");
    expect(launch).toEqual({ tabId: "t-9", terminalAddress: "t14" });
    expect(updated.status).toBe("doing");
    expect(updated.terminal).toBe("t14");
    expect(updated.notes).toContain("派给 opencode（终端 t14）");
    const saved = parseTask(files.get(taskRelPath("Y-001"))!);
    expect(saved.status).toBe("doing");
    expect(saved.terminal).toBe("t14");
    expect(saved.notes).toContain("派给 opencode");
  });

  test("logs transitions, supports inline updates, summary, archive/restore, and git branch dispatch", async () => {
    const files = new Map<string, string>();
    const io = memIo(files);
    const created = await createTask(io, "p1", {
      title: "初始需求",
      requester: "小陈",
      requested_at: "2026-12-31 09:00",
      source: "站会",
      priority: "p2",
      due: "2027-01-05",
      raw: "原始描述",
      acceptanceLines: ["首项验收"],
    });
    expect(promptForTask(created)).toContain("截止日期：2027-01-05");

    // Status transitions log timestamped entries; reopening uses 重开
    const same = await setTaskStatus(io, "p1", created, "todo", "2026-12-31 09:05");
    expect(same).toBe(created);
    const doing = await setTaskStatus(io, "p1", created, "doing", "2026-12-31 09:10");
    expect(doing.notes).toContain("- 2026-12-31 09:10 状态：todo → doing");
    const done = await setTaskStatus(io, "p1", doing, "done", "2026-12-31 09:20");
    expect(done.notes).toContain("- 2026-12-31 09:20 状态：doing → done");
    const reopened = await setTaskStatus(io, "p1", done, "todo", "2026-12-31 09:30");
    expect(reopened.notes).toContain("- 2026-12-31 09:30 重开：done → todo");

    // Inline metadata edit, checklist append, and progress note
    const unchanged = await updateTaskFields(
      io,
      "p1",
      reopened,
      {
        title: "初始需求",
        requester: "小陈",
        requested_at: "2026-12-31 09:00",
        source: "站会",
        priority: "p2",
        due: "2027-01-05",
        raw: "原始描述",
      },
      false,
      "2026-12-31 09:35",
    );
    expect(unchanged).toBe(reopened);
    const edited = await updateTaskFields(
      io,
      "p1",
      reopened,
      {
        title: "更新后的需求",
        requester: "小周",
        requested_at: "2026-12-31 09:00",
        source: "飞书",
        priority: "p0",
        due: "2027-01-02",
        raw: "补充上下文",
      },
      false,
      "2026-12-31 09:40",
    );
    expect(edited.title).toBe("更新后的需求");
    expect(edited.extra.due).toBe("2027-01-02");
    expect(edited.notes).toContain("- 2026-12-31 09:40 更新需求信息");

    const withCheck = await addTaskChecklistItem(io, "p1", edited, "追加验收");
    expect(withCheck.acceptance).toContain("- [ ] 追加验收");
    expect(await addTaskChecklistItem(io, "p1", withCheck, "   ")).toBe(withCheck);

    const withNote = await addTaskNote(io, "p1", withCheck, "已对齐接口", false, "2026-12-31 09:50");
    expect(withNote.notes).toContain("- 2026-12-31 09:50 已对齐接口");
    expect(await addTaskNote(io, "p1", withNote, "")).toBe(withNote);

    // Optional git branch creation during dispatch
    const ensuredBranches: string[] = [];
    const dispatched = await dispatchTask(
      io,
      async () => ({ tabId: "t-1", terminalAddress: "t21" }),
      "p1",
      withNote,
      { key: "opencode", name: "opencode" },
      {
        branchName: "feat/y-001",
        ensureBranch: async (_pid, branch) => {
          ensuredBranches.push(branch);
        },
      },
    );
    expect(ensuredBranches).toEqual(["feat/y-001"]);
    expect(dispatched.task.notes).toContain("派给 opencode（终端 t21，分支 feat/y-001）");

    // Markdown summary formatting
    const summary = formatMarkdownSummary([dispatched.task], "项目 A");
    expect(summary).toContain("## 项目 A（共 1 条）");
    expect(summary).toContain("### 进行中（1）");
    expect(summary).toContain("**Y-001** 更新后的需求");
    expect(summary).toContain("截止：2027-01-02");
    expect(summary).toContain("验收 0/2");

    // Archive, create next id skipping archived, and restore
    await archiveTask(io, "p1", dispatched.task, "2026-12-31 10:00");
    expect(files.has(taskRelPath("Y-001"))).toBe(false);
    expect(files.has(archiveRelPath("Y-001"))).toBe(true);
    const archivedList = await loadArchivedTasks(io, "p1");
    expect(archivedList.map((t) => t.id)).toEqual(["Y-001"]);
    expect(archivedList[0].notes).toContain("- 2026-12-31 10:00 归档");

    const next = await createTask(io, "p1", {
      title: "新需求",
      requester: "小李",
      requested_at: "2026-12-31 10:05",
      source: "自提",
      priority: "p1",
      raw: "",
      acceptanceLines: [],
    });
    expect(next.id).toBe("Y-002");

    const restored = await restoreTask(io, "p1", archivedList[0], "2026-12-31 10:10");
    expect(files.has(archiveRelPath("Y-001"))).toBe(false);
    expect(files.has(taskRelPath("Y-001"))).toBe(true);
    expect(restored.notes).toContain("- 2026-12-31 10:10 从归档恢复");
  });
});
