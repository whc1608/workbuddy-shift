//! 旧版关联记录的**只读识别 + 一次性导入**（issue #58）。
//!
//! 上一代工具与本产品各有一份关联主表，目录名、文件名都相同，连 `version` 都是 1，
//! 但正文归一化规则不同（会话 id 占位符与总摘要域前缀都变了），所以旧基线**不能**直接
//! 当新格式读——那样每一份都会「不可验证」。本模块因此按三步走：
//!
//! 1. [`detect`]：只读扫描旧目录，回答「有没有、多少组、多少成员」；
//! 2. [`preview`]：把每一组归入 `importable` / `exists` / `conflict` /
//!    `baselineUnrecoverable` 四类之一并给可读理由，同时算出待写入计划；
//! 3. [`apply`]：按用户确认的类别两阶段提交（标记 → 基线 → 主表），可中断、可重试、幂等。
//!
//! 边界（**明确不做**的事）：
//!
//! - 不导入旧版凭据、操作日志、历史任务恢复动作——只搬运「哪个账号上的哪个会话属于同一组」
//!   与「哪一对成员上次一致到第几行」；
//! - 不改任何既有持久化文件名 / JSON 键：新增的只有
//!   `session-links/legacy-import-pending.json`（中间态）与
//!   `session-links/legacy-import-notice.json`（「稍后再看」）；
//! - 只导 WorkBuddy 命名空间。旧版给 VS Code 插件与 CodeBuddy IDE 各存了一份，本轮只
//!   **只读识别**并在预览里标出「属于其它宿主，本轮不导入」，绝不混进 WorkBuddy。
//!
//! 单测在 `session_link/tests/legacy_import.rs`，全部注入临时目录（不读真实用户数据）。

mod apply;
mod detect;
mod preview;
mod recover;

#[cfg(test)]
mod tests;

pub use apply::{
    apply, dismiss_notice, notice_dismissed, pending_import, LegacyImportOptions,
    LegacyImportReport, PendingImport,
};
pub use detect::{detect, LegacyDetect, LegacyImportContext, LegacyNamespacePeek};
pub use preview::{
    preview, LegacyGroupClass, LegacyGroupPreview, LegacyImportPreview, LegacyImportSummary,
};
