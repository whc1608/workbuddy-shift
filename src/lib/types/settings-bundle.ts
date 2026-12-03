/**
 * 设置包（四份自动化配置的打包结果）与工具数据目录的契约类型。
 *
 * 形状由 `crates/wb-shift-core/src/modules/config/configs/bundle.rs` 固定：
 * `{ version, exportedAt, configs: { checkin, travel, rotate, rateLimit } }`。
 * 桌面端与 WebUI 都直接返回 core 的 `serde_json::Value`，这里只补上前端的静态形状，
 * 不做任何字段改名——导出文件是用户会保存、会手改、会跨机器搬运的**稳定契约**，
 * 键名必须与磁盘配置文件逐字一致（`snake_case`）。
 *
 * 刻意不含更新（GitHub）配置：那份带 `proxy`，可能包含代理口令，明文导出等于把
 * 用户的代理链路写进一个会被随手分享的文件（理由同 core 的 `bundle.rs` 文件头）。
 */

import type { AutoRotateConfig, CheckinConfig, RateLimitConfig, TravelConfig } from "./stats";

/** 允许打包的四份配置的键；顺序与 core 的 `SETTINGS_BUNDLE_KEYS` 一致。 */
export type SettingsBundleKey = "checkin" | "travel" | "rotate" | "rateLimit";

/** 与 core 的 `SETTINGS_BUNDLE_VERSION` 同步：**当前导出写出的版本**。
 *
 * 导入侧接受 1–2（`1` = 0.7.4 及更早：`checkin.keepalive_days` 的 `0` 是旧语义「每轮全量
 * 轮换」，导入时由 core 迁成 7 天；`2` = 当前版本，`0` 是用户显式「关闭后台保活」）。
 * 因此「能不能导入」**不要**拿它做相等比较——允许的是一张版本表，不是单一版本。
 */
export const SETTINGS_BUNDLE_VERSION = 2;

/** 一份完整的设置包。导出总是四份齐全；导入允许只带其中几份。 */
export interface SettingsBundle {
  version: number;
  /** 毫秒时间戳；只用于展示「这份包是什么时候导出的」。 */
  exportedAt: number;
  configs: {
    checkin?: CheckinConfig;
    travel?: TravelConfig;
    rotate?: AutoRotateConfig;
    rateLimit?: RateLimitConfig;
  };
}

/** 导入结果：写成功的键、备份目录（写前快照）、导入时刻。 */
export interface SettingsImportReport {
  imported: SettingsBundleKey[];
  /** 写前备份目录（`backups/settings-import-<毫秒>`），失败时据它人工回滚。 */
  backupDir: string;
  importedAt: number;
}

/** `GET /api/data-dir` / `get_data_dir` 的回包：工具数据目录绝对路径。 */
export interface DataDirInfo {
  path: string;
}
