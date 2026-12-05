import { describe, expect, it } from "vitest";

/**
 * 账号页「刷新全部账号积分」的**源码级回归锁**。
 *
 * 为什么不是行为测试：本仓 vitest 是 `environment: "node"`、`include: ["src/**\/*.test.ts"]`，
 * 没有 jsdom / @testing-library，`useAccountsPage`（含 store、多个信号 hooks、toast）
 * 挂不起来。真正能断言的只有「纯逻辑」与「源码形状」，这里锁的是后者。
 *
 * 锁的回归（2026-12-05 实证）：`onRefreshCredits` 曾经是**严格串行**的——
 * 先 `await api.checkinAll()` 跑完整轮签到（逐账号打接口 + 401 重试，实测几十秒），
 * 再 `await fetchTodayCheckinMap()`，最后才 `await refreshCredits(ids)`。
 * 而 `credit-section.tsx` 的「每个账号响应回来就自己替换、互不等待」（#68）只在
 * `refreshCredits` **开始之后**才生效，于是签到阶段整页无反应、签到跑完才一起变，
 * 看起来像卡死。
 */
const SOURCE = (
  import.meta.glob("./hooks/use-accounts-page.ts", {
    query: "?raw",
    import: "default",
    eager: true,
  }) as Record<string, string>
)["./hooks/use-accounts-page.ts"];

/** 取 `onRefreshCredits` 函数体（到下一个顶层函数声明为止）。 */
function refreshCreditsBody(): string {
  const start = SOURCE.indexOf("async function onRefreshCredits()");
  expect(start).toBeGreaterThan(-1);
  const end = SOURCE.indexOf("\n  function onSwitchCodebuddyCli", start);
  expect(end).toBeGreaterThan(start);
  return SOURCE.slice(start, end);
}

describe("账号页刷新：积分与签到并行（防退回串行）", () => {
  it("积分刷新在签到之前就已发起，不等 checkinAll 返回", () => {
    const body = refreshCreditsBody();
    const creditsAt = body.indexOf("const creditsRun = refreshCredits(ids);");
    const checkinAt = body.indexOf("await api.checkinAll(");
    expect(creditsAt).toBeGreaterThan(-1);
    expect(checkinAt).toBeGreaterThan(-1);
    // 发起位置必须**早于**签到调用：这就是「卡片先回来的先换」的全部前提。
    expect(creditsAt).toBeLessThan(checkinAt);
  });

  it("结尾等的是已发起的那轮，不再重新发起一次全量刷新", () => {
    const body = refreshCreditsBody();
    expect(body).toContain("await creditsRun;");
    // 串行版本在这里是 `await refreshCredits(ids);`——全量重发一次，既多打一轮接口
    // 又会让 `claimCreditRequest` 把先前那轮的响应全判成过期。
    expect(body).not.toContain("await refreshCredits(ids);");
  });

  it("签到成功的账号要补刷一次（签到会改积分）", () => {
    const body = refreshCreditsBody();
    expect(body).toContain('.filter((e) => e.result === "success")');
    expect(body).toContain("if (checkedIn.length > 0) await refreshCredits(checkedIn);");
  });

  it("提前挂空 catch，避免签到分支抛错时变成 unhandled rejection", () => {
    const body = refreshCreditsBody();
    expect(body).toContain("creditsRun.catch(() => {});");
  });
});
