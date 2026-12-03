// ---------------------------------------------------------------------------
// 4. 真实旧版数据（v0.1.58 二进制生成）的回归：不是手写夹具
// ---------------------------------------------------------------------------
//
// 这一段与本文件其它用例的区别只有一个：夹具不是按本仓理解「手工拼」出来的，而是
// 用上一代工具 **v0.1.58 的真实二进制**在同一批沙箱里跑出完整链路后原样拷回来的
// （复制建组 → 加成员 → 源继续追加正文 → preview → sync），因此它能证明：
//
// 1. `detect` 认的旧目录名 / 文件名与旧版**实际写出**的一致（不是只看常量名）；
// 2. 旧版自己写的 `baselineRef` 是带连字符的标准 UUID，`safe_baseline_ref` 全部放行；
// 3. 旧版真实写的基线（含「同步不一致的旧快照」recordCount=2、以及两组里没被引用的
//    孤儿基线）能被当前实现逐条用成员正文证明并重算；
// 4. 导入后 `load_baseline` 真的 Ready，历史进度（recordCount）与旧版一致；
// 5. 重复导入幂等：第二次 `importedGroups=0`、`alreadyPresentGroups=组数`、revision 不推进；
// 6. 反向对照：把基线里的 `totalDigest` 改一个字符，那一组必须降级为
//    `baselineUnrecoverable`——证明「不是反正都能导入」。
//
// 夹具出处：`tests/fixtures/real_v0158/`（约 35KB，仅旧主表 + 6 份基线 + 5 份正文 +
// 会话库；不含账号库、备份、日志）。生成脚本与运行日志在投递目录
// `evidence/T2/real-v0158/`（`drive_v0158.py` + `run.log`），不进仓库。

const REAL_FIXTURE_DIR: &str =
    "src/modules/session_link/legacy_import/tests/fixtures/real_v0158";

/// 旧版实际产出的两个组 id（原样抄自 `session_links.json`）。
const REAL_GROUP_A: &str = "01a3ba89-3849-49ed-b69d-93a0cd04c544";
const REAL_GROUP_B: &str = "755dc2d3-a7f1-47c6-9bdc-0f88a3fb8db8";

/// 被旧主表引用的 4 份配对基线（原文 UUID，作为 `safe_baseline_ref` 的旁证）。
const REAL_REF_AB: &str = "7aa719a4-49d7-4ec1-b777-d721fe057a75";
const REAL_REF_CA: &str = "ab93e386-8677-434d-a914-625178f71610";
const REAL_REF_CB: &str = "483bb7a8-b31c-456a-ab0c-53a64116764f";
const REAL_REF_G2: &str = "38530c2e-1d54-45e5-8dfa-1e92bc9cd340";
/// 旧版写过、但主表没有引用的两份孤儿基线（旧版在「复制即建基线」时留下）。
const REAL_ORPHAN_A: &str = "26c2e9fc-9836-48a2-9853-180f89ffd2f4";
const REAL_ORPHAN_B: &str = "46fc14a0-9c01-4748-89fd-8df0f3ea8b1a";

fn real_fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(REAL_FIXTURE_DIR)
}

/// 递归复制（夹具目录只有两层，不引入 walkdir 依赖）。
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("创建目标目录");
    for entry in std::fs::read_dir(from).expect("读夹具目录").flatten() {
        let source = entry.path();
        let target = to.join(entry.file_name());
        if source.is_dir() {
            copy_tree(&source, &target);
        } else {
            std::fs::copy(&source, &target).expect("复制夹具文件");
        }
    }
}

/// 把真实旧版数据装进临时环境：旧主表 + 基线 + 各副本正文。
///
/// 旧版存储根刻意按**它自己写出的目录名** `.wb-switch` 建（`Env` 默认用 `legacy`），
/// 这样「`detect` 认的目录名 = 旧版实际写出的目录名」这条断言才是在比真实目录，
/// 而不是拿常量跟常量自证。
fn install_real_fixture(env: &Env) -> LegacyImportContext {
    let fixture = real_fixture_root();
    assert!(
        fixture.is_dir(),
        "缺少真实旧版夹具目录：{}",
        fixture.display()
    );
    let legacy_root = env
        .paths
        .store_root
        .parent()
        .expect("临时存储根应有父目录")
        .join(".wb-switch");
    assert_eq!(
        super::detect::default_legacy_root(&env.paths.store_root),
        legacy_root,
        "生产的旧目录推导结果必须就是旧版实际写出的那个目录名"
    );
    // 旧主表与基线：落在「旧版存储根」。
    copy_tree(
        &fixture.join("session-links"),
        &legacy_root.join("session-links"),
    );
    std::fs::copy(
        fixture.join("session_links.json"),
        legacy_root.join("session_links.json"),
    )
    .expect("复制旧主表");
    // 成员正文：落在档位数据根的 projects/ 下（导入要靠它证明旧基线）。
    copy_tree(
        &fixture.join("data").join("projects"),
        &env.data_root.join("projects"),
    );
    LegacyImportContext::at(
        env.paths.clone(),
        legacy_root,
        vec![(WbVariant::Cn, env.data_root.clone())],
    )
}

/// 夹具里每份基线的 `recordCount`（原样读文件，断言用真实数字而不是常量复述）。
fn fixture_record_count(baseline_ref: &str) -> usize {
    let path = real_fixture_root()
        .join("session-links")
        .join("baselines")
        .join(format!("{baseline_ref}.json"));
    let text = std::fs::read_to_string(&path).expect("读夹具基线");
    let value: serde_json::Value = serde_json::from_str(&text).expect("解析夹具基线");
    value["recordCount"].as_u64().expect("recordCount") as usize
}

/// 把旧主表里引用的 `baselineRef` 全部收集出来（保证断言针对**数据里的**引用）。
fn referenced_refs(legacy_root: &Path) -> Vec<String> {
    let text =
        std::fs::read_to_string(legacy_root.join("session_links.json")).expect("读旧主表");
    let value: serde_json::Value = serde_json::from_str(&text).expect("解析旧主表");
    let mut refs: Vec<String> = value["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .flat_map(|group| {
            group["pairBases"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|pair| pair["baselineRef"].as_str().map(str::to_string))
        .collect();
    refs.sort();
    refs
}

#[test]
fn real_v0158_detect_matches_what_the_old_binary_wrote() {
    let env = Env::new("real_detect");
    let ctx = install_real_fixture(&env);

    let detect = super::detect::detect(&ctx).expect("检测");
    assert!(detect.found, "必须认出旧版主表");
    assert_eq!(detect.store_version, Some(1), "旧主表 version 就是 1");
    assert_eq!(detect.groups, 2, "旧版写出 2 个组");
    assert_eq!(detect.members, 5, "旧版写出 5 个成员（3 + 2）");
    assert_eq!(
        detect.baseline_files, 6,
        "旧版实际写下 6 份基线文件（其中 2 份没被主表引用）"
    );
    assert!(
        detect.other_namespaces.is_empty(),
        "这批数据里没有其它宿主的旧记录"
    );
    // 旧目录名与旧版实际写出的目录名一致：`<home>/.wb-switch`（不是常量名自证）。
    assert!(
        detect.legacy_root.ends_with(".wb-switch"),
        "旧版实际数据目录名应为 .wb-switch，实际 {}",
        detect.legacy_root
    );
}

#[test]
fn real_v0158_preview_classifies_every_group_importable() {
    let env = Env::new("real_preview");
    let ctx = install_real_fixture(&env);

    // 旁证：旧版真实 baselineRef 全是标准 UUID，`safe_baseline_ref` 必须全部放行。
    let refs = referenced_refs(&ctx.legacy_root);
    assert_eq!(refs.len(), 4, "旧主表引用 4 份配对基线");
    for reference in [
        REAL_REF_AB,
        REAL_REF_CA,
        REAL_REF_CB,
        REAL_REF_G2,
        REAL_ORPHAN_A,
        REAL_ORPHAN_B,
    ] {
        assert_eq!(
            crate::modules::session_link::link_store::safe_baseline_ref(reference),
            Some(reference),
            "旧版真实 ref 必须过 safe_baseline_ref：{reference}"
        );
        assert_eq!(reference.len(), 36, "旧版 ref 是带连字符的标准 UUID");
        // 标准 UUID 是 8-4-4-4-12 共 **4** 个连字符（不是 3 个）。这里逐个位置钉住，
        // 而不是只数个数，省得下次又数错。
        assert_eq!(
            reference
                .char_indices()
                .filter(|(_, c)| *c == '-')
                .map(|(i, _)| i)
                .collect::<Vec<_>>(),
            vec![8, 13, 18, 23],
            "标准 UUID 的连字符必须落在 8/13/18/23：{reference}"
        );
    }
    // 主表里配对基线的排列顺序没有语义（旧版按写入顺序追加），这里只证明**集合**一致，
    // 所以两边都排序后比较；顺带钉住「没有多出/漏掉第五个 ref」。
    let mut actual_refs = refs.clone();
    actual_refs.sort();
    let mut expected_refs = vec![
        REAL_REF_AB.to_string(),
        REAL_REF_CA.to_string(),
        REAL_REF_CB.to_string(),
        REAL_REF_G2.to_string(),
    ];
    expected_refs.sort();
    assert_eq!(
        actual_refs, expected_refs,
        "旧主表引用的 4 个 ref 与夹具原文一致（忽略顺序）"
    );

    let preview = super::preview(&ctx).expect("预览");
    assert!(preview.found);
    assert_eq!(preview.summary.groups, 2);
    assert_eq!(preview.summary.members, 5);
    assert_eq!(
        preview.summary.importable, 2,
        "两组的数据都自洽：{}",
        preview.groups.iter().map(|g| g.reason.clone()).collect::<Vec<_>>().join(" / ")
    );
    assert_eq!(preview.summary.exists, 0);
    assert_eq!(preview.summary.conflict, 0);
    assert_eq!(preview.summary.baseline_unrecoverable, 0);
    assert_eq!(preview.summary.importable_members, 5);
    assert_eq!(
        preview.summary.recoverable_baselines, 4,
        "主表引用的 4 份基线全部可用成员正文证明（孤儿基线不计）"
    );
    assert_eq!(
        preview.summary.unrecoverable_baselines, 0,
        "真实数据里没有被丢掉的同步进度"
    );

    let group_a = preview
        .groups
        .iter()
        .find(|group| group.group_id == REAL_GROUP_A)
        .expect("组 A");
    assert_eq!(group_a.class, LegacyGroupClass::Importable);
    assert_eq!(group_a.members, 3, "组 A 是 3 个账号的会话");
    assert_eq!(group_a.pair_bases, 3, "旧版给组 A 写了 3 对基线");
    assert_eq!(group_a.recoverable_baselines, 3);

    let group_b = preview
        .groups
        .iter()
        .find(|group| group.group_id == REAL_GROUP_B)
        .expect("组 B");
    assert_eq!(group_b.class, LegacyGroupClass::Importable);
    assert_eq!(group_b.members, 2);
    assert_eq!(group_b.pair_bases, 1);
    assert_eq!(group_b.recoverable_baselines, 1);
}

#[test]
fn real_v0158_import_restores_baselines_and_is_idempotent() {
    let env = Env::new("real_import");
    let ctx = install_real_fixture(&env);

    let report = super::apply(&ctx, LegacyImportOptions::default()).expect("导入");
    assert_eq!(report.imported_groups, 2, "{report:?}");
    assert_eq!(report.imported_members, 5, "{report:?}");
    assert_eq!(
        report.imported_baselines, 4,
        "只导入被主表引用的 4 份，孤儿基线不写进新版：{report:?}"
    );
    assert_eq!(report.conflict_groups, 0);
    assert_eq!(report.unrecoverable_groups, 0);
    assert_eq!(report.unrecoverable_baselines, 0);
    assert!(report.pending_cleared, "提交成功后中间态标记必须清掉");

    // 历史进度真的恢复了：每份基线都 Ready，且 recordCount 与旧版原文逐一相等。
    for reference in [REAL_REF_AB, REAL_REF_CA, REAL_REF_CB, REAL_REF_G2] {
        let record = load_baseline(&env.paths, reference)
            .unwrap_or_else(|| panic!("导入后基线必须可读：{reference}"));
        assert_eq!(
            record.record_count,
            fixture_record_count(reference),
            "record_count 必须与旧版基线一致：{reference}"
        );
        assert_eq!(
            record.normalization_version,
            crate::modules::session_link::NORMALIZATION_VERSION,
            "导入时必须按当前归一化规则重算：{reference}"
        );
        assert!(
            record.is_self_consistent(),
            "导入写出的基线必须自洽：{reference}"
        );
    }
    // 旧版留下的「同步到第 2 行」的快照要如实保留为 2 行，不能被抹平成最新状态。
    assert_eq!(fixture_record_count(REAL_REF_CB), 2);
    assert_eq!(load_baseline(&env.paths, REAL_REF_CB).expect("基线").record_count, 2);
    // 孤儿基线不写进新版（主表没引用 = 新版没有它的语义位置）。
    assert!(
        load_baseline(&env.paths, REAL_ORPHAN_A).is_none(),
        "未被主表引用的旧基线不该被凭空导入"
    );

    // 主表内容：组结构与旧版一致（组 id、成员数）。
    let store = env.store();
    assert_eq!(store.groups.len(), 2);
    let group_a = store
        .groups
        .iter()
        .find(|group| group.id == REAL_GROUP_A)
        .expect("组 A");
    assert_eq!(group_a.members.len(), 3);
    assert_eq!(group_a.pair_bases.len(), 3);
    assert!(
        group_a
            .members
            .iter()
            .all(|member| member.variant == Some(WbVariant::Cn)),
        "旧版成员没写档位，导入时必须按组档位补齐"
    );

    // 幂等：第二次导入不写任何东西，revision 不推进。
    let revision_after_first = store.revision;
    let second = super::apply(&ctx, LegacyImportOptions::default()).expect("第二次导入");
    assert_eq!(second.imported_groups, 0, "{second:?}");
    assert_eq!(second.imported_members, 0, "{second:?}");
    assert_eq!(second.imported_baselines, 0, "{second:?}");
    assert_eq!(second.already_present_groups, 2, "{second:?}");
    assert_eq!(second.conflict_groups, 0, "{second:?}");
    assert_eq!(
        env.revision(),
        revision_after_first,
        "重复导入不得推进 revision"
    );
}

#[test]
fn real_v0158_tampered_total_digest_degrades_to_unrecoverable() {
    let env = Env::new("real_tamper");
    let ctx = install_real_fixture(&env);

    // 只改组 A 的一对基线（recordCount=5 的那份）里 totalDigest 的一个字符。
    let path = ctx
        .legacy_root
        .join("session-links")
        .join("baselines")
        .join(format!("{REAL_REF_AB}.json"));
    let text = std::fs::read_to_string(&path).expect("读旧基线");
    let mut value: serde_json::Value = serde_json::from_str(&text).expect("解析旧基线");
    let digest = value["totalDigest"].as_str().expect("totalDigest").to_string();
    let mut chars: Vec<char> = digest.chars().collect();
    chars[0] = if chars[0] == 'a' { 'b' } else { 'a' };
    value["totalDigest"] = json!(chars.iter().collect::<String>());
    std::fs::write(&path, serde_json::to_string_pretty(&value).expect("序列化")).expect("写回");

    let preview = super::preview(&ctx).expect("预览");
    let group_a = preview
        .groups
        .iter()
        .find(|group| group.group_id == REAL_GROUP_A)
        .expect("组 A");
    assert_eq!(
        group_a.class,
        LegacyGroupClass::BaselineUnrecoverable,
        "总摘要被改过的那一对无法证明，整组降级：{}",
        group_a.reason
    );
    assert_eq!(group_a.recoverable_baselines, 2, "另外两对仍然可证明");
    assert_eq!(preview.summary.importable, 1, "组 B 不受影响");
    assert_eq!(preview.summary.baseline_unrecoverable, 1);
    assert_eq!(preview.summary.unrecoverable_baselines, 1);

    // 成员关系仍然要导进来，只把证明不了的那一条如实记账。
    let report = super::apply(&ctx, LegacyImportOptions::default()).expect("导入");
    assert_eq!(report.imported_groups, 2, "{report:?}");
    assert_eq!(report.imported_baselines, 3, "{report:?}");
    assert_eq!(report.unrecoverable_groups, 1, "{report:?}");
    assert_eq!(report.unrecoverable_baselines, 1, "{report:?}");
    assert!(
        load_baseline(&env.paths, REAL_REF_AB).is_none(),
        "被篡改的进度不得写进新版"
    );
    assert!(load_baseline(&env.paths, REAL_REF_CA).is_some());
}
