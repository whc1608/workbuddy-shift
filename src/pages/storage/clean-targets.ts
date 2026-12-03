/**
 * 批量清理目标的构建（R7-05 / R7-07）。
 *
 * 契约见清单 5.1：新增 `sessionPaths` target，按已知路径 + 行指纹提交，执行期后端不再
 * 全量扫描。本模块只负责**形状**：路径只列实际存在的子项，指纹缺省时回退到
 * `{ updatedAt, deletedAt: 0 }`；后端校验不通过的项由响应 `skipped` 回报，前端不预判成败。
 *
 * 两种已拍板的批量语义必须分开（清单 R7-05 改法 3）：
 * - `deleteRow`：「删除会话（含数据库行）」—— 行 + 资产 + 关联成员；
 * - `filesOnly`：「只清残留文件」—— 只移文件，数据库行保留。
 *
 * R7-05 收口（本文件的两个不变量）：
 * 1. **构造出的 target 一定有 `rowGuard`**。wire 契约里 `rowGuard` 仍是可选（「有意放弃
 *    行级校验」必须能表达），但三个构造入口的返回类型窄化成 `ResolvedSessionPathsTarget`
 *    —— 将来有人加分支顺手省略 `rowGuard`，编译器会当场拦下，而不是让那条请求静默失去
 *    「行被客户端改动就不删」的保护。
 * 2. **指纹必须是有限数**。`JSON.stringify({ rowGuard: { updatedAt: undefined } })` 会把
 *    `updatedAt` 键整个丢掉，后端收到畸形 guard 后无法核对指纹。所以任何非有限值
 *    （`undefined` / `NaN` / `±Infinity`）在构造期就被折成 `0`，绝不进入请求体。
 */

import type { StorageCleanTarget, StorageRowGuard, StorageSession } from "@/lib/types";

/** 两种已拍板的批量语义：删会话（含数据库行）/ 只清残留文件。 */
export type SessionCleanMode = "deleteRow" | "filesOnly";

/** wire 契约里的 `sessionPaths` target（`rowGuard` 可选：显式放弃行级校验仍要能表达）。 */
export type SessionPathsTarget = Extract<StorageCleanTarget, { kind: "sessionPaths" }>;

/**
 * 构造函数产出的 `sessionPaths` target：`rowGuard` **必填**。
 *
 * 只用类型交叉钉住「必填」这一件事，不改 wire 契约（`SessionPathsTarget` 保持可选）。
 * 窄 → 宽的赋值是安全的，所以 `api.storageClean()` 的入参类型不需要跟着改。
 */
export type ResolvedSessionPathsTarget = SessionPathsTarget & { rowGuard: StorageRowGuard };

/** 有限数才算有效指纹；其余（`undefined` / `NaN` / `Infinity`）一律视为「没有这个值」。 */
function finiteOrUndefined(value: number | undefined): number | undefined {
  return value !== undefined && Number.isFinite(value) ? value : undefined;
}

/**
 * 解析一条会话的行指纹，保证返回的 `rowGuard` 一定带两个有限的整数字段。
 *
 * - 服务端给了 `rowGuard` → 原样采用（软删行的 `deletedAt` 不能被改写）；
 * - 字段缺失或不是有限数 → 视同「没给」：`updatedAt` 回退列表值，`deletedAt` 回退 `0`
 *   （旧服务端口径：不确定是否被删，交给后端比对）；
 * - 两处都没有可用值 → `0`。`0` 一定匹配不上真实行，结果是「行不删、文件照常处理」，
 *   这是安全方向，且响应里会以 `row-guard-invalid` / `row-guard-mismatch` 如实回报。
 */
export function resolveRowGuard(session: StorageSession): StorageRowGuard {
  const guard = session.rowGuard;
  const updatedAt =
    finiteOrUndefined(guard?.updatedAt) ?? finiteOrUndefined(session.updatedAt) ?? 0;
  // `deletedAt` 没有第二来源：只能来自服务端回传的行指纹，缺了就按「未删除」写 0。
  const deletedAt = finiteOrUndefined(guard?.deletedAt) ?? 0;
  return { updatedAt, deletedAt };
}

/**
 * 单条会话的 `sessionPaths` target：行指纹 + 存在的子项路径。
 *
 * **不发 `variant`**（虽然类型上是可选）：后端按 `target.variant ?? 请求级 variant`
 * 决定去哪个 root 查行（`storage/clean/paths.rs` 的 `plan_session_paths`），而前端把
 * `session.variant` 归一化时会把未知值强制成 `"cn"`，一旦与 paths 实际来源档位不一致，
 * 软删行会被误判 `row-not-found`（行删不掉，且文案还会说「本来就没有数据库行」）。
 * 「同一次清理只作用于一个档位」由请求级 `variant` 绑定，这里省略字段让后端用它；
 * 跨档批量将来再显式传。
 */
export function sessionPathsTarget(
  session: StorageSession,
  mode: SessionCleanMode,
): ResolvedSessionPathsTarget {
  return {
    kind: "sessionPaths",
    id: session.id,
    deleteRow: mode === "deleteRow",
    rowGuard: resolveRowGuard(session),
    paths: session.entries
      .filter((entry) => entry.exists)
      .map((entry) => ({
        kind: entry.kind,
        path: entry.path,
        bytes: entry.bytes,
        files: entry.files,
        // 指纹必须来自扫描结果本身：后端严格比对 mtime，填常量会让每一条路径都被跳过。
        mtimeMs: entry.mtimeMs,
      })),
  };
}

/**
 * 该会话在这个语义下是否有可提交的目标。
 *
 * 「删会话」对任何行都成立：没有数据库行的孤儿行提交过去就是「删掉它的残留文件」，
 * 删行部分自然为空，比静默跳过更符合用户预期。
 * 「只清残留文件」对 `files === 0` 的行无意义 —— 它们只剩数据库行。
 */
export function hasCleanableTarget(session: StorageSession, mode: SessionCleanMode): boolean {
  if (mode === "deleteRow") return true;
  return session.files > 0;
}

/**
 * 批量目标：同一档位内合并成一次请求，每条会话一个 target（清单 R7-05 改法 5）。
 *
 * 「只清残留文件」会跳过 `files === 0` 的会话：它们只剩数据库行，提交过去只会让服务端
 * 返回一批空路径。跳过而不是报错，是因为用户很可能全选了整页。
 *
 * 返回 `ResolvedSessionPathsTarget[]`（不是 `StorageCleanTarget[]`）：数组元素类型一旦
 * 被宽化成联合类型，`rowGuard` 又变回可选，窄化就等于没做。
 */
export function batchSessionPathsTargets(
  sessions: readonly StorageSession[],
  selected: ReadonlySet<string>,
  mode: SessionCleanMode,
): ResolvedSessionPathsTarget[] {
  return sessions
    .filter((session) => selected.has(session.id) && hasCleanableTarget(session, mode))
    .map((session) => sessionPathsTarget(session, mode));
}

/**
 * R7-07「清理全部已删除行」：只选当前档位 `softDeleted` 行，一律 `deleteRow: true`。
 * 与 `residualTargets`（只清 `files > 0` 的残留文件）互补：这条入口处理只剩数据库行的
 * 0 B 行。孤儿（`none`）与存活行不纳入。
 */
export function softDeletedRowTargets(
  sessions: readonly StorageSession[],
): ResolvedSessionPathsTarget[] {
  return sessions
    .filter((session) => session.rowStatus === "softDeleted")
    .map((session) => sessionPathsTarget(session, "deleteRow"));
}

/** 按钮禁用原因：`files === 0` 的会话没有可清的残留文件。 */
export function filesOnlyDisabledReason(session: StorageSession): string | null {
  return session.files === 0 ? "该会话仅剩数据库行，没有可清理的残留文件" : null;
}

/** 批量「只清残留文件」按钮的禁用原因：选中的全部是 0 B 行。 */
export function filesOnlyBatchDisabledReason(filesOnlyCount: number): string | null {
  return filesOnlyCount === 0
    ? "选中的会话都只剩数据库行（0 B），没有可清理的残留文件；如需删行请用「删除会话（含数据库行）」"
    : null;
}
