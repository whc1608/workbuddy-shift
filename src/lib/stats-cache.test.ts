import { beforeEach, describe, expect, it, vi } from "vitest";

// 只替换统计相关的两个入口：本模块不碰其它 api，避免把整个 barrel 都 mock 掉。
vi.mock("@/lib/api", () => ({
  getTokenStatistics: vi.fn(),
  getCreditStatistics: vi.fn(),
}));

import * as api from "@/lib/api";
import type { CreditStatistics, TokenStatistics } from "@/lib/types";

import {
  __resetStatsCacheForTests,
  invalidateCreditStatisticsCache,
  invalidateTokenStatisticsCache,
  isTokenStatisticsCacheFresh,
  loadCreditStatistics,
  loadTokenStatistics,
  readCreditStatisticsCache,
  readCreditStatisticsCacheAt,
  readTokenStatisticsCache,
  TOKEN_CACHE_TTL_MS,
} from "./stats-cache";

const getTokenStatistics = vi.mocked(api.getTokenStatistics);
const getCreditStatistics = vi.mocked(api.getCreditStatistics);

/** 手写 deferred：用来制造「在途」状态（fake timers 不参与并发断言）。 */
function createDeferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (cause: unknown) => void;
} {
  let resolve: (value: T) => void = () => {};
  let reject: (cause: unknown) => void = () => {};
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeTokenStatistics(generatedAt: number): TokenStatistics {
  return { generatedAt, sources: [] };
}

function makeCreditStatistics(generatedAt: number): CreditStatistics {
  return {
    generatedAt,
    retentionDays: 30,
    coverageStartAt: null,
    summary: {
      currentRemaining: 0,
      currentCapacity: 0,
      usageToday: 0,
      usage7Days: 0,
      usageThisMonth: 0,
      todayCheckedInAccounts: 0,
      todaySuccess: 0,
      todayAlready: 0,
      todayFailed: 0,
    },
    daily: [],
    accounts: [],
    events: [],
  };
}

beforeEach(() => {
  __resetStatsCacheForTests();
  getTokenStatistics.mockReset();
  getCreditStatistics.mockReset();
});

describe("Token 统计缓存", () => {
  it("成功结果写入缓存，第二次调用不再发请求", async () => {
    const value = makeTokenStatistics(1_000);
    getTokenStatistics.mockResolvedValue(value);

    expect(readTokenStatisticsCache()).toBeNull();

    const first = await loadTokenStatistics();
    expect(first).toBe(value);
    expect(readTokenStatisticsCache()).toBe(value);

    const second = await loadTokenStatistics();
    expect(second).toBe(value);
    expect(getTokenStatistics).toHaveBeenCalledTimes(1);
  });

  it("在途请求被后来者 join：并发两次只调用一次接口（force 也一样）", async () => {
    const deferred = createDeferred<TokenStatistics>();
    getTokenStatistics.mockReturnValue(deferred.promise);

    const plain = loadTokenStatistics();
    const forced = loadTokenStatistics({ force: true });
    expect(getTokenStatistics).toHaveBeenCalledTimes(1);

    const value = makeTokenStatistics(2_000);
    deferred.resolve(value);

    await expect(plain).resolves.toBe(value);
    await expect(forced).resolves.toBe(value);
    expect(getTokenStatistics).toHaveBeenCalledTimes(1);
    expect(readTokenStatisticsCache()).toBe(value);
  });

  it("失败不写缓存、清空在途，下一次调用可以重试", async () => {
    getTokenStatistics.mockRejectedValueOnce(new Error("scan failed"));

    await expect(loadTokenStatistics()).rejects.toThrow("scan failed");
    expect(readTokenStatisticsCache()).toBeNull();

    const value = makeTokenStatistics(3_000);
    getTokenStatistics.mockResolvedValueOnce(value);

    await expect(loadTokenStatistics()).resolves.toBe(value);
    expect(getTokenStatistics).toHaveBeenCalledTimes(2);
    expect(readTokenStatisticsCache()).toBe(value);
  });

  it("失败后重新发起的是新请求（在途已被清空，不会 join 旧的 rejection）", async () => {
    const deferred = createDeferred<TokenStatistics>();
    getTokenStatistics.mockReturnValueOnce(deferred.promise);

    const first = loadTokenStatistics();
    deferred.reject(new Error("boom"));
    await expect(first).rejects.toThrow("boom");

    getTokenStatistics.mockResolvedValueOnce(makeTokenStatistics(4_000));
    const second = loadTokenStatistics();
    expect(getTokenStatistics).toHaveBeenCalledTimes(2);
    await expect(second).resolves.toMatchObject({ generatedAt: 4_000 });
  });

  it("force 绕过已缓存值重新请求，之后默认调用复用最新缓存", async () => {
    const first = makeTokenStatistics(5_000);
    getTokenStatistics.mockResolvedValueOnce(first);
    await loadTokenStatistics();

    const second = makeTokenStatistics(6_000);
    getTokenStatistics.mockResolvedValueOnce(second);

    await expect(loadTokenStatistics({ force: true })).resolves.toBe(second);
    expect(getTokenStatistics).toHaveBeenCalledTimes(2);
    expect(readTokenStatisticsCache()).toBe(second);

    await expect(loadTokenStatistics()).resolves.toBe(second);
    expect(getTokenStatistics).toHaveBeenCalledTimes(2);
  });
  it("新鲜窗口按 generatedAt 判定：10 分钟内新鲜、之后过期", async () => {
    expect(isTokenStatisticsCacheFresh(1_000)).toBe(false);

    const generatedAt = 1_000_000;
    getTokenStatistics.mockResolvedValueOnce(makeTokenStatistics(generatedAt));
    await loadTokenStatistics();

    expect(isTokenStatisticsCacheFresh(generatedAt + TOKEN_CACHE_TTL_MS - 1)).toBe(true);
    expect(isTokenStatisticsCacheFresh(generatedAt + TOKEN_CACHE_TTL_MS)).toBe(false);
  });
});

describe("积分统计缓存", () => {
  it("缓存命中时不发请求，refresh=true 才重新采集", async () => {
    const cached = makeCreditStatistics(10_000);
    getCreditStatistics.mockResolvedValueOnce(cached);

    await expect(loadCreditStatistics(false)).resolves.toBe(cached);
    await expect(loadCreditStatistics(false)).resolves.toBe(cached);
    expect(getCreditStatistics).toHaveBeenCalledTimes(1);
    expect(readCreditStatisticsCache()).toBe(cached);
    expect(getCreditStatistics).toHaveBeenLastCalledWith(false);

    const refreshed = makeCreditStatistics(20_000);
    getCreditStatistics.mockResolvedValueOnce(refreshed);
    await expect(loadCreditStatistics(true)).resolves.toBe(refreshed);
    expect(getCreditStatistics).toHaveBeenCalledTimes(2);
    expect(getCreditStatistics).toHaveBeenLastCalledWith(true);
    expect(readCreditStatisticsCache()).toBe(refreshed);
  });

  it("refresh=true 与 refresh=false 的在途请求互不 join", async () => {
    const refreshing = createDeferred<CreditStatistics>();
    const plain = createDeferred<CreditStatistics>();
    getCreditStatistics.mockReturnValueOnce(refreshing.promise).mockReturnValueOnce(plain.promise);

    const forced = loadCreditStatistics(true);
    const shared = loadCreditStatistics(false);
    expect(getCreditStatistics).toHaveBeenCalledTimes(2);

    // 同一 key 的第二次调用仍然 join。
    const forcedAgain = loadCreditStatistics(true);
    const sharedAgain = loadCreditStatistics(false);
    expect(getCreditStatistics).toHaveBeenCalledTimes(2);

    const plainValue = makeCreditStatistics(11_000);
    plain.resolve(plainValue);
    await expect(shared).resolves.toBe(plainValue);
    await expect(sharedAgain).resolves.toBe(plainValue);

    const forcedValue = makeCreditStatistics(22_000);
    refreshing.resolve(forcedValue);
    await expect(forced).resolves.toBe(forcedValue);
    await expect(forcedAgain).resolves.toBe(forcedValue);
  });

  it("失败不写缓存且可重试", async () => {
    getCreditStatistics.mockRejectedValueOnce(new Error("stats failed"));
    await expect(loadCreditStatistics(false)).rejects.toThrow("stats failed");
    expect(readCreditStatisticsCache()).toBeNull();

    const value = makeCreditStatistics(30_000);
    getCreditStatistics.mockResolvedValueOnce(value);
    await expect(loadCreditStatistics(false)).resolves.toBe(value);
    expect(getCreditStatistics).toHaveBeenCalledTimes(2);
  });

  it("invalidate 后重新回读（预热回填官方用量用）", async () => {
    const first = makeCreditStatistics(40_000);
    getCreditStatistics.mockResolvedValueOnce(first);
    await loadCreditStatistics(false);

    invalidateCreditStatisticsCache();
    expect(readCreditStatisticsCache()).toBeNull();

    const second = makeCreditStatistics(50_000);
    getCreditStatistics.mockResolvedValueOnce(second);
    await expect(loadCreditStatistics(false)).resolves.toBe(second);
    expect(getCreditStatistics).toHaveBeenCalledTimes(2);
    expect(readCreditStatisticsCache()).toBe(second);
  });
});

/**
 * 缓存**写入时刻**：积分页拿它当「手里这份投影有多新」的独立基线，
 * 用来判断账号侧（静默轮询）是否已经推进过（见 `pages/credit-stats/updated-at.ts`）。
 */
describe("readCreditStatisticsCacheAt：缓存写入时刻", () => {
  it("无缓存时返回 null", () => {
    expect(readCreditStatisticsCacheAt()).toBeNull();
  });

  it("成功写入后返回写入时刻，且不随时间推移变化", async () => {
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(1_234_567);
    getCreditStatistics.mockResolvedValueOnce(makeCreditStatistics(1_000));
    await loadCreditStatistics(false);

    expect(readCreditStatisticsCacheAt()).toBe(1_234_567);
    nowSpy.mockReturnValue(9_999_999);
    // 时刻是「写入那一刻」，不是「现在」：否则页面永远判不出自己落后。
    expect(readCreditStatisticsCacheAt()).toBe(1_234_567);
    nowSpy.mockRestore();
  });

  it("invalidate 后回到 null（基线不能留着旧时刻）", async () => {
    getCreditStatistics.mockResolvedValueOnce(makeCreditStatistics(2_000));
    await loadCreditStatistics(false);
    expect(readCreditStatisticsCacheAt()).not.toBeNull();

    invalidateCreditStatisticsCache();
    expect(readCreditStatisticsCacheAt()).toBeNull();
  });

  it("失败不写缓存，因此也没有写入时刻", async () => {
    getCreditStatistics.mockRejectedValueOnce(new Error("stats failed"));
    await expect(loadCreditStatistics(false)).rejects.toThrow("stats failed");
    expect(readCreditStatisticsCacheAt()).toBeNull();
  });
});

/**
 * R9-01：「已删除会话的统计」的开关 / 清空会改变下一次扫描的结果，但已缓存的那份响应
 * 里仍然带着历史行。清缓存是让「关了开关 → 历史行消失」在 10 分钟窗口内也成立的唯一手段。
 */
describe("invalidateTokenStatisticsCache", () => {
  it("清掉缓存值，下一次读真的重新扫描", async () => {
    const first = makeTokenStatistics(1_000_000);
    getTokenStatistics.mockResolvedValueOnce(first);
    await loadTokenStatistics();

    invalidateTokenStatisticsCache();
    expect(readTokenStatisticsCache()).toBeNull();
    expect(isTokenStatisticsCacheFresh()).toBe(false);

    const second = makeTokenStatistics(2_000_000);
    getTokenStatistics.mockResolvedValueOnce(second);
    await expect(loadTokenStatistics()).resolves.toBe(second);
    expect(getTokenStatistics).toHaveBeenCalledTimes(2);
    expect(readTokenStatisticsCache()).toBe(second);
  });
});

/**
 * 失效的**代次校验**（T7-d）。
 *
 * 只清缓存值挡不住在途请求：请求 A 在途 → 用户手动刷新成功（缓存被清）→ A 才返回，
 * 把**失效前发起**的旧结果写回缓存，下一次进页照样读到旧数字。修法是给缓存加一个
 * 代次：每次失效 +1，请求发出时记下当时的代次，返回时代次变了就只把结果交给调用方。
 */
describe("缓存代次校验：失效前发出的在途请求不得复活缓存", () => {
  it("积分统计：失效后旧的在途响应不写回缓存，但仍返回给调用方", async () => {
    const stale = makeCreditStatistics(60_000);
    const deferred = createDeferred<CreditStatistics>();
    getCreditStatistics.mockReturnValueOnce(deferred.promise);

    const pending = loadCreditStatistics(false); // 代次 N 时发出
    invalidateCreditStatisticsCache(); // 手动刷新成功 → 缓存被清，代次 N+1
    expect(readCreditStatisticsCache()).toBeNull();

    deferred.resolve(stale);
    // 不吞成功回调：等着这次响应的页面仍然要拿到数据。
    await expect(pending).resolves.toBe(stale);
    // 但绝不写回缓存。
    expect(readCreditStatisticsCache()).toBeNull();
  });

  it("积分统计：失效后新发出的请求照常写缓存", async () => {
    const stale = makeCreditStatistics(61_000);
    const deferred = createDeferred<CreditStatistics>();
    getCreditStatistics.mockReturnValueOnce(deferred.promise);

    const pending = loadCreditStatistics(false);
    invalidateCreditStatisticsCache();
    deferred.resolve(stale);
    await pending;
    expect(readCreditStatisticsCache()).toBeNull();

    const fresh = makeCreditStatistics(62_000);
    getCreditStatistics.mockResolvedValueOnce(fresh);
    await expect(loadCreditStatistics(false)).resolves.toBe(fresh);
    expect(readCreditStatisticsCache()).toBe(fresh);
  });

  it("积分统计：多次失效后旧代次的响应依然不写缓存", async () => {
    const stale = makeCreditStatistics(63_000);
    const deferred = createDeferred<CreditStatistics>();
    getCreditStatistics.mockReturnValueOnce(deferred.promise);

    const pending = loadCreditStatistics(true);
    invalidateCreditStatisticsCache();
    invalidateCreditStatisticsCache();

    deferred.resolve(stale);
    await pending;
    expect(readCreditStatisticsCache()).toBeNull();
  });

  it("Token 统计：失效前的在途响应不写缓存", async () => {
    const stale = makeTokenStatistics(64_000);
    const deferred = createDeferred<TokenStatistics>();
    getTokenStatistics.mockReturnValueOnce(deferred.promise);

    const pending = loadTokenStatistics();
    invalidateTokenStatisticsCache();

    deferred.resolve(stale);
    await expect(pending).resolves.toBe(stale);
    expect(readTokenStatisticsCache()).toBeNull();
    expect(isTokenStatisticsCacheFresh()).toBe(false);
  });

  it("两个 key 的代次互相独立（清积分缓存不影响 Token 缓存的正常写入）", async () => {
    const tokenValue = makeTokenStatistics(65_000);
    const pendingToken = createDeferred<TokenStatistics>();
    getTokenStatistics.mockReturnValueOnce(pendingToken.promise);

    const tokenRequest = loadTokenStatistics();
    invalidateCreditStatisticsCache();
    pendingToken.resolve(tokenValue);
    await tokenRequest;

    // Token 侧代次没变，照常写缓存。
    expect(readTokenStatisticsCache()).toBe(tokenValue);
  });
});
