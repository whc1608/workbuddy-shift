//! 令牌刷新审计：不节流的 500 行 JSONL 环形日志。
//!
//! 只写账号序号、受控枚举、HTTP 状态、计时和 RT 的 jti 前 8 字符。
//! 该前缀只用于配对令牌代次，无法由此前缀还原完整 jti 或令牌。
//!
//! 排查判据：
//! - 同账号 5 分钟内两条 refreshed 的非空 prevRtJti 相同，记为疑似复用重放；
//! - refreshed 后 30 分钟内出现 revoked，记为疑似高频轮换触发吊销；
//! - `gateway_rejected` 的判据是「刷新**成功换到新凭据**、用新凭据重试原请求仍然
//!   401/403」：拒绝来自网关 / Origin / 风控，而**不是**凭据过期。这一档出现说明
//!   该账号的自动续期已被断路器暂停，继续刷只会持续轮换把账号刷死。
//!
//! 这三条模式是线索，不单独证明上游吊销原因。
//!
//! `hop` 字段只在 `gateway_rejected` 行出现（标识被拒绝的那一跳），其余档位一律省略，
//! 因此既有 8 字段契约对其它行逐字不变。

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;

use crate::modules::config::{atomic_write, now_ms, store_dir};

pub const REFRESH_AUDIT_FILE_NAME: &str = "refresh-audit.jsonl";
pub const REFRESH_AUDIT_MAX_LINES: usize = 500;
/// `hop` 的长度上限（按字符截断）。
///
/// 取值是受控的短标签（`config` / `status` / `summary` / `paid_packages` …），但接线点在
/// 各业务模块里，将来若有人把带 query 的 URL 当 hop 传进来（`/x?token=…`），参数就会原样
/// 落进审计 JSONL。审计行必须只含受控枚举与数字，因此这里硬截断，不依赖调用点自律。
pub const REFRESH_AUDIT_HOP_LIMIT: usize = 32;
const REFRESH_AUDIT_LOCK_FILE_NAME: &str = "refresh-audit.lock";
const JTI_PREFIX_LENGTH: usize = 8;

static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshTrigger {
    Keepalive,
    Verify,
    Travel,
    Credits,
    Checkin,
    Manual,
    Rotate,
}

impl RefreshTrigger {
    fn as_str(self) -> &'static str {
        match self {
            Self::Keepalive => "keepalive",
            Self::Verify => "verify",
            Self::Travel => "travel",
            Self::Credits => "credits",
            Self::Checkin => "checkin",
            Self::Manual => "manual",
            Self::Rotate => "rotate",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshAuditOutcome {
    Refreshed,
    Revoked,
    Temporary,
    PersistFailed,
    SkippedLock,
    SkippedEnvelope,
    /// 刷新成功但重试仍被 401/403 拒绝：判定为网关拒绝，断路器已暂停该账号的自动续期。
    GatewayRejected,
}

impl RefreshAuditOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Refreshed => "refreshed",
            Self::Revoked => "revoked",
            Self::Temporary => "temporary",
            Self::PersistFailed => "persist_failed",
            Self::SkippedLock => "skipped_lock",
            Self::SkippedEnvelope => "skipped_envelope",
            Self::GatewayRejected => "gateway_rejected",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RefreshAuditFields {
    pub trigger: RefreshTrigger,
    pub outcome: RefreshAuditOutcome,
    pub http_status: Option<u16>,
    /// 被拒绝的那一跳；只有 `gateway_rejected` 会带上它（其余档位保持 8 字段契约）。
    pub hop: Option<String>,
    pub previous_rt_jti: Option<String>,
    pub new_rt_jti: Option<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshAuditEntry {
    pub ts: i64,
    pub account: Option<u32>,
    pub trigger: String,
    pub outcome: String,
    #[serde(rename = "httpStatus")]
    pub http_status: Option<u16>,
    /// 受控枚举（`config` / `status` / `summary` / …），只在 `gateway_rejected` 行落盘。
    #[serde(rename = "hop", skip_serializing_if = "Option::is_none")]
    pub hop: Option<String>,
    #[serde(rename = "prevRtJti")]
    pub previous_rt_jti: Option<String>,
    #[serde(rename = "newRtJti")]
    pub new_rt_jti: Option<String>,
    #[serde(rename = "elapsedMs")]
    pub elapsed_ms: u64,
}

pub fn record(account: &Value, fields: RefreshAuditFields) {
    let entry = RefreshAuditEntry {
        ts: now_ms(),
        account: account_number(account),
        trigger: fields.trigger.as_str().to_string(),
        outcome: fields.outcome.as_str().to_string(),
        http_status: fields.http_status,
        hop: trim_hop(fields.hop),
        previous_rt_jti: fields.previous_rt_jti,
        new_rt_jti: fields.new_rt_jti,
        elapsed_ms: fields.elapsed_ms,
    };
    let _ = record_at(&store_dir(), &entry);
}

/// `hop` 的唯一收敛点：**先去掉 query / fragment，再按字符截断**到
/// [`REFRESH_AUDIT_HOP_LIMIT`]；去完为空则整字段省略。
///
/// 顺序不能反：`/x?token=SECRET` 只有 15 个字符，靠 `take(32)` 是挡不住的——今天 5 个
/// 调用点都传 `&'static str` 受控标签，但将来若有人把带 query 的 URL 传进来，凭据参数
/// 会原样落进审计 JSONL。审计行只允许受控枚举与数字，所以这里两道都做。
fn trim_hop(hop: Option<String>) -> Option<String> {
    let bare = hop?
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    let trimmed: String = bare.chars().take(REFRESH_AUDIT_HOP_LIMIT).collect();
    (!trimmed.is_empty()).then_some(trimmed)
}

pub(crate) fn record_at(root: &Path, entry: &RefreshAuditEntry) -> io::Result<()> {
    // 守卫只做写入串行化，环形日志每次都重新读盘，可以从中毒恢复。
    let _guard = crate::modules::locks::recover(&WRITE_LOCK);
    let lock_path = root.join("locks").join(REFRESH_AUDIT_LOCK_FILE_NAME);
    let lock_file = open_lock_file(&lock_path)?;
    lock_file.lock()?;

    let path = root.join(REFRESH_AUDIT_FILE_NAME);
    let line = serde_json::to_string(entry)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut lines = read_lines(&path)?;
    lines.push(line);
    if lines.len() > REFRESH_AUDIT_MAX_LINES {
        lines.drain(..lines.len() - REFRESH_AUDIT_MAX_LINES);
        return atomic_write(&path, &format!("{}\n", lines.join("\n")));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(
        file,
        "{}",
        lines.last().map(String::as_str).unwrap_or_default()
    )
}

fn open_lock_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

fn read_lines(path: &Path) -> io::Result<Vec<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_string)
            .collect()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn account_number(account: &Value) -> Option<u32> {
    account_number_in(&crate::modules::account::load_accounts(), account)
}

fn account_number_in(accounts: &[Value], account: &Value) -> Option<u32> {
    use crate::modules::account::{get_str, variant_of};

    let index = if let Some(id) = get_str(account, "id") {
        accounts
            .iter()
            .position(|stored| get_str(stored, "id").as_ref() == Some(&id))
    } else {
        let uid = get_str(account, "uid")?;
        let variant = variant_of(account);
        accounts.iter().position(|stored| {
            get_str(stored, "uid").as_ref() == Some(&uid) && variant_of(stored) == variant
        })
    }?;
    u32::try_from(index + 1).ok()
}

pub(crate) fn jti_prefix(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    jti_prefix_from_claims(&decoded)
}

fn jti_prefix_from_claims(bytes: &[u8]) -> Option<String> {
    let payload: Value = serde_json::from_slice(bytes).ok()?;
    let jti = payload.get("jti")?.as_str()?.trim();
    if jti.is_empty() {
        return None;
    }
    Some(jti.chars().take(JTI_PREFIX_LENGTH).collect())
}

/// 401/403 的请求阶段写到 error.log，刷新审计 JSONL 的固定字段契约保持稳定。
pub(crate) fn record_unauthorized_hop(
    account: &Value,
    source: &str,
    hop: &str,
    http_status: Option<u16>,
    response: &Value,
) {
    let response_code = response.get("code").and_then(|code| {
        code.as_i64()
            .or_else(|| code.as_str().and_then(|value| value.parse().ok()))
    });
    if !matches!(http_status, Some(401 | 403)) && !matches!(response_code, Some(401 | 403)) {
        return;
    }
    let Some(account) = account_number(account) else {
        return;
    };
    let status = http_status.map_or_else(|| "unknown".to_string(), |status| status.to_string());
    let response_code =
        response_code.map_or_else(|| "unknown".to_string(), |code| code.to_string());
    crate::modules::error_log::record(
        "backend",
        "上游接口返回鉴权拒绝",
        &format!(
            "account={account} source={source} hop={hop} http_status={status} response_code={response_code}"
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn account_number_distinguishes_the_same_uid_across_variants() {
        let cn = json!({"id": "one", "uid": "same", "variant": "cn"});
        let ai = json!({"id": "two", "uid": "same", "variant": "ai"});
        let accounts = [cn.clone(), ai.clone()];
        assert_eq!(account_number_in(&accounts, &cn), Some(1));
        assert_eq!(account_number_in(&accounts, &ai), Some(2));
        assert_eq!(
            account_number_in(&accounts, &json!({"uid": "same", "variant": "ai"})),
            Some(2)
        );
    }

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "workbuddy-shift-refresh-audit-{}-{name}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&root).expect("创建临时审计目录");
        root
    }

    fn entry(ts: i64) -> RefreshAuditEntry {
        RefreshAuditEntry {
            ts,
            account: Some(3),
            trigger: "travel".to_string(),
            outcome: "refreshed".to_string(),
            http_status: Some(200),
            hop: None,
            previous_rt_jti: Some("prev0001".to_string()),
            new_rt_jti: Some("next0002".to_string()),
            elapsed_ms: 120,
        }
    }

    #[test]
    fn audit_entry_has_only_the_fixed_redacted_fields() {
        let value = serde_json::to_value(entry(1_700_000_000_000)).expect("序列化审计行");
        let object = value.as_object().expect("审计对象");
        assert_eq!(object.len(), 8);
        assert_eq!(value["prevRtJti"], json!("prev0001"));
        assert_eq!(value["newRtJti"], json!("next0002"));
        assert!(value.get("email").is_none());
        assert!(value.get("refreshToken").is_none());
    }

    /// `gateway_rejected` 行带 `hop`，但不改变其它档位的 8 字段契约。
    #[test]
    fn gateway_rejected_row_carries_hop_without_touching_other_rows() {
        let mut rejected = entry(10);
        rejected.outcome = "gateway_rejected".to_string();
        rejected.http_status = Some(401);
        rejected.hop = Some("status".to_string());
        let value = serde_json::to_value(&rejected).expect("序列化 gateway_rejected 行");
        assert_eq!(value["outcome"], json!("gateway_rejected"));
        assert_eq!(value["hop"], json!("status"));
        assert_eq!(value["httpStatus"], json!(401));
        assert_eq!(value["prevRtJti"], json!("prev0001"));
        assert_eq!(value["newRtJti"], json!("next0002"));
        assert_eq!(value.as_object().expect("审计对象").len(), 9);
        assert!(value.get("refreshToken").is_none());
        assert!(value.get("email").is_none());

        // 其它档位仍然逐字保持原来的 8 个字段（`hop` 不落盘）。
        assert_eq!(
            serde_json::to_value(entry(11))
                .expect("序列化 refreshed 行")
                .as_object()
                .expect("审计对象")
                .len(),
            8
        );
    }

    /// `hop` 必须被硬截断：调用点若把带 query 的 URL 传进来，参数也不会落进审计。
    #[test]
    fn hop_is_truncated_so_query_parameters_never_reach_the_audit_row() {
        let trimmed = trim_hop(Some(
            "/activity/growth/buddy/travel/status?token=SECRET-VALUE".to_string(),
        ))
        .expect("hop 非空");
        // 去掉 query 后仍有 36 字符，所以这里同时验证第二道闸（截断）。
        assert_eq!(trimmed, "/activity/growth/buddy/travel/st");
        assert_eq!(trimmed.chars().count(), REFRESH_AUDIT_HOP_LIMIT);
        assert!(!trimmed.contains("SECRET-VALUE"));
        assert_eq!(
            trim_hop(Some("status".to_string())),
            Some("status".to_string())
        );
        assert_eq!(trim_hop(None), None);

        // 落到文件里也必须是被截断后的取值。
        let root = temp_root("hop-truncate");
        let mut entry = entry(2);
        entry.outcome = "gateway_rejected".to_string();
        entry.hop = trim_hop(Some("/travel/status?access_token=SECRET-VALUE".to_string()));
        record_at(&root, &entry).expect("写审计行");
        let row: Value = serde_json::from_str(
            &read_lines(&root.join(REFRESH_AUDIT_FILE_NAME)).expect("读审计")[0],
        )
        .expect("解析审计行");
        let hop = row["hop"].as_str().expect("hop 必须是字符串");
        assert!(!hop.contains("SECRET-VALUE"), "{row}");
        assert!(hop.chars().count() <= REFRESH_AUDIT_HOP_LIMIT, "{row}");
    }

    /// 短 query 靠的是「去 query」，不是「截断长度」：`/x?t=SECRET` 只有 15 字符，
    /// `take(32)` 完全挡不住，必须整段砍掉。
    #[test]
    fn hop_short_query_is_stripped_not_merely_truncated() {
        assert_eq!(
            trim_hop(Some("/x?t=SECRET".to_string())),
            Some("/x".to_string())
        );
        assert_eq!(
            trim_hop(Some("/x#frag-SECRET".to_string())),
            Some("/x".to_string())
        );
        // query 里带 `?`/`#` 之外的敏感键也一样整段丢掉。
        assert_eq!(
            trim_hop(Some(
                "/billing/meter/summary?access_token=SECRET&x=1".to_string()
            )),
            Some("/billing/meter/summary".to_string())
        );
        // 去完是空串 ⇒ 整字段省略（不写一个空 hop 进审计）。
        assert_eq!(trim_hop(Some("?only-query=SECRET".to_string())), None);
        assert_eq!(trim_hop(Some("   ".to_string())), None);
        assert_eq!(trim_hop(Some("".to_string())), None);
        // 无 query 的受控标签逐字保留（与 5 个真实调用点一致）。
        for label in [
            "config",
            "status",
            "dispatch",
            "claim",
            "summary",
            "paid_packages",
            "free_packages",
            "legacy_resource",
            "enterprise_usage",
        ] {
            assert_eq!(trim_hop(Some(label.to_string())), Some(label.to_string()));
        }

        // 落盘同样看不到 query（entry 层再确认一次）。
        let root = temp_root("hop-strip");
        let mut entry = entry(3);
        entry.outcome = "gateway_rejected".to_string();
        entry.hop = trim_hop(Some("/x?t=SECRET".to_string()));
        record_at(&root, &entry).expect("写审计行");
        let row: Value = serde_json::from_str(
            &read_lines(&root.join(REFRESH_AUDIT_FILE_NAME)).expect("读审计")[0],
        )
        .expect("解析审计行");
        assert_eq!(row["hop"], serde_json::json!("/x"), "{row}");
    }

    #[test]
    fn jti_is_truncated_to_eight_characters() {
        let payload = serde_json::to_vec(&json!({"jti": "1234567890"})).unwrap();
        assert_eq!(
            jti_prefix_from_claims(&payload).as_deref(),
            Some("12345678")
        );
        assert_eq!(jti_prefix_from_claims(b"{}"), None);
    }

    #[test]
    fn audit_keeps_two_refreshes_within_the_credential_event_throttle_window() {
        let root = temp_root("no-throttle");
        record_at(&root, &entry(1_700_000_000_000)).expect("写第一条刷新审计");
        record_at(&root, &entry(1_700_000_030_000)).expect("写第二条刷新审计");
        let rows: Vec<Value> = read_lines(&root.join(REFRESH_AUDIT_FILE_NAME))
            .expect("读取刷新审计")
            .iter()
            .map(|line| serde_json::from_str(line).expect("解析刷新审计"))
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["ts"], json!(1_700_000_000_000i64));
        assert_eq!(rows[1]["ts"], json!(1_700_000_030_000i64));
    }

    #[test]
    fn audit_ring_retains_only_the_newest_500_rows() {
        let root = temp_root("ring");
        let path = root.join(REFRESH_AUDIT_FILE_NAME);
        let initial = (0..REFRESH_AUDIT_MAX_LINES)
            .map(|index| serde_json::to_string(&entry(index as i64)).expect("序列化初始行"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, format!("{initial}\n")).expect("写入初始审计行");

        record_at(&root, &entry(999)).expect("写入导致轮转的审计行");

        let rows = read_lines(&path).expect("读取轮转后审计");
        assert_eq!(rows.len(), REFRESH_AUDIT_MAX_LINES);
        let first: Value = serde_json::from_str(&rows[0]).expect("解析首行");
        let last: Value =
            serde_json::from_str(&rows[REFRESH_AUDIT_MAX_LINES - 1]).expect("解析末行");
        assert_eq!(first["ts"], json!(1));
        assert_eq!(last["ts"], json!(999));
    }
}
