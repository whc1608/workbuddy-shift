//! 单个配对基线的**恢复**：用成员正文证明旧基线，并按当前规则重算。
//!
//! 拆出来只为一件事：这一段是「有损 / 无损」的判定现场，规则细节多（旧摘要算法、
//! 有序前缀证明、按物理行重算），与「分类与计划装配」放在一起会让 `preview.rs`
//! 同时承担两件独立的事（AGENTS.md 第 4 节的文件规模与职责边界）。

use super::detect::{read_legacy_baseline, LegacyBaseline};
use super::LegacyImportContext;
use crate::modules::session::{find_project_jsonl, LinkNamespace, SessionPaths};
use crate::modules::session_link::link_store::safe_baseline_ref;
use crate::modules::session_link::{
    is_ordered_prefix, load_baseline, member_variant, normalize_jsonl, read_content_snapshot,
    total_digest_of, ContentState, LinkGroup, LinkMember, NormalizedContent, PairBase,
    NORMALIZATION_VERSION,
};
use std::path::PathBuf;

// ---------------------------------------------------------------------------
// 单个配对基线的恢复
// ---------------------------------------------------------------------------

pub(super) enum PairOutcome {
    Proven {
        baseline_ref: String,
        normalized: NormalizedContent,
    },
    Unrecoverable(String),
    Conflict(String),
}

pub(super) fn recover_pair(
    ctx: &LegacyImportContext,
    group: &LinkGroup,
    pair: &PairBase,
) -> PairOutcome {
    let Some(reference) = safe_baseline_ref(&pair.baseline_ref) else {
        return PairOutcome::Unrecoverable(
            "旧记录里有一处同步进度引用不合法（可能指向数据目录之外），已丢弃".to_string(),
        );
    };
    if pair.normalization_version != NORMALIZATION_VERSION {
        return PairOutcome::Unrecoverable(format!(
            "旧记录的归一化规则版本 {} 当前不受支持，这对同步进度无法恢复",
            pair.normalization_version
        ));
    }
    let Some(old) = read_legacy_baseline(&ctx.legacy_root, reference) else {
        return PairOutcome::Unrecoverable(
            "旧记录里的一处同步进度文件缺失或已损坏，无法验证".to_string(),
        );
    };
    if old.baseline_ref != reference {
        return PairOutcome::Unrecoverable(
            "旧记录里的一处同步进度与文件名对不上，无法验证".to_string(),
        );
    }

    let mut members: Vec<&LinkMember> = Vec::with_capacity(2);
    for member_id in pair.member_ids.iter() {
        match group
            .members
            .iter()
            .find(|member| member.member_id == *member_id)
        {
            Some(member) => members.push(member),
            None => {
                return PairOutcome::Unrecoverable(
                    "旧记录里的一处同步进度引用了已不在组内的成员，无法恢复".to_string(),
                )
            }
        }
    }

    let mut failure: Option<String> = None;
    for member in members {
        match derive_from_member(ctx, group, member, &old) {
            Ok(normalized) => {
                if let Some(existing) = load_baseline(&ctx.store, reference) {
                    if existing.line_digests != normalized.line_digests {
                        return PairOutcome::Conflict(format!(
                            "旧记录里的同步进度与新版的同名进度内容不同（{reference}）"
                        ));
                    }
                }
                return PairOutcome::Proven {
                    baseline_ref: reference.to_string(),
                    normalized,
                };
            }
            Err(reason) => {
                failure.get_or_insert(reason);
            }
        }
    }
    PairOutcome::Unrecoverable(
        failure.unwrap_or_else(|| "旧记录里的一处同步进度无法用成员正文验证".to_string()),
    )
}

/// 用某个成员的真实正文证明旧基线，并按**当前**归一化规则重算基线内容。
///
/// 两步缺一不可：
/// 1. 旧基线的行摘要必须是该成员正文的**有序前缀**（证明基线不是凭空来的）；
/// 2. 从同一批物理行按当前规则重算摘要（旧标记 `__wb_switch_session_id__` 与
///    总摘要前缀都与当前不同，直接把旧摘要搬过来会永远「不可验证」）。
fn derive_from_member(
    ctx: &LegacyImportContext,
    group: &LinkGroup,
    member: &LinkMember,
    old: &LegacyBaseline,
) -> Result<NormalizedContent, String> {
    let path = locate_content(ctx, group, member)
        .ok_or_else(|| format!("找不到会话 {} 的正文，无法验证同步进度", member.session_id))?;
    let snapshot = match read_content_snapshot(&path, &member.session_id) {
        ContentState::Ready(snapshot) => snapshot,
        ContentState::Missing => {
            return Err(format!(
                "会话 {} 的正文已不存在，无法验证同步进度",
                member.session_id
            ))
        }
        ContentState::Unavailable(reason) => {
            return Err(format!(
                "会话 {} 的正文暂时无法确认（{reason}）",
                member.session_id
            ))
        }
    };
    let legacy_lines = super::detect::legacy_line_digests(&snapshot.text, &member.session_id)?;
    if !is_ordered_prefix(&old.line_digests, &legacy_lines) {
        return Err(format!(
            "会话 {} 的正文已不含旧同步进度，无法验证",
            member.session_id
        ));
    }
    let normalized = normalize_jsonl(&snapshot.text, &member.session_id)?;
    let records = old.record_count;
    if normalized.line_digests.len() < records {
        return Err(format!(
            "会话 {} 的正文比旧同步进度更短，无法验证",
            member.session_id
        ));
    }
    let line_digests = normalized.line_digests[..records].to_vec();
    let comparable_line_digests = normalized.comparable_line_digests[..records].to_vec();
    let total_digest = total_digest_of(&line_digests);
    Ok(NormalizedContent {
        record_count: records,
        line_digests,
        comparable_line_digests,
        total_digest,
    })
}

/// 定位成员的会话正文（按成员自己的档位取数据根）。
fn locate_content(
    ctx: &LegacyImportContext,
    group: &LinkGroup,
    member: &LinkMember,
) -> Option<PathBuf> {
    let root = ctx.data_root_of(member_variant(group, member))?;
    let paths = SessionPaths {
        store_root: PathBuf::new(),
        data_root: root.to_path_buf(),
        auth_file: PathBuf::new(),
        link_namespace: LinkNamespace::WorkBuddy,
    };
    find_project_jsonl(&paths, &member.session_id)
}
