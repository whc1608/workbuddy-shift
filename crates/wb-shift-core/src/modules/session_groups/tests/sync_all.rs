    // -----------------------------------------------------------------------
    // issue #231：跨组安全批量同步的「组计划」筛选（纯函数，不读真实存储）
    //
    // `plan_from_detail` 决定一个组该不该进批量、进哪些目标。这里的四条用例是这条判断的
    // 全部出入口：没有安全来源 → 整组跳过；有来源 → 只取 behind 且非来源的成员；
    // 没有 behind → 跳过；标题缺失 → 空串（前端回退显示 groupId）。
    // -----------------------------------------------------------------------

    use super::sync_all::{plan_from_detail, push_unverifiable_skips, GroupPlan};

    /// 构造 `plan_from_detail` 真正读到的字段子集（`title` / `safeSourceMemberId` / `members`）。
    fn group_detail(source: Option<&str>, members: &[(&str, &str)]) -> Value {
        json!({
            "title": "会话标题",
            "groupId": "g1",
            "safeSourceMemberId": source,
            "members": members
                .iter()
                .map(|(member_id, version_status)| json!({
                    "memberId": member_id,
                    "versionStatus": version_status,
                }))
                .collect::<Vec<_>>(),
        })
    }

    /// 无安全来源（分歧组）→ 整组跳过，文案必须告诉用户出路（打开该组手动选）。
    #[test]
    fn plan_skips_group_without_a_safe_source() {
        let detail = group_detail(None, &[("a", "latest"), ("b", "diverge")]);

        match plan_from_detail(&detail) {
            GroupPlan::Skip {
                title,
                reason_code,
                message,
            } => {
                assert_eq!(reason_code, "noSafeSource");
                assert!(
                    message.contains("手动选择保留哪一份"),
                    "文案要给用户出路，实际：{message}"
                );
                assert_eq!(title, "会话标题", "跳过原因要能对上组名");
            }
            other => panic!("无安全来源的组必须整组跳过，实际：{other:?}"),
        }
    }

    /// 有来源 → 只取 behind 且非来源自己的成员（latest / stale / superseded 一律排除）。
    #[test]
    fn plan_selects_only_behind_members_excluding_the_source() {
        let detail = group_detail(
            Some("src"),
            &[
                ("src", "latest"),
                ("a", "behind"),
                ("b", "behind"),
                ("c", "latest"),
                ("d", "stale"),
            ],
        );

        match plan_from_detail(&detail) {
            GroupPlan::Ready {
                title,
                source_member_id,
                targets,
                // issue #62：Ready 多带一份「判不了先后」的成员清单（只用于回执，不进 targets）。
                // 这里的载荷全是确定状态（latest / behind），所以必须为空。
                unverifiable,
            } => {
                assert_eq!(title, "会话标题");
                assert_eq!(source_member_id, "src", "来源来自载荷，不在这里重算");
                assert_eq!(targets, vec!["a".to_string(), "b".to_string()]);
                assert!(
                    unverifiable.is_empty(),
                    "状态全部确定时不该产生「无法判定」条目：{unverifiable:?}"
                );
            }
            other => panic!("有来源且有落后副本的组必须可执行，实际：{other:?}"),
        }
    }

    /// 有来源但没有 behind 成员 → 跳过（该组已是最新，不该出现在执行清单里）。
    #[test]
    fn plan_skips_group_without_behind_members() {
        let detail = group_detail(Some("src"), &[("src", "latest"), ("a", "latest")]);

        match plan_from_detail(&detail) {
            GroupPlan::Skip { reason_code, .. } => assert_eq!(reason_code, "noBehind"),
            other => panic!("没有落后副本的组必须跳过，实际：{other:?}"),
        }
    }

    /// 详情缺 `title`（老载荷 / 组被删一半）→ 标题为空串，前端回退显示 `groupId`。
    #[test]
    fn plan_uses_empty_title_when_detail_has_none() {
        // 跳过分支：没有安全来源，同时缺 title。
        let skipped = json!({
            "safeSourceMemberId": Value::Null,
            "members": [{ "memberId": "a", "versionStatus": "diverge" }],
        });
        match plan_from_detail(&skipped) {
            GroupPlan::Skip { title, .. } => assert_eq!(title, ""),
            other => panic!("缺 title 且无来源时应跳过，实际：{other:?}"),
        }

        // 可执行分支：同样缺 title，但来源与落后副本齐全。
        let ready = json!({
            "safeSourceMemberId": "src",
            "members": [
                { "memberId": "src", "versionStatus": "latest" },
                { "memberId": "a", "versionStatus": "behind" },
            ],
        });
        match plan_from_detail(&ready) {
            GroupPlan::Ready { title, targets, .. } => {
                assert_eq!(title, "");
                assert_eq!(targets, vec!["a".to_string()]);
            }
            other => panic!("缺 title 但有可同步目标时应可执行，实际：{other:?}"),
        }
    }
