import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { KeepaliveNotices } from "@/components/keepalive-notices";
import { useKeepaliveStatus } from "@/hooks/use-keepalive-status";
import { useVisibleInterval } from "@/hooks/use-visible-interval";
import { useAccountsStore } from "@/stores/accounts";

import { AccountsHeader } from "./components/accounts-header";
import { AccountDialogs } from "./components/account-dialogs";
import { AccountsGrid } from "./components/accounts-grid";
import { AccountListToolbar } from "./components/account-list-toolbar";
import { CliSetupAlert } from "./components/cli-setup-alert";
import { DailyActivityPanel } from "./components/daily-activity-panel";
import { NoWorkbuddyVariant } from "./components/no-workbuddy-variant";
import { dailyActivityVisible } from "./daily-activity";
import { useAccountsPage } from "./hooks/use-accounts-page";
import { useKeepaliveNow } from "./hooks/use-keepalive-now";
import { useDailyActivity } from "./signals/use-daily-activity";

export default function AccountsPage() {
  const page = useAccountsPage();
  const keepalive = useKeepaliveStatus();
  const keepaliveNow = useKeepaliveNow(page.accounts, page.refreshingCredits || page.checkinAllRunning);
  const reconcileAccounts = useAccountsStore((state) => state.reconcileAccounts);
  // 桌面与 WebUI 都重读账号元数据，使已打开的页面跟进后台续期结果。
  useVisibleInterval(() => void reconcileAccounts().catch(() => {}), 60_000, true, {
    onShow: () => {},
  });
  // 每日活跃的状态独立于账号页控制器：它只服务工具栏入口与下方的结果面板，
  // 且只由用户点按钮（+ 确认框）触发，不与签到/刷新共享任何状态。
  const dailyActivity = useDailyActivity();
  /**
   * 有没有「真的能跑」的国际版账号：决定每日活跃的按钮 / 确认框 / 结果面板是否出现。
   *
   * 判据见 `dailyActivityVisible`：国际版档位启用 **且** 库里有凭据可用的国际版账号。
   * 只看 `page.accounts` 不够——账号库是全量的，关掉国际版开关后账号仍在库里。
   */
  const dailyActivityAvailable = dailyActivityVisible(page.accounts, page.availableVariants);

  return (
    <div className="mx-auto w-full max-w-[1180px] px-6 py-8 sm:px-8 sm:py-9">
      <AccountsHeader
        variant={page.effectiveVariant ?? "cn"}
        availableVariants={page.availableVariants}
        onVariantChange={page.setVariant}
        status={page.status}
        clientStatus={page.clientStatus}
        enabledTools={page.enabledTools}
        onOpenClient={page.onOpenClient}
        openingKinds={page.openingKinds}
        onRefreshClient={page.onRefreshClient}
        accountCount={page.visibleAccounts.length}
        onAdd={() => page.setOauthOpen(true)}
        onImport={() => page.setImportOpen(true)}
        onExport={() => page.setExportOpen(true)}
        onEncryptedImported={() => void page.fetchAll()}
      />

      {/*
        两个 WorkBuddy 档位都没在设置里启用时，页面没有可展示的账号维度：
        给空态 + 设置入口，而不是留下一个永远为空的列表。
      */}
      {page.availableVariants.length === 0 ? (
        <NoWorkbuddyVariant />
      ) : (
        <>
          {page.error && (
            <Alert variant="destructive" className="mb-4">
              <AlertTitle>加载失败</AlertTitle>
              <AlertDescription>{page.error}</AlertDescription>
            </Alert>
          )}

          <CliSetupAlert
            status={page.codebuddyCli}
            installing={page.installingCodebuddyCli}
            onInstall={() => void page.onInstallCodebuddyCli()}
          />

          <KeepaliveNotices
            config={keepalive.config}
            startupEnabled={keepalive.startupEnabled}
            className="mt-4 rounded-lg border border-warning/40 px-4 py-3"
          />

          {/*
            `mt-7` → `mt-10`：说明文字与「账号」小标题之间原本只有 28px，视觉上跟同一段
            内容挨在一起，看不出「这里是列表的开始」。加大到 40px 后，页头（标题+说明）
            与账号列表成为两段，扫读时先看到"这是哪个页面"、再看到"这里是账号列表"。
          */}
          <section className="mt-10 min-w-0" aria-labelledby="accounts-list-title">
            <AccountListToolbar
              accountCount={page.visibleAccounts.length}
              accountTypeLabel={page.accountTypeLabel}
              compact={page.compact}
              onToggleCompact={page.toggleCompact}
              busy={page.refreshingCredits || page.checkinAllRunning}
              refreshDisabled={page.visibleAccounts.length === 0}
              refreshLabel={page.refreshCreditsLabel}
              keepaliveBusy={keepaliveNow.running}
              keepaliveDisabled={page.accounts.length === 0}
              onKeepaliveNow={() => void keepaliveNow.run()}
              demoMode={page.demoMode}
              onRefresh={() => void page.onRefreshCredits()}
              sort={page.sort}
              onSortChange={page.onSortChange}
              rateLimitEnabled={page.rateLimitEnabled}
              dailyActivityBusy={dailyActivity.state.running}
              dailyActivityAvailable={dailyActivityAvailable}
              dailyActivityDisabled={page.accounts.length === 0}
              onRunDailyActivity={dailyActivity.request}
            />
            {/* 没有可跑账号时按钮已不渲染：确认框与结果面板一并收掉，避免残留空面板。 */}
            {dailyActivityAvailable && (
              <DailyActivityPanel accounts={page.accounts} controller={dailyActivity} />
            )}
            <AccountsGrid page={page} keepaliveConfig={keepalive.config} />
          </section>
        </>
      )}

      <AccountDialogs page={page} />
    </div>
  );
}
