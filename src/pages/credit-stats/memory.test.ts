import { afterEach, beforeEach, describe, expect, it } from "vitest";

import {
  readPreference,
  subscribePreference,
  writePreference,
  type PersistedPreferenceOptions,
} from "@/lib/persisted-preference";

import {
  DETAIL_ACCOUNT_KEY_PREFIX,
  DETAIL_ACCOUNT_PREFERENCE_KEY,
  DETAIL_TAB_PREFERENCE_OPTIONS,
  persistDetailAccountSelection,
  readDetailAccountSelection,
} from "./account-details";
import type { ClientViewOption } from "./data";
import {
  CLIENT_VIEW_PREFERENCE,
  parseClientViewPreference,
  parseSectionList,
  resolveClientView,
  sanitizeSectionList,
} from "./view-preferences";

/**
 * 假 localStorage + 假 window。
 *
 * 本仓 vitest 是 `environment: "node"`，这两个全局都不存在，而偏好模块的读写全在它们
 * 上面（`localStorage.getItem/setItem`、`window.dispatchEvent/addEventListener`）。
 * 这里只做这一件事：装上假的、用完拆掉，让偏好模块在 node 里能跑真实代码路径。
 */
function installPreferenceStorage(): { store: Map<string, string>; restore: () => void } {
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
  Object.defineProperty(globalThis, "localStorage", {
    value: fakeLocalStorage,
    writable: true,
    configurable: true,
  });
  Object.defineProperty(globalThis, "window", { value: new EventTarget(), writable: true, configurable: true });
  return {
    store,
    restore: () => {
      Object.defineProperty(globalThis, "localStorage", {
        value: originalLocalStorage,
        writable: true,
        configurable: true,
      });
      Object.defineProperty(globalThis, "window", {
        value: originalWindow,
        writable: true,
        configurable: true,
      });
    },
  };
}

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
  let store = new Map<string, string>();
  let restore = () => {};

  beforeEach(() => {
    const installed = installPreferenceStorage();
    store = installed.store;
    restore = installed.restore;
  });

  afterEach(() => {
    store.clear();
    restore();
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

/**
 * 档位之外的第二个筛选维度：客户端。
 *
 * 核心回归是 T6.1：**派生展示值不许写存储**。曾经页面里有一个 effect，在
 * `clientOptions` 为空（首帧、数据暂缺）时把 `clientView` 归一成 `"all"` 并落盘，
 * 于是冷启动 / 数据延迟时用户上次选的客户端被覆盖成「全部客户端」——界面上看起来
 * 「记忆没生效」，而存储里已经丢了用户的选择。
 *
 * 现在分成两半：`CLIENT_VIEW_PREFERENCE` 只存用户主动点的值，`resolveClientView`
 * 纯函数负责算这一屏用哪个值。用例如下按场景分组命名。
 */
describe("积分页：客户端筛选的记忆（T6.1）", () => {
  let store = new Map<string, string>();
  let restore = () => {};

  beforeEach(() => {
    const installed = installPreferenceStorage();
    store = installed.store;
    restore = installed.restore;
  });

  afterEach(() => {
    store.clear();
    restore();
  });

  const VSCODE: ClientViewOption = { key: "vscode", label: "VS Code", count: 12 };
  const JETBRAINS: ClientViewOption = { key: "jetbrains", label: "JetBrains", count: 4 };

  it("键名与存储取值：认 all 与各客户端，认不出的一律「未设置」", () => {
    expect(CLIENT_VIEW_PREFERENCE.key).toBe("workbuddy-shift.credit-stats.client");
    // 「未设置」是空串，不是 "all"：两者必须能在存储层区分开（见下一条用例）。
    expect(CLIENT_VIEW_PREFERENCE.fallback).toBe("");
    expect(parseClientViewPreference("all")).toBe("all");
    expect(parseClientViewPreference("vscode")).toBe("vscode");
    expect(parseClientViewPreference("jetbrains")).toBe("jetbrains");
    for (const raw of ["", "All", "VS Code", "acme", "null", "undefined", "{}", "[1]"]) {
      expect(parseClientViewPreference(raw), `"${raw}" 应判为非法`).toBeNull();
    }
  });

  it("T6.1 复现：冷启动 clientOptions 为空时，不改写已存的客户端偏好", () => {
    // 用户上次选了 VS Code；这次进页面，stats 还没回来，clientOptions 是空数组。
    store.set(CLIENT_VIEW_PREFERENCE.key, "vscode");
    // 页面首帧读偏好（`usePersistedPreferenceState` 初始化时用的就是这个函数）。
    const preference = readPreference(CLIENT_VIEW_PREFERENCE);
    expect(preference).toBe("vscode");
    // 派生展示值：没有可选项，先按「全部客户端」渲染。
    const view = resolveClientView(preference, []);
    expect(view.value).toBe("all");
    // 但偏好仍记着 VS Code（等着数据回来自动恢复），不是被改写成「全部」。
    expect(view.unavailable).toBe("vscode");
    expect(store.get(CLIENT_VIEW_PREFERENCE.key)).toBe("vscode");
  });

  it("数据回来后自动恢复成用户选的客户端（无需用户再点一次）", () => {
    store.set(CLIENT_VIEW_PREFERENCE.key, "vscode");
    const view = resolveClientView(readPreference(CLIENT_VIEW_PREFERENCE), [VSCODE, JETBRAINS]);
    expect(view).toEqual({ value: "vscode", unavailable: null });
    expect(store.get(CLIENT_VIEW_PREFERENCE.key)).toBe("vscode");
  });

  it("账号被删 / 明细换范围后该客户端暂不可见：只降级展示，不覆盖偏好", () => {
    store.set(CLIENT_VIEW_PREFERENCE.key, "jetbrains");
    const view = resolveClientView(readPreference(CLIENT_VIEW_PREFERENCE), [VSCODE]);
    expect(view.value).toBe("all");
    expect(view.unavailable).toBe("jetbrains");
    expect(store.get(CLIENT_VIEW_PREFERENCE.key)).toBe("jetbrains");
  });

  it("主动选「全部客户端」是可持久化的取值：落盘为 all，且与「未设置」区分", () => {
    // 用户主动点菜单里的「全部客户端」——这是唯一允许的写入口。
    writePreference(CLIENT_VIEW_PREFERENCE, "all");
    expect(store.get(CLIENT_VIEW_PREFERENCE.key)).toBe("all");
    expect(readPreference(CLIENT_VIEW_PREFERENCE)).toBe("all");
    expect(resolveClientView(readPreference(CLIENT_VIEW_PREFERENCE), [VSCODE])).toEqual({
      value: "all",
      unavailable: null,
    });

    // 从没选过：读出来是空串（未设置），展示值同样是「全部」，但存储层能区分。
    store.delete(CLIENT_VIEW_PREFERENCE.key);
    expect(readPreference(CLIENT_VIEW_PREFERENCE)).toBe("");
    expect(store.has(CLIENT_VIEW_PREFERENCE.key)).toBe(false);
  });

  it("存储里是损坏值 / 旧键名时静默回退「未设置」，不抛错也不写回", () => {
    for (const raw of ["{", "null", "All", "workbuddy-shift", ""]) {
      store.set(CLIENT_VIEW_PREFERENCE.key, raw);
      expect(() => readPreference(CLIENT_VIEW_PREFERENCE), `"${raw}" 不应抛错`).not.toThrow();
      expect(readPreference(CLIENT_VIEW_PREFERENCE), `"${raw}" 应回退未设置`).toBe("");
      // 读取路径不得“顺手修复”存储：写回会把「不认识」变成「用户选了全部」。
      expect(store.get(CLIENT_VIEW_PREFERENCE.key)).toBe(raw);
    }
  });

  it("存储不可用（隐私模式）时读回未设置、写入静默失败且不广播", () => {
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
    const broadcasts: string[] = [];
    const off = subscribePreference(CLIENT_VIEW_PREFERENCE, () => broadcasts.push("changed"));
    try {
      expect(readPreference(CLIENT_VIEW_PREFERENCE)).toBe("");
      expect(resolveClientView(readPreference(CLIENT_VIEW_PREFERENCE), [])).toEqual({
        value: "all",
        unavailable: null,
      });
      expect(() => writePreference(CLIENT_VIEW_PREFERENCE, "vscode")).not.toThrow();
      expect(writePreference(CLIENT_VIEW_PREFERENCE, "vscode")).toBe(false);
      // 写不进去就不广播：否则订阅者会按存储回退值把刚做出的选择覆盖回去。
      expect(broadcasts).toEqual([]);
    } finally {
      off();
    }
  });
});

/**
 * 折叠区（账号消耗构成 / 模型分类 / 资源包明细）的展开状态。
 *
 * 关键点是**「全部收起」与「没有偏好」不是一回事**：前者是空数组（必须原样保存，
 * 下次进页仍然全收起），后者缺键（回退默认＝首次进入全展开）。这里用与页面同形的
 * `PersistedPreferenceOptions` 走真实的 `readPreference` / `writePreference`，
 * 顺便锁住 `?? fallback` 的语义（改成 `||` 或「空数组当无效」就会让全收起失效）。
 */
describe("积分页：折叠区展开状态的记忆（T6.2）", () => {
  let store = new Map<string, string>();
  let restore = () => {};

  beforeEach(() => {
    const installed = installPreferenceStorage();
    store = installed.store;
    restore = installed.restore;
  });

  afterEach(() => {
    store.clear();
    restore();
  });

  const SECTIONS = ["account-usage", "models", "resources"] as const;
  type Section = (typeof SECTIONS)[number];

  /** 与 `index.tsx` 的 `ACCORDION_PREFERENCE` 同形（键名/默认值另由 guard 测试锁住）。 */
  const OPTIONS: PersistedPreferenceOptions<Section[]> = {
    key: "workbuddy-shift.credit-stats.sections",
    fallback: [...SECTIONS],
    parse: (raw) => parseSectionList(raw, SECTIONS),
    serialize: (value) => JSON.stringify(value),
    eventName: "workbuddy-shift:credit-stats-sections-changed",
  };

  it("首次进入（没有记录）→ 全展开", () => {
    expect(store.has(OPTIONS.key)).toBe(false);
    expect(readPreference(OPTIONS)).toEqual(["account-usage", "models", "resources"]);
  });

  it("用户主动收起全部 → 存 []，下次进页仍是全部收起（不能被当成缺省而复展）", () => {
    writePreference(OPTIONS, []);
    expect(store.get(OPTIONS.key)).toBe("[]");
    expect(readPreference(OPTIONS)).toEqual([]);
  });

  it("用户只留一块展开 → 原样恢复（顺序即展开顺序）", () => {
    const remaining: Section[] = ["resources", "account-usage"];
    writePreference(OPTIONS, remaining);
    expect(readPreference(OPTIONS)).toEqual(["resources", "account-usage"]);
  });

  it("损坏 JSON / 顶层不是数组 → 回退全展开，不抛错", () => {
    for (const raw of ["{", "[]x", "null", '"models"', "3", "undefined"]) {
      store.set(OPTIONS.key, raw);
      expect(() => readPreference(OPTIONS), `"${raw}" 不应抛错`).not.toThrow();
      expect(readPreference(OPTIONS), `"${raw}" 应回退默认`).toEqual([...SECTIONS]);
    }
  });

  it("数组里的非字符串 / 已删区块被丢弃，重复项去重", () => {
    store.set(OPTIONS.key, JSON.stringify(["models", "gone", 42, null, "models", "account-usage"]));
    expect(readPreference(OPTIONS)).toEqual(["models", "account-usage"]);
    expect(sanitizeSectionList(["models", "models", 7], SECTIONS)).toEqual(["models"]);
  });

  it("写入超配额失败：静默降级、不抛错、不广播（本次会话内的 state 仍生效）", () => {
    Object.defineProperty(globalThis, "localStorage", {
      value: {
        getItem: (key: string) => store.get(key) ?? null,
        setItem: () => {
          throw new Error("QuotaExceededError");
        },
        removeItem: (key: string) => {
          store.delete(key);
        },
      },
      writable: true,
      configurable: true,
    });
    const broadcasts: string[] = [];
    const off = subscribePreference(OPTIONS, () => broadcasts.push("changed"));
    try {
      expect(() => writePreference(OPTIONS, [])).not.toThrow();
      expect(writePreference(OPTIONS, [])).toBe(false);
      expect(broadcasts).toEqual([]);
    } finally {
      off();
    }
  });

  it("parseSectionList 对空数组成立（「全部收起」不会被误判成无效）", () => {
    expect(parseSectionList("[]", SECTIONS)).toEqual([]);
    expect(parseSectionList("[]", SECTIONS)).not.toBeNull();
  });
});
