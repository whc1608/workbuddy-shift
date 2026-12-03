//! 会话复制：数据库行写入、空间映射与复制流程编排（design §2 / §4）。
//!
//! 复制把「正文 + sessions 行」写进目标账号；来源始终只读。目标 UUID 在写任何正文前
//! 持久化到操作日志，失败后由 `recovery` 按同一 UUID 补完，绝不产生第二个副本。
//! 数据库写入沿用 SQLite 一致性快照备份（`backup_workbuddy_db`），不直接复制活动库。

//
// 子模块职责：`db` / `db_spaces` 写库与空间映射、`body` 正文、`entry` 对外入口与开关、
// `plan` 顶层编排（`plan_prepare` 准备与校验、`plan_execute` 执行与恢复重放）；
// 对外入口仍在下方 re-export，外部继续用 `session::copy_sessions_*`。

use super::*;

mod body;
mod db;
mod db_spaces;
mod entry;
mod memory;
mod migrate;
mod pinned;
mod plan;
mod plan_execute;
mod plan_prepare;
mod preview;
mod repair;
mod same_content;

pub(in crate::modules::session) use body::*;
pub(in crate::modules::session) use db::*;
pub(in crate::modules::session) use db_spaces::*;
pub use entry::{
    copy_sessions_cross, copy_sessions_cross_opts, copy_sessions_cross_opts_with_migrate,
    copy_sessions_for_switch, copy_sessions_for_switch_opts,
    copy_sessions_for_switch_opts_with_migrate, session_copy_preview, session_copy_preview_cross,
    CopyOptions,
};
pub(in crate::modules::session) use memory::*;
pub(in crate::modules::session) use migrate::*;
pub(in crate::modules::session) use pinned::*;
// 复制编排上下文与单会话结果：`preview` / `migrate` 与单测都要构造/读取它们，
// 统一从这里转出（三个类型都定义在 `plan.rs`）。
// 「已关联」的来源标记（`existing` / `claimedNow`）：归档补齐只认本次新认领的一对。
pub(in crate::modules::session) use plan::{ClaimSource, CopyContext, CopyOutcome};
pub(in crate::modules::session) use plan_execute::*;
pub(in crate::modules::session) use plan_prepare::*;
pub(in crate::modules::session) use preview::*;
// 源正文兜底（严格校验失败时的容错修复）：只被 `copy_one_session` 调用。
pub(in crate::modules::session) use repair::repair_source_snapshot;
// 复制前的内容级去重（issue #22）：目标账号已有同标题 / 同目录 / 同正文的未关联会话时
// 直接复用并登记成员，不再写第二份副本。
pub(in crate::modules::session) use same_content::{
    find_same_content_session, link_existing_member,
};
// 单测注入入口 / 测试夹具：生产路径走同模块的公开入口与内部编排，这里只为 `session::tests` 转出。
#[allow(unused_imports)]
pub(in crate::modules::session) use entry::{
    copy_sessions_cross_at_with_options, copy_sessions_cross_at_with_options_and_migrate,
    copy_sessions_for_switch_at_with_options, copy_sessions_for_switch_at_with_options_and_migrate,
    session_copy_preview_at, CopySide,
};
// 会话行索引：迁移 / 预览单测要直接构造 `CopyContext`（生产路径由 `run_copy` 自己建）。
// `cfg(test)` 门控而不是 `allow(unused_imports)`：lib 构建里它确实没有调用方，
// 用门控表达"只给单测"，也避免加宽 lint 抑制的棘轮。
#[cfg(test)]
pub(in crate::modules::session) use same_content::SessionRowIndex;
