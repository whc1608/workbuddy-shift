import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { History, X } from "lucide-react";

import { cn } from "@/lib/utils";
import * as api from "@/lib/api";

/**
 * 首次发现旧版关联数据时的**一次性**提示条（issue #58）。
 *
 * 三条设计约束：
 * 1. **不自动写入**：这里只读检测（`legacy_link_import_status`），导入必须在设置页
 *    看过四类分类后由用户确认；
 * 2. **可以「稍后再看」**：关闭状态记在后端（`legacy-import-notice.json`），
 *    因此换设备/换 webui 端口都不会又弹一次，也不是「每次启动都弹」；
 * 3. **失败静默**：检测失败（演示模式、网页版没连上服务、旧目录读不了）时整条不渲染——
 *    启动路径上的提示不该变成一处红色报错。
 */
export function LegacyImportNotice({ insetForTitleBar }: { insetForTitleBar: boolean }) {
  const [visible, setVisible] = useState(false);
  const [groups, setGroups] = useState(0);
  const [members, setMembers] = useState(0);
  const [dismissing, setDismissing] = useState(false);

  useEffect(() => {
    let cancelled = false;
    api
      .legacyLinkImportStatus()
      .then((status) => {
        if (cancelled) return;
        // 「读过一次就不再烦」：用户点过「稍后再看」就不显示；没有旧数据也不显示。
        if (!status.found || status.noticeDismissed) return;
        setGroups(status.groups);
        setMembers(status.members);
        setVisible(true);
      })
      .catch(() => {
        // 检测不可用时静默：提示条不是错误出口。
      });
    return () => {
      cancelled = true;
    };
  }, []);

  if (!visible) return null;

  async function dismiss() {
    setDismissing(true);
    try {
      await api.legacyLinkImportDismiss();
    } catch {
      // 记不住也没关系：本条仍然消失，下次启动最多再提示一次。
    } finally {
      setDismissing(false);
      setVisible(false);
    }
  }

  return (
    <div
      data-legacy-import-notice="true"
      role="status"
      className={cn(
        "flex shrink-0 items-start gap-2 border-b border-border/60 bg-muted/30 px-4 py-1.5 text-[11px] leading-5 text-muted-foreground",
        insetForTitleBar && "mt-8",
      )}
    >
      <History className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
      <p className="min-w-0 flex-1">
        发现旧版关联记录（{groups} 组 / {members} 个成员）。可以到
        <Link
          to="/settings#settings-legacy-import"
          className="mx-1 underline decoration-dotted underline-offset-2 hover:text-foreground"
        >
          设置 → 从旧版导入关联
        </Link>
        先看分类再决定是否导入。
      </p>
      <button
        type="button"
        className="-mr-1 shrink-0 rounded-md px-1.5 text-[11px] text-muted-foreground transition-colors hover:bg-foreground/[0.06] hover:text-foreground focus-visible:ring-2 focus-visible:ring-border focus-visible:outline-none disabled:opacity-60"
        disabled={dismissing}
        onClick={() => void dismiss()}
      >
        稍后再看
      </button>
      <button
        type="button"
        aria-label="关闭此提醒"
        className="-mr-1 shrink-0 rounded-md p-1 transition-colors hover:bg-foreground/[0.06] focus-visible:ring-2 focus-visible:ring-border focus-visible:outline-none"
        onClick={() => void dismiss()}
      >
        <X className="size-3.5" aria-hidden="true" />
      </button>
    </div>
  );
}
