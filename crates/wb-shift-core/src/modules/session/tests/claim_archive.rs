// ---------------------------------------------------------------------------
// 认领后补齐归档（issue #61 方案 2）
//
// 场景：两边正文相同、同目录同标题、**从未建立关联**；来源 `archived`、目标 `completed`。
// 切号复制会「认领」目标那份既有会话（只写工具关联），目标的归档状态不会跟着补齐。
// 方案 2 的边界：认领仍然只写关联；补齐归档是**独立的、本次可取消**的选项，且只对
// 「获授权 + 确为本次新认领」的会话对生效。
// ---------------------------------------------------------------------------

/// 造一个「本次会认领」的场景：来源 sess-1 已归档，目标账号里有一份同内容的 sess-dup。
///
/// 返回 `(复制报告里的认领会话对, 目标会话 id)`。
fn claim_scene(env: &Env, target_status: &str) -> (Vec<ClaimedSessionPair>, String) {
    env.add_session("sess-dup", "uid-b", "标题一");
    env.add_body("sess-dup", &body_text("sess-dup"));
    env.set_status("sess-1", "archived");
    env.set_status("sess-dup", target_status);
    // 这一次复制走内容级去重：不写副本，只在关联主表里登记这一对（claim = claimedNow）。
    let report = copy(env, "uid-b", &["sess-1"]);
    assert_eq!(
        report["alreadyLinked"][0]["claim"], "claimedNow",
        "本次必须被标记为新认领：{report}"
    );
    let pairs = claimed_pairs_from_report(&report);
    assert_eq!(pairs.len(), 1, "{report}");
    assert_eq!(pairs[0].source_session_id, "sess-1");
    assert_eq!(pairs[0].target_session_id, "sess-dup");
    (pairs, "sess-dup".to_string())
}

/// 本档归档补齐（生产包装的可注入版本，App 探针恒为「未运行」）。
fn archive_claimed(env: &Env, pairs: &[ClaimedSessionPair]) -> Value {
    // 注入版本（生产包装走 `archive_claimed_sessions`）：临时目录 + 假探针 + 空钩子。
    super::archive_claimed::archive_claimed_sessions_at(
        &env.paths(),
        WbVariant::Cn,
        &env.target("uid-b"),
        pairs,
        |_| false,
        || {},
    )
    .unwrap()
}

/// 授权矩阵①：本次勾选 → 目标被归档，且正文字节、会话行数、组结构都不受影响。
#[test]
fn claim_archive_fills_target_status_after_claim() {
    let env = ready_env_with_status("claim-archive-basic");
    let (pairs, target_id) = claim_scene(&env, "completed");
    let body_before = body_bytes(&env, &target_id);
    let rows_before = env.rows_for("uid-b");

    let report = archive_claimed(&env, &pairs);
    assert_eq!(report["attempted"], 1, "{report}");
    assert_eq!(report["archived"].as_array().unwrap().len(), 1, "{report}");
    assert_eq!(report["archived"][0]["targetSessionId"], target_id.as_str());
    assert_eq!(report["archived"][0]["sourceSessionId"], "sess-1");
    assert!(report["pending"].as_array().unwrap().is_empty(), "{report}");
    assert!(report["skipped"].as_array().unwrap().is_empty(), "{report}");
    assert!(report["errors"].as_array().unwrap().is_empty(), "{report}");
    assert_eq!(env.status_of(&target_id).as_deref(), Some("archived"));
    assert_eq!(
        body_bytes(&env, &target_id),
        body_before,
        "只归档不得改动目标正文"
    );
    assert_eq!(env.rows_for("uid-b"), rows_before, "不得新增/删除会话行");
    assert_eq!(env.body_files().len(), 2, "不得产生第二份正文");
    assert_eq!(env.store().groups.len(), 1, "不得新建第二个组");
}

/// 授权矩阵②：本次没勾选（等价于旧调用不带字段）→ 目标状态保持原样，也不会生成凭据。
#[test]
fn claim_archive_is_skipped_when_not_selected() {
    let env = ready_env_with_status("claim-archive-not-selected");
    let (_pairs, target_id) = claim_scene(&env, "completed");
    let tokens_before = token_files(&env);

    // 没勾选 = 调用方不传（`Option<bool>` 的 `None`）或传 `false`：core 只会在显式勾选时
    // 才进入归档链路，这里用「空选择集」表达同一语义（没有 pair 就没有任何动作）。
    let report = archive_claimed(&env, &[]);
    assert_eq!(report["attempted"], 0, "{report}");
    assert!(report["archived"].as_array().unwrap().is_empty(), "{report}");
    assert_eq!(
        env.status_of(&target_id).as_deref(),
        Some("completed"),
        "未勾选时不得改动目标状态"
    );
    assert_eq!(token_files(&env), tokens_before, "未勾选时不得生成预览凭据");
}

/// 授权矩阵③：**旧调用不带 `archiveClaimed` 字段**的复制报告（没有 `claim`）一律按
/// `existing` 处理——「没说」不能被当成「本次新认领」。
#[test]
fn claim_report_without_claim_field_yields_no_pairs() {
    let old_shape = json!({
        "alreadyLinked": [
            {"id": "sess-1", "sessionId": "sess-dup", "groupId": "group-1"}
        ]
    });
    assert!(
        claimed_pairs_from_report(&old_shape).is_empty(),
        "缺 claim 字段的旧报告不得产生认领对"
    );
    // 显式 existing 同样不算。
    let explicit = json!({
        "alreadyLinked": [
            {"id": "sess-1", "sessionId": "sess-dup", "groupId": "group-1", "claim": "existing"}
        ]
    });
    assert!(claimed_pairs_from_report(&explicit).is_empty());
    // 只有 claimedNow 才算。
    let claimed = json!({
        "alreadyLinked": [
            {"id": "sess-1", "sessionId": "sess-dup", "groupId": "group-1", "claim": "claimedNow"}
        ]
    });
    let pairs = claimed_pairs_from_report(&claimed);
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].group_id, "group-1");
}

/// 旁路对照：原本已关联的组（第二次复制走 `existing_link`）不产生认领对，
/// 因此不会被补齐归档。
#[test]
fn claim_archive_leaves_already_linked_groups_untouched() {
    let env = ready_env_with_status("claim-archive-existing-link");
    env.set_status("sess-1", "archived");
    env.set_status("sess-1", "archived");
    // 第一次：正常复制（新副本），组与关联由此建立。
    let first = copy(&env, "uid-b", &["sess-1"]);
    let target_id = env.first_copy_id(&first);
    env.set_status(&target_id, "completed");
    // 第二次：关联主表里已有这一对 → existing，不是本次认领。
    let second = copy(&env, "uid-b", &["sess-1"]);
    assert_eq!(second["alreadyLinked"][0]["claim"], "existing", "{second}");
    assert!(
        claimed_pairs_from_report(&second).is_empty(),
        "已关联的组不得被当成本次新认领"
    );
    assert_eq!(
        env.status_of(&target_id).as_deref(),
        Some("completed"),
        "旁路对照：目标状态保持原样"
    );
}

/// 终态白名单与读不出来的状态：`working` / `Pending` / 未知值 / NULL / 缺列一律跳过并给原因。
#[test]
fn claim_archive_skips_statuses_outside_terminal_allowlist() {
    for status in ["working", "Pending", "unknown-value"] {
        let env = ready_env_with_status(&format!("claim-archive-deny-{status}"));
        let (pairs, target_id) = claim_scene(&env, status);
        let report = archive_claimed(&env, &pairs);
        assert_eq!(report["attempted"], 0, "{status}: {report}");
        assert!(
            report["archived"].as_array().unwrap().is_empty(),
            "{status}: {report}"
        );
        assert_eq!(
            report["skipped"].as_array().unwrap().len(),
            1,
            "{status}: {report}"
        );
        let reason = report["skipped"][0]["reason"].as_str().unwrap();
        assert!(
            reason.contains(status),
            "{status}: 原因必须点出实际状态，实际 {reason}"
        );
        assert_eq!(
            env.status_of(&target_id).as_deref(),
            Some(status),
            "{status}: 跳过时不得改动目标状态"
        );
    }
}

/// 目标 `status` 为 NULL：跳过并说明是 NULL（真实库的 `Pending`/NULL 行就是这么来的）。
#[test]
fn claim_archive_skips_null_target_status() {
    let env = ready_env_with_nullable_status("claim-archive-deny-null");
    env.add_session("sess-dup", "uid-b", "标题一");
    env.add_body("sess-dup", &body_text("sess-dup"));
    env.set_status("sess-1", "archived");
    set_status_null(&env, "sess-dup");
    let report = copy(&env, "uid-b", &["sess-1"]);
    let pairs = claimed_pairs_from_report(&report);
    assert_eq!(pairs.len(), 1, "{report}");

    let archive = archive_claimed(&env, &pairs);
    assert_eq!(archive["attempted"], 0, "{archive}");
    assert_eq!(archive["skipped"].as_array().unwrap().len(), 1, "{archive}");
    assert!(
        archive["skipped"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("NULL"),
        "{archive}"
    );
    assert_eq!(env.status_of("sess-dup"), None, "不得写入状态");
}

/// 缺 `status` 列（旧库）：整条链路不下手，原因指向「缺少状态列」。
#[test]
fn claim_archive_skips_when_status_column_missing() {
    let env = Env::new("claim-archive-no-column");
    env.create_db();
    env.create_edge_db(WbVariant::Cn);
    env.set_login("uid-a");
    env.add_session("sess-1", "uid-a", "标题一");
    env.add_body("sess-1", &body_text("sess-1"));
    env.add_session("sess-dup", "uid-b", "标题一");
    env.add_body("sess-dup", &body_text("sess-dup"));
    let report = copy(&env, "uid-b", &["sess-1"]);
    let pairs = claimed_pairs_from_report(&report);
    assert_eq!(pairs.len(), 1, "{report}");

    let archive = archive_claimed(&env, &pairs);
    assert_eq!(archive["attempted"], 0, "{archive}");
    assert!(archive["archived"].as_array().unwrap().is_empty(), "{archive}");
    // 缺列时来源侧也读不出来，归类为「待同步」而不是跳过：没有状态列就没有归档可对齐。
    let pending = archive["pending"].as_array().unwrap();
    let skipped = archive["skipped"].as_array().unwrap();
    assert_eq!(pending.len() + skipped.len(), 1, "{archive}");
    let reason = pending
        .first()
        .or_else(|| skipped.first())
        .and_then(|item| item["reason"].as_str())
        .unwrap_or_default();
    assert!(reason.contains("状态列"), "{reason}");
}

/// 来源侧还没归档：归入「待同步」并说明「归档后再同步即可补齐」，不动目标。
#[test]
fn claim_archive_reports_pending_when_source_not_archived() {
    let env = ready_env_with_status("claim-archive-source-not-archived");
    let (pairs, target_id) = claim_scene(&env, "completed");
    env.set_status("sess-1", "completed");

    let report = archive_claimed(&env, &pairs);
    assert_eq!(report["attempted"], 0, "{report}");
    assert_eq!(report["pending"].as_array().unwrap().len(), 1, "{report}");
    assert!(report["skipped"].as_array().unwrap().is_empty(), "{report}");
    assert!(
        report["pending"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("尚未归档"),
        "{report}"
    );
    assert_eq!(
        env.status_of(&target_id).as_deref(),
        Some("completed"),
        "待同步不得改动目标状态"
    );
}

/// 幂等：重复执行不产生新副本、不重复归档；同一对在入参里出现两次也只处理一次。
#[test]
fn claim_archive_is_idempotent() {
    let env = ready_env_with_status("claim-archive-idempotent");
    let (pairs, target_id) = claim_scene(&env, "completed");
    let body_files_before = env.body_files().len();

    // 入参重复列出同一对：只能算一次。
    let duplicated = vec![pairs[0].clone(), pairs[0].clone()];
    let first = archive_claimed(&env, &duplicated);
    assert_eq!(first["attempted"], 1, "{first}");
    assert_eq!(first["archived"].as_array().unwrap().len(), 1, "{first}");
    assert_eq!(env.status_of(&target_id).as_deref(), Some("archived"));

    // 再执行一次：目标已是 archived → 记为 noop，不再写入。
    let second = archive_claimed(&env, &pairs);
    assert_eq!(second["attempted"], 0, "{second}");
    assert_eq!(second["archived"].as_array().unwrap().len(), 1, "{second}");
    assert_eq!(second["archived"][0]["noop"], true, "{second}");
    assert_eq!(
        second["archived"][0]["targetSessionId"],
        target_id.as_str(),
        "组内每对只出现一次"
    );
    assert_eq!(env.body_files().len(), body_files_before, "不得产生新副本");
    assert_eq!(env.status_of(&target_id).as_deref(), Some("archived"));
}

/// 只针对本次新认领生成凭据：原本已关联的组一个预览凭据都不应该多出来。
#[test]
fn claim_archive_creates_preview_token_only_for_new_claims() {
    let env = ready_env_with_status("claim-archive-token-scope");
    // 组 1：正常复制建立（sess-1 → 新副本），目标停在 completed。
    let first = copy(&env, "uid-b", &["sess-1"]);
    let linked_target = env.first_copy_id(&first);
    env.set_status("sess-1", "completed");
    env.set_status(&linked_target, "completed");
    let tokens_before = token_files(&env);

    // 组 2：另起一条来源会话，目标账号里放一份同内容且**未关联**的会话 → 本次新认领。
    env.add_session("sess-2", "uid-a", "标题一");
    env.add_body("sess-2", &body_text("sess-2"));
    env.add_session("sess-dup", "uid-b", "标题一");
    env.add_body("sess-dup", &body_text("sess-dup"));
    env.set_status("sess-dup", "completed");
    env.set_status("sess-2", "archived");
    let report = copy(&env, "uid-b", &["sess-2"]);
    let claims = claimed_pairs_from_report(&report);
    assert_eq!(claims.len(), 1, "{report}");
    assert_eq!(claims[0].source_session_id, "sess-2");
    assert_eq!(claims[0].target_session_id, "sess-dup");

    let archive = archive_claimed(&env, &claims);
    assert_eq!(archive["archived"].as_array().unwrap().len(), 1, "{archive}");
    assert_eq!(env.status_of("sess-dup").as_deref(), Some("archived"));
    assert_eq!(
        env.status_of(&linked_target).as_deref(),
        Some("completed"),
        "原本已关联的组不受影响"
    );
    assert_eq!(
        token_files(&env),
        tokens_before + 1,
        "只应为本次新认领的那一对生成一份新凭据"
    );
}

/// 写前复核：凭据生成之后目标状态被改动（执行中变化）→ 跳过且不写坏目标。
#[test]
fn claim_archive_skips_when_target_changes_before_write() {
    let env = ready_env_with_status("claim-archive-preflight");
    let (pairs, target_id) = claim_scene(&env, "completed");
    // 在「凭据已生成、写前复核还没跑」之间把目标改成 generating。
    let report = super::archive_claimed::archive_claimed_sessions_at(
        &env.paths(),
        WbVariant::Cn,
        &env.target("uid-b"),
        &pairs,
        |_| false,
        || env.set_status(&target_id, "working"),
    )
    .unwrap();
    assert_eq!(report["attempted"], 1, "{report}");
    assert!(report["archived"].as_array().unwrap().is_empty(), "{report}");
    assert_eq!(
        report["skipped"].as_array().unwrap().len(),
        1,
        "写前复核必须拦住：{report}"
    );
    assert!(
        report["skipped"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("已变化"),
        "{report}"
    );
    assert_eq!(
        env.status_of(&target_id).as_deref(),
        Some("working"),
        "不得把执行中变化的状态写坏"
    );
}

/// 预览凭据目录里的文件数（判断是否多了凭据）。
fn token_files(env: &Env) -> usize {
    std::fs::read_dir(env.paths.preview_tokens_dir())
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
                .count()
        })
        .unwrap_or(0)
}
