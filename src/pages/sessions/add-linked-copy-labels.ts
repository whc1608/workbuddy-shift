/**
 * 「新增关联会话」弹窗的**提交文案**：勾了「迁移」就必须改称「迁移」。
 *
 * # 为什么单独成一个模块
 *
 * 迁移是**破坏性语义**——源账号将不再显示这些会话；不勾迁移才是复制（两边各留一份）。
 * 两者如果共用一句「复制并关联到「X」」，用户在提交前无法从按钮上看出这次会动到源账号，
 * 点下去才发现会话从原账号里消失了。所以文案必须随勾选条数变化。
 *
 * 抽成纯函数而不是写在 JSX 里有两个原因：
 * - **可测**：文案是本模块唯一的职责，测试直接断言字符串，不必挂载整个弹窗
 *   （`DialogContent` 关闭时不挂载，端到端渲染代价大且脆弱）；
 * - **不撑大页面**：`add-linked-session-dialog.tsx` 已在 `docs/ARCHITECTURE.md`
 *   的 >500 行豁免表里，纯文案逻辑不该继续往里堆。
 */

/** 勾了迁移时的短提示：迁移与复制的唯一区别，紧邻提交文案出现。 */
export const MIGRATE_SOURCE_HIDDEN_HINT = "源账号将不再显示";

/**
 * 页脚提交摘要（主按钮左侧那句「这次要做什么」）。
 *
 * - 没勾迁移 → 逐字保持 `复制并关联到「X」`（既有文案，用户已在用，别改）；
 * - 勾了 N 条 → `迁移并关联到「X」（N 条）`，句尾带条数，避免「勾了 1 条还是全迁」的误读。
 */
export function linkedCopySubmitSummary(targetName: string, migrateCount: number): string {
  if (migrateCount <= 0) return `复制并关联到「${targetName}」`;
  return `迁移并关联到「${targetName}」（${migrateCount} 条）`;
}

/**
 * 主按钮文案。
 *
 * 没勾迁移时逐字保持 `复制并关联`；勾了迁移时改称 `迁移并关联（N 条）`——
 * 破坏性操作不能顶着「复制」的名字（否则勾选框的唯一可见差异就成了陷阱）。
 */
export function linkedCopyPrimaryLabel(migrateCount: number): string {
  if (migrateCount <= 0) return "复制并关联";
  return `迁移并关联（${migrateCount} 条）`;
}

/**
 * 执行中的遮罩文案。勾了迁移时同样改称「迁移」：遮罩盖住了整个弹窗，
 * 这时候如果还写「正在复制」，用户会怀疑自己是不是点错了按钮。
 */
export function linkedCopyBusyLabel(migrateCount: number): string {
  return migrateCount > 0 ? "正在迁移并关联…" : "正在复制并关联…";
}

/**
 * 迁移语义的短提示；没勾迁移时返回 `null`（调用方据此不渲染这一句）。
 *
 * 完整说明（「不勾则照旧复制，两边各留一份」）已经在预览区给出，这里只做
 * 提交行旁边的**就地提醒**，不重复长文案。
 */
export function linkedCopyMigrateHint(migrateCount: number): string | null {
  return migrateCount > 0 ? MIGRATE_SOURCE_HIDDEN_HINT : null;
}
