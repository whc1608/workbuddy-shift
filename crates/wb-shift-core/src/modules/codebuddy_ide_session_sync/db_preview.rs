//! 新版会话库（`~/.codebuddy/codebuddy.db` + `projects/*.jsonl`）的**关联预览**。
//!
//! 插件的 [`crate::modules::vscode_session_sync`] 建立在「一条消息一个文件 + `index.json` 顺序」
//! 之上，新版会话是**单份 JSONL**，两者无法共用读写层。但**判定层完全可复用**：
//! [`session_link::decide_sync`]（一致 / 快进 / 分叉）、配对基线、预览凭据与
//! [`session_link::verify_preview`] 都和存储格式无关，因此这里只替换「怎么读一条会话的正文」。
//!
//! 登记与增量同步在 [`super::db_register`] / [`super::db_sync`]，公共工具在 [`super::db_common`]。

use super::db_common::*;
use serde_json::{json, Value};

use crate::modules::codebuddy_ide_session;
use crate::modules::session::SessionPaths;
use crate::modules::session_link::{self, ContentState, LinkGroup, StoreState, SyncVerdict};
use crate::modules::variant::WbVariant;

/// 预览：列出「来源 → 目标」可同步的组（新版会话库版本）。
///
/// 与插件版同形（`supported` / `groups[]` / `storeStatus`），前端不必区分来源；只列**两侧都
/// 在新库**的组——混了旧格式成员的组交给插件通道处理，两条实现互不越界。
pub(crate) fn links_preview_db(
    paths: &SessionPaths,
    source_uid: &str,
    target_acc: &Value,
    variant: WbVariant,
) -> Result<Value, String> {
    let target_uid = target_uid_of(target_acc)?;
    if source_uid == target_uid {
        return Err("当前账号与目标账号相同，无需同步会话".to_string());
    }
    let mut report = json!({
        "supported": true,
        "sourceUid": source_uid,
        "targetUid": target_uid,
        "groups": [],
    });
    match session_link::load_store(paths) {
        StoreState::Missing => report["storeStatus"] = json!("missing"),
        StoreState::Unavailable(reason) => {
            report["storeStatus"] = json!("unavailable");
            report["storeError"] = json!(reason);
        }
        StoreState::Ready(store) => {
            report["storeStatus"] = json!("ready");
            let groups: Vec<Value> = store
                .groups
                .iter()
                .filter(|group| group.variant == variant)
                .filter(|group| {
                    has_member_for(group, source_uid) && has_member_for(group, &target_uid)
                })
                .filter(|group| group_all_in_db(group, source_uid, &target_uid))
                .map(|group| preview_group_item(paths, group, source_uid, &target_uid))
                .collect();
            report["groups"] = json!(groups);
        }
    }
    Ok(report)
}

/// 单个组的预览项（字段与插件版一致，前端复用同一套渲染）。
fn preview_group_item(
    paths: &SessionPaths,
    group: &LinkGroup,
    source_uid: &str,
    target_uid: &str,
) -> Value {
    let source_any = session_link::representative_member(group, source_uid);
    let target_any = session_link::representative_member(group, target_uid);
    let title = source_any
        .map(|member| codebuddy_ide_session::session_title(&member.session_id))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "(无标题)".to_string());
    let source_summary = member_summary(source_any);
    let target_summary = member_summary(target_any);

    let (Some(source_member), Some(target_member)) = (
        session_link::active_member_for(group, source_uid),
        session_link::active_member_for(group, target_uid),
    ) else {
        return json!({
            "groupId": group.id,
            "title": title,
            "cwd": "",
            "verdict": SyncVerdict::Unknown.as_str(),
            "extraA": 0,
            "extraB": 0,
            "common": 0,
            "defaultChecked": false,
            "availableModes": [],
            "reason": "对应的会话已失效或已被替换，需手动处理",
            "recordCount": {"source": 0, "target": 0, "baseline": null},
            "source": source_summary,
            "target": target_summary,
            "store": "db",
        });
    };

    let baseline = session_link::load_pair_baseline(
        paths,
        group,
        &source_member.member_id,
        &target_member.member_id,
    );
    let source_content = content_of(&source_member.session_id);
    let target_content = content_of(&target_member.session_id);
    let decision = session_link::decide_sync(&source_content, &target_content, &baseline);
    let reason = decision.reason.clone();
    let modes = modes_of(decision.verdict);
    let actionable = !modes.is_empty() || decision.verdict == SyncVerdict::Ahead;

    let mut item = json!({
        "groupId": group.id,
        "title": title,
        "cwd": "",
        "verdict": decision.verdict.as_str(),
        "extraA": decision.extra_a,
        "extraB": decision.extra_b,
        "common": decision.common,
        "defaultChecked": decision.default_checked,
        "availableModes": modes,
        "reason": reason.clone(),
        "recordCount": {
            "source": record_count_of(&source_content),
            "target": record_count_of(&target_content),
            "baseline": baseline.ready().map(|record| record.record_count),
        },
        "source": source_summary,
        "target": target_summary,
        "store": "db",
    });
    if actionable {
        let binding = live_binding(
            group,
            source_member,
            target_member,
            &source_content,
            &target_content,
            &baseline,
            decision.verdict,
        );
        match session_link::save_preview_token(paths, binding) {
            Ok(preview_id) => item["previewToken"] = json!(preview_id),
            Err(error) => {
                // 绑定存不下来就不能让用户勾选：不给出可执行动作，并说明原因。
                item["availableModes"] = json!([]);
                item["defaultChecked"] = json!(false);
                item["reason"] = json!(format!("{reason}（检查结果无法保存：{error}）"));
            }
        }
    }
    item
}

/// 该会话的正文是否可读（供调用方判断「这组该走新库还是插件通道」）。
pub(crate) fn member_content_ready(session_id: &str) -> bool {
    matches!(content_of(session_id), ContentState::Ready(_))
}
