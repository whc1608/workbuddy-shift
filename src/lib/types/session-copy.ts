/**
 * 会话**复制 / 迁移 / 同步报告**契约：复制回执、归档回执、迁移结果、复制与同步预览、
 * 同步执行报告、未完成的会话写入。
 *
 * 从 `session.ts` 按域拆出（原文件已达 687 行、阈值 700，见 `docs/ARCHITECTURE.md` 豁免表）：
 * 这些形状对应的是「一次写入/同步动作的结果」，与 `session-link.ts` 的「关联组目录与成员
 * 现状」是两种变化原因。`session.ts` 仍是重导出桶，调用点的导入路径不变。
 */

import type { WbVariant } from "./account";

/** 临时备份的清理状态：cleaned 已回收；pending 已保留待下次维护重试；legacyRetained 旧操作无生命周期记录。 */
export type SessionBackupCleanupState = "cleaned" | "pending" | "legacyRetained";

/**
 * 临时备份残留（待清理 / 待恢复）：复制、同步、恢复报告共用同一结构。
 * `cleanupPending` 表示已完成但本轮没清理成功（下次切号重试）；`needsRecovery`
 * 表示必须保留材料、需要恢复流程或人工确认。
 */
export interface TemporaryFileInfo {
  operationId: string;
  sessionId?: string;
  title?: string;
  state: "cleanupPending" | "needsRecovery";
  reason: string;
}

/** 本次新建的副本（目标 UUID 由后端预分配）。 */
export interface CopyResult {
  id: string;
  newId: string;
  groupId: string;
  /** 待清理位置（已清理为 null）；仅表示待清理，不是可撤销备份。 */
  backup: string | null;
  /** 成功后立即清理：cleaned 已回收 / pending 待下次维护重试；旧后端可能缺字段。 */
  cleanupState?: SessionBackupCleanupState;
  /** 清理失败原因（`cleanupState` 为 pending 时有值）。 */
  cleanupError?: string;
  /**
   * 源会话正文有坏行、复制时做过容错处理时的人话说明（如「源会话末尾有 1 条不完整记录
   * （第 1000 行），已跳过」）。缺字段表示源正文一次校验通过，副本与原会话逐字同源。
   */
  sourceRepaired?: string;
  /**
   * 目标客户端缺账本表/列，副本不含会话用量。不算失败，只说明原因。
   *
   * R6-08：复制**默认不再搬历史消耗**（历史消耗归来源账号，副本只记录自己的新增），
   * 所以副本的「共消耗」显示 0 或偏少都属于预期；账号级消耗请看「积分统计」。
   */
  auxNote?: string;
  /**
   * 空间归属诊断（同一字段承载两种语义，文案由后端给出，前端只展示）：
   * 1) 目标账号有多个空间绑定同一目录，本次按目录新建了分组（不是串组）；
   * 2) 源会话本来有项目归属，但目标账号里既没能定位、也没能新建项目分组，
   *    副本未归入任何项目（源会话本身没有项目时不发这条说明）。
   * 缺字段表示副本的项目归属没有需要解释的异常。
   */
  spaceNote?: string;
}

/** 目标账号上已有真实有效的副本：复用而不是重复复制。 */
export interface LinkedCopyResult {
  id: string;
  sessionId: string;
  groupId: string;
  /**
   * 这一对是怎么来的（issue #61 的方案 2 安全边界）：
   * - `existing`：关联主表里本来就有（本次什么都没改）；
   * - `claimedNow`：本次才把目标账号里「内容相同但从未关联」的既有会话认领进组。
   *
   * 缺省按 `existing` 处理：旧后端不说，就不能当成「本次新认领」去补归档。
   */
  claim?: "existing" | "claimedNow";
}

/**
 * 一对被补齐归档的会话（issue #61 方案 2）。
 *
 * 归档动作本身由后端走既有的 `statusOnly` 链路完成（写前复核 + 条件更新 + 备份），
 * 前端只负责按计数与原因如实回显。
 */
export interface SessionArchiveItem {
  groupId: string;
  /** 来源账号的会话 id。 */
  sourceSessionId: string;
  /** 目标账号的会话 id（被归档的那一份）。 */
  targetSessionId: string;
}

/** 已归档项：`noop` 表示目标本来就是 `archived`，本次没有重复写入。 */
export interface SessionArchiveDoneItem extends SessionArchiveItem {
  noop?: boolean;
  reason?: string;
}

/** 待同步项：来源侧还没归档，等它归档后再同步即可补齐（不是错误）。 */
export interface SessionArchivePendingItem extends SessionArchiveItem {
  reason: string;
}

/** 跳过项：本次不能补归档，附原因（目标状态不在终态白名单、缺列、行缺失、正文不可验证等）。 */
export interface SessionArchiveSkippedItem extends SessionArchiveItem {
  reason: string;
}

/**
 * 「认领后补齐归档」的回执（`SwitchResult.sessionArchive`）。
 *
 * 只在确认页勾选了那一个选项时出现；字段恒存在，空数组表示没有对应项。
 */
export interface SessionArchiveReport {
  /** 真正进入归档链路的会话对数（不含已跳过的）。 */
  attempted: number;
  archived: SessionArchiveDoneItem[];
  /** 待同步：来源未归档，用户归档后再同步即可补齐。 */
  pending: SessionArchivePendingItem[];
  skipped: SessionArchiveSkippedItem[];
  /** 链路级失败（组标识可能缺失）；与 `sessionSync.errors` 同形。 */
  errors: { groupId?: string; sourceSessionId?: string; targetSessionId?: string; error: string }[];
  needsRecovery?: boolean;
  temporaryFiles?: TemporaryFileInfo[];
}

/**
 * 工作记忆（`MEMORY.md`）跨账号同步结果（issue #209）。
 *
 * 只由复制弹窗里**默认不勾**的「同时复制工作记忆」触发；未勾选时报告里不出现 `memory`
 * 字段（后端连源文件都不读）。同步口径是**只追加不覆盖**：按行去重后把目标缺失的行
 * 追加到末尾，目标已有内容逐字保留。
 */
export interface SessionMemoryReport {
  /** 本次追加到目标账号的行数（`0` 表示无需同步或已是最新）。 */
  appendedLines: number;
  /** 非致命失败原因；缺字段表示正常（工作记忆不影响复制结果）。 */
  skippedReason?: string;
}

/** 切换时的会话复制报告；复制失败时后端只回 `error`（切换本身仍继续）。 */
export interface SessionCopyReport {
  sourceUid?: string;
  targetUid?: string;
  /** 跨档复制时带两侧档位；同档复制不出现这两个字段。 */
  sourceVariant?: WbVariant;
  targetVariant?: WbVariant;
  copied?: CopyResult[];
  alreadyLinked?: LinkedCopyResult[];
  /** 本次迁移成功的会话（只在真的迁移了才出现该字段）。 */
  migrated?: MigratedCopyResult[];
  errors?: { id: string; error: string }[];
  /** 仍有未完成的会话写入时为 true（失败项可重试，不会产生第二个副本）。 */
  needsRecovery?: boolean;
  /**
   * 有会话因「账本（用量 + 中断记录）写入失败」而整次失败时为 true：
   * 前端据此给「仍然复制（不带用量与中断记录）」的显式忽略入口。
   *
   * R6-08 起正常复制路径就不再搬 `session_usage`，这个入口只剩**失败兜底**一种用途
   * （让用户先拿到正文）；旧后端仍可能下发该字段，前端保持兼容。
   */
  canIgnoreAux?: boolean;
  /** 可忽略失败的会话 id（与 `errors` 一一对应，仅供「仍然复制」按钮使用）。 */
  auxFailed?: string[];
  /**
   * 本次请求带了显式忽略：副本不含历史消耗，不会后台补写。
   *
   * R6-08：正常复制的默认行为已经是「不搬历史消耗」（历史消耗归来源账号，
   * 副本只记录自己的新增），副本的「共消耗」显示 0 或偏少都属于预期。
   */
  auxSkipped?: boolean;
  /** 本次请求由恢复重放补完的会话 id（重试「仍然复制」时它们不会出现在 copied 里）。 */
  recovered?: string[];
  /** 临时备份残留（待清理/待恢复）；无异常时为空数组。 */
  temporaryFiles?: TemporaryFileInfo[];
  /** 工作记忆同步结果：只在勾选「同时复制工作记忆」时出现。 */
  memory?: SessionMemoryReport;
  error?: string;
}

/**
 * 会话迁移结果（issue #59）：只出现在**用户显式勾选迁移**的那几条上。
 *
 * `sessionId` 恒等于 `id`（迁移保留原 id，源账号不再显示），与复制项的 `newId` 语义相反。
 */
export interface MigratedCopyResult {
  id: string;
  sessionId: string;
  groupId: string;
  /** 待清理位置（已清理为 null）。 */
  backup?: string | null;
  cleanupState?: string;
  cleanupError?: string;
}

/**
 * 复制 / 迁移预览的单条判定（`reuse` 表示执行后新增副本数为 0）。
 *
 * 三档分类是后端契约，前端只渲染、不自行推断：
 * - `reuse`：目标账号已有这条会话，本次只登记关联；
 * - `expected_new`：首次到该目标账号，执行会新增一份；
 * - `needs_review`：证据不足（改名、正文分歧、成员失效…），执行结果不确定。
 */
export type SessionCopyPlan = "reuse" | "expected_new" | "needs_review";

/** 一条会话的迁移资格（`allowed = false` 时必须展示 `reason`，由后端给原因）。 */
export interface SessionMigrationOffer {
  allowed: boolean;
  reasonCode: string;
  reason: string;
}

/** 预览里的一条：判定分类 + 迁移资格。 */
export interface SessionCopyPreviewItem {
  id: string;
  title: string;
  cwd: string;
  plan: SessionCopyPlan;
  reasonCode: string;
  reason: string;
  migration: SessionMigrationOffer;
}

/** 预览汇总计数（用于底部摘要与提示行）。 */
export interface SessionCopyPreviewSummary {
  reuse: number;
  expectedNew: number;
  needsReview: number;
  /** 可迁移条数（只有 `expected_new` 且证据齐全才算）。 */
  migratable: number;
}

/** 预览载荷（只读）：能力不满足时 `items` 为空，前端不应展示任何判定。 */
export interface SessionCopyPreview {
  supported: boolean;
  sourceUid?: string;
  targetUid?: string;
  sourceVariant?: WbVariant;
  targetVariant?: WbVariant;
  items: SessionCopyPreviewItem[];
  summary: SessionCopyPreviewSummary;
}

/** 切换前对未完成会话写入的恢复结果。 */
export interface SessionRecoveryReport {
  recovered: number;
  abandoned: number;
  needsRecovery: { operationId: string; reason: string; retryable: boolean }[];
  /** 临时备份残留（待清理/待恢复）；无异常时为空数组。 */
  temporaryFiles?: TemporaryFileInfo[];
}

// ---------------------------------------------------------------------------
// 会话同步（关联组）：预览与执行契约，与 core / Tauri / HTTP 三端同形
// ---------------------------------------------------------------------------

/**
 * 同步判定结果（design §3.2 优先级表）：
 * `identical` 两边一致、`fastForward` 有新增可同步、`ahead` 仅目标账号有更新、
 * `diverge` 两边都改过需显式覆盖、`unknown` 无法确认。
 */
export type SessionSyncVerdict = "identical" | "fastForward" | "ahead" | "diverge" | "unknown";

/** 同步写入模式：只有后端 `availableModes` 里给出的模式才允许提交。 */
export type SessionSyncMode = "fastForward" | "overwrite" | "unifyOverwrite" | "statusOnly";

/** 一条同步选择：与预览凭据绑定，执行时后端会重新校验。 */
export interface SessionSyncSelection {
  groupId: string;
  previewToken: string;
  mode: SessionSyncMode;
}

/** 已同步的关联组（保留目标 sessionId 与标题）。 */
export interface SessionSyncResultItem {
  groupId: string;
  status: "synced";
  verdict: SessionSyncVerdict;
  mode: SessionSyncMode;
  sourceSessionId: string;
  targetSessionId: string;
  recordCount: { source: number; targetBefore: number; target: number };
  updatedAt: number;
  /** 待清理位置（已清理为 null）；旧操作可能仍返回目录路径。 */
  backup: string | null;
  backupManifest: string | null;
  /** 成功后立即清理：cleaned 表示临时备份已回收；pending 表示待下次维护重试。 */
  cleanupState?: SessionBackupCleanupState;
  cleanupError?: string;
  message: string;
}

/** 被跳过的关联组：`reasonCode` 为 previewStale 时说明预览已过期，不得显示为成功。 */
export interface SessionSyncSkippedItem {
  groupId: string;
  status: "skipped";
  reasonCode: string;
  message: string;
  verdict: SessionSyncVerdict | null;
}

/**
 * 因**批次级**问题没有执行的副本（`reasonCode: "batchAborted"`）。
 *
 * 「没跑」与「跑了但失败」必须分开：前者一个字节都没被写过，混进 `errors` 的计数会让用户
 * 以为「又多了 N 个失败」。`message` 说明为什么没跑、以及是哪个共享前置条件不成立。
 */
export interface SessionSyncNotAttemptedItem {
  groupId?: string;
  title?: string;
  targetMemberId?: string;
  reasonCode?: string;
  message: string;
}

/** 同步执行报告；`errors` 里可能是整批被拒（无 groupId）。 */
export interface SessionSyncReport {
  synced: SessionSyncResultItem[];
  skipped: SessionSyncSkippedItem[];
  errors: { groupId?: string; targetMemberId?: string; reasonCode?: string; error: string }[];
  /**
   * 批次级问题导致没有执行的副本：批量回执才会带，单组回执缺省。旧后端不返回该字段，
   * 所以可选 + 调用方按空数组兜底。
   */
  notAttempted?: SessionSyncNotAttemptedItem[];
  /** 仍有未完成/无法安全恢复的会话写入时为 true。 */
  needsRecovery?: boolean;
  /**
   * `needsRecovery` 为真时的细分口径，决定提示等级（error / info）：
   *
   * - `"blocking"`：关系表/操作日志损坏，或恢复流程判定现场不可解释——必须人工处理；
   * - `"retryable"`：只剩可重试的未完成写入（瞬时 IO、本轮刚产生的记录），
   *   下次同步会自动重试，不需要用户动手。
   *
   * 只在 `needsRecovery` 为真时下发。**缺省按 `"blocking"` 处理**：旧后端没有该字段，
   * 保守起见不能把它当成「可自动自愈」，否则真实的人工处理现场会被降级成 info。
   */
  recoveryKind?: "blocking" | "retryable";
  /**
   * 上次未完成但**可重试**的写入条数（瞬时 IO，下次同步会自动处理）。
   *
   * 与 `needsRecovery` 分开口径：可重试项不需要用户动手，不能报成「需要恢复」。
   * 只在 > 0 时下发（旧后端没有该字段，按 0 处理）。
   */
  retryableRecovery?: number;
  /** 临时备份残留（待清理/待恢复）；无异常时为空数组。 */
  temporaryFiles?: TemporaryFileInfo[];
}

/** 一条未完成的会话写入（设置页「未完成的写入」）。 */
export interface PendingSessionWrite {
  operationId: string;
  /** `sync`（同步）或 `copy`（复制）。 */
  kind: string;
  targetSessionId: string;
  /** 目标会话标题；会话行已不存在时为 `null`。 */
  title: string | null;
  variant: WbVariant;
  updatedAt: number;
  lastError: string | null;
  /** 是否可「结束这次写入」：复制的中断记录牵涉新建的会话行，不提供。 */
  discardable: boolean;
}

/** 「结束这次写入」的结果。 */
export interface DiscardedSessionWrite {
  operationId: string;
  /** 是否保留了备份（`true` 时维护入口会继续把这条备份列为待确认）。 */
  backupKept: boolean;
  /** 结束后的状态说明，可直接展示。 */
  note: string;
}
