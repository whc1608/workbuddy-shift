//! 归档补齐的回执装配（`SwitchResult.sessionArchive`）。
//!
//! 单独成文件是为了让 `mod.rs` 只管「认哪一对、能不能认、什么时候写」；回执形状是
//! 前端契约的一部分（`SessionArchiveReport`），改动原因与认领判定不同，不该缠在一起。
//!
//! 形状恒定：四个数组字段永远存在（空数组表示没有对应项），`attempted` 是真正进入
//! 归档链路的对数。前端的计数与原因展示完全由这份结构驱动，不需要按分支猜字段。

use super::*;

/// 归档补齐的回执累加器（形状固定，字段恒存在）。
#[derive(Default)]
pub(super) struct ArchiveReport {
    pub(super) attempted: usize,
    pub(super) archived: Vec<Value>,
    pub(super) pending: Vec<Value>,
    pub(super) skipped: Vec<Value>,
    pub(super) errors: Vec<Value>,
    pub(super) needs_recovery: bool,
    pub(super) temporary_files: Value,
}

impl ArchiveReport {
    pub(super) fn archive(&mut self, pair: &ClaimedSessionPair, noop: bool) {
        let mut item = pair.to_json();
        if noop {
            item["noop"] = json!(true);
            item["reason"] = json!("目标会话已归档，无需补齐");
        }
        self.archived.push(item);
    }

    pub(super) fn pending(&mut self, pair: &ClaimedSessionPair, reason: String) {
        let mut item = pair.to_json();
        item["reason"] = json!(reason);
        self.pending.push(item);
    }

    pub(super) fn skip(&mut self, pair: &ClaimedSessionPair, reason: String) {
        let mut item = pair.to_json();
        item["reason"] = json!(reason);
        self.skipped.push(item);
    }

    pub(super) fn error(&mut self, pair: &ClaimedSessionPair, error: String) {
        let mut item = pair.to_json();
        item["error"] = json!(error);
        self.errors.push(item);
    }

    pub(super) fn into_json(self) -> Value {
        let mut report = json!({
            "attempted": self.attempted,
            "archived": self.archived,
            "pending": self.pending,
            "skipped": self.skipped,
            "errors": self.errors,
            "temporaryFiles": self.temporary_files,
        });
        if self.needs_recovery {
            report["needsRecovery"] = json!(true);
        }
        report
    }
}

impl ClaimedSessionPair {
    /// 报告项的可读形状（含两侧会话 id，前端据此给出标题而不是组 id）。
    fn to_json(&self) -> Value {
        json!({
            "groupId": self.group_id,
            "sourceSessionId": self.source_session_id,
            "targetSessionId": self.target_session_id,
        })
    }

    /// 组标识已丢失时的占位项（只用于把链路级错误如实上报）。
    pub(super) fn anonymous() -> Self {
        Self {
            group_id: String::new(),
            source_session_id: String::new(),
            target_session_id: String::new(),
        }
    }
}
