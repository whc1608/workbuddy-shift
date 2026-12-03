// ---------------------------------------------------------------------------
// 4. 幂等、冲突、中断与越界引用
// ---------------------------------------------------------------------------

#[test]
fn second_apply_is_idempotent() {
    let env = Env::new("idempotent");
    env.write_content("sess-a", 3);
    env.write_content("sess-b", 3);
    env.write_legacy_baseline("ref-1", "sess-a", 2);
    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a"), member("m-b", "uid-b", "sess-b")],
        vec![pair("m-a", "m-b", "ref-1")],
    )]);

    let first = super::apply(&env.ctx(), LegacyImportOptions::default()).expect("第一次导入");
    assert_eq!(first.imported_groups, 1);
    let revision_after_first = env.revision();

    let preview = super::preview(&env.ctx()).expect("第二次预览");
    assert_eq!(class_of(&preview, "g-1"), LegacyGroupClass::Exists);

    let second = super::apply(&env.ctx(), LegacyImportOptions::default()).expect("第二次导入");
    assert_eq!(second.imported_groups, 0, "重复导入不得叠加计数");
    assert_eq!(second.imported_members, 0);
    assert_eq!(second.imported_baselines, 0);
    assert_eq!(second.already_present_groups, 1);
    assert_eq!(second.skipped_members, 2);
    assert_eq!(env.revision(), revision_after_first, "没有写入就不该推进 revision");
    assert_eq!(env.store().groups.len(), 1);
}

#[test]
fn group_id_conflict_skips_group_and_keeps_existing_data() {
    let env = Env::new("group_conflict");
    // 新版里已经有同 id 的组，成员不同。
    with_link_store_write(&env.paths, |store| {
        store.groups.push(legacy_group(
            "g-1",
            vec![member("m-existing", "uid-existing", "sess-existing")],
            Vec::new(),
        ));
        Ok(())
    })
    .expect("预置新版组");
    let revision_before = env.revision();

    env.write_content("sess-a", 2);
    env.write_content("sess-b", 2);
    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a"), member("m-b", "uid-b", "sess-b")],
        Vec::new(),
    )]);

    let preview = super::preview(&env.ctx()).expect("预览");
    assert_eq!(class_of(&preview, "g-1"), LegacyGroupClass::Conflict);
    assert_eq!(preview.summary.conflict, 1);

    let report = super::apply(&env.ctx(), LegacyImportOptions::default()).expect("导入");
    assert_eq!(report.imported_groups, 0);
    assert_eq!(report.conflict_groups, 1);

    let store = env.store();
    assert_eq!(store.revision, revision_before, "冲突组不得触发写盘");
    let group = store.groups.iter().find(|g| g.id == "g-1").expect("原组仍在");
    assert_eq!(group.members.len(), 1);
    assert_eq!(group.members[0].uid, "uid-existing", "现有数据必须原样保留");
}

// ---------------------------------------------------------------------------
// 5. 中断、重试与无悬空引用
// ---------------------------------------------------------------------------

#[test]
fn interrupted_import_is_recoverable_without_dangling_refs() {
    let env = Env::new("interrupted");
    env.write_content("sess-a", 3);
    env.write_content("sess-b", 3);
    env.write_legacy_baseline("ref-1", "sess-a", 2);
    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a"), member("m-b", "uid-b", "sess-b")],
        vec![pair("m-a", "m-b", "ref-1")],
    )]);

    // 模拟「基线写完了、主表还没提交」：盘上有基线 + 中间态标记，没有主表。
    let plan_preview = super::preview(&env.ctx()).expect("预览");
    assert_eq!(plan_preview.summary.importable, 1);
    let staged = crate::modules::session_link::normalize_jsonl(
        &std::fs::read_to_string(env.content_path("sess-a")).expect("读正文"),
        "sess-a",
    )
    .expect("当前归一化");
    let lines = staged.line_digests[..2].to_vec();
    save_baseline(
        &env.paths,
        "ref-1",
        &crate::modules::session_link::NormalizedContent {
            record_count: 2,
            line_digests: lines.clone(),
            comparable_line_digests: lines,
            total_digest: crate::modules::session_link::total_digest_of(&staged.line_digests[..2]),
        },
    )
    .expect("写基线");
    std::fs::create_dir_all(
        env.paths
            .legacy_import_pending_file()
            .parent()
            .expect("父目录"),
    )
    .expect("创建中间态目录");
    std::fs::write(
        env.paths.legacy_import_pending_file(),
        serde_json::to_string_pretty(&json!({
            "version": 1,
            "createdAt": 1,
            "groups": 1,
            "members": 2,
            "baselineRefs": ["ref-1"],
        }))
        .expect("序列化"),
    )
    .expect("写中间态标记");

    // 中间态被识别，且**不会**把整库锁成不可写（否则用户只能手工删文件）。
    assert!(super::pending_import(&env.paths).is_some());
    assert!(
        matches!(load_store(&env.paths), StoreState::Missing),
        "有中间态标记时不该判成「不明残片」"
    );
    // 去掉标记后同一现场必须判为不可用：证明豁免确实来自这个标记。
    let marker = env.paths.legacy_import_pending_file();
    let backup = std::fs::read_to_string(&marker).expect("读标记");
    std::fs::remove_file(&marker).expect("删标记");
    assert!(
        matches!(load_store(&env.paths), StoreState::Unavailable(_)),
        "没有标记时「有基线没主表」仍是异常现场"
    );
    std::fs::write(&marker, backup).expect("还原标记");

    // 重跑同一份导入：成功、计数不叠加、没有悬空引用、标记被清掉。
    let report = super::apply(&env.ctx(), LegacyImportOptions::default()).expect("重试导入");
    assert_eq!(report.imported_groups, 1);
    assert_eq!(report.imported_baselines, 1);
    assert!(report.pending_cleared);

    let store = env.store();
    validate_store(&store).expect("重试后的主表必须自洽");
    for group in store.groups.iter() {
        for pair in group.pair_bases.iter() {
            assert!(
                load_baseline(&env.paths, &pair.baseline_ref).is_some(),
                "主表引用的基线必须真实存在（不得留悬空引用）"
            );
        }
    }
    assert!(!env.paths.legacy_import_pending_file().is_file());
}

// ---------------------------------------------------------------------------
// 6. 越界引用与其它宿主
// ---------------------------------------------------------------------------

#[test]
fn baseline_ref_path_traversal_is_rejected() {
    let env = Env::new("traversal");
    env.write_content("sess-a", 2);
    env.write_content("sess-b", 2);
    // 引用指向基线目录之外；同时在该位置放一份「能自洽」的文件，证明拒绝来自引用校验。
    std::fs::create_dir_all(env.legacy_root.join("session-links")).expect("创建目录");
    let escape = env.legacy_root.join("session-links").join("escape.json");
    let text = std::fs::read_to_string(env.content_path("sess-a")).expect("读正文");
    let digests = legacy_line_digests(&text, "sess-a").expect("旧归一化");
    std::fs::write(
        &escape,
        serde_json::to_string_pretty(&json!({
            "version": 1,
            "baselineRef": "../escape",
            "normalizationVersion": 1,
            "createdAt": 1,
            "recordCount": digests.len(),
            "totalDigest": legacy_total_digest_of(&digests),
            "lineDigests": digests,
        }))
        .expect("序列化"),
    )
    .expect("写越界基线");

    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a"), member("m-b", "uid-b", "sess-b")],
        vec![pair("m-a", "m-b", "../escape")],
    )]);

    let preview = super::preview(&env.ctx()).expect("预览");
    assert_eq!(
        class_of(&preview, "g-1"),
        LegacyGroupClass::BaselineUnrecoverable
    );
    let reason = &preview.groups[0].reason;
    assert!(reason.contains("不合法"), "理由要说明引用不合法：{reason}");

    let report = super::apply(&env.ctx(), LegacyImportOptions::default()).expect("导入");
    assert_eq!(report.imported_baselines, 0);
    assert_eq!(env.store().groups[0].pair_bases.len(), 0);
    assert!(
        !env.paths.store_root.join("session-links").join("escape.json").exists(),
        "不得在基线目录之外写出文件"
    );
    // 直接写同样被拒（写路径也不能放过非法引用）。
    let normalized = crate::modules::session_link::NormalizedContent {
        record_count: 0,
        line_digests: Vec::new(),
        comparable_line_digests: Vec::new(),
        total_digest: crate::modules::session_link::total_digest_of(&[]),
    };
    assert!(save_baseline(&env.paths, "../escape", &normalized).is_err());
}

#[test]
fn other_host_namespaces_are_detected_but_not_imported() {
    let env = Env::new("other_namespaces");
    env.write_content("sess-a", 2);
    env.write_content("sess-b", 2);
    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a"), member("m-b", "uid-b", "sess-b")],
        Vec::new(),
    )]);
    env.write_other_namespace_store(
        "vscode_session_links.json",
        vec![legacy_group(
            "v-1",
            vec![member("vm-a", "uid-c", "sess-c")],
            Vec::new(),
        )],
    );

    let detect = super::detect(&env.ctx()).expect("检测");
    assert!(detect.found);
    assert_eq!(detect.groups, 1);
    assert_eq!(detect.other_namespaces.len(), 1);
    assert_eq!(detect.other_namespaces[0].namespace, "vscodeExt");
    assert_eq!(detect.other_namespaces[0].groups, 1);

    super::apply(&env.ctx(), LegacyImportOptions::default()).expect("导入");
    let store = env.store();
    assert_eq!(store.groups.len(), 1);
    assert_eq!(store.groups[0].id, "g-1", "不得混入其它宿主的组");
}

#[test]
fn notice_dismissal_is_recorded_once() {
    let env = Env::new("notice");
    env.write_content("sess-a", 1);
    env.write_legacy_store(vec![legacy_group(
        "g-1",
        vec![member("m-a", "uid-a", "sess-a")],
        Vec::new(),
    )]);

    assert!(!super::notice_dismissed(&env.paths));
    super::dismiss_notice(&env.paths).expect("记录稍后再看");
    assert!(super::notice_dismissed(&env.paths));
    // 幂等：再点一次不报错，状态不变。
    super::dismiss_notice(&env.paths).expect("再次记录");
    assert!(super::notice_dismissed(&env.paths));
    assert!(super::detect(&env.ctx()).expect("检测").notice_dismissed);
}
