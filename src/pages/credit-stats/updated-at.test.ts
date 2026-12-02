import { describe, expect, it } from "vitest";

import { mergedUpdatedAt } from "./index";

/**
 * 「当前数据更新于」的时间戳合并。
 *
 * 2026-12-02 实证：账号页 19:18 点刷新，切到积分页仍显示 18:51。数据其实是同一份
 * （两边都订阅 `creditMap`），只是头部只认官方采集时刻，看不到账号页刚写下的时间。
 * 这一组锁住「取三者最新」的口径。
 */
describe("mergedUpdatedAt：两边刷新后的时间戳合并", () => {
  const at = (h: number, m: number): number => new Date(2026, 11, 2, h, m).getTime();

  it("只认官方采集时刻时就是它", () => {
    expect(mergedUpdatedAt(at(18, 51), null, {})).toBe(at(18, 51));
  });

  it("账号页刷新更晚时取账号页的时刻（18:51 → 19:18 那个场景）", () => {
    expect(mergedUpdatedAt(at(18, 51), at(18, 51), { a: at(19, 18) })).toBe(at(19, 18));
  });

  it("账号页刷新更早时仍取官方采集时刻，不会被旧值拉回去", () => {
    expect(mergedUpdatedAt(at(19, 18), at(19, 18), { a: at(18, 0) })).toBe(at(19, 18));
  });

  it("官方不可用时回落到 generatedAt", () => {
    expect(mergedUpdatedAt(undefined, at(20, 5), {})).toBe(at(20, 5));
  });

  it("三个来源都缺时返回 null（由 formatDateTime 渲染成「—」）", () => {
    expect(mergedUpdatedAt(null, null, {})).toBeNull();
    expect(mergedUpdatedAt(undefined, undefined, {})).toBeNull();
  });

  it("忽略 0 / 负数 / NaN 这类「有键但没意义」的时间值", () => {
    expect(mergedUpdatedAt(0, null, { a: 0, b: -5, c: Number.NaN })).toBeNull();
    expect(mergedUpdatedAt(at(9, 0), 0, { a: Number.NaN })).toBe(at(9, 0));
  });

  it("多个账号取最大的那个，而不是某个固定账号", () => {
    expect(
      mergedUpdatedAt(null, null, { a: at(10, 0), b: at(21, 30), c: at(15, 0) }),
    ).toBe(at(21, 30));
  });
});
