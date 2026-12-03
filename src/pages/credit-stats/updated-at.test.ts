import { describe, expect, it } from "vitest";

import { normalizeUpdatedAt, resolveUpdatedAt } from "./updated-at";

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
