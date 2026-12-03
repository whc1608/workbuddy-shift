import type { AccountMeta } from "@/lib/types";

/**
 * 「续期未保存」chip（R13 T1.4）：把后端下发的 `refreshFailureReason` 变成卡片上的一句话。
 *
 * # 为什么单独一个模块
 *
 * 判定与文案要能被单测直接断言（不需要渲染 React），而 `status-chips.tsx` 已在
 * ARCHITECTURE 的「>500 行」豁免表里，不该再往里堆判定。做法与 `credential-state.ts`
 * 一致：纯函数 + 常量，渲染层只负责放进 chip 数组。
 *
 * # 为什么文案是「续期未保存」而不是「刷新失败」
 *
 * `refresh_failed_reason` 有三种来源，其中两种**不是**刷新失败：
 * 1. 接口暂时失败（断网 / 5xx / 429）——原凭据还有效，稍后自动重试；
 * 2. 续期成功但账号库写不进去（磁盘满 / 权限 / 杀软占用）——**新凭据已经拿到并在内存里**，
 *    只是没落盘（issue #202）；
 * 3. 抢不到凭据写入锁被跳过——一个字都没写。
 *
 * 三种都不等于「账号失效」（那才写 `needsRelogin`）。用「刷新失败」会让用户以为要重新登录，
 * 而正确的下一步多数时候只是稍后重试或检查磁盘。
 */

/** chip 文案：只描述「这次没保存成功」，不描述账号状态。 */
export const REFRESH_FAILURE_CHIP_LABEL = "续期未保存";

/** 账号卡片菜单里的重登入口文案（与 chip 提的路径逐字一致，避免两处说法不同）。 */
export const RELOGIN_MENU_LABEL = "重新登录";

export interface RefreshFailureChipState {
  /** chip 上的短文案（卡片宽度有限）。 */
  label: string;
  /** hover 说明：后端原文 + 用户可做的下一步。 */
  hint: string;
}

/**
 * 该账号是否要显示「续期未保存」chip；`null` = 不渲染（键缺省 / 空白串）。
 *
 * `hint` 里**原样引用后端文案**：它是唯一知道「为什么」的一方（哪种失败、错误码、
 * 磁盘错误原文），前端拼接任何前缀都可能与真实原因相悖。
 */
export function refreshFailureChip(account: AccountMeta): RefreshFailureChipState | null {
  const reason = account.refreshFailureReason?.trim();
  if (!reason) return null;
  const next = account.needsRelogin
    ? `：该账号同时显示「需重新登录」，请在本卡片菜单里选「${RELOGIN_MENU_LABEL}」`
    : `；可稍后重试刷新 Token，长期失败请检查磁盘空间与账号库文件权限，或在本卡片菜单里选「${RELOGIN_MENU_LABEL}」`;
  return { label: REFRESH_FAILURE_CHIP_LABEL, hint: `${reason}${next}` };
}
