// ---------------------------------------------------------------------------
// issue #62：执行段不得因为一个目标没做成而丢掉其余目标
//
// 用户实测「点一次同步只成功 1 个」。已排除「只选了一个目标」（`plan_from_detail` 会取
// 全部 `behind` 成员，见 `tests/sync_all.rs`），剩下的可改部分在执行段：改造前
// `run_prepared` 遇到第一个写盘错误或 `needsRecovery` 就 `break`，后面的目标连试都不试。
//
// 下面五条把执行段编排的语义钉死（执行动作由闭包注入，不读真实存储）：
// 目标级失败继续、批次级失败停下并把余下记为**未尝试**、全成功与改造前一致、
// 单个目标 `needsRecovery` 继续、内核错误的成败分档。
// ---------------------------------------------------------------------------

use super::sync_all::{run_prepared_with, PreparedTarget, TargetOutcome};

/// 造一个执行段就绪目标（只填编排与回执真正读到的字段）。
fn prepared_target(group_id: &str, title: &str, target_member_id: &str) -> PreparedTarget {
    let member = |member_id: &str| LinkMember {
        member_id: member_id.to_string(),
        account_id: None,
        uid: format!("uid-{member_id}"),
        session_id: format!("sess-{member_id}"),
        variant: Some(WbVariant::Cn),
        state: MemberState::Active,
        linked_at: 0,
        last_synced_at: None,
    };
    let source = member("src");
    let target = member(target_member_id);
    PreparedTarget {
        group_id: group_id.to_string(),
        title: title.to_string(),
        pair: PairContext {
            group: LinkGroup {
                id: group_id.to_string(),
                variant: WbVariant::Cn,
                created_at: 0,
                members: vec![source.clone(), target.clone()],
                pair_bases: Vec::new(),
            },
            source,
            target,
            source_account: json!({ "id": "acc-src", "uid": "uid-src" }),
            target_account: json!({ "id": "acc-tgt", "uid": "uid-tgt" }),
        },
        selection: SyncSelection {
            group_id: group_id.to_string(),
            preview_token: format!("token-{target_member_id}"),
            mode: SyncMode::FastForward,
        },
    }
}

/// 空报告：与 `sync_all_safe` 初始化出来的 schema **逐键一致**（漏键会让断言假通过）。
fn empty_report() -> Value {
    json!({
        "client": "workbuddy",
        "variantScope": Value::Null,
        "groups": [],
        "skippedGroups": [],
        "synced": [],
        "skipped": [],
        "errors": [],
        "notAttempted": [],
        "needsRecovery": false,
        "temporaryFiles": [],
    })
}

/// 一份「该目标同步成功」的子报告：故意不带 `groupId`，用来验证编排层会补。
fn synced_item(target_member_id: &str) -> Value {
    json!({
        "synced": [{ "targetMemberId": target_member_id, "mode": "fastForward" }],
        "skipped": [],
        "errors": [],
        "needsRecovery": false,
        "temporaryFiles": [],
    })
}

/// 三个目标、中间那个写盘失败：另外两个仍然同步成功，失败那个有明确原因（不 panic）。
///
/// 这是 issue #62 的直接回归用例：改造前这里只会剩 1 条 `synced` + 1 条 `errors`，
/// 第三个目标连执行都不会执行。
#[test]
fn run_prepared_continues_after_a_single_target_write_failure() {
    let prepared = vec![
        prepared_target("g-1", "组一", "m-1"),
        prepared_target("g-2", "组二", "m-2"),
        prepared_target("g-3", "组三", "m-3"),
    ];
    let mut executed: Vec<String> = Vec::new();

    let report = run_prepared_with(empty_report(), prepared, |pair, _| {
        let target = pair.target.member_id.clone();
        executed.push(target.clone());
        if target == "m-2" {
            TargetOutcome::Failed("目标内容保存失败：拒绝访问".to_string())
        } else {
            TargetOutcome::Reported(synced_item(&target))
        }
    });

    assert_eq!(
        executed,
        vec!["m-1".to_string(), "m-2".to_string(), "m-3".to_string()],
        "中间目标失败不得让后面的目标被跳过：{executed:?}"
    );
    let synced = report["synced"].as_array().expect("synced 必须是数组");
    assert_eq!(synced.len(), 2, "另外两个目标必须同步成功：{report}");
    assert_eq!(synced[0]["targetMemberId"], "m-1", "{report}");
    assert_eq!(synced[1]["targetMemberId"], "m-3", "{report}");
    // 子报告不带 groupId，编排层必须补上，否则用户没法回溯到组。
    assert_eq!(synced[0]["groupId"], "g-1", "{report}");
    assert_eq!(synced[1]["groupId"], "g-3", "{report}");

    let errors = report["errors"].as_array().expect("errors 必须是数组");
    assert_eq!(errors.len(), 1, "失败只有一条：{report}");
    assert_eq!(errors[0]["targetMemberId"], "m-2", "{report}");
    assert_eq!(errors[0]["reasonCode"], "targetFailed", "{report}");
    assert_eq!(errors[0]["groupId"], "g-2", "{report}");
    let error_text = errors[0]["error"].as_str().expect("error 必须是字符串");
    assert!(
        error_text.contains("组二") && error_text.contains("拒绝访问"),
        "失败原因要能定位到组、也保留原始原因：{error_text}"
    );
    assert!(
        report["notAttempted"]
            .as_array()
            .expect("notAttempted 必须是数组")
            .is_empty(),
        "目标级失败不该产生「未尝试」条目：{report}"
    );
}

/// 第一个目标就遇到**批次级**失败：余下两个记「未尝试」，不是「失败」，且一个都没被写。
///
/// 「没跑」与「跑了但没成」混在一起，用户看到的数字会离谱（例如 3 个组报 2 个失败，
/// 其实那 2 个根本没人碰过）。执行闭包是唯一的写入出口，所以「只被调用一次」就等于
/// 「后两个目标没有被写」。
#[test]
fn run_prepared_marks_remaining_targets_not_attempted_after_a_batch_failure() {
    let prepared = vec![
        prepared_target("g-1", "组一", "m-1"),
        prepared_target("g-2", "组二", "m-2"),
        prepared_target("g-3", "组三", "m-3"),
    ];
    let mut executed: Vec<String> = Vec::new();

    let report = run_prepared_with(empty_report(), prepared, |pair, _| {
        executed.push(pair.target.member_id.clone());
        if pair.target.member_id == "m-1" {
            TargetOutcome::Aborted("会话数据无法打开，无法读取会话状态".to_string())
        } else {
            TargetOutcome::Reported(synced_item(&pair.target.member_id))
        }
    });

    assert_eq!(
        executed,
        vec!["m-1".to_string()],
        "批次级失败之后不得再执行任何目标：{executed:?}"
    );
    assert!(
        report["synced"]
            .as_array()
            .expect("synced 必须是数组")
            .is_empty(),
        "未尝试的目标不得产生同步记录：{report}"
    );

    let errors = report["errors"].as_array().expect("errors 必须是数组");
    assert_eq!(
        errors.len(),
        1,
        "只有真正执行过的那一个才算失败：{report}"
    );
    assert_eq!(errors[0]["targetMemberId"], "m-1", "{report}");
    assert_eq!(errors[0]["reasonCode"], "batchAborted", "{report}");

    let not_attempted = report["notAttempted"]
        .as_array()
        .expect("notAttempted 必须是数组");
    assert_eq!(not_attempted.len(), 2, "余下两个目标记「未尝试」：{report}");
    assert_eq!(not_attempted[0]["targetMemberId"], "m-2", "{report}");
    assert_eq!(not_attempted[1]["targetMemberId"], "m-3", "{report}");
    for item in not_attempted {
        assert_eq!(item["reasonCode"], "batchAborted", "{item}");
        assert!(item["groupId"].as_str().is_some(), "未尝试条目也要能回溯到组：{item}");
        let message = item["message"].as_str().expect("message 必须是字符串");
        assert!(
            message.contains("未执行") && message.contains("会话数据无法打开"),
            "未尝试的条目要说清为什么没跑、以及是哪个原因：{message}"
        );
    }
    // 关键：未尝试的目标**不得**出现在 errors 里（否则前端按 errors.length 会当失败计数）。
    for error in errors {
        let target = error["targetMemberId"].as_str().unwrap_or_default();
        assert_ne!(target, "m-2", "未尝试的目标不得被算成失败：{report}");
        assert_ne!(target, "m-3", "未尝试的目标不得被算成失败：{report}");
    }
}

/// 三个目标全部成功：报告与改造前一致（没有 notAttempted、三条 synced、零 errors）。
#[test]
fn run_prepared_reports_every_success_like_before() {
    let prepared = vec![
        prepared_target("g-1", "组一", "m-1"),
        prepared_target("g-2", "组二", "m-2"),
        prepared_target("g-3", "组三", "m-3"),
    ];

    let report = run_prepared_with(empty_report(), prepared, |pair, _| {
        TargetOutcome::Reported(synced_item(&pair.target.member_id))
    });

    let synced = report["synced"].as_array().expect("synced 必须是数组");
    assert_eq!(synced.len(), 3, "{report}");
    for (index, group_id) in ["g-1", "g-2", "g-3"].iter().enumerate() {
        assert_eq!(&synced[index]["groupId"], group_id, "{report}");
    }
    assert!(
        report["errors"]
            .as_array()
            .expect("errors 必须是数组")
            .is_empty(),
        "{report}"
    );
    assert!(
        report["notAttempted"]
            .as_array()
            .expect("notAttempted 必须是数组")
            .is_empty(),
        "{report}"
    );
    assert_eq!(report["needsRecovery"], false, "{report}");
}

/// 单个目标报 `needsRecovery`：记一条能定位到该目标的失败，但**不中断**整批。
///
/// 恢复记录是按档位/会话记的：换一个账号仍然可以安全写入，且每个目标写前都有复核、
/// 写时有条件更新与备份，不存在「因为继续而半写」。整批的 `needsRecovery` 仍然置真，
/// 宿主照旧会拦启动。
#[test]
fn run_prepared_continues_after_a_target_needs_recovery() {
    let prepared = vec![
        prepared_target("g-1", "组一", "m-1"),
        prepared_target("g-2", "组二", "m-2"),
    ];

    let report = run_prepared_with(empty_report(), prepared, |pair, _| {
        let target = pair.target.member_id.clone();
        let mut item = synced_item(&target);
        if target == "m-1" {
            item["needsRecovery"] = json!(true);
        }
        TargetOutcome::Reported(item)
    });

    assert_eq!(
        report["needsRecovery"], true,
        "整批的恢复标记必须传导：{report}"
    );
    let synced = report["synced"].as_array().expect("synced 必须是数组");
    assert_eq!(
        synced.len(),
        2,
        "第二个目标仍要被处理（不因前一个需恢复而跳过）：{report}"
    );
    let errors = report["errors"].as_array().expect("errors 必须是数组");
    assert_eq!(errors.len(), 1, "{report}");
    assert_eq!(errors[0]["targetMemberId"], "m-1", "{report}");
    assert_eq!(errors[0]["reasonCode"], "needsRecovery", "{report}");
    assert!(
        report["notAttempted"]
            .as_array()
            .expect("notAttempted 必须是数组")
            .is_empty(),
        "{report}"
    );
}

/// 内核错误的成败分档：只有「目标账号正在使用」是按目标判定的，其余都是共享前置条件。
///
/// 这条用例守住 issue #62 的另一半：如果连 `SESSION_COPY_APP_RUNNING` 都被当成批次级，
/// 那么「5 个账号里正好有 1 个是当前登录账号」时又只会有 1 个成功。
#[test]
fn kernel_failure_scope_separates_per_target_gates_from_shared_ones() {
    let per_target = classify_kernel_failure(crate::modules::session::SESSION_COPY_APP_RUNNING.to_string());
    assert_eq!(
        per_target.scope,
        SyncFailureScope::Target,
        "目标账号正在使用只影响这一个目标"
    );
    assert_eq!(
        per_target.message,
        crate::modules::session::SESSION_COPY_APP_RUNNING
    );

    for shared in [
        "该档位暂不支持会话同步（档位 ai）",
        "同步记录不存在或不可用，无法同步会话",
        "源账号缺少 uid，无法同步会话",
        "目标账号缺少 uid，无法同步会话",
        "该客户端正在执行其它会话操作，请稍后重试",
    ] {
        let failure = classify_kernel_failure(shared.to_string());
        assert_eq!(
            failure.scope,
            SyncFailureScope::Batch,
            "共享前置条件不成立时必须停下整批：{shared}"
        );
        assert_eq!(failure.message, shared, "文案必须原样保留");
    }
}
