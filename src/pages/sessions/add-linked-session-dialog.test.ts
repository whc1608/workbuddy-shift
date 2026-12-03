import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { SESSION_USAGE_ATTRIBUTION } from "@/lib/session-usage-copy";

import {
  MIGRATE_SOURCE_HIDDEN_HINT,
  linkedCopyBusyLabel,
  linkedCopyMigrateHint,
  linkedCopyPrimaryLabel,
  linkedCopySubmitSummary,
} from "./add-linked-copy-labels";
import { SessionUsageAttributionNote, copyPlanSummary } from "./add-linked-session-dialog";

/**
 * 复制对话框里的「共消耗」归属说明（R6-08）。
 *
 * 弹窗关闭时 `DialogContent` 不挂载，无法通过渲染整个弹窗断言，因此这里直接渲染
 * 弹窗内使用的那段静态说明组件——同一段 JSX，同一份文案来源。
 */

function renderNote(): string {
  return renderToStaticMarkup(createElement(SessionUsageAttributionNote));
}

describe("复制对话框的用量归属说明（R6-08）", () => {
  it("写明「历史消耗归来源账号，副本只记录自己的新增」", () => {
    expect(renderNote()).toContain(SESSION_USAGE_ATTRIBUTION);
  });

  it("点明同步也不搬、且「共消耗」不可按账号相加（账号级看「积分统计」）", () => {
    const html = renderNote();
    expect(html).toContain("同步也不会搬已有消耗");
    expect(html).toContain("不能按账号相加");
    expect(html).toContain("积分统计");
  });

  it("不再出现已失效的「从本机导入」，也不断言副本一定显示 0", () => {
    const html = renderNote();
    expect(html).not.toContain("从本机导入");
    // 客户端可能显示 0，也可能显示偏少：文案不能把其中一种说死。
    expect(html).not.toContain("一定显示 0");
  });
});

/**
 * 复制/迁移预览的汇总摘要（issue #59）。
 *
 * 判定分类与是否可迁移都由后端给，前端只负责把三段计数拼成一句话；
 * 断言重点在「为 0 的类别不出现」「全为 0 时不渲染」——否则用户会看到"待核验 0"这种噪音。
 */
describe("复制预览的汇总摘要（#59）", () => {
  it("只列出非零类别，并给出总条数", () => {
    expect(copyPlanSummary({ reuse: 1, expectedNew: 2, needsReview: 0, migratable: 1 })).toBe(
      "共 3 条：复用 1 · 新增 2",
    );
  });

  it("三类都有时按 复用 → 新增 → 待核验 顺序排列", () => {
    expect(copyPlanSummary({ reuse: 1, expectedNew: 1, needsReview: 1, migratable: 0 })).toBe(
      "共 3 条：复用 1 · 新增 1 · 待核验 1",
    );
  });

  it("没有任何判定时返回空串（调用方据此不渲染该行）", () => {
    expect(copyPlanSummary({ reuse: 0, expectedNew: 0, needsReview: 0, migratable: 0 })).toBe("");
  });
});

/**
 * 勾了「迁移」后的提交文案（破坏性语义必须写在按钮上）。
 *
 * 现场：`03a-preview-badges.png` 与 `03b-migrate-note.png` 的唯一可见差异是勾选框——
 * 勾了迁移，主按钮依旧叫「复制并关联」，而迁移会让源账号不再显示这些会话。
 * 这组用例把「没勾时逐字不变」「勾了就改称迁移并带条数」两条都钉住。
 */
describe("迁移勾选后的提交文案", () => {
  it("没勾迁移时逐字保持原文案（不打扰既有用户）", () => {
    expect(linkedCopySubmitSummary("目标号", 0)).toBe("复制并关联到「目标号」");
    expect(linkedCopyPrimaryLabel(0)).toBe("复制并关联");
    expect(linkedCopyBusyLabel(0)).toBe("正在复制并关联…");
    expect(linkedCopyMigrateHint(0)).toBeNull();
  });

  it("勾了 N 条后摘要与主按钮都改称「迁移」并带上条数", () => {
    expect(linkedCopySubmitSummary("目标号", 2)).toBe("迁移并关联到「目标号」（2 条）");
    expect(linkedCopyPrimaryLabel(2)).toBe("迁移并关联（2 条）");
    expect(linkedCopyBusyLabel(2)).toBe("正在迁移并关联…");
  });

  it("条数随之变化：1 条 ≠ 2 条（避免「勾了 1 条却像是全迁」）", () => {
    expect(linkedCopySubmitSummary("目标号", 1)).toBe("迁移并关联到「目标号」（1 条）");
    expect(linkedCopySubmitSummary("目标号", 5)).toBe("迁移并关联到「目标号」（5 条）");
    expect(linkedCopyPrimaryLabel(1)).not.toBe(linkedCopyPrimaryLabel(5));
  });

  it("勾了迁移时给出「源账号将不再显示」的短提示（不是重复预览区的长文案）", () => {
    expect(linkedCopyMigrateHint(3)).toBe(MIGRATE_SOURCE_HIDDEN_HINT);
    expect(MIGRATE_SOURCE_HIDDEN_HINT).toBe("源账号将不再显示");
    // 短提示本身不重复预览区那句完整说明，避免同一页说两遍。
    expect(MIGRATE_SOURCE_HIDDEN_HINT).not.toContain("两边各留一份");
  });
});
