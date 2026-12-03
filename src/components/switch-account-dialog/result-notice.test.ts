import { beforeEach, describe, expect, it, vi } from "vitest";

import { SESSION_USAGE_ATTRIBUTION } from "@/lib/session-usage-copy";
import type { AccountMeta, Session, SessionCopyReport, SwitchResult } from "@/lib/types";

import { notifySwitchResult } from "./result-notice";

const toastMock = vi.hoisted(() => ({
  success: vi.fn(),
  warning: vi.fn(),
  error: vi.fn(),
  info: vi.fn(),
}));

vi.mock("sonner", () => ({ toast: toastMock }));

/** 提示逻辑只用到账号显示名，其余字段不参与断言。 */
const account = { id: "acc-target", uid: "uid-target", nickname: "目标账号" } as AccountMeta;

/** 修复提示的标题（与 `result-notice.ts` 保持一致）。 */
const REPAIR_TITLE = "源会话有损坏记录，已安全处理";

/** 一个复制成功项的最小字段集合：提示只看 copied 的长度与 sourceRepaired。 */
function copiedItem(id: string, note?: string) {
  return {
    id,
    newId: `${id}-copy`,
    groupId: `group-${id}`,
    backup: null,
    cleanupState: "cleaned" as const,
    ...(note === undefined ? {} : { sourceRepaired: note }),
  };
}

/** 构造切换结果：只填本文件断言用到的字段。 */
function switchResult(copied: { id: string; sourceRepaired?: string }[]): SwitchResult {
  return {
    ok: true,
    account: "acc-target",
    backup: null,
    sessionCopy: {
      sourceUid: "uid-source",
      targetUid: "uid-target",
      copied: copied.map((item) => copiedItem(item.id, item.sourceRepaired)),
      alreadyLinked: [],
    },
  };
}

function notify(result: SwitchResult): void {
  notifySwitchResult({
    result,
    account,
    sessions: [] as Session[],
    syncGroups: [],
    requestedCopy: true,
    requestedSync: false,
  });
}

/** 只关心复制报告的用例：包一层切换结果，避免每处重复填其它字段。 */
function notifySessionCopy(sessionCopy: SessionCopyReport | undefined): void {
  notify({ ok: true, account: "acc-target", backup: null, sessionCopy });
}

/** 某个 warning 提示（按标题匹配）是否出现过。 */
function warningWith(title: string): { description?: string } | undefined {
  return toastMock.warning.mock.calls.find((call) => call[0] === title)?.[1] as
    | { description?: string }
    | undefined;
}

describe("notifySwitchResult：源会话容错修复提示", () => {
  beforeEach(() => {
    for (const fn of Object.values(toastMock)) fn.mockReset();
  });

  it("有损修复（末行截断）：说明里带「已跳过」，不额外断言丢内容话术", () => {
    const note = "源会话末尾有 1 条不完整记录（第 1000 行），已跳过";
    notify(switchResult([{ id: "sess-1", sourceRepaired: note }]));

    const warning = warningWith(REPAIR_TITLE);
    expect(warning).toBeDefined();
    // 只拼后端说明，不追加统一后缀（无损/有损的措辞由后端分别给出）。
    expect(warning?.description).toBe(note);
    expect(warning?.description).toContain("已跳过");
    expect(warning?.description).not.toContain("内容未丢失");
    // 成功摘要与其它分支不受影响。
    expect(toastMock.success).toHaveBeenCalledTimes(1);
    expect(toastMock.error).not.toHaveBeenCalled();
  });

  it("无损修复（记录粘连）：说明里带「内容未丢失」，不得出现丢内容或统一后缀话术", () => {
    const note = "源会话第 3 行有 2 条记录粘连，已拆分为独立记录（内容未丢失）";
    notify(switchResult([{ id: "sess-1", sourceRepaired: note }]));

    const warning = warningWith(REPAIR_TITLE);
    expect(warning?.description).toBe(note);
    expect(warning?.description).toContain("内容未丢失");
    expect(warning?.description).not.toContain("已跳过");
    // 无损拆分若被追加「少一次未完成的回复」这类后缀，就是在谎报丢内容。
    expect(warning?.description).not.toContain("少一次");
    expect(warning?.description).not.toContain("未完成的回复");
  });

  it("保留完整值 + 只丢残尾：说明同时讲清「丢了残尾」与「保住几条完整记录」", () => {
    const note =
      "源会话第 2 行末尾有 1 条不完整记录，已跳过（同行的 1 条完整记录已保留）";
    notify(switchResult([{ id: "sess-1", sourceRepaired: note }]));

    const description = warningWith(REPAIR_TITLE)?.description ?? "";
    expect(description).toBe(note);
    // 丢的是「末尾 1 条不完整记录」，保住的是「同行的 1 条完整记录」——两边都必须说清。
    expect(description).toContain("1 条不完整记录");
    expect(description).toContain("已跳过");
    expect(description).toContain("同行的 1 条完整记录已保留");
    expect(description).not.toContain("内容未丢失");
  });

  it("多个会话各自修复：合并成一条提示，说明用「；」拼接且逐条可见", () => {
    const first = "源会话末尾有 1 条不完整记录（第 3 行），已跳过";
    const second = "源会话第 1 行有 2 条记录粘连，已拆分为独立记录（内容未丢失）";
    notifySessionCopy({
      copied: [copiedItem("sess-1", first), copiedItem("sess-2", second), copiedItem("sess-3")],
      alreadyLinked: [],
    });

    const warning = warningWith(REPAIR_TITLE);
    expect(warning).toBeDefined();
    expect(warning?.description).toBe(`${first}；${second}`);
    // 每个会话都要能看到，不能只报第一条。
    expect(warning?.description).toContain("第 3 行");
    expect(warning?.description).toContain("第 1 行");
  });

  it("修复与失败并存：失败提示与修复提示都要出现，互不吞掉", () => {
    const note = "源会话末尾有 1 条不完整记录（第 2 行），已跳过";
    notifySessionCopy({
      copied: [copiedItem("sess-1", note)],
      alreadyLinked: [],
      errors: [{ id: "sess-2", error: "会话内容无法验证，未复制" }],
    });

    expect(toastMock.error).toHaveBeenCalledTimes(1);
    const errorToast = toastMock.error.mock.calls[0] as [string, { description?: string }];
    expect(errorToast[0]).toBe("部分会话未复制");
    expect(errorToast[1].description).toContain("会话内容无法验证，未复制");
    expect(warningWith(REPAIR_TITLE)?.description).toBe(note);
  });

  it("有成功复制但都没有修复说明时不出现该提示", () => {
    notify(switchResult([{ id: "sess-1" }]));

    expect(warningWith(REPAIR_TITLE)).toBeUndefined();
    expect(toastMock.success).toHaveBeenCalledTimes(1);
  });

  it("没有任何成功复制项时不出现修复提示（已关联复用不会做修复）", () => {
    notifySessionCopy({
      copied: [],
      alreadyLinked: [{ id: "sess-1", sessionId: "sess-1", groupId: "group-1" }],
    });

    expect(warningWith(REPAIR_TITLE)).toBeUndefined();
    expect(toastMock.success).toHaveBeenCalledTimes(1);
  });
});

describe("notifySwitchResult：项目归属与账本说明", () => {
  const SPACE_TITLE = "会话的项目分组需要留意";
  const AUX_TITLE = "副本不含会话用量记录";

  beforeEach(() => {
    for (const fn of Object.values(toastMock)) fn.mockReset();
  });

  /** 复制成功项 + 任意降级说明（缺字段表示没有该类说明）。 */
  function itemWithNotes(
    id: string,
    notes: { sourceRepaired?: string; spaceNote?: string; auxNote?: string },
  ) {
    return {
      id,
      newId: `${id}-copy`,
      groupId: `group-${id}`,
      backup: null,
      cleanupState: "cleaned" as const,
      ...notes,
    };
  }

  it("有 spaceNote 时给出 warning，文案原样展示", () => {
    const note = "目标账号里未能定位或新建项目分组，副本未归入任何项目";
    notifySessionCopy({
      copied: [itemWithNotes("sess-1", { spaceNote: note })],
      alreadyLinked: [],
    });

    const warning = warningWith(SPACE_TITLE);
    expect(warning?.description).toBe(note);
    // 复制本身是成功的：只能是 warning，不能升级成 error 或压掉成功摘要。
    expect(toastMock.error).not.toHaveBeenCalled();
    expect(toastMock.success).toHaveBeenCalledTimes(1);
  });

  it("没有说明时不出现这两条提示", () => {
    notifySessionCopy({ copied: [itemWithNotes("sess-1", {})], alreadyLinked: [] });

    expect(warningWith(SPACE_TITLE)).toBeUndefined();
    expect(warningWith(AUX_TITLE)).toBeUndefined();
  });

  it("同一条说明覆盖多个会话时只出现一次并标出数量", () => {
    const note = "目标账号有多个空间绑定该目录，已按目录新建分组";
    notifySessionCopy({
      copied: [itemWithNotes("sess-1", { spaceNote: note }), itemWithNotes("sess-2", { spaceNote: note })],
      alreadyLinked: [],
    });

    expect(warningWith(SPACE_TITLE)?.description).toBe(`${note}（2 个会话）`);
  });

  it("有 auxNote 时单独提示「副本不含用量记录」，并带上归属口径（R6-08）", () => {
    const note = "目标客户端不支持会话用量记录，副本不含账本";
    notifySessionCopy({
      copied: [itemWithNotes("sess-1", { auxNote: note })],
      alreadyLinked: [],
    });

    const description = warningWith(AUX_TITLE)?.description ?? "";
    // 后端说明原样保留，**并且**补上归属口径：否则用户会以为副本丢了数据。
    expect(description).toContain(note);
    expect(description).toContain(SESSION_USAGE_ATTRIBUTION);
  });

  it("修复、项目归属、账本三类说明并存时互不覆盖", () => {
    const repaired = "源会话末尾有 1 条不完整记录，已跳过";
    const space = "目标账号里未能定位或新建项目分组，副本未归入任何项目";
    const aux = "目标客户端不支持会话用量记录，副本不含账本";
    notifySessionCopy({
      copied: [itemWithNotes("sess-1", { sourceRepaired: repaired, spaceNote: space, auxNote: aux })],
      alreadyLinked: [],
    });

    expect(warningWith(REPAIR_TITLE)?.description).toBe(repaired);
    expect(warningWith(SPACE_TITLE)?.description).toBe(space);
    expect(warningWith(AUX_TITLE)?.description).toContain(aux);
    expect(toastMock.success).toHaveBeenCalledTimes(1);
  });
});

/**
 * 认领后补齐归档的回执（issue #61 方案 2）。
 *
 * 契约要求：已归档 / 待同步 / 跳过三类**分别计数**并给原因——只报总数会让用户以为
 * 「跳过的也归档了」，而归档状态用户在客户端里能直接看到。
 */
describe("notifySwitchResult：认领后补齐归档回执", () => {
  beforeEach(() => {
    for (const fn of Object.values(toastMock)) fn.mockReset();
  });

  /** 归档项的最小形状。 */
  function archiveItem(sourceSessionId: string, targetSessionId = `${sourceSessionId}-t`) {
    return { groupId: `group-${sourceSessionId}`, sourceSessionId, targetSessionId };
  }

  function notifyArchive(sessionArchive: SwitchResult["sessionArchive"]): void {
    notify({ ok: true, account: "acc-target", backup: null, sessionArchive });
  }

  const ERROR_TITLE = "部分会话没有补齐归档";
  const SKIPPED_TITLE = "有会话没有补齐归档（已跳过）";
  const PENDING_TITLE = "有会话等来源归档后再同步";

  it("分别计数：已归档 / 本来已归档 / 待同步 / 跳过", () => {
    notifyArchive({
      attempted: 2,
      archived: [
        { ...archiveItem("sess-1") },
        { ...archiveItem("sess-2"), noop: true, reason: "目标会话已归档，无需补齐" },
      ],
      pending: [{ ...archiveItem("sess-3"), reason: "来源会话状态为 completed，尚未归档" }],
      skipped: [
        { ...archiveItem("sess-4"), reason: "目标会话状态为 working，不在可归档的终态白名单内" },
      ],
      errors: [],
    });

    const summary = toastMock.success.mock.calls[0]?.[1]?.description as string;
    // noop 项不计入「已补齐归档」，否则会把没写入的算成写入。
    expect(summary).toContain("已补齐归档 1 个会话");
    expect(summary).toContain("1 个会话本来已归档");
    expect(summary).toContain("待同步 1 个会话");
    expect(summary).toContain("跳过 1 个会话（归档）");
    // 跳过与待同步各自给原因，不能只报数量。
    expect(warningWith(SKIPPED_TITLE)?.description).toContain("working");
    expect(warningWith(PENDING_TITLE)?.description).toContain("尚未归档");
    // 跳过不是失败：不能报成 error。
    expect(toastMock.error).not.toHaveBeenCalled();
  });

  it("链路级失败走 error 提示，并带上会话标识", () => {
    notifyArchive({
      attempted: 1,
      archived: [],
      pending: [],
      skipped: [],
      errors: [{ ...archiveItem("sess-9"), error: "无法独占会话操作" }],
    });

    expect(warningWith(ERROR_TITLE)).toBeUndefined();
    const failure = toastMock.error.mock.calls.find((call) => call[0] === ERROR_TITLE)?.[1] as
      | { description?: string }
      | undefined;
    expect(failure?.description).toContain("sess-9");
    expect(failure?.description).toContain("无法独占会话操作");
  });

  it("没有回执（未勾选）时整段提示不出现", () => {
    // 未勾选复制/同步：既不请求复制，也没有归档回执。
    notifySwitchResult({
      result: { ok: true, account: "acc-target", backup: null },
      account,
      sessions: [] as Session[],
      syncGroups: [],
      requestedCopy: false,
      requestedSync: false,
    });
    const titles = [
      ...toastMock.warning.mock.calls.map((call) => call[0]),
      ...toastMock.error.mock.calls.map((call) => call[0]),
    ];
    for (const title of [ERROR_TITLE, SKIPPED_TITLE, PENDING_TITLE]) {
      expect(titles).not.toContain(title);
    }
  });
});

/**
 * 未完成的同步写入：可重试（瞬时 IO）与必须人工处理必须分开说。
 *
 * 报告口径：`needsRecovery` 回答「有没有没收敛的写入」，
 * `retryableRecovery` 单独给出「下次同步会自动处理」的条数；后端再补
 * `recoveryKind`（`blocking` / `retryable`）告诉前端该用 error 还是 info。
 */
describe("notifySwitchResult：可重试的未完成写入", () => {
  const INFO_TITLE = "有写入会在下次同步自动完成";
  const ERROR_TITLE = "有会话同步没有完成";

  beforeEach(() => {
    for (const fn of Object.values(toastMock)) fn.mockReset();
  });

  /** 同步报告的 `synced`/`skipped`/`errors` 恒存在；本组只关心恢复口径字段。 */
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

  it("只有可重试项时给 info（不是 error），并报出条数", () => {
    notifySessionSync({ synced: [], skipped: [], errors: [], retryableRecovery: 2 });

    // 可重试项只是「下次同步会自动处理」，不能报成需要人工处理。
    expect(toastMock.error).not.toHaveBeenCalled();
    expect(toastMock.info).toHaveBeenCalledTimes(1);
    const [title, options] = toastMock.info.mock.calls[0] as [string, { description?: string }];
    expect(title).toBe(INFO_TITLE);
    expect(options.description).toContain("2 项");
    expect(options.description).toContain("下次同步会自动处理");
  });

  it("两者同时存在时 error 照旧，不被 info 吞掉", () => {
    notifySessionSync({
      synced: [],
      skipped: [],
      errors: [],
      needsRecovery: true,
      retryableRecovery: 2,
    });

    expect(toastMock.error).toHaveBeenCalledTimes(1);
    const [title] = toastMock.error.mock.calls[0] as [string];
    expect(title).toBe(ERROR_TITLE);
    expect(toastMock.info).not.toHaveBeenCalled();
  });

  it("没有可重试项时不出现 info", () => {
    notifySessionSync({ synced: [], skipped: [], errors: [] });

    expect(toastMock.info).not.toHaveBeenCalled();
    expect(toastMock.error).not.toHaveBeenCalled();
  });
});

/**
 * 会话同步的「差额」解释（issue #62）。
 *
 * 一次切号同步后，用户看到的是「成功 N + 失败 M」。批次级问题会让中间的副本既不成功也
 * 不失败（core 记进 `notAttempted`，因为那些副本一个字节都没被写）。旧的 `sessionSync`
 * 分支只消费 `errors` / `skipped`，这道差额完全没有解释——本组用例把它钉住：
 * 有问题出 error、只有「未执行」出 info（绝不出 error）、两者都无则整段不出现。
 */
describe("notifySwitchResult：会话同步的「未执行」差额", () => {
  const FAILURE_TITLE = "部分会话没有同步（失败或已跳过）";

  beforeEach(() => {
    for (const fn of Object.values(toastMock)) fn.mockReset();
  });

  /** 同步报告的最小形状：`synced` / `skipped` / `errors` 都是必填数组。 */
  function syncResult(overrides: Partial<NonNullable<SwitchResult["sessionSync"]>> = {}) {
    return {
      ok: true,
      account: "acc-target",
      backup: null,
      sessionSync: { synced: [], skipped: [], errors: [], ...overrides },
    } as SwitchResult;
  }

  it("有同步失败时出 error，带上组标题与原始原因", () => {
    notifySwitchResult({
      result: syncResult({ errors: [{ groupId: "g-1", error: "目标账号会话写入失败" }] }),
      account,
      sessions: [] as Session[],
      syncGroups: [],
      requestedCopy: false,
      requestedSync: true,
    });

    const failure = toastMock.error.mock.calls.find((call) => call[0] === FAILURE_TITLE)?.[1] as
      | { description?: string }
      | undefined;
    expect(failure?.description).toContain("目标账号会话写入失败");
    // 失败必须显式提示，不能被「成功摘要」吞掉。
    expect(toastMock.error).toHaveBeenCalledTimes(1);
  });

  it("只有未执行的副本时只出 info，不出 error（没跑不是失败）", () => {
    notifySwitchResult({
      result: syncResult({
        notAttempted: [
          {
            groupId: "g-1",
            targetMemberId: "m-2",
            reasonCode: "batchAborted",
            message: "同批次的前序目标遇到批次级问题（会话数据无法打开），该目标本次未执行",
          },
        ],
      }),
      account,
      sessions: [] as Session[],
      syncGroups: [],
      requestedCopy: false,
      requestedSync: true,
    });

    expect(toastMock.error).not.toHaveBeenCalled();
    const info = toastMock.info.mock.calls[0] as [string, { description?: string }] | undefined;
    expect(info?.[0]).toBe("1 个副本未执行（不是失败）");
    expect(info?.[1].description).toContain("该目标本次未执行");
  });

  it("既没有同步问题也没有未执行时，这一段提示整段不出现", () => {
    notifySwitchResult({
      result: syncResult({ synced: [] }),
      account,
      sessions: [] as Session[],
      syncGroups: [],
      requestedCopy: false,
      requestedSync: true,
    });

    const titles = [
      ...toastMock.error.mock.calls.map((call) => call[0]),
      ...toastMock.warning.mock.calls.map((call) => call[0]),
      ...toastMock.info.mock.calls.map((call) => call[0]),
    ];
    expect(titles).not.toContain(FAILURE_TITLE);
    expect(titles).not.toContain("有会话没有同步（已跳过）");
    // 「没有收到同步结果」只在缺整份报告时出现——这里报告在，是空的。
    expect(titles).not.toContain("会话同步未执行");
    expect(toastMock.error).not.toHaveBeenCalled();
    expect(toastMock.info).not.toHaveBeenCalled();
  });
});
