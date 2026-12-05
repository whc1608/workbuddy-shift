import { describe, expect, it } from "vitest";

import {
  latestAccountCreditAt,
  normalizeUpdatedAt,
  resolveUpdatedAt,
  shouldReprojectForAccountRefresh,
} from "./updated-at";

/**
 * 「当前数据更新于」的三级口径。
 *
 * 2026-12-02 实证一：账号页 19:18 点刷新，切到积分页仍显示 18:51。数据其实是同一份
 * （两边都订阅 `creditMap`），只是头部只认官方采集时刻，看不到账号页刚写下的时间。
 *
 * 2026-12-04 实证二（本轮修正）：把 `generatedAt`（投影生成时间）与采集时间放在同一
 * 层级取最大值，会让**一次普通重算**把「刚更新」推到 now——用户点「刷新统计」后数据库
 * 其实没有重新采集官方用量。所以这里锁的是「主来源优先、`generatedAt` 只兜底」。
 */
describe("resolveUpdatedAt：两边刷新后的时间戳合并", () => {
  const at = (h: number, m: number): number => new Date(2026, 11, 2, h, m).getTime();

  it("只认官方采集时刻时就是它", () => {
    expect(resolveUpdatedAt({ officialCollectedAt: at(18, 51) })).toBe(at(18, 51));
  });

  it("账号页刷新更晚时取账号页的时刻（18:51 → 19:18 那个场景）", () => {
    expect(
      resolveUpdatedAt({
        officialCollectedAt: at(18, 51),
        accountCreditUpdatedAt: { a: at(19, 18) },
      }),
    ).toBe(at(19, 18));
  });

  it("账号页刷新更早时仍取官方采集时刻，不会被旧值拉回去", () => {
    expect(
      resolveUpdatedAt({
        officialCollectedAt: at(19, 18),
        accountCreditUpdatedAt: { a: at(18, 0) },
      }),
    ).toBe(at(19, 18));
  });

  it("多个账号取最新的那个成功采集时间，而不是某个固定账号", () => {
    expect(
      resolveUpdatedAt({
        officialCollectedAt: null,
        accountCreditUpdatedAt: { a: at(10, 0), b: at(21, 30), c: at(15, 0) },
      }),
    ).toBe(at(21, 30));
  });

  it("官方不可用、账号页也没刷过时才回落到 generatedAt", () => {
    expect(resolveUpdatedAt({ officialCollectedAt: undefined, generatedAt: at(20, 5) })).toBe(
      at(20, 5),
    );
    expect(resolveUpdatedAt({ accountCreditUpdatedAt: {}, generatedAt: at(20, 5) })).toBe(at(20, 5));
  });

  it("主来源存在时，更晚的 generatedAt 不推进显示时间（普通重算不算更新）", () => {
    const generatedAt = at(23, 50);
    expect(
      resolveUpdatedAt({
        officialCollectedAt: at(18, 51),
        accountCreditUpdatedAt: { a: at(19, 18) },
        generatedAt,
      }),
    ).toBe(at(19, 18));
    // 官方可用、账号页没刷过，也一样：still 官方采集时刻。
    expect(resolveUpdatedAt({ officialCollectedAt: at(18, 51), generatedAt })).toBe(at(18, 51));
  });

  it("三个来源都缺时返回 null（由 formatDateTime 渲染成「—」）", () => {
    expect(resolveUpdatedAt({})).toBeNull();
    expect(
      resolveUpdatedAt({ officialCollectedAt: null, accountCreditUpdatedAt: {}, generatedAt: null }),
    ).toBeNull();
    expect(
      resolveUpdatedAt({ officialCollectedAt: undefined, generatedAt: undefined }),
    ).toBeNull();
  });

  it("忽略 0 / 负数 / NaN / Infinity 这类「有键但没意义」的时间值", () => {
    // 不能把 0 当合法时间：`formatDateTime(0)` 渲染出来是 1970。
    expect(
      resolveUpdatedAt({
        officialCollectedAt: 0,
        accountCreditUpdatedAt: { a: 0, b: -5, c: Number.NaN, d: Number.POSITIVE_INFINITY },
        generatedAt: null,
      }),
    ).toBeNull();
  });

  it("非法值不参与比较，也不会挤掉同组里的合法值", () => {
    expect(
      resolveUpdatedAt({
        officialCollectedAt: at(9, 0),
        accountCreditUpdatedAt: { a: Number.NaN, b: Number.NEGATIVE_INFINITY },
        generatedAt: Number.NaN,
      }),
    ).toBe(at(9, 0));
    // 主来源整组非法 → 回落到合法的 generatedAt，而不是返回 0。
    expect(
      resolveUpdatedAt({
        officialCollectedAt: Number.NaN,
        accountCreditUpdatedAt: { a: 0 },
        generatedAt: at(20, 5),
      }),
    ).toBe(at(20, 5));
  });
});

describe("normalizeUpdatedAt：单值归一", () => {
  it("合法毫秒时间戳原样返回", () => {
    expect(normalizeUpdatedAt(1_800_000_000_000)).toBe(1_800_000_000_000);
  });

  it("零 / 负数 / NaN / Infinity / 非数字一律当缺失", () => {
    expect(normalizeUpdatedAt(0)).toBeNull();
    expect(normalizeUpdatedAt(-1)).toBeNull();
    expect(normalizeUpdatedAt(Number.NaN)).toBeNull();
    expect(normalizeUpdatedAt(Number.POSITIVE_INFINITY)).toBeNull();
    expect(normalizeUpdatedAt(Number.NEGATIVE_INFINITY)).toBeNull();
    expect(normalizeUpdatedAt(null)).toBeNull();
    expect(normalizeUpdatedAt(undefined)).toBeNull();
  });
});

/**
 * 「账号侧刷新过之后，积分页要不要重新投影」的判据。
 *
 * 2026-12-04 PR #67 的教训：判据一度写成 `shouldReload(map, resolveUpdatedAt(...))`，
 * 而 `resolveUpdatedAt` 的主来源本身就包含 `max(map)`，于是 `latest > shown` 恒为 false
 * ——纯函数单测全绿，接线一次都没触发过。这一组除了纯函数边界，还专门锁**真实接线**：
 * 拿 `resolveUpdatedAt` 的返回值当基线必须仍然判为「不用重投影」，防止再退回去。
 */
describe("latestAccountCreditAt：账号侧最近一次成功采集", () => {
  const at = (h: number, m: number): number => new Date(2026, 11, 3, h, m).getTime();

  it("多个账号取最晚的那个", () => {
    expect(latestAccountCreditAt({ a: at(10, 0), b: at(21, 0) })).toBe(at(21, 0));
  });

  it("非法值当缺失，不参与比较", () => {
    expect(latestAccountCreditAt({ a: 0, b: Number.NaN })).toBeNull();
    expect(latestAccountCreditAt({ a: Number.POSITIVE_INFINITY, b: at(19, 11) })).toBe(at(19, 11));
  });

  it("空 map / null / undefined 都返回 null", () => {
    expect(latestAccountCreditAt({})).toBeNull();
    expect(latestAccountCreditAt(null)).toBeNull();
    expect(latestAccountCreditAt(undefined)).toBeNull();
  });
});

describe("shouldReprojectForAccountRefresh：账号侧更新后是否重新投影", () => {
  const at = (h: number, m: number): number => new Date(2026, 11, 3, h, m).getTime();

  it("账号侧比页面新 → 重新投影（静默轮询后的场景）", () => {
    expect(shouldReprojectForAccountRefresh({ a: at(19, 11) }, at(17, 24))).toBe(true);
  });

  it("两者相等 → 不动，避免死循环", () => {
    expect(shouldReprojectForAccountRefresh({ a: at(19, 11) }, at(19, 11))).toBe(false);
  });

  it("页面比账号侧新 → 不动，不能把新数字拉回旧的", () => {
    expect(shouldReprojectForAccountRefresh({ a: at(17, 24) }, at(19, 11))).toBe(false);
  });

  it("页面还没有任何投影（首屏）→ 不动，交给既有首屏加载", () => {
    expect(shouldReprojectForAccountRefresh({ a: at(19, 11) }, 0)).toBe(false);
    expect(shouldReprojectForAccountRefresh({ a: at(19, 11) }, null)).toBe(false);
    expect(shouldReprojectForAccountRefresh({ a: at(19, 11) }, undefined)).toBe(false);
  });

  it("账号侧没有可信时间 → 不动", () => {
    expect(shouldReprojectForAccountRefresh({}, at(17, 24))).toBe(false);
    expect(shouldReprojectForAccountRefresh(null, at(17, 24))).toBe(false);
    expect(shouldReprojectForAccountRefresh({ a: Number.NaN }, at(17, 24))).toBe(false);
  });

  /**
   * 真实接线回归锁：页面**不能**拿 `resolveUpdatedAt(...)` 的返回值当「页面有多新」。
   * 那个值已经包含账号侧时间，拿它比较是自比较、恒为 false——PR #67 就是这样空转的。
   */
  it("拿 resolveUpdatedAt 的结果当基线是自比较，必须判为不重投影（防退回 PR #67）", () => {
    const map = { a: at(19, 11) };
    const shown = resolveUpdatedAt({
      officialCollectedAt: at(18, 0),
      accountCreditUpdatedAt: map,
      generatedAt: at(23, 50),
    });
    expect(shouldReprojectForAccountRefresh(map, shown)).toBe(false);
  });

  it("重投影后基线推进到账号侧时刻，不会自己触发自己", () => {
    const map = { a: at(19, 11) };
    // 第一次：页面旧 → 要重投影；重投影后基线 = 账号侧时刻 → 不再触发。
    expect(shouldReprojectForAccountRefresh(map, at(17, 24))).toBe(true);
    expect(shouldReprojectForAccountRefresh(map, at(19, 11))).toBe(false);
  });
});
