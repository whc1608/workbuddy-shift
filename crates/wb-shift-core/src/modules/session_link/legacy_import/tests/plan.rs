// ---------------------------------------------------------------------------
// 1. 旧算法自洽 + 「不能直接按新版读」的回归
// ---------------------------------------------------------------------------

#[test]
fn legacy_baseline_self_consistency_uses_old_algorithm() {
    let env = Env::new("self_consistent");
    env.write_content("sess-a", 3);
    env.write_legacy_baseline("ref-1", "sess-a", 2);

    let record = read_legacy_baseline(&env.legacy_root, "ref-1").expect("旧基线应自洽");
    assert_eq!(record.record_count, 2);
    assert_eq!(record.line_digests.len(), 2);

    // 篡改总摘要 → 旧算法自洽校验必须失败。
    let path = env.legacy_baseline_path("ref-1");
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("读旧基线")).expect("解析");
    value["totalDigest"] = json!("deadbeef");
    std::fs::write(&path, serde_json::to_string(&value).expect("序列化")).expect("写回");
    assert!(
        read_legacy_baseline(&env.legacy_root, "ref-1").is_none(),
        "总摘要与行摘要对不上时必须判为不可用"
    );
}

#[test]
fn legacy_baseline_is_not_readable_as_current_format() {
    let env = Env::new("format_gap");
    env.write_content("sess-a", 3);
    env.write_legacy_baseline("ref-1", "sess-a", 2);

    // 把旧基线原样放进新版基线目录：当前实现必须读不出来（这正是需要导入的原因）。
    let target = env
        .paths
        .baselines_dir()
        .join("ref-1.json");
    std::fs::create_dir_all(env.paths.baselines_dir()).expect("创建新版基线目录");
    std::fs::copy(env.legacy_baseline_path("ref-1"), &target).expect("复制旧基线");
    assert!(
        load_baseline(&env.paths, "ref-1").is_none(),
        "旧格式基线在当前的归一化规则下必然不可验证"
    );
    std::fs::remove_file(&target).expect("清理");

    // 同一份正文，两侧的行摘要（含本副本 id 的行）与总摘要都必须不同。
    let text = std::fs::read_to_string(env.content_path("sess-a")).expect("读正文");
    let old = legacy_line_digests(&text, "sess-a").expect("旧归一化");
    let current = crate::modules::session_link::normalize_jsonl(&text, "sess-a")
        .expect("当前归一化")
        .line_digests;
    assert_ne!(old, current, "占位符不同 → 行摘要必然不同");
}

// ---------------------------------------------------------------------------
// 2. 可导入组：成员关系 + 同步进度都能读回来
// ---------------------------------------------------------------------------

#[test]
fn importable_group_imports_members_and_baseline() {
    let env = Env::new("importable");
    env.write_content("sess-a", 3);
    env.write_content("sess-b", 3);
    env.write_legacy_baseline("ref-1", "sess-a", 2);
    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a"), member("m-b", "uid-b", "sess-b")],
        vec![pair("m-a", "m-b", "ref-1")],
    )]);

    let preview = super::preview(&env.ctx()).expect("预览");
    assert!(preview.found);
    assert_eq!(class_of(&preview, "g-1"), LegacyGroupClass::Importable);
    assert_eq!(preview.summary.importable, 1);
    assert_eq!(preview.summary.importable_members, 2);
    assert_eq!(preview.summary.recoverable_baselines, 1);

    let report = super::apply(&env.ctx(), LegacyImportOptions::default()).expect("导入");
    assert_eq!(report.imported_groups, 1);
    assert_eq!(report.imported_members, 2);
    assert_eq!(report.imported_baselines, 1);
    assert_eq!(report.unrecoverable_baselines, 0);
    assert!(report.pending_cleared, "成功后要清掉中间态标记");

    let store = env.store();
    validate_store(&store).expect("导入后的主表必须满足不变量");
    let group = store.groups.iter().find(|g| g.id == "g-1").expect("组已导入");
    assert_eq!(group.members.len(), 2);
    assert_eq!(group.variant, WbVariant::Cn);
    assert!(group
        .members
        .iter()
        .all(|member| member.variant == Some(WbVariant::Cn)));

    // 同步进度能按当前规则读回来（旧摘要已重算成新摘要，行数不变）。
    match load_pair_baseline(&env.paths, group, "m-a", "m-b") {
        BaselineState::Ready(record) => {
            assert_eq!(record.record_count, 2);
            assert_eq!(record.normalization_version, 1);
        }
        other => panic!("同步进度应可读：{other:?}"),
    }
    assert!(!env.paths.legacy_import_pending_file().is_file());
}

// ---------------------------------------------------------------------------
// 3. 历史进度不可恢复的两种成因
// ---------------------------------------------------------------------------

#[test]
fn missing_baseline_file_keeps_members_and_reports_unrecoverable() {
    let env = Env::new("missing_baseline");
    env.write_content("sess-a", 2);
    env.write_content("sess-b", 2);
    // 不写旧基线文件：只剩配对引用。
    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a"), member("m-b", "uid-b", "sess-b")],
        vec![pair("m-a", "m-b", "ref-missing")],
    )]);

    let preview = super::preview(&env.ctx()).expect("预览");
    assert_eq!(
        class_of(&preview, "g-1"),
        LegacyGroupClass::BaselineUnrecoverable
    );
    assert_eq!(preview.summary.unrecoverable_baselines, 1);
    assert_eq!(preview.summary.recoverable_baselines, 0);

    let report = super::apply(&env.ctx(), LegacyImportOptions::default()).expect("导入");
    assert_eq!(report.imported_groups, 1, "成员关系仍要保留");
    assert_eq!(report.imported_members, 2);
    assert_eq!(report.imported_baselines, 0);
    assert_eq!(report.unrecoverable_groups, 1);
    assert_eq!(report.unrecoverable_baselines, 1);

    let store = env.store();
    validate_store(&store).expect("只导成员后也必须自洽");
    let group = store.groups.iter().find(|g| g.id == "g-1").expect("组已导入");
    assert!(group.pair_bases.is_empty(), "证明不了的进度不得写入");
}

#[test]
fn diverged_content_makes_progress_unrecoverable() {
    let env = Env::new("diverged");
    env.write_content("sess-a", 3);
    env.write_content("sess-b", 3);
    env.write_legacy_baseline("ref-1", "sess-a", 2);
    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a"), member("m-b", "uid-b", "sess-b")],
        vec![pair("m-a", "m-b", "ref-1")],
    )]);
    // 两侧正文的首行都被改写：旧基线不再是任何一方的有序前缀。
    for session in ["sess-a", "sess-b"] {
        std::fs::write(
            env.content_path(session),
            format!("{{\"type\":\"user\",\"sessionId\":\"{session}\",\"text\":\"改过了\"}}\n"),
        )
        .expect("改写正文");
    }

    let preview = super::preview(&env.ctx()).expect("预览");
    assert_eq!(
        class_of(&preview, "g-1"),
        LegacyGroupClass::BaselineUnrecoverable
    );
    let report = super::apply(&env.ctx(), LegacyImportOptions::default()).expect("导入");
    assert_eq!(report.imported_groups, 1);
    assert_eq!(report.imported_baselines, 0);
    assert_eq!(env.store().groups[0].pair_bases.len(), 0);
}

#[test]
fn unrecoverable_groups_can_be_skipped_by_choice() {
    let env = Env::new("skip_unrecoverable");
    env.write_content("sess-a", 2);
    env.write_content("sess-b", 2);
    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a"), member("m-b", "uid-b", "sess-b")],
        vec![pair("m-a", "m-b", "ref-missing")],
    )]);

    let report = super::apply(
        &env.ctx(),
        LegacyImportOptions {
            import_unrecoverable: false,
        },
    )
    .expect("导入");
    assert_eq!(report.imported_groups, 0);
    assert_eq!(report.skipped_groups, 1);
    assert_eq!(report.skipped_members, 2);
    assert!(env.store().groups.is_empty(), "用户拒绝后不得写入任何组");
}

// ---------------------------------------------------------------------------
// 4. 幂等与冲突
// ---------------------------------------------------------------------------
