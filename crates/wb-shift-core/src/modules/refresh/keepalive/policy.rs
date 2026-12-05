//! 按账号计算到期、闲置和分片资格，以及轮次与账号抖动。

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::super::{account_identity, has_relogin_marker};

// ---------------------------------------------------------------------------
// 保活策略：阈值（含比例兜底）/ 分片 / 抖动
//
// 改造前只有一条判据 `keepalive_days <= 0 || 剩余 < keepalive_days 天`，而出厂默认是 0，
// 于是「每次启动 + 跨天第一轮」都会把**全部**明文账号轮换一遍（实测 12 个账号 9 秒轮完）。
// 三个问题叠在一起：
//
// 1. **阈值语义**：0 表示「不筛选」= 每天全量，等于没有阈值；
// 2. **集中到期**：所有账号同一天被刷 → 所有账号同一天到期 → 同一天再次全量；
// 3. **零延迟**：一轮内所有请求背靠背发出，既是明显的机器特征，也容易撞上服务端限流。
//
// 当前判据分成两个互不遮蔽的维度：
// - 到期：`min(keepalive_days, lifetime × 25%)`，按稳定账号 id 分片，并保留 3 天硬兜底；
// - 闲置：距 `refreshedAt` / `createdAt` 达到 `keepalive_max_idle_hours` 后立即处理，不走分片；
// - 用户以策略版本 2 或更高版本显式设 0 时关闭两个维度；
// - 请求抖动只改变发送时间，不改变本轮候选结论。
// ---------------------------------------------------------------------------

pub(in crate::modules::refresh) const DAY_MS: i64 = 24 * 3600 * 1000;
pub(in crate::modules::refresh) const HOUR_MS: i64 = 3600 * 1000;

/// 硬兜底：无论阈值多小（含比例兜底缩到分钟级的情形），剩余不足 3 天一律处理。
pub(in crate::modules::refresh) const KEEPALIVE_HARD_FLOOR_MS: i64 = 3 * DAY_MS;

/// 比例兜底：有效阈值最多取凭据寿命的这个百分比。
const KEEPALIVE_LIFETIME_RATIO_PERCENT: i64 = 25;

/// 账号之间的抖动区间（毫秒）。
const KEEPALIVE_ACCOUNT_JITTER_MIN_MS: u64 = 500;
const KEEPALIVE_ACCOUNT_JITTER_MAX_MS: u64 = 3_000;

/// 抖动等待总开关：生产恒开；单测默认关掉。
///
/// 为什么需要开关：`run_keepalive_cycle` 的用例如果在账号间等待 0.5–3 秒，
/// 单次 `cargo test` 会被拖到分钟级。因此「等多久」抽成纯函数（[`jitter_delay_ms`] /
/// [`keepalive_round_delay_ms`] / [`keepalive_account_delay_ms`]，用固定 seed 断言边界），
/// 生产路径只负责生成 seed 并真的 sleep。`cfg!(test)` 只是初始值，生产构建里恒为 `true`。
static KEEPALIVE_JITTER_ENABLED: AtomicBool = AtomicBool::new(!cfg!(test));

fn keepalive_jitter_enabled() -> bool {
    KEEPALIVE_JITTER_ENABLED.load(Ordering::SeqCst)
}

/// FNV-1a 64 位哈希：分片与抖动种子共用同一份实现。
///
/// 必须是**稳定可复现**的：同一个账号 id 在任何版本、任何机器上都要落到同一个分片，
/// 否则「今天轮到谁」每天都会重排，分摊就失效了。因此用固定常量的 FNV-1a 而不是
/// `DefaultHasher`（标准库不保证跨版本一致）。
pub(in crate::modules::refresh) fn fnv1a_64(id: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 账号 → 分片号（`0..shards`）。`shards` 为 0 时按 1 处理（绝不除零）。
pub(crate) fn keepalive_shard(id: &str, shards: u32) -> u32 {
    let shards = u64::from(shards.max(1));
    (fnv1a_64(id) % shards) as u32
}

/// 当天对应的分片号：`(now / 86400000) % shards`。
///
/// 用 UTC 日界而不是本地时区的「今天」：这个值的唯一作用是「今天轮到哪一批」，
/// 时区偏移只会把换批时刻挪几个小时，但会引入一个夏令时相关的漂移源。
pub(crate) fn keepalive_today_shard(now: i64, shards: u32) -> u32 {
    let shards = i64::from(shards.max(1));
    let day = now.div_euclid(DAY_MS).rem_euclid(shards);
    day as u32
}

/// 分片数：来自配置 `keepalive_shard_days`，缺省 7，收敛到 1–30。
///
/// 范围收敛放在**使用处**而不是保存处：后端对配置数字不做范围校验是既有约定
/// （设置页负责把输入收敛到 0–90），这里 clamp 保证任何越界值都不会让分片逻辑失效
/// （0 会除零、负数会让取模结果为负）。
pub(crate) fn keepalive_shard_count(cfg: &Value) -> u32 {
    let days = cfg
        .get("keepalive_shard_days")
        .and_then(Value::as_i64)
        .unwrap_or(crate::modules::config::KEEPALIVE_SHARD_DAYS_DEFAULT);
    days.clamp(1, crate::modules::config::KEEPALIVE_SHARD_DAYS_MAX) as u32
}

/// 账号 id（分片键）：`id` 优先，退回 `uid`，再退回展示名。
///
/// 分片必须对「同一个人」稳定：`id` 是本工具生成的稳定 id，`uid` 是官方 uid，
/// 两者都比可改的展示名可靠；三者都没有时用展示名兜底（宁可抖动，也不要跳过账号）。
pub(in crate::modules::refresh) fn keepalive_shard_key(account: &Value) -> String {
    account_identity(account)
        .unwrap_or_else(|| crate::modules::account::account_display_name(account))
}

/// 凭据寿命（`expiresAt - refreshedAt`，毫秒）；`refreshedAt` 缺失或非正 → `None`。
///
/// `None` 的意思是「算不出寿命」，不是「寿命为 0」：前者禁用比例兜底，后者会把阈值压到 0。
fn keepalive_lifetime_ms(account: &Value) -> Option<i64> {
    let expires_at = account.get("expiresAt").and_then(Value::as_i64)?;
    let refreshed_at = account.get("refreshedAt").and_then(Value::as_i64)?;
    if refreshed_at <= 0 || expires_at <= refreshed_at {
        return None;
    }
    Some(expires_at - refreshed_at)
}

/// 有效到期阈值（毫秒）：`min(N 天, lifetime × 25%)`；`keepalive_days <= 0` 返回 0。
///
/// 比例兜底的意义只在「服务端发短令牌」时才显现：寿命 2 小时 → 阈值 30 分钟，
/// 于是「剩余 90 分钟」不会被误判成到期，而「剩余 20 分钟」会。若没有这条，
/// 短令牌档位下 `剩余 < 7 天` 恒成立，每轮都是全量刷新。
pub(crate) fn keepalive_effective_threshold_ms(
    keepalive_days: i64,
    lifetime_ms: Option<i64>,
) -> i64 {
    if keepalive_days <= 0 {
        return 0;
    }
    let by_days = keepalive_days.saturating_mul(DAY_MS);
    match lifetime_ms.filter(|lifetime| *lifetime > 0) {
        Some(lifetime) => {
            // 先乘后除会溢出到 i64 之外的可能性极低，但仍用 saturating 保住「绝不 panic」。
            let by_lifetime = lifetime.saturating_mul(KEEPALIVE_LIFETIME_RATIO_PERCENT) / 100;
            by_days.min(by_lifetime)
        }
        None => by_days,
    }
}

/// 某个账号的有效阈值（含比例兜底）。
pub(crate) fn keepalive_account_threshold_ms(account: &Value, cfg: &Value) -> i64 {
    let days = cfg
        .get("keepalive_days")
        .and_then(Value::as_i64)
        .unwrap_or(crate::modules::config::KEEPALIVE_DEFAULT_DAYS);
    keepalive_effective_threshold_ms(days, keepalive_lifetime_ms(account))
}

pub(in crate::modules::refresh) fn keepalive_user_disabled(cfg: &Value) -> bool {
    let days = cfg
        .get("keepalive_days")
        .and_then(Value::as_i64)
        .unwrap_or(crate::modules::config::KEEPALIVE_DEFAULT_DAYS);
    let policy_version = cfg
        .get(crate::modules::config::KEEPALIVE_POLICY_VERSION_FIELD)
        .and_then(Value::as_i64)
        .unwrap_or(0);
    days <= 0 && policy_version >= 2
}

pub(in crate::modules::refresh) fn keepalive_idle_threshold_ms(cfg: &Value) -> i64 {
    let hours = cfg
        .get("keepalive_max_idle_hours")
        .and_then(Value::as_i64)
        .unwrap_or(crate::modules::config::KEEPALIVE_MAX_IDLE_HOURS_DEFAULT)
        .clamp(1, crate::modules::config::KEEPALIVE_MAX_IDLE_HOURS_MAX);
    hours.saturating_mul(HOUR_MS)
}

pub(super) fn last_renewed_at(account: &Value) -> Option<i64> {
    account
        .get("refreshedAt")
        .and_then(Value::as_i64)
        .filter(|at| *at > 0)
        .or_else(|| account.get("createdAt").and_then(Value::as_i64))
}

fn keepalive_idle_is_due(account: &Value, cfg: &Value, now: i64) -> bool {
    match last_renewed_at(account) {
        Some(at) => now.saturating_sub(at) >= keepalive_idle_threshold_ms(cfg),
        None => true,
    }
}

fn keepalive_expiration_is_due(account: &Value, cfg: &Value, now: i64) -> bool {
    let threshold = keepalive_account_threshold_ms(account, cfg);
    match account.get("expiresAt").and_then(Value::as_i64) {
        Some(expires_at) => threshold > 0 && expires_at.saturating_sub(now) < threshold,
        None => true,
    }
}

/// 闲置超过配置小时数或到期临近时需要续期，不含分片过滤。
///
/// 用户以策略版本 2 或更高版本显式设置 0 时关闭两个维度。旧版本配置由读取迁移处理。
pub(crate) fn keepalive_is_due(account: &Value, cfg: &Value, now: i64) -> bool {
    if keepalive_user_disabled(cfg) {
        return false;
    }
    keepalive_idle_is_due(account, cfg, now) || keepalive_expiration_is_due(account, cfg, now)
}

/// 本轮是否处理账号。闲置逾期不分片，到期维度仍按原有分片和硬兜底调度。
///
pub(crate) fn keepalive_should_process(account: &Value, cfg: &Value, now: i64) -> bool {
    if keepalive_user_disabled(cfg) {
        return false;
    }
    if keepalive_idle_is_due(account, cfg, now) {
        return true;
    }
    if !keepalive_expiration_is_due(account, cfg, now) {
        return false;
    }
    let shards = keepalive_shard_count(cfg);
    let shard_match = keepalive_shard(&keepalive_shard_key(account), shards)
        == keepalive_today_shard(now, shards);
    let Some(expires_at) = account.get("expiresAt").and_then(Value::as_i64) else {
        return shard_match;
    };
    let hard_floor = keepalive_account_threshold_ms(account, cfg).min(KEEPALIVE_HARD_FLOOR_MS);
    shard_match || expires_at.saturating_sub(now) < hard_floor
}

fn keepalive_warning_threshold_hours(cfg: &Value) -> i64 {
    keepalive_idle_threshold_ms(cfg)
        .saturating_mul(2)
        .max(6 * HOUR_MS)
        / HOUR_MS
}

pub(in crate::modules::refresh) fn keepalive_overdue_accounts(
    accounts: &[Value],
    cfg: &Value,
    now: i64,
) -> Vec<Value> {
    if keepalive_user_disabled(cfg) {
        return Vec::new();
    }
    let warning_hours = keepalive_warning_threshold_hours(cfg);
    accounts
        .iter()
        .enumerate()
        .filter_map(|(index, account)| {
            if has_relogin_marker(account) {
                return None;
            }
            let overdue_hours =
                last_renewed_at(account).map(|at| now.saturating_sub(at).max(0) / HOUR_MS);
            if overdue_hours.is_some_and(|hours| hours < warning_hours) {
                return None;
            }
            Some(json!({
                "account": index + 1,
                "accountKey": crate::modules::notifications::keepalive_account_dedupe_key(account),
                "hours": overdue_hours,
                "thresholdHours": warning_hours,
            }))
        })
        .collect()
}

/// 最小抖动函数：xorshift64 取一次，映射到 `[min, max]`（含两端）。
///
/// 仓库没有 `rand` 依赖，也不为一次抖动引入一个（构建时间与供应链成本都不值得）。
/// 同一 `seed` 必然得到同一结果——单测靠这一点断言边界，不需要真的 sleep。
/// `min == max` 时直接返回该值（连哈希都不用，语义最清楚）。
pub(crate) fn jitter_delay_ms(seed: u64, min: u64, max: u64) -> u64 {
    let (low, high) = if min <= max { (min, max) } else { (max, min) };
    if low == high {
        return low;
    }
    // xorshift64 的状态不能为 0（会永远停在 0），用 `| 1` 保证非零。
    let mut state = seed | 1;
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    let span = high - low + 1;
    low + state % span
}

/// 账号之间的抖动（毫秒）。
pub(crate) fn keepalive_account_delay_ms(seed: u64) -> u64 {
    jitter_delay_ms(
        seed,
        KEEPALIVE_ACCOUNT_JITTER_MIN_MS,
        KEEPALIVE_ACCOUNT_JITTER_MAX_MS,
    )
}

/// 生产路径的 seed：当前时间纳秒再与一个盐异或（同一毫秒内不同账号也不会同值）。
pub(in crate::modules::refresh) fn keepalive_seed(salt: u64) -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    nanos ^ salt.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// 生产路径的等待：抖动关掉（单测）或时长为 0 时直接返回，不产生任何 await 点。
pub(in crate::modules::refresh) async fn keepalive_wait(delay_ms: u64) {
    if delay_ms == 0 || !keepalive_jitter_enabled() {
        return;
    }
    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
}
