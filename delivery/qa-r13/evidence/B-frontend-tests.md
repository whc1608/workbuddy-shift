# B · 前端 4 个测试文件：断言复核 + 变异检验 + lint 基线对照

## B.1 断言强度逐文件判定

| 文件 | 用例数 | 判定 | 依据 |
| --- | --- | --- | --- |
| `src/pages/settings/legacy-import-state.test.ts` | 6 | **强** | 全部是精确 `toBe` / `toEqual`（含数组顺序）；两个变异都能被杀（M1 杀 2 条、M2 杀 1 条）。**唯一缺口**：`LEGACY_CLASS_LABEL` / `LEGACY_CLASS_TONE` 两个导出没有任何用例引用（`grep` 只在 `legacy-import-card.tsx` 里被用到），改文案或色调不会红。 |
| `src/components/switch-account-dialog/result-notice.test.ts` | 15 | **强（但有一整块零覆盖）** | 修复说明 / 项目归属 / 账本 / 归档四块都是精确文案断言，并带"不能升级成 error""不能只报第一条"这类反向断言，R2、R3 都被杀。**`sessionSync` 整块（同步成功/跳过/失败/needsRecovery）在该文件里一条用例都没有**，R1 变异空转（见 B.2）。 |
| `src/pages/settings/settings-toc-render.test.ts` | 9 | **强** | 真渲染 `SettingsToc`，数 `<nav>` 里的 button 数量（精确 14）、逐项文字非空、`aria-current` 恰好 1 个、深链投影到顶层节；T1 变异被杀。 |
| `src/pages/sessions/add-linked-session-dialog.test.ts` | 6 | **混合**：`copyPlanSummary` 强 / 归属说明**只锁文案** | `copyPlanSummary` 三条都是精确字符串（A1 变异被杀）；`SessionUsageAttributionNote` 的三条是 `toContain`，只能证明"这段静态 JSX 里出现了这几个短语"，不验证任何行为——它的价值在于锁住 R6-08 的措辞契约，属"只锁形状"，但**这是设计意图**（文件头注释已说明弹窗关闭时无从渲染整窗）。 |

## B.2 变异检验（核心）

全部变异都是「改生产代码一行 → 跑目标测试 → `git checkout --` 复原」。工作树复原后 `git status --short`
只剩本轮有意改动（`refresh.rs` + `ARCHITECTURE.md` + 未跟踪的 `delivery/qa-r13/`）。

| # | 变异 | 期望 | 实际 | 结论 |
| --- | --- | --- | --- | --- |
| M1 | `legacy-import-state.ts` `classCount` 的 `exists` 分支返回 `summary.exists` → `summary.importable` | 红 | **红**（2 failed / 6）：`四类计数从汇总里取` + `零计数的分类不占行` | 断言有效 |
| M2 | 同文件 `groupsToImport` 改成 `importable + exists + …`（把"跳过"也算成"会写入"） | 红 | **红**（1 failed）：`只有已存在/冲突时不允许执行` | 断言有效 |
| R1 | `result-notice.ts` 同步块 `if (syncErrors.length > 0)` → `if (syncIssues.length > 0)`，即"跳过也报成 error" | 红 | **绿（15 passed）→ 空转** | ⚠ 同步块无任何用例覆盖 |
| R2 | 同文件归档块 `if ((archiveReport?.errors ?? []).length > 0)` → `if (archiveIssues.length > 0)` | 红 | **红**（1 failed）：`分别计数：已归档 / 本来已归档 / 待同步 / 跳过`（`warningWith(SKIPPED_TITLE)` 变 undefined） | 断言有效 |
| R3 | `archivedCount = archivedItems.filter(i => !i.noop).length` → `archivedItems.length`（noop 也算写入） | 红 | **红**（1 failed，同一用例） | 断言有效 |
| T1 | `settings-toc.tsx` 去掉 `filter(section => section.title.trim() !== "")` | 红 | **红**（1 failed）：`空标题与纯空白标题的节都不出现在 <nav> 里` | 断言有效 |
| A1 | `add-linked-session-dialog.tsx` `copyPlanSummary` 无条件拼"待核验 0" | 红 | **红**（1 failed）：`只列出非零类别，并给出总条数` | 断言有效 |

原始日志：`mutation-R3.txt`、`mutation-T1.txt`、`mutation-A1.txt`（mutation 的原始输出；`.log` 被仓库根
`.gitignore` 的 `*.log` 规则忽略，所以统一落成 `.txt`）。（R1/M1/M2 的输出见本轮会话记录，
R1 的空转结论另有静态证据：`grep -rn "有会话没有同步（已跳过）|部分会话没有同步（失败或已跳过）" src/`
只命中 `result-notice.ts` 自身，全仓没有任何测试引用这两个标题）。

### 空转项（必须明确记录）

**R1 空转**：`notifySwitchResult` 的 `sessionSync` 分支（成功数 / 跳过数 / 失败数 / 跳过与失败合并成一条 /
`needsRecovery` / `requestedSync && !syncReport` 的"没收到同步结果"提示）**全部零覆盖**。
把"跳过"错报成 error 这种用户可感知的回归，现有测试**抓不到**。修复建议：按归档块那组用例的写法补 3 条
（只有 skipped → warning；有 errors → error 且带会话标识；`requestedSync && !syncReport` → warning）。

## B.3 lint 基线对照（`dedf083` detached worktree）

```
git worktree add --detach /c/Users/DELL/AppData/Local/Temp/lint-baseline dedf083
cd <temp> && pnpm install && pnpm run lint        # EXIT=0，9 warnings
```

| | 当前树 `dd2a164`+本轮改动 | 基线 `dedf083` |
| --- | --- | --- |
| warning 总数 | 9 | 9 |
| rule | 全为 `react-hooks/exhaustive-deps` | 全为 `react-hooks/exhaustive-deps` |

逐条 diff **只有一处差异**：

```
< src/components/switch-account-dialog.tsx:119:6   （基线）
> src/components/switch-account-dialog.tsx:131:6   （当前）
```

结论：**当前 9 条全部来自基线，没有"换了一批"**；唯一变化是同一文件同一 rule 的行号位移 12 行
（`switch-account-dialog.tsx` 在本轮之前的长大把该 hook 往下推了 12 行）。棘轮（`--max-warnings=9`）没有被偷偷放宽。

证据：`lint-current-raw.txt` / `lint-baseline-raw.txt`（eslint 原始输出）、
`lint-current-warnings.txt` / `lint-baseline-warnings.txt`（解析后的「文件:行:列 rule」清单）、
`lint-diff.txt`（两者逐条 diff）、`parse-lint.py`。

收尾：`git worktree remove --force` 已执行（`git worktree list` 里已无该条目）；目录里只剩 pnpm 的
`node_modules` 符号链接农场（728 KB），未用 `rm -rf`/`Remove-Item` 清理，留在系统临时目录里（可随时删）。
