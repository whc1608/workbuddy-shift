import { describe, expect, it } from "vitest";

import type { StorageScan, StorageSession } from "@/lib/types";

import {
  RESIDUAL_CLEAN_BLOCKED,
  RESIDUAL_SESSIONS_LOADING,
  isResidualSession,
  residualBanner,
  residualRowOnlyNote,
  residualSummary,
  residualTargets,
  withDeleteRow,
} from "./residual";
import { softDeletedRowTargets } from "./clean-targets";

/** 116 KB：本机实测「有残留」的那一条会话的体积，用真实数字做断言更有说服力。 */
const RESIDUAL_BYTES = 116 * 1024;

function makeScan(
  counts: Partial<StorageScan["sessions"]["counts"]>,
  clientRunning = false,
): StorageScan {
  return {
    generatedAt: 1,
    variant: "cn",
    cached: false,
    roots: [],
    totals: { bytes: 0, files: 0 },
    categories: [],
    sessions: {
      counts: {
        live: 0,
        softDeleted: 0,
        orphan: 0,
        redundant: 0,
        present: 0,
        partial: 0,
        bodyMissing: 0,
        softDeletedBytes: 0,
        softDeletedWithFiles: 0,
        ...counts,
      },
      bytes: 0,
      files: 0,
    },
    trash: { entries: 0, bytes: 0, files: 0 },
    clientRunning,
    warnings: [],
  };
}

function makeSession(
  id: string,
  rowStatus: StorageSession["rowStatus"],
  files: number,
  existing: StorageSession["entries"],
): StorageSession {
  return {
    id,
    uid: "u1",
    title: `标题 ${id}`,
    cwd: "D:/proj",
    updatedAt: 2,
    variant: "cn",
    rowStatus,
    presence: rowStatus === "none" ? "orphan" : "partial",
    redundant: false,
    groupId: null,
    liveCopies: 1,
    bytes: files > 0 ? RESIDUAL_BYTES : 0,
    files,
    entries: existing,
  };
}

const BODY_ENTRY: StorageSession["entries"][number] = {
  kind: "body",
  label: "正文",
  path: "projects/ws/with-files.jsonl",
  bytes: RESIDUAL_BYTES,
  files: 1,
  exists: true,
  mtimeMs: 1_700_000_111_111,
};

const MISSING_ENTRY: StorageSession["entries"][number] = {
  kind: "sidecar",
  label: "附属",
  path: "projects/ws/with-files/subagents",
  bytes: 0,
  files: 0,
  exists: false,
  // 缺失子项不会被提交进 `paths`，扫描也没有观测值；0 只表示「无观测」。
  mtimeMs: 0,
};

/** 样本：一条已删除且有残留、一条已删除但只剩数据库行、一条孤儿、一条存活。 */
function sampleSessions(): StorageSession[] {
  return [
    makeSession("with-files", "softDeleted", 1, [BODY_ENTRY, MISSING_ENTRY]),
    makeSession("row-only", "softDeleted", 0, []),
    makeSession("orphan", "none", 1, [{ ...BODY_ENTRY, path: "projects/ws/orphan.jsonl" }]),
    makeSession("live", "live", 1, [{ ...BODY_ENTRY, path: "projects/ws/live.jsonl" }]),
  ];
}

describe("「客户端已删除」提示条", () => {
  it("扫描结果还没到、或没有已删除会话时不显示", () => {
    expect(residualBanner(null).visible).toBe(false);
    expect(residualBanner(makeScan({ live: 743 })).visible).toBe(false);
    expect(residualBanner(makeScan({ live: 743 })).showCleanButton).toBe(false);
    expect(residualBanner(makeScan({ live: 743 })).rowOnlyNote).toBeNull();
    expect(residualBanner(makeScan({ live: 743 })).showRowOnlyButton).toBe(false);
  });

  it("有残留时给按钮、不禁用，摘要按「条数 + 有残留条数 + 体积」说话", () => {
    const view = residualBanner(
      makeScan({ softDeleted: 109, softDeletedWithFiles: 1, softDeletedBytes: RESIDUAL_BYTES }),
    );
    expect(view.visible).toBe(true);
    expect(view.showCleanButton).toBe(true);
    expect(view.cleanDisabled).toBe(false);
    expect(view.cleanDisabledReason).toBeNull();
    expect(view.rowOnlyNote).toBeNull();
    // 有残留时「清残留文件」优先，但「清已删除行」入口仍然保留（清单要求两个入口都在）。
    expect(view.showRowOnlyButton).toBe(true);
    expect(view.rowOnlyDisabled).toBe(false);
    expect(residualSummary(view)).toBe(
      "检测到 109 个会话已在 WorkBuddy 中删除；其中 1 个仍有残留文件，占用 116 KB",
    );
  });

  it("R7-07：只剩数据库行时文案改为「N 条仅剩数据库行（0 B），可一键清理」并给入口", () => {
    const view = residualBanner(makeScan({ softDeleted: 108, softDeletedWithFiles: 0 }));
    expect(view.visible).toBe(true);
    expect(view.showCleanButton).toBe(false);
    expect(view.showRowOnlyButton).toBe(true);
    expect(view.rowOnlyNote).toBe("108 条仅剩数据库行（0 B），可一键清理");
    expect(view.rowOnlyNote).toBe(residualRowOnlyNote(108));
    expect(view.rowOnlyDisabled).toBe(false);
    expect(view.rowOnlyDisabledReason).toBeNull();
    // 摘要与按钮共用一个文案，避免两处数字打架。
    expect(residualSummary(view)).toBe("108 条仅剩数据库行（0 B），可一键清理");
  });

  it("客户端运行时禁用按钮并给出原因", () => {
    const view = residualBanner(
      makeScan({ softDeleted: 109, softDeletedWithFiles: 1, softDeletedBytes: RESIDUAL_BYTES }, true),
    );
    expect(view.showCleanButton).toBe(true);
    expect(view.cleanDisabled).toBe(true);
    expect(view.cleanDisabledReason).toBe(RESIDUAL_CLEAN_BLOCKED);
    expect(view.cleanDisabledReason).toContain("退出");
  });

  it("只剩数据库行时，「清已删除行」入口同样受运行中 / 加载中约束", () => {
    const scan = makeScan({ softDeleted: 108, softDeletedWithFiles: 0 });
    const running = residualBanner({ ...scan, clientRunning: true });
    expect(running.rowOnlyDisabled).toBe(true);
    expect(running.rowOnlyDisabledReason).toBe(RESIDUAL_CLEAN_BLOCKED);

    const loading = residualBanner(scan, { sessionsLoaded: false });
    expect(loading.rowOnlyDisabled).toBe(true);
    expect(loading.rowOnlyDisabledReason).toBe(RESIDUAL_SESSIONS_LOADING);
  });

  it("会话资产没加载完时先禁用（这时算不出要清哪几条）", () => {
    // 本机实测口径：109 条软删除里只有 1 条还有文件（116 KB）。
    const scan = makeScan({
      softDeleted: 109,
      softDeletedWithFiles: 1,
      softDeletedBytes: RESIDUAL_BYTES,
    });
    const loading = residualBanner(scan, { sessionsLoaded: false });
    expect(loading.showCleanButton).toBe(true);
    expect(loading.cleanDisabled).toBe(true);
    expect(loading.cleanDisabledReason).toBe(RESIDUAL_SESSIONS_LOADING);

    // 加载完就恢复可点。
    expect(residualBanner(scan, { sessionsLoaded: true }).cleanDisabled).toBe(false);
  });

  it("运行中的说明优先于「加载中」：硬约束不该被覆盖", () => {
    const view = residualBanner(
      makeScan({ softDeleted: 109, softDeletedWithFiles: 1 }, true),
      { sessionsLoaded: false },
    );
    expect(view.cleanDisabledReason).toBe(RESIDUAL_CLEAN_BLOCKED);
  });
});

describe("批量清理目标", () => {
  it("只含「已删除且有残留」的会话，孤儿与仅数据库行都不纳入", () => {
    const sessions = sampleSessions();
    expect(sessions.filter(isResidualSession).map((item) => item.id)).toEqual(["with-files"]);

    const targets = residualTargets(sessions);
    expect(targets).toHaveLength(1);
    expect(targets[0]).toMatchObject({ kind: "session", id: "with-files" });
  });

  it("entries 只放实际存在的子项：缺失的子项不发给服务端", () => {
    const targets = residualTargets(sampleSessions());
    expect(targets[0]).toMatchObject({ entries: ["body"] });
    const entries = targets[0].kind === "session" ? (targets[0].entries ?? []) : [];
    expect(entries).not.toContain("sidecar");
  });

  it("默认不删数据库行：请求体里不出现 deleteRow", () => {
    const targets = residualTargets(sampleSessions());
    for (const target of targets) {
      expect(target.kind === "session" ? target.deleteRow : undefined).toBeUndefined();
    }
  });

  it("勾选「同时删除数据库行」后，本批会话目标带 deleteRow: true", () => {
    const targets = withDeleteRow(residualTargets(sampleSessions()), true);
    expect(targets[0]).toMatchObject({ kind: "session", id: "with-files", deleteRow: true });

    // 取消勾选要能改回去（用户可能先勾后取消）。
    const reverted = withDeleteRow(targets, false);
    expect(reverted[0]).toMatchObject({ kind: "session", id: "with-files", deleteRow: false });
  });

  it("非会话目标不受复选框影响（分类 / 冗余副本没有数据库行）", () => {
    const targets = withDeleteRow(
      [{ kind: "category", id: "sessions" }, { kind: "redundantAll" }],
      true,
    );
    expect(targets).toEqual([{ kind: "category", id: "sessions" }, { kind: "redundantAll" }]);
  });
});

describe("R7-07「清理全部已删除行」目标", () => {
  it("只含 softDeleted 行：孤儿与存活行都不纳入，正文缺失的已删除行也在内", () => {
    const sessions = sampleSessions();
    const targets = softDeletedRowTargets(sessions);
    expect(targets).toHaveLength(2);
    expect(targets.map((target) => (target.kind === "sessionPaths" ? target.id : ""))).toEqual([
      "with-files",
      "row-only",
    ]);
    for (const target of targets) {
      expect(target.kind).toBe("sessionPaths");
      if (target.kind !== "sessionPaths") continue;
      // 这条入口的语义就是删行，不允许出现 deleteRow: false。
      expect(target.deleteRow).toBe(true);
      // 行指纹来自列表里的 updatedAt；列表未带 rowGuard 时回退 deletedAt: 0。
      expect(target.rowGuard).toEqual({ updatedAt: 2, deletedAt: 0 });
      // 不发 variant：后端按请求级档位选 root，跨档错配会让软删行误报 row-not-found。
      expect("variant" in target).toBe(false);
    }
  });

  it("0 B 行的 paths 为空：只剩数据库行时没有文件可移", () => {
    const targets = softDeletedRowTargets(sampleSessions());
    const rowOnly = targets.find(
      (target) => target.kind === "sessionPaths" && target.id === "row-only",
    );
    expect(rowOnly?.kind === "sessionPaths" ? rowOnly.paths : null).toEqual([]);
  });

  it("优先使用服务端回传的 rowGuard（5.3 契约）", () => {
    const [session] = sampleSessions();
    const targets = softDeletedRowTargets([
      { ...session, rowGuard: { updatedAt: 1795873544502, deletedAt: 1795873544600 } },
    ]);
    expect(targets[0]).toMatchObject({
      rowGuard: { updatedAt: 1795873544502, deletedAt: 1795873544600 },
    });
  });
});
