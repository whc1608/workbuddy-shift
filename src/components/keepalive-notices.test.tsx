import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { KeepaliveNotices } from "./keepalive-notices";

const enabled = { keepalive_days: 7, keepalive_max_idle_hours: 12 };

describe("保活与登录自启提示", () => {
  it("显式关闭时向设置页与账号页输出同一条风险提示", () => {
    const html = renderToStaticMarkup(
      <KeepaliveNotices config={{ ...enabled, keepalive_days: 0 }} />,
    );
    expect(html).toContain("已关闭后台保活，账号可能被上游回收");
  });

  it("桌面自启关闭时提示 24 小时，桌面已启用与 WebUI 不显示此提示", () => {
    expect(renderToStaticMarkup(<KeepaliveNotices config={enabled} startupEnabled={false} />))
      .toContain("未开启登录自启：关机超过约 24 小时后账号可能被上游回收");
    expect(renderToStaticMarkup(<KeepaliveNotices config={enabled} startupEnabled />)).toBe("");
    expect(renderToStaticMarkup(<KeepaliveNotices config={enabled} startupEnabled={null} />)).toBe("");
  });
});
