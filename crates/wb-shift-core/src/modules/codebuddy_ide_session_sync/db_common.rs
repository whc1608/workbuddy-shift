//! 新版会话库（`~/.codebuddy/codebuddy.db` + `projects/*.jsonl`）关联能力的**公共小工具**。
//!
//! 由 `db_store`（预览）、`db_register`（登记）、`db_sync`（增量同步）三个子模块共用：判定、
//! 正文读取与凭据绑定只有一份实现，避免三处各写一遍导致口径漂移。

use serde_json::{json, Value};

use crate::modules::account;
use crate::modules::codebuddy_ide_session;
use crate::modules::session_link::{
    self, ContentState, LinkGroup, LinkMember, PreviewBinding, PreviewMemberBinding, SyncMode,
    SyncVerdict,
};

/// 该判定允许的写入模式。
///
/// 与插件侧 `SyncVerdict::available_modes` 的差别只有一处：分叉（`Diverge`）在关联会话里**可以**
/// 显式覆盖（用户勾「覆盖目标」），因此这里把 `Overwrite` 一并放行；`Ahead` 只允许整组统一的
/// `UnifyOverwrite`，由调用方的模式校验拦住普通覆盖。
pub(super) fn modes_of(verdict: SyncVerdict) -> Vec<&'static str> {
    match verdict {
        SyncVerdict::FastForward => vec![SyncMode::FastForward.as_str()],
        SyncVerdict::Diverge => vec![SyncMode::Overwrite.as_str()],
        SyncVerdict::Ahead => vec![SyncMode::UnifyOverwrite.as_str()],
        SyncVerdict::Identical | SyncVerdict::Unknown => Vec::new(),
    }
}

/// 该判定是否允许所选模式。
pub(super) fn mode_allowed(verdict: SyncVerdict, mode: SyncMode) -> bool {
    modes_of(verdict).contains(&mode.as_str())
}

/// 新库会话的正文（`Missing` = 该 id 不在新库里）。
pub(super) fn content_of(session_id: &str) -> ContentState {
    codebuddy_ide_session::read_content(session_id)
}

/// 一条关联组成员是否属于新版会话库。
///
/// 判据是「新库里能读到这条会话」：旧格式会话的 id 不会出现在新库里，反之亦然。用内容而不是
/// 组上另存一个标记，避免历史数据（已登记的旧组）需要迁移。
pub(super) fn is_db_member(member: &LinkMember) -> bool {
    matches!(content_of(&member.session_id), ContentState::Ready(_))
}

/// 目标账号 uid（缺 uid 时按可读原因拒绝）。
pub(super) fn target_uid_of(target_acc: &Value) -> Result<String, String> {
    account::get_str(target_acc, "uid")
        .map(|uid| uid.trim().to_string())
        .filter(|uid| !uid.is_empty())
        .ok_or_else(|| "目标账号缺少 uid，无法同步会话".to_string())
}

/// 组内是否存在该账号的成员（任意状态）：双方都有成员才谈得上「共同参与」。
pub(super) fn has_member_for(group: &LinkGroup, uid: &str) -> bool {
    group.members.iter().any(|member| member.uid == uid)
}

/// 两侧代表成员是否都在新库里（否则这组归插件通道）。
pub(super) fn group_all_in_db(group: &LinkGroup, source_uid: &str, target_uid: &str) -> bool {
    [source_uid, target_uid].iter().all(|uid| {
        let uid: &str = uid;
        session_link::representative_member(group, uid)
            .map(is_db_member)
            .unwrap_or(false)
    })
}

/// 内容里的记录数（不可验证时为 0，仅用于展示）。
pub(super) fn record_count_of(content: &ContentState) -> usize {
    match content {
        ContentState::Ready(snapshot) => snapshot.normalized.record_count,
        _ => 0,
    }
}

/// 成员摘要（只含身份与状态，不含正文）。
pub(super) fn member_summary(member: Option<&LinkMember>) -> Value {
    match member {
        Some(member) => json!({
            "memberId": member.member_id,
            "uid": member.uid,
            "accountId": member.account_id,
            "sessionId": member.session_id,
            "state": member.state.as_str(),
        }),
        None => Value::Null,
    }
}

/// 由实时状态组装预览绑定（预览与执行前核对共用同一份装配逻辑）。
pub(super) fn live_binding(
    group: &LinkGroup,
    source_member: &LinkMember,
    target_member: &LinkMember,
    source_content: &ContentState,
    target_content: &ContentState,
    baseline: &session_link::BaselineState,
    verdict: SyncVerdict,
) -> PreviewBinding {
    PreviewBinding {
        variant: group.variant,
        group_id: group.id.clone(),
        group_fingerprint: session_link::group_fingerprint(group),
        source: member_binding(source_member, source_content),
        target: member_binding(target_member, target_content),
        baseline_ref: session_link::find_pair_base(
            group,
            &source_member.member_id,
            &target_member.member_id,
        )
        .map(|pair| pair.baseline_ref.clone()),
        baseline_total_digest: baseline.ready().map(|record| record.total_digest.clone()),
        baseline_record_count: baseline.ready().map(|record| record.record_count),
        verdict,
        // 新版会话库没有归档状态列：不提供「仅同步归档」动作。
        source_status: None,
        target_status: None,
        archive_action: None,
    }
}

/// 成员在预览时刻的内容绑定（不可验证时摘要留空，判定必然为 unknown）。
pub(super) fn member_binding(member: &LinkMember, content: &ContentState) -> PreviewMemberBinding {
    let (raw_digest, normalized_digest, record_count) = match content {
        ContentState::Ready(snapshot) => (
            snapshot.full_digest.clone(),
            snapshot.normalized.total_digest.clone(),
            snapshot.normalized.record_count,
        ),
        _ => (String::new(), String::new(), 0),
    };
    PreviewMemberBinding {
        member_id: member.member_id.clone(),
        account_id: member.account_id.clone(),
        uid: member.uid.clone(),
        session_id: member.session_id.clone(),
        raw_digest,
        normalized_digest,
        record_count,
    }
}
