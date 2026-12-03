import type { LegacyGroupClass, LegacyImportSummary } from "@/lib/types";

/**
 * 旧版关联导入的**纯展示逻辑**：分类词表、计数装配、能否执行。
 *
 * 抽出来的原因与 `sections.ts` 相同：这些判断既要出现在卡片里，也要被用例直接锁住。
 * 放在组件里就只能靠渲染断言，改一个文案就得改测试。
 */

/** 四类分类 → 界面文案（顺序即展示顺序：先能导的，再跳过的，最后有损的）。 */
export const LEGACY_CLASS_ORDER: LegacyGroupClass[] = [
  "importable",
  "exists",
  "conflict",
  "baselineUnrecoverable",
];

export const LEGACY_CLASS_LABEL: Record<LegacyGroupClass, string> = {
  importable: "可导入",
  exists: "已存在（跳过）",
  conflict: "冲突（整体跳过）",
  baselineUnrecoverable: "历史进度不可恢复",
};

/** 分类的语义色调：可导入=中性强调，已存在=弱，冲突=警告，不可恢复=注意。 */
export const LEGACY_CLASS_TONE: Record<LegacyGroupClass, string> = {
  importable: "text-foreground",
  exists: "text-muted-foreground",
  conflict: "text-amber-600",
  baselineUnrecoverable: "text-amber-600",
};

/** 一类的计数（从汇总里取，避免界面自己再数一遍）。 */
export function classCount(
  summary: LegacyImportSummary,
  groupClass: LegacyGroupClass,
): number {
  switch (groupClass) {
    case "importable":
      return summary.importable;
    case "exists":
      return summary.exists;
    case "conflict":
      return summary.conflict;
    default:
      return summary.baselineUnrecoverable;
  }
}

/** 只返回计数非零的类（空类不占一行，避免「0 组冲突」这类噪音）。 */
export function nonEmptyClasses(summary: LegacyImportSummary): LegacyGroupClass[] {
  return LEGACY_CLASS_ORDER.filter((groupClass) => classCount(summary, groupClass) > 0);
}

/**
 * 本次会写入的组数（按用户的「是否导入历史进度不可恢复的组」选择）。
 *
 * 与 core 的口径一致：`importable` 恒导入；`baselineUnrecoverable` 只在勾选时导入
 * （勾选时也只写成员关系 + 仍能证明的那几对进度）。
 */
export function groupsToImport(
  summary: LegacyImportSummary,
  importUnrecoverable: boolean,
): number {
  return summary.importable + (importUnrecoverable ? summary.baselineUnrecoverable : 0);
}

/**
 * 确认按钮是否可用：没有任何可写入的组时禁用（点下去必然只得到「0 组」）。
 *
 * 注意 `conflict` / `exists` **不**让按钮可用：它们本来就不写盘，全是这两类时
 * 导入是一次空操作，让用户点只会以为「没生效」。
 */
export function canApply(
  summary: LegacyImportSummary,
  importUnrecoverable: boolean,
): boolean {
  return groupsToImport(summary, importUnrecoverable) > 0;
}

/** 回执里的一句话总结（成功 toast 与卡片正文共用同一句）。 */
export function reportSummaryLine(report: {
  importedGroups: number;
  importedMembers: number;
  skippedGroups: number;
  unrecoverableBaselines: number;
}): string {
  const base = `导入 ${report.importedGroups} 组 / ${report.importedMembers} 个成员，跳过 ${report.skippedGroups} 组`;
  if (report.unrecoverableBaselines <= 0) return base;
  return `${base}；${report.unrecoverableBaselines} 处历史同步进度不可恢复`;
}
