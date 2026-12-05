import { Info } from "lucide-react";

import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

interface InfoHintProps {
  /**
   * 浮层里逐段展示的说明。空字符串 / `null` / `undefined` 会被过滤，
   * 因此调用方可以直接把「可能没有」的提示（未合并、无历史行等）丢进来；
   * 全部为空时整个图标不渲染，不会留一个点不出东西的入口。
   */
  lines: Array<string | null | undefined>;
  /** 入口的无障碍名称，读屏用户会先听到它。 */
  label?: string;
  className?: string;
}

/**
 * 页头灰色小字的「收起版」：默认只留一行摘要，细节挂在图标浮层里。
 *
 * 为什么用 Tooltip 而不是常驻段落：统计页页头原先最多叠 4~5 行 11px 说明，
 * 首屏的大半高度被解释性文字占掉。行为上也不该删——「与另一个标签页数字重叠」
 * 「未归属含 CLI 用量」这类口径一旦不写，用户会把重叠当成重复计费、把筛选当成 bug。
 * 所以保留全部文案，只是折进悬停入口。
 *
 * 触发按钮是真 `<button>`：Tooltip 依赖 focus 打开，纯 span 会让键盘用户拿不到内容。
 */
export function InfoHint({ lines, label = "口径说明", className }: InfoHintProps) {
  const items = lines.filter((line): line is string => Boolean(line && line.trim()));
  if (items.length === 0) return null;

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-label={label}
          className={cn(
            "inline-flex size-4 shrink-0 cursor-help items-center justify-center rounded-full align-middle text-muted-foreground/60 transition-colors hover:text-foreground focus-visible:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
            className,
          )}
        >
          <Info className="size-3.5" aria-hidden="true" />
        </button>
      </TooltipTrigger>
      <TooltipContent className="max-w-sm space-y-1.5 text-left leading-5">
        {items.map((line) => (
          <p key={line}>{line}</p>
        ))}
      </TooltipContent>
    </Tooltip>
  );
}
