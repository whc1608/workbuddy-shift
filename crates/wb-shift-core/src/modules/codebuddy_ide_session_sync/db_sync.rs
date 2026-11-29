//! 新版会话库：增量同步（快进追加 / 覆盖替换）与写后自检。

use super::db_common::*;
use crate::modules::codebuddy_ide_session;
use crate::modules::config::now_ms;
use crate::modules::session::{SessionPaths, SyncSelection, REASON_PREVIEW_STALE};
use crate::modules::session_link::{
    self, ContentState, LinkMember, StoreState, SyncMode, SyncVerdict,
};
use serde_json::{json, Value};

pub(crate) fn sync_selected_db(
    paths: &SessionPaths,
    source_uid: &str,
    target_acc: &Value,
    selections: &[SyncSelection],
) -> Result<Value, String> {
    let target_uid = target_uid_of(target_acc)?;
    if source_uid == target_uid {
        return Err("当前账号与目标账号相同，无需同步会话".to_string());
    }
    let store = match session_link::load_store(paths) {
        StoreState::Ready(store) => store,
        StoreState::Missing => return Err("同步记录不存在或不可用，无法同步会话".to_string()),
        StoreState::Unavailable(reason) => return Err(reason),
    };
    let mut synced = Vec::new();
    let mut skipped = Vec::new();
    let mut errors = Vec::new();
    for selection in selections {
        match plan_one(paths, &store, source_uid, &target_uid, selection) {
            Ok(plan) => match execute(&plan) {
                Ok(item) => synced.push(item),
                Err(error) => errors.push(json!({ "groupId": selection.group_id, "error": error })),
            },
            Err(SyncFailure::Skipped { message, verdict }) => skipped.push(json!({
                "groupId": selection.group_id,
                "status": "skipped",
                "reasonCode": REASON_PREVIEW_STALE,
                "message": message,
                "verdict": verdict.map(SyncVerdict::as_str),
            })),
            Err(SyncFailure::Rejected { message }) => {
                errors.push(json!({ "groupId": selection.group_id, "error": message }))
            }
        }
    }
    Ok(json!({ "synced": synced, "skipped": skipped, "errors": errors }))
}

/// 校验失败的两种处置：跳过（版本变了）或拒绝（入参非法）。
enum SyncFailure {
    Skipped {
        message: String,
        verdict: Option<SyncVerdict>,
    },
    Rejected {
        message: String,
    },
}

/// 一条已核对的写入计划（执行阶段不再回读来源，避免校验与写入之间的 TOCTOU）。
struct WritePlan {
    group_id: String,
    mode: SyncMode,
    verdict: SyncVerdict,
    target_member: LinkMember,
    /// 待写入目标的新正文（覆盖模式用）。
    incoming_text: String,
    /// 需要追加到目标末尾的记录（快进模式用，已换成目标 id）。
    appended: Vec<String>,
    reason: String,
}

fn plan_one(
    paths: &SessionPaths,
    store: &session_link::LinkStore,
    source_uid: &str,
    target_uid: &str,
    selection: &SyncSelection,
) -> Result<WritePlan, SyncFailure> {
    let Some(token) = session_link::load_preview_token(paths, &selection.preview_token) else {
        return Err(SyncFailure::Rejected {
            message: "检查结果不存在或已失效，请重新检查后再操作".to_string(),
        });
    };
    let binding = &token.binding;
    if binding.group_id != selection.group_id {
        return Err(SyncFailure::Rejected {
            message: "检查结果与所选会话不匹配，已拒绝".to_string(),
        });
    }
    let skip = |message: String| SyncFailure::Skipped {
        message,
        verdict: Some(binding.verdict),
    };
    if binding.source.uid != source_uid || binding.target.uid != target_uid {
        return Err(skip("账号已变化，检查结果已失效".to_string()));
    }
    let Some(group) = store
        .groups
        .iter()
        .find(|group| group.id == selection.group_id)
    else {
        return Err(skip("会话的关联关系已不存在，检查结果已失效".to_string()));
    };
    let (Some(source_member), Some(target_member)) = (
        session_link::active_member_for(group, source_uid),
        session_link::active_member_for(group, target_uid),
    ) else {
        return Err(skip("对应的会话已失效，检查结果已失效".to_string()));
    };
    let source_content = content_of(&source_member.session_id);
    let target_content = content_of(&target_member.session_id);
    let baseline = session_link::load_pair_baseline(
        paths,
        group,
        &source_member.member_id,
        &target_member.member_id,
    );
    let decision = session_link::decide_sync(&source_content, &target_content, &baseline);
    // 与预览凭据逐项核对：任何一项变化都跳过（含显式覆盖）。
    let live = live_binding(
        group,
        source_member,
        target_member,
        &source_content,
        &target_content,
        &baseline,
        decision.verdict,
    );
    let stale = session_link::verify_preview(&token, &live);
    if !stale.is_empty() {
        return Err(skip(format!("检查结果已失效：{}", stale.join("；"))));
    }
    if !mode_allowed(decision.verdict, selection.mode) {
        return Err(SyncFailure::Rejected {
            message: "当前同步结果不支持所选模式，已拒绝".to_string(),
        });
    }
    let (source_snapshot, target_snapshot) = match (&source_content, &target_content) {
        (ContentState::Ready(source), ContentState::Ready(target)) => (source, target),
        _ => return Err(skip("双方内容无法确认，检查结果已失效".to_string())),
    };
    let (incoming_text, appended) = match selection.mode {
        SyncMode::FastForward => {
            // 快进：目标内容是来源的严格有序前缀，只追加基线之后的行。
            let appended = tail_after_prefix(
                source_snapshot,
                target_snapshot,
                source_member,
                target_member,
            );
            let Some(appended) = appended else {
                return Err(skip("目标内容与来源内容不匹配，检查结果已失效".to_string()));
            };
            (String::new(), appended)
        }
        SyncMode::Overwrite | SyncMode::UnifyOverwrite => {
            let text = source_snapshot
                .text
                .replace(&source_member.session_id, &target_member.session_id);
            (text, Vec::new())
        }
        // 新版会话库没有归档列：与插件侧同一句拒绝。
        SyncMode::StatusOnly => {
            return Err(SyncFailure::Rejected {
                message: "当前客户端不支持仅同步归档，已拒绝".to_string(),
            })
        }
    };
    Ok(WritePlan {
        group_id: selection.group_id.clone(),
        mode: selection.mode,
        verdict: decision.verdict,
        target_member: target_member.clone(),
        incoming_text,
        appended,
        reason: decision.reason,
    })
}

/// 快进要追加的记录：来源里「目标已有序前缀」之后的行，`sessionId` 换成目标 id。
///
/// 用逐行摘要而不是字节前缀比较：两侧 `sessionId` 不同，字节必然不同，而摘要已把会话 id
/// 归一成占位符（`normalize_jsonl` 的口径），因此同一条记录在两份正文里摘要相同。
fn tail_after_prefix(
    source: &session_link::ContentSnapshot,
    target: &session_link::ContentSnapshot,
    source_member: &LinkMember,
    target_member: &LinkMember,
) -> Option<Vec<String>> {
    let target_count = target.normalized.record_count;
    let source_lines = lines_of(&source.text);
    if source_lines.len() != source.normalized.record_count {
        return None;
    }
    if target_count > source_lines.len() {
        // 目标比来源还长：不是快进（判定层已经拦住，这里再兜一次）。
        return None;
    }
    let appended = source_lines
        .into_iter()
        .skip(target_count)
        .map(|line| line.replace(&source_member.session_id, &target_member.session_id))
        .collect::<Vec<_>>();
    Some(appended)
}

/// 正文按行拆分（去掉末尾空行）；与 `normalize_jsonl` 的记录口径一致。
fn lines_of(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines
        .into_iter()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// 执行写入：快进走追加，覆盖走整体替换；两者都在写后自检。
fn execute(plan: &WritePlan) -> Result<Value, String> {
    let target_id = &plan.target_member.session_id;
    let written = match plan.mode {
        SyncMode::FastForward => codebuddy_ide_session::append_body(target_id, &plan.appended)?,
        SyncMode::Overwrite | SyncMode::UnifyOverwrite => {
            codebuddy_ide_session::replace_body(target_id, &plan.incoming_text)?
        }
        SyncMode::StatusOnly => return Err("当前客户端不支持仅同步归档，已拒绝".to_string()),
    };
    // 正文变了，客户端列表按行的 `last_message_at` 排序：不同步会把副本沉到列表底部。
    let updated_at = now_ms();
    let _ = codebuddy_ide_session::touch_conversation(target_id, updated_at);
    Ok(json!({
        "groupId": plan.group_id,
        "status": "synced",
        "mode": plan.mode.as_str(),
        "verdict": plan.verdict.as_str(),
        "written": written,
        "reason": plan.reason,
    }))
}
