import type { WbVariant } from "./account";

/**
 * 旧版关联导入（issue #58）的载荷类型：与 `wb-shift-core` 的 `legacy_import` 结构对齐
 * （camelCase，serde 直出），四类分类的词表与 `LegacyGroupClass` 逐字一致。
 */

/** 单组的导入分类。 */
export type LegacyGroupClass =
  | "importable"
  | "exists"
  | "conflict"
  | "baselineUnrecoverable";

/** 其它宿主（VS Code 插件 / CodeBuddy IDE）的旧关联记录：只读识别，本轮不导入。 */
export interface LegacyNamespacePeek {
  /** 稳定标识：`vscodeExt` / `codebuddyIde`。 */
  namespace: string;
  /** 界面直接展示的宿主名。 */
  label: string;
  groups: number;
  members: number;
  /** 文件在但读不通时为 false。 */
  readable: boolean;
}

/** 首次检测结果（只读，不写任何文件）。 */
export interface LegacyLinkImportStatus {
  found: boolean;
  legacyRoot: string;
  groups: number;
  members: number;
  baselineFiles: number;
  /** 旧主表声明的格式版本；认不出来时 null。 */
  storeVersion: number | null;
  otherNamespaces: LegacyNamespacePeek[];
  /** 上一次导入是否中断（重开应用后据此提示「可以再跑一次」）。 */
  pendingImport: boolean;
  /** 用户是否点过「稍后再看」。 */
  noticeDismissed: boolean;
}

/** 单组的分类结果。 */
export interface LegacyGroupPreview {
  groupId: string;
  variant: WbVariant;
  createdAt: number;
  members: number;
  pairBases: number;
  /** 能证明、会一起写入的同步进度条数。 */
  recoverableBaselines: number;
  class: LegacyGroupClass;
  /** 可读理由（界面原样展示）。 */
  reason: string;
}

/** 汇总计数。 */
export interface LegacyImportSummary {
  groups: number;
  members: number;
  importable: number;
  exists: number;
  conflict: number;
  baselineUnrecoverable: number;
  importableMembers: number;
  recoverableBaselines: number;
  unrecoverableBaselines: number;
}

/** 分类预览载荷。 */
export interface LegacyLinkImportPreview {
  found: boolean;
  legacyRoot: string;
  storeVersion: number | null;
  otherNamespaces: LegacyNamespacePeek[];
  pendingImport: boolean;
  noticeDismissed: boolean;
  groups: LegacyGroupPreview[];
  summary: LegacyImportSummary;
}

/** 执行回执。 */
export interface LegacyLinkImportReport {
  importedGroups: number;
  importedMembers: number;
  importedBaselines: number;
  /** 因为新版已有等价内容而跳过的组数（幂等口径）。 */
  alreadyPresentGroups: number;
  /** 因为冲突而整体跳过的组数。 */
  conflictGroups: number;
  /** 历史进度不可恢复的组数（其中已导入的也计入 importedGroups）。 */
  unrecoverableGroups: number;
  /** 无法证明、没有写入的同步进度条数。 */
  unrecoverableBaselines: number;
  skippedGroups: number;
  skippedMembers: number;
  /** 是否清掉了上次中断留下的中间态标记。 */
  pendingCleared: boolean;
}
