import { describe, expect, it } from "vitest";

import type { StorageRowGuard, StorageSession } from "@/lib/types";

import {
  batchSessionPathsTargets,
  filesOnlyBatchDisabledReason,
  filesOnlyDisabledReason,
  hasCleanableTarget,
  resolveRowGuard,
  sessionPathsTarget,
  softDeletedRowTargets,
} from "./clean-targets";
import { selectAllInFilter } from "./selection";

/** 测试数据全部本地构造（不读真实 `~/.workbuddy`）。 */
function makeSession(id: string, overrides: Partial<StorageSession> = {}): StorageSession {
  return {
    id,
    uid: "u-1",
    title: `标题 ${id}`,
    cwd: "D:/proj",
    updatedAt: 1_700_000_000_000,
    variant: "cn",
    rowStatus: "softDeleted",
    presence: "partial",
    redundant: false,
    groupId: null,
    liveCopies: 1,
    bytes: 2048,
    files: 2,
    entries: [
      {
        kind: "body",
        label: "正文",
        path: `projects/ws/${id}.jsonl`,
        bytes: 2048,
        files: 1,
        exists: true,
        // 指纹：必须原样带到 target 里（后端严格比对，填 0 会被判 fingerprint-mismatch）。
        mtimeMs: 1_700_000_123_456,
      },
      {
        kind: "artifact-index",
        label: "产物索引",
        path: `artifact-index/${id}.json`,
        bytes: 0,
        files: 0,
        exists: false,
        // 不存在的子项不会被提交（`paths` 只收 `exists === true`），扫描对它也没有观测值；
        // 这里的 0 只表示「没有观测」，不承载「0 = 未提供」的语义 —— 契约里 mtime 是硬指纹。
        mtimeMs: 0,
      },
    ],
    ...overrides,
  };
}

describe("sessionPathsTarget 形状（清单 5.1）", () => {
  it("删行模式：deleteRow=true，带行指纹与存在的子项路径", () => {
    const target = sessionPathsTarget(makeSession("s1"), "deleteRow");
    expect(target.kind).toBe("sessionPaths");
    expect(target.id).toBe("s1");
    expect(target.deleteRow).toBe(true);
    expect(target.rowGuard).toEqual({ updatedAt: 1_700_000_000_000, deletedAt: 0 });
    expect(target.paths).toEqual([
      {
        kind: "body",
        path: "projects/ws/s1.jsonl",
        bytes: 2048,
        files: 1,
        // 指纹来自 entry.mtimeMs（后端严格比对），不是常量 0。
        mtimeMs: 1_700_000_123_456,
      },
    ]);
  });

  it("paths[].mtimeMs 来自 entry，不是常量 0（每条子项各自的 mtime）", () => {
    const target = sessionPathsTarget(
      makeSession("s1", {
        entries: [
          {
            kind: "body",
            label: "正文",
            path: "projects/ws/s1.jsonl",
            bytes: 10,
            files: 1,
            exists: true,
            mtimeMs: 1_700_000_111_111,
          },
          {
            kind: "file-history",
            label: "文件历史",
            path: "file-history/s1/",
            bytes: 20,
            files: 3,
            exists: true,
            mtimeMs: 1_700_000_222_222,
          },
        ],
      }),
      "deleteRow",
    );
    expect(target.paths.map((path) => path.mtimeMs)).toEqual([
      1_700_000_111_111, 1_700_000_222_222,
    ]);
    expect(target.paths.every((path) => path.mtimeMs !== 0)).toBe(true);
  });

  it("只清文件模式：deleteRow=false，路径同上", () => {
    const target = sessionPathsTarget(makeSession("s1"), "filesOnly");
    expect(target.deleteRow).toBe(false);
    expect(target.paths).toHaveLength(1);
  });

  it("路径只列实际存在的子项：缺失子项不提交（避免换来一条 skipped）", () => {
    const target = sessionPathsTarget(makeSession("s1"), "deleteRow");
    expect(target.paths.map((path) => path.kind)).toEqual(["body"]);
  });

  it("服务端回传的 rowGuard 原样透传（5.3 契约）", () => {
    const target = sessionPathsTarget(
      makeSession("s1", { rowGuard: { updatedAt: 1795873544502, deletedAt: 1795873544600 } }),
      "deleteRow",
    );
    expect(target.rowGuard).toEqual({ updatedAt: 1795873544502, deletedAt: 1795873544600 });
  });

  it("软删行的 rowGuard.deletedAt 不被改写为 0（回退只在字段缺失时生效）", () => {
    const withGuard = sessionPathsTarget(
      makeSession("s1", { rowGuard: { updatedAt: 1, deletedAt: 1795873544600 } }),
      "filesOnly",
    );
    expect(withGuard.rowGuard?.deletedAt).toBe(1795873544600);

    const withoutGuard = sessionPathsTarget(makeSession("s1"), "filesOnly");
    // 旧服务端 / 字段缺失时才回退：updatedAt 取列表值，deletedAt 按「不确定」写 0。
    expect(withoutGuard.rowGuard).toEqual({ updatedAt: 1_700_000_000_000, deletedAt: 0 });
  });

  it("不发 variant：让后端按请求级档位选 root（避免档位错配误报 row-not-found）", () => {
    // `session.variant` 是归一化后的展示值，拿它去选 root 一旦与实际来源档位不一致，
    // 软删行会被判 row-not-found（行删不掉，文案还会说「本来就没有数据库行」）。
    // 请求级 variant 已经绑定了档位，这里省略字段。
    for (const variant of ["cn", "ai", "db", ""]) {
      const target = sessionPathsTarget(makeSession("s1", { variant }), "deleteRow");
      expect("variant" in target).toBe(false);
      expect(target.variant).toBeUndefined();
    }
  });
});

describe("batchSessionPathsTargets", () => {
  const sessions = [
    makeSession("s1"),
    makeSession("s2", { files: 0, bytes: 0, entries: [] }),
    makeSession("s3", { rowStatus: "live", files: 4 }),
  ];

  it("只收选中项，一条会话一个 target（同档位合并成一次请求）", () => {
    const targets = batchSessionPathsTargets(sessions, new Set(["s1", "s3"]), "deleteRow");
    expect(targets).toHaveLength(2);
    expect(targets.map((target) => (target.kind === "sessionPaths" ? target.id : ""))).toEqual([
      "s1",
      "s3",
    ]);
  });

  it("只清残留文件：跳过 0 B 行（它们没有可移的文件）", () => {
    const targets = batchSessionPathsTargets(
      sessions,
      new Set(["s1", "s2", "s3"]),
      "filesOnly",
    );
    expect(targets.map((target) => (target.kind === "sessionPaths" ? target.id : ""))).toEqual([
      "s1",
      "s3",
    ]);
    for (const target of targets) {
      expect(target.kind === "sessionPaths" ? target.deleteRow : true).toBe(false);
    }
  });

  it("删会话模式：0 B 行也在内（提交过去就是「删行、没有文件可移」）", () => {
    const targets = batchSessionPathsTargets(sessions, new Set(["s2"]), "deleteRow");
    expect(targets).toHaveLength(1);
    expect(targets[0]).toMatchObject({ id: "s2", deleteRow: true, paths: [] });
  });

  it("空选择 → 空目标（调用方据此提示，不发请求）", () => {
    expect(batchSessionPathsTargets(sessions, new Set(), "deleteRow")).toEqual([]);
  });

  it("孤儿行（无数据库行）不被静默丢弃：提交过去是「移文件、删行 0 条」", () => {
    // B 轨口径：rowStatus === "none" 的 target 会记 skipped{reason:"row-not-found"}，
    // 文件照常进回收站。前端若在这里把它过滤掉，用户全选后就会少删一批且无提示。
    const orphan = makeSession("orphan", { rowStatus: "none", presence: "orphan", files: 1 });
    const targets = batchSessionPathsTargets([orphan], new Set(["orphan"]), "deleteRow");
    expect(targets).toHaveLength(1);
    expect(targets[0]).toMatchObject({
      kind: "sessionPaths",
      id: "orphan",
      deleteRow: true,
      // 没有行 → 没有 rowGuard，回退 deletedAt: 0（后端据此判 row-not-found）。
      rowGuard: { updatedAt: 1_700_000_000_000, deletedAt: 0 },
    });
  });
});

describe("200 条渲染截断下的「全选筛选结果」", () => {
  /** 250 条：超过列表 200 条渲染截断，但全选必须覆盖全部筛选结果。 */
  const many = Array.from({ length: 250 }, (_, index) => makeSession(`s${index}`));

  it("全选生成 250 个 target（不是 200 个）", () => {
    const selected = selectAllInFilter(many, new Set());
    expect(selected.size).toBe(250);
    const targets = batchSessionPathsTargets(many, selected, "deleteRow");
    expect(targets).toHaveLength(250);
    expect(new Set(targets.map((target) => (target.kind === "sessionPaths" ? target.id : ""))).size).toBe(
      250,
    );
  });

  it("只清残留文件时按文件过滤，但仍是「全部 250 条里符合条件的」", () => {
    const withFiles = many.map((session, index) =>
      index % 5 === 0 ? { ...session, files: 0, bytes: 0, entries: [] } : session,
    );
    const selected = selectAllInFilter(withFiles, new Set());
    const targets = batchSessionPathsTargets(withFiles, selected, "filesOnly");
    // 250 / 5 = 50 条 0 B 行被跳过，剩 200 条。
    expect(targets).toHaveLength(200);
  });
});

describe("按路径指纹清理「全部已删除行」", () => {
  it("只含 softDeleted，且一律 deleteRow: true", () => {
    const sessions = [
      makeSession("soft-1"),
      makeSession("soft-2", { files: 0, entries: [] }),
      makeSession("orphan", { rowStatus: "none", presence: "orphan" }),
      makeSession("live", { rowStatus: "live" }),
    ];
    const targets = softDeletedRowTargets(sessions);
    expect(targets.map((target) => (target.kind === "sessionPaths" ? target.id : ""))).toEqual([
      "soft-1",
      "soft-2",
    ]);
    for (const target of targets) {
      expect(target.kind === "sessionPaths" ? target.deleteRow : false).toBe(true);
    }
  });
});

describe("禁用原因", () => {
  it("单行「只清残留文件」：0 B 行禁用并说明原因", () => {
    expect(filesOnlyDisabledReason(makeSession("s1"))).toBeNull();
    expect(filesOnlyDisabledReason(makeSession("s1", { files: 0 }))).toContain("仅剩数据库行");
  });

  it("批量「只清残留文件」：选中项全是 0 B 行时禁用并指向删行按钮", () => {
    expect(filesOnlyBatchDisabledReason(1)).toBeNull();
    const reason = filesOnlyBatchDisabledReason(0);
    expect(reason).toContain("0 B");
    expect(reason).toContain("删除会话（含数据库行）");
  });

  it("hasCleanableTarget：删行对任何行成立，清文件只对 files > 0 成立", () => {
    const rowOnly = makeSession("s1", { files: 0, entries: [] });
    expect(hasCleanableTarget(rowOnly, "deleteRow")).toBe(true);
    expect(hasCleanableTarget(rowOnly, "filesOnly")).toBe(false);
    expect(hasCleanableTarget(makeSession("s2"), "filesOnly")).toBe(true);
  });
});

/**
 * R7-05 收口：`rowGuard` 在构造层**必填**，且一定是两个有限整数。
 *
 * 这两条都不是「代码好看」的问题：
 * - 类型上可选 ⇒ 将来加一个分支顺手省略 `rowGuard`，那条请求会静默失去
 *   「行被客户端改动就不删」的保护（wire 契约仍保持可选，「有意放弃行级校验」要能表达）；
 * - `undefined` 进了请求体 ⇒ `JSON.stringify({ rowGuard: { updatedAt: undefined } })`
 *   会把 `updatedAt` 键整个丢掉，后端拿到畸形指纹（core 侧目前是整批 400，正在改成
 *   单项 `skipped(row-guard-invalid)`）。前端必须在源头就不产生畸形 guard。
 */
describe("rowGuard 构造窄化与指纹防御（R7-05 收口）", () => {
  it("三个构造入口的产物都带 rowGuard（编译期 + 运行时双保险）", () => {
    const single = sessionPathsTarget(makeSession("s1"), "deleteRow");
    const batch = batchSessionPathsTargets([makeSession("s1")], new Set(["s1"]), "deleteRow");
    const rows = softDeletedRowTargets([makeSession("s1")]);

    // 编译期哨兵：三个入口的返回类型都必须是「rowGuard 必填」。只要任何一个回到
    // `rowGuard?: StorageRowGuard`，下面这个数组字面量就会因为 `StorageRowGuard | undefined`
    // 不可赋值给 `StorageRowGuard` 而**编译失败** —— 这就是「窄化」真正被钉住的地方。
    const guards: StorageRowGuard[] = [
      single.rowGuard,
      ...batch.map((target) => target.rowGuard),
      ...rows.map((target) => target.rowGuard),
    ];

    expect(guards).toHaveLength(3);
    for (const guard of guards) {
      expect(Number.isFinite(guard.updatedAt)).toBe(true);
      expect(Number.isFinite(guard.deletedAt)).toBe(true);
    }
  });

  it("序列化后 rowGuard 的两个键都在（undefined 会被 JSON.stringify 丢掉）", () => {
    const targets = [
      sessionPathsTarget(makeSession("s1"), "deleteRow"),
      ...batchSessionPathsTargets([makeSession("s1")], new Set(["s1"]), "filesOnly"),
      ...softDeletedRowTargets([makeSession("s1")]),
    ];
    for (const target of targets) {
      const wire = JSON.parse(JSON.stringify(target)) as { rowGuard: Record<string, unknown> };
      expect(Object.keys(wire.rowGuard).sort()).toEqual(["deletedAt", "updatedAt"]);
    }
  });

  it("孤儿行（core 口径 updated_at = 0）→ rowGuard {0,0}", () => {
    // `crates/wb-shift-core/src/modules/storage/sessions.rs` 对没有数据库行的会话写
    // `updated_at: 0`，所以孤儿行提交上去的指纹必须是 {0,0}，后端据此判 row-not-found。
    const orphan = makeSession("orphan", {
      rowStatus: "none",
      presence: "orphan",
      updatedAt: 0,
      files: 0,
      bytes: 0,
    });
    expect(sessionPathsTarget(orphan, "deleteRow").rowGuard).toEqual({ updatedAt: 0, deletedAt: 0 });
    expect(softDeletedRowTargets([orphan])).toEqual([]);
    expect(
      batchSessionPathsTargets([orphan], new Set(["orphan"]), "deleteRow")[0]?.rowGuard,
    ).toEqual({ updatedAt: 0, deletedAt: 0 });
  });

  it("rowGuard 缺失：回退 {updatedAt: 列表值, deletedAt: 0}，不抛", () => {
    const session = makeSession("s1");
    expect(resolveRowGuard(session)).toEqual({ updatedAt: 1_700_000_000_000, deletedAt: 0 });
    expect(() => sessionPathsTarget(session, "deleteRow")).not.toThrow();
  });

  it("updatedAt 为 NaN / undefined → 0，且 rowGuard.updatedAt 键仍存在", () => {
    const badValues: number[] = [Number.NaN, undefined as unknown as number];
    for (const bad of badValues) {
      // 两处都是坏值才该落到 0；只要列表值还可用就会回退到它（见下一条用例）。
      const session = makeSession("s1", {
        updatedAt: bad,
        rowGuard: { updatedAt: bad, deletedAt: 0 },
      });
      const target = sessionPathsTarget(session, "deleteRow");
      expect(target.rowGuard.updatedAt).toBe(0);
      const wire = JSON.parse(JSON.stringify(target)) as { rowGuard: { updatedAt?: number } };
      expect("updatedAt" in wire.rowGuard).toBe(true);
      expect(wire.rowGuard.updatedAt).toBe(0);
    }
  });

  it("rowGuard 里是坏值但列表值可用 → 回退列表值（不把整条 guard 判废）", () => {
    expect(
      resolveRowGuard(makeSession("s1", { rowGuard: { updatedAt: Number.NaN, deletedAt: Number.NaN } })),
    ).toEqual({ updatedAt: 1_700_000_000_000, deletedAt: 0 });
    // ±Infinity 同样不是有效指纹。
    expect(
      resolveRowGuard(
        makeSession("s1", {
          updatedAt: 0,
          rowGuard: { updatedAt: Number.POSITIVE_INFINITY, deletedAt: Number.NEGATIVE_INFINITY },
        }),
      ),
    ).toEqual({ updatedAt: 0, deletedAt: 0 });
  });

  it("合法指纹原样透传（`Number.isFinite` 兜底不改写真实值）", () => {
    expect(
      resolveRowGuard(
        makeSession("s1", { rowGuard: { updatedAt: 1795873544502, deletedAt: 1795873544600 } }),
      ),
    ).toEqual({ updatedAt: 1795873544502, deletedAt: 1795873544600 });
  });
});
