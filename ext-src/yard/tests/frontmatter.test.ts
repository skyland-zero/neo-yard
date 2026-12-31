import { describe, expect, test } from "bun:test";
import {
  appendChecklistItem,
  appendTaskChecklist,
  appendTaskTimeline,
  appendTimeline,
  branchSlugForTask,
  checklistProgress,
  dueState,
  formatStamp,
  parseChecklist,
  parseTask,
  serializeTask,
  taskDue,
  toggleChecklistItem,
  toggleTaskChecklist,
  withTaskDue,
} from "../frontmatter";

const SAMPLE = `---
id: Y-001
title: 修复移动端空标题尾随分隔点
status: doing
priority: p1
requester: 小王
requested_at: 2026-12-31 00:25
source: 微信群
terminal: t14
---

## 原话
原样粘贴聊天记录、会议要点或问题描述。

## 验收
- [x] 空标题自动回退到目录名或终端地址
- [ ] 补充对应单元测试并通过

## 记录
- 2026-12-31 00:30 创建（小王 · 微信群）
- 2026-12-31 00:42 派给 opencode（终端 t14）
`;

describe("frontmatter codec", () => {
  test("parses the 8 core fields and 3 sections", () => {
    const task = parseTask(SAMPLE);
    expect(task.id).toBe("Y-001");
    expect(task.title).toBe("修复移动端空标题尾随分隔点");
    expect(task.status).toBe("doing");
    expect(task.priority).toBe("p1");
    expect(task.requester).toBe("小王");
    expect(task.requested_at).toBe("2026-12-31 00:25");
    expect(task.source).toBe("微信群");
    expect(task.terminal).toBe("t14");
    expect(task.raw).toContain("原样粘贴聊天记录");
    expect(task.notes).toContain("派给 opencode（终端 t14）");
    expect(task.extra).toEqual({});
    const items = parseChecklist(task.acceptance);
    expect(items.map((i) => [i.checked, i.text])).toEqual([
      [true, "空标题自动回退到目录名或终端地址"],
      [false, "补充对应单元测试并通过"],
    ]);
    expect(checklistProgress(task)).toEqual({ done: 1, total: 2 });
  });

  test("preserves unknown frontmatter fields through round-trip", () => {
    const task = parseTask(
      SAMPLE.replace("terminal: t14", "terminal: t14\nowner: alice\ncustom_tag: alpha:beta"),
    );
    expect(task.extra).toEqual({ owner: "alice", custom_tag: "alpha:beta" });
    const text = serializeTask(task);
    expect(text).toContain("owner: alice");
    expect(text).toContain("custom_tag: alpha:beta");
    const again = parseTask(text);
    expect(again.extra).toEqual({ owner: "alice", custom_tag: "alpha:beta" });
    expect(serializeTask(again)).toBe(text);
  });

  test("serializes a stable canonical file with CRLF input", () => {
    const task = parseTask(SAMPLE.replace(/\n/g, "\r\n"));
    const text = serializeTask(task);
    expect(text).toContain("## 原话\n原样粘贴聊天记录、会议要点或问题描述。\n\n## 验收\n");
    expect(parseTask(text)).toEqual(task);
  });

  test("toggles checklist items and appends timeline entries", () => {
    const task = parseTask(SAMPLE);
    const toggled = toggleTaskChecklist(task, 1);
    expect(parseChecklist(toggled.acceptance).map((i) => i.checked)).toEqual([true, true]);
    expect(toggleChecklistItem("plain\n- [ ] a\n- [X] b", 0)).toBe("plain\n- [x] a\n- [X] b");
    expect(checklistProgress(toggled)).toEqual({ done: 2, total: 2 });

    expect(formatStamp(new Date(2026, 11, 31, 0, 25))).toBe("2026-12-31 00:25");
    const withNote = appendTaskTimeline(task, "状态改为进行中", "2026-12-31 01:00");
    expect(withNote.notes.endsWith("- 2026-12-31 01:00 状态改为进行中")).toBe(true);
    expect(appendTimeline("", "第一条", "2026-12-31 01:00")).toBe("- 2026-12-31 01:00 第一条");
  });

  test("fills defaults when fields or frontmatter are missing", () => {
    const task = parseTask("## 原话\nhello\n", "Y-009");
    expect(task.id).toBe("Y-009");
    expect(task.status).toBe("todo");
    expect(task.priority).toBe("p2");
    expect(task.raw).toBe("hello");
    expect(task.extra).toEqual({});
  });

  test("handles checklist append, due date classification, and branch slugs", () => {
    const task = parseTask(SAMPLE);
    const extended = appendTaskChecklist(task, "补齐回滚验证");
    expect(parseChecklist(extended.acceptance).length).toBe(3);
    expect(appendChecklistItem("", "第一项")).toBe("- [ ] 第一项");

    const withDue = withTaskDue(task, "2026-12-30");
    expect(taskDue(withDue)).toBe("2026-12-30");
    expect(serializeTask(withDue)).toContain("due: 2026-12-30");
    expect(dueState("2026-12-30", "todo", "2026-12-31")).toBe("overdue");
    expect(dueState("2027-01-01", "doing", "2026-12-31")).toBe("soon");
    expect(dueState("2027-01-10", "todo", "2026-12-31")).toBe("normal");
    expect(dueState("2026-12-20", "done", "2026-12-31")).toBe("none");
    expect(taskDue(withTaskDue(withDue, ""))).toBe("");

    expect(branchSlugForTask(task)).toBe("feat/y-001");
  });
});
