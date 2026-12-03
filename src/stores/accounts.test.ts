import { beforeEach, describe, expect, it, vi } from "vitest";

/**
 * 账号 store 里**积分取数**的行为测试。
 *
 * 这一组锁的是三件曾经出过事的事：
 * 1. `creditUpdatedAtMap` 被当成「最近一次查询时间」无条件写入（含失败）——
 *    积分页头部「当前数据更新于」据此显示，失败会冒充数据更新时间，并覆盖上次成功时间；
 * 2. 静默轮询（`silent: true`）也会清积分统计缓存，导致积分页每次轮询后做一次
 *    没必要的全量重算；
 * 3. 同一账号两次刷新重叠时「先发后回」的旧结果覆盖后发先回的新结果。
 *
 * `accounts.ts` 只依赖 zustand + `@/lib/api` + `@/lib/stats-cache`，没有 React，
 * 因此可以在 node 环境直接跑（不需要 jsdom）。两个外部依赖都按需 mock，
 * 只提供 store 真正用到的那几个入口。
 */
const mocks = vi.hoisted(() => ({
  getStatus: vi.fn(),
  getAccounts: vi.fn(),
  getCreditExpiry: vi.fn(),
  deleteAccount: vi.fn(),
  importLocal: vi.fn(),
  asError: vi.fn((cause: unknown) => (cause instanceof Error ? cause.message : String(cause))),
  invalidateCreditStatisticsCache: vi.fn(),
}));

vi.mock("@/lib/api", () => ({
  getStatus: mocks.getStatus,
  getAccounts: mocks.getAccounts,
  getCreditExpiry: mocks.getCreditExpiry,
  deleteAccount: mocks.deleteAccount,
  importLocal: mocks.importLocal,
  asError: mocks.asError,
}));

vi.mock("@/lib/stats-cache", () => ({
  invalidateCreditStatisticsCache: mocks.invalidateCreditStatisticsCache,
}));

import type { CreditExpiry } from "@/lib/types";

import { useAccountsStore } from "./accounts";

/** 手写 deferred：用来制造「在途」与「乱序完成」。 */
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

function creditOk(remaining: number): CreditExpiry {
  return { ok: true, accountId: "a", totalRemaining: remaining, resources: [] };
}

beforeEach(() => {
  // 先还原上一次用例里对 `Date.now` 的改写（避免时间戳跨用例泄漏），再重置 mock 行为。
  vi.restoreAllMocks();
  mocks.getStatus.mockReset();
  mocks.getAccounts.mockReset();
  mocks.getCreditExpiry.mockReset();
  mocks.deleteAccount.mockReset();
  mocks.importLocal.mockReset();
  mocks.invalidateCreditStatisticsCache.mockReset();
  mocks.asError.mockReset();
  mocks.asError.mockImplementation((cause: unknown) =>
    cause instanceof Error ? cause.message : String(cause),
  );
  useAccountsStore.setState({
    accounts: [],
    creditMap: {},
    creditLoadingMap: {},
    creditUpdatedAtMap: {},
    refreshingCredits: false,
    lastCreditRefreshAt: 0,
  });
});

describe("loadCredits：成功才推进 creditUpdatedAtMap", () => {
  it("成功取数写入余额，并记下本次成功采集时刻", async () => {
    vi.spyOn(Date, "now").mockReturnValue(1_000);
    mocks.getCreditExpiry.mockResolvedValue(creditOk(42));

    await useAccountsStore.getState().refreshCredits(["a"]);

    const state = useAccountsStore.getState();
    expect(state.creditMap.a).toMatchObject({ ok: true, totalRemaining: 42 });
    expect(state.creditUpdatedAtMap.a).toBe(1_000);
  });

  it("失败时不推进时间戳，且上一次成功时间仍然可读", async () => {
    useAccountsStore.setState({ creditUpdatedAtMap: { a: 500 } });
    vi.spyOn(Date, "now").mockReturnValue(9_999);
    mocks.getCreditExpiry.mockResolvedValue({ ok: false, error: "boom" });

    await useAccountsStore.getState().refreshCredits(["a"]);

    const state = useAccountsStore.getState();
    // 失败结果本身仍写进 `creditMap`（错误文案要用），但时间戳不动。
    expect(state.creditMap.a).toMatchObject({ ok: false, error: "boom" });
    expect(state.creditUpdatedAtMap.a).toBe(500);
  });

  it("抛异常也归一成失败结果，同样不推进时间戳", async () => {
    useAccountsStore.setState({ creditUpdatedAtMap: { a: 500 } });
    vi.spyOn(Date, "now").mockReturnValue(9_999);
    mocks.getCreditExpiry.mockRejectedValue(new Error("ipc down"));

    await useAccountsStore.getState().refreshCredits(["a"]);

    const state = useAccountsStore.getState();
    expect(state.creditMap.a).toMatchObject({ ok: false, error: "ipc down" });
    expect(state.creditUpdatedAtMap.a).toBe(500);
  });
});

describe("loadCredits：统计缓存的失效时机", () => {
  it("用户主动刷新（force 且非静默）成功后清统计缓存", async () => {
    mocks.getCreditExpiry.mockResolvedValue(creditOk(10));

    await useAccountsStore.getState().refreshCredits(["a"]);

    expect(mocks.invalidateCreditStatisticsCache).toHaveBeenCalledTimes(1);
  });

  it("静默轮询不清统计缓存（否则积分页每次轮询都要全量重算）", async () => {
    mocks.getCreditExpiry.mockResolvedValue(creditOk(10));

    await useAccountsStore.getState().refreshCredits(["a"], { silent: true });

    expect(mocks.getCreditExpiry).toHaveBeenCalledTimes(1);
    expect(mocks.invalidateCreditStatisticsCache).not.toHaveBeenCalled();
  });

  it("只补未缓存 id 的加载不清统计缓存", async () => {
    mocks.getCreditExpiry.mockResolvedValue(creditOk(10));

    await useAccountsStore.getState().ensureCredits(["a"]);

    expect(mocks.invalidateCreditStatisticsCache).not.toHaveBeenCalled();
  });
});

describe("loadCredits：乱序完成只留新值", () => {
  it("先发后回的旧响应不得覆盖后发先回的新结果", async () => {
    const first = createDeferred<CreditExpiry>();
    const second = createDeferred<CreditExpiry>();
    mocks.getCreditExpiry
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    vi.spyOn(Date, "now").mockReturnValue(7_000);

    const olderRefresh = useAccountsStore.getState().refreshCredits(["a"]);
    const newerRefresh = useAccountsStore.getState().refreshCredits(["a"]);
    // 两次都是 force，`creditInflight` 不阻止发起，接口被调用两次。
    expect(mocks.getCreditExpiry).toHaveBeenCalledTimes(2);

    // 后发的先回：写入新结果。
    second.resolve(creditOk(200));
    await newerRefresh;
    expect(useAccountsStore.getState().creditMap.a).toMatchObject({ totalRemaining: 200 });

    // 先发的后回：整次丢弃，不覆盖已写入的新值。
    first.resolve(creditOk(100));
    await olderRefresh;

    const state = useAccountsStore.getState();
    expect(state.creditMap.a).toMatchObject({ totalRemaining: 200 });
    expect(state.creditUpdatedAtMap.a).toBe(7_000);
  });

  it("旧响应失败也不得把新结果改回失败态", async () => {
    const first = createDeferred<CreditExpiry>();
    const second = createDeferred<CreditExpiry>();
    mocks.getCreditExpiry
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);

    const olderRefresh = useAccountsStore.getState().refreshCredits(["a"]);
    const newerRefresh = useAccountsStore.getState().refreshCredits(["a"]);

    second.resolve(creditOk(300));
    await newerRefresh;

    first.resolve({ ok: false, error: "stale failure" });
    await olderRefresh;

    expect(useAccountsStore.getState().creditMap.a).toMatchObject({
      ok: true,
      totalRemaining: 300,
    });
  });
});

describe("deleteAccount：在途响应不得给已删账号写回数据", () => {
  it("删除后迟到的响应被丢弃", async () => {
    const pending = createDeferred<CreditExpiry>();
    mocks.getCreditExpiry.mockReturnValueOnce(pending.promise);
    mocks.deleteAccount.mockResolvedValue(undefined);

    const refresh = useAccountsStore.getState().refreshCredits(["a"]);
    await useAccountsStore.getState().deleteAccount("a");

    pending.resolve(creditOk(55));
    await refresh;

    const state = useAccountsStore.getState();
    expect(state.creditMap.a).toBeUndefined();
    expect(state.creditUpdatedAtMap.a).toBeUndefined();
  });
});
