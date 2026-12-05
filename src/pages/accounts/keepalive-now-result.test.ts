import { describe, expect, it } from "vitest";

import type { AccountMeta, KeepaliveAccountConclusion } from "@/lib/types";

import { keepaliveNowToastModel } from "./keepalive-now-result";

const accounts = Array.from({ length: 12 }, (_, index) => ({
  id: `account-${index + 1}`,
  nickname: `账号 ${index + 1}`,
  uid: null,
  email: null,
  enterpriseName: null,
  expiresAt: null,
  refreshExpiresAt: null,
  refreshedAt: null,
  createdAt: null,
  needsRelogin: false,
  needsReloginReason: null,
} satisfies AccountMeta));

describe("keepaliveNowToastModel", () => {
  it("summarizes successes, lock skips, and relogin accounts with expandable detail rows", () => {
    const conclusions: KeepaliveAccountConclusion[] = accounts.slice(0, 10).map(
      (account, index) => ({
        account: index + 1,
        accountId: account.id,
        status: "processed",
        outcome: "refreshed",
      }),
    );
    conclusions.push({
      account: 11,
      accountId: accounts[10].id,
      status: "skipped",
      reason: "lock_busy",
    }, {
      account: 12,
      accountId: accounts[11].id,
      status: "skipped",
      reason: "revoked",
    });
    const summary = {
      checked: 12,
      successful: 10,
      skippedTotal: 2,
      skipped: { lock_busy: 1, revoked: 1 },
      needsRelogin: 1,
      failed: 0,
      elapsedMs: 200,
      accounts: conclusions,
    };

    const model = keepaliveNowToastModel(summary, [...accounts].reverse());

    expect(model.title).toBe("全部续期完成 · 成功 10 / 跳过 1 / 需重登 1");
    expect(model.warning).toBe(true);
    expect(model.details).toHaveLength(12);
    expect(model.details[10].label).toBe("账号 11：跳过（凭据锁忙）");
    expect(model.details[11].label).toBe("账号 12：需重新登录");
  });
});
