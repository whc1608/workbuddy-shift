import { describe, expect, it } from "vitest";

import type { AccountMeta } from "@/lib/types";

import {
  REFRESH_FAILURE_CHIP_LABEL,
  RELOGIN_MENU_LABEL,
  refreshFailureChip,
} from "./refresh-failure-chip";

/** 只填判定要用的字段：其余字段与本用例无关。 */
function account(patch: Partial<AccountMeta> = {}): AccountMeta {
  return {
    id: "id-a",
    uid: "uid-a",
    email: null,
    nickname: null,
    enterpriseName: null,
    expiresAt: null,
    refreshExpiresAt: null,
    refreshedAt: null,
    createdAt: null,
    needsRelogin: false,
    needsReloginReason: null,
    ...patch,
  };
}

describe("refreshFailureChip", () => {
  it("键缺省 / 空白串时不渲染 chip（旧后端与健康账号行为不变）", () => {
    expect(refreshFailureChip(account())).toBeNull();
    expect(refreshFailureChip(account({ refreshFailureReason: "" }))).toBeNull();
    expect(refreshFailureChip(account({ refreshFailureReason: "   " }))).toBeNull();
  });

  it("有原因时给固定短文案，并在 hover 里原样引用后端文案", () => {
    const reason =
      "续期成功但账号库写入失败（设备上没有空间），本次新凭据已保留在内存，稍后自动重试";
    const chip = refreshFailureChip(account({ refreshFailureReason: reason }));
    expect(chip).not.toBeNull();
    expect(chip?.label).toBe(REFRESH_FAILURE_CHIP_LABEL);
    // 后端原文逐字保留：前端不得改写、不得替换成自己的猜测。
    expect(chip?.hint.startsWith(reason)).toBe(true);
    expect(chip?.hint).toContain(`「${RELOGIN_MENU_LABEL}」`);
  });

  it("同时带 needsRelogin 时指向重登（两种状态一起出现时只给一条路径）", () => {
    const chip = refreshFailureChip(
      account({ refreshFailureReason: "续期被拒（code=12153）", needsRelogin: true }),
    );
    expect(chip?.hint).toContain("需重新登录");
    expect(chip?.hint).toContain(`「${RELOGIN_MENU_LABEL}」`);
  });

  it("只写不落盘（不是账号失效）时不提「需重新登录」", () => {
    const chip = refreshFailureChip(
      account({ refreshFailureReason: "续期暂时失败（code=-1）" }),
    );
    expect(chip?.hint).not.toContain("需重新登录");
    expect(chip?.hint).toContain("稍后重试");
  });
});
