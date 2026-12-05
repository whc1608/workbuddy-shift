import { describe, expect, it } from "vitest";

/**
 * 积分页的**源码级回归锁**。
 *
 * 为什么不是渲染测试：本仓 vitest 是 `environment: "node"`、`include: ["src/**\*.test.ts"]`，
 * 没有 jsdom / happy-dom / @testing-library，`CreditStatsPage`（含 store、effect、Radix
 * 弹窗）无法在这里挂载。真正能跑的断言只有「纯逻辑」与「源码形状」，这一组锁的是两条
 * **已经发生过**的回归，字符串级断言足够稳定（要么在、要么不在）。
 *
 * 两条回归：
 * 1. **陈旧 `creditMap`**：曾经在每次加载时从全局 store 的 `creditMap` 重算失败，
 *    而 `loadCredits` 只补未缓存的 id——已存在的失败条目不会被重查，于是「本轮根本没发起
 *    查询」也会把上一次的失败文案与按钮显示出来。修法：不读全局 store，只吃本轮 stats
 *    返回的 `officialUsage.errors[]`。
 * 2. **后台补采覆盖前台错误**：成功路径曾经无 `if (!background)` 守卫地写错误条，
 *    后台 tick 会用积分失败文案盖掉前台已有的别的错误。修法：成功路径不写错误条。
 */
/**
 * 读页面源码：用 Vite 的 `?raw` 导入（本仓 `src/vite-env.d.ts` 已引 `vite/client` 类型），
 * 避免依赖 `node:fs` 的 @types（本仓没装 `@types/node`，直接 `import "node:fs"` 会挂 typecheck）。
 */
const SOURCE = (
  import.meta.glob("./index.tsx", { query: "?raw", import: "default", eager: true }) as Record<
    string,
    string
  >
)["./index.tsx"];

describe("积分页源码级约束", () => {
  it("不读全局 store 的 creditMap 来重算失败（陈旧状态回归）", () => {
    expect(SOURCE).not.toContain("getState().creditMap");
    // 只允许把 creditMap 当数据传给明细组件，不能当失败来源。
    expect(SOURCE).not.toContain("findCreditFailure(useAccountsStore");
  });

  it("失败动作只从本轮 stats 的 errors[] 派生", () => {
    expect(SOURCE).toContain("findCreditFailure(failureSource?.errors)");
  });

  it("成功路径不写错误条（后台补采不得覆盖前台错误）", () => {
    // 取「拿到本轮统计」到「进入 catch」之间的代码：这段是成功路径。
    const start = SOURCE.indexOf("await loadCreditStatistics(refresh)");
    const end = SOURCE.indexOf("} catch (cause) {", start);
    expect(start).toBeGreaterThan(-1);
    expect(end).toBeGreaterThan(start);
    const successPath = SOURCE.slice(start, end);
    expect(successPath).not.toContain("setError(");
    expect(successPath).not.toContain("setLoadFailure(");
  });

  it("catch 分支写错误条时带 !background 守卫（与既有约定一致）", () => {
    const guarded = "if (!background) {";
    const catchAt = SOURCE.indexOf("} catch (cause) {", SOURCE.indexOf("await loadCreditStatistics"));
    const block = SOURCE.slice(catchAt, catchAt + 400);
    expect(block).toContain(guarded);
    expect(block).toContain("setError(api.asError(cause));");
  });
});

/**
 * 「两边刷新互认」的源码级约束。
 *
 * 2026-12-02 实证：账号页 19:18 点了刷新，切到积分页仍显示 18:51。原因是两条链路
 * 各刷各的——账号页只写 `creditMap`，积分页头部只认 `officialUsage.collectedAt`。
 * 这一组锁住修复后的形状：头部必须走合并口径（口径本体在 `updated-at.test.ts`），
 * 账号页**用户主动**刷新必须让统计缓存失效。
 */
describe("两边刷新互认", () => {
  const ACCOUNTS_SOURCE = (
    import.meta.glob("../../stores/accounts.ts", { query: "?raw", import: "default", eager: true }) as Record<
      string,
      string
    >
  )["../../stores/accounts.ts"];

  it("头部时间戳走合并函数，不再只认官方采集时刻", () => {
    expect(SOURCE).toContain("resolveUpdatedAt({");
    expect(SOURCE).toContain("accountCreditUpdatedAt: creditUpdatedAtMap,");
    expect(SOURCE).not.toContain("formatDateTime(official?.collectedAt ?? stats.generatedAt)");
    // 旧实现把 `generatedAt` 与采集时间同级取 max：一次普通重算就会把「刚更新」推到 now。
    expect(SOURCE).not.toContain("mergedUpdatedAt");
  });

  it("页面订阅 creditUpdatedAtMap（账号页刷新的时刻）", () => {
    expect(SOURCE).toContain("creditUpdatedAtMap,");
  });

  it("账号页强制刷新后让统计缓存失效（否则积分页仍读旧数字）", () => {
    expect(ACCOUNTS_SOURCE).toContain("invalidateCreditStatisticsCache");
    // 只在用户主动刷新（force 且非静默轮询）时失效：静默轮询把缓存打掉的话，
    // 积分页每次轮询后都要做一次没必要的全量重算。
    expect(ACCOUNTS_SOURCE).toContain("if (force && !silent) invalidateCreditStatisticsCache();");
  });

  it("只有成功的积分查询才推进 creditUpdatedAtMap（失败不得冒充更新时间）", () => {
    // 失败也写时间戳的话，页头会把「上次失败尝试的时刻」显示成数据更新时间。
    // 行为侧的复现在 `src/stores/accounts.test.ts`；这里只锁「写入点被 `result.ok` 守住」。
    expect(ACCOUNTS_SOURCE).toContain("? { ...s.creditUpdatedAtMap, [id]: finishedAt }");
    expect(ACCOUNTS_SOURCE).toContain(": s.creditUpdatedAtMap,");
    expect(ACCOUNTS_SOURCE).not.toContain("[id]: Date.now()");
  });

  it("同一账号的重叠刷新用请求序号定序（乱序完成不覆盖新值）", () => {
    // `creditInflight` 只防同 id 并发；手动刷新 + 静默轮询仍可能两次都发出。
    expect(ACCOUNTS_SOURCE).toContain("claimCreditRequest(id)");
    expect(ACCOUNTS_SOURCE).toContain("if (!isLatestCreditRequest(id, seq)) return;");
  });
});

/**
 * 「静默轮询后积分页要认账」的源码级约束。
 *
 * 2026-12-04 PR #67 的教训：纯函数判据写对了、单测全绿，但页面拿
 * `resolveUpdatedAt(...)`（已含账号侧时间）当基线去和账号侧比，判据恒为 false，
 * effect 一次都没触发。这一组锁**接线形状**：基线必须是独立快照，且重投影前要失效缓存。
 */
describe("静默轮询后积分页认账（接线形状）", () => {
  it("基线是独立快照 statsAsOfRef，不是 resolveUpdatedAt 的返回值", () => {
    expect(SOURCE).toContain("const statsAsOfRef = useRef<number>(");
    expect(SOURCE).toContain("shouldReprojectForAccountRefresh(creditUpdatedAtMap, statsAsOfRef.current)");
    // 自比较的写法必须不存在：不能拿 updatedAt / resolveUpdatedAt 的结果当基线。
    expect(SOURCE).not.toContain("shouldReprojectForAccountRefresh(creditUpdatedAtMap, updatedAt)");
  });

  it("命中判据后先失效统计缓存再重投影（否则 load(false) 又读回旧值）", () => {
    const start = SOURCE.indexOf("shouldReprojectForAccountRefresh(creditUpdatedAtMap, statsAsOfRef.current)");
    expect(start).toBeGreaterThan(-1);
    const block = SOURCE.slice(start, start + 600);
    expect(block).toContain("invalidateCreditStatisticsCache();");
    expect(block).toContain("void load(false);");
    // latch 先推进，避免重投影在途时反复触发。
    expect(block).toContain("accountFreshnessRef.current = latest;");
  });

  it("每个 setStats 写入点都同步推进 statsAsOfRef（否则基线永久停在 0）", () => {
    const writes = SOURCE.match(/setStats\(/g) ?? [];
    const advances = SOURCE.match(/statsAsOfRef\.current = /g) ?? [];
    // 4 个写入点：progressive commit / load 命中缓存 / load 取数 / loadWindow。
    expect(writes.length).toBe(4);
    expect(advances.length).toBe(writes.length);
  });

  it("命中缓存时基线取缓存写入时刻，而不是现在（否则永远判不出落后）", () => {
    expect(SOURCE).toContain("readCreditStatisticsCacheAt() ?? Date.now()");
  });
});

/**
 * 「记住上次看的角度」的源码级回归锁。
 *
 * 2026-12-02 实证：这几项只存在于自用分支、从没进过上游，用户换成上游包后账号筛选、
 * 子 Tab、档位/客户端筛选全部退回默认，折叠区更是从来没被记住过（历史上任何版本都
 * 没出现过受控 `Accordion`）。这一组锁住「受控 + 绑定偏好」的形状，防止再被改回
 * `useState`/`defaultValue` 而悄悄丢掉记忆能力。
 */
describe("积分页：筛选与折叠状态的持久化约束", () => {
  it("档位与客户端筛选走持久化偏好，不再用裸 useState", () => {
    expect(SOURCE).not.toContain('useState<StatsVariantView>("all")');
    expect(SOURCE).not.toContain('useState<CreditClientKey>("all")');
    expect(SOURCE).toContain("usePersistedPreferenceState(VARIANT_VIEW_PREFERENCE)");
    expect(SOURCE).toContain("usePersistedPreferenceState(CLIENT_VIEW_PREFERENCE)");
  });

  it("折叠区是受控组件：value/onValueChange 绑定偏好，不能用 defaultValue", () => {
    expect(SOURCE).toContain("usePersistedPreferenceState(ACCORDION_PREFERENCE)");
    expect(SOURCE).toContain("value={openSections}");
    expect(SOURCE).toContain("onValueChange={");
    expect(SOURCE).not.toContain('defaultValue={["account-usage"]}');
    expect(SOURCE).not.toContain('defaultValue={["account-usage", "models", "resources"]}');
  });

  it("折叠区默认全展开，且偏好键只认三个已知区块", () => {
    // 默认值必须来自 `ACCORDION_SECTIONS`，不能手写一个子集（否则首次进入又是收起状态）。
    expect(SOURCE).toContain("fallback: [...ACCORDION_SECTIONS]");
    expect(SOURCE).toContain(
      'const ACCORDION_SECTIONS = ["account-usage", "models", "resources"] as const;',
    );
    expect(SOURCE).toContain('key: "workbuddy-shift.credit-stats.sections"');
  });

  it("折叠区空数组（全部收起）原样保存，解析走可单测的纯函数", () => {
    // 不能用「空数组视为无效 → 回退默认」的写法，否则「收起全部」下次进页又全展开。
    expect(SOURCE).toContain("parse: (raw) => parseSectionList(raw, ACCORDION_SECTIONS)");
    expect(SOURCE).toContain("setOpenSections(sanitizeSectionList(next, ACCORDION_SECTIONS))");
  });
});

/**
 * T6.1 的源码级锁：**派生展示值的路径不许写存储**。
 *
 * 页面无法在本仓挂载（node 环境、无 jsdom），所以「渲染时的写入」用源码形状来锁：
 * 只要 `setClientViewPreference` 从没被**直接调用**、且唯一出现的位置是菜单的
 * `onChange`，就不存在「加载期 / 数据暂缺时顺手改写偏好」的代码路径。
 * 行为侧的复现在 `memory.test.ts` 的「T6.1 复现」用例里。
 */
describe("积分页：客户端筛选的派生不写存储（T6.1 源码级锁）", () => {
  it("客户端展示值由纯函数派生，不再有归一成 all 的 effect", () => {
    expect(SOURCE).toContain("resolveClientView(clientViewPreference, clientOptions)");
    // 旧实现：effect 里 `setClientView("all")`——clientOptions 为空时覆盖用户偏好。
    expect(SOURCE).not.toContain('setClientView("all")');
    expect(SOURCE).not.toContain('if (!clientOptions.some((option) => option.key === clientView))');
  });

  it("偏好写入只发生在用户点菜单时（setter 从不被直接调用）", () => {
    expect(SOURCE).not.toMatch(/setClientViewPreference\(/);
    expect(SOURCE).toContain("onChange={setClientViewPreference}");
    // 偏好读取与写入仍是同一套 `persisted-preference`，没有第二个偏好存储。
    expect(SOURCE).toContain("usePersistedPreferenceState(CLIENT_VIEW_PREFERENCE)");
  });
});
