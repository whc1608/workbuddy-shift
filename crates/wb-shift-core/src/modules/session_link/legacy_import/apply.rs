//! 旧版关联导入的**两阶段提交**与中断恢复。
//!
//! ## 落盘顺序（不可交换）
//!
//! 1. 先写中间态标记 `session-links/legacy-import-pending.json`（durable）；
//! 2. 再写每一份配对基线（每份自洽、各自原子写）；
//! 3. 最后在一次 `with_link_store_write` 里把组提交进主表。
//!
//! 这样「主表里出现的基线引用」一定已经有对应文件——反过来（先写主表）会在中断时留下
//! **活跃的悬空引用**，判定与同步都会卡在「上次一致的内容不可用」。
//!
//! ## 中断之后
//!
//! 中断点只可能落在 2 与 3 之间：主表还没有这些组，基线文件已经在盘上。此时
//! - 中间态标记仍在 → `link_store::has_unfinished_traces` 不会把「有基线、没主表」
//!   当成不明残片把整库锁死（否则用户只能手工删文件，删掉的正是他刚导入的进度）；
//! - 重跑导入时这些组仍然「不在主表里」，于是重新算一遍计划并重新写一遍同样的基线
//!   （同 ref 覆盖写等价），再提交主表。**计数不叠加**：已经提交过的组会归入 `exists`
//!   而不再计入导入数；
//! - 提交成功后标记被删除，中间态结束。
//!
//! ## 笔数不叠加
//!
//! 计划里的组都带旧数据的组 id，提交前再查一次主表：已经有了就跳过（不计入导入数）。
//! 因此「同一份导入连点两次」的第二次结果是 `importedGroups = 0`、`alreadyPresentGroups`
//! 等于组总数，而不是把同一批组写两遍。

use super::preview::{build_plan, PlannedGroup};
use super::LegacyImportContext;
use crate::modules::config::{atomic_write, now_ms};
use crate::modules::session::SessionPaths;
use crate::modules::session_backup;
use crate::modules::session_link::{
    member_variant, save_baseline, with_link_store_write, LinkGroup,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// 中间态标记的格式版本。
pub const LEGACY_IMPORT_PENDING_VERSION: u32 = 1;
/// 「稍后再看」记录的格式版本。
const LEGACY_IMPORT_NOTICE_VERSION: u32 = 1;

/// 中间态标记内容：说明「这批基线是本工具写的、还没提交」。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingImport {
    pub version: u32,
    pub created_at: i64,
    /// 本次计划写入的组数（只用于展示与排障）。
    pub groups: usize,
    /// 本次计划写入的成员数。
    pub members: usize,
    /// 本次已/将写盘的基线引用。
    pub baseline_refs: Vec<String>,
}

impl PendingImport {
    /// 文件存在但读不懂时的占位值（仍然算「有中间态」：宁可提示重试，不假装没有）。
    fn unreadable() -> Self {
        Self {
            version: 0,
            created_at: 0,
            groups: 0,
            members: 0,
            baseline_refs: Vec::new(),
        }
    }
}

/// 读取中间态标记；文件不存在返回 `None`。
pub fn pending_import(paths: &SessionPaths) -> Option<PendingImport> {
    let text = std::fs::read_to_string(paths.legacy_import_pending_file()).ok()?;
    Some(
        serde_json::from_str::<PendingImport>(&text)
            .unwrap_or_else(|_| PendingImport::unreadable()),
    )
}

/// 用户是否已经点过「稍后再看」。
pub fn notice_dismissed(paths: &SessionPaths) -> bool {
    let Ok(text) = std::fs::read_to_string(paths.legacy_import_notice_file()) else {
        return false;
    };
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(value) => value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|version| version == u64::from(LEGACY_IMPORT_NOTICE_VERSION)),
        Err(_) => false,
    }
}

/// 记下「稍后再看」；只影响是否再主动提示，不影响能否导入。
pub fn dismiss_notice(paths: &SessionPaths) -> Result<(), String> {
    let payload = serde_json::json!({
        "version": LEGACY_IMPORT_NOTICE_VERSION,
        "dismissedAt": now_ms(),
    });
    let file = paths.legacy_import_notice_file();
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let content = serde_json::to_string_pretty(&payload).map_err(|error| error.to_string())?;
    atomic_write(&file, &content).map_err(|error| format!("保存导入提示状态失败：{error}"))
}

/// 导入选项：是否连「历史进度不可恢复」的组一起导入（默认由前端显式传）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyImportOptions {
    pub import_unrecoverable: bool,
}

impl Default for LegacyImportOptions {
    fn default() -> Self {
        Self {
            import_unrecoverable: true,
        }
    }
}

/// 执行回执。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyImportReport {
    pub imported_groups: usize,
    pub imported_members: usize,
    pub imported_baselines: usize,
    /// 因为新版已有等价内容而跳过的组数（幂等口径）。
    pub already_present_groups: usize,
    /// 因为冲突而整体跳过的组数。
    pub conflict_groups: usize,
    /// 历史进度不可恢复的组数（其中已导入的计入 `importedGroups`）。
    pub unrecoverable_groups: usize,
    /// 无法证明、没有写入的同步进度条数。
    pub unrecoverable_baselines: usize,
    /// 本次完全没有写入的组数（已存在 + 冲突 + 未选中的不可恢复组）。
    pub skipped_groups: usize,
    /// 本次完全没有写入的成员数。
    pub skipped_members: usize,
    /// 是否清掉了上次中断留下的中间态标记。
    pub pending_cleared: bool,
}

/// 执行导入：内部重新算一遍计划（不信任前端传来的分类），按确认的类别写入。
pub fn apply(
    ctx: &LegacyImportContext,
    options: LegacyImportOptions,
) -> Result<LegacyImportReport, String> {
    let plan = build_plan(ctx)?;
    let summary = plan.preview.summary.clone();
    let mut report = LegacyImportReport {
        already_present_groups: summary.exists,
        conflict_groups: summary.conflict,
        unrecoverable_groups: summary.baseline_unrecoverable,
        unrecoverable_baselines: summary.unrecoverable_baselines,
        ..LegacyImportReport::default()
    };

    let mut selected: Vec<PlannedGroup> = plan.importable;
    if options.import_unrecoverable {
        selected.extend(plan.unrecoverable);
    }

    if selected.is_empty() {
        // 没有要写的组：只有在主表已经存在时才能清标记——主表缺失时那些基线还解释不了。
        if ctx.store.session_links_file().is_file() {
            report.pending_cleared = clear_pending(&ctx.store)?;
        }
        report.skipped_groups = summary.groups;
        report.skipped_members = summary.members;
        return Ok(report);
    }

    stage_pending(&ctx.store, &selected)?;

    let mut staged_refs: Vec<String> = Vec::new();
    let mut imported_groups = 0usize;
    let mut imported_members = 0usize;
    let mut imported_baselines = 0usize;
    let outcome = with_link_store_write(&ctx.store, |store| {
        for planned in selected.iter() {
            if store
                .groups
                .iter()
                .any(|group| group.id == planned.group.id)
            {
                continue;
            }
            if has_identity_collision(store, &planned.group) {
                continue;
            }
            for (reference, normalized) in planned.baselines.iter() {
                save_baseline(&ctx.store, reference, normalized)?;
                staged_refs.push(reference.clone());
                imported_baselines += 1;
            }
            imported_groups += 1;
            imported_members += planned.group.members.len();
            store.groups.push(planned.group.clone());
        }
        Ok(())
    });

    match outcome {
        Ok(()) => {
            // 标记清理失败不该让「已成功写入」变成一条错误回执：数据已经落盘，重复导入
            // 会归入「已存在」，而残留的标记会让下次预览提示「上次没走完」，再点一次即可
            // 自愈（`pending_cleared` 因此如实体现在回执里）。
            report.pending_cleared = clear_pending(&ctx.store).unwrap_or(false);
        }
        Err(error) => {
            // 一份基线都没写（本次什么都没留下）→ 中间态没有存在的必要；
            // 写过 → 保留标记，让下次重跑能解释盘上的基线文件。
            //
            // 这两步的失败**不得**盖掉真正的错误：标记写不动时它仍是「pending」，
            // 方向是安全的（只会多提示一次「上次没走完」），而用户最需要看到的是
            // 主表为什么没写成。
            if staged_refs.is_empty() {
                let _ = clear_pending(&ctx.store);
            } else {
                let _ = update_pending(&ctx.store, &staged_refs);
            }
            return Err(error);
        }
    }

    report.imported_groups = imported_groups;
    report.imported_members = imported_members;
    report.imported_baselines = imported_baselines;
    report.skipped_groups = summary.groups.saturating_sub(imported_groups);
    report.skipped_members = summary.members.saturating_sub(imported_members);
    Ok(report)
}

/// 写中间态标记（在任何基线落盘**之前**）。
fn stage_pending(paths: &SessionPaths, selected: &[PlannedGroup]) -> Result<(), String> {
    let marker = PendingImport {
        version: LEGACY_IMPORT_PENDING_VERSION,
        created_at: now_ms(),
        groups: selected.len(),
        members: selected
            .iter()
            .map(|planned| planned.group.members.len())
            .sum(),
        baseline_refs: selected
            .iter()
            .flat_map(|planned| {
                planned
                    .baselines
                    .iter()
                    .map(|(reference, _)| reference.clone())
            })
            .collect(),
    };
    write_pending(paths, &marker)
}

/// 失败路径：用「实际写过的引用」更新标记，避免标记里的清单与盘上不一致。
fn update_pending(paths: &SessionPaths, staged_refs: &[String]) -> Result<(), String> {
    let groups = pending_import(paths).map_or(0, |marker| marker.groups);
    let marker = PendingImport {
        version: LEGACY_IMPORT_PENDING_VERSION,
        created_at: now_ms(),
        groups,
        members: 0,
        baseline_refs: staged_refs.to_vec(),
    };
    write_pending(paths, &marker)
}

fn write_pending(paths: &SessionPaths, marker: &PendingImport) -> Result<(), String> {
    let file = paths.legacy_import_pending_file();
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let content = serde_json::to_string_pretty(marker).map_err(|error| error.to_string())?;
    // durable：标记必须先于基线落盘（中断后靠它解释盘上的基线文件）。
    session_backup::durable_write_str(&file, &content)
        .map_err(|error| format!("保存导入中间态失败：{error}"))
}

/// 删除中间态标记；返回「原来是否存在（因而被清掉）」。
fn clear_pending(paths: &SessionPaths) -> Result<bool, String> {
    let file = paths.legacy_import_pending_file();
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("清理导入中间态失败：{error}")),
    }
}

/// 提交前再查一次身份占用（与预览同一口径，防止计划算完到提交之间被别处写入）。
fn has_identity_collision(
    store: &crate::modules::session_link::LinkStore,
    group: &LinkGroup,
) -> bool {
    if store.groups.iter().any(|existing| existing.id == group.id) {
        return true;
    }
    let occupied: HashSet<(String, String, String)> = store
        .groups
        .iter()
        .flat_map(|existing| {
            existing.members.iter().map(move |member| {
                (
                    member_variant(existing, member).as_str().to_string(),
                    member.uid.clone(),
                    member.session_id.clone(),
                )
            })
        })
        .collect();
    group.members.iter().any(|member| {
        occupied.contains(&(
            member_variant(group, member).as_str().to_string(),
            member.uid.clone(),
            member.session_id.clone(),
        ))
    })
}
