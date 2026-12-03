//! 旧版关联导入（issue #58）的用例：全部注入临时目录，不读真实用户数据。
//!
//! 覆盖三件必须成立的事：
//! 1. **不能直接按新版读旧数据**（占位符 / 前缀都变了）；
//! 2. 四类分类的边界（可导入 / 已存在 / 冲突 / 历史进度不可恢复）；
//! 3. 两阶段提交的失败语义（中断、重试、幂等、越界引用）。

use super::detect::{legacy_line_digests, legacy_total_digest_of, read_legacy_baseline};
use super::*;
use crate::modules::session::{LinkNamespace, SessionPaths};
use crate::modules::session_link::{
    load_baseline, load_pair_baseline, load_store, save_baseline, validate_store,
    with_link_store_write, BaselineState, LinkGroup, LinkMember, LinkStore, MemberState, PairBase,
    StoreState,
};
use crate::modules::variant::WbVariant;
use serde_json::json;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// 临时环境
// ---------------------------------------------------------------------------

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "wb_shift_legacy_import_{}_{name}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 一套「新版存储 + 旧版目录 + 档位数据根」的临时现场。
struct Env {
    _dir: TempDir,
    paths: SessionPaths,
    legacy_root: PathBuf,
    data_root: PathBuf,
}

impl Env {
    fn new(name: &str) -> Self {
        let dir = TempDir::new(name);
        let paths = SessionPaths {
            store_root: dir.path().join("store"),
            data_root: dir.path().join("data"),
            auth_file: dir.path().join("auth.info"),
            link_namespace: LinkNamespace::WorkBuddy,
        };
        let legacy_root = dir.path().join("legacy");
        std::fs::create_dir_all(legacy_root.join("session-links").join("baselines"))
            .expect("创建旧基线目录");
        let data_root = dir.path().join("cn-data");
        std::fs::create_dir_all(data_root.join("projects").join("ws-a")).expect("创建会话目录");
        Self {
            _dir: dir,
            paths,
            legacy_root,
            data_root,
        }
    }

    fn ctx(&self) -> LegacyImportContext {
        LegacyImportContext::at(
            self.paths.clone(),
            self.legacy_root.clone(),
            vec![(WbVariant::Cn, self.data_root.clone())],
        )
    }

    fn content_path(&self, session_id: &str) -> PathBuf {
        self.data_root
            .join("projects")
            .join("ws-a")
            .join(format!("{session_id}.jsonl"))
    }

    /// 写一份正文：`turns` 条 user 记录，**每行都带自己的会话 id**（这样才能体现
    /// 两侧占位符不同带来的摘要差异）。
    fn write_content(&self, session_id: &str, turns: usize) {
        let mut text = String::new();
        for index in 0..turns {
            text.push_str(&format!(
                "{{\"type\":\"user\",\"sessionId\":\"{session_id}\",\"text\":\"第 {index} 句\"}}\n"
            ));
        }
        std::fs::write(self.content_path(session_id), text).expect("写正文");
    }

    fn write_legacy_store(&self, groups: Vec<LinkGroup>) {
        let payload = json!({ "version": 1, "revision": 7, "groups": groups });
        std::fs::write(
            self.legacy_root.join("session_links.json"),
            serde_json::to_string_pretty(&payload).expect("序列化旧主表"),
        )
        .expect("写旧主表");
    }

    fn write_other_namespace_store(&self, file: &str, groups: Vec<LinkGroup>) {
        let payload = json!({ "version": 1, "revision": 1, "groups": groups });
        std::fs::write(
            self.legacy_root.join(file),
            serde_json::to_string_pretty(&payload).expect("序列化旧主表"),
        )
        .expect("写其它宿主旧主表");
    }

    fn legacy_baseline_path(&self, reference: &str) -> PathBuf {
        self.legacy_root
            .join("session-links")
            .join("baselines")
            .join(format!("{reference}.json"))
    }

    /// 按**旧算法**从某成员的正文前 `records` 行造一份旧基线。
    fn write_legacy_baseline(&self, reference: &str, session_id: &str, records: usize) {
        let text = std::fs::read_to_string(self.content_path(session_id)).expect("读正文");
        let digests = legacy_line_digests(&text, session_id).expect("旧归一化");
        let digests = digests[..records].to_vec();
        let payload = json!({
            "version": 1,
            "baselineRef": reference,
            "normalizationVersion": 1,
            "createdAt": 1,
            "recordCount": digests.len(),
            "totalDigest": legacy_total_digest_of(&digests),
            "lineDigests": digests,
        });
        std::fs::write(
            self.legacy_baseline_path(reference),
            serde_json::to_string_pretty(&payload).expect("序列化旧基线"),
        )
        .expect("写旧基线");
    }

    /// 直接读新版主表（`Missing` 视为空表）。
    fn store(&self) -> LinkStore {
        match load_store(&self.paths) {
            StoreState::Ready(store) => store,
            StoreState::Missing => LinkStore::empty(),
            StoreState::Unavailable(reason) => panic!("主表不可用：{reason}"),
        }
    }

    fn revision(&self) -> u64 {
        self.store().revision
    }
}

// ---------------------------------------------------------------------------
// 构造件
// ---------------------------------------------------------------------------

fn member(member_id: &str, uid: &str, session_id: &str) -> LinkMember {
    LinkMember {
        member_id: member_id.to_string(),
        account_id: None,
        uid: uid.to_string(),
        session_id: session_id.to_string(),
        variant: None,
        state: MemberState::Active,
        linked_at: 1,
        last_synced_at: None,
    }
}

fn pair(a: &str, b: &str, reference: &str) -> PairBase {
    PairBase {
        member_ids: [a.to_string(), b.to_string()],
        baseline_ref: reference.to_string(),
        normalization_version: 1,
    }
}

fn legacy_group(id: &str, members: Vec<LinkMember>, pairs: Vec<PairBase>) -> LinkGroup {
    LinkGroup {
        id: id.to_string(),
        variant: WbVariant::Cn,
        created_at: 1_700_000_000_000,
        members,
        pair_bases: pairs,
    }
}

fn class_of(preview: &LegacyImportPreview, group_id: &str) -> LegacyGroupClass {
    preview
        .groups
        .iter()
        .find(|group| group.group_id == group_id)
        .expect("预览里应有这一组")
        .class
}

// ---- 主题片段（拆分后顺序与拆分前一致）----

include!("plan.rs");

include!("commit.rs");

include!("real_v0158.rs");
