/**
 * 清理结果的解释层（R7-05 / R7-06）。
 *
 * 响应里的 `skipped[]` 与 `failures[]` 是给程序看的原因码，直接抛给用户只会得到
 * 「2 项失败」这种没有信息量的话。本模块把它们翻成两句人话，规则与 B 轨实现的
 * 原因码一一对应（见下），且**不锁死字面量**：wire 契约上 `reason` 仍是 `string`，
 * 新增原因码时前端不会撒谎，只会回落成「N 项被跳过」。
 *
 * 路径级（带 `path`）：`missing-path` / `out-of-root` / `shape-mismatch` /
 * `kind-mismatch` / `missing` / `symlink` / `fingerprint-mismatch`。
 * 行级（带 `sessionId`）：`row-guard-mismatch` / `row-guard-invalid` / `row-not-found` /
 * `row-unavailable`。
 *
 * 一条最容易写错的措辞：`row-not-found` **不等于「什么都没做」** —— 它表示「行本来
 * 就没有」，文件通常是成功移走的（看 `movedSessionIds`）。写「未清理」会让用户以为
 * 点了没反应，所以按「文件是否真的移走」分成两句话。
 *
 * `row-guard-invalid`（调用方给的指纹畸形）与它**完全同构**，不许写成一刀切：
 * 被跳过的永远只有「删数据库行」这一步，文件仍按三项指纹正常处理 —— 所以「文件已清理 /
 * 未移动」也必须按 `movedSessionIds` 分两支，否则其中一支必然撒谎。
 *
 * 第二条同样容易踩：`missing` **不等于**「被安全校验拦下」 —— 它表示 dry-run 之后、
 * execute 之前文件自己没了（日志轮转、客户端清理缓存）。混进「形状 / 安全校验」桶里
 * 会让用户以为出了安全问题，所以单独成句。
 */

import type { StorageCleanResult, StorageCleanSkipped } from "@/lib/types";

/** 指纹不符：列表加载后文件被改动过（多半是客户端在跑）。 */
const FINGERPRINT_MISMATCH = "fingerprint-mismatch";
/** 计划之后、执行之前文件已经不存在（日志轮转 / 客户端自己删掉）。 */
const MISSING = "missing";
/** 行本来就不存在（孤儿行 / 已被客户端删掉）。 */
const ROW_NOT_FOUND = "row-not-found";
/**
 * 调用方给的指纹畸形（缺 `updatedAt` / 不是整数），后端无法核对这一行。
 * 语义：只跳过「删数据库行」，**文件仍按各项指纹正常移动**。
 */
const ROW_GUARD_INVALID = "row-guard-invalid";

/**
 * `skipped[]` → 一句人话；没有跳过项返回 `null`。
 *
 * @param movedSessionIds `movedSessionIds`：用来判断 `row-not-found` 与
 *   `row-guard-invalid` 的那条会话文件到底移走了没有（移走了就该说「已清理」，
 *   而不是「未清理」）。
 */
export function summarizeSkipped(
  skipped: readonly StorageCleanSkipped[],
  movedSessionIds: readonly string[] = [],
): string | null {
  if (skipped.length === 0) return null;
  const moved = new Set(movedSessionIds);
  let filesChanged = 0;
  let filesVanished = 0;
  let pathsBlocked = 0;
  let rowsGoneCleaned = 0;
  let rowsGoneStuck = 0;
  let rowsInvalidCleaned = 0;
  let rowsInvalidStuck = 0;
  let rowsChanged = 0;

  for (const item of skipped) {
    if ("path" in item) {
      if (item.reason === FINGERPRINT_MISMATCH) filesChanged += 1;
      // `missing` 不是「被校验拦下」，而是「执行时它已经没了」—— 归到安全校验里是错误归因。
      else if (item.reason === MISSING) filesVanished += 1;
      else pathsBlocked += 1;
      continue;
    }
    if (item.reason === ROW_NOT_FOUND) {
      if (moved.has(item.sessionId)) rowsGoneCleaned += 1;
      else rowsGoneStuck += 1;
      continue;
    }
    if (item.reason === ROW_GUARD_INVALID) {
      // 与 row-not-found 同构：只跳过删行，文件走自己的结果 —— 必须按「文件是否移走」分两支。
      if (moved.has(item.sessionId)) rowsInvalidCleaned += 1;
      else rowsInvalidStuck += 1;
      continue;
    }
    rowsChanged += 1;
  }

  const parts: string[] = [];
  if (filesChanged > 0) {
    parts.push(`${filesChanged} 个文件已变化（列表加载后被改动过），未清理`);
  }
  if (filesVanished > 0) {
    parts.push(`${filesVanished} 个路径在执行前已不存在（可能被客户端删除或日志轮转）`);
  }
  if (pathsBlocked > 0) {
    parts.push(`${pathsBlocked} 个路径未通过形状 / 安全校验，未清理`);
  }
  if (rowsGoneCleaned > 0) {
    parts.push(`${rowsGoneCleaned} 条会话本来就没有数据库行，残留文件已清理`);
  }
  if (rowsGoneStuck > 0) {
    parts.push(`${rowsGoneStuck} 条会话本来就没有数据库行，残留文件也未能移动`);
  }
  if (rowsInvalidCleaned > 0) {
    parts.push(
      `${rowsInvalidCleaned} 条会话的行指纹无效（列表数据异常），数据库行未删除，残留文件已清理`,
    );
  }
  if (rowsInvalidStuck > 0) {
    parts.push(
      `${rowsInvalidStuck} 条会话的行指纹无效（列表数据异常），数据库行未删除，残留文件也未能移动`,
    );
  }
  if (rowsChanged > 0) {
    parts.push(`${rowsChanged} 条会话在列表加载后被客户端改动或数据库不可读，未删除数据库行`);
  }
  return parts.length > 0 ? parts.join("；") : `${skipped.length} 项被跳过`;
}

/**
 * 「删行成功、文件没移走」的风险提示：刷新后这些会话会以「仅残留文件」回来。
 *
 * B 轨的执行顺序是「先移文件、再删行」，两者互不阻塞 —— 所以「行删了、文件还在」
 * 是合法结果。不说清楚的话，用户会把刷新后冒出来的孤儿当成新产生的垃圾。
 */
export function describeOrphanRisk(
  result: Pick<StorageCleanResult, "failures" | "sessionIds">,
): string | null {
  if (result.sessionIds.length === 0) return null;
  const fileFailures = result.failures.filter((item) => item.path !== undefined).length;
  if (fileFailures === 0) return null;
  return `数据库行已删除，但有 ${fileFailures} 个文件未能移动：刷新后这些会话会以「仅残留文件」出现，可用「只清残留文件」再清一次`;
}

/**
 * 结果里所有需要额外解释的句子（按展示顺序）。
 *
 * 返回数组而不是一句话：调用方把它们拼进同一条 toast 的 description，避免连弹多个提示。
 */
export function describeCleanResult(
  result: Pick<StorageCleanResult, "skipped" | "movedSessionIds" | "sessionIds" | "failures">,
): string[] {
  const notes: string[] = [];
  const skipped = summarizeSkipped(result.skipped, result.movedSessionIds);
  if (skipped !== null) notes.push(skipped);
  const orphanRisk = describeOrphanRisk(result);
  if (orphanRisk !== null) notes.push(orphanRisk);
  return notes;
}
