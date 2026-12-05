import { useState } from "react";
import { toast } from "sonner";

import * as api from "@/lib/api";
import type { AccountMeta } from "@/lib/types";
import { useAccountsStore } from "@/stores/accounts";
import { showKeepaliveNowResult } from "../keepalive-now-result";

export function useKeepaliveNow(accounts: AccountMeta[], busy: boolean) {
  const [running, setRunning] = useState(false);
  const reconcileAccounts = useAccountsStore((state) => state.reconcileAccounts);

  async function run() {
    if (running || busy || accounts.length === 0) return;
    setRunning(true);
    try {
      showKeepaliveNowResult(await api.runKeepaliveNow(), accounts);
      void reconcileAccounts().catch(() => {});
    } catch (error) {
      toast.error("全部续期失败", { description: api.asError(error) });
    } finally {
      setRunning(false);
    }
  }

  return { running, run };
}
