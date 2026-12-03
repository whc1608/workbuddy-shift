//! 旧版关联的**分类预览**与导入计划推算。
//!
//! 「能不能导」只有一个判定点：这里把每一组归入四类之一，并给出一条可读理由。
//! `apply` 不重新发明判定逻辑，它消费这里算出的 [`LegacyImportPlan`]——预览里说
//! 「可导入」的组，执行时导入的也是同一批，不会出现「预览说 3 组、执行变了 5 组」。
//!
//! 四类（与界面一一对应）：
//!
//! | 分类 | 含义 | 执行时的动作 |
//! | --- | --- | --- |
//! | `importable` | 旧基线自洽 + 成员正文能证明它 | 导入成员与同步进度 |
//! | `exists` | 与新版已有组内容等价 | 跳过（幂等） |
//! | `conflict` | 组 id / 基线引用 / 身份与新版已有数据冲突 | **整体跳过**，保留现有数据 |
//! | `baselineUnrecoverable` | 成员关系能保留，但旧同步进度无法证明 | 只导成员，并明确报告「历史进度不可恢复」 |

use super::detect::{
    read_legacy_store, LegacyDetect, LegacyNamespacePeek, LegacyStoreFile, LEGACY_WORKBUDDY_STORE,
};
use super::recover::{recover_pair, PairOutcome};
use super::LegacyImportContext;
use crate::modules::session_link::{
    load_store, member_variant, pair_key, LinkGroup, LinkMember, LinkStore, MemberState,
    NormalizedContent, PairBase, StoreState, NORMALIZATION_VERSION,
};
use crate::modules::variant::WbVariant;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// 一组的导入分类（`serde` 值与前端 `LegacyGroupClass` 逐字一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LegacyGroupClass {
    /// 可导入：旧基线自洽且成员正文能证明它。
    Importable,
    /// 新版已有等价内容：幂等跳过。
    Exists,
    /// 与新版已有数据冲突：整体跳过，保留现有数据。
    Conflict,
    /// 关联可保留但历史同步进度无法证明。
    BaselineUnrecoverable,
}

/// 单组的分类结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyGroupPreview {
    pub group_id: String,
    pub variant: WbVariant,
    pub created_at: i64,
    pub members: usize,
    pub pair_bases: usize,
    /// 能证明、会一起写入的同步进度条数。
    pub recoverable_baselines: usize,
    pub class: LegacyGroupClass,
    /// 可读理由（界面直接展示这一句）。
    pub reason: String,
}

/// 汇总计数（界面的「四类 + 成员/进度」概要）。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyImportSummary {
    pub groups: usize,
    pub members: usize,
    pub importable: usize,
    pub exists: usize,
    pub conflict: usize,
    pub baseline_unrecoverable: usize,
    /// 可导入组里的成员总数（执行后真正会写进来的数量）。
    pub importable_members: usize,
    /// 能证明的同步进度条数（含 `baselineUnrecoverable` 组里仍可证明的那几条）。
    pub recoverable_baselines: usize,
    /// 无法证明、会被丢弃的同步进度条数。
    pub unrecoverable_baselines: usize,
}

/// 预览载荷。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyImportPreview {
    pub found: bool,
    pub legacy_root: String,
    pub store_version: Option<u32>,
    pub other_namespaces: Vec<LegacyNamespacePeek>,
    pub pending_import: bool,
    pub notice_dismissed: bool,
    pub groups: Vec<LegacyGroupPreview>,
    pub summary: LegacyImportSummary,
}

/// 一个待写入的组：成员、可证明的配对基线引用，以及要落盘的基线内容。
#[derive(Debug, Clone)]
pub(crate) struct PlannedGroup {
    pub(crate) group: LinkGroup,
    pub(crate) baselines: Vec<(String, NormalizedContent)>,
}

/// 分类结果 + 待写入组（`apply` 的唯一输入）。
#[derive(Debug, Clone)]
pub(crate) struct LegacyImportPlan {
    pub(crate) preview: LegacyImportPreview,
    /// `importable` 组。
    pub(crate) importable: Vec<PlannedGroup>,
    /// `baselineUnrecoverable` 组（只导成员；`pair_bases` 为空）。
    pub(crate) unrecoverable: Vec<PlannedGroup>,
}

impl LegacyImportPlan {
    /// 空计划（没有旧数据时）：预览仍然回填检测结果，方便界面区分
    /// 「没有旧数据」与「读不通」。
    fn empty(detect: LegacyDetect) -> Self {
        Self {
            preview: LegacyImportPreview {
                found: false,
                legacy_root: detect.legacy_root,
                store_version: detect.store_version,
                other_namespaces: detect.other_namespaces,
                pending_import: detect.pending_import,
                notice_dismissed: detect.notice_dismissed,
                groups: Vec::new(),
                summary: LegacyImportSummary::default(),
            },
            importable: Vec::new(),
            unrecoverable: Vec::new(),
        }
    }
}

/// 预览入口（只读）。
pub fn preview(ctx: &LegacyImportContext) -> Result<LegacyImportPreview, String> {
    Ok(build_plan(ctx)?.preview)
}

/// 算出完整计划：分类 + 待写入组（含已按当前规则重算的基线内容）。
pub(crate) fn build_plan(ctx: &LegacyImportContext) -> Result<LegacyImportPlan, String> {
    let detect = super::detect::detect(ctx)?;
    let store = match load_store(&ctx.store) {
        StoreState::Missing => LinkStore::empty(),
        StoreState::Ready(store) => store,
        // 新版主表不可用时不猜：破坏性写入必须在「读得懂现状」的前提下进行。
        StoreState::Unavailable(reason) => {
            return Err(format!("同步记录暂时不可用：{reason}"));
        }
    };
    let Some(legacy) = read_legacy_store(&ctx.legacy_root, LEGACY_WORKBUDDY_STORE)? else {
        return Ok(LegacyImportPlan::empty(detect));
    };

    let problems = legacy_structure_problems(&legacy);
    let new_identities = identity_index(&store);
    let mut plan = LegacyImportPlan {
        preview: LegacyImportPreview {
            found: true,
            legacy_root: detect.legacy_root,
            store_version: detect.store_version,
            other_namespaces: detect.other_namespaces,
            pending_import: detect.pending_import,
            notice_dismissed: detect.notice_dismissed,
            groups: Vec::with_capacity(legacy.groups.len()),
            summary: LegacyImportSummary::default(),
        },
        importable: Vec::new(),
        unrecoverable: Vec::new(),
    };
    let mut summary = LegacyImportSummary {
        groups: legacy.groups.len(),
        members: legacy.groups.iter().map(|group| group.members.len()).sum(),
        ..LegacyImportSummary::default()
    };

    for (index, group) in legacy.groups.iter().enumerate() {
        let members = group.members.len();
        let pairs = group.pair_bases.len();
        let mut entry = LegacyGroupPreview {
            group_id: group.id.clone(),
            variant: group.variant,
            created_at: group.created_at,
            members,
            pair_bases: pairs,
            recoverable_baselines: 0,
            class: LegacyGroupClass::Conflict,
            reason: String::new(),
        };

        if let Some(reason) = problems.get(&index) {
            entry.reason = reason.clone();
            summary.conflict += 1;
            plan.preview.groups.push(entry);
            continue;
        }
        if let Some(existing) = store
            .groups
            .iter()
            .find(|candidate| candidate.id == group.id)
        {
            if groups_equivalent(group, existing) {
                entry.class = LegacyGroupClass::Exists;
                entry.reason = "新版里已有内容一致的组，已跳过（幂等）".to_string();
                summary.exists += 1;
            } else {
                entry.reason =
                    "新版里已有同 id 但内容不同的组，已整体跳过并保留现有数据".to_string();
                summary.conflict += 1;
            }
            plan.preview.groups.push(entry);
            continue;
        }
        if let Some(conflict) = identity_conflict(group, &new_identities) {
            entry.reason = conflict;
            summary.conflict += 1;
            plan.preview.groups.push(entry);
            continue;
        }

        // 成员与可证明的同步进度一起装配；不可证明的配对逐条记账。
        let mut members_out = group.members.clone();
        for member in members_out.iter_mut() {
            if member.variant.is_none() {
                member.variant = Some(group.variant);
            }
        }
        let mut baselines: Vec<(String, NormalizedContent)> = Vec::new();
        let mut proven: Vec<PairBase> = Vec::new();
        let mut first_failure: Option<String> = None;
        let mut pair_conflict: Option<String> = None;
        // 配对结果先记在局部：整组因冲突跳过时，这些数字不该进汇总（否则界面会显示
        // 「恢复了 N 处进度」，而实际一处都没写）。
        let mut unrecoverable_pairs = 0usize;
        for pair in group.pair_bases.iter() {
            match recover_pair(ctx, group, pair) {
                PairOutcome::Proven {
                    baseline_ref,
                    normalized,
                } => {
                    proven.push(PairBase {
                        member_ids: pair.member_ids.clone(),
                        baseline_ref: baseline_ref.clone(),
                        normalization_version: NORMALIZATION_VERSION,
                    });
                    baselines.push((baseline_ref, normalized));
                }
                PairOutcome::Unrecoverable(reason) => {
                    unrecoverable_pairs += 1;
                    first_failure.get_or_insert(reason);
                }
                PairOutcome::Conflict(reason) => {
                    pair_conflict.get_or_insert(reason);
                }
            }
        }

        if let Some(reason) = pair_conflict {
            // 基线引用与新版已有进度冲突：写进去会覆盖别人的共同基线，只能整组跳过。
            entry.reason = format!("{reason}，已整体跳过并保留现有数据");
            summary.conflict += 1;
            plan.preview.groups.push(entry);
            continue;
        }

        summary.unrecoverable_baselines += unrecoverable_pairs;
        entry.recoverable_baselines = proven.len();
        summary.recoverable_baselines += proven.len();

        let planned = PlannedGroup {
            group: LinkGroup {
                id: group.id.clone(),
                variant: group.variant,
                created_at: group.created_at,
                members: members_out,
                pair_bases: proven,
            },
            baselines,
        };
        match first_failure {
            None => {
                entry.class = LegacyGroupClass::Importable;
                entry.reason = if pairs == 0 {
                    "可以导入（这组没有配对同步进度需要恢复）".to_string()
                } else {
                    "可以导入：旧同步进度已用成员正文逐行验证".to_string()
                };
                summary.importable += 1;
                summary.importable_members += members;
                plan.importable.push(planned);
            }
            Some(reason) => {
                // 成员关系与「仍能证明的那几对」照旧写入，只把证明不了的部分明确记账。
                entry.class = LegacyGroupClass::BaselineUnrecoverable;
                entry.reason =
                    format!("{reason}；关联关系可以保留，但这一对的历史同步进度不可恢复");
                summary.baseline_unrecoverable += 1;
                plan.unrecoverable.push(planned);
            }
        }
        plan.preview.groups.push(entry);
    }

    plan.preview.summary = summary;
    Ok(plan)
}

// ---------------------------------------------------------------------------
// 结构一致性与等价判定
// ---------------------------------------------------------------------------

/// 旧主表自身的结构问题：返回「组下标 → 理由」。
///
/// 这一层的错误**不是**新版的问题，而是旧数据本身不自洽（手工改过 / 写坏过）：
/// 这类组一旦导入会让 `validate_store` 拒绝整次写入，所以必须先在这里挑出来。
fn legacy_structure_problems(legacy: &LegacyStoreFile) -> HashMap<usize, String> {
    let mut problems: HashMap<usize, String> = HashMap::new();
    let mut group_ids: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut identities: HashMap<(String, String, String), Vec<usize>> = HashMap::new();
    for (index, group) in legacy.groups.iter().enumerate() {
        if group.id.trim().is_empty() {
            problems.insert(index, "旧记录里这一组没有组 id，无法导入".to_string());
        }
        group_ids.entry(group.id.as_str()).or_default().push(index);
        if group.members.is_empty() {
            problems
                .entry(index)
                .or_insert_with(|| "旧记录里这一组没有任何成员，无法导入".to_string());
        }
        let mut member_ids = HashSet::new();
        let mut active_uids = HashSet::new();
        for member in group.members.iter() {
            if member.member_id.trim().is_empty()
                || member.uid.trim().is_empty()
                || member.session_id.trim().is_empty()
            {
                problems
                    .entry(index)
                    .or_insert_with(|| "旧记录里有成员缺少 id 或账号信息，无法导入".to_string());
            }
            if !member_ids.insert(member.member_id.as_str()) {
                problems
                    .entry(index)
                    .or_insert_with(|| "旧记录里同一组出现重复成员，无法导入".to_string());
            }
            let variant = member_variant(group, member);
            identities
                .entry((
                    variant.as_str().to_string(),
                    member.uid.clone(),
                    member.session_id.clone(),
                ))
                .or_default()
                .push(index);
            if member.state == MemberState::Active && !active_uids.insert(member.uid.as_str()) {
                problems.entry(index).or_insert_with(|| {
                    "旧记录里同一组同一账号有多条有效成员，无法导入".to_string()
                });
            }
        }
    }
    for (group_id, indexes) in group_ids {
        if indexes.len() > 1 {
            for index in indexes {
                problems
                    .entry(index)
                    .or_insert_with(|| format!("旧记录里组 {group_id} 重复出现，无法导入"));
            }
        }
    }
    for (_, indexes) in identities {
        if indexes.len() > 1 {
            for index in indexes {
                problems
                    .entry(index)
                    .or_insert_with(|| "旧记录里有会话同时属于多个组，无法导入".to_string());
            }
        }
    }
    problems
}

/// 身份键：`(档位, 账号 uid, 会话 id)`——与 `validate_store` 的唯一性口径一致。
type IdentityKey = (String, String, String);

fn identity_of(group: &LinkGroup, member: &LinkMember) -> IdentityKey {
    (
        member_variant(group, member).as_str().to_string(),
        member.uid.clone(),
        member.session_id.clone(),
    )
}

/// 新版主表里的身份 → 组 id。
fn identity_index(store: &LinkStore) -> HashMap<IdentityKey, String> {
    let mut index = HashMap::new();
    for group in store.groups.iter() {
        for member in group.members.iter() {
            index.insert(identity_of(group, member), group.id.clone());
        }
    }
    index
}

/// 身份冲突：任一成员已被新版**别的**组占用就不能导入（否则会撞 `validate_store`）。
fn identity_conflict(
    group: &LinkGroup,
    new_identities: &HashMap<IdentityKey, String>,
) -> Option<String> {
    for member in group.members.iter() {
        if let Some(owner) = new_identities.get(&identity_of(group, member)) {
            if *owner != group.id {
                return Some(format!(
                    "会话 {} 已属于新版里另一个组，已整体跳过并保留现有数据",
                    member.session_id
                ));
            }
        }
    }
    None
}

/// 两组是否内容等价（组 id 相同前提下比较成员与配对引用）。
fn groups_equivalent(a: &LinkGroup, b: &LinkGroup) -> bool {
    if a.id != b.id || a.variant != b.variant {
        return false;
    }
    if member_fingerprints(a) != member_fingerprints(b) {
        return false;
    }
    pair_refs(a) == pair_refs(b)
}

fn member_fingerprints(group: &LinkGroup) -> HashSet<(IdentityKey, String, String)> {
    group
        .members
        .iter()
        .map(|member| {
            (
                identity_of(group, member),
                member.state.as_str().to_string(),
                member.member_id.clone(),
            )
        })
        .collect()
}

fn pair_refs(group: &LinkGroup) -> HashSet<(String, String, String)> {
    group
        .pair_bases
        .iter()
        .map(|pair| {
            let key = pair_key(&pair.member_ids[0], &pair.member_ids[1]);
            (key.0, key.1, pair.baseline_ref.clone())
        })
        .collect()
}
