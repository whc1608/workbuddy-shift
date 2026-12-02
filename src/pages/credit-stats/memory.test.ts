import { afterEach, beforeEach, describe, expect, it } from "vitest";

import {
  DETAIL_ACCOUNT_KEY_PREFIX,
  DETAIL_ACCOUNT_PREFERENCE_KEY,
  DETAIL_TAB_PREFERENCE_OPTIONS,
  persistDetailAccountSelection,
  readDetailAccountSelection,
} from "./account-details";

/**
 * 积分页「记住上次看的角度」的回归用例。
 *
 * 这几项曾经只存在于自用分支、从没进过上游，于是升级上游包后全部退回默认：
 * 账号筛选跳回第一个账号、子 Tab 跳回「积分明细」、折叠区只剩一块展开。
 * 用例锁住三件事：
 *
 * 1. 存储格式（`all` / `account:<id>` / `credits|requests`）——改了格式等于让老用户
 *    的选择静默失效；
 * 2. 缺省与损坏值一律回退，绝不带着非法值渲染；
 * 3. 「列表还没加载完」不能被写成「选了第一个账号」。
 */
describe("积分明细：账号筛选的记忆", () => {
  const store = new Map<string, string>();
  const originalLocalStorage = globalThis.localStorage;
  const originalWindow = globalThis.window;

  const fakeLocalStorage = {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, val: string) => {
      store.set(key, String(val));
    },
    removeItem: (key: string) => {
      store.delete(key);
    },
    clear: () => store.clear(),
    get length() {
      return store.size;
    },
    key: (index: number) => Array.from(store.keys())[index] ?? null,
  };

  beforeEach(() => {
    store.clear();
    Object.defineProperty(globalThis, "localStorage", { value: fakeLocalStorage, writable: true, configurable: true });
    Object.defineProperty(globalThis, "window", { value: new EventTarget(), writable: true, configurable: true });
  });

  afterEach(() => {
    store.clear();
    Object.defineProperty(globalThis, "localStorage", { value: originalLocalStorage, writable: true, configurable: true });
    Object.defineProperty(globalThis, "window", { value: originalWindow, writable: true, configurable: true });
  });

  it("键名与存储前缀是契约的一部分", () => {
    expect(DETAIL_ACCOUNT_PREFERENCE_KEY).toBe("workbuddy-shift.credit-detail-account");
    expect(DETAIL_ACCOUNT_KEY_PREFIX).toBe("account:");
  });

  it("没有记录时返回 null 账号，由 effectiveFilter 落到首个账号", () => {
    expect(readDetailAccountSelection()).toEqual({ kind: "account", accountId: null });
  });

  it("存 `all` 时恢复成「所有账号」", () => {
    store.set(DETAIL_ACCOUNT_PREFERENCE_KEY, "all");
    expect(readDetailAccountSelection()).toEqual({ kind: "all" });
  });

  it("存 `account:<id>` 时恢复成该账号", () => {
    store.set(DETAIL_ACCOUNT_PREFERENCE_KEY, "account:acc-42");
    expect(readDetailAccountSelection()).toEqual({ kind: "account", accountId: "acc-42" });
  });

  it("`account:` 后面为空时按「未选」处理，不当成账号 id 为空串的账号", () => {
    store.set(DETAIL_ACCOUNT_PREFERENCE_KEY, "account:");
    expect(readDetailAccountSelection()).toEqual({ kind: "account", accountId: null });
  });

  it("写入往返：选账号 → 读回来是同一个账号", () => {
    persistDetailAccountSelection({ kind: "account", accountId: "acc-7" });
    expect(store.get(DETAIL_ACCOUNT_PREFERENCE_KEY)).toBe("account:acc-7");
    expect(readDetailAccountSelection()).toEqual({ kind: "account", accountId: "acc-7" });
  });

  it("写入往返：选「所有账号」→ 读回来仍是「所有账号」", () => {
    persistDetailAccountSelection({ kind: "all" });
    expect(store.get(DETAIL_ACCOUNT_PREFERENCE_KEY)).toBe("all");
    expect(readDetailAccountSelection()).toEqual({ kind: "all" });
  });

  it("存储不可用（隐私模式）时不抛错，读到默认值", () => {
    Object.defineProperty(globalThis, "localStorage", {
      value: {
        getItem: () => {
          throw new Error("denied");
        },
        setItem: () => {
          throw new Error("denied");
        },
      },
      writable: true,
      configurable: true,
    });
    expect(() => readDetailAccountSelection()).not.toThrow();
    expect(readDetailAccountSelection()).toEqual({ kind: "account", accountId: null });
    expect(() => persistDetailAccountSelection({ kind: "all" })).not.toThrow();
  });
});

describe("积分明细：子 Tab 的记忆", () => {
  it("键名与默认值：默认「积分明细」", () => {
    expect(DETAIL_TAB_PREFERENCE_OPTIONS.key).toBe("workbuddy-shift.credit-detail-tab");
    expect(DETAIL_TAB_PREFERENCE_OPTIONS.fallback).toBe("credits");
  });

  it("只认 credits / requests，其它一律非法（回退默认）", () => {
    expect(DETAIL_TAB_PREFERENCE_OPTIONS.parse("credits")).toBe("credits");
    expect(DETAIL_TAB_PREFERENCE_OPTIONS.parse("requests")).toBe("requests");
    for (const raw of ["", "Requests", "tokens", "null"]) {
      expect(DETAIL_TAB_PREFERENCE_OPTIONS.parse(raw), `"${raw}" 应判为非法`).toBeNull();
    }
  });
});
