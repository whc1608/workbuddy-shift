import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { AccountMeta, CheckinConfig, CredentialConfig } from "@/lib/types";

import {
  AccountStatusChips,
  DECRYPTABLE_CREDENTIAL_HINT,
  DECRYPTABLE_CREDENTIAL_LABEL,
  ENCRYPTED_CREDENTIAL_HINT,
  ENCRYPTED_CREDENTIAL_LABEL,
  ENCRYPTED_CREDENTIAL_PROBE_FAILED_HINT,
  ENCRYPTED_CREDENTIAL_READ_OFF_HINT,
  RELOGIN_RECOVERY_HINT,
} from "./status-chips";

/**
 * 账号卡片状态 chip 的凭据相关文案（R6-05 + R6-02 + R9-07）。
 *
 * 走 `renderToStaticMarkup`（与 `account-card.test.ts` 一致，不引入 jsdom / testing-library）。
 * 钉住最容易回退的事：
 * 1. 失效提示不再指向早已不存在的「从本机导入」入口，恢复路径是 OAuth 重新扫码；
 * 2. 信封（加密）凭据账号不显示「需重新登录」；
 * 3. **配置未加载时**信封账号仍显示「凭据已加密」（R9-07：首屏不得误判成「按需解密」）；
 * 4. `credentialKind` 缺省（旧后端 / 旧快照）与 `plain` 账号的行为与改造前完全一致。
 */

const NEEDS_RELOGIN_LABEL = "需重新登录";
const LEGACY_HINT_KEYWORD = "从本机导入";

function account(overrides: Partial<AccountMeta> = {}): AccountMeta {
  return {
    id: "acc-1",
    uid: "u-1",
    email: "user@example.com",
    nickname: "测试账号",
    enterpriseName: null,
    expiresAt: null,
    refreshExpiresAt: null,
    refreshedAt: null,
    createdAt: null,
    needsRelogin: false,
    needsReloginReason: null,
    ...overrides,
  };
}

/** 一份「能按需解密」的凭据设置（只读开、未探测失败）。 */
function config(overrides: Partial<CredentialConfig> = {}): CredentialConfig {
  return {
    decryptReadOnly: true,
    decryptWrite: false,
    firstPromptShown: true,
    platformProbe: "unknown",
    platformProbeVersion: "",
    ...overrides,
  };
}

/** 渲染卡片头部的状态区（其余 chip 都不触发，只看凭据相关的那个）。 */
function render(
  accountMeta: AccountMeta,
  credentialConfig?: CredentialConfig | null,
  keepaliveConfig?: CheckinConfig,
): string {
  return renderToStaticMarkup(
    createElement(AccountStatusChips, {
      account: accountMeta,
      activeProductCount: 0,
      compact: false,
      credentialConfig,
      keepaliveConfig,
      now: Date.now(),
    }),
  );
}

it("经真实卡片状态组件显示 25 小时逾期，续期后自动清除", () => {
  const keepalive = {
    enabled: false,
    checkin_start: "",
    checkin_end: "",
    keepalive_days: 7,
    keepalive_max_idle_hours: 12,
    lazy_refresh_hours: 24,
  };
  const hour = 3_600_000;
  const overdue = account({ refreshedAt: Date.now() - 25 * hour });
  expect(render(overdue, null, keepalive)).toContain("已 25 小时未续期");
  expect(render({ ...overdue, refreshedAt: Date.now() - hour }, null, keepalive))
    .not.toContain("小时未续期");
  expect(render({ ...overdue, needsRelogin: true }, null, keepalive))
    .not.toContain("小时未续期");
});

describe("失效提示的恢复路径（R6-05）", () => {
  it("hint 不再提「从本机导入」，改为「删除该账号后重新 OAuth 扫码」", () => {
    const html = render(account({ needsRelogin: true, needsReloginReason: "缺少 refresh token" }));

    expect(html).toContain(NEEDS_RELOGIN_LABEL);
    expect(html).not.toContain(LEGACY_HINT_KEYWORD);
    expect(html).toContain("OAuth 扫码");
    expect(html).toContain(RELOGIN_RECOVERY_HINT);
  });

  it("Token 过期（未标 needsRelogin）用同一句恢复说明", () => {
    const html = render(account({ expiresAt: Date.now() - 60_000 }));

    expect(html).toContain("Token 已过期");
    expect(html).not.toContain(LEGACY_HINT_KEYWORD);
    expect(html).toContain(RELOGIN_RECOVERY_HINT);
  });
});

describe("信封凭据账号的 chip（R6-02 + R9-07）", () => {
  it("envelope + 配置未加载：仍渲染「凭据已加密」，不渲染「需重新登录」", () => {
    const html = render(
      account({
        credentialKind: "envelope",
        // 历史误标：R6-02 之前后端会给信封账号写 needsRelogin，前端不能再照着显示。
        needsRelogin: true,
        needsReloginReason: "缺少 refresh token，无法刷新，需重新登录",
      }),
      // R9-07：`null` / 缺省 = 配置还没读到，此时不得猜「按需解密」。
      null,
    );

    expect(html).toContain(ENCRYPTED_CREDENTIAL_LABEL);
    expect(html).toContain(ENCRYPTED_CREDENTIAL_HINT);
    expect(html).toContain("无法自动保活");
    expect(html).toContain("后台无法自动续期");
    expect(html).not.toContain(DECRYPTABLE_CREDENTIAL_LABEL);
    expect(html).not.toContain(NEEDS_RELOGIN_LABEL);
    expect(html).not.toContain(LEGACY_HINT_KEYWORD);
  });

  it("envelope 且 Token 过期 + 配置未加载：也只显示「凭据已加密」（形态说明优先于过期推断）", () => {
    const html = render(
      account({ credentialKind: "envelope", expiresAt: Date.now() - 60_000 }),
      null,
    );

    expect(html).toContain(ENCRYPTED_CREDENTIAL_LABEL);
    expect(html).not.toContain("Token 已过期");
  });

  it("envelope + 只读解密开 + 探测 unknown/ok：显示「按需解密」，并说明写操作要另开", () => {
    for (const probe of ["unknown", "ok"] as const) {
      const html = render(
        account({ credentialKind: "envelope", needsRelogin: true }),
        config({ platformProbe: probe }),
      );

      expect(html, `platformProbe=${probe}`).toContain(DECRYPTABLE_CREDENTIAL_LABEL);
      expect(html).toContain(DECRYPTABLE_CREDENTIAL_HINT);
      expect(html).toContain("无法自动保活");
      expect(html).not.toContain(ENCRYPTED_CREDENTIAL_LABEL);
      expect(html).not.toContain(NEEDS_RELOGIN_LABEL);
    }
  });

  it("envelope + 只读解密关：回到「凭据已加密」并指向设置页", () => {
    const html = render(
      account({ credentialKind: "envelope" }),
      config({ decryptReadOnly: false }),
    );

    expect(html).toContain(ENCRYPTED_CREDENTIAL_LABEL);
    expect(html).toContain(ENCRYPTED_CREDENTIAL_READ_OFF_HINT);
    expect(html).not.toContain(DECRYPTABLE_CREDENTIAL_LABEL);
  });

  it("envelope + 探测 failed：显示「凭据已加密」并说明本机解不了", () => {
    const html = render(
      account({ credentialKind: "envelope" }),
      config({ platformProbe: "failed" }),
    );

    expect(html).toContain(ENCRYPTED_CREDENTIAL_LABEL);
    expect(html).toContain(ENCRYPTED_CREDENTIAL_PROBE_FAILED_HINT);
    expect(html).toContain("无法自动保活");
    expect(html).not.toContain(DECRYPTABLE_CREDENTIAL_LABEL);
  });

  it("plain：行为与改造前一致（有标记时才出「需重新登录」），不因配置变成「按需解密」", () => {
    const flagged = render(
      account({ credentialKind: "plain", needsRelogin: true }),
      config({ platformProbe: "ok" }),
    );
    expect(flagged).toContain(NEEDS_RELOGIN_LABEL);
    expect(flagged).not.toContain(ENCRYPTED_CREDENTIAL_LABEL);
    expect(flagged).not.toContain(DECRYPTABLE_CREDENTIAL_LABEL);

    const healthy = render(account({ credentialKind: "plain" }), config());
    expect(healthy).not.toContain(NEEDS_RELOGIN_LABEL);
    expect(healthy).not.toContain(ENCRYPTED_CREDENTIAL_LABEL);
    expect(healthy).not.toContain(DECRYPTABLE_CREDENTIAL_LABEL);
  });

  it("credentialKind 缺失（旧后端 / 旧快照）：不报错、不空白，按原逻辑显示", () => {
    const flagged = render(account({ needsRelogin: true }), config({ platformProbe: "ok" }));
    expect(flagged).toContain(NEEDS_RELOGIN_LABEL);
    expect(flagged).not.toContain(ENCRYPTED_CREDENTIAL_LABEL);
    expect(flagged).not.toContain(DECRYPTABLE_CREDENTIAL_LABEL);
  });
});
