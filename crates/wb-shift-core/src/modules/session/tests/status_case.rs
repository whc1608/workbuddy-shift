// ---------------------------------------------------------------------------
// `sessions.status` 的大小写 / 首尾空格不敏感比较
// ---------------------------------------------------------------------------
//
// 实测证据（本机真实 WorkBuddy 5.12.2 库）：`sessions` 的 `status` 列定义是
// `TEXT NOT NULL DEFAULT 'Completed'`（大写 C），但 872 行真实数据里出现的值全是小写
// （`completed` 608 / `active` 130 / `error` 123 / `working` 5 / `terminated` 5 /
// `pending` 1）。所以「靠列默认值插入的行」会是大写 `Completed`，历史数据还可能带首尾空格，
// 而按字面量 `==` 比较会把这些行判成「未知状态」——归档传导与幂等判定都会**静默**失效
// （不报错、不回执，用户只看到「归档传不过去」）。
//
// 下面四条守住改造后的口径：大小写/空格变体**命中**，近似值（`complete` / `archivedx`
// 这类）**仍然不命中**——后者是防止把判定放宽成 `starts_with` 的护栏。

/// 造一个「正文一致 + 来源与目标状态由调用方指定」的场景，返回（组号, 目标会话 id）。
fn status_case_scene(env: &Env, source_status: &str, target_status: &str) -> (String, String) {
    let report = copy(env, "uid-b", &["sess-1"]);
    let target_id = env.first_copy_id(&report);
    env.set_status("sess-1", source_status);
    env.set_status(&target_id, target_status);
    let preview_report = preview(env, "uid-b");
    let group = &preview_report["groups"][0];
    assert_eq!(
        group["verdict"], "identical",
        "本用例只改状态，正文必须仍然一致：{preview_report}"
    );
    (
        group["groupId"].as_str().unwrap_or_default().to_string(),
        target_id,
    )
}

/// 目标状态是大写 / 带空格的终态时，归档授权必须与小写完全一致。
///
/// 改造前 `ARCHIVE_TARGET_TERMINAL_STATUSES.contains(&status)` 是大小写敏感的：
/// 目标行若是列默认值写下的 `Completed`，预览不会下发 `archiveAction`，同步也永远不会
/// 把归档传过去，而且没有任何原因码能解释。
#[test]
fn archive_sync_accepts_target_status_in_any_case_or_padding() {
    let allowed = [
        "completed",
        "Completed",
        " COMPLETED ",
        "Active",
        "Terminated",
        " error ",
    ];
    for (index, target_status) in allowed.iter().enumerate() {
        let env = ready_env_with_status(&format!("status-case-target-{index}"));
        let (group_id, target_id) = status_case_scene(&env, "archived", target_status);

        let preview_report = preview(&env, "uid-b");
        let group = &preview_report["groups"][0];
        assert_eq!(
            group["archiveAction"], "statusOnly",
            "目标状态 {target_status:?} 必须仍被认定为可归档：{preview_report}"
        );
        let token = group["previewToken"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        let report = sync(
            &env,
            "uid-b",
            &[selection(&group_id, &token, SyncMode::StatusOnly)],
        );
        assert_eq!(
            report["synced"].as_array().map(Vec::len),
            Some(1),
            "{target_status:?}: {report}"
        );
        assert_eq!(
            env.status_of(&target_id).as_deref(),
            Some("archived"),
            "{target_status:?} 的目标必须真的被归档"
        );
    }
}

/// 来源状态是大写 / 带空格的 `archived` 时，同样必须授权归档。
///
/// 改造前 `source_status != SESSION_STATUS_ARCHIVED` 会判成「来源尚未归档」→
/// `ArchiveBlocker::Pending`，回执上写的是「来源会话状态为 Archived，尚未归档」，
/// 用户根本没法看懂这是同一个值。
#[test]
fn archive_sync_accepts_a_case_variant_archived_source() {
    let sources = ["archived", "Archived", " ARCHIVED "];
    for (index, source_status) in sources.iter().enumerate() {
        let env = ready_env_with_status(&format!("status-case-source-{index}"));
        let (group_id, target_id) = status_case_scene(&env, source_status, "completed");

        let preview_report = preview(&env, "uid-b");
        let group = &preview_report["groups"][0];
        assert_eq!(
            group["archiveAction"], "statusOnly",
            "来源状态 {source_status:?} 必须仍被认定为已归档：{preview_report}"
        );
        let token = group["previewToken"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        let report = sync(
            &env,
            "uid-b",
            &[selection(&group_id, &token, SyncMode::StatusOnly)],
        );
        assert_eq!(
            report["synced"].as_array().map(Vec::len),
            Some(1),
            "{source_status:?}: {report}"
        );
        assert_eq!(env.status_of(&target_id).as_deref(), Some("archived"));
    }
}

/// 近似值仍然不得命中：大小写不敏感**不是**放宽成前缀 / 包含匹配。
///
/// 这条是负向护栏：若有人把 `status_matches` 改成 `starts_with` / `contains`，
/// `complete` 就会被当成 `completed`、`archivedx` 会被当成 `archived`，
/// 于是「跑了一半就被中断的会话」和「名字只是像归档」的未知状态都会被授予归档权限。
#[test]
fn archive_sync_still_rejects_near_miss_status_values() {
    // 目标侧近似值：都不在终态白名单里。
    for (index, denied) in ["complete", "completedx", "complet ed", "activ"]
        .iter()
        .enumerate()
    {
        let env = ready_env_with_status(&format!("status-near-target-{index}"));
        let (_, target_id) = status_case_scene(&env, "archived", denied);
        let preview_report = preview(&env, "uid-b");
        let group = &preview_report["groups"][0];
        assert!(
            group["archiveAction"].is_null(),
            "近似值 {denied:?} 不得授权归档：{preview_report}"
        );
        assert_eq!(
            env.status_of(&target_id).as_deref(),
            Some(*denied),
            "未授权时不得写入目标状态"
        );
    }
    // 来源侧近似值：都不算「已归档」。
    for (index, denied) in ["archivedx", "archiv", "archive d"].iter().enumerate() {
        let env = ready_env_with_status(&format!("status-near-source-{index}"));
        let (_, target_id) = status_case_scene(&env, denied, "completed");
        let preview_report = preview(&env, "uid-b");
        let group = &preview_report["groups"][0];
        assert!(
            group["archiveAction"].is_null(),
            "来源状态 {denied:?} 不得被视为已归档：{preview_report}"
        );
        assert_eq!(
            env.status_of(&target_id).as_deref(),
            Some("completed"),
            "目标状态不得被改动"
        );
    }
}

/// `status_matches` 单元口径：`trim` + ASCII 大小写不敏感，且不做前缀匹配。
///
/// 除 `archive_qualifies` / `archive_blocker` 外，`archive_claimed` 的幂等判定
/// （「目标已经是 `archived` 就什么都不做」）也走这个函数——那条路径不经过预览，
/// 所以必须有单元级护栏。
#[test]
fn status_matches_ignores_case_and_padding_but_not_prefixes() {
    let terminal = super::ARCHIVE_TARGET_TERMINAL_STATUSES;
    let settled = super::SETTLED_ROW_STATUSES;
    let archived = [super::SESSION_STATUS_ARCHIVED];

    for hit in ["completed", "Completed", " COMPLETED ", "Active", "error"] {
        assert!(
            super::status_matches(hit, &terminal),
            "{hit:?} 应命中归档终态白名单"
        );
    }
    for hit in ["archived", "Archived", " ARCHIVED "] {
        assert!(
            super::status_matches(hit, &archived),
            "{hit:?} 应命中「已归档」"
        );
        assert!(super::status_matches(hit, &settled), "{hit:?} 属于已结束集合");
    }
    for denied in [
        "complete",
        "completedx",
        "complet",
        "archivedx",
        "archiv",
        "workin",
        "",
        "   ",
    ] {
        assert!(
            !super::status_matches(denied, &terminal),
            "{denied:?} 不得命中终态白名单"
        );
        assert!(
            !super::status_matches(denied, &archived),
            "{denied:?} 不得命中「已归档」"
        );
        assert!(
            !super::status_matches(denied, &settled),
            "{denied:?} 不得命中已结束集合"
        );
    }
}

/// 复制归一：终态的**大小写/空格变体**原样保留，其余一律归一为 `completed`。
///
/// `normalize_copy_row_status` 早就用了 `eq_ignore_ascii_case`，这条把它钉住——
/// 它与归档判定共用同一份 `SETTLED_ROW_STATUSES`，两边口径不能分叉。
#[test]
fn copy_normalization_keeps_case_variant_terminal_status_verbatim() {
    let text = |value: &str| rusqlite::types::Value::Text(value.to_string());
    for kept in [
        "completed",
        "Completed",
        " ERROR ",
        "Terminated",
        "Archived",
    ] {
        assert_eq!(
            normalize_copy_row_status(text(kept)),
            text(kept),
            "{kept:?} 是已结束状态，副本行必须原样保留"
        );
    }
    for normalized in ["working", "Active", "Pending", "complete", "completedx"] {
        assert_eq!(
            normalize_copy_row_status(text(normalized)),
            text("completed"),
            "{normalized:?} 说明客户端可能还把它当运行中，副本里没有东西在跑"
        );
    }
    // 非文本值（含 NULL）原样返回：归一不得凭空造出一个状态。
    assert_eq!(
        normalize_copy_row_status(rusqlite::types::Value::Null),
        rusqlite::types::Value::Null
    );
}
