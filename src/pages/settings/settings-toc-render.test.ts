import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SettingsToc } from "./settings-toc";
import {
  groupSettingsSections,
  visibleSettingsSections,
  type SettingsGrouped,
  type SettingsSectionSpec,
} from "./sections";

/**
 * 目录（`<nav aria-label="设置目录">`）的**渲染**断言。
 *
 * 为什么要有这一层：`sections.test.ts` 守的是数据（每个段的 `title` 必须为空），
 * 但数据合规不等于 UI 合规——目录项就是 `{section.title}` 一行字，标题为空时会退化成
 * 一个没有文字、没有可访问名称的**空白可点按钮**：读屏软件念不出，用户只看到一片空白。
 * 这类缺陷在纯数据断言里完全隐形，必须真的把 `SettingsToc` 渲染出来数 `<nav>` 里的项。
 *
 * 用 `renderToStaticMarkup`（与 `index.test.ts` 同一套路、不引 jsdom）：目录的
 * 滚动/高亮都挂在 effects 与 DOM 度量上，这里只验证「渲染出哪些项、每项叫什么」。
 */

/** 兼容 `export function SettingsToc(...)` 的调用形态：两者产出一致的静态 HTML。 */
function renderToc(groups: SettingsGrouped[]): string {
  return renderToStaticMarkup(createElement(SettingsToc, { groups }));
}

/** 只截 `<nav aria-label="设置目录">` 这一段：正文卡片里也有按钮，不能混进来数。 */
function navOf(html: string): string {
  const start = html.indexOf('<nav aria-label="设置目录"');
  expect(start, "目录没有渲染出来").toBeGreaterThan(-1);
  const end = html.indexOf("</nav>", start);
  expect(end, "目录缺少 </nav>").toBeGreaterThan(start);
  return html.slice(start, end + "</nav>".length);
}

function buttonsOf(nav: string): string[] {
  return nav.match(/<button[\s\S]*?<\/button>/g) ?? [];
}

/** 目录项的文字（按钮里只有一行纯文本，去掉标签再 trim 即可）。 */
function textOf(button: string): string {
  return button.replace(/<[^>]*>/g, "").trim();
}

/** 造一个只用于本文件的节，`title` 由用例决定（空串 / 纯空白）。 */
function makeSection(id: string, title: string, group: SettingsSectionSpec["group"]): SettingsSectionSpec {
  return { id, title, group, rows: [`${id} 的行`], keywords: [], availability: "always" };
}

describe("SettingsToc 目录项渲染", () => {
  /**
   * 真实注册表（node 环境 = 桌面正式版）下目录项的数量与文字。
   *
   * 14 = 顶层节数量：20 张卡合并成 13 张之后，issue #58 新增了一个独立的
   * 「从旧版导入关联」节（迁移入口不并入「诊断与修复」，因为它带**有损判断**，
   * 需要在分类预览里单独说清）。这个数字是**精确**断言：合并卡里的段
   * （`segments`、`title` 全为空）不是顶层节，绝不能进目录——一旦它们进了目录，
   * 这里立刻变成 27，且多出来的项文字为空。
   */
  it("目录恰好 14 项，每项文字非空，且与顶层节标题逐一对齐", () => {
    const sections = visibleSettingsSections();
    const groups = groupSettingsSections(sections);
    const nav = navOf(renderToc(groups));
    const buttons = buttonsOf(nav);

    expect(buttons).toHaveLength(14);

    // 顺序 = 分组顺序（`SETTINGS_GROUPS`）内的注册表顺序，不是注册表整体顺序：
    // 「外观与交互」属「通用」，在页面上第一组出现，所以目录里也排第一。
    const expected = groups.flatMap((entry) => entry.sections.map((section) => section.title));
    expect(buttons.map(textOf)).toEqual(expected);

    // 每个目录项都必须有可读文字（空标题在这里就已经是缺陷，不是「看起来不整齐」）。
    for (const button of buttons) {
      expect(textOf(button)).not.toBe("");
    }

    // 段 id 绝不作为目录项出现：`segments` 的 title 一律为空，铺进目录就会产生空白项。
    const segmentIds = sections.flatMap((section) => (section.segments ?? []).map((segment) => segment.id));
    expect(segmentIds).toHaveLength(13);
    expect(sections.flatMap((section) => (section.segments ?? []).map((segment) => segment.title))).toEqual(
      segmentIds.map(() => ""),
    );
  });

  /** 空标题（含纯空白）的节不渲染目录项——这就是「空白可点按钮」的唯一防线。 */
  it("空标题与纯空白标题的节都不出现在 <nav> 里", () => {
    const realGroups = groupSettingsSections(visibleSettingsSections());
    const groups: SettingsGrouped[] = [
      // 真实分组照旧，混进两个坏节（一个真空白、一个纯空格）。
      ...realGroups.map((entry, index) =>
        index === 0
          ? {
              group: entry.group,
              sections: [
                ...entry.sections,
                makeSection("settings-blank-empty", "", entry.group.id),
                makeSection("settings-blank-space", "   ", entry.group.id),
              ],
            }
          : entry,
      ),
      // 再补一个**整组都是空标题**的分组：组标题也不该留下。
      {
        group: { id: "data", title: "全是空标题的分组" },
        sections: [makeSection("settings-blank-group", "", "data")],
      },
    ];

    const nav = navOf(renderToc(groups));
    const texts = buttonsOf(nav).map(textOf);

    // 数量仍是 14：两个坏节与那个坏组都被过滤掉了。
    expect(texts).toHaveLength(14);
    // 没有任何一项是空文字或纯空白。
    for (const text of texts) expect(text.trim()).not.toBe("");
    // 整组被过滤空时，组标题也不渲染（否则会留下一个只有组名的空分区）。
    expect(nav).not.toContain("全是空标题的分组");
    // 真实项一个都不能被误删。
    expect(texts).toEqual(realGroups.flatMap((entry) => entry.sections.map((section) => section.title)));
  });

  /** 目录项仍是原生按钮：键盘可 Tab 到、可回车触发（不是 div + onClick）。 */
  it("目录项是原生 button[type=button]，且只有当前项带 aria-current", () => {
    const nav = navOf(renderToc(groupSettingsSections(visibleSettingsSections())));
    const buttons = buttonsOf(nav);

    for (const button of buttons) {
      expect(button).toContain("<button");
      expect(button).toContain('type="button"');
    }
    // 高亮的事实来源仍在：初始态钉在第一节，有且只有一项 aria-current。
    expect(nav.match(/aria-current="true"/g) ?? []).toHaveLength(1);
    expect(buttons[0]).toContain('aria-current="true"');
  });

  /** 目录分组标题来自 `SETTINGS_GROUPS`，与正文的组顺序一致。 */
  it("按分组渲染：组标题顺序与正文分组一致，空组不渲染", () => {
    const groups = groupSettingsSections(visibleSettingsSections());
    const nav = navOf(renderToc(groups));
    const positions = groups.map((entry) => nav.indexOf(`>${entry.group.title}<`));
    for (const position of positions) expect(position).toBeGreaterThan(-1);
    expect([...positions].sort((a, b) => a - b)).toEqual(positions);
    // 搜索把某组全过滤掉时，`groupSettingsSections` 已经不返回该组。
    expect(navOf(renderToc(groupSettingsSections([visibleSettingsSections()[0]])))).not.toContain(
      "更新与关于",
    );
  });
});

/**
 * 深链落在**段**锚点上时的目录高亮（PR #51 的回归）。
 *
 * `/settings#settings-error-log` 是合并前就发布过的深链，合并后它的落点变成「日志与历史」
 * 卡内的一段（目录里没有这一项）。修复前：定位正确、但 `activeId` 是段 id，13 个目录项
 * 一个都匹配不上 → 整列无高亮，用户看不出「现在在哪一节」。修复后：段 id 投影到所属
 * 顶层节，被投影的那一项带 `aria-current`。
 *
 * 这里给 `window` 打桩（只提供 `location.hash`）来驱动 `useState` 的首帧投影：
 * 组件在渲染期只读 `window.location.hash`，DOM/滚动/定时器都在 effects 里，SSR 不会触碰。
 */
describe("SettingsToc 深链高亮（段锚点投影到顶层节）", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  function renderWithHash(hash: string): string {
    // 打桩要带 `__TAURI_INTERNALS__`：`api.isWebui()` 靠它判定宿主，否则会被判成网页版，
    // 「外观与交互」等桌面专属节集体消失，用例测的就不是目录高亮而是环境过滤了。
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {}, location: { hash } });
    return navOf(renderToc(groupSettingsSections(visibleSettingsSections())));
  }

  /** 当前高亮项的文字（没有高亮项时为空串）。 */
  function highlightedLabel(nav: string): string {
    const button = buttonsOf(nav).find((item) => item.includes('aria-current="true"'));
    return button ? textOf(button) : "";
  }

  it("段锚点 #settings-error-log 高亮所属顶层节「日志与历史」，且只有一项高亮", () => {
    const nav = renderWithHash("#settings-error-log");
    expect(highlightedLabel(nav)).toBe("日志与历史");
    expect(nav.match(/aria-current="true"/g) ?? []).toHaveLength(1);
  });

  it("段锚点 #settings-credential 高亮「凭据与权限」", () => {
    expect(highlightedLabel(renderWithHash("#settings-credential"))).toBe("凭据与权限");
  });

  it("顶层节锚点仍高亮它自己", () => {
    expect(highlightedLabel(renderWithHash("#settings-update-bundle"))).toBe("更新与设置包");
  });

  it("未知锚点与 HashRouter 路由 hash 都回落到第一节", () => {
    expect(highlightedLabel(renderWithHash("#settings-does-not-exist"))).toBe("外观与交互");
    // 演示站点用 HashRouter：`#/settings` 是路由本身，不是锚点。
    expect(highlightedLabel(renderWithHash("#/settings"))).toBe("外观与交互");
  });

  it("没有 window（SSR / 无 hash）时回落到第一节", () => {
    expect(highlightedLabel(navOf(renderToc(groupSettingsSections(visibleSettingsSections()))))).toBe(
      "外观与交互",
    );
  });
});
