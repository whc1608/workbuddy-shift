    #[test]
    fn removing_a_member_drops_its_pair_bases_and_keeps_the_rest() {
        let store = TempStore::new("remove-member");
        let mut group = LinkGroup {
            id: "g-1".to_string(),
            variant: WbVariant::Cn,
            created_at: 1,
            members: vec![
                stored_member("m-a", "uid-a", MemberState::Active),
                stored_member("m-b", "uid-b", MemberState::Active),
                stored_member("m-c", "uid-c", MemberState::Stale),
            ],
            pair_bases: Vec::new(),
        };
        for (left, right, ref_name) in [
            ("m-a", "m-b", "base-ab"),
            ("m-a", "m-c", "base-ac"),
            ("m-b", "m-c", "base-bc"),
        ] {
            let (first, second) = session_link::pair_key(left, right);
            group
                .pair_bases
                .push(crate::modules::session_link::PairBase {
                    member_ids: [first, second],
                    baseline_ref: ref_name.to_string(),
                    normalization_version: 1,
                });
        }
        store.seed(vec![group]);

        let result = remove_member_at(&store.paths, "g-1", "m-a");

        assert_eq!(result["status"], "removed");
        assert_eq!(result["remaining"], 2);
        let saved = store.store();
        assert_eq!(saved.groups.len(), 1);
        let members = &saved.groups[0].members;
        assert_eq!(members.len(), 2);
        assert!(members.iter().all(|member| member.member_id != "m-a"));
        let refs = saved.groups[0]
            .pair_bases
            .iter()
            .map(|pair| pair.baseline_ref.as_str())
            .collect::<Vec<_>>();
        assert_eq!(refs, vec!["base-bc"]);
        assert_eq!(saved.revision, 2);
        assert!(session_link::validate_store(&saved).is_ok());
    }

    #[test]
    fn removing_a_superseded_member_keeps_the_group() {
        // 共同旧版 / 已替代成员同样可移除：组保留，remaining 是剩余人数，引用它的配对基线被清掉。
        let store = TempStore::new("remove-superseded");
        let mut group = LinkGroup {
            id: "g-1".to_string(),
            variant: WbVariant::Cn,
            created_at: 1,
            members: vec![
                stored_member("m-a", "uid-a", MemberState::Active),
                stored_member("m-b", "uid-b", MemberState::Active),
                stored_member("m-old", "uid-old", MemberState::Superseded),
            ],
            pair_bases: Vec::new(),
        };
        for (left, right, ref_name) in [
            ("m-a", "m-b", "base-ab"),
            ("m-a", "m-old", "base-a-old"),
            ("m-b", "m-old", "base-b-old"),
        ] {
            let (first, second) = session_link::pair_key(left, right);
            group
                .pair_bases
                .push(crate::modules::session_link::PairBase {
                    member_ids: [first, second],
                    baseline_ref: ref_name.to_string(),
                    normalization_version: 1,
                });
        }
        store.seed(vec![group]);

        let result = remove_member_at(&store.paths, "g-1", "m-old");

        assert_eq!(result["status"], "removed");
        assert_eq!(result["remaining"], 2);
        let saved = store.store();
        assert_eq!(saved.groups.len(), 1);
        assert_eq!(saved.groups[0].id, "g-1");
        assert!(saved.groups[0]
            .members
            .iter()
            .all(|member| member.member_id != "m-old"));
        let refs = saved.groups[0]
            .pair_bases
            .iter()
            .map(|pair| pair.baseline_ref.as_str())
            .collect::<Vec<_>>();
        assert_eq!(refs, vec!["base-ab"]);
        assert!(session_link::validate_store(&saved).is_ok());
    }

    #[test]
    fn removing_the_last_member_deletes_the_group() {
        let store = TempStore::new("remove-last");
        store.seed(vec![
            LinkGroup {
                id: "g-1".to_string(),
                variant: WbVariant::Cn,
                created_at: 1,
                members: vec![stored_member("m-a", "uid-a", MemberState::Active)],
                pair_bases: Vec::new(),
            },
            LinkGroup {
                id: "g-2".to_string(),
                variant: WbVariant::Cn,
                created_at: 1,
                members: vec![stored_member("m-z", "uid-z", MemberState::Active)],
                pair_bases: Vec::new(),
            },
        ]);

        let result = remove_member_at(&store.paths, "g-1", "m-a");

        assert_eq!(result["status"], "groupRemoved");
        assert_eq!(result["remaining"], 0);
        let saved = store.store();
        assert_eq!(saved.groups.len(), 1);
        assert_eq!(saved.groups[0].id, "g-2");
        assert_eq!(saved.revision, 2);
        assert!(session_link::validate_store(&saved).is_ok());
    }

    #[test]
    fn removing_an_unknown_group_or_member_reports_a_readable_error() {
        let store = TempStore::new("remove-unknown");
        store.seed(vec![LinkGroup {
            id: "g-1".to_string(),
            variant: WbVariant::Cn,
            created_at: 1,
            members: vec![stored_member("m-a", "uid-a", MemberState::Active)],
            pair_bases: Vec::new(),
        }]);

        let missing_group = session_link::with_link_store_write(&store.paths, |link_store| {
            super::remove_member_in(link_store, SessionClient::Workbuddy, None, "missing", "m-a")
        })
        .unwrap_err();
        assert_eq!(missing_group, "会话关联组不存在或不属于当前客户端");

        let missing_member = session_link::with_link_store_write(&store.paths, |link_store| {
            super::remove_member_in(link_store, SessionClient::Workbuddy, None, "g-1", "nope")
        })
        .unwrap_err();
        assert_eq!(missing_member, "成员不存在，请刷新后重试");

        // 失败的读改写不得落盘，更不得推进 revision。
        let saved = store.store();
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.groups[0].members.len(), 1);
        assert!(session_link::validate_store(&saved).is_ok());
    }

    #[test]
    fn deleting_a_group_drops_all_members_and_keeps_the_others() {
        let store = TempStore::new("delete-group");
        let mut group = LinkGroup {
            id: "g-1".to_string(),
            variant: WbVariant::Cn,
            created_at: 1,
            members: vec![
                stored_member("m-a", "uid-a", MemberState::Active),
                stored_member("m-b", "uid-b", MemberState::Stale),
            ],
            pair_bases: Vec::new(),
        };
        let (first, second) = session_link::pair_key("m-a", "m-b");
        group
            .pair_bases
            .push(crate::modules::session_link::PairBase {
                member_ids: [first, second],
                baseline_ref: "base-ab".to_string(),
                normalization_version: 1,
            });
        store.seed(vec![
            group,
            LinkGroup {
                id: "g-2".to_string(),
                variant: WbVariant::Cn,
                created_at: 1,
                members: vec![stored_member("m-z", "uid-z", MemberState::Active)],
                pair_bases: Vec::new(),
            },
        ]);

        let removed = delete_group_at(&store.paths, "g-1").unwrap();

        assert_eq!(removed, 2);
        let saved = store.store();
        assert_eq!(saved.groups.len(), 1);
        assert_eq!(saved.groups[0].id, "g-2");
        assert_eq!(saved.groups[0].members.len(), 1);
        assert_eq!(saved.revision, 2);
        assert!(session_link::validate_store(&saved).is_ok());
    }

    #[test]
    fn deleting_an_unknown_group_reports_a_readable_error_without_writing() {
        let store = TempStore::new("delete-unknown");
        store.seed(vec![LinkGroup {
            id: "g-1".to_string(),
            variant: WbVariant::Cn,
            created_at: 1,
            members: vec![stored_member("m-a", "uid-a", MemberState::Active)],
            pair_bases: Vec::new(),
        }]);

        let error = delete_group_at(&store.paths, "missing").unwrap_err();

        assert_eq!(error, "会话关联组不存在或不属于当前客户端");
        // 失败的读改写不得落盘，更不得推进 revision。
        let saved = store.store();
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.groups.len(), 1);
        assert!(session_link::validate_store(&saved).is_ok());
    }

    #[test]
    fn delete_group_rejects_invalid_scope_combinations() {
        let vscode =
            delete_group(SessionClient::VscodeExt, Some(WbVariant::Ai), "g-1").unwrap_err();
        assert!(vscode.contains("只有 CodeBuddy IDE"));
        let workbuddy =
            delete_group(SessionClient::Workbuddy, Some(WbVariant::Cn), "g-1").unwrap_err();
        assert!(workbuddy.contains("只有 CodeBuddy IDE"));
        let ide = delete_group(SessionClient::CodebuddyIde, None, "g-1").unwrap_err();
        assert!(ide.contains("必须指定 cn 或 ai"));
    }

    #[test]
    fn unlink_rejects_invalid_scope_combinations() {
        let vscode =
            remove_member(SessionClient::VscodeExt, Some(WbVariant::Ai), "g-1", "m-a").unwrap_err();
        assert!(vscode.contains("只有 CodeBuddy IDE"));
        let workbuddy =
            remove_member(SessionClient::Workbuddy, Some(WbVariant::Cn), "g-1", "m-a").unwrap_err();
        assert!(workbuddy.contains("只有 CodeBuddy IDE"));
        let ide = remove_member(SessionClient::CodebuddyIde, None, "g-1", "m-a").unwrap_err();
        assert!(ide.contains("必须指定 cn 或 ai"));
    }

    // -----------------------------------------------------------------------
    // R11 / issue #54：批量删除关联组（一次锁、一次写盘）
    // -----------------------------------------------------------------------

    /// 批量删除注入版：显式传 `TempStore` 的关联存储路径，绝不碰真实用户目录。
    fn delete_groups_at_test(
        paths: &SessionPaths,
        group_ids: &[&str],
    ) -> super::DeleteGroupsOutcome {
        let ids: Vec<String> = group_ids.iter().map(|id| id.to_string()).collect();
        super::delete_groups_at(paths, SessionClient::Workbuddy, None, &ids)
            .expect("批量删除应成功")
    }

    /// 单成员组夹具：成员数固定为 1，断言只看「哪个组还在」。
    fn batch_group(id: &str, uid: &str) -> LinkGroup {
        LinkGroup {
            id: id.to_string(),
            variant: WbVariant::Cn,
            created_at: 1,
            members: vec![stored_member(&format!("m-{uid}"), uid, MemberState::Active)],
            pair_bases: Vec::new(),
        }
    }

    #[test]
    fn batch_delete_removes_only_the_selected_groups_in_one_write() {
        let store = TempStore::new("batch-delete");
        store.seed(vec![
            batch_group("g-1", "uid-a"),
            batch_group("g-2", "uid-b"),
            batch_group("g-3", "uid-c"),
            batch_group("g-4", "uid-d"),
        ]);
        let before = store.links_file_digest();

        let outcome = delete_groups_at_test(&store.paths, &["g-1", "g-2", "g-3"]);

        assert_eq!(outcome.deleted, ["g-1", "g-2", "g-3"]);
        assert!(outcome.not_found.is_empty());
        assert_eq!(outcome.removed_members, 3);
        let saved = store.store();
        assert_eq!(saved.groups.len(), 1);
        assert_eq!(saved.groups[0].id, "g-4");
        // **一次写盘**：每组一次写盘会是 revision + 3，这里必须只 + 1。
        assert_eq!(saved.revision, 2, "整批只该落一次盘（revision 只 +1）");
        assert_ne!(store.links_file_digest(), before, "主表应被改写一次");
        assert!(session_link::validate_store(&saved).is_ok());
    }

    #[test]
    fn batch_delete_reports_unknown_groups_without_failing() {
        let store = TempStore::new("batch-delete-unknown");
        store.seed(vec![batch_group("g-1", "uid-a"), batch_group("g-2", "uid-b")]);

        let outcome = delete_groups_at_test(&store.paths, &["g-1", "missing"]);

        assert_eq!(outcome.deleted, ["g-1"]);
        assert_eq!(outcome.not_found, ["missing"]);
        assert_eq!(outcome.removed_members, 1);
        let saved = store.store();
        assert_eq!(saved.revision, 2);
        assert_eq!(saved.groups.len(), 1);
        assert_eq!(saved.groups[0].id, "g-2");
        assert!(session_link::validate_store(&saved).is_ok());
    }

    #[test]
    fn batch_delete_deduplicates_repeated_ids() {
        let store = TempStore::new("batch-delete-duplicate");
        store.seed(vec![batch_group("g-1", "uid-a"), batch_group("g-2", "uid-b")]);

        let outcome = delete_groups_at_test(&store.paths, &["g-1", "g-1", "g-2"]);

        assert_eq!(outcome.deleted, ["g-1", "g-2"]);
        assert!(outcome.not_found.is_empty());
        assert_eq!(outcome.removed_members, 2);
        let saved = store.store();
        assert_eq!(saved.revision, 2);
        assert!(saved.groups.is_empty());
    }

    #[test]
    fn batch_delete_without_ids_does_not_touch_the_store() {
        let store = TempStore::new("batch-delete-empty");
        store.seed(vec![batch_group("g-1", "uid-a")]);
        let before = store.links_file_digest();

        let outcome = delete_groups_at_test(&store.paths, &[]);

        assert_eq!(outcome, super::DeleteGroupsOutcome::default());
        // 空选了却写盘 = 凭空空转一次 revision 与 mtime（用户什么都没删）。
        assert_eq!(store.links_file_digest(), before, "空数组不得写盘");
        let saved = store.store();
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.groups.len(), 1);
    }

    /// 写一份真实形态的会话正文（`projects/<sessionId>.jsonl`），返回 `(字节, 行数)`。
    ///
    /// 用真实布局而不是随便一个临时文件：批量删除的断言是「正文一字不变」，
    /// 只有真的落在 `member_snapshot` / `read_list_snapshot` 会读的位置才有意义。
    fn batch_body(projects: &Path, session_id: &str, seed: usize) -> (Vec<u8>, usize) {
        let text = format!(
            "{}\n{}\n{}\n",
            json!({"type": "user", "sessionId": session_id, "text": format!("问题 {seed}")}),
            json!({"type": "assistant", "sessionId": session_id, "text": format!("回答 {seed}")}),
            json!({"type": "user", "sessionId": session_id, "text": format!("追问 {seed}")}),
        );
        let bytes = text.into_bytes();
        std::fs::write(projects.join(format!("{session_id}.jsonl")), &bytes).unwrap();
        let lines = String::from_utf8_lossy(&bytes).lines().count();
        (bytes, lines)
    }

    /// 会话表里的行数（证明「只删管理关系，不动会话行」）。
    fn batch_session_rows(data_root: &Path) -> usize {
        let conn = rusqlite::Connection::open(data_root.join("workbuddy.db")).unwrap();
        conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get::<_, usize>(0))
            .unwrap()
    }

    /// issue #54 批量删除的**内容侧**不变量：删 3 组里的 2 组之后，
    /// 剩余组数正确、被删组成员不再出现、**未删组的正文与消息数一字不变**，
    /// 且所有成员的会话行与正文文件都还在（只是解除了关联）。
    #[test]
    fn batch_delete_leaves_every_session_body_and_row_untouched() {
        let store = TempStore::new("batch-delete-bodies");
        store.create_sessions_table(&store.paths.data_root);
        let projects = store.paths.data_root.join("projects");
        std::fs::create_dir_all(&projects).unwrap();

        // 三组，每组两个成员（组内多成员才能说明「一次解绑整组」而不是「删一条记录」）。
        let mut groups = Vec::new();
        let mut bodies: Vec<(String, Vec<u8>, usize)> = Vec::new();
        for group_index in 0..3usize {
            let mut members = Vec::new();
            for slot in 0..2usize {
                let uid = format!("uid-{group_index}-{slot}");
                let member = stored_member(&format!("m-{uid}"), &uid, MemberState::Active);
                store.add_session_row(&store.paths.data_root, &member.session_id, &uid, None);
                let (bytes, lines) =
                    batch_body(&projects, &member.session_id, group_index * 10 + slot);
                bodies.push((member.session_id.clone(), bytes, lines));
                members.push(member);
            }
            let pair = pair_base(
                &members[0].member_id,
                &members[1].member_id,
                &format!("base-{group_index}"),
            );
            groups.push(LinkGroup {
                id: format!("g-{group_index}"),
                variant: WbVariant::Cn,
                created_at: 1,
                members,
                pair_bases: vec![pair],
            });
        }
        store.seed(groups);
        let revision_before = store.store().revision;
        let rows_before = batch_session_rows(&store.paths.data_root);

        let outcome = delete_groups_at_test(&store.paths, &["g-0", "g-1"]);

        assert_eq!(outcome.deleted, ["g-0", "g-1"]);
        assert!(outcome.not_found.is_empty());
        assert_eq!(outcome.removed_members, 4, "两组共四个成员一起解除关联");

        let saved = store.store();
        // 剩余组数：3 - 2 = 1，且只剩没被选中的那一组。
        assert_eq!(saved.groups.len(), 1);
        assert_eq!(saved.groups[0].id, "g-2");
        // 未删组的成员与配对基线一字不动。
        assert_eq!(saved.groups[0].members.len(), 2);
        assert_eq!(saved.groups[0].pair_bases.len(), 1);
        assert_eq!(saved.groups[0].pair_bases[0].baseline_ref, "base-2");
        // 被删组的成员不再出现在任何组里。
        for uid in ["uid-0-0", "uid-0-1", "uid-1-0", "uid-1-1"] {
            assert!(
                saved
                    .groups
                    .iter()
                    .all(|group| group.members.iter().all(|item| item.uid != uid)),
                "{uid} 仍留在关联表里"
            );
        }
        // revision 只推进一次（整批一次写盘），且删完仍满足存储不变量。
        assert_eq!(saved.revision, revision_before + 1);
        assert!(session_link::validate_store(&saved).is_ok());

        // 正文与消息数：一个字节都不许变（包含被删组的成员——删除只解除管理关系）。
        for (session_id, before_bytes, before_lines) in &bodies {
            let path = projects.join(format!("{session_id}.jsonl"));
            let after_bytes = std::fs::read(&path)
                .unwrap_or_else(|error| panic!("{session_id} 的正文被删了：{error}"));
            assert_eq!(&after_bytes, before_bytes, "{session_id} 的正文被改写了");
            assert_eq!(
                String::from_utf8_lossy(&after_bytes).lines().count(),
                *before_lines,
                "{session_id} 的消息数变了"
            );
        }
        // 会话行一条不少：批量删除不碰账号库。
        assert_eq!(batch_session_rows(&store.paths.data_root), rows_before);
    }

    #[test]
    fn batch_delete_rejects_invalid_scope_combinations() {
        let ids = vec!["g-1".to_string()];
        let vscode =
            super::delete_groups(SessionClient::VscodeExt, Some(WbVariant::Ai), &ids).unwrap_err();
        assert!(vscode.contains("只有 CodeBuddy IDE"));
        let workbuddy =
            super::delete_groups(SessionClient::Workbuddy, Some(WbVariant::Cn), &ids).unwrap_err();
        assert!(workbuddy.contains("只有 CodeBuddy IDE"));
        let ide = super::delete_groups(SessionClient::CodebuddyIde, None, &ids).unwrap_err();
        assert!(ide.contains("必须指定 cn 或 ai"));
    }
