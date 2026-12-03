/**
 * 页面头部「当前数据更新于」的时间口径（纯函数，node 环境可直接单测）。
 *
 * 抽成独立文件的原因与 `./view-preferences` 相同：本仓 vitest 是 `environment: "node"`、
 * 无 jsdom，页面组件挂不起来；而这条口径是**三个来源的优先级规则**，必须能单测，
 * 不能只在页面里内联一个 `Math.max`。
 *
 * ## 为什么 `generatedAt` 不能与采集时间同级
 *
 * 旧实现是 `latest(official.collectedAt, stats.generatedAt, creditUpdatedAtMap 最新值)`——
 * 三者一起取最大。这等于把**投影生成时间**当成了「数据被重新采集」的证据：用户点一次
 * 普通的「刷新统计」（只重新投影本地数字与账本，官方用量走服务端缓存），
 * `generatedAt` 就跳到 now，于是头部显示「刚刚更新」，可官方的余额 / 用量其实还是
 * 几十分钟前采的。那不是「更新」，是「重新算了一遍旧数据」。
 *
 * ## 现在的三级口径
 *
 * 1. **主来源**：`latest(官方采集时间, 账号余额最近一次成功采集时间)`——这两个都是
 *    「真的从上游取到了新数据」的时刻，谁更晚谁说话；
 * 2. **仅当主来源一个都没有**（官方不可用 + 账号页从没成功刷新过）才回退 `generatedAt`：
 *    纯本地口径下这份投影就是页面上所有数字的唯一来源；
 * 3. 三者全缺 → `null`，由调用方渲染成「—」。
 *
 * 非法时间（`NaN` / `Infinity` / `<= 0` / 非数字）一律当**缺失**：既不能参与比较，
 * 也不能被 `formatDateTime` 渲染成 1970。`<= 0` 一并挡掉是因为 `0` 常被当成
 * 「没采集过」的哨兵值，对它取 max 只会得到 1970-01-01。
 */

/** 单个时间源的可用取值：非法一律折算成 `null`（= 缺失）。 */
function trustedTime(value: number | null | undefined): number | null {
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) return null;
  return value;
}

/** 两个可信时间取较晚者（`null` 表示这一侧缺失）。 */
function laterOf(current: number | null, candidate: number | null): number | null {
  if (candidate === null) return current;
  if (current === null) return candidate;
  return candidate > current ? candidate : current;
}

/** 头部时间戳的三个来源。 */
export interface UpdatedAtSources {
  /** 官方用量接口的采集时刻（`officialUsage.collectedAt`）。 */
  officialCollectedAt?: number | null;
  /** 账号 id → 该账号余额最近一次**成功**采集的时刻（`creditUpdatedAtMap`）。 */
  accountCreditUpdatedAt?: Readonly<Record<string, number>> | null;
  /** 本次统计投影的时刻（`stats.generatedAt`）。只作兜底，不与采集时间同级。 */
  generatedAt?: number | null;
}

/**
 * 归一化时间源里的值（导出给调用方做一致性判断，也方便单测直接锁边界）。
 *
 * @param value 任意来源的时间值（毫秒）。
 * @returns 合法值原样返回；`NaN` / `Infinity` / `<= 0` / 非数字 → `null`。
 */
export function normalizeUpdatedAt(value: number | null | undefined): number | null {
  return trustedTime(value);
}

/**
 * 解析页面头部「当前数据更新于」应显示的时刻。
 *
 * @param sources 三个时间来源（见 `UpdatedAtSources`）。
 * @returns 毫秒时间戳；一个可信来源都没有时返回 `null`（渲染成「—」）。
 */
export function resolveUpdatedAt(sources: UpdatedAtSources): number | null {
  // 主来源：官方采集时刻 与 账号余额最近一次成功采集时刻，取较晚者。
  let primary = trustedTime(sources.officialCollectedAt);
  for (const value of Object.values(sources.accountCreditUpdatedAt ?? {})) {
    primary = laterOf(primary, trustedTime(value));
  }
  if (primary !== null) return primary;

  // 主来源全缺时才回退到投影时刻：纯本地口径下它就是唯一依据。
  return trustedTime(sources.generatedAt);
}

/**
 * 判断「页面手里这份统计」是否已经落后于账号侧的新数据。
 *
 * ## 为什么需要它
 *
 * 积分页组件在切到别的页面时**不卸载**，`stats` 一直留在 React state 里。账号页
 * 「刷新」成功后数据确实变了（账本、官方缓存、`creditUpdatedAtMap` 全都推进），
 * 但积分页没有任何理由重新取数——于是切回来仍显示上一次的数字，
 * 要等 30 分钟轮询或手动点「刷新统计」才对。2026-12-03 实证：账本已是 537.93，
 * 页面还显示 449.82（17:24 的累计值）。
 *
 * ## 判据
 *
 * 拿「账号侧最近一次成功采集时刻」与「页面头部当前展示的更新时间」比：
 * 前者更晚 → 页面落后，需要重取。两者相等 / 后者更晚 → 不用动。
 *
 * 只比账号侧、不比 `generatedAt`：`generatedAt` 是投影时刻，每次取数都会变，
 * 拿它判断会导致自己触发自己（取数 → generatedAt 变新 → 又判定落后 → 再取数）。
 *
 * @param accountCreditUpdatedAt 账号 id → 最近一次成功采集时刻（`creditUpdatedAtMap`）
 * @param shownUpdatedAt 页面当前展示的「当前数据更新于」
 * @returns true = 账号侧有更新的数据，应当重新取数
 */
export function shouldReloadForAccountRefresh(
  accountCreditUpdatedAt: Readonly<Record<string, number>> | null | undefined,
  shownUpdatedAt: number | null | undefined,
): boolean {
  const shown = trustedTime(shownUpdatedAt);
  let latest: number | null = null;
  for (const value of Object.values(accountCreditUpdatedAt ?? {})) {
    latest = laterOf(latest, trustedTime(value));
  }
  if (latest === null) return false;
  // 页面从没有过更新时间（首次进站/纯本地口径）：交给既有的首屏加载逻辑，不在这里抢。
  if (shown === null) return false;
  return latest > shown;
}
