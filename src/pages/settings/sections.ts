/**
 * 设置页的**静态节注册表**：分组、标题、搜索关键词、环境可见性。
 *
 * 为什么要注册表而不是扫 DOM：目录与搜索都要知道「这一节叫什么、有哪些行」。
 * 用 `document.body.innerText` 之类的 DOM 文本当索引会跟着渲染状态漂移
 * （折叠内容读不到、加载失败时标题缺失、演示模式少一张卡就整节消失），
 * 也无法在渲染前决定「要不要出现在目录里」。这里写死一份，页面渲染与目录/搜索
 * 都读同一份数据，改标题只改一处。
 *
 * `id` 是**稳定契约**：已有深链（`/settings#settings-startup`）与文档都引用它，
 * 改名等于让旧链接失效，所以新增节只能追加，不能重命名已发布的 id。
 */

import * as api from "@/lib/api";

/**
 * 五个固定分组；顺序即渲染顺序与目录顺序。
 *
 * 2026-11-30 重排：原先 4 组里「桌面与维护」塞了 11 张卡片，是全页最长的一段，
 * 与只有 2 张的「通用」并排时观感失衡。现在按「日常配置 → 低频维护 → 版本信息」三段式：
 * - 「通用」吸收会话悬浮窗与启动设置（都是这个应用在本机怎么表现）；
 * - 「数据与日志」装本机留了什么、出问题怎么查；
 * - 「更新与关于」固定压轴——用户习惯在这两个位置找版本与检查更新。
 */
export type SettingsGroupId = "general" | "account" | "automation" | "data" | "system";

export interface SettingsGroupSpec {
  id: SettingsGroupId;
  title: string;
}

/**
 * 五个分组，按「日常配置 → 自动化 → 低频维护 → 版本信息」排序。
 *
 * 2026-12-01 再次收口（用户反馈「小标题和分类都很杂乱」）：
 * - **取消所有段小标题**。此前一张卡里最多有三层标题（组 → 卡 → 段），而段标题往往
 *   只是父标题的复述（「更新与设置包」下面是「自动更新」「设置包」）。合并卡内部改用
 *   细分隔线分区，不再插 `<h3>`，层级从三层降为两层。
 * - 「支持工具」从「通用」挪到「账号与同步」：它控制的是账号页的档位开关，
 *   与账号的关系比与主题/悬浮窗更近。
 * - 「权限检测」与「凭据」合并为「凭据与权限」：两者都在回答「能不能读到/解密账号数据」。
 */
export const SETTINGS_GROUPS: SettingsGroupSpec[] = [
  // 通用：这个应用"长什么样"。不含账号相关内容。
  { id: "general", title: "通用" },
  // 账号与同步：支持哪些客户端、切号、定时任务、凭据与权限。
  { id: "account", title: "账号与同步" },
  { id: "automation", title: "自动化" },
  // 「数据与日志」是本机留了什么、出问题怎么查，属低频维护动作，排在日常配置之后。
  { id: "data", title: "数据与日志" },
  // 「更新」与「关于」固定压轴：用户习惯在这两个位置找版本信息与检查更新。
  { id: "system", title: "更新与关于" },
];

/**
 * 环境可见性：
 * - `always`：所有形态都渲染；
 * - `not-demo`：演示模式不渲染（会触发写操作 / 需要真实账号的卡）；
 * - `desktop-not-demo`：只有桌面正式版渲染（会话悬浮窗）；
 * - `desktop-or-demo`：桌面版与演示页渲染，WebUI 不渲染（开机自启、自动更新）。
 *
 * 四个值与 `index.tsx` 里原有的一串三元判断逐条对应；现在只在这里写一次，
 * 目录、搜索与正文都按同一份结果过滤，不会出现「目录里有、页面上没有」。
 */
export type SettingsAvailability = "always" | "not-demo" | "desktop-not-demo" | "desktop-or-demo";

/**
 * 合并卡里的一段。
 *
 * `id` 是**被合并前那一节的旧 id**：它既是这段的小标题锚点，也让旧深链
 * （`/settings#settings-error-log`）继续能跳到这张卡里对应的那一段。
 * 旧 id 因此不能删，只能在合并时挪到这里。
 */
export interface SettingsSegmentSpec {
  id: string;
  title: string;
  /** 该段的行标题（搜索与旧 id 定位都用它）。 */
  rows: string[];
}

export interface SettingsSectionSpec {
  /** 锚点 id（`SettingsGroup` 的 `id` 与 `#hash` 深链都用它）。 */
  id: string;
  title: string;
  group: SettingsGroupId;
  /** 卡片内的行标题：搜索命中它们就等于命中这一节（与标题同权）。 */
  rows: string[];
  /** 同义词 / 字段名 / 英文词，补足用户可能输入但行标题里没有的词（如「令牌」）。 */
  keywords: string[];
  availability: SettingsAvailability;
  /**
   * 合并卡的分段。有它时正文由 `SettingsMergedCard` 渲染（一张卡多段、段标题在卡内），
   * 没有时是普通单段卡片。段里的旧 id 同样参与深链跳转。
   */
  segments?: SettingsSegmentSpec[];
}

/**
 * 全部节（含当前环境下不该渲染的）。顺序即页面渲染顺序。
 *
 * 行标题必须与卡片里实际渲染的控件文字一致，否则搜索会「搜不到眼前这一行」。
 */
export const SETTINGS_SECTIONS: SettingsSectionSpec[] = [
  {
    // 「支持工具」控制的是**账号页的档位开关**（启用哪些客户端维度），与账号的关系比
    // 与主题/悬浮窗更近；从「通用」挪到这里，也让「通用」只剩真正的外观类设置。
    id: "settings-tools",
    title: "支持工具",
    group: "account",
    rows: ["WorkBuddy", "CodeBuddy IDE", "CodeBuddy CLI", "VS Code 插件", "JetBrains 插件"],
    keywords: ["工具", "客户端", "入口", "隐藏", "灰度", "插件"],
    availability: "always",
  },
  {
    // 合并卡：原先「切号时同步归档」与「设置跨账号同步」是两张卡，都讲「切号时同步什么」，
    // 拆开看反而要来回比对。合起来后两个旧 id 都保留为段锚点。
    id: "settings-account-sync",
    title: "切号与同步",
    group: "account",
    rows: [
      "切换账号时默认勾选归档同步",
      "启用设置同步",
      "切号时自动同步",
      "同步预览",
      "备份与还原",
    ],
    keywords: [
      // 前四个是全称（旧卡名）：合并后它们不再是 `title`，用户按记忆里的名字搜
      // （「设置跨账号同步」「切号时同步归档」）必须仍能命中这张合并卡。
      "切号时同步归档", "设置跨账号同步",
      "切号", "同步", "归档", "会话", "默认勾选", "设置", "跨账号", "主题",
      "工作区", "scoped", "备份", "还原",
    ],
    availability: "not-demo",
    segments: [
      {
        id: "settings-archive-sync",
        title: "",
        rows: ["切换账号时默认勾选归档同步"],
      },
      {
        id: "settings-sync",
        title: "",
        rows: ["启用设置同步", "切号时自动同步", "同步预览", "备份与还原"],
      },
    ],
  },
  {
    id: "settings-automation-sync",
    title: "定时任务",
    group: "account",
    rows: ["切号时同步 WorkBuddy 定时任务"],
    keywords: ["定时任务", "自动化", "任务", "切号", "任务搬运", "暂停"],
    availability: "not-demo",
  },
  {
    // 合并卡：「只读/写解密开关」与「认证文件路径 + 权限检测」都在回答同一个问题
    // ——**能不能读到（并解密）账号数据**。此前它们分散在「账号与同步」和「数据与日志」
    // 两组里，排查「切号后读不到积分」时要跨组翻（2026-12-01 用户反馈分类杂乱）。
    //
    // 可见性取更严的 `always`（两者都是 always，合并后不变）。
    id: "settings-credential-permission",
    title: "凭据与权限",
    group: "account",
    rows: ["只读解密", "写操作解密", "平台探测状态", "检测权限", "打开完全磁盘访问", "认证文件路径"],
    keywords: [
      // 旧卡名（合并前是独立节的 `title`）：按名字搜仍要命中这张合并卡。
      "权限检测",
      "凭据",
      "解密",
      "加密",
      "信封",
      "只读",
      "签到",
      "积分",
      "credential",
      "decrypt",
      "权限",
      "认证文件",
      "磁盘访问",
      "auth.json",
      "authFile",
      "排障",
    ],
    availability: "always",
    // 段标题留空：父标题已涵盖两者，再加小标题只是复述（层级精简的要求）。
    segments: [
      { id: "settings-credential", title: "", rows: ["只读解密", "写操作解密", "平台探测状态"] },
      { id: "settings-permission", title: "", rows: ["检测权限", "打开完全磁盘访问", "认证文件路径"] },
    ],
  },
  {
    id: "settings-auto-checkin",
    title: "自动签到",
    group: "automation",
    rows: [
      "启用自动签到",
      "签到时间段",
      "保活阈值",
      "惰性刷新",
      "参与自动签到的账号",
      "签到日志",
      "派猫猫旅行",
    ],
    keywords: ["签到", "保活", "令牌", "刷新", "积分", "旅行", "派猫猫", "恢复默认"],
    availability: "not-demo",
  },
  {
    id: "settings-auto-rotate",
    title: "CodeBuddy CLI 自动轮换",
    group: "automation",
    rows: [
      "启用自动轮换",
      "检查间隔",
      "切换冷却",
      "到期差异阈值",
      "到期紧迫阈值",
      "最小剩余积分",
      "轮换日志",
    ],
    keywords: ["轮换", "切换", "cli", "到期", "积分", "恢复默认"],
    availability: "always",
  },
  {
    id: "settings-rate-limit",
    title: "限额监听",
    group: "automation",
    rows: [
      "启用限额监听",
      "扫描 CodeBuddy IDE 日志",
      "跨客户端限额提示",
      "接入客户端 hook",
      "诊断信息（日志探针）",
    ],
    keywords: ["限额", "限流", "429", "hook", "日志", "跨客户端", "恢复默认"],
    availability: "always",
  },
  {
    // 合并卡：主题、悬浮窗、开机启动都属于「这个应用在本机长什么样、怎么表现」。
    //
    // 原先「外观」与「外观与交互」是两张独立卡片，中间还夹着「支持工具」——同一个
    // 「外观」概念被拆成两处，找设置时要来回跳（2026-12-01 用户反馈「第一个是外观，
    // 后边又有外观与交互」）。现在合成一张，卡内三段各自带小标题。
    id: "settings-desktop-behavior",
    title: "外观与交互",
    group: "general",
    rows: [
      "主题",
      "积分条状态色",
      "显示关联会话菜单",
      "启用会话悬浮窗",
      "悬浮窗设置",
      "开机时静默启动到托盘",
    ],
    keywords: [
      // 「启动设置」「会话悬浮窗」是合并前的旧卡名，按名字搜仍要落在这一张卡上。
      "启动设置",
      "外观",
      "主题",
      "浅色",
      "深色",
      "积分条",
      "配色",
      "关联会话",
      "菜单",
      "悬浮窗",
      "悬浮栏",
      "companion",
      "桌面",
      "开机",
      "启动",
      "自启",
      "登录项",
      "托盘",
      "静默",
    ],
    // 取被合并项中**更严**的可见性：悬浮窗与开机启动是桌面专属，网页版不渲染，
    // 所以整张卡按 `desktop-or-demo` 走，避免网页版出现两个点不动的开关。
    availability: "desktop-or-demo",
    segments: [
      { id: "settings-appearance", title: "", rows: ["主题", "积分条状态色", "显示关联会话菜单"] },
      { id: "settings-companion", title: "", rows: ["启用会话悬浮窗", "悬浮窗设置"] },
      { id: "settings-startup", title: "", rows: ["开机时静默启动到托盘"] },
    ],
  },
  {
    // 合并卡：通知历史与错误日志都是「事后核对的记录」。原先分散在桌面组的两头。
    id: "settings-logs",
    title: "日志与历史",
    group: "data",
    rows: ["应用内提示存档", "清空", "打开日志位置"],
    keywords: [
      // 「通知历史」「错误日志」是旧卡名（合并前各是一个节的 `title`）。
      "通知历史", "错误日志",
      "通知", "提示", "历史", "存档", "清空", "错误", "日志", "崩溃", "排障", "反馈",
    ],
    availability: "always",
    segments: [
      { id: "settings-notifications", title: "", rows: ["应用内提示存档", "清空"] },
      { id: "settings-error-log", title: "", rows: ["打开日志位置"] },
    ],
  },
  {
    // R9-01：已删除会话的统计（本机历史库的保留开关 + 清空）。放在「诊断包」之前：
    // 它是「本机数据留多久」的正面配置，而不是出问题后的排障入口；诊断包不进历史库，
    // 这里的说明也是用户核对「为什么诊断包里没有会话标题」的地方。
    id: "settings-token-history",
    title: "已删除会话的统计",
    group: "data",
    rows: ["已删除会话的统计", "清空已删除历史", "积分消耗"],
    keywords: [
      "已删除",
      "删除会话",
      "历史",
      "历史库",
      "保留",
      "token",
      "统计",
      "会话",
      "清空",
      "积分",
      "token_history",
      "keepDeleted",
    ],
    // 会读写本机历史库、并且默认开着写行为：演示模式没有后端，渲染出来只会报错。
    availability: "not-demo",
  },
  {
    // 合并卡：诊断包与「未完成的写入」都是「出问题之后怎么办」的入口，原先相邻但各占一张卡。
    id: "settings-repair",
    title: "诊断与修复",
    group: "data",
    rows: ["预览诊断包", "导出诊断包", "查看与结束"],
    keywords: [
      // 旧卡名（合并前是独立节的 `title`）：按名字搜仍要命中这张合并卡。
      "未完成的写入",
      "诊断", "诊断包", "导出", "复制", "日志", "反馈", "报障", "issue", "排障", "脱敏",
      "support", "未完成", "写入", "同步失败", "恢复", "中断", "卡住", "pending", "recovery",
    ],
    // 诊断包本身 `always`，但未完成写入在演示模式下不渲染（没有后端）：
    // 合并后取更严的那一个，否则演示页会多出一条读不到数据的行。
    availability: "not-demo",
    segments: [
      { id: "settings-diagnostics", title: "", rows: ["预览诊断包", "导出诊断包"] },
      { id: "settings-pending-writes", title: "", rows: ["查看与结束"] },
    ],
  },
  {
    // issue #58：旧版关联的一次性迁移入口。放在「数据与日志」组里、紧跟诊断与修复：
    // 它同样是低频维护动作，而且**有损判断**（部分同步进度可能恢复不了）需要用户在
    // 分类预览里先看清楚，不适合塞进「切号与同步」这类日常配置卡。
    id: "settings-legacy-import",
    title: "从旧版导入关联",
    group: "data",
    rows: ["检测旧版关联记录", "预览分类", "确认导入", "稍后再看"],
    keywords: [
      "旧版",
      "迁移",
      "导入",
      "旧数据",
      "升级",
      "关联",
      "同步进度",
      "不可恢复",
      "legacy",
      "import",
      "migration",
      "baseline",
    ],
    availability: "not-demo",
  },
  {
    // 合并卡：自动更新与设置包都是「把这份配置搬来搬去」（一个是应用版本，一个是设置）。
    id: "settings-update-bundle",
    title: "更新与设置包",
    group: "system",
    rows: ["当前版本", "启动时检查更新", "更新代理地址", "检查更新", "导出设置包", "导入设置包"],
    keywords: [
      // 「自动更新」是旧卡名（合并前是独立节的 `title`）。
      "自动更新",
      "更新", "升级", "版本", "github", "代理", "release",
      "导出", "导入", "备份", "恢复", "设置包", "迁移", "换机",
    ],
    availability: "desktop-or-demo",
    segments: [
      {
        id: "settings-updates",
        title: "",
        rows: ["当前版本", "启动时检查更新", "更新代理地址", "检查更新"],
      },
      { id: "settings-bundle", title: "", rows: ["导出设置包", "导入设置包"] },
    ],
  },
  {
    id: "settings-about",
    title: "关于",
    group: "system",
    rows: ["版本", "工具数据目录", "许可证", "问题反馈"],
    keywords: ["关于", "版本", "数据目录", "许可证", "license", "issue", "反馈", "开源"],
    availability: "always",
  },
];

/** 该可见性在当前环境下是否成立（`index.tsx` 渲染与目录过滤共用这一个判断）。 */
export function sectionVisible(availability: SettingsAvailability): boolean {
  switch (availability) {
    case "not-demo":
      return !api.isDemoMode();
    case "desktop-not-demo":
      return api.isDesktop() && !api.isDemoMode();
    case "desktop-or-demo":
      return api.isDesktop() || api.isDemoMode();
    default:
      return true;
  }
}

/** 当前环境下渲染的节（顺序同注册表）。 */
export function visibleSettingsSections(): SettingsSectionSpec[] {
  return SETTINGS_SECTIONS.filter((section) => sectionVisible(section.availability));
}

/**
 * 指定 id 的节在当前环境下是否真的会渲染。
 *
 * 给「跳到某一节」的深链入口用（例如失败动作里的「检查更新代理」跳
 * `/settings#settings-updates`）：目标节不可见时 `SettingsToc` 找不到节点会静默放弃，
 * 结果就是一个点了没反应的按钮，所以调用方必须先问这一句。未知 id 一律 `false`
 * （拼错 id 的深链同样不该渲染按钮）。
 */
export function isSectionVisible(id: string): boolean {
  const section = SETTINGS_SECTIONS.find((entry) => entry.id === id);
  return section ? sectionVisible(section.availability) : false;
}

/** 搜索归一化：去首尾空白 + 小写。中文没有大小写，但英文关键词要能大小写不敏感地命中。 */
export function normalizeQuery(raw: string): string {
  return raw.trim().toLowerCase();
}

/**
 * 单节是否命中关键词。
 *
 * 标题、行标题、同义词三者**同权**：用户搜「开机」命中的是行标题，
 * 搜「外观」命中的是节标题，搜「令牌」命中的是同义词，三者都不该被区别对待。
 */
export function sectionMatches(section: SettingsSectionSpec, query: string): boolean {
  const needle = normalizeQuery(query);
  if (!needle) return true;
  const haystack = [section.title, ...section.rows, ...section.keywords]
    .join("\n")
    .toLowerCase();
  return haystack.includes(needle);
}

/** 按关键词过滤；空关键词返回全部（= 清空搜索即恢复）。 */
export function filterSections(
  sections: SettingsSectionSpec[],
  query: string,
): SettingsSectionSpec[] {
  const needle = normalizeQuery(query);
  if (!needle) return sections;
  return sections.filter((section) => sectionMatches(section, needle));
}

export interface SettingsGrouped {
  group: SettingsGroupSpec;
  sections: SettingsSectionSpec[];
}

/** 按固定分组顺序分组；空组不返回（搜索把某组全过滤掉时，组标题也不该留）。 */
export function groupSettingsSections(sections: SettingsSectionSpec[]): SettingsGrouped[] {
  const grouped: SettingsGrouped[] = [];
  for (const group of SETTINGS_GROUPS) {
    const own = sections.filter((section) => section.group === group.id);
    if (own.length > 0) grouped.push({ group, sections: own });
  }
  return grouped;
}
