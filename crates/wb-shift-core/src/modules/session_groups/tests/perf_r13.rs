// R13 / issue #54 第 2 条：关联组列表的**离线**耗时（合成数据、纯逻辑层）。
//
// 口径（写进报告时必须一起给出的局限）：
//
// - 只用**合成数据**（N 个关联组 × M 个成员 × L 行正文），不读任何真实账号库；
// - 只测**纯逻辑层**三段：读主表（`load_store`）、存活判定过滤（`visible_groups_at`）、
//   逐成员正文列表快照（`graph::read_list_snapshot` 冷读 / 热缓存）；
// - **不含** UI 渲染、不含前后端 IPC、也不含 `build_group_payloads` 的最终 JSON 装配
//   （后者内部固定走 `SessionPaths::for_variant` 解析生产数据根，测试构建里不可注入，
//   硬调会读真实客户端目录，违反 AGENTS.md 第 8 节）；
// - 因此本表**不能**当作真实客户端体验，也**不拿**旧工具报的「20 多秒」当基线
//   （issue #54 已澄清那个数字来自旧工具）。
//
// 用例本身只断言正确性（组数与快照可读），耗时只打印不设阈值：时间阈值在 CI 上必然抖动。

/// 合成一个关联组：`members_per_group` 个成员，每个成员的会话 id 由组号与序号拼成。
fn perf_group(index: usize, members_per_group: usize) -> LinkGroup {
    let members = (0..members_per_group)
        .map(|slot| {
            let uid = format!("uid-{index}-{slot}");
            LinkMember {
                member_id: format!("m-{index}-{slot}"),
                account_id: Some(format!("account-{uid}")),
                uid,
                session_id: format!("session-{index}-{slot}"),
                variant: Some(WbVariant::Cn),
                state: MemberState::Active,
                linked_at: 1,
                last_synced_at: None,
            }
        })
        .collect();
    LinkGroup {
        id: format!("g-{index}"),
        variant: WbVariant::Cn,
        created_at: 1,
        members,
        pair_bases: Vec::new(),
    }
}

/// 一份合成的会话正文：`lines` 行，每行都带自己的会话 id。
fn perf_body(session_id: &str, lines: usize) -> String {
    let mut text = String::new();
    for line in 0..lines {
        text.push_str(&format!(
            "{}\n",
            json!({
                "type": if line % 2 == 0 { "user" } else { "assistant" },
                "sessionId": session_id,
                "timestamp": 1_764_000_000_000i64 + line as i64,
                "content": [{"type": "text", "text": format!("第 {line} 行内容")}],
            })
        ));
    }
    text
}

/// 批量写会话行（一条连接、一个事务）：逐条开库会让测量本身变成测 SQLite 打开成本。
fn perf_insert_rows(data_root: &Path, rows: &[(String, String)]) {
    let conn = rusqlite::Connection::open(data_root.join("workbuddy.db")).unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO sessions (id, user_id, title, custom_title, cwd, created_at, updated_at, deleted_at, is_playground)
                 VALUES (?1, ?2, ?3, NULL, '/ws/a', 1000, 2000, NULL, 0)",
            )
            .unwrap();
        for (session_id, uid) in rows {
            stmt.execute(rusqlite::params![session_id, uid, format!("标题 {session_id}")])
                .unwrap();
        }
    }
    tx.commit().unwrap();
}

/// 单档位（国内）测量结果：`(load_store, visible, cold, warm, 组数)`。
struct PerfSample {
    groups: usize,
    members: usize,
    load: std::time::Duration,
    visible: std::time::Duration,
    cold: std::time::Duration,
    warm: std::time::Duration,
    warm_reads: usize,
}

/// 建 `groups` 组 × `members_per_group` 成员 × `lines` 行正文的合成现场并测量三段耗时。
fn measure_list(groups: usize, members_per_group: usize, lines: usize) -> PerfSample {
    let name = format!("perf-{groups}-{members_per_group}-{lines}");
    let store = TempStore::new(&name);
    store.create_sessions_table(&store.paths.data_root);
    let projects = store.paths.data_root.join("projects");
    std::fs::create_dir_all(&projects).unwrap();

    let mut seeded = Vec::with_capacity(groups);
    let mut rows: Vec<(String, String)> = Vec::new();
    for index in 0..groups {
        let group = perf_group(index, members_per_group);
        for member in &group.members {
            rows.push((member.session_id.clone(), member.uid.clone()));
            std::fs::write(projects.join(format!("{}.jsonl", member.session_id)), perf_body(&member.session_id, lines)).unwrap();
        }
        seeded.push(group);
    }
    perf_insert_rows(&store.paths.data_root, &rows);
    store.seed(seeded);

    let member_total = groups * members_per_group;

    // A. 读主表（反序列化 + 不变量校验）。
    let started = Instant::now();
    let loaded = match session_link::load_store(&store.paths) {
        StoreState::Ready(loaded) => loaded,
        other => panic!("合成存储必须可读，实际 {other:?}"),
    };
    let load = started.elapsed();
    assert_eq!(loaded.groups.len(), groups, "读主表不得丢组");

    // B. 存活判定过滤（读 sessions 表；所有成员都存活 → 一组都不该被隐藏）。
    let member_paths = |_group: &LinkGroup, _member: &LinkMember| store.paths.clone();
    let started = Instant::now();
    let visible = super::view::visible_groups_at(
        &loaded,
        SessionClient::Workbuddy,
        None,
        &member_paths,
        None,
    );
    let visible_elapsed = started.elapsed();
    assert_eq!(visible.groups.len(), groups, "全部成员存活时不得隐藏任何组");
    assert_eq!(visible.dead, 0);
    let shown = visible.groups;

    // C. 逐成员正文列表快照：冷读（首轮）与热缓存（同一批键再读一轮）。
    let masks: Vec<crate::modules::session_link::GroupMask> = shown
        .iter()
        .map(|group| crate::modules::session_link::GroupMask::of(group))
        .collect();
    let started = Instant::now();
    let mut ready = 0usize;
    for (group_index, group) in shown.iter().enumerate() {
        for member in &group.members {
            let path = projects.join(format!("{}.jsonl", member.session_id));
            let snapshot = super::graph::read_list_snapshot(&path, &member.session_id, &masks[group_index]);
            if matches!(snapshot.state, ContentState::Ready(_)) {
                ready += 1;
            }
        }
    }
    let cold = started.elapsed();
    assert_eq!(ready, member_total, "每个成员的正文都应可读");

    let reads_before = session_link::real_read_count();
    let started = Instant::now();
    for (group_index, group) in shown.iter().enumerate() {
        for member in &group.members {
            let path = projects.join(format!("{}.jsonl", member.session_id));
            let _ = super::graph::read_list_snapshot(&path, &member.session_id, &masks[group_index]);
        }
    }
    let warm = started.elapsed();
    let warm_reads = session_link::real_read_count().saturating_sub(reads_before);

    PerfSample {
        groups,
        members: member_total,
        load,
        visible: visible_elapsed,
        cold,
        warm,
        warm_reads,
    }
}

/// 列表装配在数百组规模下仍然正确，并打印「数据量 → 耗时」表（耗时只报告、不设阈值）。
///
/// `R13_GROUPS=<n>` 可只测一组规模：列表快照缓存是**进程级共享**的有界缓存（容量 1536，
/// 满则丢最老的一半），一次进程里连测两组会让前一组占住缓存、后一组的热启动出现假性未命中。
/// 要拿「单一规模、干净热缓存」的数字就分开跑：
///
///   R13_GROUPS=500 cargo test -p wb-shift-core --lib list_assembly -- --nocapture
#[test]
fn list_assembly_scales_to_hundreds_of_groups() {
    const MEMBERS_PER_GROUP: usize = 3;
    const LINES: usize = 30;
    let sizes: Vec<usize> = match std::env::var("R13_GROUPS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
    {
        Some(only) => vec![only],
        None => vec![200, 500],
    };
    let samples: Vec<PerfSample> = sizes
        .iter()
        .map(|groups| measure_list(*groups, MEMBERS_PER_GROUP, LINES))
        .collect();

    println!(
        "| 组数 | 成员数 | 正文行/成员 | load_store ms | visible ms | 列表快照冷读 ms | 热缓存 ms | 热读真读次数 |"
    );
    println!("| --- | --- | --- | --- | --- | --- | --- | --- |");
    for sample in &samples {
        println!(
            "| {} | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {} |",
            sample.groups,
            sample.members,
            LINES,
            sample.load.as_secs_f64() * 1000.0,
            sample.visible.as_secs_f64() * 1000.0,
            sample.cold.as_secs_f64() * 1000.0,
            sample.warm.as_secs_f64() * 1000.0,
            sample.warm_reads,
        );
    }

    // 规模翻 2.5 倍时不该出现数量级跳变（只做粗判：单成员平均耗时不应成倍恶化）。
    if samples.len() < 2 {
        return;
    }
    let small = &samples[0];
    let large = &samples[1];
    let per_member_cold =
        |sample: &PerfSample| sample.cold.as_secs_f64() / sample.members as f64;
    assert!(
        per_member_cold(large) < per_member_cold(small) * 4.0,
        "列表装配的单成员耗时随规模恶化过多：{:?} → {:?}",
        per_member_cold(small),
        per_member_cold(large)
    );
}
