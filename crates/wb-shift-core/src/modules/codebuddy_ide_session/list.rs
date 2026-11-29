//! 会话列举：按 flavor/uid 枚举 IDE 会话（旧目录树 ∪ 新版会话库）。

use super::conversations;
use super::paths::*;
use super::*;

/// 列出某账号可复制的 IDE 会话（按工作区 hash 分桶）。
///
/// 新版 IDE（2026-11-27 起）把会话写进 `~/.codebuddy/codebuddy.db` 的 `conversations`
/// （按 `user_id` 归属），旧 `<数据根>/<uid>/CodeBuddyIDE/<uid>/history/` 不再更新。两处都要读：
/// 只读旧树的话，升级后新建的会话在「复制会话 / 关联会话」里完全不可见（用户看到空列表）。
///
/// 合并放在这个函数里而不是各调用方：`list_account_sessions`（新增关联会话弹窗按账号列）与
/// `list_current_ide_sessions`（当前登录账号）都走这里，任一处漏掉就会出现「列表能看到、
/// 弹窗里是空的」这种半修状态。
///
/// 未找到数据根时 `dataRoot` 为 `null`，调用方据此区分「未找到数据目录」与「该账号无会话」。
pub fn list_codebuddy_ide_sessions(uid: &str) -> Value {
    let mut value = match ide_data_root() {
        Some(root) => vscode_session::list_sessions_in_store(CODEBUDDY_IDE_STORE, &root, uid),
        None => empty_session_list(Some(uid), None),
    };
    merge_db_sessions(&mut value, uid);
    value
}

/// 把新版会话库的行并入旧库列表载荷。
///
/// 行形状与旧库一致（外加 `"store": "db"`），前端原样回传给复制请求即可分流；按 `id` 去重，
/// 避免同一会话在两处都出现时列两遍；合并后按 `updatedAt` 重排，否则新库条目总在末尾。
fn merge_db_sessions(value: &mut Value, uid: &str) {
    let extra = conversations::list_sessions(uid);
    if extra.is_empty() {
        return;
    }
    let Some(sessions) = value.get_mut("sessions").and_then(Value::as_array_mut) else {
        return;
    };
    let existing: std::collections::HashSet<String> = sessions
        .iter()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    sessions.extend(extra.into_iter().filter(|row| {
        row.get("id")
            .and_then(Value::as_str)
            .is_none_or(|id| !existing.contains(id))
    }));
    sessions.sort_by(|left, right| {
        let ts = |row: &Value| row.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
        ts(right).cmp(&ts(left))
    });
}

/// 列出**当前国内版 IDE 登录账号**可复制的会话（宿主列表入口）。
pub fn list_current_codebuddy_ide_sessions() -> Value {
    list_current_ide_sessions(IdeFlavor::Cn)
}

/// 列出**当前国际版 IDE 登录账号**可复制的会话（宿主列表入口）。
pub fn list_current_intl_ide_sessions() -> Value {
    list_current_ide_sessions(IdeFlavor::Intl)
}

/// 列出当前 IDE 登录账号可复制的会话。
///
/// 未登录 / uid 非法时 `sourceUid` 为 `null`；数据根不存在时 `dataRoot` 为 `null`。
/// 两个字段独立出现，前端据此区分「请先登录」与「未找到数据目录」。
pub(super) fn list_current_ide_sessions(flavor: IdeFlavor) -> Value {
    match flavor.active_uid() {
        Some(uid) => list_codebuddy_ide_sessions(&uid),
        None => empty_session_list(None, ide_data_root().as_deref()),
    }
}
