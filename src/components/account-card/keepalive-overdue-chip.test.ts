import { describe, expect, it } from "vitest";

import type { AccountMeta, CheckinConfig } from "@/lib/types";

import { keepaliveOverdueChip } from "./keepalive-overdue-chip";

const NOW = 1_800_000_000_000;

function account(patch: Partial<AccountMeta> = {}): AccountMeta {
  return {
    id: "account-1",
    uid: "uid-1",
    email: null,
    nickname: null,
    enterpriseName: null,
    expiresAt: null,
    refreshExpiresAt: null,
    refreshedAt: NOW - 25 * 3_600_000,
    createdAt: null,
    needsRelogin: false,
    needsReloginReason: null,
    ...patch,
  };
}

function config(patch: Partial<CheckinConfig> = {}): CheckinConfig {
  return {
    enabled: true,
    checkin_start: "",
    checkin_end: "",
    keepalive_days: 7,
    keepalive_max_idle_hours: 12,
    lazy_refresh_hours: 24,
    ...patch,
  };
}

describe("keepaliveOverdueChip", () => {
  it("shows overdue age after twice the idle interval", () => {
    expect(keepaliveOverdueChip(account(), config(), NOW)?.label).toBe("已 25 小时未续期");
  });

  it("clears the warning when the account is renewed", () => {
    expect(
      keepaliveOverdueChip(account({ refreshedAt: NOW - 3_600_000 }), config(), NOW),
    ).toBeNull();
  });

  it("does not duplicate the needs-relogin warning", () => {
    expect(
      keepaliveOverdueChip(
        account({ needsRelogin: true, needsReloginReason: "revoked" }),
        config(),
        NOW,
      ),
    ).toBeNull();
  });

  it("uses at least a six-hour warning threshold", () => {
    const chip = keepaliveOverdueChip(
      account({ refreshedAt: NOW - 5 * 3_600_000 }),
      config({ keepalive_max_idle_hours: 1 }),
      NOW,
    );
    expect(chip).toBeNull();
    expect(
      keepaliveOverdueChip(
        account({ refreshedAt: NOW - 6 * 3_600_000 }),
        config({ keepalive_max_idle_hours: 1 }),
        NOW,
      )?.hint,
    ).toContain("6 小时预警阈值");
  });

  it("does not warn while background keepalive is disabled", () => {
    expect(keepaliveOverdueChip(account(), config({ keepalive_days: 0 }), NOW)).toBeNull();
  });

  it("flags missing renewal timestamps as unknown", () => {
    expect(
      keepaliveOverdueChip(account({ refreshedAt: null, createdAt: null }), config(), NOW),
    ).toEqual({
      label: "续期时间未知",
      hint: "账号续期时间不可用，超过 24 小时预警阈值后可能被上游回收。",
    });
  });
});
