import { describe, expect, it } from "vitest";

import type { LegacyImportSummary } from "@/lib/types";

import {
  canApply,
  classCount,
  groupsToImport,
  nonEmptyClasses,
  reportSummaryLine,
} from "./legacy-import-state";

function summary(overrides: Partial<LegacyImportSummary> = {}): LegacyImportSummary {
  return {
    groups: 0,
    members: 0,
    importable: 0,
    exists: 0,
    conflict: 0,
    baselineUnrecoverable: 0,
    importableMembers: 0,
    recoverableBaselines: 0,
    unrecoverableBaselines: 0,
    ...overrides,
  };
}

describe("旧版关联导入的展示逻辑", () => {
  it("四类计数从汇总里取，不重数一遍", () => {
    const data = summary({ importable: 2, exists: 1, conflict: 3, baselineUnrecoverable: 4 });
    expect(classCount(data, "importable")).toBe(2);
    expect(classCount(data, "exists")).toBe(1);
    expect(classCount(data, "conflict")).toBe(3);
    expect(classCount(data, "baselineUnrecoverable")).toBe(4);
  });

  it("零计数的分类不占行", () => {
    const data = summary({ importable: 2, conflict: 1 });
    expect(nonEmptyClasses(data)).toEqual(["importable", "conflict"]);
  });

  it("会写入的组数随「是否导入不可恢复组」变化", () => {
    const data = summary({ importable: 2, baselineUnrecoverable: 3 });
    expect(groupsToImport(data, false)).toBe(2);
    expect(groupsToImport(data, true)).toBe(5);
  });

  it("只有已存在/冲突时不允许执行（点下去必然是空操作）", () => {
    const onlySkips = summary({ exists: 4, conflict: 2 });
    expect(canApply(onlySkips, true)).toBe(false);

    const withImportable = summary({ importable: 1, exists: 4 });
    expect(canApply(withImportable, false)).toBe(true);
  });

  it("不勾选时不可恢复组不让按钮变可用", () => {
    const data = summary({ baselineUnrecoverable: 2 });
    expect(canApply(data, false)).toBe(false);
    expect(canApply(data, true)).toBe(true);
  });

  it("回执文案把不可恢复的进度说清楚", () => {
    expect(
      reportSummaryLine({
        importedGroups: 2,
        importedMembers: 5,
        skippedGroups: 1,
        unrecoverableBaselines: 0,
      }),
    ).toBe("导入 2 组 / 5 个成员，跳过 1 组");
    expect(
      reportSummaryLine({
        importedGroups: 2,
        importedMembers: 5,
        skippedGroups: 1,
        unrecoverableBaselines: 3,
      }),
    ).toContain("3 处历史同步进度不可恢复");
  });
});
