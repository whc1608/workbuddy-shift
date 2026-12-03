import { useEffect, useState } from "react";
import { Check, CircleAlert, Copy, ExternalLink } from "lucide-react";
import { toast } from "sonner";

import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { displayName } from "@/lib/account-display";
import * as api from "@/lib/api";
import { FailureActions } from "@/components/failure-actions";
import { DEFAULT_VARIANT, variantAppName, variantLabel } from "@/lib/variant";
import type { AccountMeta, WbVariant } from "@/lib/types";
import { useAccountsStore } from "@/stores/accounts";

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** 登录目标档位；缺省国内版（零回归）。 */
  variant?: WbVariant;
  /**
   * 原位重登（R13 T1.4）：非空时把这次扫码采到的凭据写回**这个**账号记录。
   *
   * 复用同一个弹窗而不是另写一套二维码界面：扫码 / 轮询 / 失败动作行与「添加账号」
   * 完全一致，差别只有后端写回目标（UID / 档位不一致时后端拒写并回错误文案）。
   * 缺省（`undefined`）= 添加账号，行为与改造前逐字一致。
   */
  reloginAccountId?: string;
  /** 重登目标的显示名：只用于「已更新账号 X」这类文案，缺省时退化为不带名字的说法。 */
  reloginAccountName?: string;
}

/** 登录链路文案按档位区分：国内版是扫码授权，国际版只有浏览器 Web 登录授权（无二维码）。 */
const LOGIN_COPY = {
  cn: {
    title: "OAuth 扫码登录",
    // 国内版保留产品名（档位与产品同名，无歧义）；产品名仍取自 variant.ts 单一来源
    description: `在浏览器中打开验证链接，扫码授权后将自动采集 ${variantAppName("cn")} 账号并入库。`,
    start: "开始扫码登录",
    waiting: "正在等待扫码授权，请在浏览器完成操作…",
  },
  ai: {
    title: "OAuth Web 登录",
    // 国际版只说档位：与账号页同口径（原来写作「WorkBuddy 国际版 账号」，
    // 既有中英混排的冗余空格，又让同一句话里出现产品名与档位名两种叫法）
    description: "在浏览器中打开验证链接，完成 Web 登录授权后将自动采集国际版账号并入库。",
    start: "开始 Web 登录",
    waiting: "请在浏览器中完成 Web 登录授权，正在等待授权结果…",
  },
} as const;

/** OAuth 登录采集：发起 → 打开浏览器 → 轮询采集结果 → 入库（或原位重登写回）。 */
export function OAuthLoginDialog({
  open,
  onOpenChange,
  variant = DEFAULT_VARIANT,
  reloginAccountId,
  reloginAccountName,
}: Props) {
  const reconcileAccounts = useAccountsStore((s) => s.reconcileAccounts);
  const copy = LOGIN_COPY[variant];
  /** 是否处于「重新登录某个已有账号」模式：文案与请求参数都随它变。 */
  const relogin = Boolean(reloginAccountId);
  const title = relogin ? `重新登录（${variantLabel(variant)}）` : `${copy.title}（${variantLabel(variant)}）`;
  const description = relogin
    ? `在浏览器中完成${variant === "ai" ? " Web 登录" : "扫码授权"}后，新凭据会写回${
        reloginAccountName ? `账号「${reloginAccountName}」` : "该账号"
      }，不会新增账号记录；登录的账号必须与原账号一致，否则不会覆盖。`
    : copy.description;

  const [busy, setBusy] = useState(false);
  const [loginId, setLoginId] = useState<string | null>(null);
  const [uri, setUri] = useState("");
  const [error, setError] = useState("");
  /**
   * 结构化失败：登录链路的失败常常是「网关返回了网页」或「登录已失效」，
   * 只给一句红字用户不知道下一步做什么。这里保留后端字段，由 `FailureActions`
   * 按 `recoveryAction` 渲染「重新登录 / 检查代理 / 复制诊断」。
   */
  const [failure, setFailure] = useState<api.ApiFailure | null>(null);
  const [result, setResult] = useState<AccountMeta | null>(null);
  const [copied, setCopied] = useState(false);

  // 打开时重置
  useEffect(() => {
    if (open) {
      setBusy(false);
      setLoginId(null);
      setUri("");
      setError("");
      setFailure(null);
      setResult(null);
      setCopied(false);
    }
  }, [open]);

  // 轮询采集结果
  useEffect(() => {
    if (!loginId) return;
    let timer: number | undefined;
    let cancelled = false;

    const poll = async () => {
      try {
        const res = await api.oauthStatus(loginId);
        if (res.done) {
          if (res.result) {
            await reconcileAccounts();
            if (!cancelled) setResult(res.result);
          } else if (!cancelled) {
            // 采集失败：后端只给文案，没有结构化字段 → 只显示红字，不渲染动作行。
            setError(res.error || "登录失败");
            setFailure(null);
          }
          if (timer !== undefined) window.clearInterval(timer);
          return;
        }
        timer = window.setTimeout(poll, 1500);
      } catch (e) {
        if (!cancelled) {
          // 文案口径逐字不变（`api.asError` 读 `message`），另存一份结构给动作行用。
          setError(api.asError(e));
          setFailure(api.asFailure(e));
        }
        if (timer !== undefined) window.clearInterval(timer);
      }
    };
    poll();

    return () => {
      cancelled = true;
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [loginId, reconcileAccounts]);

  async function start() {
    setBusy(true);
    setError("");
    setFailure(null);
    try {
      // 重登模式把目标账号一起带上（缺省时参数与改造前逐字一致）。
      const res = await api.oauthStart(variant, reloginAccountId);
      setLoginId(res.loginId);
      setUri(res.verificationUri);
      // 国内版沿用自动打开；国际版不自动跳浏览器，让用户自己复制链接到无痕窗口
      if (variant !== "ai") {
        await openInBrowser(res.verificationUri);
      }
    } catch (e) {
      // 文案口径逐字不变（`api.asError` 读 `message`），另存一份结构给动作行用。
      setError(api.asError(e));
      setFailure(api.asFailure(e));
    } finally {
      setBusy(false);
    }
  }

  /** 复制验证链接：无痕窗口需要这条链接；失败必须如实提示，不能静默当成成功。 */
  async function copyLink() {
    try {
      await navigator.clipboard.writeText(uri);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } catch {
      toast.error("复制链接失败", {
        description: "浏览器未授予剪贴板权限，请手动选中上方链接后复制。",
      });
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>

        {!loginId && !result && (
          <div className="space-y-3 pt-2">
            <Button onClick={start} disabled={busy} className="w-full">
              {busy ? "正在发起登录…" : copy.start}
            </Button>
          </div>
        )}

        {loginId && !result && (
          <div className="space-y-3">
            {variant === "ai" && (
              <Alert variant="warning">
                <CircleAlert className="size-4" />
                <AlertTitle>请把链接复制到无痕窗口打开</AlertTitle>
                <AlertDescription>
                  若浏览器已登录 workbuddy.ai，授权页会直接跳到「登录成功」而不会绑定账号。
                  请用下方按钮复制链接，粘贴到浏览器的无痕（隐私）窗口中打开并完成登录。
                </AlertDescription>
              </Alert>
            )}
            <Alert>
              <ExternalLink className="size-4" />
              <AlertDescription className="break-all">
                <a
                  href={uri}
                  target="_blank"
                  rel="noreferrer"
                  className="cursor-pointer text-primary underline-offset-2 hover:underline"
                  onClick={(e) => {
                    // WebUI 直接使用浏览器默认链接行为，确保即使自动弹窗被拦截
                    // 也能通过用户点击打开验证页。
                    if (api.isWebui()) return;
                    e.preventDefault();
                    void openInBrowser(uri);
                  }}
                >
                  {uri}
                </a>
              </AlertDescription>
            </Alert>
            {variant === "ai" && (
              <Button variant="outline" size="sm" onClick={copyLink} className="w-full">
                {copied ? <Check className="size-4" /> : <Copy className="size-4" />}
                {copied ? "已复制" : "复制链接"}
              </Button>
            )}
            <p className="text-sm text-muted-foreground">
              {copy.waiting}
            </p>
          </div>
        )}

        {result && (
          <Alert>
            <AlertDescription>
              {relogin ? "已更新账号：" : "已采集账号："}
              {displayName(result)}
              {relogin ? "（凭据已替换，需重新登录的标记已清除）" : ""}
            </AlertDescription>
          </Alert>
        )}

        {error && (
          <Alert variant="destructive">
            <AlertDescription>{error}</AlertDescription>
            {/* 有动作才渲染按钮行（无动作时组件返回 null，不留空位）。 */}
            <FailureActions
              failure={failure}
              source="oauth-login"
              onRelogin={() => void start()}
            />
          </Alert>
        )}

        {result && (
          <DialogFooter>
            <Button onClick={() => onOpenChange(false)}>完成</Button>
          </DialogFooter>
        )}
      </DialogContent>
    </Dialog>
  );
}

/** WebUI 使用浏览器新标签页，Tauri 使用系统 opener。 */
async function openInBrowser(url: string): Promise<void> {
  if (api.isWebui()) {
    // 浏览器环境没有 Tauri 注入的 invoke；window.open 被拦截时由弹窗中的
    // 原生链接作为兜底，因此这里不把拦截视为 OAuth 失败。
    try {
      window.open(url, "_blank", "noopener,noreferrer");
    } catch {
      // 忽略自动弹窗失败；弹窗中已展示的原生链接仍可点击。
    }
    return;
  }

  return api.openExternalUrl(url);
}
