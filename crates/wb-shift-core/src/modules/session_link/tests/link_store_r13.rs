// R13 / issue #54：分级自愈的**读路径不写盘**与「下一次正常写才持久化」，
// 以及结构性损坏在读取路径上同样「不猜、不动原文件」。
//
// 与 `link_store_r12.rs` 的分工：那里钉的是「摘除规则本身」（只摘悬空配对、其余不动）；
// 这里钉的是**落盘时机**——R12 的承诺是「读路径只在内存清理、不推进 revision、不改 mtime，
// 持久化交给下一次正常写」，这条承诺此前没有任何可执行断言守着。

/// 悬空配对：读路径只清内存 → 下一次正常写才落盘 → 再读不再摘除（不再有可摘条目）。
#[test]
fn dangling_pair_healing_persists_only_on_the_next_normal_write() {
    let dir = TempDir::new("r13-dangling-persist");
    let paths = temp_paths(&dir);
    std::fs::create_dir_all(&paths.store_root).unwrap();

    let mut dirty = group_with_members(
        "g-dirty",
        vec![
            member("uid-a", "sess-1", MemberState::Active),
            member("uid-b", "sess-2", MemberState::Active),
        ],
    );
    dirty.pair_bases = vec![
        pair_base("m-uid-a-sess-1", "m-uid-b-sess-2"),
        // 已删除成员留下的孤配对：成员 id 不在本组 members 里。
        pair_base("m-uid-a-sess-1", "m-ghost"),
    ];
    let clean = group_with_members("g-clean", vec![member("uid-c", "sess-3", MemberState::Active)]);
    let original = json_store(vec![dirty, clean]);
    std::fs::write(paths.session_links_file(), &original).unwrap();
    let mtime_before = std::fs::metadata(paths.session_links_file())
        .unwrap()
        .modified()
        .unwrap();

    // 1) 读路径：内存里摘掉孤配对，但盘上文件一字不动。
    let (state, removed) = load_store_with_repairs(&paths);
    assert_eq!(removed, 1, "本次读取应摘除 1 条失效基线");
    let healed = match state {
        StoreState::Ready(store) => store,
        other => panic!("孤配对必须自愈为 Ready，实际 {other:?}"),
    };
    assert_eq!(healed.revision, 1, "读路径不得推进 revision");
    assert_eq!(healed.groups.len(), 2, "组一个都不能少");
    assert_eq!(healed.groups[0].pair_bases.len(), 1);
    assert_eq!(
        std::fs::read_to_string(paths.session_links_file()).unwrap(),
        original,
        "读路径不得改写盘上文件"
    );
    assert_eq!(
        std::fs::metadata(paths.session_links_file())
            .unwrap()
            .modified()
            .unwrap(),
        mtime_before,
        "读路径不得改 mtime"
    );

    // 2) 下一次正常写：即使这次写本身不改任何业务字段，也要把内存清理结果落盘
    //    （`with_link_store_write` 锁内重读的正是分级校验后的存储）。
    with_link_store_write(&paths, |_store| Ok(())).expect("正常写应成功");

    let persisted = std::fs::read_to_string(paths.session_links_file()).unwrap();
    assert!(
        !persisted.contains("m-ghost"),
        "正常写之后盘上不应再有悬空配对：{persisted}"
    );
    let after_write = match load_store(&paths) {
        StoreState::Ready(store) => store,
        other => panic!("写后应仍可读，实际 {other:?}"),
    };
    assert_eq!(after_write.revision, 2, "这一次写才推进 revision");
    assert_eq!(after_write.groups.len(), 2, "自愈不得丢组");
    assert_eq!(after_write.groups[0].pair_bases.len(), 1);
    assert_eq!(after_write.groups[1].pair_bases.len(), 0, "别的组原样保留");

    // 3) 再读一次：已无可摘条目（自愈是幂等的，不会每读一次都「修复」一次）。
    let (state_again, removed_again) = load_store_with_repairs(&paths);
    assert_eq!(removed_again, 0, "已持久的记录不应再报摘除");
    assert!(matches!(state_again, StoreState::Ready(_)));
}

/// 结构性损坏（重复组 id）在**读取路径**上也必须「不猜」：明确报错、原文件不动、禁写。
///
/// 这是 R12 的已知限制，本用例钉的是「不猜」而不是「能修」：若将来有人给读取路径加
/// 「顺手去重」的自愈，这条断言会立刻失败——去重是猜，会静默丢掉一整组用户的关联。
#[test]
fn structural_damage_on_the_read_path_is_reported_and_file_preserved() {
    let dir = TempDir::new("r13-structural-read");
    let paths = temp_paths(&dir);
    std::fs::create_dir_all(&paths.store_root).unwrap();

    let original = json_store(vec![
        group_with_members("g-dup", vec![member("uid-a", "sess-1", MemberState::Active)]),
        group_with_members("g-dup", vec![member("uid-b", "sess-2", MemberState::Active)]),
    ]);
    std::fs::write(paths.session_links_file(), &original).unwrap();
    let mtime_before = std::fs::metadata(paths.session_links_file())
        .unwrap()
        .modified()
        .unwrap();

    let (state, removed) = load_store_with_repairs(&paths);
    assert_eq!(removed, 0, "结构性损坏不在可自愈范围内");
    match state {
        StoreState::Unavailable(reason) => {
            assert!(
                reason.contains("组记录重复"),
                "应明确指出结构性原因，实际：{reason}"
            );
        }
        other => panic!("重复组 id 必须判为不可用，实际 {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(paths.session_links_file()).unwrap(),
        original,
        "修不了时原文件必须原样保留（不得自动去重/改写）"
    );
    assert_eq!(
        std::fs::metadata(paths.session_links_file())
            .unwrap()
            .modified()
            .unwrap(),
        mtime_before,
        "读取路径不得改 mtime"
    );

    // 坏存储禁写：写入不得把现场改成另一种坏形态。
    assert!(
        with_link_store_write(&paths, |store| {
            store.groups.push(group_with_members(
                "g-new",
                vec![member("uid-c", "sess-3", MemberState::Active)],
            ));
            Ok(())
        })
        .is_err(),
        "不可用存储必须拒绝写入"
    );
    assert_eq!(
        std::fs::read_to_string(paths.session_links_file()).unwrap(),
        original,
        "被拒绝的写入不得改动原文件"
    );
}
