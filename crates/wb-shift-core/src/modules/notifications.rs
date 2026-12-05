//! 应用内通知（toast）存档：最近 [`NOTIFICATION_LIMIT`] 条，落盘在工具存储根。
//!
//! 用途：提示是一次性的（sonner toast 存活几秒），事后无法回看。存档让用户与排障者
//! 能核对「应用当时到底提示了什么」——例如切号成功后是否出现过可还原路径、清理失败
//! 的待清理提示等。存档是尽力而为：写入失败不影响提示本身，读取失败不阻塞界面。
//!
//! 边界：只存本机（`store_dir()/notifications.json`），不做云同步；内容可能包含账号
//! 昵称与本地路径，属本机明文数据，UI 里如实说明。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::modules::config::{atomic_write, now_ms, store_dir};
use crate::modules::session_link::{try_lock_file, FileLock, LockError};

/// 保留的最近通知条数。
pub const NOTIFICATION_LIMIT: usize = 100;
pub const KEEPALIVE_NOTIFICATION_TITLE: &str = "账号续期提醒";
pub const KEEPALIVE_NOTIFICATION_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
/// 「请求被网关拒绝」提示的标题（与保活提醒分开，避免两条结论互相覆盖）。
pub const GATEWAY_REJECTION_NOTIFICATION_TITLE: &str = "账号请求被网关拒绝";
/// 同账号的同一条网关拒绝提示只记一次的时间窗：与断路器冷却保持一致（6 小时）。
pub const GATEWAY_REJECTION_NOTIFICATION_WINDOW_MS: i64 = 6 * 60 * 60 * 1000;
/// 网关拒绝提示的固定正文（不含邮箱 / 昵称 / 令牌，只说结论与处置）。
pub const GATEWAY_REJECTION_NOTIFICATION_BODY: &str =
    "非登录失效，已暂停该账号 401 触发的自动续期 6 小时";
/// 存档格式版本；读到其它版本视为不可用（保留原文件，不覆盖）。
pub const NOTIFICATION_VERSION: u32 = 1;
/// 标题/描述的长度上限（按字符截断，避免一条异常提示把存档撑爆）。
const TITLE_LIMIT: usize = 200;
const DESCRIPTION_LIMIT: usize = 2000;
/// 同一提示在该窗口内重复出现时只记一条（去抖；不改变 toast 本身的显示）。
const DEDUPE_WINDOW_MS: i64 = 2_000;
const STORE_FILE_NAME: &str = "notifications.json";
const STORE_LOCK_FILE_NAME: &str = "notifications.lock";

static STORE_WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 一条通知：级别、标题、可选描述与发生时间。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationEntry {
    /// `success` | `error` | `warning` | `info`。
    pub level: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotificationStore {
    version: u32,
    #[serde(default)]
    items: Vec<NotificationEntry>,
    /// 展示存档清空或超过 100 条时，仍保留 24 小时防重。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    keepalive_notified_at: BTreeMap<String, i64>,
    /// 网关拒绝提示的去重时间（按账号身份的摘要键，6 小时窗口）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    gateway_rejected_at: BTreeMap<String, i64>,
}

impl Default for NotificationStore {
    fn default() -> Self {
        Self {
            version: NOTIFICATION_VERSION,
            items: Vec::new(),
            keepalive_notified_at: BTreeMap::new(),
            gateway_rejected_at: BTreeMap::new(),
        }
    }
}

fn store_file_at(root: &Path) -> PathBuf {
    root.join(STORE_FILE_NAME)
}

/// 读取存档；缺失返回空，损坏/版本不符返回 Err（不覆盖原文件）。
fn load_at(root: &Path) -> Result<NotificationStore, String> {
    let file = store_file_at(root);
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(NotificationStore::default())
        }
        Err(error) => return Err(format!("通知存档不可读：{error}")),
    };
    let store: NotificationStore =
        serde_json::from_str(&text).map_err(|error| format!("通知存档内容损坏：{error}"))?;
    if store.version != NOTIFICATION_VERSION {
        return Err(format!(
            "通知存档版本 {} 不受支持（当前支持 {}），已保留原文件",
            store.version, NOTIFICATION_VERSION
        ));
    }
    Ok(store)
}

/// 按字符截断（超长时补省略号），避免单条提示过大。
fn trim_text(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut trimmed: String = text.chars().take(limit).collect();
    trimmed.push('…');
    trimmed
}

fn acquire_store_lock(root: &Path) -> Result<FileLock, String> {
    try_lock_file(&root.join("locks").join(STORE_LOCK_FILE_NAME)).map_err(|error| match error {
        LockError::Busy => "通知存档正在写入，请稍后重试".to_string(),
        LockError::Unavailable(reason) => format!("通知存档不可用：{reason}"),
    })
}

fn append_entry(store: &mut NotificationStore, entry: NotificationEntry) {
    store.items.push(entry);
    if store.items.len() > NOTIFICATION_LIMIT {
        let drop_count = store.items.len() - NOTIFICATION_LIMIT;
        store.items.drain(0..drop_count);
    }
}

fn write_store_at(root: &Path, store: &NotificationStore) -> Result<(), String> {
    let content = serde_json::to_string_pretty(store).map_err(|error| error.to_string())?;
    atomic_write(&store_file_at(root), &content)
        .map_err(|error| format!("通知存档写入失败：{error}"))
}

/// 记录一条通知（可注入存储根，供单测使用）。
///
/// 同一条提示在 [`DEDUPE_WINDOW_MS`] 内重复出现时只保留一条。返回 Err 表示没写进去
/// （存档损坏、权限失败等）——调用方应忽略并保证提示照常显示。
pub fn record_at(
    root: &Path,
    level: &str,
    title: &str,
    description: Option<&str>,
) -> Result<(), String> {
    let _process_guard = crate::modules::locks::guard(&STORE_WRITE_LOCK, "通知存档写入")?;
    let _file_guard = acquire_store_lock(root)?;
    let title = title.trim();
    if title.is_empty() {
        return Ok(());
    }
    let mut store = load_at(root)?;
    let entry = NotificationEntry {
        level: level.to_string(),
        title: trim_text(title, TITLE_LIMIT),
        description: description
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| trim_text(text, DESCRIPTION_LIMIT)),
        at: now_ms(),
    };
    let duplicate = store.items.last().is_some_and(|last| {
        last.level == entry.level
            && last.title == entry.title
            && last.description == entry.description
            && entry.at.saturating_sub(last.at) < DEDUPE_WINDOW_MS
    });
    if duplicate {
        return Ok(());
    }
    append_entry(&mut store, entry);
    write_store_at(root, &store)
}

/// 把通知与 24 小时的去重时间同批写下，重启后仍可判断是否已发。
pub fn record_keepalive_overdue_at(
    root: &Path,
    overdue_accounts: &[serde_json::Value],
    now: i64,
) -> Result<Vec<String>, String> {
    if overdue_accounts.is_empty() {
        return Ok(Vec::new());
    }
    let _process_guard = crate::modules::locks::guard(&STORE_WRITE_LOCK, "通知存档写入")?;
    let _file_guard = acquire_store_lock(root)?;
    let mut store = load_at(root)?;
    let mut recorded = Vec::new();
    store
        .keepalive_notified_at
        .retain(|_, at| now.saturating_sub(*at) < KEEPALIVE_NOTIFICATION_WINDOW_MS);

    for overdue in overdue_accounts {
        let Some(account) = overdue
            .get("account")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
        else {
            continue;
        };
        let account_key = overdue
            .get("accountKey")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| format!("ordinal-{account}"), str::to_string);
        if store.keepalive_notified_at.contains_key(&account_key) {
            continue;
        }
        let body = match overdue.get("hours").and_then(serde_json::Value::as_i64) {
            Some(hours) => format!("账号序号 {account}；已 {hours} 小时未续期"),
            None => format!("账号序号 {account}；续期时间未知，账号可能被上游回收"),
        };
        let entry = NotificationEntry {
            level: "warning".to_string(),
            title: KEEPALIVE_NOTIFICATION_TITLE.to_string(),
            description: Some(body.clone()),
            at: now,
        };
        store.keepalive_notified_at.insert(account_key, now);
        append_entry(&mut store, entry);
        recorded.push(body);
    }

    if !recorded.is_empty() {
        write_store_at(root, &store)?;
    }
    Ok(recorded)
}

/// 生产入口：存档待提醒账号，并返回本次首次发出的提醒供桌面端显示系统通知。
pub fn record_keepalive_overdue(overdue_accounts: &[serde_json::Value]) -> Vec<String> {
    match record_keepalive_overdue_at(&store_dir(), overdue_accounts, now_ms()) {
        Ok(notices) => notices,
        Err(error) => {
            crate::modules::error_log::record("backend", "续期提醒存档失败", &error);
            Vec::new()
        }
    }
}

/// 记录一条「请求被网关拒绝」提示（同账号 [`GATEWAY_REJECTION_NOTIFICATION_WINDOW_MS`] 内去重）。
///
/// 与 [`record_keepalive_overdue_at`] 同一套写法：去重时间与提示**同批落盘**，因此进程重启
/// 后仍能判断「这条已经说过了」，不会每次启动都再提醒一遍。
///
/// 去重键用 [`keepalive_account_dedupe_key`]（账号身份的摘要前缀），落盘内容不含邮箱、
/// 昵称、账号 ID 或任何令牌。返回 `Ok(true)` 表示本次真的新增了一条提示。
pub fn record_gateway_rejection_at(
    root: &Path,
    account: &serde_json::Value,
    now: i64,
) -> Result<bool, String> {
    let Some(account_key) = keepalive_account_dedupe_key(account) else {
        return Ok(false);
    };
    let _process_guard = crate::modules::locks::guard(&STORE_WRITE_LOCK, "通知存档写入")?;
    let _file_guard = acquire_store_lock(root)?;
    let mut store = load_at(root)?;
    store
        .gateway_rejected_at
        .retain(|_, at| now.saturating_sub(*at) < GATEWAY_REJECTION_NOTIFICATION_WINDOW_MS);
    if store.gateway_rejected_at.contains_key(&account_key) {
        return Ok(false);
    }
    store.gateway_rejected_at.insert(account_key, now);
    append_entry(
        &mut store,
        NotificationEntry {
            level: "warning".to_string(),
            title: GATEWAY_REJECTION_NOTIFICATION_TITLE.to_string(),
            description: Some(GATEWAY_REJECTION_NOTIFICATION_BODY.to_string()),
            at: now,
        },
    );
    write_store_at(root, &store)?;
    Ok(true)
}

/// 生产入口：记录一条「请求被网关拒绝」提示；写入失败只留日志，不影响断路器。
pub fn record_gateway_rejection(account: &serde_json::Value) -> bool {
    match record_gateway_rejection_at(&store_dir(), account, now_ms()) {
        Ok(recorded) => recorded,
        Err(error) => {
            crate::modules::error_log::record("backend", "网关拒绝提示存档失败", &error);
            false
        }
    }
}

/// 读取最近的通知（新的在前）。
pub fn list_at(root: &Path) -> Result<Vec<NotificationEntry>, String> {
    let mut items = load_at(root)?.items;
    items.reverse();
    Ok(items)
}

/// 清空存档（只保留版本字段）。
pub fn clear_at(root: &Path) -> Result<(), String> {
    let _process_guard = crate::modules::locks::guard(&STORE_WRITE_LOCK, "通知存档写入")?;
    let _file_guard = acquire_store_lock(root)?;
    let mut store = load_at(root).unwrap_or_default();
    store.items.clear();
    write_store_at(root, &store)
}

/// 生产入口：记录到工具存储根。
pub fn record(level: &str, title: &str, description: Option<&str>) -> Result<(), String> {
    record_at(&store_dir(), level, title, description)
}

/// 生产入口：读取通知存档（新的在前）。
pub fn list() -> Result<Vec<NotificationEntry>, String> {
    list_at(&store_dir())
}

/// 从稳定账号身份派生本地通知去重键；不返回邮箱、昵称或账号 ID。
pub fn keepalive_account_dedupe_key(account: &serde_json::Value) -> Option<String> {
    let identity = ["id", "uid"].iter().find_map(|field| {
        account
            .get(*field)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
    })?;
    let digest = Sha256::digest(identity.as_bytes());
    Some(
        digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// 生产入口：清空通知存档。
pub fn clear() -> Result<(), String> {
    clear_at(&store_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keepalive_notification_is_deduplicated_per_account_for_twenty_four_hours() {
        let temp = TempDir::new("keepalive_notice_hours");
        let first = serde_json::json!({"account": 2, "accountKey": "fixture-key-a", "hours": 25});
        let other_order =
            serde_json::json!({"account": 8, "accountKey": "fixture-key-a", "hours": 25});
        let other_account =
            serde_json::json!({"account": 2, "accountKey": "fixture-key-b", "hours": 25});
        let now = 1_000_000;

        assert_eq!(
            record_keepalive_overdue_at(&temp.0, &[first], now)
                .unwrap()
                .len(),
            1
        );
        clear_at(&temp.0).unwrap();
        assert!(record_keepalive_overdue_at(
            &temp.0,
            std::slice::from_ref(&other_order),
            now + KEEPALIVE_NOTIFICATION_WINDOW_MS - 1,
        )
        .unwrap()
        .is_empty());
        assert_eq!(
            record_keepalive_overdue_at(&temp.0, &[other_account], now + 1)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            record_keepalive_overdue_at(
                &temp.0,
                &[other_order],
                now + KEEPALIVE_NOTIFICATION_WINDOW_MS,
            )
            .unwrap()
            .len(),
            1
        );
    }

    /// 网关拒绝提示：同账号 6 小时内只记一条，换账号或过期后重新记。
    #[test]
    fn gateway_rejection_notification_is_deduplicated_per_account_for_six_hours() {
        let temp = TempDir::new("gateway_rejection_dedupe");
        let account_a = serde_json::json!({"id": "fixture-gateway-a", "uid": "uid-a"});
        let account_b = serde_json::json!({"id": "fixture-gateway-b", "uid": "uid-b"});
        let now = 2_000_000;

        assert!(record_gateway_rejection_at(&temp.0, &account_a, now).unwrap());
        // 存档清空后仍不得重发（去重时间与提示同批落盘）。
        clear_at(&temp.0).unwrap();
        assert!(!record_gateway_rejection_at(
            &temp.0,
            &account_a,
            now + GATEWAY_REJECTION_NOTIFICATION_WINDOW_MS - 1
        )
        .unwrap());
        assert!(record_gateway_rejection_at(&temp.0, &account_b, now + 1).unwrap());
        assert!(record_gateway_rejection_at(
            &temp.0,
            &account_a,
            now + GATEWAY_REJECTION_NOTIFICATION_WINDOW_MS
        )
        .unwrap());

        let items = list_at(&temp.0).unwrap();
        assert_eq!(items.len(), 2, "{items:?}");
        assert!(items.iter().all(|item| {
            item.title == GATEWAY_REJECTION_NOTIFICATION_TITLE
                && item.description.as_deref() == Some(GATEWAY_REJECTION_NOTIFICATION_BODY)
                && item.level == "warning"
        }));
        assert!(
            !serde_json::to_string(&items)
                .unwrap()
                .contains("fixture-gateway"),
            "存档不得含账号 ID / 邮箱 / 令牌"
        );
    }

    #[test]
    fn repeated_startups_still_record_a_single_keepalive_notification() {
        let temp = TempDir::new("keepalive_dedupe");
        let overdue = [serde_json::json!({"account": 4, "hours": 25})];
        let now = 1_000_000;

        let first = record_keepalive_overdue_at(&temp.0, &overdue, now).expect("首次通知");
        let second = record_keepalive_overdue_at(&temp.0, &overdue, now + 60 * 60 * 1000)
            .expect("第二次启动检查去重");
        let third = record_keepalive_overdue_at(&temp.0, &overdue, now + 2 * 60 * 60 * 1000)
            .expect("第三次启动检查去重");

        assert_eq!(first, ["账号序号 4；已 25 小时未续期"]);
        assert!(second.is_empty() && third.is_empty());
        assert_eq!(list_at(&temp.0).expect("读取通知").len(), 1);
        println!("startup_checks=3 notifications=1");
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "wb_shift_notify_test_{}_{name}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn trim_text_truncates_on_char_boundary() {
        assert_eq!(trim_text("短文本", 10), "短文本");
        let trimmed = trim_text(&"汉".repeat(20), 5);
        assert_eq!(trimmed.chars().count(), 6, "5 个字符 + 省略号");
        assert!(trimmed.ends_with('…'));
    }

    #[test]
    fn record_appends_newest_first_and_ignores_empty_titles() {
        let dir = TempDir::new("append");
        record_at(&dir.0, "success", "第一条", None).unwrap();
        record_at(&dir.0, "error", "第二条", Some("原因")).unwrap();
        record_at(&dir.0, "info", "   ", None).unwrap();

        let items = list_at(&dir.0).unwrap();
        assert_eq!(items.len(), 2, "空标题不记录");
        assert_eq!(items[0].title, "第二条");
        assert_eq!(items[0].description.as_deref(), Some("原因"));
        assert_eq!(items[1].title, "第一条");
        assert!(items[0].at >= items[1].at);
    }

    #[test]
    fn identical_notice_within_window_is_deduped() {
        let dir = TempDir::new("dedupe");
        record_at(&dir.0, "warning", "轮换推迟", Some("渠道限流")).unwrap();
        record_at(&dir.0, "warning", "轮换推迟", Some("渠道限流")).unwrap();
        assert_eq!(list_at(&dir.0).unwrap().len(), 1);

        // 内容不同或窗口外照常记录。
        record_at(&dir.0, "warning", "轮换推迟", Some("另一种原因")).unwrap();
        assert_eq!(list_at(&dir.0).unwrap().len(), 2);
    }

    #[test]
    fn ring_keeps_only_the_latest_entries() {
        let dir = TempDir::new("ring");
        for index in 0..NOTIFICATION_LIMIT + 5 {
            record_at(&dir.0, "info", &format!("提示 {index}"), None).unwrap();
        }
        let items = list_at(&dir.0).unwrap();
        assert_eq!(items.len(), NOTIFICATION_LIMIT);
        assert_eq!(items[0].title, format!("提示 {}", NOTIFICATION_LIMIT + 4));
        assert_eq!(items.last().unwrap().title, "提示 5");
    }

    #[test]
    fn long_text_is_trimmed() {
        let dir = TempDir::new("trim");
        let long = "汉".repeat(TITLE_LIMIT + 50);
        record_at(
            &dir.0,
            "info",
            &long,
            Some(&"描".repeat(DESCRIPTION_LIMIT + 10)),
        )
        .unwrap();
        let items = list_at(&dir.0).unwrap();
        assert_eq!(items[0].title.chars().count(), TITLE_LIMIT + 1);
        assert_eq!(
            items[0].description.as_ref().unwrap().chars().count(),
            DESCRIPTION_LIMIT + 1
        );
    }

    #[test]
    fn damaged_store_is_reported_and_preserved() {
        let dir = TempDir::new("damaged");
        let file = store_file_at(&dir.0);
        std::fs::write(&file, b"{not json").unwrap();
        let error = record_at(&dir.0, "info", "提示", None).unwrap_err();
        assert!(error.contains("损坏"), "{error}");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"{not json",
            "不得覆盖原文件"
        );
        assert!(list_at(&dir.0).is_err());
    }

    #[test]
    fn clear_empties_the_archive() {
        let dir = TempDir::new("clear");
        record_at(&dir.0, "success", "提示", None).unwrap();
        clear_at(&dir.0).unwrap();
        assert!(list_at(&dir.0).unwrap().is_empty());
    }
}
