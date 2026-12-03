import { beforeEach, describe, expect, it, vi } from "vitest";

import type { AccountMeta, Session, SwitchResult } from "@/lib/types";

import { notifySwitchResult } from "./result-notice";

/**
 * 「有会话同步没有完成」的**语气分级**（R13）。
 *
 * 判定不变：`needsRecovery` 仍为真就代表有没收敛的写入。变的只是等级——后端用
 * `recoveryKind` 告诉前端现场性质：
 *
 * - `blocking`：关系表/操作日志损坏，或恢复流程判定中间产物被改动/丢失，必须人工处理；
 * - `retryable`：只剩可重试的未完成写入（瞬时 IO、本轮刚产生的记录），下次同步自动重试。
 *
 * 缺字段（旧后端）必须**保守回退成 error**：不能把必须人工处理的现场降级成 info。
 * `retryableRecovery` 的旧口径（只有条数）与新 `recoveryKind` 归并成同一条 info，
 * 同一次操作不得弹两条。
 */
const toastMock = vi.hoisted(() => ({
  success: vi.fn(),
  warning: vi.fn(),
  error: vi.fn(),
  info: vi.fn(),
}));

vi.mock("sonner", () => ({ toast: toastMock }));

/** 提示逻辑只用到账号显示名，其余字段不参与断言。 */
const account = { id: "acc-target", uid: "uid-target", nickname: "目标账号" } as AccountMeta;

/** 同步分支的两个标题（与 `result-notice.ts` 保持一致）。 */
const INFO_TITLE = "有写入会在下次同步自动完成";
const ERROR_TITLE = "有会话同步没有完成";

/** `blocking` 文案必须与改动前逐字一致（只降语气，不改判定也不改措辞）。 */
const BLOCKING_DESCRIPTION =
  "已保留操作记录与备份，下次切换会先恢复；恢复完成前不会再改动目标账号的内容。";

/** 一次只勾选同步的切换：`sessionSync` 决定本文件断言的那一段提示。 */
function notifySessionSync(sessionSync: SwitchResult["sessionSync"]): void {
  notifySwitchResult({
    result: { ok: true, account: "acc-target", backup: null, sessionSync },
    account,
    sessions: [] as Session[],
    syncGroups: [],
    requestedCopy: false,
    requestedSync: true,
  });
}

describe("notifySwitchResult：未完成写入的语气分级", () => {
  beforeEach(() => {
    for (const fn of Object.values(toastMock)) fn.mockReset();
  });

  it("blocking 现场照旧出 error，文案与改动前逐字一致", () => {
    notifySessionSync({
      synced: [],
      skipped: [],
      errors: [],
      needsRecovery: true,
      recoveryKind: "blocking",
    });

    expect(toastMock.error).toHaveBeenCalledTimes(1);
    const [title, options] = toastMock.error.mock.calls[0] as [string, { description?: string }];
    expect(title).toBe(ERROR_TITLE);
    expect(options.description).toBe(BLOCKING_DESCRIPTION);
    expect(toastMock.info).not.toHaveBeenCalled();
  });

  it("retryable 现场改出 info，error 零调用", () => {
    notifySessionSync({
      synced: [],
      skipped: [],
      errors: [],
      needsRecovery: true,
      recoveryKind: "retryable",
      retryableRecovery: 1,
    });

    // 判定没变（needsRecovery 仍为真），只是不需要用户动手，不能报成 error。
    expect(toastMock.error).not.toHaveBeenCalled();
    expect(toastMock.info).toHaveBeenCalledTimes(1);
    const [title, options] = toastMock.info.mock.calls[0] as [string, { description?: string }];
    expect(title).toBe(INFO_TITLE);
    expect(options.description).toContain("下次同步会自动处理");
  });

  it("retryable 现场没有条数时也只用一句说明（措辞覆盖「一项」）", () => {
    // 本轮刚产生的未完成记录：恢复那一轮还没看到它，所以没有可重试条数。
    notifySessionSync({
      synced: [],
      skipped: [],
      errors: [],
      needsRecovery: true,
      recoveryKind: "retryable",
    });

    expect(toastMock.error).not.toHaveBeenCalled();
    expect(toastMock.info).toHaveBeenCalledTimes(1);
    const [, options] = toastMock.info.mock.calls[0] as [string, { description?: string }];
    expect(options.description).toBe("上次有一项写入还没完成，下次同步会自动重试");
  });

  it("缺少 recoveryKind（旧后端）时保守回退成 error", () => {
    notifySessionSync({ synced: [], skipped: [], errors: [], needsRecovery: true });

    // 旧后端没有细分字段：不能假定现场可自愈，必须维持红色提示。
    expect(toastMock.info).not.toHaveBeenCalled();
    expect(toastMock.error).toHaveBeenCalledTimes(1);
    const [title, options] = toastMock.error.mock.calls[0] as [string, { description?: string }];
    expect(title).toBe(ERROR_TITLE);
    expect(options.description).toBe(BLOCKING_DESCRIPTION);
  });

  it("retryable 与旧口径条数同时在场时只出一条 info", () => {
    notifySessionSync({
      synced: [],
      skipped: [],
      errors: [],
      needsRecovery: true,
      recoveryKind: "retryable",
      retryableRecovery: 3,
    });

    // 两个来源合并成一支：同一次操作不得弹两条 info。
    expect(toastMock.info).toHaveBeenCalledTimes(1);
    expect(toastMock.error).not.toHaveBeenCalled();
    const [, options] = toastMock.info.mock.calls[0] as [string, { description?: string }];
    expect(options.description).toContain("3 项");
  });
});
