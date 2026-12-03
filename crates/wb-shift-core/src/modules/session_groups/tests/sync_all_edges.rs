    // -----------------------------------------------------------------------
    // issue #231：QA 独立复核（`plan_from_detail` 的边界载荷）
    //
    // 这些载荷**都不是**正常产出的形态，但它们决定「一个坏组会不会拖垮整次批量」：
    // 该函数只读载荷、不写盘，所以任何输入都必须给出确定的 GroupPlan，不能 panic。
    //
    // 与 `sync_all.rs`（正常出口）分两文件、同一 `mod tests`：helper 与 `use` 共用，
    // 因此这里**不要**再写一份 `group_detail`。拆分的唯一原因是行数（原单文件 519 行越过
    // 500 行阈值），拆完两个文件都在阈值内，所以 `docs/ARCHITECTURE.md` 的豁免表里**不再**
    // 登记本目录的测试文件——`scripts/check-structure.mjs` 会双向校验这件事。
    // -----------------------------------------------------------------------

    /// 来源成员自己被标成 `behind`（理论不可能，但载荷可被篡改/构造）：仍不得被选成目标。
    ///
    /// 来源→来源的「同步」在 `resolve_pair` 会被拒（来源与目标必须是不同成员），
    /// 但那是一条目标级 skipped；不该出现的更早，故这里钉住筛选口径。
    #[test]
    fn plan_never_targets_the_source_even_when_it_is_marked_behind() {
        let detail = group_detail(
            Some("src"),
            &[("src", "behind"), ("a", "behind"), ("b", "latest")],
        );

        match plan_from_detail(&detail) {
            GroupPlan::Ready {
                source_member_id,
                targets,
                ..
            } => {
                assert_eq!(source_member_id, "src");
                assert_eq!(targets, vec!["a".to_string()], "来源自身绝不进目标清单");
            }
            other => panic!("有来源且有落后副本时必须可执行，实际：{other:?}"),
        }
    }

    /// 来源 id 不在 `members` 里（组被并发改写 / 载荷截断）：不 panic，照常给出目标，
    /// 由下游 `resolve_pair` 报「来源成员已失效」并计为该目标 skipped（不写任何东西）。
    ///
    /// 这里不把「来源不存在」提前判成整组跳过，是为了不在这一步复制 `resolve_pair` 的判据；
    /// 但一旦 `plan_from_detail` 改成 panic 或 `unwrap`，整次跨组批量会被一个坏组带崩。
    #[test]
    fn plan_tolerates_source_missing_from_members() {
        let detail = group_detail(Some("ghost"), &[("a", "behind"), ("b", "latest")]);

        match plan_from_detail(&detail) {
            GroupPlan::Ready {
                source_member_id,
                targets,
                ..
            } => {
                assert_eq!(source_member_id, "ghost");
                assert_eq!(targets, vec!["a".to_string()]);
            }
            other => panic!("来源缺失也不应 panic，实际：{other:?}"),
        }
    }

    /// `versionStatus` 缺失 / null / 非字符串（老载荷或第三方写入）一律不算 `behind`。
    #[test]
    fn plan_ignores_members_without_a_string_version_status() {
        let detail = json!({
            "title": "残缺载荷",
            "safeSourceMemberId": "src",
            "members": [
                { "memberId": "src", "versionStatus": "latest" },
                { "memberId": "no-status" },
                { "memberId": "null-status", "versionStatus": Value::Null },
                { "memberId": "num-status", "versionStatus": 1 },
                { "memberId": "ok", "versionStatus": "behind" },
            ],
        });

        match plan_from_detail(&detail) {
            GroupPlan::Ready { targets, .. } => {
                assert_eq!(targets, vec!["ok".to_string()], "只认字符串 `behind`");
            }
            other => panic!("有合法 behind 成员时应可执行，实际：{other:?}"),
        }
    }

    /// `members` 缺失 / 不是数组（载荷截断）：按「没有落后副本」跳过，不 panic。
    #[test]
    fn plan_skips_when_members_is_missing_or_not_an_array() {
        for detail in [
            json!({ "title": "无成员键", "safeSourceMemberId": "src" }),
            json!({ "title": "成员不是数组", "safeSourceMemberId": "src", "members": "x" }),
            json!({ "title": "成员为空", "safeSourceMemberId": "src", "members": [] }),
        ] {
            match plan_from_detail(&detail) {
                GroupPlan::Skip { reason_code, .. } => assert_eq!(reason_code, "noBehind"),
                other => panic!("无成员可同步时必须跳过，实际：{other:?}"),
            }
        }
    }

    /// `safeSourceMemberId` 不是字符串（null / 数字 / 缺失）：整组跳过且原因说清出路。
    #[test]
    fn plan_skips_when_safe_source_is_not_a_string() {
        for detail in [
            json!({ "title": "t", "safeSourceMemberId": Value::Null, "members": [{ "memberId": "a", "versionStatus": "behind" }] }),
            json!({ "title": "t", "safeSourceMemberId": 7, "members": [{ "memberId": "a", "versionStatus": "behind" }] }),
            json!({ "title": "t", "members": [{ "memberId": "a", "versionStatus": "behind" }] }),
        ] {
            match plan_from_detail(&detail) {
                GroupPlan::Skip {
                    reason_code,
                    message,
                    ..
                } => {
                    assert_eq!(reason_code, "noSafeSource");
                    assert!(
                        message.contains("手动选择"),
                        "跳过原因必须告诉用户出路：{message}"
                    );
                }
                other => panic!("无可用来源时必须跳过，实际：{other:?}"),
            }
        }
    }

    /// 载荷出现重复 `memberId`（存储层保证不会发生）：只钉住「不 panic、不静默吞掉」。
    ///
    /// 去重责任在存储层（`LinkGroup.members` 的 member id 唯一）；这里若改成 `unwrap` /
    /// 索引访问，一个被篡改的载荷就能让整次跨组批量 panic 掉其它组。
    #[test]
    fn plan_passes_duplicate_member_ids_through_without_panicking() {
        let detail = group_detail(Some("src"), &[("a", "behind"), ("a", "behind")]);

        match plan_from_detail(&detail) {
            GroupPlan::Ready { targets, .. } => {
                assert_eq!(targets.len(), 2, "重复 id 原样透传（去重由存储层保证）");
            }
            other => panic!("重复成员不应改变可执行结论，实际：{other:?}"),
        }
    }

    /// 档位校验必须在**任何存储读取之前**完成：错档位请求不得去碰真实数据目录。
    ///
    /// 这三条都是 `validate_scope` 的既有文案，跨组入口必须与单组入口逐字一致 ——
    /// 否则前端按文案分支的提示会失配。
    #[test]
    fn sync_all_safe_validates_scope_before_touching_any_store() {
        let ids = vec!["g-1".to_string()];

        assert_eq!(
            sync_all_safe(SessionClient::Workbuddy, Some(WbVariant::Cn), &ids, false).unwrap_err(),
            "只有 CodeBuddy IDE 支持档位筛选"
        );
        assert_eq!(
            sync_all_safe(SessionClient::CodebuddyIde, None, &ids, false).unwrap_err(),
            "CodeBuddy IDE 请求必须指定 cn 或 ai 档位"
        );
        // 空列表 + 错档位：报档位错误，说明校验发生在「入参非空」检查之前、也在读存储之前。
        assert_eq!(
            sync_all_safe(SessionClient::Jetbrains, Some(WbVariant::Ai), &[], false).unwrap_err(),
            "只有 CodeBuddy IDE 支持档位筛选"
        );
    }

    /// 空入参在四个客户端上都按同一句文案拒绝（前端 N=0 时不放按钮，接口仍要自己兜住）。
    ///
    /// 只跑「空列表」这一条：非空入参会去读客户端存储，用例不得触碰真实数据。
    #[test]
    fn sync_all_safe_rejects_empty_group_list_for_every_client() {
        for client in [
            SessionClient::Workbuddy,
            SessionClient::CodebuddyIde,
            SessionClient::VscodeExt,
            SessionClient::Jetbrains,
        ] {
            // CodeBuddy IDE 必须先过档位校验，单独给它一个合法档位。
            let scope = (client == SessionClient::CodebuddyIde).then_some(WbVariant::Cn);
            assert_eq!(
                sync_all_safe(client, scope, &[], false).unwrap_err(),
                "没有需要同步的会话组",
                "{client:?} 的空入参应被拒绝"
            );
        }
    }

// ---------------------------------------------------------------------------
// issue #62（可见性）：组内有副本但**无法判定先后**时，不能报成「已是最新」
//
// `plan_from_detail` 只收 `behind`（判据不放宽，`unknown` 永远不进 `targets`），但「没有
// `behind`」有两种完全不同的成因：真的没有待同步的副本，还是有一份副本缺可验证的配对基线
// 因而判不了。旧文案把两者都说成「可能已经是最新」，用户看到的就是「它说没事，但那些副本
// 明明落后」。下面四条分别钉住这两条出口、「判据不放宽」与「只有来源自己」的边界。

// ---------------------------------------------------------------------------



/// 构造 `plan_from_detail` 真正读到的字段子集；`None` 表示该成员没有 `versionStatus` 键。
fn plan_detail(source: &str, members: &[(&str, Option<&str>)]) -> Value {
    let members = members
        .iter()
        .map(|(member_id, version_status)| {
            let mut member = json!({ "memberId": member_id });
            if let Some(version_status) = version_status {
                member["versionStatus"] = json!(version_status);
            }
            member
        })
        .collect::<Vec<_>>();
    json!({
        "title": "组标题",
        "groupId": "g1",
        "safeSourceMemberId": source,
        "members": members,
    })
}

/// 回归：所有副本状态都**确定**（已最新 / 已失效 / 已被替代 / 内容不存在）→ 仍是 `noBehind`。
///
/// 这几种状态都说明该副本此刻没有可快进的内容，且原因在载荷里已经说清，不需要用户再确认；
/// 把它们当成「无法判定」会让每次批量同步都多出一堆「请人工确认」的噪音。
#[test]
fn plan_keeps_no_behind_when_every_member_status_is_definite() {
    let detail = plan_detail(
        "src",
        &[
            ("src", Some("latest")),
            ("a", Some("latest")),
            ("b", Some("stale")),
            ("c", Some("superseded")),
            ("d", Some("missing")),
        ],
    );

    match plan_from_detail(&detail) {
        GroupPlan::Skip {
            reason_code,
            message,
            ..
        } => {
            assert_eq!(
                reason_code, "noBehind",
                "状态全部确定时不得改口径：{message}"
            );
            assert!(
                message.contains("没有待同步的副本"),
                "确定没有待同步内容时照旧给原文案：{message}"
            );
        }
        other => panic!("没有 behind 成员的组必须跳过，实际：{other:?}"),
    }
}

/// 有成员、无 `behind`、至少一个 `unknown` → `unverifiable`，且**仍整组跳过**（判据不放宽）。
///
/// 这是 issue #62 里「不改安全判据」的那一半：只换回执口径，不让无法判定的副本进批量。
#[test]
fn plan_reports_unverifiable_when_a_member_has_no_comparable_baseline() {
    // 显式 `unknown` 与缺 `versionStatus` 键都表示「判不了」，两种载荷必须同一条出口。
    for members in [
        vec![("src", Some("latest")), ("a", Some("unknown"))],
        vec![("src", Some("latest")), ("a", None)],
    ] {
        let detail = plan_detail("src", &members);

        match plan_from_detail(&detail) {
            GroupPlan::Skip {
                reason_code,
                message,
                title,
            } => {
                assert_eq!(
                    reason_code, "unverifiable",
                    "判不了就必须说「判不了」，不能报成已是最新：{message}"
                );
                // 文案要可行动：说清为什么判不了、以及用户下一步做什么。
                assert!(
                    message.contains("配对基线") && message.contains("人工确认"),
                    "文案必须可行动（说明成因 + 出路）：{message}"
                );
                assert_eq!(title, "组标题", "跳过原因要能对上组名");
            }
            // 关键断言：无法判定的副本**不得**进批量（`Ready` 就意味着判据被放宽了）。
            other => panic!("无法判定先后的组必须整组跳过，实际：{other:?}"),
        }
    }
}

/// `unknown` 与 `behind` 并存：只有 `behind` 那个进 `targets`，`unknown` 一个都不进。
///
/// 上一条钉住「整组跳过」，这条钉住「判据逐成员生效」——两件事一起看，才能说明新原因码
/// 只是报告口径，没有把 `unknown` 偷偷变成可同步目标。
#[test]
fn plan_still_targets_only_behind_members_when_others_are_unknown() {
    let detail = plan_detail(
        "src",
        &[
            ("src", Some("latest")),
            ("unknown-a", Some("unknown")),
            ("behind-b", Some("behind")),
            ("no-status", None),
        ],
    );

    match plan_from_detail(&detail) {
        GroupPlan::Ready {
            source_member_id,
            targets,
            ..
        } => {
            assert_eq!(source_member_id, "src");
            assert_eq!(
                targets,
                vec!["behind-b".to_string()],
                "无法判定的成员绝不能被选成同步目标"
            );
        }
        other => panic!("有 behind 成员时仍应可执行，实际：{other:?}"),
    }
}

/// 组内 `behind-b` + `unknown-c`：`c` 既不是目标、也必须**逐条出现在回执里**。
///
/// 这是 issue #62 可见性的最后一格：旧实现里 `c` 既不进 `targets` 也不进任何列表，用户看到
/// 「成功 1 个副本」，却永远不知道那份副本为什么没被同步。现在它进 `skipped`
/// （`reasonCode: "unverifiable"`、带 `targetMemberId`），且**依然不算失败**（不进 `errors`）。
#[test]
fn plan_reports_a_mixed_group_member_as_skipped_not_as_a_target() {
    let detail = plan_detail(
        "src",
        &[
            ("src", Some("latest")),
            ("behind-b", Some("behind")),
            ("unknown-c", Some("unknown")),
        ],
    );

    let unverifiable = match plan_from_detail(&detail) {
        GroupPlan::Ready {
            targets,
            unverifiable,
            ..
        } => {
            // 判据一个字都没放宽：能同步的只有 behind 那个。
            assert_eq!(targets, vec!["behind-b".to_string()]);
            unverifiable
        }
        other => panic!("有 behind 成员时仍应可执行，实际：{other:?}"),
    };
    assert_eq!(
        unverifiable,
        vec!["unknown-c".to_string()],
        "组内判不了先后的副本必须被点名，不能静默消失"
    );

    // 与 `sync_all_safe` 同一条写入路径：空报告 → 逐条补 `skipped`。
    let mut report = empty_report();
    push_unverifiable_skips(&mut report, "g-1", &unverifiable);

    let skipped = report["skipped"].as_array().expect("skipped 必须是数组");
    assert_eq!(skipped.len(), 1, "一条副本一条回执：{report}");
    assert_eq!(skipped[0]["groupId"], "g-1", "{report}");
    assert_eq!(skipped[0]["targetMemberId"], "unknown-c", "{report}");
    assert_eq!(skipped[0]["reasonCode"], "unverifiable", "{report}");
    let message = skipped[0]["message"].as_str().expect("message 必须是字符串");
    assert!(
        message.contains("配对基线") && message.contains("人工确认"),
        "文案要与整组跳过同源、且可行动：{message}"
    );
    // 「没跑」不是「跑了但失败」：不得出现在 errors 里，也不得产生同步成功记录。
    assert!(
        report["errors"]
            .as_array()
            .expect("errors 必须是数组")
            .is_empty(),
        "{report}"
    );
    assert!(
        report["synced"]
            .as_array()
            .expect("synced 必须是数组")
            .is_empty(),
        "还没进入执行段，不该有成功记录：{report}"
    );
}

/// 组里只有来源自己 → 仍是 `noBehind`，**不能**误报 `unverifiable`。
///
/// 来源不是「待同步的副本」，它的状态由 `safeSourceMemberId` 决定；这里连「来源自己被标成
/// unknown」都一并钉住，避免把来源的状态算成「有副本判不了」。
#[test]
fn plan_keeps_no_behind_when_the_group_only_holds_the_source() {
    for source_status in ["latest", "unknown"] {
        let detail = plan_detail("src", &[("src", Some(source_status))]);

        match plan_from_detail(&detail) {
            GroupPlan::Skip { reason_code, .. } => assert_eq!(
                reason_code, "noBehind",
                "只有来源自己的组没有待同步副本（来源状态 {source_status}）"
            ),
            other => panic!("只有来源的组必须跳过，实际：{other:?}"),
        }
    }
}
