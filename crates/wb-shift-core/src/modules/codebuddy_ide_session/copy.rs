//! 会话复制：旧目录树复制入口 + 新版会话库的「真复制」（生成新 id）编排。
//!
//! 两套存储的复制语义不同，这里按 [`CopyItem::store`] 分流：
//!
//! - **旧目录树**（`store` 为 `None`）：沿用插件内核，默认沿用源会话 id、冲突才重随机；
//! - **新版会话库**（`store == "db"`）：**必须生成新 id**——库里一条会话只属于一个账号，
//!   沿用源 id 就等于改归属，源账号会立刻看不到它，「关联会话」也就没有第二份可同步。
//!
//! 两类条目可以同时出现在一次请求里（旧会话与新会话一起勾选），报告合并成同一形状。

use super::content;
use super::conversations;
use super::*;
use crate::modules::session_link::ContentState;

/// 把勾选的会话复制到目标账号（默认沿用源会话 id，目标已有同 id 时才重随机）。返回复制报告。
///
/// 源端（数据根 + 当前登录 uid）由 [`copy_source`] 在关闭 IDE **之前**解析后传入；
/// 备份根固定为 `<工具存储根>/backups/<backup_kind>/<utc_iso>/`（供人工回滚）。
pub(crate) fn copy_codebuddy_ide_sessions(
    root: &std::path::Path,
    source_uid: &str,
    target_uid: &str,
    items: &[CopyItem],
) -> Result<Value, String> {
    let backup_root = backup_dir()
        .join(CODEBUDDY_IDE_STORE.backup_kind)
        .join(utc_iso());
    copy_codebuddy_ide_sessions_in(root, &backup_root, source_uid, target_uid, items)
}

/// 复制内核入口（源端与备份根已解析）：旧库交给共用内核，新库走「真复制」。
pub(crate) fn copy_codebuddy_ide_sessions_in(
    root: &std::path::Path,
    backup_root: &std::path::Path,
    source_uid: &str,
    target_uid: &str,
    items: &[CopyItem],
) -> Result<Value, String> {
    let (db_items, legacy_items): (Vec<&CopyItem>, Vec<&CopyItem>) = items
        .iter()
        .partition(|item| item.store.as_deref() == Some(conversations::STORE_DB));
    // 只有新库条目时不必进旧内核（它会按工作区索引扫盘，扫不到还会把条目记成「源会话目录
    // 不存在」，把一次正常的新库复制报成错误）。
    let mut report = if legacy_items.is_empty() {
        json!({
            "sourceUid": source_uid,
            "targetUid": target_uid,
            "copied": [],
            "skipped": [],
            "errors": [],
        })
    } else {
        let legacy: Vec<CopyItem> = legacy_items.into_iter().cloned().collect();
        vscode_session::copy_sessions_in_with(
            CODEBUDDY_IDE_STORE,
            IDE_COPY,
            root,
            backup_root,
            source_uid,
            target_uid,
            &legacy,
        )?
    };
    if db_items.is_empty() {
        return Ok(report);
    }
    let extra = copy_db_sessions(source_uid, target_uid, &db_items)?;
    // 旧库没有条目时，共用内核返回的 `sourceUid` / `targetUid` 仍然有用；这里只并入三类清单。
    for key in ["copied", "skipped", "errors"] {
        if let Some(extra_items) = extra.get(key).and_then(Value::as_array) {
            if extra_items.is_empty() {
                continue;
            }
            match report.get_mut(key).and_then(Value::as_array_mut) {
                Some(list) => list.extend(extra_items.iter().cloned()),
                None => report[key] = Value::Array(extra_items.clone()),
            }
        }
    }
    if let Some(paths) = extra.get("backup").cloned() {
        report["dbBackup"] = paths;
    }
    Ok(report)
}

/// 新版会话库的批量真复制：逐条生成新 id，单条失败只记进 `errors`，不影响其余条目。
///
/// 写库前先 `VACUUM INTO` 备份（与切号迁移同一份备份位置）：插入新行是结构性写入，
/// 出问题时用户至少能拿回一份完整快照。
fn copy_db_sessions(
    source_uid: &str,
    target_uid: &str,
    items: &[&CopyItem],
) -> Result<Value, String> {
    if !conversations::available() {
        return Err(
            "未找到新版 CodeBuddy 会话库（~/.codebuddy/codebuddy.db），无法复制升级后的会话。\
             请先打开 CodeBuddy IDE 或 CLI 一次。"
                .to_string(),
        );
    }
    let backup = backup_db()?;
    let mut copied: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    let mut errors: Vec<Value> = Vec::new();
    for item in items {
        let source_id = item.conversation_id.as_str();
        match content::read_content(source_id) {
            ContentState::Ready(_) => {}
            ContentState::Missing => {
                skipped.push(json!({ "id": source_id, "error": "来源会话正文缺失" }));
                continue;
            }
            ContentState::Unavailable(reason) => {
                skipped.push(json!({ "id": source_id, "error": reason }));
                continue;
            }
        }
        let new_id = content::id_shape_of(source_id).new_id();
        match content::copy_conversation(source_id, target_uid, &new_id, NORMALIZE_REASON_COPY) {
            Ok(done) => {
                copied.push(content::copy_report_item(
                    &item.workspace_hash,
                    source_id,
                    &done.new_id,
                ));
            }
            Err(error) => errors.push(json!({ "id": source_id, "error": error })),
        }
    }
    Ok(json!({
        "sourceUid": source_uid,
        "targetUid": target_uid,
        "copied": copied,
        "skipped": skipped,
        "errors": errors,
        "backup": backup,
    }))
}

/// 写库前的一致性备份（`backups/codebuddy-ide-db/<utc>/codebuddy.db`）。
fn backup_db() -> Result<String, String> {
    let backup_root = backup_dir().join("codebuddy-ide-db").join(utc_iso());
    std::fs::create_dir_all(&backup_root)
        .map_err(|error| format!("创建会话库备份目录失败：{error}"))?;
    let backup = backup_root.join("codebuddy.db");
    if backup.exists() {
        let _ = std::fs::remove_file(&backup);
    }
    let path = conversations::db_path()
        .ok_or_else(|| "未找到 CodeBuddy 会话库（~/.codebuddy/codebuddy.db）".to_string())?;
    let conn = rusqlite::Connection::open(&path)
        .map_err(|error| format!("打开 CodeBuddy 会话库失败：{error}"))?;
    conn.execute(
        "VACUUM INTO ?1",
        rusqlite::params![backup.to_string_lossy()],
    )
    .map_err(|error| {
        format!("备份 CodeBuddy 会话库失败：{error}（请退出 CodeBuddy CLI 后重试）")
    })?;
    Ok(backup.to_string_lossy().to_string())
}

/// 复制时对「末条停在 incomplete」的归一留痕原因（与 WorkBuddy 侧同一词表）。
const NORMALIZE_REASON_COPY: &str = "copy normalize";
