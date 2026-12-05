import { toast } from "sonner";

import { displayName } from "@/lib/account-display";
import type { AccountMeta, KeepaliveNowSummary } from "@/lib/types";

interface KeepaliveNowToastModel {
  title: string;
  warning: boolean;
  details: { account: number; label: string }[];
}

const SKIP_LABELS: Record<string, string> = {
  at_rest: "临时解密副本",
  envelope: "加密信封无法自动续期",
  official_client: "该账号由官方客户端接管，建议勿在此处续期",
  live_unreadable: "暂时无法读取官方客户端凭据",
  lock_busy: "凭据锁忙",
  lock_unavailable: "无法取得保活锁",
  missing_refresh_token: "缺少刷新凭据",
};

export function keepaliveNowToastModel(
  summary: KeepaliveNowSummary,
  accounts: AccountMeta[],
): KeepaliveNowToastModel {
  const { successful, failed, needsRelogin } = summary;
  const skipped = summary.skippedTotal - needsRelogin - failed;
  const failureCount = failed > 0 ? ` / 失败 ${failed}` : "";
  const accountNames = new Map(accounts.map((account) => [account.id, displayName(account)]));
  const details = summary.accounts.map((entry) => {
    const name = accountNames.get(entry.accountId ?? "") ?? `账号序号 ${entry.account}`;
    let label = "已续期";
    if (entry.status === "processed") {
      if (entry.outcome === "adopted") label = "已采用最新凭据";
    } else if (entry.reason === "revoked") {
      label = "需重新登录";
    } else if (entry.reason === "temp_failed") {
      label = "暂时未能续期";
    } else if (entry.reason === "persist_failed") {
      label = "续期成功，凭据未能写入账号库";
    } else {
      label = `跳过（${SKIP_LABELS[entry.reason] ?? "本次无法续期"}）`;
    }
    return { account: entry.account, label: `${name}：${label}` };
  });

  return {
    title: `全部续期完成 · 成功 ${successful} / 跳过 ${skipped} / 需重登 ${needsRelogin}${failureCount}`,
    warning: summary.skippedTotal > 0,
    details,
  };
}

export function showKeepaliveNowResult(
  summary: KeepaliveNowSummary,
  accounts: AccountMeta[],
): void {
  const model = keepaliveNowToastModel(summary, accounts);
  const notify = model.warning ? toast.warning : toast.success;
  notify(model.title, {
    duration: 15_000,
    description: (
      <details className="max-w-[420px]">
        <summary className="cursor-pointer">展开明细（{model.details.length} 个账号）</summary>
        <ul className="mt-2 max-h-48 space-y-1 overflow-y-auto pl-4">
          {model.details.map(({ account, label }) => <li key={account}>{label}</li>)}
        </ul>
      </details>
    ),
  });
}
