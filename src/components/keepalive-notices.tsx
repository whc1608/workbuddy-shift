import type { CheckinConfig } from "@/lib/types";
import { cn } from "@/lib/utils";

type KeepaliveConfig = Pick<CheckinConfig, "keepalive_days" | "keepalive_max_idle_hours">;

export function keepaliveWarningHours(config: KeepaliveConfig): number {
  const hours = Math.max(1, Math.min(720, config.keepalive_max_idle_hours ?? 12));
  return Math.max(6, hours * 2);
}

export function KeepaliveNotices({ config, startupEnabled, className }: {
  config: KeepaliveConfig | null;
  startupEnabled?: boolean | null;
  className?: string;
}) {
  if (!config) return null;
  let message;
  if (config.keepalive_days <= 0) {
    message = "已关闭后台保活，账号可能被上游回收。";
  } else if (startupEnabled === false) {
    message = `未开启登录自启：关机超过约 ${keepaliveWarningHours(config)} 小时后账号可能被上游回收。请在设置中开启登录自启。`;
  } else {
    return null;
  }
  return <p role="status" className={cn("text-sm text-warning", className)}>{message}</p>;
}
