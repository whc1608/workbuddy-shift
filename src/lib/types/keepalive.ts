export type KeepaliveAccountConclusion = {
  account: number;
  accountId: string | null;
} & (
  | { status: "processed"; outcome: "refreshed" | "adopted" }
  | { status: "skipped"; reason: string }
);

export interface KeepaliveNowSummary {
  checked: number;
  successful: number;
  needsRelogin: number;
  failed: number;
  skippedTotal: number;
  skipped: Record<string, number>;
  elapsedMs: number;
  accounts: KeepaliveAccountConclusion[];
}
