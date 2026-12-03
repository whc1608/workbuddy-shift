import { create } from "zustand";
import * as api from "@/lib/api";
import { invalidateCreditStatisticsCache } from "@/lib/stats-cache";
import { DEFAULT_VARIANT, normalizeVariant } from "@/lib/variant";
import type {
  AccountMeta,
  AppStatus,
  CodeBuddyCliStatus,
  CodeBuddyCnIdeStatus,
  CreditExpiry,
  JetbrainsStatus,
  VscodeExtStatus,
  WbVariant,
} from "@/lib/types";

/** In-flight credit fetches, shared so a remount does not start a second round. */
const creditInflight = new Set<string>();
/**
 * 每个账号「最近一次发起」的积分取数序号。
 *
 * 手动刷新与静默轮询会重叠：两次 `force` 刷新可能**先发后回**，旧响应落地就会把
 * 后发先回的新余额/新时间戳盖掉（页面上表现为「刚刷出来的数字又跳回旧的」）。
 * 每次发起取数时把序号 +1，响应回来时只有序号仍等于最新值的才允许写 store。
 *
 * 模块级普通 Map：不持久化、不进 store，页面卸载与重挂载之间仍然连续。
 */
const creditRequestSeq = new Map<string, number>();
/** 状态查询按档位各留一个在途请求，避免切档位时复用另一档位的结果。 */
let statusInflight: { variant: WbVariant; promise: Promise<AppStatus> } | undefined;

/** 认领一次取数，返回本次请求的序号（同账号单调递增）。 */
function claimCreditRequest(id: string): number {
  const seq = (creditRequestSeq.get(id) ?? 0) + 1;
  creditRequestSeq.set(id, seq);
  return seq;
}

/** 本次响应是否仍属「最新一次发起」——乱序返回的旧请求不得写 store。 */
function isLatestCreditRequest(id: string, seq: number): boolean {
  return creditRequestSeq.get(id) === seq;
}

function fetchStatus(variant: WbVariant): Promise<AppStatus> {
  if (!statusInflight || statusInflight.variant !== variant) {
    const promise = api.getStatus(variant).finally(() => {
      if (statusInflight?.promise === promise) statusInflight = undefined;
    });
    statusInflight = { variant, promise };
  }
  return statusInflight.promise;
}

async function fetchCreditExpiry(id: string): Promise<CreditExpiry> {
  try {
    return await api.getCreditExpiry(id);
  } catch (e) {
    return { ok: false, error: api.asError(e) };
  }
}

/** 各客户端最近一次读到的状态（账号页顶栏徽标与卡片入口共用）。 */
export interface ClientStatusSnapshot {
  codebuddyCli: CodeBuddyCliStatus | null;
  codebuddyCnIde: CodeBuddyCnIdeStatus | null;
  vscodeExt: VscodeExtStatus | null;
  jetbrains: JetbrainsStatus | null;
}

const EMPTY_CLIENT_STATUS: ClientStatusSnapshot = {
  codebuddyCli: null,
  codebuddyCnIde: null,
  vscodeExt: null,
  jetbrains: null,
};

interface AccountsState {
  accounts: AccountMeta[];
  /**
   * 全局当前档位：状态、本机导入、轮询都以它为准。
   * 缺省国内版，因此在未引入档位切换时行为与改造前一致。
   */
  variant: WbVariant;
  status: AppStatus | null;
  /**
   * 各客户端状态留在 store 而不是页面局部 state：账号页每次进入都会重挂载，
   * 局部 state 会被重置为 `null`，界面先按「未接入」渲染、等状态探测回来才改口
   * （issue #84 的「回切账号管理页状态显示延迟」）。放这里则先按上次结果渲染，
   * 后台刷新回来后自然覆盖。
   */
  clientStatus: ClientStatusSnapshot;
  loading: boolean;
  error: string | null;
  creditMap: Record<string, CreditExpiry>;
  creditLoadingMap: Record<string, boolean>;
  /** 账号 id -> 最近一次积分查询完成时间（成功/失败都记录） */
  creditUpdatedAtMap: Record<string, number>;
  refreshingCredits: boolean;
  lastCreditRefreshAt: number;
  setVariant: (variant: WbVariant) => void;
  /** 合并式更新各客户端状态：只覆盖传入的键，并发刷新不会互相清空。 */
  setClientStatus: (patch: Partial<ClientStatusSnapshot>) => void;
  fetchAll: () => Promise<void>;
  refreshStatus: (signal?: AbortSignal) => Promise<void>;
  deleteAccount: (id: string) => Promise<void>;
  /** Fetch credits only for ids not already cached. */
  ensureCredits: (accountIds: string[]) => Promise<void>;
  /** Force-refresh credits. `silent` skips toolbar/card loading flicker (timer). */
  refreshCredits: (accountIds: string[], opts?: { silent?: boolean }) => Promise<void>;
  importLocal: () => Promise<AccountMeta>;
  reconcileAccounts: () => Promise<void>;
}

export const useAccountsStore = create<AccountsState>((set, get) => ({
  accounts: [],
  variant: DEFAULT_VARIANT,
  status: null,
  clientStatus: EMPTY_CLIENT_STATUS,
  loading: false,
  error: null,
  creditMap: {},
  creditLoadingMap: {},
  creditUpdatedAtMap: {},
  refreshingCredits: false,
  lastCreditRefreshAt: 0,

  setVariant(variant) {
    const next = normalizeVariant(variant);
    if (get().variant === next) return;
    set({ variant: next });
    // 状态卡（运行中 / 当前账号 / 应用路径）随档位整体换一份。
    void get().fetchAll();
  },

  setClientStatus(patch) {
    set((state) => ({ clientStatus: { ...state.clientStatus, ...patch } }));
  },

  async fetchAll() {
    const variant = get().variant;
    set({ loading: true, error: null });
    try {
      const [status, { accounts }] = await Promise.all([fetchStatus(variant), api.getAccounts()]);
      // 迟到结果不得覆盖已切换档位的状态。
      if (get().variant !== variant) return;
      set({ status, accounts, loading: false });
    } catch (e) {
      if (get().variant !== variant) return;
      set({ error: api.asError(e), loading: false });
    }
  },

  async refreshStatus(signal) {
    const variant = get().variant;
    try {
      const status = await fetchStatus(variant);
      if (!signal?.aborted && get().variant === variant) set({ status });
    } catch {
      // 后台探测失败时保留最后一次成功状态，下一轮轮询继续尝试。
    }
  },

  async deleteAccount(id: string) {
    await api.deleteAccount(id);
    creditInflight.delete(id);
    // 让该账号的在途响应失效：账号都删了，迟到的响应不该再往 store 里写余额/时间戳。
    creditRequestSeq.delete(id);
    const { creditMap, creditLoadingMap, creditUpdatedAtMap } = get();
    const nextCredits = { ...creditMap };
    const nextLoading = { ...creditLoadingMap };
    const nextUpdatedAt = { ...creditUpdatedAtMap };
    delete nextCredits[id];
    delete nextLoading[id];
    delete nextUpdatedAt[id];
    set({
      accounts: get().accounts.filter((a) => a.id !== id),
      creditMap: nextCredits,
      creditLoadingMap: nextLoading,
      creditUpdatedAtMap: nextUpdatedAt,
    });
  },

  async ensureCredits(accountIds) {
    await loadCredits(accountIds, false, false);
  },

  async refreshCredits(accountIds, opts) {
    await loadCredits(accountIds, true, opts?.silent === true);
  },

  async importLocal() {
    // 本机导入按当前档位读取对应登录态文件。
    const res = await api.importLocal(get().variant);
    await get().reconcileAccounts();
    return res.account;
  },

  async reconcileAccounts() {
    const { accounts } = await api.getAccounts();
    set({ accounts });
  },
}));

async function loadCredits(accountIds: string[], force: boolean, silent: boolean) {
  const ids = [...new Set(accountIds.filter(Boolean))];
  if (ids.length === 0) return;

  const state = useAccountsStore.getState();
  const toFetch = force
    ? ids
    : ids.filter((id) => state.creditMap[id] === undefined && !creditInflight.has(id));
  if (toFetch.length === 0) return;

  for (const id of toFetch) creditInflight.add(id);
  if (!silent) {
    useAccountsStore.setState((s) => {
      const creditLoadingMap = { ...s.creditLoadingMap };
      for (const id of toFetch) creditLoadingMap[id] = true;
      return {
        creditLoadingMap,
        refreshingCredits: force ? true : s.refreshingCredits,
      };
    });
  }

  await Promise.all(
    toFetch.map(async (id) => {
      const seq = claimCreditRequest(id);
      const result = await fetchCreditExpiry(id);
      creditInflight.delete(id);
      // 乱序保护：更晚发起的那次刷新已经认领了序号，本次响应已过期——连 `creditMap`
      // 都不能覆盖（数据整体换了一份），直接丢弃。
      if (!isLatestCreditRequest(id, seq)) return;
      const finishedAt = Date.now();
      useAccountsStore.setState((s) => ({
        creditMap: { ...s.creditMap, [id]: result },
        // 只有**成功**才推进「最近一次采集时间」：`creditUpdatedAtMap` 是积分页头部
        // 「当前数据更新于」的候选来源，失败也写会把「上次失败尝试的时刻」冒充成数据
        // 更新时间，而且一次失败会覆盖掉前一次成功的时间。
        // 失败时**保留**上一次成功时间（不清空）：历史成功时间仍然可读。
        creditUpdatedAtMap: result.ok
          ? { ...s.creditUpdatedAtMap, [id]: finishedAt }
          : s.creditUpdatedAtMap,
        creditLoadingMap: silent ? s.creditLoadingMap : { ...s.creditLoadingMap, [id]: false },
      }));
    }),
  );

  useAccountsStore.setState((s) => ({
    lastCreditRefreshAt: Date.now(),
    refreshingCredits: silent ? s.refreshingCredits : force ? false : s.refreshingCredits,
  }));
  // 账号页刷新过的积分必须让积分统计页认账（`force` 即用户主动刷新，静默轮询不算
  // ——静默轮询也清缓存的话，积分页每次轮询后都要做一次没必要的全量重算）：
  // 统计接口会把账号积分折算进本地快照与「账号」维度，缓存不清的话，切到积分页仍读到
  // 刷新前的旧数字——这正是「两边刷新不能互认」的直接来源。只清缓存值、不触发请求：
  // 积分页下次挂载 / 轮询自然会真正回读后端，不在账号页后台偷偷拉统计。
  if (force && !silent) invalidateCreditStatisticsCache();
}
