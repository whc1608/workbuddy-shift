//! 认领后补齐归档（issue #61，方案 2）。
//!
//! # 场景
//!
//! 两边正文相同、同目录同标题、**从未建立关联**；来源已 `archived`、目标停在 `completed`。
//! 切号时的复制会走「内容级去重」（`copy/same_content.rs`）把目标那份既有会话**认领**进组，
//! 但认领只写工具侧的关联主表与基线，不碰客户端 `sessions.status`——于是用户切完号还得去
//! 官方客户端再手动归档一次。
//!
//! # 边界（方案 2 的取舍）
//!
//! 认领本身仍然**只写工具关联**：这是既有设计，也是唯一不会在用户没预期时改动目标会话
//! 状态的形态。补齐归档是一个**独立的、本次可取消的选项**：
//!
//! - 只在切号确认页勾选时执行（默认不勾选；既有偏好只决定预勾选状态）；
//! - 只对「获授权 + **确为本次新认领**」的会话对生效（`ClaimSource::ClaimedNow`）：
//!   原本已关联的组有自己的归档状态，切号顺手改掉它是越权；
//! - 只在复制锁释放之后、写回登录态与重启之前执行（见 `switch/execute.rs` 的调用点）。
//!
//! # 为什么不自己写 UPDATE
//!
//! 归档写入沿用 `StatusOnly` 既有链路（`sync/plan.rs` + `exec/`）：写前复核（目标状态重新
//! 读一次，不用旧快照）、事务内条件更新（只在该行仍是预期状态时更新）、备份与恢复清单。
//! 这里只负责**生成一份新的预览凭据**（预览 → 执行前复核是这套链路的既有契约），
//! 因此不能拿用户之前在弹窗里看到的凭据复用：那是预览时刻的快照，而认领发生在它之后。

use super::copy::ClaimSource;
use super::run::sync_sessions_for_switch_at;
use super::sync::*;
use super::*;

// 回执装配（前端契约 `SessionArchiveReport`）与认领判定改动原因不同，分文件维护。
mod report;
use report::ArchiveReport;

/// 本次切号「新认领」的一对会话（源会话 id → 目标会话 id + 所属组）。
///
/// 从复制报告的 `alreadyLinked[].claim == "claimedNow"` 里解析出来：报告本身是宿主的
/// 返回值，不新增持久化字段（这是方案 2 明确不做的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedSessionPair {
    pub group_id: String,
    pub source_session_id: String,
    pub target_session_id: String,
}

impl ClaimedSessionPair {
    /// 去重与报告归并用的身份键：一对会话只处理一次。
    fn key(&self) -> (&str, &str, &str) {
        (
            self.group_id.as_str(),
            self.source_session_id.as_str(),
            self.target_session_id.as_str(),
        )
    }
}

/// 从复制报告里挑出**本次新认领**的会话对（幂等：同一对只出现一次，保持报告顺序）。
///
/// 报告形状见 `copy/plan.rs`：`alreadyLinked: [{id, sessionId, groupId, claim}]`。
/// 缺字段的老报告（没有 `claim`）一律当作 `existing`——不能把「没说」当成「本次认领」，
/// 否则旧后端/旧结果会静默改动用户本来就有的关联组。
pub fn claimed_pairs_from_report(report: &Value) -> Vec<ClaimedSessionPair> {
    let Some(items) = report.get("alreadyLinked").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut pairs: Vec<ClaimedSessionPair> = Vec::new();
    for item in items {
        if item.get("claim").and_then(Value::as_str) != Some(ClaimSource::ClaimedNow.as_str()) {
            continue;
        }
        let (Some(group_id), Some(source), Some(target)) = (
            nonempty(item.get("groupId")),
            nonempty(item.get("id")),
            nonempty(item.get("sessionId")),
        ) else {
            continue;
        };
        let pair = ClaimedSessionPair {
            group_id,
            source_session_id: source,
            target_session_id: target,
        };
        if pairs.iter().any(|known| known.key() == pair.key()) {
            continue;
        }
        pairs.push(pair);
    }
    pairs
}

/// 取非空字符串字段（空白也算缺失：不能让空白 id 进组查找）。
fn nonempty(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// 为本次新认领的会话对补齐归档状态，返回回执报告。
///
/// 报告字段（全部恒存在，空数组表示没有对应项）：
/// - `attempted`：本次真正进入归档链路的会话对数；
/// - `archived`：已归档（`noop: true` 表示目标本来就已经是 `archived`，未重复写入）；
/// - `pending`：待同步——来源侧还没归档，等用户归档后再同步即可补齐；
/// - `skipped`：跳过并给出原因（目标状态不在终态白名单、缺列、行缺失、正文不可验证等）；
/// - `errors`：链路级失败（与 `sessionSync` 的同名字段同形）。
///
/// 调用方需保证 App 已停止写入：内部委托 [`sync_sessions_for_switch_at`]，由它取档位操作锁
/// 并在锁后复查。任一前置条件不满足返回 `Err`（不写入、不假装成功）。
pub fn archive_claimed_sessions(
    target_acc: &Value,
    pairs: &[ClaimedSessionPair],
) -> Result<Value, String> {
    let variant = account::variant_of(target_acc);
    let paths = SessionPaths::for_variant(variant);
    archive_claimed_sessions_at(
        &paths,
        variant,
        target_acc,
        pairs,
        process::is_workbuddy_running,
        || {},
    )
}

/// [`archive_claimed_sessions`] 的可注入版本：路径、「App 是否运行」探针与
/// **计划与写入之间的钩子**都由调用方传入。
///
/// 生产路径传空钩子；单测借 `between_plan_and_write` 在「凭据已生成、写前复核还没跑」
/// 这一瞬间改动目标状态，才能复现本来只能靠真实竞态撞上的时序（写前复核必须拦住它，
/// 而不是用旧快照把目标写坏）。
pub(super) fn archive_claimed_sessions_at(
    paths: &SessionPaths,
    variant: WbVariant,
    target_acc: &Value,
    pairs: &[ClaimedSessionPair],
    is_app_running: impl Fn(WbVariant) -> bool,
    between_plan_and_write: impl FnOnce(),
) -> Result<Value, String> {
    let mut report = ArchiveReport::default();
    // 幂等的第一层：同一对只处理一次（报告里被重复列出也不产生第二次写入）。
    let mut unique: Vec<&ClaimedSessionPair> = Vec::new();
    for pair in pairs {
        if !unique.iter().any(|known| known.key() == pair.key()) {
            unique.push(pair);
        }
    }
    if unique.is_empty() {
        return Ok(report.into_json());
    }
    // 能力探测与复制/同步同口径：国际版数据根不同构时不支持，逐项记原因而不是整次失败
    // （归档是补齐动作，不能因为它失败而阻断切号）。
    if variant == WbVariant::Ai && !session_copy_supported_at(&paths.data_root) {
        for pair in unique {
            report.skip(
                pair,
                format!("{SESSION_SYNC_UNSUPPORTED}（档位 {}）", variant.as_str()),
            );
        }
        return Ok(report.into_json());
    }
    let target_uid = account_uid(target_acc);
    if target_uid.is_empty() {
        return Err("目标账号缺少 uid，无法补齐归档".to_string());
    }
    // 源身份取登录态：本函数在写回认证之前调用，登录态仍是来源账号。
    let source_uid = current_user_uid_at(&paths.auth_file)
        .ok_or_else(|| "未读取到本机登录态，无法补齐归档".to_string())?;
    if source_uid == target_uid {
        // 同账号不是可执行的归档场景，也没有可对齐的两份副本。
        for pair in unique {
            report.skip(pair, "当前账号与目标账号相同，无需补齐归档".to_string());
        }
        return Ok(report.into_json());
    }
    let (store, store_unavailable) = match session_link::load_store(paths) {
        StoreState::Ready(store) => (Some(store), None),
        StoreState::Missing => (None, None),
        StoreState::Unavailable(reason) => (None, Some(reason)),
    };
    if let Some(reason) = store_unavailable {
        for pair in unique {
            report.skip(pair, reason.clone());
        }
        return Ok(report.into_json());
    }

    let mut selections: Vec<SyncSelection> = Vec::new();
    let mut planned: Vec<ClaimedSessionPair> = Vec::new();
    for pair in unique {
        match plan_claimed_archive(paths, store.as_ref(), &source_uid, &target_uid, pair) {
            Ok(ClaimedPlan::Archive(selection)) => {
                report.attempted += 1;
                planned.push(pair.clone());
                selections.push(selection);
            }
            Ok(ClaimedPlan::AlreadyArchived) => report.archive(pair, true),
            Ok(ClaimedPlan::Pending(reason)) => report.pending(pair, reason),
            Ok(ClaimedPlan::Skipped(reason)) => report.skip(pair, reason),
            Err(error) => report.error(pair, error),
        }
    }
    if selections.is_empty() {
        return Ok(report.into_json());
    }

    // 复用既有同步链路：档位锁 → 恢复 → 写前复核（重新读目标状态）→ 条件更新 → 备份。
    // 钩子只插在「凭据已生成、还没进写入链路」之间，让单测能复现执行中状态变化的时序。
    between_plan_and_write();
    let sync_report =
        sync_sessions_for_switch_at(paths, variant, target_acc, &selections, is_app_running)?;
    // 回执归并按「取走即消耗」：同一组最多对应一条选择项，若真出现两条也各自只认领一次
    // 报告项，绝不把两条结果都记到同一对上（那样另一对就从回执里消失了）。
    let mut pending_pairs: Vec<Option<ClaimedSessionPair>> =
        planned.into_iter().map(Some).collect();
    let mut take_pair = |group_id: &str| -> Option<ClaimedSessionPair> {
        let slot = pending_pairs
            .iter_mut()
            .find(|slot| slot.as_ref().is_some_and(|pair| pair.group_id == group_id))?;
        slot.take()
    };
    for item in sync_report
        .get("synced")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item
            .get("groupId")
            .and_then(Value::as_str)
            .and_then(&mut take_pair)
        {
            Some(pair) => report.archive(&pair, false),
            None => report.error(
                &ClaimedSessionPair::anonymous(),
                "归档结果缺少组标识".to_string(),
            ),
        }
    }
    for item in sync_report
        .get("skipped")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let message = item
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("归档未执行")
            .to_string();
        match item
            .get("groupId")
            .and_then(Value::as_str)
            .and_then(&mut take_pair)
        {
            Some(pair) => report.skip(&pair, message),
            None => report.error(&ClaimedSessionPair::anonymous(), message),
        }
    }
    for item in sync_report
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let message = item
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("归档未执行")
            .to_string();
        match item
            .get("groupId")
            .and_then(Value::as_str)
            .and_then(&mut take_pair)
        {
            Some(pair) => report.error(&pair, message),
            None => report.error(&ClaimedSessionPair::anonymous(), message),
        }
    }
    // 未完成写入/临时备份与 `sessionSync` 同口径透出：归档失败留下的中间产物必须让用户看到。
    if sync_report.get("needsRecovery").and_then(Value::as_bool) == Some(true) {
        report.needs_recovery = true;
    }
    if let Some(files) = sync_report.get("temporaryFiles") {
        report.temporary_files = files.clone();
    }
    Ok(report.into_json())
}

/// 单对会话的计划结果：要么给出可执行的选择项，要么给出不执行的原因。
enum ClaimedPlan {
    /// 生成好新的预览凭据，可进入写前复核。
    Archive(SyncSelection),
    /// 目标已经是 `archived`：不重复归档（幂等）。
    AlreadyArchived,
    /// 待同步：来源侧还没归档，等它归档后再同步即可。
    Pending(String),
    /// 跳过并给出原因。
    Skipped(String),
}

/// 逐项校验一对「本次新认领」的会话，通过时生成 `StatusOnly` 预览凭据。
///
/// 校验顺序与 `sync/preview.rs` 一致：组与成员 → 会话行状态（归档资格）→ 正文可验证性 →
/// 判定是否允许只归档。任一不满足都给出可读原因，绝不猜测执行。
fn plan_claimed_archive(
    paths: &SessionPaths,
    store: Option<&session_link::LinkStore>,
    source_uid: &str,
    target_uid: &str,
    pair: &ClaimedSessionPair,
) -> Result<ClaimedPlan, String> {
    let Some(store) = store else {
        return Ok(ClaimedPlan::Skipped(
            "同步记录不存在或不可用，无法补齐归档".to_string(),
        ));
    };
    let Some(group) = store.groups.iter().find(|group| group.id == pair.group_id) else {
        return Ok(ClaimedPlan::Skipped(
            "会话的关联关系已不存在，无法补齐归档".to_string(),
        ));
    };
    let (Some(source_member), Some(target_member)) = (
        session_link::active_member_for(group, source_uid),
        session_link::active_member_for(group, target_uid),
    ) else {
        return Ok(ClaimedPlan::Skipped(
            "对应的会话已失效，无法补齐归档".to_string(),
        ));
    };
    // 认领记录必须与组内当前有效成员逐字对上：对不上说明这一对已经不是本次认领的那一份。
    if source_member.session_id != pair.source_session_id
        || target_member.session_id != pair.target_session_id
    {
        return Ok(ClaimedPlan::Skipped(
            "认领记录与关联成员不一致，已跳过补齐归档".to_string(),
        ));
    }
    if !member_row_owned_by(paths, source_member) || !member_row_owned_by(paths, target_member) {
        return Ok(ClaimedPlan::Skipped(
            "会话记录缺失或归属异常，无法补齐归档".to_string(),
        ));
    }
    let source_status = read_member_status(paths, &source_member.session_id)?;
    let target_status = read_member_status(paths, &target_member.session_id)?;
    // 幂等：目标已经是归档态时什么都不做（不再生成凭据、不再写库）。
    // 比较走 `status_matches`（`trim` + 大小写不敏感）：库里的归档值可能是客户端/默认值
    // 写下的 `Archived`，按字面量比较会漏判，于是同一次认领会被重复归档一遍。
    if matches!(&target_status, SessionStatus::Present(Some(status))
        if status_matches(status, &[SESSION_STATUS_ARCHIVED]))
    {
        return Ok(ClaimedPlan::AlreadyArchived);
    }
    match archive_blocker(&source_status, &target_status) {
        ArchiveBlocker::Qualified => {}
        ArchiveBlocker::Pending(reason) => return Ok(ClaimedPlan::Pending(reason)),
        ArchiveBlocker::Blocked(reason) => return Ok(ClaimedPlan::Skipped(reason)),
    }
    // 只归档不是正文操作，但仍要求两边正文可验证且判定允许只归档（Identical/Ahead）：
    // 否则说明这一对已经分叉，用户该单独处理，而不是被顺手归档。
    let mask = session_link::GroupMask::of(group);
    let source_content = member_content_state_masking(paths, &source_member.session_id, mask.ids());
    let target_content = member_content_state_masking(paths, &target_member.session_id, mask.ids());
    let baseline = session_link::load_pair_baseline(
        paths,
        group,
        &source_member.member_id,
        &target_member.member_id,
    );
    let decision = session_link::decide_sync(&source_content, &target_content, &baseline);
    if !matches!(
        decision.verdict,
        SyncVerdict::Identical | SyncVerdict::Ahead
    ) {
        return Ok(ClaimedPlan::Skipped(format!(
            "该组判定为 {}，暂不能只归档（{}）",
            decision.verdict.as_str(),
            decision.reason
        )));
    }
    let archive = preview_archive_state(
        paths,
        &source_member.session_id,
        paths,
        &target_member.session_id,
    );
    let binding = live_preview_binding(PreviewInput {
        group,
        source: Side {
            member: source_member,
            content: &source_content,
        },
        target: Side {
            member: target_member,
            content: &target_content,
        },
        baseline: &baseline,
        verdict: decision.verdict,
        archive: &archive,
    });
    match session_link::save_preview_token(paths, binding) {
        Ok(preview_token) => Ok(ClaimedPlan::Archive(SyncSelection {
            group_id: pair.group_id.clone(),
            preview_token,
            mode: SyncMode::StatusOnly,
        })),
        Err(error) => Ok(ClaimedPlan::Skipped(format!("检查结果无法保存：{error}"))),
    }
}

/// 归档资格不成立的原因分类。
enum ArchiveBlocker {
    /// 可以补齐归档。
    Qualified,
    /// 待同步：来源侧还没归档（不是错误，等用户归档后再同步）。
    Pending(String),
    /// 跳过：目标侧状态不允许，或状态读不出来。
    Blocked(String),
}

/// 按既有口径判断能否把来源的归档状态补齐到目标，并给出人话原因。
///
/// 口径只有一份：[`archive_qualifies`]（来源 `archived` + 目标在
/// [`ARCHIVE_TARGET_TERMINAL_STATUSES`]）。这里只负责把「为什么不行」拆成
/// 「等来源归档」与「目标不允许」两类，便于回执分别计数。
///
/// 两处状态比较都必须与 [`archive_qualifies`] 同口径（`status_matches`：`trim` + 大小写
/// 不敏感）——只改一边会让「预览说能归档、认领说不能」这种自相矛盾的回执出现。
fn archive_blocker(source: &SessionStatus, target: &SessionStatus) -> ArchiveBlocker {
    match source {
        SessionStatus::Present(Some(status))
            if status_matches(status, &[SESSION_STATUS_ARCHIVED]) => {}
        SessionStatus::Present(Some(status)) => {
            return ArchiveBlocker::Pending(format!(
                "来源会话状态为 {status}，尚未归档；归档后再同步即可补齐"
            ))
        }
        SessionStatus::Present(None) => {
            return ArchiveBlocker::Pending("来源会话没有归档状态，暂无法补齐".to_string())
        }
        SessionStatus::Unsupported => {
            return ArchiveBlocker::Pending("会话数据缺少状态列，无法判断归档状态".to_string())
        }
        SessionStatus::Absent => {
            return ArchiveBlocker::Pending("来源会话记录缺失，暂无法补齐".to_string())
        }
    }
    match target {
        SessionStatus::Present(Some(status))
            if status_matches(status, &ARCHIVE_TARGET_TERMINAL_STATUSES) =>
        {
            ArchiveBlocker::Qualified
        }
        SessionStatus::Present(Some(status)) => {
            ArchiveBlocker::Blocked(format!("目标会话状态为 {status}，不在可归档的终态白名单内"))
        }
        SessionStatus::Present(None) => {
            ArchiveBlocker::Blocked("目标会话没有归档状态（NULL），已跳过".to_string())
        }
        SessionStatus::Unsupported => {
            ArchiveBlocker::Blocked("会话数据缺少状态列，无法补齐归档".to_string())
        }
        SessionStatus::Absent => {
            ArchiveBlocker::Blocked("目标会话记录缺失，无法补齐归档".to_string())
        }
    }
}
