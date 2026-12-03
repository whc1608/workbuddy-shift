//! 主动迁移（issue #59）：把一条**本地**会话从源账号搬到目标账号，保留原 session id。
//!
//! # 与复制的差别
//!
//! 复制写一份新 id 的副本，源账号那份原地不动；迁移改的是**同一条会话行的归属**：
//! `sessions.user_id` 从源账号改成目标账号，于是源账号的列表里不再出现它，目标账号里
//! 以**原 id** 出现。同档迁移（源与目标是同一档位的两个账号）意味着两边共用同一个
//! `workbuddy.db` 与同一个 `projects/`，因此：
//!
//! - 正文文件路径、字节、消息数与源完全一致（**没有**写第二个文件，也没有改写 JSONL）；
//! - `session_usage` / `session_turn_interruptions` 以 `session_id` 为键，随会话一起
//!   归属目标账号，不需要搬（历史消耗跟着会话走，这是「迁移」与「复制」的语义差别）；
//! - `blobs/<2hex>/<sha256>` 附件按内容寻址且与账号无关，同样原地不动；
//! - 只有 `space_id` 必须换成**目标账号自己的**空间（源空间属于源账号），沿用复制侧
//!   的 `map_target_space_id`（路径优先 → 同名兜底 → 新建）。
//!
//! # 原子性
//!
//! 唯一会写客户端数据的动作是**一个** SQLite 事务（`IMMEDIATE`，`synchronous ≥ FULL`
//! 在写连接上确认）：`UPDATE sessions SET user_id = ?target ... WHERE id = ?cid AND
//! user_id = ?source`，受影响行数必须恰好 1。事务提交前后各有一个可识别阶段：
//!
//! ```text
//! begin_operation（allocating） → 整库备份 → mark_protected → 操作记录(Prepared)
//!   → 事务提交 → 操作记录(DbWritten) → 关联组改写(LinksCommitted) → Completed → 清理
//! ```
//!
//! 中断恢复（[`recover_migrate_operation`]）只看**实际归属**，不重放：
//! - 行仍归源账号 → 事务没提交，等于什么都没发生，把操作标成 `Abandoned`（回到迁移前）；
//! - 行已归目标账号 → 事务已提交，只补关联组改写与 `Completed`（幂等）。
//!
//! # 为什么迁移资格要逐条证明
//!
//! 迁移会**改变源账号的可见数据**（列表里少一条会话），是不可撤销的用户级操作，因此
//! 只有证据齐全才允许：同档、`sessions.transport = 'local'` 逐字可读、行仍归源账号、
//! 正文严格可读、空间不与他人共享、没有未完成的同源操作。任一项不满足就**禁用该项并
//! 给出原因码**，绝不静默跳过、也绝不"尽力而为"地迁移。

use super::plan::CopyContext;
use super::recovery::{abandon_operation_with, cleanup_finished_operation, RecoverOutcome};
use super::*;
use rusqlite::OptionalExtension;

/// 迁移资格判定的结果（预览与执行共用同一份判定，避免"预览说能迁、执行却拒绝"）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::modules::session) struct MigrationCheck {
    /// 是否允许迁移本次活动勾选的这一条会话。
    pub(in crate::modules::session) allowed: bool,
    /// 稳定原因码（前端按码决定文案与是否禁用；新增/改名视为契约变更）。
    pub(in crate::modules::session) code: &'static str,
    /// 给用户看的原因（允许时说明"将要做什么"，禁止时说明"为什么不能做"）。
    pub(in crate::modules::session) reason: String,
}

impl MigrationCheck {
    fn allow(code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            allowed: true,
            code,
            reason: reason.into(),
        }
    }

    pub(in crate::modules::session) fn deny(code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            allowed: false,
            code,
            reason: reason.into(),
        }
    }

    /// 报告里的 JSON 形状（`migration` 字段）。
    pub(in crate::modules::session) fn to_json(&self) -> Value {
        json!({
            "allowed": self.allowed,
            "reasonCode": self.code,
            "reason": self.reason,
        })
    }
}

/// 允许迁移的原因码：全部前置证据成立。
pub(in crate::modules::session) const MIGRATE_OK: &str = "ready";
/// 跨档迁移：两侧数据根不同，正文/附件无法"原地保留"，本轮不支持。
pub(in crate::modules::session) const MIGRATE_CROSS_VARIANT: &str = "cross_variant_unsupported";
/// 目标账号已经以同一 id 拥有该会话（重复迁移）。
pub(in crate::modules::session) const MIGRATE_ALREADY_MIGRATED: &str = "already_migrated";
/// 同 id 的行归第三个账号：归属不可证明，不允许改写。
pub(in crate::modules::session) const MIGRATE_OWNER_CONFLICT: &str = "owner_conflict";
/// 源行缺失 / 已删除：没有可迁移的对象。
pub(in crate::modules::session) const MIGRATE_SOURCE_ROW_MISSING: &str = "source_row_missing";
/// `sessions.transport` 列缺失：老库无法证明是本地会话。
pub(in crate::modules::session) const MIGRATE_TRANSPORT_COLUMN_MISSING: &str =
    "transport_column_missing";
/// `sessions.transport` 有值但不是 `local`（云端行 / 未知值）。
pub(in crate::modules::session) const MIGRATE_NOT_LOCAL: &str = "not_local";
/// 正文严格校验失败：迁移后目标账号会拿到一份读不出来的会话。
pub(in crate::modules::session) const MIGRATE_CONTENT_UNVERIFIABLE: &str = "content_unverifiable";
/// 正文文件不存在。
pub(in crate::modules::session) const MIGRATE_CONTENT_MISSING: &str = "content_missing";
/// 该会话所属空间仍被其它账号的会话使用（共享工作区）。
pub(in crate::modules::session) const MIGRATE_SHARED_WORKSPACE: &str = "shared_workspace";
/// 同源会话有未完成的写入：必须先恢复，不能叠加一层迁移。
pub(in crate::modules::session) const MIGRATE_PENDING_OPERATION: &str = "pending_operation";
/// 关联存储不可用（损坏/权限）：无法判定组内冲突。
pub(in crate::modules::session) const MIGRATE_STORE_UNAVAILABLE: &str = "store_unavailable";
/// Claw 工作区绑定账号渠道，不可迁移。
pub(in crate::modules::session) const MIGRATE_CLAW_WORKSPACE: &str = "claw_workspace";

/// `sessions.transport` 的探测结果：区分「没有这一列」与「有值但不是 local」。
enum TransportProbe {
    /// 该库没有 `transport` 列：无法证明本地属性（老库）。
    ColumnMissing,
    /// 列存在但没有值 / 空串。
    Empty,
    /// 列存在且有值（已去空白、转小写）。
    Value(String),
}

/// 读一条会话的 `transport` 列（不改变任何状态）。
fn transport_of(paths: &SessionPaths, cid: &str) -> TransportProbe {
    let Some(conn) = open_db(&paths.workbuddy_db(), true) else {
        // 打不开库等于拿不到证据：按"没有这一列"处理（禁用并给原因）。
        return TransportProbe::ColumnMissing;
    };
    if !table_exists(&conn, "sessions") || !column_exists(&conn, "sessions", "transport") {
        return TransportProbe::ColumnMissing;
    }
    match conn
        .query_row(
            "SELECT transport FROM sessions WHERE id = ?1",
            [cid],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
    {
        Ok(Some(Some(text))) => {
            let trimmed = text.trim().to_ascii_lowercase();
            if trimmed.is_empty() {
                TransportProbe::Empty
            } else {
                TransportProbe::Value(trimmed)
            }
        }
        // 行不存在或值为 NULL：没有可证明的值。
        _ => TransportProbe::Empty,
    }
}

/// 该会话所属空间是否仍被其它账号的会话使用（共享工作区）。
///
/// 真实库里每个账号有自己的 `spaces` 行，`spaces.user_id` 才是空间的所有者。迁移把
/// 会话改归属目标账号后，若它原来指向一个**别人**的空间，目标账号会拿到一条指向他人
/// 空间的会话（客户端按 space 过滤时会串到别人的项目里）。因此只要空间所有者不是源账号
/// 就拒绝迁移，交给用户自己在客户端里先整理项目归属。
///
/// 缺 `spaces` 表 / 缺列 / `space_id` 为空或 `-1`（客户端「已脱离项目」哨兵）时视为
/// "没有共享证据"，与复制侧 `map_target_space_id` 的口径一致。
fn space_shared_with_others(
    paths: &SessionPaths,
    row: &[(String, rusqlite::types::Value)],
    source_uid: &str,
) -> bool {
    let Some(space_id) = row_text(row, "space_id") else {
        return false;
    };
    if space_id.trim() == "-1" {
        return false;
    }
    let Some(conn) = open_db(&paths.workbuddy_db(), true) else {
        return false;
    };
    if !table_exists(&conn, "spaces") || !column_exists(&conn, "spaces", "user_id") {
        return false;
    }
    let owner: Option<String> = conn
        .query_row(
            "SELECT user_id FROM spaces WHERE id = ?1",
            [space_id.trim()],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .ok()
        .flatten()
        .flatten();
    // 空间行查不到（老库 / 已删空间）没有共享证据；查到就必须是源账号自己的。
    owner.is_some_and(|owner| owner != source_uid)
}

/// 迁移资格判定：预览与执行共用（任何一侧缺失证据都禁用，不猜）。
pub(in crate::modules::session) fn migration_check(
    context: &CopyContext,
    cid: &str,
) -> MigrationCheck {
    // 1) 跨档：两侧数据根不同，正文与附件无法"原地保留"，本轮明确不支持。
    if context.source_variant != context.variant {
        return MigrationCheck::deny(
            MIGRATE_CROSS_VARIANT,
            "迁移只支持同一档位内的账号（跨档请用复制）",
        );
    }
    // 2) 未完成的同源操作：先恢复，别在不确定的现场上再叠一层写入。
    if session_link::find_pending_operation(
        context.pending,
        context.source_uid,
        cid,
        context.target_uid,
    )
    .is_some()
    {
        return MigrationCheck::deny(
            MIGRATE_PENDING_OPERATION,
            "该会话上一次写入尚未完成，请先恢复后再迁移",
        );
    }
    // 3) 源行必须是源账号的、未删除的：归属由库决定，不接受前端传入。
    match session_row_owner(context.source_paths, cid) {
        None => {
            return MigrationCheck::deny(
                MIGRATE_SOURCE_ROW_MISSING,
                "找不到仍归源账号所有且未删除的会话记录",
            )
        }
        Some(owner) if owner == context.target_uid => {
            return MigrationCheck::deny(MIGRATE_ALREADY_MIGRATED, "该会话已经属于目标账号")
        }
        Some(owner) if owner == context.source_uid => {}
        Some(owner) => {
            return MigrationCheck::deny(
                MIGRATE_OWNER_CONFLICT,
                format!("该会话当前归属账号 {owner}，既不是源账号也不是目标账号"),
            )
        }
    }
    // 4) 正文必须严格可读：迁移不改写正文，读不出来就不是一条可用会话。
    let Some(body) = find_project_jsonl(context.source_paths, cid) else {
        return MigrationCheck::deny(MIGRATE_CONTENT_MISSING, "会话正文文件不存在，无法迁移");
    };
    if !matches!(
        session_link::read_content_snapshot(&body, cid),
        ContentState::Ready(_)
    ) {
        return MigrationCheck::deny(
            MIGRATE_CONTENT_UNVERIFIABLE,
            "会话正文无法严格校验通过，迁移后目标账号仍然读不出来",
        );
    }
    // 5) 本地属性必须逐字可证明：`transport` 列存在且值为 `local`。
    match transport_of(context.source_paths, cid) {
        TransportProbe::ColumnMissing => {
            return MigrationCheck::deny(
                MIGRATE_TRANSPORT_COLUMN_MISSING,
                "这个会话库没有会话来源字段，无法证明是本地会话",
            )
        }
        TransportProbe::Empty => {
            return MigrationCheck::deny(
                MIGRATE_NOT_LOCAL,
                "会话的来源字段为空，无法证明是本地会话",
            )
        }
        TransportProbe::Value(value) if value == "local" => {}
        TransportProbe::Value(value) => {
            return MigrationCheck::deny(
                MIGRATE_NOT_LOCAL,
                format!("该会话不是本地会话（transport = {value}），不能迁移"),
            )
        }
    }
    // 6) 空间不能被其它账号共享（源行读到之后判定）。
    let Some(conn) = open_db(&context.source_paths.workbuddy_db(), true) else {
        return MigrationCheck::deny(MIGRATE_STORE_UNAVAILABLE, "会话数据无法读取，暂不能迁移");
    };
    let Ok(row) = read_source_session_row(&conn, cid, context.source_uid) else {
        return MigrationCheck::deny(MIGRATE_SOURCE_ROW_MISSING, "会话记录无法读取，暂不能迁移");
    };
    let Some(row) = row else {
        return MigrationCheck::deny(MIGRATE_SOURCE_ROW_MISSING, "找不到仍归源账号所有的会话记录");
    };
    if row_text(&row, "cwd").is_some_and(|cwd| is_claw_workspace(&cwd)) {
        return MigrationCheck::deny(
            MIGRATE_CLAW_WORKSPACE,
            "Claw 工作区绑定账号渠道，不支持迁移",
        );
    }
    if space_shared_with_others(context.source_paths, &row, context.source_uid) {
        return MigrationCheck::deny(
            MIGRATE_SHARED_WORKSPACE,
            "该会话所在的共享工作区里仍有其它账号的会话，请先在客户端里拆开",
        );
    }
    // 7) 关联存储必须可用，且目标账号不能已经以同一 id 挂在别的组里。
    match session_link::load_store(context.paths) {
        StoreState::Unavailable(reason) => {
            return MigrationCheck::deny(MIGRATE_STORE_UNAVAILABLE, format!("{reason}；暂不能迁移"))
        }
        StoreState::Ready(store) => {
            if let Some(group) = session_link::find_group_for_identity(
                &store,
                context.variant,
                context.target_uid,
                cid,
            ) {
                // 目标账号已经有这条会话（同一身份只属于一个组）。
                let _ = group;
                return MigrationCheck::deny(
                    MIGRATE_ALREADY_MIGRATED,
                    "目标账号已经关联了这条会话，无需迁移",
                );
            }
        }
        StoreState::Missing => {}
    }
    MigrationCheck::allow(MIGRATE_OK, "迁移后源账号不再显示该会话")
}

/// 迁移的执行检查点：生产路径从不使用（恒为 `Ok`），单测用它精确模拟"某一步之后中断"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::session) enum MigrateStep {
    /// 操作记录已落盘（`Prepared`），数据库事务尚未提交。
    AfterOperationSaved,
    /// 数据库事务已提交（`DbWritten`），关联组改写尚未提交。
    AfterDbCommit,
}

/// 迁移一条会话（生产入口：不注入任何中断）。
pub(in crate::modules::session) fn migrate_one_session(
    context: &CopyContext,
    cid: &str,
) -> Result<CopyOutcome, String> {
    migrate_inner(context, cid, |_| Ok(()))
}

/// 迁移的可注入实现：`interrupt` 在检查点被调用，返回 `Err` 即模拟中断。
pub(in crate::modules::session) fn migrate_inner(
    context: &CopyContext,
    cid: &str,
    interrupt: impl Fn(MigrateStep) -> Result<(), String>,
) -> Result<CopyOutcome, String> {
    let paths = context.paths;
    // 执行前重算资格：预览与提交之间可能已经变化（行被删、正文被改写、别人先迁移了）。
    let check = migration_check(context, cid);
    if !check.allowed {
        return Err(format!("{}（{}）", check.reason, check.code));
    }
    let Some(source_path) = find_project_jsonl(context.source_paths, cid) else {
        return Err("会话正文文件不存在，未迁移".to_string());
    };
    let ContentState::Ready(snapshot) = session_link::read_content_snapshot(&source_path, cid)
    else {
        return Err("会话正文无法严格校验通过，未迁移".to_string());
    };
    // 关联组先解析：迁移把所有写入收在「一条会话 + 一个组」上。
    let resolution = resolve_target(context, cid)?;
    let group_id = resolution
        .group_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    // 维护记录（allocating）先于任何备份与业务写入：中断后恢复/补清理才有依据。
    // 目标 id 与源 id **相同**：迁移不改 id，占用的仍是同一条会话行。
    let mut lifecycle = session_backup::begin_operation(
        paths,
        context.variant,
        OPERATION_KIND_MIGRATE,
        Some(cid.to_string()),
        None,
    )?;
    let backup_dir =
        session_backup::transaction_dir(paths, context.variant, &lifecycle.operation_id)?;
    let backup = match backup_workbuddy_db(paths, &backup_dir) {
        Ok(backup) => backup,
        Err(error) => {
            // 契约保证 protected 之前不发生业务写入，可安全回收残留。
            session_backup::reclaim_unwritten(paths, context.variant, &mut lifecycle, &error);
            return Err(error);
        }
    };
    session_backup::mark_protected(paths, &mut lifecycle)?;
    ensure_link_store_ready(paths)?;

    let mut operation = Operation {
        version: OPERATION_VERSION,
        operation_id: lifecycle.operation_id.clone(),
        kind: OPERATION_KIND_MIGRATE.to_string(),
        variant: context.variant,
        // 迁移只支持同档，`source_variant` 恒为 None（与旧记录逐字兼容）。
        source_variant: None,
        group_id: group_id.clone(),
        source: OperationMember {
            account_id: context.source_account_id.clone(),
            uid: context.source_uid.to_string(),
            session_id: cid.to_string(),
        },
        target: OperationMember {
            account_id: context.target_account_id.clone(),
            uid: context.target_uid.to_string(),
            // 迁移保留原 id：目标成员指向同一条会话。
            session_id: cid.to_string(),
        },
        // 迁移不改写正文，期望摘要就是源正文摘要（恢复时据此核验"这条会话没被改写"）。
        expected_content_digest: snapshot.normalized.total_digest.clone(),
        expected_record_count: snapshot.normalized.record_count,
        phase: OpPhase::Prepared,
        backup: Some(backup.to_string_lossy().to_string()),
        lifecycle_version: Some(OPERATION_LIFECYCLE_VERSION),
        cleanup_state: None,
        last_error: None,
        aux_skipped: false,
        dropped_lines: Vec::new(),
        created_at: now_ms(),
        updated_at: now_ms(),
    };
    session_link::save_operation(paths, &operation)?;
    interrupt(MigrateStep::AfterOperationSaved)?;

    // 唯一的业务写入：一个事务内改归属 + 换空间。
    if let Err(error) = reassign_session_row(context, cid, &operation) {
        fail_operation(paths, &mut operation, &error);
        return Err(error);
    }
    advance_operation(paths, &mut operation, OpPhase::DbWritten)?;
    interrupt(MigrateStep::AfterDbCommit)?;

    // 关联组改写：源成员显式 supersede，目标成员 active（同一条 session id）。
    let group_id = commit_migrated_links(paths, context.variant, &operation)?;
    operation.group_id = group_id;
    advance_operation(paths, &mut operation, OpPhase::LinksCommitted)?;
    advance_operation(paths, &mut operation, OpPhase::Completed)?;
    let _ = session_link::prune_operations(
        paths,
        context.variant,
        session_link::KEEP_COMPLETED_OPERATIONS,
    );
    let cleanup = finish_backup_cleanup(paths, context.variant, &mut lifecycle);
    let (backup, cleanup_state, cleanup_error) = report_cleanup(&cleanup, &backup_dir);
    Ok(CopyOutcome::Migrated {
        session_id: cid.to_string(),
        group_id: operation.group_id,
        backup,
        cleanup_state: cleanup_state.to_string(),
        cleanup_error,
    })
}

/// 把会话行的归属从源账号改成目标账号（**一个事务**，受影响行数必须恰好 1）。
///
/// 只改归属相关的列：`user_id`、`space_id`（换成目标账号自己的空间）、`project_id`
/// （跨账号外键一定悬空）、`updated_at`（迁移是用户此刻的动作，客户端按它排序）。
/// 正文、`created_at`、`last_activity_at`、`status` 一律保持原值——迁移不是"新产生一条
/// 会话"，把它刷成刚创建会让用户在列表里认不出来。
fn reassign_session_row(
    context: &CopyContext,
    cid: &str,
    operation: &Operation,
) -> Result<(), String> {
    let db = context.paths.workbuddy_db();
    if !db.is_file() {
        return Err("会话数据不存在，未迁移".to_string());
    }
    let Some(mut conn) = open_db(&db, false) else {
        return Err("会话数据无法打开".to_string());
    };
    if !table_exists(&conn, "sessions") {
        return Err("会话数据缺少数据表，未迁移".to_string());
    }
    session_backup::ensure_full_synchronous(&conn)?;
    // IMMEDIATE：本事务先 SELECT 再写，直接取写锁可避免升级锁时与客户端写撞成 BUSY。
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| format!("会话归属保存失败：{error}"))?;
    let source_row = read_source_session_row(&tx, cid, &operation.source.uid)?
        .ok_or_else(|| "找不到仍归源账号所有的会话记录，未迁移".to_string())?;
    // 空间映射会按需为目标账号建一条同构 space 行；与归属改写同一事务，失败一起回滚。
    let (mapped_space_id, _space_note) = if column_exists(&tx, "sessions", "space_id") {
        let cwd = row_text(&source_row, "cwd").unwrap_or_default();
        map_target_space_id(
            &tx,
            context.source_paths,
            context.paths,
            true,
            &source_row,
            &operation.target.uid,
            &cwd,
        )?
    } else {
        (None, None)
    };
    let now = now_ms();
    // 列存在性逐个判定：老库可能没有 `project_id` / `space_id`，缺列时不拼进 SQL。
    let mut assignments: Vec<&str> = vec!["user_id = ?2"];
    if column_exists(&tx, "sessions", "space_id") {
        assignments.push("space_id = ?3");
    }
    if column_exists(&tx, "sessions", "project_id") {
        assignments.push("project_id = NULL");
    }
    if column_exists(&tx, "sessions", "updated_at") {
        assignments.push("updated_at = ?4");
    }
    let sql = format!(
        "UPDATE sessions SET {} WHERE id = ?1 AND user_id = ?5",
        assignments.join(", ")
    );
    let changed = tx
        .execute(
            &sql,
            rusqlite::params![
                cid,
                operation.target.uid,
                mapped_space_id,
                now,
                operation.source.uid
            ],
        )
        .map_err(|error| format!("会话归属保存失败：{error}"))?;
    if changed != 1 {
        // 迁移不能"批量"：受影响行数不是 1 说明现场与判定不一致，整体回滚。
        return Err(format!(
            "会话归属保存失败：期望更新 1 行，实际 {changed} 行，已回滚"
        ));
    }
    tx.commit()
        .map_err(|error| format!("会话归属保存失败：{error}"))?;
    // 写后校验：目标账号必须能读到这条会话，且源账号不再能读到。
    match session_row_owner(context.paths, cid) {
        Some(owner) if owner == operation.target.uid => Ok(()),
        Some(owner) => Err(format!(
            "会话归属校验失败：期望 {}，实际 {owner}",
            operation.target.uid
        )),
        None => Err("会话归属保存后不可见，未按成功处理".to_string()),
    }
}

/// 迁移后的关联组改写：源成员显式 `Superseded`，目标成员 `Active`（同一条 session id）。
///
/// 为什么不复用 `commit_links`：那个入口面向"新写一份副本"，会为成员对写基线，而迁移
/// 的两侧**是同一个正文**、且源账号已经不再拥有会话，写配对基线只会留下一条指向失效
/// 成员的记录。这里只改成员状态，不写基线（配对基线的清理由 `repair_session_links`
/// 的既有规则负责）。
pub(in crate::modules::session) fn commit_migrated_links(
    paths: &SessionPaths,
    variant: WbVariant,
    operation: &Operation,
) -> Result<String, String> {
    let group_id = operation.group_id.clone();
    let source = operation.source.clone();
    let target = operation.target.clone();
    let group_id_out = group_id.clone();
    session_link::with_link_store_write(paths, move |store| {
        let index = match store.groups.iter().position(|group| group.id == group_id) {
            Some(index) => index,
            None => {
                store.groups.push(LinkGroup {
                    id: group_id.clone(),
                    variant,
                    created_at: now_ms(),
                    members: Vec::new(),
                    pair_bases: Vec::new(),
                });
                store.groups.len() - 1
            }
        };
        let group = &mut store.groups[index];
        // 源账号的那个成员不再指向自己的会话：显式 supersede，保留记录不复活。
        if let Some(member) = session_link::find_member(group, &source.uid, &source.session_id) {
            let member_id = member.member_id.clone();
            session_link::set_member_state(group, &member_id, MemberState::Superseded);
        }
        match session_link::find_member(group, &target.uid, &target.session_id) {
            Some(member) => {
                let member_id = member.member_id.clone();
                session_link::set_member_state(group, &member_id, MemberState::Active);
            }
            None => session_link::add_active_member(
                group,
                LinkMember {
                    member_id: uuid::Uuid::new_v4().to_string(),
                    account_id: target.account_id.clone(),
                    uid: target.uid.clone(),
                    session_id: target.session_id.clone(),
                    variant: Some(variant),
                    state: MemberState::Active,
                    linked_at: now_ms(),
                    last_synced_at: None,
                },
            ),
        }
        Ok(group_id_out)
    })
}

/// 恢复一次被中断的迁移：只看会话行的**实际归属**，不重放已提交的写入。
///
/// - 仍归源账号 → 事务没提交，现场等于迁移前：操作标成 `Abandoned`（可安全回收备份）；
/// - 已归目标账号 → 事务已提交：只补关联组改写与收尾阶段（幂等）；
/// - 归第三个账号 / 行消失 → 现场不可解释，上报 `needsRecovery`，不猜。
pub(in crate::modules::session) fn recover_migrate_operation(
    paths: &SessionPaths,
    variant: WbVariant,
    mut operation: Operation,
) -> RecoverOutcome {
    let operation_id = operation.operation_id.clone();
    let cid = operation.target.session_id.clone();
    let needs = |reason: String| RecoverOutcome::NeedsRecovery {
        id: operation_id.clone(),
        reason,
        // 迁移的现场要么回滚干净、要么可补齐；不可解释时需要人工处理，不阻断其它操作的重试。
        retryable: false,
    };
    match session_row_owner(paths, &cid) {
        Some(owner) if owner == operation.source.uid => {
            // 事务未提交：什么都没变，回到迁移前状态。
            abandon_operation_with(
                paths,
                &mut operation,
                "迁移未生效（会话仍归源账号所有），已回到迁移前状态",
            );
            cleanup_finished_operation(paths, variant, &operation);
            RecoverOutcome::Abandoned(operation_id)
        }
        Some(owner) if owner == operation.target.uid => {
            if operation.phase < OpPhase::LinksCommitted {
                match commit_migrated_links(paths, variant, &operation) {
                    Ok(group_id) => operation.group_id = group_id,
                    Err(error) => {
                        fail_operation(paths, &mut operation, &error);
                        return RecoverOutcome::NeedsRecovery {
                            id: operation_id,
                            reason: error,
                            retryable: true,
                        };
                    }
                }
            }
            if let Err(error) = advance_operation(paths, &mut operation, OpPhase::LinksCommitted) {
                return RecoverOutcome::NeedsRecovery {
                    id: operation_id,
                    reason: error,
                    retryable: true,
                };
            }
            if let Err(error) = advance_operation(paths, &mut operation, OpPhase::Completed) {
                return RecoverOutcome::NeedsRecovery {
                    id: operation_id,
                    reason: error,
                    retryable: true,
                };
            }
            cleanup_finished_operation(paths, variant, &operation);
            RecoverOutcome::Recovered(operation_id)
        }
        Some(owner) => needs(format!(
            "会话归属既不是源账号也不是目标账号（实际 {owner}），已停止恢复，请手动处理"
        )),
        None => needs("找不到这条会话的记录（可能已被删除），已停止恢复，请手动处理".to_string()),
    }
}
