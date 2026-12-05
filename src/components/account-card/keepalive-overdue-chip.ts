import type { AccountMeta, CheckinConfig } from "@/lib/types";
import { keepaliveWarningHours } from "../keepalive-notices";

export interface KeepaliveOverdueChipState {
  label: string;
  hint: string;
}

export function keepaliveOverdueChip(
  account: AccountMeta,
  config: CheckinConfig | null | undefined,
  now: number,
): KeepaliveOverdueChipState | null {
  if (!config || config.keepalive_days <= 0 || account.needsRelogin) return null;
  const lastRenewedAt = (account.refreshedAt ?? 0) > 0 ? account.refreshedAt : account.createdAt;
  const warningHours = keepaliveWarningHours(config);
  if (lastRenewedAt == null) {
    return {
      label: "续期时间未知",
      hint: "账号续期时间不可用，超过 " + warningHours + " 小时预警阈值后可能被上游回收。",
    };
  }
  const idleHours = Math.max(0, Math.floor((now - lastRenewedAt) / 3_600_000));
  if (idleHours < warningHours) return null;
  return {
    label: "已 " + idleHours + " 小时未续期",
    hint:
      "账号已 " +
      idleHours +
      " 小时未续期，超过 " +
      warningHours +
      " 小时预警阈值，可能被上游回收。",
  };
}
