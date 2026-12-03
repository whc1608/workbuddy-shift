import type { PersistedPreferenceOptions } from "@/lib/persisted-preference";

import { CLIENT_VIEW_LABELS, type ClientViewOption, type CreditClientKey } from "./data";

/**
 * 积分页「记住上次看的角度」的**纯逻辑**：客户端筛选取值的解析与派生、折叠区展开
 * 列表的净化。两者都不碰 React / DOM，可以直接单测（本仓 vitest 是 node 环境，
 * 页面本身挂不起来，见 `index.guard.test.ts` 的说明）。
 *
 * 这里只守一条分界线：**存储里只放用户主动做的选择，展示值每次渲染现算。**
 * 两者混在一起就会出现「首帧选项还没来 → 顺手把偏好改写成『全部客户端』」这类
 * 静默覆盖（T6.1 实证：冷启动 / 数据延迟时「记住上次选择」失效，而用户从没点过
 * 「全部客户端」）。
 */

/**
 * 客户端筛选偏好的存储取值。
 *
 * `""` = **从未选择**（含存储损坏、不可用）；其余与 `CreditClientKey` 一致。
 * 「未设置」与「主动选过全部客户端」必须是两个值：合并成一个的话，既没法区分
 * 「用户要全部」与「还没选过」，也测不出「主动选全部真的落盘了」。
 */
export type ClientViewPreference = "" | CreditClientKey;

/**
 * 存储文本 → 偏好值。认不出的（旧键名、手写垃圾、`"null"`、大小写不一致）
 * 一律返回 `null`，由 `readPreference` 回退到「未设置」。
 */
export function parseClientViewPreference(raw: string): ClientViewPreference | null {
  if (Object.prototype.hasOwnProperty.call(CLIENT_VIEW_LABELS, raw)) {
    return raw as ClientViewPreference;
  }
  return null;
}

/**
 * 客户端筛选偏好（`workbuddy-shift.credit-stats.client`）。
 *
 * 只由 `ClientFilterMenu` 的 `onChange` 写入——即用户真的点了一次菜单。
 * 加载期、数据暂缺、选项被设置页过滤、切窗口导致值不可用，一律只走
 * `resolveClientView` 派生展示值，**不写这里**。
 */
export const CLIENT_VIEW_PREFERENCE: PersistedPreferenceOptions<ClientViewPreference> = {
  key: "workbuddy-shift.credit-stats.client",
  fallback: "",
  parse: parseClientViewPreference,
  serialize: (value) => value,
  eventName: "workbuddy-shift:credit-stats-client-changed",
};

/** 客户端筛选的派生结果。 */
export interface ClientViewResolution {
  /** 本次渲染实际生效的筛选值：`"all"` 或一个当前可选的客户端。 */
  value: CreditClientKey;
  /** 偏好里记着、但这一屏选项里没有的值；`null` 表示当前值就是用户的选择。 */
  unavailable: CreditClientKey | null;
}

/**
 * 由「用户的选择」+「当前可选项」派生本次渲染用的筛选值。**纯函数，不写存储。**
 *
 * 四种情形都收敛在这里，页面里不再有第二处归一逻辑：
 *
 * 1. **未设置**（首装 / 存储损坏 / 隐私模式）→ 展示全部；不回写存储，下次仍是「未设置」；
 * 2. **选了具体客户端且当前可选** → 用它；
 * 3. **选了具体客户端但这轮选项里没有** → 展示全部，并把这值标成 `unavailable`
 *    交给调用方做提示。触发原因全部在这条分支里：首帧 `clientOptions` 还是空数组
 *    （选项由异步 stats 派生）、取数中 / 数据暂缺、明细换了范围或账号被删后该客户端
 *    不再出现、用户在设置页关掉了该客户端。**这些都不是「用户改主意了」**，
 *    所以绝不能顺手改写偏好；
 * 4. **主动选过「全部」** → 展示全部，且不是 `unavailable`（菜单里不会多一句降级说明）。
 */
export function resolveClientView(
  preference: ClientViewPreference,
  options: readonly ClientViewOption[],
): ClientViewResolution {
  if (preference === "" || preference === "all") {
    return { value: "all", unavailable: null };
  }
  return options.some((option) => option.key === preference)
    ? { value: preference, unavailable: null }
    : { value: "all", unavailable: preference };
}

/**
 * 折叠区展开列表的净化：只保留 `allowed` 里的值并去重（顺序即展开顺序）。
 *
 * **空数组是合法结果**——用户主动收起了全部，不是「没有偏好」。调用方必须把 `[]`
 * 原样当结果用：回退成默认值（全展开）会让「收起全部」在下次进页时又弹开。
 * 去重是必须的：同一个 section 出现两次会让 Radix 同时展开两份内容。
 */
export function sanitizeSectionList<T extends string>(
  values: readonly unknown[],
  allowed: readonly T[],
): T[] {
  const known = values.filter((value): value is T => allowed.includes(value as T));
  return [...new Set(known)];
}

/**
 * 存储文本 → 展开列表。
 *
 * 损坏 JSON / 顶层不是数组 → `null`（由 `readPreference` 回退到默认全展开）；
 * 数组内的非字符串、已删区块一律丢弃；空数组原样保留（见 `sanitizeSectionList`）。
 */
export function parseSectionList<T extends string>(
  raw: string,
  allowed: readonly T[],
): T[] | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return null;
    return sanitizeSectionList(parsed as unknown[], allowed);
  } catch {
    return null;
  }
}
