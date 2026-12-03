import { useCallback, useEffect, useState } from "react";
import { CheckCircle2, History, Loader2, TriangleAlert } from "lucide-react";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { CardContent } from "@/components/ui/card";
import { Switch } from "@/components/ui/switch";
import * as api from "@/lib/api";
import type {
  LegacyGroupClass,
  LegacyLinkImportPreview,
  LegacyLinkImportReport,
  LegacyLinkImportStatus,
} from "@/lib/types";

import {
  LEGACY_CLASS_LABEL,
  LEGACY_CLASS_TONE,
  canApply,
  classCount,
  groupsToImport,
  nonEmptyClasses,
  reportSummaryLine,
} from "./legacy-import-state";
import { SettingsGroup } from "./rows";

/**
 * 「从旧版导入关联」（issue #58）。
 *
 * 一次性入口，**不会**在启动时自动写入：
 * 1. 先看检测结果（有没有旧数据、多少组多少成员）；
 * 2. 点「预览分类」拿到四类分组与计数；
 * 3. 用户确认后才执行，执行完展示回执（导入组数 / 成员数 / 跳过数 / 不可恢复数）。
 *
 * 为什么把分类摊开给用户看，而不是只给一个「一键导入」：
 * 旧版与新版的正文归一化规则不同，同步进度能不能恢复取决于**成员正文能否证明**旧基线；
 * 「历史进度不可恢复」是有损的那一类，必须让用户在动手前知道，而不是事后从
 * 「怎么不同步了」里发现。
 */
export function LegacyImportContent() {
  const [status, setStatus] = useState<LegacyLinkImportStatus | null>(null);
  const [preview, setPreview] = useState<LegacyLinkImportPreview | null>(null);
  const [report, setReport] = useState<LegacyLinkImportReport | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [applying, setApplying] = useState(false);
  const [importUnrecoverable, setImportUnrecoverable] = useState(true);

  const loadPreview = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const next = await api.legacyLinkImportPreview();
      setPreview(next);
    } catch (e) {
      setError(api.asError(e));
    } finally {
      setLoading(false);
    }
  }, []);

  const loadStatus = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const next = await api.legacyLinkImportStatus();
      setStatus(next);
      if (next.found) {
        // 检测到就顺手算好分类：这一步是只读的，不需要额外确认。
        const classification = await api.legacyLinkImportPreview();
        setPreview(classification);
      }
    } catch (e) {
      setError(api.asError(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  async function apply() {
    setApplying(true);
    setError("");
    try {
      const result = await api.legacyLinkImportApply({ importUnrecoverable });
      setReport(result);
      toast.success("已从旧版导入关联", { description: reportSummaryLine(result) });
      // 导入后重新预览一次：已导入的组应当变成「已存在」。
      await loadPreview();
    } catch (e) {
      const message = api.asError(e);
      setError(message);
      toast.error("导入没有完成", { description: message });
    } finally {
      setApplying(false);
    }
  }

  const summary = preview?.summary;
  const canRun = summary ? canApply(summary, importUnrecoverable) : false;

  return (
    <SettingsGroup id="settings-legacy-import" title="从旧版导入关联">
      <CardContent className="space-y-0 p-0">
        <div className="border-b border-border/50 px-4 py-3 text-xs leading-5 text-muted-foreground sm:px-5">
          把旧版里记录的会话关联关系（哪些账号上的哪个会话属于同一组）搬过来。
          只导入关联与可验证的同步进度，不导入旧版账号凭据、操作日志或历史任务。
        </div>

        {loading && status === null ? (
          <div className="flex items-center gap-2 px-4 py-4 text-xs text-muted-foreground sm:px-5">
            <Loader2 className="size-3.5 animate-spin" aria-hidden />
            正在检测旧版数据…
          </div>
        ) : error ? (
          <div className="px-4 py-4 text-xs leading-5 text-amber-600 sm:px-5">
            检测旧版数据失败：{error}
          </div>
        ) : status === null || !status.found ? (
          <div className="flex items-center gap-2 px-4 py-4 text-xs text-muted-foreground sm:px-5">
            <CheckCircle2 className="size-3.5" aria-hidden />
            没有发现旧版关联记录，无需导入。
          </div>
        ) : (
          <>
            <div className="space-y-1 border-b border-border/50 px-4 py-3 sm:px-5">
              <div className="text-[13px] font-medium">
                发现旧版关联记录：{status.groups} 组 / {status.members} 个成员
              </div>
              <div className="text-[11px] leading-5 text-muted-foreground">
                {status.baselineFiles} 份配对同步进度
                {status.storeVersion === null ? "" : ` · 旧版格式版本 ${status.storeVersion}`}
              </div>
              {status.pendingImport ? (
                <div className="flex items-start gap-2 text-[11px] leading-5 text-amber-600">
                  <TriangleAlert className="mt-0.5 size-3.5 shrink-0" aria-hidden />
                  上次导入没有走完（基线已落盘、主表未提交）。可以再点一次「确认导入」补齐，
                  重复的组不会写两遍。
                </div>
              ) : null}
              {status.otherNamespaces.length > 0 ? (
                <div className="text-[11px] leading-5 text-muted-foreground">
                  {status.otherNamespaces
                    .map(
                      (namespace) =>
                        `${namespace.label} 里还有 ${namespace.readable ? `${namespace.groups} 组` : "一份读不通的旧记录"}`,
                    )
                    .join("；")}
                  。这些属于其它宿主，本轮不导入。
                </div>
              ) : null}
            </div>

            {summary ? (
              <>
                <ul className="divide-y divide-border/50">
                  {nonEmptyClasses(summary).map((groupClass) => (
                    <li
                      key={groupClass}
                      className="flex items-center justify-between gap-3 px-4 py-2.5 sm:px-5"
                    >
                      <span className={`text-[13px] ${LEGACY_CLASS_TONE[groupClass]}`}>
                        {LEGACY_CLASS_LABEL[groupClass]}
                      </span>
                      <span className="shrink-0 text-[13px] tabular-nums text-muted-foreground">
                        {classCount(summary, groupClass)} 组
                      </span>
                    </li>
                  ))}
                </ul>

                <div className="space-y-2 border-t border-border/50 px-4 py-3 sm:px-5">
                  <div className="text-[11px] leading-5 text-muted-foreground">
                    本次会写入 {groupsToImport(summary, importUnrecoverable)} 组
                    {summary.recoverableBaselines > 0
                      ? ` · 恢复 ${summary.recoverableBaselines} 处同步进度`
                      : ""}
                    {summary.unrecoverableBaselines > 0
                      ? ` · ${summary.unrecoverableBaselines} 处进度无法恢复`
                      : ""}
                  </div>
                  {summary.baselineUnrecoverable > 0 ? (
                    <label className="flex items-start gap-2 text-[11px] leading-5 text-muted-foreground">
                      <Switch
                        checked={importUnrecoverable}
                        onCheckedChange={setImportUnrecoverable}
                        aria-label="导入历史进度不可恢复的组"
                      />
                      <span>
                        连「历史进度不可恢复」的组一起导入：成员关系会保留，但这些组需要重新
                        同步一次才能继续接力。
                      </span>
                    </label>
                  ) : null}
                  <div className="flex flex-wrap items-center gap-2">
                    <Button size="sm" disabled={!canRun || applying} onClick={() => void apply()}>
                      {applying ? <Loader2 className="mr-1.5 size-3.5 animate-spin" /> : null}
                      确认导入
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={loading || applying}
                      onClick={() => void loadPreview()}
                    >
                      重新预览
                    </Button>
                  </div>
                </div>

                {preview && preview.groups.length > 0 ? (
                  <ul className="divide-y divide-border/50 border-t border-border/50">
                    {preview.groups.map((group) => (
                      <li key={group.groupId} className="space-y-1 px-4 py-2.5 sm:px-5">
                        <div className="flex flex-wrap items-center gap-2">
                          <Badge
                            variant="secondary"
                            className="shrink-0 px-1.5 text-[10px] font-normal shadow-none"
                          >
                            {LEGACY_CLASS_LABEL[group.class as LegacyGroupClass]}
                          </Badge>
                          <span className="min-w-0 truncate font-mono text-[11px] text-muted-foreground">
                            {group.groupId}
                          </span>
                          <span className="shrink-0 text-[11px] text-muted-foreground">
                            {group.members} 成员
                            {group.pairBases > 0
                              ? ` · 进度 ${group.recoverableBaselines}/${group.pairBases}`
                              : ""}
                          </span>
                        </div>
                        <div className="text-[11px] leading-5 text-muted-foreground">
                          {group.reason}
                        </div>
                      </li>
                    ))}
                  </ul>
                ) : null}
              </>
            ) : (
              <div className="px-4 py-4 text-xs text-muted-foreground sm:px-5">
                {loading ? "正在计算分类…" : "还没有分类结果，点「重新预览」重试。"}
              </div>
            )}

            {report ? (
              <div className="flex items-start gap-2 border-t border-border/50 px-4 py-3 text-[11px] leading-5 text-muted-foreground sm:px-5">
                <History className="mt-0.5 size-3.5 shrink-0" aria-hidden />
                <span>
                  上一次执行：{reportSummaryLine(report)}
                  {report.importedBaselines > 0
                    ? `；写入 ${report.importedBaselines} 份配对同步进度`
                    : ""}
                  。
                </span>
              </div>
            ) : null}
          </>
        )}
      </CardContent>
    </SettingsGroup>
  );
}
