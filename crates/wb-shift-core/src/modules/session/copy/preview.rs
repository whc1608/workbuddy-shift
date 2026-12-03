//! 复制/迁移前的逐条判定（issue #59「用户看不到这次会复用还是新增」）。
//!
//! 判定口径必须与**实际执行**一致，因此这里不重写一套规则，而是按
//! `copy_one_session` 的真实顺序调用同一批函数：
//!
//! ```text
//! 未完成操作?  → 正文可读?  → 源行归源账号?  → 关联组里有目标账号的有效成员?
//!     → 目标账号有同内容未关联副本?  → 同名但已分歧的旧副本?  → 都没有 = 会新增
//! ```
//!
//! 分类只有三档，且**不确定一律进 `needs_review`**：
//!
//! | 分类 | 含义 | 与执行的关系 |
//! | --- | --- | --- |
//! | `reuse` | 目标账号已有这条会话，本次只登记关联 | 执行必须新增 **0** 份副本 |
//! | `expected_new` | 首次到该目标账号，执行会新建一份 | 执行新增恰好 1 份 |
//! | `needs_review` | 证据不足（改名、正文分歧、目标成员失效、归属异常…） | 执行结果不确定，需人工确认 |
//!
//! 为什么 `reuse` 一定成立：`reuse` 的两个来源（`resolve_target` 的有效关联成员、
//! `find_same_content_session` 的同内容未关联副本）与执行路径是**同一个函数**，输入
//! 也是同一份磁盘状态；只要预览与提交之间没有外部改动，执行必然走 `AlreadyLinked`。
//!
//! 预览只读：不写关联存储、不写正文、不写数据库，也不申请档位操作锁。

use super::plan::CopyContext;
use super::*;

/// 预览分类的三档（`as_str` 是前端契约，改名等于契约变更）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::session) enum CopyPlan {
    /// 复用目标账号已有的会话：执行后新增副本数必须为 0。
    Reuse,
    /// 首次到该目标账号：执行会新建一份。
    ExpectedNew,
    /// 证据不足，执行结果不确定。
    NeedsReview,
}

impl CopyPlan {
    pub(in crate::modules::session) fn as_str(self) -> &'static str {
        match self {
            CopyPlan::Reuse => "reuse",
            CopyPlan::ExpectedNew => "expected_new",
            CopyPlan::NeedsReview => "needs_review",
        }
    }
}

/// 原因码（前端只用于展示与分组，文案以 `reason` 为准；改名视为契约变更）。
pub(in crate::modules::session) const PLAN_LINKED_MEMBER: &str = "linked_member";
pub(in crate::modules::session) const PLAN_SAME_CONTENT: &str = "same_content_unlinked";
pub(in crate::modules::session) const PLAN_FIRST_COPY: &str = "first_copy";
pub(in crate::modules::session) const PLAN_PENDING_OPERATION: &str = "pending_operation";
pub(in crate::modules::session) const PLAN_CONTENT_MISSING: &str = "content_missing";
pub(in crate::modules::session) const PLAN_CONTENT_UNVERIFIABLE: &str = "content_unverifiable";
pub(in crate::modules::session) const PLAN_SOURCE_ROW_MISSING: &str = "source_row_missing";
pub(in crate::modules::session) const PLAN_SOURCE_OWNER_MISMATCH: &str = "source_owner_mismatch";
pub(in crate::modules::session) const PLAN_STORE_UNAVAILABLE: &str = "store_unavailable";
pub(in crate::modules::session) const PLAN_TARGET_MEMBER_INVALID: &str = "target_member_invalid";
pub(in crate::modules::session) const PLAN_DIVERGED_COPY: &str = "diverged_copy";

/// 一条会话的判定结果。
pub(in crate::modules::session) struct PlanDecision {
    pub(in crate::modules::session) plan: CopyPlan,
    pub(in crate::modules::session) code: &'static str,
    pub(in crate::modules::session) reason: String,
}

impl PlanDecision {
    fn new(plan: CopyPlan, code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            plan,
            code,
            reason: reason.into(),
        }
    }
}

/// 目标账号里是否存在「同标题 + 同目录但内容已经分歧」的未关联旧副本。
///
/// 为什么单独判：执行路径的 `find_same_content_session` 只认**正文也相同**的候选，
/// 分歧时会直接新建一份，用户看到的是"又冒出一条同名会话"。这不是错误，但用户必须
/// 知情，所以进 `needs_review` 而不是猜成 `expected_new`。
fn diverged_copy_exists(context: &CopyContext, cid: &str, title: &str, cwd: &str) -> bool {
    if title.trim().is_empty() || title == "(无标题)" {
        return false;
    }
    let store = match session_link::load_store(context.paths) {
        StoreState::Ready(store) => Some(store),
        _ => None,
    };
    context
        .rows
        .all(context.paths, context.target_uid)
        .into_iter()
        .any(|(candidate_id, candidate_title, candidate_cwd)| {
            // 同一会话（cp 回原账号等）不是"旧副本"。
            candidate_id != cid
                && candidate_title == title
                && candidate_cwd == cwd
                && !store.as_ref().is_some_and(|store| {
                    session_link::find_group_for_identity(
                        store,
                        context.variant,
                        context.target_uid,
                        &candidate_id,
                    )
                    .is_some()
                })
        })
}

/// 判定一条会话：复制/迁移都会怎样处理。
pub(in crate::modules::session) fn classify(context: &CopyContext, cid: &str) -> PlanDecision {
    // 1) 未完成的同源操作：执行会直接拒绝（不重复创建），预览不能谎称"会新增"。
    if session_link::find_pending_operation(
        context.pending,
        context.source_uid,
        cid,
        context.target_uid,
    )
    .is_some()
    {
        return PlanDecision::new(
            CopyPlan::NeedsReview,
            PLAN_PENDING_OPERATION,
            "该会话上一次写入尚未完成，请先恢复",
        );
    }
    // 2) 源正文：缺失/不可校验时执行会报错，属于"待核验"。
    let Some(source_path) = find_project_jsonl(context.source_paths, cid) else {
        return PlanDecision::new(
            CopyPlan::NeedsReview,
            PLAN_CONTENT_MISSING,
            "找不到会话正文文件",
        );
    };
    let ContentState::Ready(snapshot) = session_link::read_content_snapshot(&source_path, cid)
    else {
        return PlanDecision::new(
            CopyPlan::NeedsReview,
            PLAN_CONTENT_UNVERIFIABLE,
            "会话正文无法严格校验通过",
        );
    };
    // 3) 源行归属：执行会拒绝，不能承诺任何结果。
    match session_row_owner(context.source_paths, cid) {
        Some(owner) if owner == context.source_uid => {}
        Some(_) => {
            return PlanDecision::new(
                CopyPlan::NeedsReview,
                PLAN_SOURCE_OWNER_MISMATCH,
                "该会话已不归当前来源账号所有",
            )
        }
        None => {
            return PlanDecision::new(
                CopyPlan::NeedsReview,
                PLAN_SOURCE_ROW_MISSING,
                "会话记录缺失或已删除",
            )
        }
    }
    // 4) 关联组：目标账号已有有效成员 → 复用（执行返回 alreadyLinked，新增 0 份）。
    let resolution = match resolve_target(context, cid) {
        Ok(resolution) => resolution,
        Err(reason) => {
            return PlanDecision::new(CopyPlan::NeedsReview, PLAN_STORE_UNAVAILABLE, reason)
        }
    };
    if resolution.existing_link.is_some() {
        return PlanDecision::new(
            CopyPlan::Reuse,
            PLAN_LINKED_MEMBER,
            "目标账号已有这条会话，本次只登记关联，不会新增副本",
        );
    }
    if let Some(group_id) = resolution.group_id.as_deref() {
        // 组已存在：目标账号**完全没有**成员 → 首次到该目标账号（会新建）；
        // 有成员但失效/被替换 → 证据不足（会重建成员并新写一份，必须让用户确认）。
        let store = session_link::load_store(context.paths);
        let target_has_member = match &store {
            StoreState::Ready(store) => store
                .groups
                .iter()
                .find(|group| group.id == group_id)
                .is_some_and(|group| group.members.iter().any(|m| m.uid == context.target_uid)),
            _ => false,
        };
        if target_has_member {
            return PlanDecision::new(
                CopyPlan::NeedsReview,
                PLAN_TARGET_MEMBER_INVALID,
                "目标账号在这条会话上的副本已失效或被替换，本次会重建，请先确认",
            );
        }
    }
    // 5) 目标账号里的同内容未关联副本 → 复用（执行会登记成员，不写第二份）。
    if find_same_content_session(context, cid, &snapshot).is_some() {
        return PlanDecision::new(
            CopyPlan::Reuse,
            PLAN_SAME_CONTENT,
            "目标账号已有内容完全相同的会话，本次只登记关联，不会新增副本",
        );
    }
    // 6) 同名同目录但内容已分歧的旧副本 → 待核验（执行会新增，用户需知情）。
    let (title, cwd) = context
        .rows
        .row(context.source_paths, context.source_uid, cid)
        .unwrap_or_default();
    if diverged_copy_exists(context, cid, &title, &cwd) {
        return PlanDecision::new(
            CopyPlan::NeedsReview,
            PLAN_DIVERGED_COPY,
            "目标账号里有一条同名同目录但内容已不同的会话，本次会新增一份",
        );
    }
    PlanDecision::new(
        CopyPlan::ExpectedNew,
        PLAN_FIRST_COPY,
        "目标账号还没有这条会话，本次会新增一份",
    )
}

/// 预览一批会话的判定结果与迁移资格（只读）。
///
/// 返回形状：
///
/// ```json
/// {
///   "supported": true,
///   "sourceUid": "...", "targetUid": "...",
///   "items": [{ "id", "title", "cwd", "plan", "reasonCode", "reason",
///               "migration": { "allowed", "reasonCode", "reason" } }],
///   "summary": { "reuse": 0, "expectedNew": 0, "needsReview": 0, "migratable": 0 }
/// }
/// ```
///
/// `migration.allowed` 只有在 `plan == expected_new` 且迁移前置证据齐全时才为 true：
/// 复用项本来就不需要迁移，待核验项则连"会写到哪"都说不清，更不能改归属。
pub(in crate::modules::session) fn preview_items(
    context: &CopyContext,
    session_ids: &[String],
) -> Value {
    let mut items: Vec<Value> = Vec::with_capacity(session_ids.len());
    let (mut reuse, mut expected_new, mut needs_review, mut migratable) = (0, 0, 0, 0);
    for cid in session_ids {
        let decision = classify(context, cid);
        match decision.plan {
            CopyPlan::Reuse => reuse += 1,
            CopyPlan::ExpectedNew => expected_new += 1,
            CopyPlan::NeedsReview => needs_review += 1,
        }
        let (title, cwd) = context
            .rows
            .row(context.source_paths, context.source_uid, cid)
            .unwrap_or_else(|| ("(无标题)".to_string(), String::new()));
        // 迁移资格：复用/待核验一律禁用，并复用**判定本身给出的原因**，
        // 用户看到的是"为什么这条不能迁移"，而不是另一句与前一行矛盾的话。
        let migration = if decision.plan == CopyPlan::ExpectedNew {
            migration_check(context, cid)
        } else {
            MigrationCheck::deny(
                decision.code,
                format!("{}；本次不提供迁移", decision.reason),
            )
        };
        if migration.allowed {
            migratable += 1;
        }
        items.push(json!({
            "id": cid,
            "title": title,
            "cwd": cwd,
            "plan": decision.plan.as_str(),
            "reasonCode": decision.code,
            "reason": decision.reason,
            "migration": migration.to_json(),
        }));
    }
    json!({
        "items": items,
        "summary": {
            "reuse": reuse,
            "expectedNew": expected_new,
            "needsReview": needs_review,
            "migratable": migratable,
        },
    })
}
