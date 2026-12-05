import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { creditBarTones } from "@/lib/credit-bar-palette";
import type { AccountMeta, CreditExpiry, CreditResource } from "@/lib/types";

import { AccountCreditSection, CreditResourceRow } from "./credit-section";

/**
 * 账号卡片「到期」文字与积分条同档（R10-06 / issue #50）。
 *
 * 走 `renderToStaticMarkup`（与 `status-chips.test.ts` 同款，不引入 jsdom）：
 * 这一层测的是**接线**——`CreditResourceRow` 是否真的把 `expiryTextClass` 用在那行到期
 * 文字上，而不是只测纯函数。PR #47 的教训正是「纯函数改好了，组件还挂在旧口径上」。
 *
 * 组件内部自己取 `Date.now()`，所以这里的 resource 以**真实当前时刻**为基准构造；
 * 被测的判定窗口是 24 小时，用例给出的偏移都离边界足够远（恰好 24h 那一档用纯函数
 * 用例钉住，见 `formatters.test.ts`）。
 */

const HOUR_MS = 60 * 60 * 1000;
const DAY_MS = 24 * HOUR_MS;
const TONES = creditBarTones("theme");

it("账号需重登时，卡片正文优先显示真实续期拒绝原因", () => {
  const account: AccountMeta = {
    id: "fixture-account",
    uid: null,
    email: null,
    nickname: null,
    enterpriseName: null,
    expiresAt: null,
    refreshExpiresAt: null,
    refreshedAt: null,
    createdAt: null,
    needsRelogin: true,
    needsReloginReason: "续期被拒（code=12153）：refresh token revoked",
  };
  const html = renderToStaticMarkup(createElement(AccountCreditSection, {
    account,
    compact: false,
    credit: { ok: false, error: "登录已失效，需要重新登录" },
    creditLoading: true,
    name: "测试账号",
  }));

  expect(html).toContain(`需重新登录：${account.needsReloginReason}`);
  expect(html).not.toContain("登录已失效，需要重新登录");
  expect(html).not.toContain("积分查询中");
});

function resource(expireAt: number | null, expiringSoon = false, expired = false): CreditResource {
  return {
    packageCode: "pkg",
    packageName: "积分包",
    total: 100,
    remaining: 40,
    used: 60,
    status: 0,
    startAt: Date.now() - 24 * HOUR_MS,
    expireAt,
    expired,
    expiringSoon,
  };
}

function render(res: CreditResource): string {
  return renderToStaticMarkup(createElement(CreditResourceRow, { resource: res, compact: false }));
}

/** 到期文字节点的类名（第二个 `tabular-nums` 节点：第一个是左侧「N 积分」徽标）。 */
function expiryTextClassIn(html: string): string {
  const match = /whitespace-nowrap tabular-nums ([a-z-]+)/.exec(html);
  if (!match) throw new Error(`没有渲染到期文字节点：${html}`);
  return match[1];
}

/** 条形节点的颜色类名。 */
function barToneIn(html: string): string {
  const match = /class="h-full rounded-full ([^"]+)"/.exec(html);
  if (!match) throw new Error(`没有渲染积分条节点：${html}`);
  return match[1];
}

/** 条色档位 → 文字档位（与 `expiryTextClass` 的映射一致，这是本卡要守住的契约）。 */
function textTierOfBarTone(tone: string): string {
  if (tone === TONES.expired) return "text-danger";
  if (tone === TONES.expiringSoon) return "text-warning";
  return "text-muted-foreground";
}

describe("账号卡片积分行：到期文字与条形同档（#50）", () => {
  const cases: ReadonlyArray<{ label: string; resource: CreditResource; expected: string }> = [
    { label: "24h 内到期 → 条红字也红", resource: resource(Date.now() + 2 * HOUR_MS), expected: "text-danger" },
    {
      label: "7 天内到期（后端 expiringSoon）→ 条橙字也橙",
      resource: resource(Date.now() + 3 * DAY_MS, true),
      expected: "text-warning",
    },
    {
      label: "30 天后到期 → 条正常色、字正常色",
      resource: resource(Date.now() + 30 * DAY_MS),
      expected: "text-muted-foreground",
    },
    { label: "长期包（expireAt = null）→ 条正常色、字正常色", resource: resource(null), expected: "text-muted-foreground" },
    {
      label: "已到期（expireAt 在过去）→ 条红字也红",
      resource: resource(Date.now() - HOUR_MS, false, true),
      expected: "text-danger",
    },
  ];

  it.each(cases)("$label", ({ resource: res, expected }) => {
    const html = render(res);
    const barTone = barToneIn(html);
    const textClass = expiryTextClassIn(html);
    expect(textClass).toBe(expected);
    // 接线级断言：渲染出来的文字档位必须与同一行的条形档位一致。
    expect(textClass).toBe(textTierOfBarTone(barTone));
  });

  it("占位行不渲染任何档位类（保持隐形，不出现「条红字红」的空行）", () => {
    const html = renderToStaticMarkup(
      createElement(CreditResourceRow, { compact: false, placeholderLabel: "暂无其他积分包" }),
    );
    expect(html).toContain("invisible");
    expect(html).not.toContain("text-danger");
    expect(html).not.toContain("text-warning");
  });
});

/**
 * 刷新中「保留旧数值、先回来的先替换」。
 *
 * 2026-12-03：十几个账号并发采集，慢的要几十秒。以前 `creditLoading` 优先，
 * 一刷新就把整块换成「积分查询中…」，先回来的账号也跟着被遮住，整页像卡死。
 * 现在只有**首次加载（无任何数据）**才出骨架，手里有旧值就继续显示，
 * 只在时间戳旁打一个转圈。这一组锁住这个分支，防止改回 `creditLoading` 优先。
 */
describe("AccountCreditSection：刷新中保留已显示的数字", () => {
  const NAME = "测试账号";
  // 只用到 `isEnterprise` 与 `id`；账号对象来自后端，字段极多且与本用例无关，
  // 这里按最小可渲染形状构造（`name` 是组件 prop，不在 `AccountMeta` 上）。
  const ACCOUNT = { id: "acc-1", isEnterprise: false } as AccountMeta;

  function credit(): CreditExpiry {
    return {
      ok: true,
      accountId: "acc-1",
      totalCapacity: 1000,
      totalRemaining: 640,
      resources: [resource(Date.now() + 7 * DAY_MS)],
    };
  }

  function render(props: {
    credit?: CreditExpiry;
    creditLoading?: boolean;
    creditUpdatedAt?: number;
  }): string {
    return renderToStaticMarkup(
      createElement(AccountCreditSection, {
        account: ACCOUNT,
        compact: false,
        name: NAME,
        ...props,
      }),
    );
  }

  it("刷新中但已有旧数据 → 数字继续显示，不出现骨架文案", () => {
    const html = render({ credit: credit(), creditLoading: true, creditUpdatedAt: Date.now() });
    expect(html).not.toContain("积分查询中");
    expect(html).toContain("640");
  });

  it("刷新中且有旧数据 → 时间戳旁出现刷新指示", () => {
    const html = render({ credit: credit(), creditLoading: true, creditUpdatedAt: Date.now() });
    expect(html).toContain('aria-label="正在刷新积分"');
  });

  it("不在刷新时不出现刷新指示", () => {
    const html = render({ credit: credit(), creditLoading: false, creditUpdatedAt: Date.now() });
    expect(html).not.toContain('aria-label="正在刷新积分"');
  });

  it("首次加载（完全没有数据）仍然显示骨架文案", () => {
    const html = render({ credit: undefined, creditLoading: true });
    expect(html).toContain("积分查询中");
  });

  it("既没数据也不在刷新 → 等待文案，不是骨架", () => {
    const html = render({ credit: undefined, creditLoading: false });
    expect(html).toContain("等待积分数据");
    expect(html).not.toContain("积分查询中");
  });
});
