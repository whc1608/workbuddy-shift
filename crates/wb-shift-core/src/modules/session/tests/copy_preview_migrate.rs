// ---------------------------------------------------------------------------
// issue #59：复制/迁移预览的四态判定 + 用户主动迁移（默认关闭）
//
// 断言口径与验收项一一对应：
// - 预览 `reuse` ⇒ 实际执行新增副本数必须是 0；
// - 预览 `expected_new` ⇒ 实际只新增 1 份；
// - 同名但已分歧的旧副本 ⇒ `needs_review`（不猜 reuse）；
// - 迁移保留原 id、源账号列表不再显示、组关系仍在；
// - 迁移中断后应用自身恢复流程回到迁移前状态，且重跑一致；
// - 未勾选 / 同空间其它会话 / 第三账号完全不受影响；
// - 云端行与无法证明本地属性的老库 ⇒ 迁移项被禁用并给原因码。
// ---------------------------------------------------------------------------

impl Env {
    /// 给 `sessions` 补 `transport` 列（真实新库有该列；默认建表刻意不含它）。
    fn add_transport_column(&self) {
        let conn = Connection::open(self.paths.workbuddy_db()).unwrap();
        conn.execute("ALTER TABLE sessions ADD COLUMN transport TEXT", [])
            .unwrap();
    }

    /// 写一行的 `transport` 值（构造「本地 / 云端」两类现场）。
    fn set_transport(&self, id: &str, transport: &str) {
        let conn = Connection::open(self.paths.workbuddy_db()).unwrap();
        conn.execute(
            "UPDATE sessions SET transport = ?1 WHERE id = ?2",
            rusqlite::params![transport, id],
        )
        .unwrap();
    }

    fn owner_of(&self, id: &str) -> Option<String> {
        let conn = Connection::open(self.paths.workbuddy_db()).unwrap();
        conn.query_row("SELECT user_id FROM sessions WHERE id = ?1", [id], |row| {
            row.get::<_, Option<String>>(0)
        })
        .ok()
        .flatten()
    }

    /// `projects/` 下的正文文件数（迁移不得新增 / 删除任何正文）。
    fn body_file_count(&self) -> usize {
        std::fs::read_dir(self.paths.projects_dir().join("ws-a"))
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| {
                        entry.path().extension().is_some_and(|ext| ext == "jsonl")
                    })
                    .count()
            })
            .unwrap_or(0)
    }
}

/// 预览：同档、源 / 目标都显式给出（单测注入临时目录）。
fn plan_preview(env: &Env, source_uid: &str, target_uid: &str, ids: &[&str]) -> Value {
    let paths = env.paths();
    let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    session_copy_preview_at(
        &paths,
        WbVariant::Cn,
        source_uid,
        None,
        &paths,
        WbVariant::Cn,
        target_uid,
        None,
        &ids,
    )
    .expect("预览是只读操作，不应失败")
}

/// 预览结果里的一条。
fn plan_item<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["items"]
        .as_array()
        .expect("items 必须是数组")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("预览结果里缺少 {id}：{report}"))
}

/// 带迁移勾选集的复制（同档入口）。
fn copy_with_migrate(
    env: &Env,
    target_uid: &str,
    ids: &[&str],
    migrate: &[&str],
) -> Result<Value, String> {
    let paths = env.paths();
    let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    let migrate: Vec<String> = migrate.iter().map(|id| id.to_string()).collect();
    copy_sessions_for_switch_at_with_options_and_migrate(
        &paths,
        WbVariant::Cn,
        &env.target(target_uid),
        &ids,
        CopyOptions::new(false, false),
        &migrate,
        |_| false,
    )
}

/// 复制编排上下文（迁移中断用例需要直接调用 `migrate_inner`）。
fn migration_context<'a>(
    env: &'a Env,
    pending: &'a [Operation],
    source_uid: &'a str,
    target_uid: &'a str,
) -> CopyContext<'a> {
    CopyContext {
        paths: &env.paths,
        variant: WbVariant::Cn,
        source_paths: &env.paths,
        source_variant: WbVariant::Cn,
        source_uid,
        source_account_id: None,
        target_uid,
        target_account_id: None,
        pending,
        ignore_aux: false,
        copy_usage: false,
        copy_interruptions: false,
        drop_damaged_lines: false,
        rows: SessionRowIndex::default(),
    }
}

/// 可迁移环境：会话带 `transport = 'local'`，其余与 `ready_env` 一致。
fn migratable_env(name: &str) -> Env {
    let env = ready_env(name);
    env.add_transport_column();
    env.set_transport("sess-1", "local");
    env
}

// ---- 预览四态 ----

/// 首次 A→B：`expected_new`，且实际只新增 1 份。
#[test]
fn copy_preview_first_copy_is_expected_new_then_copies_once() {
    let env = ready_env("preview-first");
    let report = plan_preview(&env, "uid-a", "uid-b", &["sess-1"]);
    assert_eq!(report["supported"], true, "{report}");
    assert_eq!(plan_item(&report, "sess-1")["plan"], "expected_new", "{report}");
    assert_eq!(plan_item(&report, "sess-1")["reasonCode"], "first_copy");
    assert_eq!(report["summary"]["expectedNew"], 1);
    assert_eq!(report["summary"]["reuse"], 0);

    let copy = copy(&env, "uid-b", &["sess-1"]);
    assert_eq!(copy["copied"].as_array().unwrap().len(), 1, "{copy}");
    assert_eq!(env.rows_for("uid-b").len(), 1);
    assert_eq!(env.body_file_count(), 2);
}

/// 再次 A→B：`reuse`，且执行后新增副本数必须是 **0**。
#[test]
fn copy_preview_linked_member_is_reuse_and_creates_nothing() {
    let env = ready_env("preview-again");
    let first = copy(&env, "uid-b", &["sess-1"]);
    let target_id = first["copied"][0]["newId"].as_str().unwrap().to_string();
    let bodies_after_first = env.body_file_count();
    let rows_after_first = env.rows_for("uid-b");

    let report = plan_preview(&env, "uid-a", "uid-b", &["sess-1"]);
    assert_eq!(plan_item(&report, "sess-1")["plan"], "reuse", "{report}");
    assert_eq!(plan_item(&report, "sess-1")["reasonCode"], "linked_member");
    // 复用项不提供迁移（本来就不需要搬）。
    assert_eq!(plan_item(&report, "sess-1")["migration"]["allowed"], false);

    let again = copy(&env, "uid-b", &["sess-1"]);
    assert_eq!(
        again["copied"].as_array().unwrap().len(),
        0,
        "预览说 reuse，执行不得新增副本：{again}"
    );
    assert_eq!(again["alreadyLinked"].as_array().unwrap().len(), 1);
    assert_eq!(again["alreadyLinked"][0]["sessionId"], target_id.as_str());
    assert_eq!(env.body_file_count(), bodies_after_first);
    assert_eq!(env.rows_for("uid-b"), rows_after_first);
}

/// B→A 返回：同样 `reuse`，且新增 0 份（认证「返回不会多一份」）。
#[test]
fn copy_preview_return_to_source_is_reuse_and_creates_nothing() {
    let env = ready_env("preview-return");
    let first = copy(&env, "uid-b", &["sess-1"]);
    let target_id = first["copied"][0]["newId"].as_str().unwrap().to_string();
    let bodies = env.body_file_count();

    // 源改成 B 的那一份（显式来源账号 → 显式目标账号）。
    let paths = env.paths();
    let source = CopySide {
        paths: &paths,
        variant: WbVariant::Cn,
        uid: "uid-b".to_string(),
        account_id: None,
    };
    let target = CopySide {
        paths: &paths,
        variant: WbVariant::Cn,
        uid: "uid-a".to_string(),
        account_id: None,
    };
    let report = session_copy_preview_at(
        &paths,
        WbVariant::Cn,
        "uid-b",
        None,
        &paths,
        WbVariant::Cn,
        "uid-a",
        None,
        std::slice::from_ref(&target_id),
    )
    .unwrap();
    assert_eq!(plan_item(&report, &target_id)["plan"], "reuse", "{report}");

    let back = copy_sessions_cross_at_with_options(
        source,
        target,
        std::slice::from_ref(&target_id),
        CopyOptions::new(false, false),
        |_| false,
        SessionPaths::for_variant,
    )
    .unwrap();
    assert_eq!(
        back["copied"].as_array().unwrap().len(),
        0,
        "返回来源账号必须复用，不得新增：{back}"
    );
    assert_eq!(back["alreadyLinked"].as_array().unwrap().len(), 1);
    assert_eq!(env.body_file_count(), bodies);
}

/// 首次 A→C（第三账号）：`expected_new`，实际只新增 1 份。
#[test]
fn copy_preview_third_account_is_expected_new() {
    let env = ready_env("preview-third");
    copy(&env, "uid-b", &["sess-1"]);
    let bodies = env.body_file_count();

    let report = plan_preview(&env, "uid-a", "uid-c", &["sess-1"]);
    assert_eq!(
        plan_item(&report, "sess-1")["plan"], "expected_new",
        "目标账号在组里没有成员时是首次：{report}"
    );

    let third = copy(&env, "uid-c", &["sess-1"]);
    assert_eq!(third["copied"].as_array().unwrap().len(), 1, "{third}");
    assert_eq!(env.body_file_count(), bodies + 1);
}

/// 目标已有同标题 + 同目录 + 同正文的未关联副本：`reuse`，执行新增 0 份。
#[test]
fn copy_preview_same_content_unlinked_is_reuse() {
    let env = ready_env("preview-same-content");
    env.add_session("sess-dup", "uid-b", "标题一");
    env.add_body("sess-dup", &body_text("sess-dup"));
    let bodies = env.body_file_count();

    let report = plan_preview(&env, "uid-a", "uid-b", &["sess-1"]);
    assert_eq!(plan_item(&report, "sess-1")["plan"], "reuse", "{report}");
    assert_eq!(plan_item(&report, "sess-1")["reasonCode"], "same_content_unlinked");

    let copy_report = copy(&env, "uid-b", &["sess-1"]);
    assert_eq!(
        copy_report["copied"].as_array().unwrap().len(),
        0,
        "{copy_report}"
    );
    assert_eq!(
        copy_report["alreadyLinked"][0]["sessionId"],
        "sess-dup"
    );
    assert_eq!(env.body_file_count(), bodies);
}

/// 同名同目录但正文已分歧的旧副本：`needs_review`（绝不猜成 reuse）。
#[test]
fn copy_preview_diverged_copy_is_needs_review() {
    let env = ready_env("preview-diverged");
    env.add_session("sess-old", "uid-b", "标题一");
    // 正文比源多一条：标题与目录相同，内容已经分歧。
    env.add_body(
        "sess-old",
        &format!(
            "{}{}\n",
            body_text("sess-old"),
            json!({"type": "user", "sessionId": "sess-old", "text": "后来又聊了一句"})
        ),
    );

    let report = plan_preview(&env, "uid-a", "uid-b", &["sess-1"]);
    assert_eq!(
        plan_item(&report, "sess-1")["plan"], "needs_review",
        "分歧的旧副本不得被判成复用：{report}"
    );
    assert_eq!(plan_item(&report, "sess-1")["reasonCode"], "diverged_copy");
    assert_eq!(report["summary"]["needsReview"], 1);
    assert_eq!(report["summary"]["reuse"], 0);

    // 执行确实会新增一份（用户必须知情），但预览没有承诺复用。
    let copy_report = copy(&env, "uid-b", &["sess-1"]);
    assert_eq!(
        copy_report["copied"].as_array().unwrap().len(),
        1,
        "{copy_report}"
    );
}

/// 目标成员失效（副本被删除）：`needs_review`，不谎称复用。
#[test]
fn copy_preview_invalid_target_member_is_needs_review() {
    let env = ready_env("preview-target-invalid");
    let first = copy(&env, "uid-b", &["sess-1"]);
    let target_id = first["copied"][0]["newId"]
        .as_str()
        .unwrap()
        .to_string();
    // 目标副本被删除（行与正文一起消失）。
    env.delete_row(&target_id);
    std::fs::remove_file(env.body_path(&target_id)).unwrap();

    let report = plan_preview(&env, "uid-a", "uid-b", &["sess-1"]);
    assert_eq!(plan_item(&report, "sess-1")["plan"], "needs_review", "{report}");
    assert_eq!(
        plan_item(&report, "sess-1")["reasonCode"],
        "target_member_invalid"
    );
}

// ---- 主动迁移 ----

/// 勾选迁移：目标以**原 id** 存在、正文逐字相同、源列表不再显示、组关系仍在。
#[test]
fn migrate_reassigns_owner_keeping_original_id() {
    let env = migratable_env("migrate-happy");
    // 先让组存在（A→C 复制一份），迁移时才能验证「源成员被显式 supersede」。
    copy(&env, "uid-c", &["sess-1"]);
    let body_before = std::fs::read(env.body_path("sess-1")).unwrap();
    let bodies_before = env.body_file_count();

    let report = plan_preview(&env, "uid-a", "uid-b", &["sess-1"]);
    assert_eq!(plan_item(&report, "sess-1")["migration"]["allowed"], true, "{report}");
    assert_eq!(report["summary"]["migratable"], 1);

    let result = copy_with_migrate(&env, "uid-b", &["sess-1"], &["sess-1"]).unwrap();
    assert_eq!(
        result["copied"].as_array().map(Vec::len).unwrap_or(0),
        0,
        "迁移不是复制：{result}"
    );
    assert_eq!(result["migrated"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["migrated"][0]["id"], "sess-1");
    assert_eq!(result["migrated"][0]["sessionId"], "sess-1");

    // 归属：源账号不再显示，目标账号以原 id 显示。
    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-b"));
    assert!(env.rows_for("uid-a").is_empty(), "{:?}", env.rows_for("uid-a"));
    assert_eq!(env.rows_for("uid-b"), vec!["sess-1".to_string()]);

    // 正文与附件原地保留：一个文件都没多、一个字节都没变。
    assert_eq!(env.body_file_count(), bodies_before);
    assert_eq!(
        std::fs::read(env.body_path("sess-1")).unwrap(),
        body_before,
        "迁移不得改写正文"
    );

    // 组关系：源成员显式失效、目标成员 active 且指向原 id，第三账号的成员不受影响。
    let store = env.store();
    assert_eq!(store.groups.len(), 1, "{store:?}");
    let group = &store.groups[0];
    assert!(group
        .members
        .iter()
        .any(|m| m.uid == "uid-b" && m.session_id == "sess-1" && m.state == MemberState::Active));
    assert!(
        group
            .members
            .iter()
            .any(|m| m.uid == "uid-a" && m.session_id == "sess-1" && m.state == MemberState::Superseded),
        "源账号的成员必须被显式 supersede: {group:?}"
    );
    assert!(
        group
            .members
            .iter()
            .any(|m| m.uid == "uid-c" && m.state == MemberState::Active),
        "第三账号的成员不受迁移影响: {group:?}"
    );
    // 迁移后不该留下未完成的写入。
    assert!(
        super::session_link::pending_operations(&env.paths, WbVariant::Cn).is_empty(),
        "迁移完成后不应残留未完成操作"
    );
}

/// 迁移中断（操作记录已落盘、事务未提交）→ 恢复回到迁移前状态。
#[test]
fn migrate_interrupted_before_commit_returns_to_pre_migration() {
    let env = migratable_env("migrate-interrupt-early");
    let pending: Vec<Operation> = Vec::new();
    let context = migration_context(&env, &pending, "uid-a", "uid-b");

    let error = match migrate_inner(&context, "sess-1", |step| {
        if step == MigrateStep::AfterOperationSaved {
            Err("测试注入：事务前中断".to_string())
        } else {
            Ok(())
        }
    }) {
        Ok(_) => panic!("注入的中断必须失败"),
        Err(error) => error,
    };
    assert!(error.contains("测试注入"), "{error}");
    // 中断后源账号仍然拥有会话，目标账号什么都没有。
    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-a"));
    assert!(env.rows_for("uid-b").is_empty());

    let recovery = recover_pending_session_operations_at(&env.paths, WbVariant::Cn);
    assert_eq!(recovery.abandoned.len(), 1, "{recovery:?}");
    assert!(recovery.recovered.is_empty(), "{recovery:?}");
    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-a"));
    assert!(env.rows_for("uid-b").is_empty());
    assert!(super::session_link::pending_operations(&env.paths, WbVariant::Cn).is_empty());

    // 再恢复一次仍然一致（无半迁移残留、无悬空引用）。
    let again = recover_pending_session_operations_at(&env.paths, WbVariant::Cn);
    assert!(again.is_clean(), "{again:?}");
    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-a"));
    let store = env.store();
    assert!(
        store.groups.iter().all(|group| group.members.is_empty()),
        "中断后不得留下指向会话的成员：{store:?}"
    );
}

/// 迁移中断（事务已提交、组关系未提交）→ 恢复补完且幂等。
#[test]
fn migrate_interrupted_after_commit_completes_on_recovery() {
    let env = migratable_env("migrate-interrupt-late");
    let pending: Vec<Operation> = Vec::new();
    let context = migration_context(&env, &pending, "uid-a", "uid-b");

    match migrate_inner(&context, "sess-1", |step| {
        if step == MigrateStep::AfterDbCommit {
            Err("测试注入：提交后中断".to_string())
        } else {
            Ok(())
        }
    }) {
        Ok(_) => panic!("注入的中断必须失败"),
        Err(error) => assert!(error.contains("测试注入"), "{error}"),
    }
    // 事务已提交：归属已经是目标账号。
    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-b"));

    let recovery = recover_pending_session_operations_at(&env.paths, WbVariant::Cn);
    assert_eq!(recovery.recovered.len(), 1, "{recovery:?}");
    let store = env.store();
    assert!(store.groups.iter().any(|group| group
        .members
        .iter()
        .any(|m| m.uid == "uid-b" && m.session_id == "sess-1" && m.state == MemberState::Active)));
    assert!(super::session_link::pending_operations(&env.paths, WbVariant::Cn).is_empty());

    // 再恢复一次：没有待办、归属与组关系都不变（幂等）。
    let again = recover_pending_session_operations_at(&env.paths, WbVariant::Cn);
    assert!(again.is_clean(), "{again:?}");
    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-b"));
    assert_eq!(env.rows_for("uid-b"), vec!["sess-1".to_string()]);
}

/// 老库没有 `transport` 列：迁移项被禁用并给原因码，执行也不会改任何东西。
#[test]
fn migrate_disabled_when_transport_column_missing() {
    let env = ready_env("migrate-no-transport");
    let report = plan_preview(&env, "uid-a", "uid-b", &["sess-1"]);
    assert_eq!(
        plan_item(&report, "sess-1")["migration"]["allowed"], false,
        "{report}"
    );
    assert_eq!(
        plan_item(&report, "sess-1")["migration"]["reasonCode"],
        "transport_column_missing"
    );
    assert_eq!(report["summary"]["migratable"], 0);

    let result = copy_with_migrate(&env, "uid-b", &["sess-1"], &["sess-1"]).unwrap();
    // 禁用是**逐条**上报（同一批里其它会话照旧复制），不是整请求失败。
    let error = result["errors"][0]["error"].as_str().unwrap_or_default();
    assert!(error.contains("transport_column_missing"), "{result}");
    assert_eq!(result["copied"].as_array().unwrap().len(), 0, "{result}");
    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-a"));
    assert!(env.rows_for("uid-b").is_empty());
}

/// 云端行（`transport = 'cloud'`）：迁移被禁用，原因码指向非本地会话。
#[test]
fn migrate_disabled_for_cloud_rows() {
    let env = ready_env("migrate-cloud");
    env.add_transport_column();
    env.set_transport("sess-1", "cloud");

    let report = plan_preview(&env, "uid-a", "uid-b", &["sess-1"]);
    assert_eq!(plan_item(&report, "sess-1")["migration"]["allowed"], false);
    assert_eq!(plan_item(&report, "sess-1")["migration"]["reasonCode"], "not_local");
    // 复制本身仍然可用：禁用的是迁移，不是整条会话。
    assert_eq!(plan_item(&report, "sess-1")["plan"], "expected_new");

    let result = copy_with_migrate(&env, "uid-b", &["sess-1"], &["sess-1"]).unwrap();
    let error = result["errors"][0]["error"].as_str().unwrap_or_default();
    assert!(error.contains("not_local"), "{result}");
    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-a"));
    assert!(env.rows_for("uid-b").is_empty());
}

/// 未勾选迁移 / 同空间其它会话 / 第三账号：完全不受影响。
#[test]
fn migrate_leaves_unselected_and_other_accounts_untouched() {
    let env = migratable_env("migrate-scope");
    env.add_session("sess-2", "uid-a", "标题二");
    env.add_body("sess-2", &body_text("sess-2"));
    env.add_session("sess-c", "uid-c", "标题三");
    env.add_body("sess-c", &body_text("sess-c"));
    env.set_transport("sess-2", "local");

    let result = copy_with_migrate(&env, "uid-b", &["sess-1"], &["sess-1"]).unwrap();
    assert_eq!(result["migrated"].as_array().unwrap().len(), 1, "{result}");

    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-b"));
    // 未勾选的同账号会话仍在原处。
    assert_eq!(env.owner_of("sess-2").as_deref(), Some("uid-a"));
    assert_eq!(env.rows_for("uid-a"), vec!["sess-2".to_string()]);
    // 第三账号完全不受影响。
    assert_eq!(env.owner_of("sess-c").as_deref(), Some("uid-c"));
    assert_eq!(env.rows_for("uid-c"), vec!["sess-c".to_string()]);
    assert_eq!(env.rows_for("uid-b"), vec!["sess-1".to_string()]);
}

/// 不带迁移字段的老调用：行为与改造前逐字一致（源仍拥有会话，目标多一份副本）。
#[test]
fn copy_without_migrate_keeps_old_semantics() {
    let env = migratable_env("migrate-default-off");
    let result = copy(&env, "uid-b", &["sess-1"]);
    assert_eq!(result["copied"].as_array().unwrap().len(), 1, "{result}");
    assert!(
        result.get("migrated").is_none(),
        "没有迁移项时报告不出现 migrated 字段：{result}"
    );
    assert_eq!(env.owner_of("sess-1").as_deref(), Some("uid-a"));
    assert_eq!(env.body_file_count(), 2);
}
