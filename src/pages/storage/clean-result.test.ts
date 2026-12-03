import { describe, expect, it } from "vitest";

import type { StorageCleanResult, StorageCleanSkipped } from "@/lib/types";

import { describeCleanResult, describeOrphanRisk, summarizeSkipped } from "./clean-result";

/**
 * 清理结果的文案派生（R7-05 / R7-06）。
 *
 * 原因码全部来自 B 轨 `76f0734` 的实现清单：
 * - 路径级：missing-path / out-of-root / shape-mismatch / kind-mismatch / missing /
 *   symlink / fingerprint-mismatch
 * - 行级：row-guard-mismatch / row-not-found / row-unavailable，以及 R7-05 收口新增的
 *   row-guard-invalid（调用方指纹畸形；只跳过删行，文件仍正常处理）
 */

function result(overrides: Partial<StorageCleanResult> = {}): StorageCleanResult {
  return {
    dryRun: false,
    trashId: "20261129-120000",
    moved: 3,
    deletedRows: 0,
    bytes: 2048,
    files: 3,
    failures: [],
    warnings: [],
    labels: [],
    note: null,
    manifest: "manifests/20261129-120000.json",
    sessionIds: [],
    movedSessionIds: [],
    skipped: [],
    reusedBackup: null,
    ...overrides,
  };
}

describe("summarizeSkipped", () => {
  it("没有跳过项时返回 null（不弹多余提示）", () => {
    expect(summarizeSkipped([])).toBeNull();
  });

  it("指纹不符：说「已变化、未清理」，不是笼统的「失败」", () => {
    expect(
      summarizeSkipped([
        { path: "projects/ws/s1.jsonl", reason: "fingerprint-mismatch" },
        { path: "file-history/s1/", reason: "fingerprint-mismatch" },
      ]),
    ).toBe("2 个文件已变化（列表加载后被改动过），未清理");
  });

  it("形状 / 安全校验拦截的路径单独成句（不与指纹混淆）", () => {
    const skipped: StorageCleanSkipped[] = [
      { path: "logs/x.log", reason: "shape-mismatch" },
      { path: "../outside.jsonl", reason: "out-of-root" },
      { path: "", reason: "missing-path" },
      { path: "projects/ws/s2.jsonl", reason: "symlink" },
    ];
    expect(summarizeSkipped(skipped)).toBe("4 个路径未通过形状 / 安全校验，未清理");
  });

  it("missing 单独成句：文件是「执行前就没了」，不是被安全校验拦下", () => {
    // 真实场景：分类明细里清日志，客户端允许在跑，日志正好被轮转掉。
    const skipped: StorageCleanSkipped[] = [
      { path: "logs/app-1.log", reason: "missing" },
      { path: "logs/app-2.log", reason: "missing" },
    ];
    const note = summarizeSkipped(skipped);
    expect(note).toBe("2 个路径在执行前已不存在（可能被客户端删除或日志轮转）");
    // 关键：不能把「文件消失」归因成「未通过安全校验」。
    expect(note).not.toContain("安全校验");
    expect(note).not.toContain("未清理");
  });

  it("missing / 指纹不符 / 形状拦截三者互不吞并，按固定顺序各占一句", () => {
    expect(
      summarizeSkipped([
        { path: "logs/x.log", reason: "missing" },
        { path: "projects/ws/s1.jsonl", reason: "fingerprint-mismatch" },
        { path: "../escape", reason: "out-of-root" },
      ]),
    ).toBe(
      "1 个文件已变化（列表加载后被改动过），未清理；1 个路径在执行前已不存在（可能被客户端删除或日志轮转）；1 个路径未通过形状 / 安全校验，未清理",
    );
  });

  it("row-not-found + 文件已移走 → 说「已清理」，不能说「未清理」", () => {
    expect(
      summarizeSkipped([{ sessionId: "orphan", reason: "row-not-found" }], ["orphan"]),
    ).toBe("1 条会话本来就没有数据库行，残留文件已清理");
  });

  it("row-not-found + 文件也没移走 → 明确说「未能移动」", () => {
    expect(summarizeSkipped([{ sessionId: "orphan", reason: "row-not-found" }], [])).toBe(
      "1 条会话本来就没有数据库行，残留文件也未能移动",
    );
  });

  it("row-guard-mismatch / row-unavailable 归为「行未删除」", () => {
    expect(
      summarizeSkipped([
        { sessionId: "s1", reason: "row-guard-mismatch" },
        { sessionId: "s2", reason: "row-unavailable", detail: "no sessions table" },
      ]),
    ).toBe("2 条会话在列表加载后被客户端改动或数据库不可读，未删除数据库行");
  });

  it("两种形状混在一起时按各自口径分别计数，顺序稳定", () => {
    expect(
      summarizeSkipped(
        [
          { path: "projects/ws/s1.jsonl", reason: "fingerprint-mismatch" },
          { sessionId: "orphan", reason: "row-not-found" },
          { sessionId: "s2", reason: "row-guard-mismatch" },
        ],
        ["orphan"],
      ),
    ).toBe(
      "1 个文件已变化（列表加载后被改动过），未清理；1 条会话本来就没有数据库行，残留文件已清理；1 条会话在列表加载后被客户端改动或数据库不可读，未删除数据库行",
    );
  });

  it("未知原因码回落成「N 项被跳过」，不抛错、不渲染 undefined（wire 上 reason 是 string）", () => {
    expect(summarizeSkipped([{ path: "x", reason: "brand-new-reason-from-core" }])).toBe(
      "1 个路径未通过形状 / 安全校验，未清理",
    );
    expect(
      summarizeSkipped([{ sessionId: "s9", reason: "brand-new-reason" }]),
    ).toBe("1 条会话在列表加载后被客户端改动或数据库不可读，未删除数据库行");
  });
});

/**
 * `row-guard-invalid`（调用方给的指纹畸形，core 侧并行实现）。
 *
 * 语义与 `row-not-found` **完全同构**：只跳过「删数据库行」，文件仍按三项指纹正常处理。
 * 所以文案必须按 `id` 是否在 `movedSessionIds` 分两支 —— 一刀切写「文件已清理」会让
 * 「文件根本没动」的那一批用户以为已经腾出了空间。
 */
describe("row-guard-invalid 文案（行级，按文件是否移走分两支）", () => {
  it("文件已移走 → 数据库行未删除、残留文件已清理", () => {
    expect(
      summarizeSkipped([{ sessionId: "s1", reason: "row-guard-invalid" }], ["s1"]),
    ).toBe("1 条会话的行指纹无效（列表数据异常），数据库行未删除，残留文件已清理");
  });

  it("文件也没移走 → 不能说「已清理」", () => {
    const note = summarizeSkipped([{ sessionId: "s1", reason: "row-guard-invalid" }], []);
    expect(note).toBe("1 条会话的行指纹无效（列表数据异常），数据库行未删除，残留文件也未能移动");
    expect(note).not.toContain("已清理");
  });

  it("与 fingerprint-mismatch 混合时顺序稳定，且不并进「行被客户端改动」那句", () => {
    expect(
      summarizeSkipped(
        [
          { sessionId: "s1", reason: "row-guard-invalid" },
          { path: "projects/ws/s2.jsonl", reason: "fingerprint-mismatch" },
          { sessionId: "s3", reason: "row-guard-mismatch" },
        ],
        ["s1"],
      ),
    ).toBe(
      "1 个文件已变化（列表加载后被改动过），未清理；1 条会话的行指纹无效（列表数据异常），数据库行未删除，残留文件已清理；1 条会话在列表加载后被客户端改动或数据库不可读，未删除数据库行",
    );
  });

  it("两支同时出现时各占一句，条数分别计数", () => {
    expect(
      summarizeSkipped(
        [
          { sessionId: "moved", reason: "row-guard-invalid" },
          { sessionId: "stuck", reason: "row-guard-invalid" },
        ],
        ["moved"],
      ),
    ).toBe(
      "1 条会话的行指纹无效（列表数据异常），数据库行未删除，残留文件已清理；1 条会话的行指纹无效（列表数据异常），数据库行未删除，残留文件也未能移动",
    );
  });

  it("row-not-found 既有文案不回归（两支都不受新原因码影响）", () => {
    expect(summarizeSkipped([{ sessionId: "orphan", reason: "row-not-found" }], ["orphan"])).toBe(
      "1 条会话本来就没有数据库行，残留文件已清理",
    );
    expect(summarizeSkipped([{ sessionId: "orphan", reason: "row-not-found" }], [])).toBe(
      "1 条会话本来就没有数据库行，残留文件也未能移动",
    );
  });
});

describe("describeOrphanRisk（行删了但文件还在）", () => {
  it("没有删行 → 不会产生孤儿，返回 null", () => {
    expect(
      describeOrphanRisk({
        sessionIds: [],
        failures: [{ path: "projects/ws/s1.jsonl", error: "EBUSY" }],
      }),
    ).toBeNull();
  });

  it("删了行但没有文件失败 → null", () => {
    expect(describeOrphanRisk({ sessionIds: ["s1"], failures: [] })).toBeNull();
  });

  it("只有行级失败（不是文件失败）→ null", () => {
    expect(
      describeOrphanRisk({ sessionIds: ["s1"], failures: [{ sessionId: "s2", error: "locked" }] }),
    ).toBeNull();
  });

  it("行删成功 + 文件失败 → 说明刷新后会以「仅残留文件」出现并给出下一步", () => {
    const note = describeOrphanRisk({
      sessionIds: ["s1"],
      failures: [
        { path: "projects/ws/s1.jsonl", error: "EBUSY" },
        { path: "file-history/s1/", error: "EPERM" },
        { sessionId: "s9", error: "database is locked" },
      ],
    });
    expect(note).toContain("2 个文件未能移动");
    expect(note).toContain("仅残留文件");
    expect(note).toContain("只清残留文件");
  });
});

describe("describeCleanResult", () => {
  it("全成功时没有任何额外说明（保持一次干净的 success toast）", () => {
    expect(describeCleanResult(result({ moved: 5, sessionIds: ["s1"] }))).toEqual([]);
  });

  it("跳过项与孤儿风险各一句，按顺序拼给同一条提示", () => {
    const notes = describeCleanResult(
      result({
        skipped: [{ sessionId: "orphan", reason: "row-not-found" }],
        movedSessionIds: ["orphan"],
        sessionIds: ["s1"],
        failures: [{ path: "projects/ws/s1.jsonl", error: "EBUSY" }],
      }),
    );
    expect(notes).toHaveLength(2);
    expect(notes[0]).toContain("残留文件已清理");
    expect(notes[1]).toContain("1 个文件未能移动");
  });
});
