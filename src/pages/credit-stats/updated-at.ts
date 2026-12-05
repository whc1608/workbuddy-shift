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
 * 账号侧最近一次**成功**采集时刻（`creditUpdatedAtMap` 里最晚的合法值）。
 *
 * 只认成功时刻：失败不推进该 map（见 `stores/accounts.ts`），非法值当缺失。
 *
 * @param accountCreditUpdatedAt 账号 id → 该账号余额最近一次成功采集时刻
 * @returns 毫秒时间戳；一个可信值都没有时返回 `null`
 */
export function latestAccountCreditAt(
  accountCreditUpdatedAt: Readonly<Record<string, number>> | null | undefined,
): number | null {
  let latest: number | null = null;
  for (const value of Object.values(accountCreditUpdatedAt ?? {})) {
    latest = laterOf(latest, trustedTime(value));
  }
  return latest;
}

/**
 * 页面手里这份统计是否已经落后于账号侧的新数据，需要重新投影一次。
 *
 * ## 为什么不能用 `resolveUpdatedAt` 的结果来比
 *
 * `resolveUpdatedAt` 的主来源**本身就包含** `max(creditUpdatedAtMap)`，拿它的返回值
 * 当「页面这份 stats 有多新」去和账号侧比，就是自己和自己比：`shown >= latest` 恒成立，
 * 判据永远为 false（2026-12-04 PR #67 实证，20 万组随机样本命中 0 次）。
 *
 * 所以这里比的是**两个互相独立的时刻**：
 * - `latest`：账号侧最近一次成功采集（`creditUpdatedAtMap`，由账号页/静默轮询推进）；
 * - `statsAsOf`：页面这份投影是什么时候取得的（`load()` 写入快照时记下）。
 *
 * 也不用 `generatedAt`：那是每次投影都会变的时刻，拿它当基线会让「取数 → 基线变新 →
 * 又判定落后 → 再取数」自己触发自己。
 *
 * @param accountCreditUpdatedAt 账号 id → 最近一次成功采集时刻
 * @param statsAsOf 页面当前这份 stats 的取得时刻（毫秒）
 * @returns true = 账号侧有更新的数据，应当重新投影
 */
export function shouldReprojectForAccountRefresh(
  accountCreditUpdatedAt: Readonly<Record<string, number>> | null | undefined,
  statsAsOf: number | null | undefined,
): boolean {
  const latest = latestAccountCreditAt(accountCreditUpdatedAt);
  if (latest === null) return false;
  const asOf = trustedTime(statsAsOf);
  // 页面还没有任何投影（首屏）：交给既有的首屏加载逻辑，这里不抢。
  if (asOf === null) return false;
  return latest > asOf;
}
