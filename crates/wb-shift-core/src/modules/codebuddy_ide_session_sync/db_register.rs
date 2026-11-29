//! 新版会话库：复制成功后的关联登记（组 / 成员 / 配对基线）。

use super::db_common::*;
use crate::modules::account;
use crate::modules::config::now_ms;
use crate::modules::session::SessionPaths;
use crate::modules::session_link::{self, ContentState, LinkGroup, LinkMember};
use crate::modules::variant::WbVariant;
use serde_json::{json, Value};

pub(crate) fn register_copied_in_db(
    paths: &SessionPaths,
    variant: WbVariant,
    report: &Value,
) -> Vec<Value> {
    let source_uid = report
        .get("sourceUid")
        .and_then(Value::as_str)
        .map(str::to_string);
    let target_uid = report
        .get("targetUid")
        .and_then(Value::as_str)
        .map(str::to_string);
    let (Some(source_uid), Some(target_uid)) = (source_uid, target_uid) else {
        return vec![json!({ "error": "复制报告缺少账号信息，未能建立会话关联" })];
    };
    let mut errors = Vec::new();
    let copied = report
        .get("copied")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for item in copied {
        let Some(source_id) = item.get("oldId").and_then(Value::as_str) else {
            errors.push(json!({ "error": "复制报告条目缺少会话信息，未能建立会话关联" }));
            continue;
        };
        let Some(target_id) = item.get("newId").and_then(Value::as_str) else {
            errors.push(json!({ "error": "复制报告条目缺少会话信息，未能建立会话关联" }));
            continue;
        };
        // 只有新库条目走这里：旧格式条目的 id 在新库里读不到正文，登记由插件侧负责。
        let source_content = content_of(source_id);
        let target_content = content_of(target_id);
        if !matches!(source_content, ContentState::Ready(_))
            || !matches!(target_content, ContentState::Ready(_))
        {
            continue;
        }
        if let Err(reason) = register_one(
            paths,
            variant,
            &source_uid,
            &target_uid,
            source_id,
            target_id,
            &source_content,
            &target_content,
        ) {
            errors.push(json!({
                "conversationId": source_id,
                "error": reason,
            }));
        }
    }
    errors
}

/// 登记一对成员：比对双方摘要（必须逐行一致），写组 / 成员 / 配对基线。
#[allow(clippy::too_many_arguments)]
fn register_one(
    paths: &SessionPaths,
    variant: WbVariant,
    source_uid: &str,
    target_uid: &str,
    source_id: &str,
    target_id: &str,
    source_content: &ContentState,
    target_content: &ContentState,
) -> Result<(), String> {
    let (ContentState::Ready(source), ContentState::Ready(target)) =
        (source_content, target_content)
    else {
        return Err("已复制但内容无法确认，未建立关联".to_string());
    };
    // 基线只能建立在「双方内容确实一致」之上：不一致时让该会话以「未关联」呈现，
    // 而不是留下一条错误的共同基线。
    if source.normalized.line_digests != target.normalized.line_digests {
        return Err("已复制但副本内容与来源不一致，未建立关联".to_string());
    }
    let normalized = source.normalized.clone();
    let source_account_id = account_id_of(paths, source_uid);
    let target_account_id = account_id_of(paths, target_uid);
    let (source_id, target_id) = (source_id.to_string(), target_id.to_string());
    session_link::with_link_store_write(paths, move |store| {
        // 同一逻辑会话复用同一组：按「源身份」找组，找不到才新建；只复用同档位的组，
        // 两个 IDE 共用一份关联表，不能把国际版并进国内版的组。
        let index = match store.groups.iter().position(|group| {
            group.variant == variant
                && group
                    .members
                    .iter()
                    .any(|member| member.uid == source_uid && member.session_id == source_id)
        }) {
            Some(index) => index,
            None => {
                store.groups.push(LinkGroup {
                    id: uuid::Uuid::new_v4().to_string(),
                    variant,
                    created_at: now_ms(),
                    members: Vec::new(),
                    pair_bases: Vec::new(),
                });
                store.groups.len() - 1
            }
        };
        let group = &mut store.groups[index];
        let source_member_id = member_for(group, source_uid, &source_id, source_account_id);
        let target_member_id = member_for(group, target_uid, &target_id, target_account_id);
        // 复制完成时的双方内容即共同基线。
        let baseline_ref = uuid::Uuid::new_v4().to_string();
        session_link::save_baseline(paths, &baseline_ref, &normalized)?;
        session_link::set_pair_base(
            group,
            &source_member_id,
            &target_member_id,
            &baseline_ref,
            session_link::NORMALIZATION_VERSION,
        );
        Ok(())
    })
}

/// 取（或新建）该账号在该会话上的成员 id，并把它标成 active。
fn member_for(
    group: &mut LinkGroup,
    uid: &str,
    session_id: &str,
    account_id: Option<String>,
) -> String {
    match session_link::find_member(group, uid, session_id).map(|member| member.member_id.clone()) {
        Some(member_id) => {
            session_link::set_member_state(
                group,
                &member_id,
                crate::modules::session_link::MemberState::Active,
            );
            member_id
        }
        None => {
            let member_id = uuid::Uuid::new_v4().to_string();
            let variant = group.variant;
            session_link::add_active_member(
                group,
                LinkMember {
                    member_id: member_id.clone(),
                    account_id,
                    uid: uid.to_string(),
                    session_id: session_id.to_string(),
                    variant: Some(variant),
                    state: crate::modules::session_link::MemberState::Active,
                    linked_at: now_ms(),
                    last_synced_at: None,
                },
            );
            member_id
        }
    }
}

/// uid → 账号库里的工具内 id（仅展示用；身份判定始终以 uid 为准）。
fn account_id_of(paths: &SessionPaths, uid: &str) -> Option<String> {
    let accounts = account::load_accounts_at(&account::accounts_file_in(&paths.store_root));
    accounts
        .iter()
        .find(|account| account::get_str(account, "uid").as_deref() == Some(uid))
        .and_then(|account| account::get_str(account, "id"))
}
