use super::*;
use crate::modules::session_link::{
    save_operation, OpPhase, OperationMember, RecoveryIssue, TemporaryFileIssue, OPERATION_VERSION,
};

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "wb_shift_orchestrate_{}_{name}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn paths(&self) -> SessionPaths {
        SessionPaths {
            store_root: self.0.join("store"),
            data_root: self.0.join("data"),
            link_namespace: crate::modules::session::LinkNamespace::WorkBuddy,
            auth_file: self.0.join("auth.info"),
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 测试用操作记录：只关心 id、阶段与失败原因。
fn operation(id: &str, phase: OpPhase, error: Option<&str>, created_at: i64) -> Operation {
    Operation {
        version: OPERATION_VERSION,
        operation_id: id.to_string(),
        kind: "sync".to_string(),
        variant: WbVariant::Cn,
        source_variant: None,
        group_id: "g-1".to_string(),
        source: OperationMember {
            account_id: None,
            uid: "uid-a".to_string(),
            session_id: "sess-1".to_string(),
        },
        target: OperationMember {
            account_id: None,
            uid: "uid-b".to_string(),
            session_id: "sess-b".to_string(),
        },
        expected_content_digest: "digest".to_string(),
        expected_record_count: 1,
        phase,
        backup: None,
        lifecycle_version: None,
        cleanup_state: None,
        last_error: error.map(str::to_string),
        aux_skipped: false,
        dropped_lines: Vec::new(),
        created_at,
        updated_at: created_at,
    }
}

fn report_with(retryable: bool) -> RecoveryReport {
    RecoveryReport {
        recovered: Vec::new(),
        abandoned: Vec::new(),
        temporary_files: Vec::new(),
        needs_recovery: vec![RecoveryIssue {
            operation_id: "op-1".to_string(),
            reason: "目标内容与操作记录不一致，已停止恢复".to_string(),
            retryable,
        }],
    }
}

/// 中间产物被改动/丢失（不可重试）→ 暂停启动；可重试的失败不阻断。
#[test]
fn recovery_blocks_startup_only_for_unrecoverable_issues() {
    assert!(recovery_blocks_startup(&report_with(false)));
    assert!(!recovery_blocks_startup(&report_with(true)));
    assert!(!recovery_blocks_startup(&RecoveryReport::default()));
    let blocking = recovery_blocking_detail(&report_with(false));
    assert!(blocking.contains("op-1"), "{blocking}");
    assert!(blocking.contains("已停止恢复"), "{blocking}");
    assert!(recovery_blocking_detail(&report_with(true)).is_empty());
}

/// 恢复报告投影：三类结果与不可重试标记都要能被前端看到。
#[test]
fn recovery_report_projection_carries_all_categories() {
    let mut report = report_with(false);
    report.recovered.push("op-2".to_string());
    report.abandoned.push("op-3".to_string());
    let value = recovery_report_json(&report);
    assert_eq!(value["recovered"], 1);
    assert_eq!(value["abandoned"], 1);
    assert_eq!(value["needsRecovery"][0]["operationId"], "op-1");
    assert_eq!(value["needsRecovery"][0]["retryable"], false);
    assert_eq!(value["temporaryFiles"], json!([]));
}

/// 只有临时备份残留时也不能当成「恢复什么都没做」：宿主必须把 sessionRecovery 带给前端。
#[test]
fn recovery_is_not_empty_when_only_temporary_files_remain() {
    let mut report = RecoveryReport::default();
    report
        .temporary_files
        .push(TemporaryFileIssue::cleanup_pending(
            "op-cleanup".to_string(),
            Some("sess-1".to_string()),
            Some("标题".to_string()),
            "临时目录删除失败：权限不足".to_string(),
        ));
    assert!(!report.is_empty());
    assert!(report.is_clean(), "待清理不得变成启动阻断");
    let value = recovery_report_json(&report);
    assert_eq!(value["temporaryFiles"][0]["operationId"], "op-cleanup");
    assert_eq!(value["temporaryFiles"][0]["state"], "cleanupPending");
    assert_eq!(value["temporaryFiles"][0]["sessionId"], "sess-1");
    assert_eq!(value["temporaryFiles"][0]["title"], "标题");
}

/// 本次新留下的未完成写入必须被识别出来：历史残留不算在本次头上，已完成的也不算。
#[test]
fn newly_unfinished_writes_only_counts_this_switch() {
    let dir = TempDir::new("pending-writes");
    let paths = dir.paths();
    // 历史残留（切换开头已尝试恢复，可重试类不阻断）。
    save_operation(
        &paths,
        &operation("op-old", OpPhase::BodyWritten, Some("映射库暂不可用"), 1),
    )
    .unwrap();
    let before = pending_operation_ids(&paths, WbVariant::Cn);
    assert_eq!(before.len(), 1);

    // 本次复制/同步新产生一条未完成操作。
    save_operation(
        &paths,
        &operation(
            "op-new",
            OpPhase::DbWritten,
            Some("目标会话记录更新失败"),
            2,
        ),
    )
    .unwrap();
    let created = newly_unfinished_writes(
        &before,
        session_link::pending_operations(&paths, WbVariant::Cn),
    );
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].operation_id, "op-new");
    let detail = unfinished_writes_detail(&created);
    assert!(detail.contains("目标会话记录更新失败"), "{detail}");

    // 已完成的写入不算未完成；没有失败原因时退化为操作 id。
    save_operation(&paths, &operation("op-done", OpPhase::Completed, None, 3)).unwrap();
    let created = newly_unfinished_writes(
        &BTreeSet::new(),
        session_link::pending_operations(&paths, WbVariant::Cn),
    );
    assert_eq!(
        created
            .iter()
            .map(|operation| operation.operation_id.as_str())
            .collect::<Vec<_>>(),
        vec!["op-old", "op-new"],
        "按创建时间排序，且不含已完成操作"
    );
    assert!(
        unfinished_writes_detail(&[operation("op-bare", OpPhase::Prepared, None, 4)])
            .contains("op-bare")
    );

    // 别的档位的未完成写入不算在本档位头上。
    let mut other = operation("op-ai", OpPhase::Prepared, Some("待恢复"), 5);
    other.variant = WbVariant::Ai;
    save_operation(&paths, &other).unwrap();
    assert!(!pending_operation_ids(&paths, WbVariant::Cn).contains("op-ai"));
}

/// restart=false 携带同步意图 → 与复制同样显式拒绝，且契约与成功路径同形。
#[test]
fn session_writes_without_restart_are_rejected_explicitly() {
    let (copy, sync, archive) = reject_session_writes_without_restart(false, true, false);
    assert!(copy.is_none());
    assert!(archive.is_none());
    let sync = sync.expect("携带同步意图必须给出拒绝报告");
    assert_eq!(sync["errors"][0]["error"], SYNC_WITHOUT_RESTART_MESSAGE);
    assert!(sync["errors"][0]["error"]
        .as_str()
        .unwrap()
        .contains("restart=false"));
    assert!(sync["synced"].as_array().unwrap().is_empty());
    assert!(sync["skipped"].as_array().unwrap().is_empty());

    // 两种意图同时存在：各自拒绝，互不吞掉。
    let (copy, sync, _) = reject_session_writes_without_restart(true, true, false);
    assert_eq!(copy.unwrap()["error"], COPY_WITHOUT_RESTART_MESSAGE);
    assert_eq!(
        sync.unwrap()["errors"][0]["error"],
        SYNC_WITHOUT_RESTART_MESSAGE
    );

    // 都没有写入意图：不产生任何报告（保持原有语义）。
    let (copy, sync, archive) = reject_session_writes_without_restart(false, false, false);
    assert!(copy.is_none() && sync.is_none() && archive.is_none());
}

/// issue #61：归档补齐同样是会话写入，`restart=false` 时必须显式拒绝而不是静默忽略。
///
/// 回执形状与成功路径一致（`attempted` + 四个数组），前端不必为拒绝分支写第二套解析。
#[test]
fn claim_archive_without_restart_is_rejected_explicitly() {
    let (copy, sync, archive) = reject_session_writes_without_restart(false, false, true);
    assert!(copy.is_none() && sync.is_none());
    let archive = archive.expect("携带补归档意图必须给出拒绝报告");
    assert_eq!(
        archive["errors"][0]["error"],
        ARCHIVE_WITHOUT_RESTART_MESSAGE
    );
    assert_eq!(archive["attempted"], 0);
    for key in ["archived", "pending", "skipped", "temporaryFiles"] {
        assert_eq!(archive[key], json!([]), "{key} 必须是空数组：{archive}");
    }

    // 三种意图同时存在：三条拒绝各自独立，互不吞掉。
    let (copy, sync, archive) = reject_session_writes_without_restart(true, true, true);
    assert!(copy.is_some() && sync.is_some() && archive.is_some());
}
