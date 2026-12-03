import type {
  DiscardedSessionWrite,
  LegacyLinkImportPreview,
  LegacyLinkImportReport,
  LegacyLinkImportStatus,
  PendingSessionWrite,
  Session,
  SessionCopyReport,
  SessionCopyPreview,
  SessionLinksPreview,
  SessionSyncMode,
  SessionGroupAllSafeReport,
  SessionGroupClient,
  SessionGroupList,
  SessionGroupDetail,
  SessionGroupPairPreview,
  SessionGroupActionReport,
  SessionGroupPruneReport,
  SessionLinkRepairReport,
  WbVariant,
} from "../types";
import { DEMO_UNAVAILABLE_MESSAGE, demoModeEnabled } from "../demo-mode";
import { call, variantArgs } from "./core";

/** 当前登录态的会话列表；`variant` 缺省为国内版。 */
export function listSessions(variant?: WbVariant): Promise<{
  sessions: Session[];
  current: string | null;
}> {
  return call("list_sessions", variantArgs(variant));
}

/** 指定账号名下的会话列表（会话管理页的源账号视角）；账号不存在时后端返回明确错误。 */
export function listAccountSessions(accountId: string, client?: SessionGroupClient): Promise<{
  /** 插件侧会话没有 `cwd`（只有 `workspaceHash`）：调用方补齐默认值后再交给会话树。 */
  sessions: (Omit<Session, "cwd"> & { cwd?: string })[];
  current: string | null;
  variant?: WbVariant;
  /** 插件侧：插件数据仓根目录（`null` = 未找到目录，与「该账号无会话」区分）。 */
  dataRoot?: string | null;
  sourceUid?: string;
}> {
  return call("list_account_sessions", { accountId, ...(client ? { client } : {}) });
}

/**
 * 跨档把会话从**显式源账号**复制到**显式目标账号**（会话管理页用）。
 *
 * 与 `copySessions` 同形，只多一个 `sourceAccountId`：源可为国内版或国际版账号，
 * 不再要求源是当前登录账号；报告另带 `sourceVariant` / `targetVariant`。
 *
 * `copyMemory` 为复制弹窗里**默认不勾**的「同时复制工作记忆（MEMORY.md）」：
 * 不勾时请求体不带该字段（后端缺省 false），后端连源文件都不读。
 *
 * `migrateSessionIds` 是用户**显式勾选迁移**的会话（issue #59）：命中的改归属、保留原 id，
 * 源账号不再显示；不传时请求体不带该字段，行为与改造前逐字一致（全部按复制处理）。
 */
export function copySessionsCross(
  sourceAccountId: string,
  targetAccountId: string,
  sessionIds: string[],
  ignoreAuxData?: boolean,
  copyMemory?: boolean,
  dropDamagedLines?: boolean,
  migrateSessionIds?: string[],
): Promise<SessionCopyReport & { variant?: WbVariant }> {
  return call("copy_sessions_cross", {
    sourceAccountId,
    targetAccountId,
    sessionIds,
    // 只由「仍然复制（不带用量与中断记录）」传 true：忽略后不会后台补写账本。
    ...(ignoreAuxData ? { ignoreAuxData: true } : {}),
    // 只由用户勾选「同时复制工作记忆」时传 true：不勾就不产生任何读文件动作。
    ...(copyMemory ? { copyMemory: true } : {}),
    // 只由二次确认框的「跳过并继续」传 true：缺省 false 时坏行照旧拒绝（fail-closed）。
    ...(dropDamagedLines ? { dropDamagedLines: true } : {}),
    // 只在用户逐条勾选迁移时传：空数组等于没勾，请求体不带该字段（缺省仍是复制）。
    ...(migrateSessionIds && migrateSessionIds.length > 0
      ? { migrateSessionIds }
      : {}),
  });
}

/**
 * 预览勾选的会话「这次会复用还是新增」以及能否迁移（只读，issue #59）。
 *
 * `sourceAccountId` 不传表示来源是当前登录账号（切号弹窗视角）；传了按跨档入口处理
 * （会话管理页视角）。返回的 `plan` / `migration` 全部由后端判定，前端不得自行推断。
 */
export function previewSessionCopy(
  targetAccountId: string,
  sessionIds: string[],
  sourceAccountId?: string,
): Promise<SessionCopyPreview> {
  return call("preview_session_copy", {
    targetAccountId,
    sessionIds,
    ...(sourceAccountId ? { sourceAccountId } : {}),
  });
}

/**
 * 预览「当前账号 → 目标账号」可同步的关联会话（只读）。
 *
 * 默认勾选与可选模式都来自后端：前端只按 `defaultChecked` / `availableModes` 渲染，
 * 不自行扩大权限。`variant` 缺省由后端取目标账号自身档位。
 */
export function sessionLinksPreview(
  targetAccountId: string,
  variant?: WbVariant,
): Promise<SessionLinksPreview> {
  const args: Record<string, unknown> = { targetAccountId };
  if (variant === "ai") args.variant = variant;
  return call("session_links_preview", args);
}

export function listSessionGroups(client: SessionGroupClient, variantScope?: WbVariant): Promise<SessionGroupList> {
  return call("list_session_groups", { client, ...(variantScope ? { variantScope } : {}) });
}

export function getSessionGroup(client: SessionGroupClient, groupId: string, variantScope?: WbVariant): Promise<SessionGroupDetail> {
  return call("get_session_group", { client, groupId, ...(variantScope ? { variantScope } : {}) });
}

export function previewSessionGroupPair(args: {
  client: SessionGroupClient;
  groupId: string;
  sourceMemberId: string;
  targetMemberId: string;
  variantScope?: WbVariant;
}): Promise<SessionGroupPairPreview> {
  return call("preview_session_group_pair", args as unknown as Record<string, unknown>);
}

export function syncSessionGroupPair(args: {
  client: SessionGroupClient;
  groupId: string;
  sourceMemberId: string;
  targetMemberId: string;
  previewToken: string;
  mode: SessionSyncMode;
  variantScope?: WbVariant;
  /** 已获用户授权（确认框）时传 `true`：插件侧运行中允许关闭并重开 VS Code。 */
  restart?: boolean;
}): Promise<SessionGroupActionReport> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("sync_session_group_pair", args as unknown as Record<string, unknown>);
}

export function syncSessionGroupUnify(args: {
  client: SessionGroupClient;
  groupId: string;
  sourceMemberId: string;
  targets: { targetMemberId: string; previewToken: string; mode: SessionSyncMode }[];
  /** 已获用户授权（确认框）时传 `true`：插件侧运行中允许关闭并重开宿主（VS Code / JetBrains IDE）。 */
  restart?: boolean;
}): Promise<SessionGroupActionReport> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("sync_session_group_unify", args as unknown as Record<string, unknown>);
}

export function syncSessionGroupSafeBatch(client: SessionGroupClient, groupId: string, variantScope?: WbVariant, restart?: boolean): Promise<SessionGroupActionReport> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("sync_session_group_safe_batch", { client, groupId, ...(variantScope ? { variantScope } : {}), ...(restart ? { restart: true } : {}) });
}

/**
 * 跨组安全批量同步：一次把多个关联组的「可安全快进副本」同步完。
 *
 * `groupIds` 由页面用 `selectSyncAllCandidates` 从列表载荷筛出（`summaryStatus === "behind"`）；
 * 后端逐组重算安全来源并复核，分歧组整组跳过（原因在报告的 `skippedGroups` 里），
 * 编辑器生命周期全程只关 / 开一次。`restart` 只在确认框授权后传 `true`。
 */
export function syncAllSessionGroupsSafe(
  client: SessionGroupClient,
  groupIds: string[],
  variantScope?: WbVariant,
  restart?: boolean,
): Promise<SessionGroupAllSafeReport> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("sync_all_session_groups_safe", {
    client,
    groupIds,
    ...(variantScope ? { variantScope } : {}),
    restart: restart === true,
  });
}

export function addSessionGroupMember(args: {
  client: SessionGroupClient;
  groupId: string;
  sourceMemberId: string;
  targetAccountId: string;
  variantScope?: WbVariant;
  /** 已获用户授权（确认框）时传 `true`：插件侧运行中允许关闭并重开 VS Code。 */
  restart?: boolean;
}): Promise<{ status: "linked" | "alreadyLinked" | "copiedUnlinked" | "failed"; editorError?: string; restartedEditor?: boolean; /** 内容缺失 / 索引丢失而被跳过的会话。 */ skipped?: { id: string; error: string }[]; [key: string]: unknown }> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("add_session_group_member", args as unknown as Record<string, unknown>);
}

/**
 * 编辑器 / IDE：把来源账号的勾选会话复制到目标账号并登记关联（无现成组则新建关联组）。
 *
 * `variantScope` 只有 CodeBuddy IDE 需要（`cn` / `ai` 决定运行态判定与关联组的档位）；
 * **其余客户端不传该字段**（与 `listAccountSessions` 的 `client` 同一写法）：桌面端 invoke
 * 与 HTTP 请求体的「缺省」必须逐字一致，值一律不靠序列化阶段的 `undefined` 丢弃来保证。
 */
export function copyLinkedSessions(args: {
  client: SessionGroupClient;
  sourceAccountId: string;
  targetAccountId: string;
  sessionIds: string[];
  /** 仅 CodeBuddy IDE：当前页面选中的档位。 */
  variantScope?: WbVariant;
  /** 已获用户授权（确认框）时传 `true`：运行中允许关闭并重开 VS Code / JetBrains IDE。 */
  restart?: boolean;
}): Promise<{ status: "linked" | "alreadyLinked" | "copiedUnlinked" | "failed"; editorError?: string; restartedEditor?: boolean; [key: string]: unknown }> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  const { client, sourceAccountId, targetAccountId, sessionIds, variantScope, restart } = args;
  return call("copy_linked_sessions", {
    client,
    sourceAccountId,
    targetAccountId,
    sessionIds,
    ...(variantScope ? { variantScope } : {}),
    restart: restart === true,
  });
}

/**
 * 取消关联：把成员从会话组移除（只解除管理关系，不删除账号内的会话内容）。
 *
 * `groupRemoved` 表示移除后组内已无成员，该组已被删除。
 */
export function unlinkSessionGroupMember(args: {
  client: SessionGroupClient;
  groupId: string;
  memberId: string;
  variantScope?: WbVariant;
}): Promise<{ status: "removed" | "groupRemoved"; client: SessionGroupClient; groupId: string; memberId: string; remaining: number }> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("unlink_session_group_member", args as unknown as Record<string, unknown>);
}

/**
 * 删除会话组：组内所有成员一起解除关联（只解除管理关系，不删除账号内的会话内容）。
 */
export function deleteSessionGroup(args: {
  client: SessionGroupClient;
  groupId: string;
  variantScope?: WbVariant;
}): Promise<{ status: "groupRemoved"; client: SessionGroupClient; groupId: string; removed: number }> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("delete_session_group", args as unknown as Record<string, unknown>);
}

/**
 * 批量删除关联组：整批**一次**存储锁、**一次**写盘（issue #54）。
 *
 * 语义与 {@link deleteSessionGroup} 完全一致：只解除管理关系，不删除账号内的会话内容。
 * 未知 id（并发删除、切换过客户端）不报错，回报在 `notFound` 里，`deleted` 才是真正删掉的。
 */
export function deleteSessionGroups(args: {
  client: SessionGroupClient;
  groupIds: string[];
  variantScope?: WbVariant;
}): Promise<{
  status: "groupsRemoved";
  client: SessionGroupClient;
  deleted: string[];
  notFound: string[];
  /** 被删除组内的成员总数（「共解除 N 个账号的关联」）。 */
  removed: number;
}> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  const { client, groupIds, variantScope } = args;
  return call("delete_session_groups", {
    client,
    groupIds,
    ...(variantScope ? { variantScope } : {}),
  });
}

/**
 * 批量清理失效关联组：组内**所有**成员指向的会话都已不存活时才删整组。
 *
 * `dryRun: true` 只统计不写盘（页面先用它取数量再弹确认框）；`dryRun: false` 会先备份
 * 关联记录再写盘。只删除关联关系，不删除任何账号内的会话内容。
 */
export function pruneSessionGroups(args: {
  client: SessionGroupClient;
  variantScope?: WbVariant;
  dryRun: boolean;
}): Promise<SessionGroupPruneReport> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("prune_session_groups", args as unknown as Record<string, unknown>);
}

/**
 * 修复同步记录：摘除引用了不存在成员的配对基线并落盘。
 *
 * 只清理失效的同步进度，不动任何会话内容；没有可修条目时不写盘。
 * 结构性损坏返回明确错误（不猜、不覆盖）。
 */
export function repairSessionLinks(args: {
  client: SessionGroupClient;
  variantScope?: WbVariant;
}): Promise<SessionLinkRepairReport> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("repair_session_links", args as unknown as Record<string, unknown>);
}

/**
 * 未完成的会话写入（只读）。
 *
 * 操作目录跨档共用：返回的每项自带 `variant`，不按当前档位过滤。
 */
export async function pendingSessionWrites(): Promise<PendingSessionWrite[]> {
  const result = await call<{ items: PendingSessionWrite[] }>("session_pending_writes", {});
  return result.items;
}

/**
 * 结束一次未完成的同步写入。
 *
 * 只改操作记录：不碰正文、不碰目标会话行；后端会拒绝不该由用户放弃的现场
 * （例如「正文本就是本次写入的内容，下次切号会自动补完」），错误文案直接展示。
 */
export function discardSessionWrite(operationId: string): Promise<DiscardedSessionWrite> {
  return call("session_discard_write", { operationId });
}

// ---------------------------------------------------------------------------
// 旧版关联导入（issue #58）
// ---------------------------------------------------------------------------

/**
 * 首次检测：只回答「有没有旧版关联数据、多少组多少成员」，不写任何文件。
 *
 * 界面用它决定要不要提示一次；提示可以被「稍后再看」关掉，但关掉只是不再主动提示，
 * 设置页的手动入口照旧可用。
 */
export function legacyLinkImportStatus(
  client: SessionGroupClient = "workbuddy",
): Promise<LegacyLinkImportStatus> {
  return call("legacy_link_import_status", { client });
}

/**
 * 分类预览：四类分组 + 汇总计数 + 待写入规模（只读）。
 *
 * 「能不能导」由后端一处判定，前端只负责展示；执行时后端会重新算一遍，
 * 因此预览与执行不会因为中间状态变化而各说一套。
 */
export function legacyLinkImportPreview(
  client: SessionGroupClient = "workbuddy",
): Promise<LegacyLinkImportPreview> {
  return call("legacy_link_import_preview", { client });
}

/**
 * 执行导入：写入关联组与（能证明的）配对同步进度。
 *
 * `importUnrecoverable` 决定是否连「历史进度不可恢复」的组一起导入——那些组的成员关系
 * 仍会保留，只是不写同步进度。后端可中断、可重试、幂等：重复导入计入 `alreadyPresentGroups`
 * 而不是把同一批组写两遍。
 */
export function legacyLinkImportApply(args: {
  client?: SessionGroupClient;
  importUnrecoverable: boolean;
}): Promise<LegacyLinkImportReport> {
  if (demoModeEnabled) return Promise.reject(new Error(DEMO_UNAVAILABLE_MESSAGE));
  return call("legacy_link_import_apply", {
    client: args.client ?? "workbuddy",
    importUnrecoverable: args.importUnrecoverable,
  });
}

/** 记下「稍后再看」：只影响是否再主动提示，不影响能否导入。 */
export function legacyLinkImportDismiss(
  client: SessionGroupClient = "workbuddy",
): Promise<{ dismissed: boolean }> {
  return call("legacy_link_import_dismiss", { client });
}
