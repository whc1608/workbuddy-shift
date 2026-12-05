//! 计划与手动保活共用的逐账号轮次，由宿主启动并按小时调用。

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use crate::modules::account::{account_display_name, load_accounts};
use crate::modules::config::{load_checkin_config, now_ms, store_dir, RunFlagGuard};
use crate::modules::refresh_audit::RefreshTrigger;
use crate::modules::session_link::{try_lock_file, FileLock, LockError};

use super::{
    has_envelope_credential, has_relogin_marker, is_at_rest_temp,
    refresh_account_token_with_trigger, refresh_outcome, REFRESH_OUTCOME_ADOPTED,
    REFRESH_OUTCOME_KEPT_PLAINTEXT, REFRESH_OUTCOME_PERSIST_FAILED,
    REFRESH_OUTCOME_SKIPPED_AT_REST, REFRESH_OUTCOME_SKIPPED_CREDENTIAL_LOCK,
    REFRESH_OUTCOME_SKIPPED_ENCRYPTED, REFRESH_OUTCOME_SKIPPED_LIVE_UNREADABLE,
};

pub(super) mod policy;
mod retry;
use policy::{
    fnv1a_64, keepalive_account_delay_ms, keepalive_is_due, keepalive_overdue_accounts,
    keepalive_seed, keepalive_shard_key, keepalive_should_process, keepalive_user_disabled,
    keepalive_wait,
};
use retry::PendingRetries;

/// 桌面端与 server 共用的保活轮询间隔。
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(60 * 60);
pub(super) const KEEPALIVE_LOCK_FILE: &str = "keepalive.lock";
static KEEPALIVE_RUNNING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
enum Conclusion {
    Processed(&'static str),
    Skipped(&'static str),
}

impl Conclusion {
    fn retry_next_cycle(self) -> bool {
        matches!(
            self,
            Self::Skipped("lock_busy" | "temp_failed" | "persist_failed")
        )
    }

    fn from_refresh(account: &Value) -> Self {
        match refresh_outcome(account) {
            Some(REFRESH_OUTCOME_SKIPPED_CREDENTIAL_LOCK) => Self::Skipped("lock_busy"),
            Some(REFRESH_OUTCOME_SKIPPED_ENCRYPTED) if !has_envelope_credential(account) => {
                Self::Skipped("official_client")
            }
            Some(REFRESH_OUTCOME_SKIPPED_ENCRYPTED) => Self::Skipped("envelope"),
            Some(REFRESH_OUTCOME_SKIPPED_LIVE_UNREADABLE) => Self::Skipped("live_unreadable"),
            Some(REFRESH_OUTCOME_KEPT_PLAINTEXT) => Self::Skipped("official_client"),
            Some(REFRESH_OUTCOME_SKIPPED_AT_REST) => Self::Skipped("at_rest"),
            _ if has_relogin_marker(account) => Self::Skipped("revoked"),
            Some(REFRESH_OUTCOME_PERSIST_FAILED) => Self::Skipped("persist_failed"),
            Some(REFRESH_OUTCOME_ADOPTED) => Self::Processed("adopted"),
            _ if account.get("refresh_failed_at").is_some_and(Value::is_i64) => {
                Self::Skipped("temp_failed")
            }
            _ => Self::Processed("refreshed"),
        }
    }

    fn row(self, account: &Value, number: usize) -> Value {
        let mut row = json!({
            "account": number,
            "accountId": account.get("id").and_then(Value::as_str),
        });
        match self {
            Self::Processed(outcome) => {
                row["status"] = json!("processed");
                row["outcome"] = json!(outcome);
            }
            Self::Skipped(reason) => {
                row["status"] = json!("skipped");
                row["reason"] = json!(reason);
            }
        }
        row
    }

    fn legacy_result(self, account: &Value) -> Value {
        let status = match self {
            Self::Processed("adopted") => "adopted",
            Self::Processed(_) => "ok",
            Self::Skipped("revoked") => "failed",
            Self::Skipped("temp_failed" | "persist_failed") => "temporary_failed",
            Self::Skipped("official_client")
                if refresh_outcome(account) == Some(REFRESH_OUTCOME_KEPT_PLAINTEXT) =>
            {
                "kept_plaintext"
            }
            Self::Skipped(_) => "skipped",
        };
        json!({"email": account_display_name(account), "status": status})
    }
}

fn keepalive_skip_reason(
    account: &Value,
    cfg: &Value,
    now: i64,
    manual: bool,
    retry: bool,
) -> Option<&'static str> {
    if !manual && keepalive_user_disabled(cfg) {
        Some("user_disabled")
    } else if is_at_rest_temp(account) {
        Some("at_rest")
    } else if has_relogin_marker(account) {
        Some("revoked")
    } else if manual {
        (!has_envelope_credential(account) && !has_refresh_token(account))
            .then_some("missing_refresh_token")
    } else if retry {
        None
    } else if !keepalive_is_due(account, cfg, now) {
        Some("not_due")
    } else if !keepalive_should_process(account, cfg, now) {
        Some("shard")
    } else {
        None
    }
}

fn has_refresh_token(account: &Value) -> bool {
    account
        .get("refresh_token")
        .and_then(Value::as_str)
        .is_some_and(|token| !token.trim().is_empty())
}

#[derive(Default)]
struct KeepaliveReport {
    candidates: usize,
    processed: usize,
    skipped: BTreeMap<&'static str, usize>,
    accounts: Vec<Value>,
    refreshed: Vec<Value>,
}

impl KeepaliveReport {
    fn record(&mut self, account: &Value, number: usize, result: Conclusion) {
        match result {
            Conclusion::Processed(_) => self.processed += 1,
            Conclusion::Skipped(reason) => *self.skipped.entry(reason).or_default() += 1,
        }
        self.accounts.push(result.row(account, number));
    }

    fn finish(mut self, started: Instant, cfg: &Value, manual: bool) -> Value {
        let checked = self.accounts.len();
        let skipped_total: usize = self.skipped.values().sum();
        let needs_relogin = self.skipped.get("revoked").copied().unwrap_or(0);
        let failed: usize = ["temp_failed", "persist_failed"]
            .iter()
            .filter_map(|reason| self.skipped.get(reason))
            .sum();
        let elapsed_ms = started.elapsed().as_millis();
        crate::modules::error_log::record(
            "backend",
            if manual { "手动保活轮次完成" } else { "后台保活轮次完成" },
            &format!(
                "checked={checked} candidates={} processed={} skipped={skipped_total} skipped_by_reason={} elapsed_ms={elapsed_ms} pid={}",
                self.candidates, self.processed, json!(self.skipped), std::process::id()
            ),
        );
        let overdue_accounts = keepalive_overdue_accounts(&load_accounts(), cfg, now_ms());
        self.accounts.sort_by_key(|row| row["account"].as_u64());
        json!({
            "checked": checked,
            "candidates": self.candidates,
            "processed": self.processed,
            "successful": self.processed,
            "needsRelogin": needs_relogin,
            "failed": failed,
            "skippedTotal": skipped_total,
            "skipped": self.skipped,
            "elapsedMs": elapsed_ms,
            "overdueAccounts": overdue_accounts,
            "accounts": self.accounts,
            "refreshed": self.refreshed,
        })
    }
}

/// 启动时和之后每小时执行，按到期和距上次续期的时间筛选账号。
pub async fn run_keepalive_cycle() -> Value {
    run_keepalive_cycle_at(false, now_ms()).await
}

/// 按账号串行续期，绕过后台保活的时间窗、分片和启停设置。
pub async fn run_keepalive_now() -> Value {
    run_keepalive_cycle_at(true, now_ms()).await
}

fn try_cycle_lock(
    root: &Path,
    guard: Option<&RunFlagGuard<'_>>,
    enabled: bool,
) -> Result<Option<FileLock>, &'static str> {
    if !enabled {
        return Ok(None);
    }
    if guard.is_none() {
        return Err("lock_busy");
    }
    try_lock_file(&root.join("locks").join(KEEPALIVE_LOCK_FILE))
        .map(Some)
        .map_err(|error| match error {
            LockError::Busy => "lock_busy",
            LockError::Unavailable(_) => "lock_unavailable",
        })
}

pub(super) async fn run_keepalive_cycle_at(manual: bool, now: i64) -> Value {
    let started = Instant::now();
    let cfg = load_checkin_config();
    let root = store_dir();
    let guard = RunFlagGuard::try_acquire(&KEEPALIVE_RUNNING);
    // 先尝试轮次锁，再取候选快照。接棒的一方会看到上一轮写入的 refreshedAt。
    let cycle_lock = try_cycle_lock(
        &root,
        guard.as_ref(),
        manual || !keepalive_user_disabled(&cfg),
    );
    let trigger = if manual {
        RefreshTrigger::Manual
    } else {
        RefreshTrigger::Keepalive
    };
    let track_retries = !manual && guard.is_some() && cycle_lock.is_ok();
    let pending = if track_retries {
        PendingRetries::for_root(&root)
    } else {
        PendingRetries::default()
    };
    let mut accounts: Vec<_> = load_accounts().into_iter().enumerate().collect();
    // 被切号或其它刷新挡住的账号下一轮优先，跨分片日也不会重新排到下一次。
    accounts.sort_by_key(|(_, account)| !pending.contains(account));
    let mut report = KeepaliveReport::default();
    let mut next_retries = PendingRetries::default();
    let mut delayed_between_accounts = false;

    for (index, account) in accounts {
        let number = index + 1;
        if let Some(reason) =
            keepalive_skip_reason(&account, &cfg, now, manual, pending.contains(&account))
        {
            report.record(&account, number, Conclusion::Skipped(reason));
            continue;
        }
        report.candidates += 1;
        if let Err(reason) = &cycle_lock {
            report.record(&account, number, Conclusion::Skipped(reason));
            continue;
        }

        // 第一条续期启动即发起。其后的后台请求保留账号间抖动。
        if !manual && !has_envelope_credential(&account) && has_refresh_token(&account) {
            if delayed_between_accounts {
                let seed = keepalive_seed(fnv1a_64(&keepalive_shard_key(&account)));
                keepalive_wait(keepalive_account_delay_ms(seed)).await;
            }
            delayed_between_accounts = true;
        }
        // 落盘失败时返回值可能带内存中的新时间。下一轮拿盘上时间匹配，
        // 因此记请求前的时间，识别在别处已成功续期的账号。
        let renewed_at = policy::last_renewed_at(&account);
        let fresh = refresh_account_token_with_trigger(account, trigger).await;
        let conclusion = Conclusion::from_refresh(&fresh);
        if track_retries && conclusion.retry_next_cycle() {
            next_retries.add(&fresh, renewed_at);
        }
        report.record(&fresh, number, conclusion);
        if !manual {
            report.refreshed.push(conclusion.legacy_result(&fresh));
        }
    }

    if track_retries {
        next_retries.replace(root);
    }
    drop(cycle_lock);
    report.finish(started, &cfg, manual)
}
