import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { TooltipProvider } from "@/components/ui/tooltip";

import { InfoHint } from "./info-hint";

describe("页头「口径说明」入口", () => {
  it("没有任何说明时不渲染入口（避免留下点不出东西的图标）", () => {
    expect(renderToStaticMarkup(<InfoHint lines={[null, undefined, "  "]} />)).toBe("");
  });

  it("有说明时渲染带无障碍名称的按钮，且图标不进入无障碍树", () => {
    // 与 `App.tsx` 同一层 Provider：Radix Tooltip 缺少 Provider 会直接抛错。
    const html = renderToStaticMarkup(
      <TooltipProvider>
        <InfoHint label="统计口径说明" lines={["第一段", "第二段"]} />
      </TooltipProvider>,
    );
    expect(html).toContain('aria-label="统计口径说明"');
    expect(html).toContain('type="button"');
    expect(html).toContain('aria-hidden="true"');
  });
});
